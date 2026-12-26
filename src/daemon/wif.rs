use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use futures_util::{StreamExt, future::join_all};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{RwLock, mpsc};

use crate::config::{
    AnthropicWifConfig, AuthMode, ModelDefinition, OpenAiWifConfig, VertexAnthropicConfig,
    VertexGeminiConfig, WifConfig, WifProviderKind, has_non_empty,
};
use crate::daemon::tools::{
    ToolContext, build_system_prompt, execute_tool, summarize_tool_call, tool_specs,
};
use crate::daemon::views;
use crate::state::{
    ChatMessage, MessageRole, ProjectBlocker, ProjectPhase, ProjectSpec, ReasoningEffort, TaskMode,
};

const ANTHROPIC_OAUTH_BETA: &str = "oauth-2025-04-20";
const ANTHROPIC_FEDERATION_BETA: &str = "oidc-federation-2026-04-01";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const VERTEX_ANTHROPIC_VERSION: &str = "vertex-2023-10-16";
const ANTHROPIC_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const OPENAI_TOKEN_EXCHANGE_URL: &str = "https://auth.openai.com/oauth/token";
const OPENAI_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const OPENAI_ID_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:id_token";
const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(60);
const MAX_TOOL_ROUNDS: usize = 150;
const MAX_REQUEST_RETRIES: usize = 4;
const MAX_CONTINUATIONS: usize = 3;
const MAX_PLAIN_TEXT_NUDGES: usize = 2;
const ANTHROPIC_MAX_TOKENS: u32 = 32768;

#[derive(Clone, Debug)]
pub enum AgentStreamEvent {
    TextDelta(String),
    ThinkingDelta(String),
    ToolStarted {
        id: String,
        name: String,
        summary: String,
    },
    ToolFinished {
        id: String,
        output: String,
        is_error: bool,
    },
}

struct PlannedToolCall {
    id: String,
    name: String,
    args: Value,
    parse_error: Option<String>,
}

struct AnthropicSseOutput {
    assistant_blocks: Vec<Value>,
    tool_calls: Vec<PlannedToolCall>,
    stop_reason: Option<String>,
}

struct StreamFailure {
    message: String,
    retryable: bool,
    emitted_output: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RequestAuth {
    None,
    Bearer(String),
    Header { name: String, value: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedAnthropicAuth {
    auth: RequestAuth,
    include_oauth_beta: bool,
    is_wif: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedOpenAiAuth {
    auth: RequestAuth,
    is_wif: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedVertexAuth {
    auth: RequestAuth,
    is_cached_adc: bool,
}

#[derive(Clone)]
struct CachedToken {
    value: String,
    expires_at: Instant,
}

impl CachedToken {
    fn is_valid(&self) -> bool {
        Instant::now() + TOKEN_REFRESH_MARGIN < self.expires_at
    }
}

pub struct WifClient {
    config: WifConfig,
    http: reqwest::Client,
    anthropic_token: RwLock<Option<CachedToken>>,
    openai_token: RwLock<Option<CachedToken>>,
    vertex_token: RwLock<Option<CachedToken>>,
}

impl WifClient {
    pub fn new(config: WifConfig) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(180))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config,
            http,
            anthropic_token: RwLock::new(None),
            openai_token: RwLock::new(None),
            vertex_token: RwLock::new(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_agent_turn(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        initial_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        match model.provider {
            WifProviderKind::Anthropic => {
                let direct_result = self
                    .run_anthropic_loop(
                        model,
                        history,
                        tool_context,
                        initial_spec.clone(),
                        reasoning_effort,
                        event_tx.clone(),
                    )
                    .await;
                match direct_result {
                    Ok(()) => Ok(()),
                    Err((direct_error, true))
                        if !self.config.vertex_anthropic.project.trim().is_empty()
                            && should_fallback_to_vertex_anthropic(&direct_error) =>
                    {
                        self.run_vertex_anthropic_loop(
                            model,
                            history,
                            tool_context,
                            initial_spec,
                            reasoning_effort,
                            event_tx,
                        )
                        .await
                        .map_err(|vertex_error| {
                            format!("{direct_error} (Vertex fallback failed: {vertex_error})")
                        })
                    }
                    Err((direct_error, _)) => Err(direct_error),
                }
            }
            WifProviderKind::VertexAnthropic => {
                self.run_vertex_anthropic_loop(
                    model,
                    history,
                    tool_context,
                    initial_spec,
                    reasoning_effort,
                    event_tx,
                )
                .await
            }
            WifProviderKind::OpenAi => {
                self.run_openai_loop(
                    model,
                    history,
                    tool_context,
                    initial_spec,
                    reasoning_effort,
                    event_tx,
                )
                .await
            }
            WifProviderKind::VertexGemini => {
                self.run_vertex_gemini_loop(
                    model,
                    history,
                    tool_context,
                    initial_spec,
                    reasoning_effort,
                    event_tx,
                )
                .await
            }
            WifProviderKind::GeminiApi => {
                self.run_gemini_api_loop(
                    model,
                    history,
                    tool_context,
                    initial_spec,
                    reasoning_effort,
                    event_tx,
                )
                .await
            }
            WifProviderKind::OpenAiCompatible => {
                self.run_openai_compatible_loop(
                    model,
                    history,
                    tool_context,
                    initial_spec,
                    reasoning_effort,
                    event_tx,
                )
                .await
            }
        }
    }

    pub async fn complete_single_turn_text(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        match model.provider {
            WifProviderKind::Anthropic => {
                match self
                    .complete_anthropic_once(model, system_prompt, user_prompt)
                    .await
                {
                    Ok(text) => Ok(text),
                    Err(direct_error)
                        if !self.config.vertex_anthropic.project.trim().is_empty()
                            && should_fallback_to_vertex_anthropic(&direct_error) =>
                    {
                        self.complete_vertex_anthropic_once(model, system_prompt, user_prompt)
                            .await
                            .map_err(|vertex_error| {
                                format!("{direct_error} (Vertex fallback failed: {vertex_error})")
                            })
                    }
                    Err(error) => Err(error),
                }
            }
            WifProviderKind::VertexAnthropic => {
                self.complete_vertex_anthropic_once(model, system_prompt, user_prompt)
                    .await
            }
            WifProviderKind::OpenAi => {
                self.complete_openai_once(model, system_prompt, user_prompt)
                    .await
            }
            WifProviderKind::VertexGemini => {
                self.complete_vertex_gemini_once(model, system_prompt, user_prompt)
                    .await
            }
            WifProviderKind::GeminiApi => {
                self.complete_gemini_api_once(model, system_prompt, user_prompt)
                    .await
            }
            WifProviderKind::OpenAiCompatible => {
                self.complete_openai_compatible_once(model, system_prompt, user_prompt)
                    .await
            }
        }
    }

    async fn complete_anthropic_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let base_url =
            effective_base_url(model.base_url.as_deref(), &self.config.anthropic.base_url);
        let endpoint = format!("{}/v1/messages", base_url.trim_end_matches('/'));
        let resolved_auth = self.resolve_anthropic_auth(model).await?;
        let extra_headers =
            merge_headers(&self.config.anthropic.extra_headers, &model.extra_headers);
        let mut body = json!({
            "model": model.model,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": [{ "role": "user", "content": user_prompt }],
            "output_config": { "effort": "medium" },
        });
        if let Some(thinking_config) = anthropic_thinking_config(&model.model) {
            body["thinking"] = thinking_config;
        }
        let request =
            build_anthropic_request(&self.http, &endpoint, &resolved_auth, &extra_headers);
        let response = request
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("Anthropic request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Anthropic API returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing Anthropic response: {error}"))?;
        let blocks = parsed
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(extract_anthropic_plain_text(&blocks))
    }

    async fn complete_vertex_anthropic_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let vertex_config = &self.config.vertex_anthropic;
        let project = vertex_config.project.trim();
        if project.is_empty() {
            return Err(
                "Vertex Anthropic project is empty. Set [wif.vertex_anthropic].project in ~/.buster/config.toml."
                    .to_string(),
            );
        }
        let location = vertex_config.location.trim();
        let host = vertex_host(
            model.base_url.as_deref(),
            vertex_config.base_url.as_deref(),
            location,
        );
        let endpoint = format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/anthropic/models/{}:rawPredict",
            model.model
        );
        let resolved_auth = self.resolve_vertex_anthropic_auth(model).await?;
        let extra_headers = merge_headers(&vertex_config.extra_headers, &model.extra_headers);
        let mut body = json!({
            "anthropic_version": VERTEX_ANTHROPIC_VERSION,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": [{ "role": "user", "content": user_prompt }],
            "output_config": { "effort": "medium" },
        });
        if let Some(thinking_config) = anthropic_thinking_config(&model.model) {
            body["thinking"] = thinking_config;
        }
        let mut request = apply_request_auth_and_headers(
            self.http.post(&endpoint),
            &resolved_auth.auth,
            &extra_headers,
        );
        if matches!(resolved_auth.auth, RequestAuth::Bearer(_)) {
            request = request.header("x-goog-user-project", project);
        }
        let response = request
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("Vertex Anthropic request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Vertex Anthropic API returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing Vertex Anthropic response: {error}"))?;
        let blocks = parsed
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(extract_anthropic_plain_text(&blocks))
    }

    async fn complete_openai_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let base_url = effective_base_url(model.base_url.as_deref(), &self.config.openai.base_url);
        let endpoint = format!("{}/responses", base_url.trim_end_matches('/'));
        let resolved_auth = self.resolve_openai_auth(model).await?;
        let extra_headers = openai_headers(&self.config.openai, model);
        let request = apply_request_auth_and_headers(
            self.http.post(&endpoint),
            &resolved_auth.auth,
            &extra_headers,
        );
        let response = request
            .json(&json!({
                "model": model.model,
                "instructions": system_prompt,
                "input": [{ "role": "user", "content": user_prompt }],
                "reasoning": { "effort": "medium" },
            }))
            .send()
            .await
            .map_err(|error| format!("OpenAI request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("OpenAI API returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing OpenAI response: {error}"))?;
        if let Some(output_text) = parsed.get("output_text").and_then(Value::as_str) {
            return Ok(output_text.to_string());
        }
        let mut combined = String::new();
        if let Some(outputs) = parsed.get("output").and_then(Value::as_array) {
            for item in outputs {
                if let Some(contents) = item.get("content").and_then(Value::as_array) {
                    for block in contents {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            combined.push_str(text);
                        }
                    }
                }
            }
        }
        Ok(combined)
    }

    async fn complete_vertex_gemini_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let vertex_config = &self.config.vertex_gemini;
        let project = vertex_config.project.trim();
        let location = vertex_config.location.trim();
        let host = vertex_host(
            model.base_url.as_deref(),
            vertex_config.base_url.as_deref(),
            location,
        );
        let resolved_auth = self.resolve_vertex_gemini_auth(model).await?;
        let endpoint = vertex_gemini_endpoint(
            &host,
            project,
            location,
            &model.model,
            &resolved_auth.auth,
            false,
        )?;
        let extra_headers = merge_headers(&vertex_config.extra_headers, &model.extra_headers);
        let mut request = apply_request_auth_and_headers(
            self.http.post(&endpoint),
            &resolved_auth.auth,
            &extra_headers,
        );
        if matches!(resolved_auth.auth, RequestAuth::Bearer(_)) && !project.is_empty() {
            request = request.header("x-goog-user-project", project);
        }
        let response = request
            .json(&json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
                "generationConfig": { "thinkingConfig": { "thinkingLevel": "MEDIUM" } },
            }))
            .send()
            .await
            .map_err(|error| format!("Vertex Gemini request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Vertex Gemini returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing Vertex Gemini response: {error}"))?;
        let parts = parsed
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(extract_gemini_plain_text(&parts))
    }

    async fn complete_gemini_api_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let base_url =
            effective_base_url(model.base_url.as_deref(), &self.config.gemini_api.base_url);
        let endpoint = format!(
            "{}/v1beta/models/{}:generateContent",
            base_url.trim_end_matches('/'),
            model.model
        );
        let auth = self.resolve_gemini_api_auth(model).await?;
        let extra_headers =
            merge_headers(&self.config.gemini_api.extra_headers, &model.extra_headers);
        let mut body = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
        });
        if let Some(thinking_config) =
            gemini_api_thinking_config(&model.model, ReasoningEffort::Medium)
        {
            body["generationConfig"] = json!({ "thinkingConfig": thinking_config });
        }
        let response =
            apply_request_auth_and_headers(self.http.post(&endpoint), &auth, &extra_headers)
                .json(&body)
                .send()
                .await
                .map_err(|error| format!("Gemini API request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Gemini API returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing Gemini API response: {error}"))?;
        let parts = parsed
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(extract_gemini_plain_text(&parts))
    }

    async fn complete_openai_compatible_once(
        &self,
        model: &ModelDefinition,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let base_url = effective_base_url(
            model.base_url.as_deref(),
            &self.config.openai_compatible.base_url,
        );
        let endpoint = openai_compatible_chat_endpoint(base_url);
        let auth = self.resolve_openai_compatible_auth(model).await?;
        let extra_headers = merge_headers(
            &self.config.openai_compatible.extra_headers,
            &model.extra_headers,
        );
        let response =
            apply_request_auth_and_headers(self.http.post(&endpoint), &auth, &extra_headers)
                .json(&json!({
                    "model": model.model,
                    "messages": [
                        { "role": "system", "content": system_prompt },
                        { "role": "user", "content": user_prompt }
                    ],
                    "stream": false,
                }))
                .send()
                .await
                .map_err(|error| format!("OpenAI-compatible request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("OpenAI-compatible API returned {status}: {body}"));
        }
        let parsed: Value = response
            .json()
            .await
            .map_err(|error| format!("failed parsing OpenAI-compatible response: {error}"))?;
        Ok(extract_openai_compat_message_text(&parsed))
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_anthropic_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), (String, bool)> {
        let mut messages: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "assistant",
                    },
                    "content": message.body,
                })
            })
            .collect();

        let base_url =
            effective_base_url(model.base_url.as_deref(), &self.config.anthropic.base_url);
        let endpoint = format!("{}/v1/messages", base_url.trim_end_matches('/'));
        let extra_headers =
            merge_headers(&self.config.anthropic.extra_headers, &model.extra_headers);
        let effort = match reasoning_effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
        };
        let mut previous_phase: Option<ProjectPhase> = None;
        let mut continuations: usize = 0;
        let mut plain_text_nudges: usize = 0;

        for round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            if previous_phase.is_some_and(|prior| prior != phase) {
                strip_anthropic_thinking_blocks(&mut messages);
            }
            previous_phase = Some(phase);
            let anthropic_tools: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "input_schema": spec.parameters,
                    })
                })
                .collect();
            let mut body = json!({
                "model": model.model,
                "max_tokens": ANTHROPIC_MAX_TOKENS,
                "cache_control": { "type": "ephemeral" },
                "system": system_prompt,
                "tools": anthropic_tools,
                "stream": true,
                "messages": messages,
                "output_config": { "effort": effort },
            });
            if let Some(thinking_config) = anthropic_thinking_config(&model.model) {
                body["thinking"] = thinking_config;
            }

            let sse_output = self
                .run_anthropic_round_with_retries(
                    model,
                    &endpoint,
                    &extra_headers,
                    &body,
                    &event_tx,
                )
                .await
                .map_err(|failure| (failure.message, round == 0 && !failure.emitted_output))?;

            if sse_output.tool_calls.is_empty() {
                if sse_output.stop_reason.as_deref() == Some("pause_turn")
                    && !sse_output.assistant_blocks.is_empty()
                {
                    messages.push(json!({
                        "role": "assistant",
                        "content": sse_output.assistant_blocks,
                    }));
                    continue;
                }
                if sse_output.stop_reason.as_deref() == Some("max_tokens")
                    && continuations < MAX_CONTINUATIONS
                {
                    continuations += 1;
                    if !sse_output.assistant_blocks.is_empty() {
                        messages.push(json!({
                            "role": "assistant",
                            "content": sse_output.assistant_blocks,
                        }));
                    }
                    messages.push(json!({
                        "role": "user",
                        "content": "Continue from where you stopped.",
                    }));
                    continue;
                }
                if sse_output.stop_reason.as_deref() == Some("max_tokens") {
                    return Err((
                        "Anthropic response hit max_tokens repeatedly without completing."
                            .to_string(),
                        false,
                    ));
                }
                let plain_text = extract_anthropic_plain_text(&sse_output.assistant_blocks);
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &plain_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !sse_output.assistant_blocks.is_empty() {
                            messages.push(json!({
                                "role": "assistant",
                                "content": sse_output.assistant_blocks,
                            }));
                        }
                        messages.push(json!({
                            "role": "user",
                            "content": nudge,
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }

            continuations = 0;
            plain_text_nudges = 0;
            messages.push(json!({ "role": "assistant", "content": sse_output.assistant_blocks }));

            let executions = run_tracked_tool_batch(
                &sse_output.tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&sse_output.tool_calls, &executions) {
                return Ok(());
            }
            let tool_results: Vec<Value> = sse_output
                .tool_calls
                .into_iter()
                .zip(executions)
                .map(|(call, execution)| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": call.id,
                        "content": execution.output,
                        "is_error": execution.is_error,
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "content": tool_results }));
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    async fn run_anthropic_round_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
        event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<AnthropicSseOutput, StreamFailure> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let resolved_auth = self
                .resolve_anthropic_auth(model)
                .await
                .map_err(|message| StreamFailure {
                    message,
                    retryable: false,
                    emitted_output: false,
                })?;
            let send_result =
                build_anthropic_request(&self.http, endpoint, &resolved_auth, extra_headers)
                    .json(body)
                    .send()
                    .await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    let message = format!("Anthropic request failed: {error}");
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(StreamFailure {
                        message,
                        retryable: true,
                        emitted_output: false,
                    });
                }
            };

            if !response.status().is_success() {
                let status = response.status();
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|value| value.to_str().ok())
                    .map(ToString::to_string);
                let response_body = response.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::UNAUTHORIZED
                    && resolved_auth.is_wif
                    && !refreshed_auth
                {
                    refreshed_auth = true;
                    *self.anthropic_token.write().await = None;
                    continue;
                }
                if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                    tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                    continue;
                }
                return Err(StreamFailure {
                    message: format!("Anthropic API returned {status}: {response_body}"),
                    retryable: is_retryable_status(status),
                    emitted_output: false,
                });
            }

            match consume_anthropic_sse(response, event_tx).await {
                Ok(output) => return Ok(output),
                Err(failure)
                    if failure.retryable
                        && !failure.emitted_output
                        && attempt < MAX_REQUEST_RETRIES =>
                {
                    tokio::time::sleep(retry_delay(attempt, None)).await;
                    continue;
                }
                Err(failure) => return Err(failure),
            }
        }
        Err(StreamFailure {
            message: "Anthropic request exhausted retries.".to_string(),
            retryable: true,
            emitted_output: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_vertex_anthropic_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let mut messages: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "assistant",
                    },
                    "content": message.body,
                })
            })
            .collect();

        let vertex_config = &self.config.vertex_anthropic;
        let project = vertex_config.project.trim();
        if project.is_empty() {
            return Err(
                "Vertex Anthropic project is empty. Set [wif.vertex_anthropic].project in ~/.buster/config.toml."
                    .to_string(),
            );
        }
        let location = vertex_config.location.trim();
        let host = vertex_host(
            model.base_url.as_deref(),
            vertex_config.base_url.as_deref(),
            location,
        );
        let endpoint = format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/anthropic/models/{}:streamRawPredict",
            model.model
        );
        let extra_headers = merge_headers(&vertex_config.extra_headers, &model.extra_headers);
        let effort = match reasoning_effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
        };
        let mut previous_phase: Option<ProjectPhase> = None;
        let mut continuations: usize = 0;
        let mut plain_text_nudges: usize = 0;

        for _round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            if previous_phase.is_some_and(|prior| prior != phase) {
                strip_anthropic_thinking_blocks(&mut messages);
            }
            previous_phase = Some(phase);
            let anthropic_tools: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "input_schema": spec.parameters,
                    })
                })
                .collect();
            let mut body = json!({
                "anthropic_version": VERTEX_ANTHROPIC_VERSION,
                "max_tokens": ANTHROPIC_MAX_TOKENS,
                "system": system_prompt,
                "tools": anthropic_tools,
                "stream": true,
                "messages": messages,
                "output_config": { "effort": effort },
            });
            if let Some(thinking_config) = anthropic_thinking_config(&model.model) {
                body["thinking"] = thinking_config;
            }

            let sse_output = self
                .run_vertex_anthropic_round_with_retries(
                    model,
                    &endpoint,
                    project,
                    &extra_headers,
                    &body,
                    &event_tx,
                )
                .await
                .map_err(|failure| failure.message)?;

            if sse_output.tool_calls.is_empty() {
                if sse_output.stop_reason.as_deref() == Some("pause_turn")
                    && !sse_output.assistant_blocks.is_empty()
                {
                    messages.push(json!({
                        "role": "assistant",
                        "content": sse_output.assistant_blocks,
                    }));
                    continue;
                }
                if sse_output.stop_reason.as_deref() == Some("max_tokens")
                    && continuations < MAX_CONTINUATIONS
                {
                    continuations += 1;
                    if !sse_output.assistant_blocks.is_empty() {
                        messages.push(json!({
                            "role": "assistant",
                            "content": sse_output.assistant_blocks,
                        }));
                    }
                    messages.push(json!({
                        "role": "user",
                        "content": "Continue from where you stopped.",
                    }));
                    continue;
                }
                if sse_output.stop_reason.as_deref() == Some("max_tokens") {
                    return Err(
                        "Vertex Anthropic response hit max_tokens repeatedly without completing."
                            .to_string(),
                    );
                }
                let plain_text = extract_anthropic_plain_text(&sse_output.assistant_blocks);
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &plain_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !sse_output.assistant_blocks.is_empty() {
                            messages.push(json!({
                                "role": "assistant",
                                "content": sse_output.assistant_blocks,
                            }));
                        }
                        messages.push(json!({
                            "role": "user",
                            "content": nudge,
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }

            continuations = 0;
            plain_text_nudges = 0;
            messages.push(json!({ "role": "assistant", "content": sse_output.assistant_blocks }));

            let executions = run_tracked_tool_batch(
                &sse_output.tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&sse_output.tool_calls, &executions) {
                return Ok(());
            }
            let tool_results: Vec<Value> = sse_output
                .tool_calls
                .into_iter()
                .zip(executions)
                .map(|(call, execution)| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": call.id,
                        "content": execution.output,
                        "is_error": execution.is_error,
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "content": tool_results }));
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    async fn run_vertex_anthropic_round_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        project: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
        event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<AnthropicSseOutput, StreamFailure> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let resolved_auth =
                self.resolve_vertex_anthropic_auth(model)
                    .await
                    .map_err(|message| StreamFailure {
                        message,
                        retryable: false,
                        emitted_output: false,
                    })?;
            let mut request = apply_request_auth_and_headers(
                self.http.post(endpoint),
                &resolved_auth.auth,
                extra_headers,
            );
            if matches!(resolved_auth.auth, RequestAuth::Bearer(_)) && !project.is_empty() {
                request = request.header("x-goog-user-project", project);
            }
            let send_result = request.json(body).send().await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    let message = format!("Vertex Anthropic request failed: {error}");
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(StreamFailure {
                        message,
                        retryable: true,
                        emitted_output: false,
                    });
                }
            };

            if !response.status().is_success() {
                let status = response.status();
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|value| value.to_str().ok())
                    .map(ToString::to_string);
                let response_body = response.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::UNAUTHORIZED
                    && resolved_auth.is_cached_adc
                    && !refreshed_auth
                {
                    refreshed_auth = true;
                    *self.vertex_token.write().await = None;
                    continue;
                }
                if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                    tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                    continue;
                }
                return Err(StreamFailure {
                    message: format!("Vertex Anthropic API returned {status}: {response_body}"),
                    retryable: is_retryable_status(status),
                    emitted_output: false,
                });
            }

            match consume_anthropic_sse(response, event_tx).await {
                Ok(output) => return Ok(output),
                Err(failure)
                    if failure.retryable
                        && !failure.emitted_output
                        && attempt < MAX_REQUEST_RETRIES =>
                {
                    tokio::time::sleep(retry_delay(attempt, None)).await;
                    continue;
                }
                Err(failure) => return Err(failure),
            }
        }
        Err(StreamFailure {
            message: "Vertex Anthropic request exhausted retries.".to_string(),
            retryable: true,
            emitted_output: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_openai_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let mut input: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "assistant",
                    },
                    "content": message.body,
                })
            })
            .collect();

        let effort = match reasoning_effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
        };
        let base_url = effective_base_url(model.base_url.as_deref(), &self.config.openai.base_url);
        let endpoint = format!("{}/responses", base_url.trim_end_matches('/'));
        let extra_headers = openai_headers(&self.config.openai, model);
        let mut plain_text_nudges: usize = 0;

        for _round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            let openai_tools: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "type": "function",
                        "name": spec.name,
                        "description": spec.description,
                        "parameters": spec.parameters,
                    })
                })
                .collect();
            let body = json!({
                "model": model.model,
                "instructions": system_prompt,
                "input": input,
                "tools": openai_tools,
                "reasoning": { "effort": effort, "summary": "auto" },
                "stream": true,
            });
            let response = self
                .send_openai_request_with_retries(model, &endpoint, &extra_headers, &body)
                .await?;

            let (assistant_text, tool_calls) = consume_openai_sse(response, &event_tx).await?;
            if tool_calls.is_empty() {
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &assistant_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !assistant_text.is_empty() {
                            input.push(json!({
                                "role": "assistant",
                                "content": assistant_text,
                            }));
                        }
                        input.push(json!({
                            "role": "user",
                            "content": nudge,
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }
            plain_text_nudges = 0;

            if !assistant_text.is_empty() {
                input.push(json!({
                    "role": "assistant",
                    "content": assistant_text,
                }));
            }

            for call in &tool_calls {
                input.push(json!({
                    "type": "function_call",
                    "call_id": call.id,
                    "name": call.name,
                    "arguments": call.args.to_string(),
                }));
            }
            let executions = run_tracked_tool_batch(
                &tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&tool_calls, &executions) {
                return Ok(());
            }
            for (call, execution) in tool_calls.into_iter().zip(executions) {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call.id,
                    "output": execution.output,
                }));
            }
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_vertex_gemini_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let vertex_config = &self.config.vertex_gemini;
        let project = vertex_config.project.trim();
        let location = vertex_config.location.trim();
        let host = vertex_host(
            model.base_url.as_deref(),
            vertex_config.base_url.as_deref(),
            location,
        );
        let initial_auth = self.resolve_vertex_gemini_auth(model).await?;
        let endpoint = vertex_gemini_endpoint(
            &host,
            project,
            location,
            &model.model,
            &initial_auth.auth,
            true,
        )?;
        let extra_headers = merge_headers(&vertex_config.extra_headers, &model.extra_headers);

        let mut contents: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "model",
                    },
                    "parts": [{ "text": message.body }],
                })
            })
            .collect();

        let thinking_level = match reasoning_effort {
            ReasoningEffort::Low => "LOW",
            ReasoningEffort::Medium => "MEDIUM",
            ReasoningEffort::High => "HIGH",
        };
        let mut plain_text_nudges: usize = 0;

        for _round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            let declarations: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "parameters": spec.parameters,
                    })
                })
                .collect();
            let body = json!({
                "systemInstruction": {
                    "parts": [{ "text": system_prompt }]
                },
                "contents": contents,
                "tools": [{ "functionDeclarations": declarations }],
                "generationConfig": {
                    "thinkingConfig": {
                        "thinkingLevel": thinking_level,
                        "includeThoughts": true,
                    }
                }
            });
            let response = self
                .send_vertex_gemini_request_with_retries(
                    model,
                    &endpoint,
                    project,
                    &extra_headers,
                    &body,
                )
                .await?;

            let (model_parts, tool_calls) = consume_vertex_sse(response, &event_tx).await?;
            if tool_calls.is_empty() {
                let plain_text = extract_gemini_plain_text(&model_parts);
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &plain_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !model_parts.is_empty() {
                            contents.push(json!({
                                "role": "model",
                                "parts": model_parts,
                            }));
                        }
                        contents.push(json!({
                            "role": "user",
                            "parts": [{ "text": nudge }],
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }
            plain_text_nudges = 0;

            contents.push(json!({
                "role": "model",
                "parts": model_parts,
            }));

            let executions = run_tracked_tool_batch(
                &tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&tool_calls, &executions) {
                return Ok(());
            }
            let response_parts: Vec<Value> = tool_calls
                .into_iter()
                .zip(executions)
                .map(|(call, execution)| {
                    json!({
                        "functionResponse": {
                            "name": call.name,
                            "response": {
                                "output": execution.output,
                                "is_error": execution.is_error,
                            }
                        }
                    })
                })
                .collect();
            contents.push(json!({
                "role": "user",
                "parts": response_parts,
            }));
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_gemini_api_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let base_url =
            effective_base_url(model.base_url.as_deref(), &self.config.gemini_api.base_url);
        let endpoint = format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            base_url.trim_end_matches('/'),
            model.model
        );
        let extra_headers =
            merge_headers(&self.config.gemini_api.extra_headers, &model.extra_headers);

        let mut contents: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "model",
                    },
                    "parts": [{ "text": message.body }],
                })
            })
            .collect();

        let mut plain_text_nudges: usize = 0;

        for _round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            let declarations: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "parameters": spec.parameters,
                    })
                })
                .collect();
            let mut body = json!({
                "systemInstruction": {
                    "parts": [{ "text": system_prompt }]
                },
                "contents": contents,
                "tools": [{ "functionDeclarations": declarations }],
            });
            if let Some(thinking_config) =
                gemini_api_thinking_config(&model.model, reasoning_effort)
            {
                body["generationConfig"] = json!({ "thinkingConfig": thinking_config });
            }
            let response = self
                .send_gemini_api_request_with_retries(model, &endpoint, &extra_headers, &body)
                .await?;

            let (model_parts, tool_calls) = consume_vertex_sse(response, &event_tx).await?;
            if tool_calls.is_empty() {
                let plain_text = extract_gemini_plain_text(&model_parts);
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &plain_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !model_parts.is_empty() {
                            contents.push(json!({
                                "role": "model",
                                "parts": model_parts,
                            }));
                        }
                        contents.push(json!({
                            "role": "user",
                            "parts": [{ "text": nudge }],
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }
            plain_text_nudges = 0;

            contents.push(json!({
                "role": "model",
                "parts": model_parts,
            }));

            let executions = run_tracked_tool_batch(
                &tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&tool_calls, &executions) {
                return Ok(());
            }
            let response_parts: Vec<Value> = tool_calls
                .into_iter()
                .zip(executions)
                .map(|(call, execution)| {
                    json!({
                        "functionResponse": {
                            "name": call.name,
                            "response": {
                                "output": execution.output,
                                "is_error": execution.is_error,
                            }
                        }
                    })
                })
                .collect();
            contents.push(json!({
                "role": "user",
                "parts": response_parts,
            }));
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_openai_compatible_loop(
        &self,
        model: &ModelDefinition,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        _reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let base_url = effective_base_url(
            model.base_url.as_deref(),
            &self.config.openai_compatible.base_url,
        );
        let endpoint = openai_compatible_chat_endpoint(base_url);
        let extra_headers = merge_headers(
            &self.config.openai_compatible.extra_headers,
            &model.extra_headers,
        );
        let mut conversation: Vec<Value> = history
            .iter()
            .filter(|message| !message.body.trim().is_empty())
            .map(|message| {
                json!({
                    "role": match message.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "assistant",
                    },
                    "content": message.body,
                })
            })
            .collect();

        let mut plain_text_nudges: usize = 0;

        for _round in 0..MAX_TOOL_ROUNDS {
            let (phase, live_spec, system_prompt, specs) =
                resolve_round_prompt_and_tools(tool_context, fallback_spec.as_ref()).await;
            let mut messages = Vec::with_capacity(conversation.len() + 1);
            messages.push(json!({
                "role": "system",
                "content": system_prompt,
            }));
            messages.extend(conversation.iter().cloned());
            let tools: Vec<Value> = specs
                .iter()
                .map(|spec| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": spec.name,
                            "description": spec.description,
                            "parameters": spec.parameters,
                        }
                    })
                })
                .collect();
            let mut body = json!({
                "model": model.model,
                "messages": messages,
                "stream": true,
            });
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools);
            }
            let response = self
                .send_openai_compatible_request_with_retries(
                    model,
                    &endpoint,
                    &extra_headers,
                    &body,
                )
                .await?;
            let (assistant_text, tool_calls) =
                consume_openai_compatible_sse(response, &event_tx).await?;
            if tool_calls.is_empty() {
                match enforce_orchestrator_exit_gate(
                    phase,
                    tool_context,
                    &assistant_text,
                    &mut plain_text_nudges,
                )
                .await
                {
                    PlainTextExitAction::ContinueWithPrompt(nudge) => {
                        if !assistant_text.is_empty() {
                            conversation.push(json!({
                                "role": "assistant",
                                "content": assistant_text,
                            }));
                        }
                        conversation.push(json!({
                            "role": "user",
                            "content": nudge,
                        }));
                        continue;
                    }
                    PlainTextExitAction::AllowExit | PlainTextExitAction::AutoBlocked => {
                        return Ok(());
                    }
                }
            }
            plain_text_nudges = 0;

            let serialized_tool_calls: Vec<Value> = tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.args.to_string(),
                        }
                    })
                })
                .collect();
            let assistant_content = if assistant_text.is_empty() {
                Value::Null
            } else {
                Value::String(assistant_text)
            };
            conversation.push(json!({
                "role": "assistant",
                "content": assistant_content,
                "tool_calls": serialized_tool_calls,
            }));

            let executions = run_tracked_tool_batch(
                &tool_calls,
                phase,
                live_spec.as_ref(),
                tool_context,
                &event_tx,
            )
            .await;
            if batch_raised_blocker(&tool_calls, &executions) {
                return Ok(());
            }
            for (call, execution) in tool_calls.into_iter().zip(executions) {
                conversation.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": execution.output,
                }));
            }
        }

        let _ = event_tx.send(AgentStreamEvent::TextDelta(
            "\n\n[Reached maximum tool-call rounds for this turn.]".to_string(),
        ));
        Ok(())
    }

    async fn send_openai_request_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
    ) -> Result<reqwest::Response, String> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let resolved_auth = self.resolve_openai_auth(model).await?;
            let send_result = apply_request_auth_and_headers(
                self.http.post(endpoint),
                &resolved_auth.auth,
                extra_headers,
            )
            .json(body)
            .send()
            .await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(format!("OpenAI request failed: {error}"));
                }
            };
            if response.status().is_success() {
                return Ok(response);
            }
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(ToString::to_string);
            let response_body = response.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED
                && resolved_auth.is_wif
                && !refreshed_auth
            {
                refreshed_auth = true;
                *self.openai_token.write().await = None;
                continue;
            }
            if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                continue;
            }
            return Err(format!("OpenAI API returned {status}: {response_body}"));
        }
        Err("OpenAI request exhausted retries.".to_string())
    }

    async fn send_vertex_gemini_request_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        project: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
    ) -> Result<reqwest::Response, String> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let resolved_auth = self.resolve_vertex_gemini_auth(model).await?;
            let mut request = apply_request_auth_and_headers(
                self.http.post(endpoint),
                &resolved_auth.auth,
                extra_headers,
            );
            if matches!(resolved_auth.auth, RequestAuth::Bearer(_)) {
                request = request.header("x-goog-user-project", project);
            }
            let send_result = request.json(body).send().await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(format!("Vertex Gemini request failed: {error}"));
                }
            };
            if response.status().is_success() {
                return Ok(response);
            }
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(ToString::to_string);
            let response_body = response.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::UNAUTHORIZED
                && resolved_auth.is_cached_adc
                && !refreshed_auth
            {
                refreshed_auth = true;
                *self.vertex_token.write().await = None;
                continue;
            }
            if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                continue;
            }
            return Err(format!("Vertex AI returned {status}: {response_body}"));
        }
        Err("Vertex Gemini request exhausted retries.".to_string())
    }

    async fn send_gemini_api_request_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
    ) -> Result<reqwest::Response, String> {
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let auth = self.resolve_gemini_api_auth(model).await?;
            let send_result =
                apply_request_auth_and_headers(self.http.post(endpoint), &auth, extra_headers)
                    .json(body)
                    .send()
                    .await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(format!("Gemini API request failed: {error}"));
                }
            };
            if response.status().is_success() {
                return Ok(response);
            }
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(ToString::to_string);
            let response_body = response.text().await.unwrap_or_default();
            if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                continue;
            }
            return Err(format!("Gemini API returned {status}: {response_body}"));
        }
        Err("Gemini API request exhausted retries.".to_string())
    }

    async fn send_openai_compatible_request_with_retries(
        &self,
        model: &ModelDefinition,
        endpoint: &str,
        extra_headers: &BTreeMap<String, String>,
        body: &Value,
    ) -> Result<reqwest::Response, String> {
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let auth = self.resolve_openai_compatible_auth(model).await?;
            let send_result =
                apply_request_auth_and_headers(self.http.post(endpoint), &auth, extra_headers)
                    .json(body)
                    .send()
                    .await;
            let response = match send_result {
                Ok(response) => response,
                Err(error) => {
                    if attempt < MAX_REQUEST_RETRIES {
                        tokio::time::sleep(retry_delay(attempt, None)).await;
                        continue;
                    }
                    return Err(format!("OpenAI-compatible request failed: {error}"));
                }
            };
            if response.status().is_success() {
                return Ok(response);
            }
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(ToString::to_string);
            let response_body = response.text().await.unwrap_or_default();
            if is_retryable_status(status) && attempt < MAX_REQUEST_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                continue;
            }
            return Err(format!(
                "OpenAI-compatible API returned {status}: {response_body}"
            ));
        }
        Err("OpenAI-compatible request exhausted retries.".to_string())
    }

    async fn resolve_anthropic_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<ResolvedAnthropicAuth, String> {
        let cfg = &self.config.anthropic;
        let mode = effective_auth_mode(model.auth_mode, cfg.auth_mode);
        let header_name = effective_header_name(
            model.api_key_header.as_deref(),
            cfg.api_key_header.as_deref(),
            "x-api-key",
        );
        match mode {
            AuthMode::None => Ok(ResolvedAnthropicAuth {
                auth: RequestAuth::None,
                include_oauth_beta: false,
                is_wif: false,
            }),
            AuthMode::Wif => {
                let token = self.get_anthropic_token().await?;
                Ok(ResolvedAnthropicAuth {
                    auth: RequestAuth::Bearer(token),
                    include_oauth_beta: true,
                    is_wif: true,
                })
            }
            AuthMode::ApiKey => {
                let secret = resolve_model_then_provider_secret(
                    model.api_key.as_deref(),
                    model.api_key_env.as_deref(),
                    model.api_key_command.as_deref(),
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["ANTHROPIC_API_KEY"],
                )
                .await?
                .ok_or_else(|| {
                    "Anthropic API key not found. Set ANTHROPIC_API_KEY or [wif.anthropic].api_key / api_key_env / api_key_command."
                        .to_string()
                })?;
                Ok(ResolvedAnthropicAuth {
                    auth: RequestAuth::Header {
                        name: header_name,
                        value: secret,
                    },
                    include_oauth_beta: false,
                    is_wif: false,
                })
            }
            AuthMode::Bearer => {
                let token = resolve_model_then_provider_secret(
                    model.bearer_token.as_deref(),
                    model.bearer_token_env.as_deref(),
                    model.bearer_token_command.as_deref(),
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["ANTHROPIC_AUTH_TOKEN"],
                )
                .await?
                .ok_or_else(|| {
                    "Anthropic bearer token not found. Set ANTHROPIC_AUTH_TOKEN or [wif.anthropic].bearer_token / bearer_token_env / bearer_token_command."
                        .to_string()
                })?;
                Ok(ResolvedAnthropicAuth {
                    auth: RequestAuth::Bearer(token),
                    include_oauth_beta: true,
                    is_wif: false,
                })
            }
            AuthMode::Adc => Err(
                "Auth mode `adc` is for Vertex AI providers; use `vertex_anthropic` instead."
                    .to_string(),
            ),
            AuthMode::Auto => {
                if model.has_explicit_api_key_source()
                    && let Some(secret) = resolve_secret_source(
                        model.api_key.as_deref(),
                        model.api_key_env.as_deref(),
                        model.api_key_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedAnthropicAuth {
                        auth: RequestAuth::Header {
                            name: header_name,
                            value: secret,
                        },
                        include_oauth_beta: false,
                        is_wif: false,
                    });
                }
                if model.has_explicit_bearer_source()
                    && let Some(token) = resolve_secret_source(
                        model.bearer_token.as_deref(),
                        model.bearer_token_env.as_deref(),
                        model.bearer_token_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedAnthropicAuth {
                        auth: RequestAuth::Bearer(token),
                        include_oauth_beta: true,
                        is_wif: false,
                    });
                }
                if cfg.has_wif_config() {
                    let token = self.get_anthropic_token().await?;
                    return Ok(ResolvedAnthropicAuth {
                        auth: RequestAuth::Bearer(token),
                        include_oauth_beta: true,
                        is_wif: true,
                    });
                }
                if let Some(secret) = resolve_secret_source(
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["ANTHROPIC_API_KEY"],
                )
                .await?
                {
                    return Ok(ResolvedAnthropicAuth {
                        auth: RequestAuth::Header {
                            name: header_name,
                            value: secret,
                        },
                        include_oauth_beta: false,
                        is_wif: false,
                    });
                }
                if let Some(token) = resolve_secret_source(
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["ANTHROPIC_AUTH_TOKEN"],
                )
                .await?
                {
                    return Ok(ResolvedAnthropicAuth {
                        auth: RequestAuth::Bearer(token),
                        include_oauth_beta: true,
                        is_wif: false,
                    });
                }
                Err(
                    "Anthropic credentials not configured. Set ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN, or configure [wif.anthropic] in ~/.buster/config.toml."
                        .to_string(),
                )
            }
        }
    }

    async fn resolve_openai_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<ResolvedOpenAiAuth, String> {
        let cfg = &self.config.openai;
        let mode = effective_auth_mode(model.auth_mode, cfg.auth_mode);
        let custom_header = model
            .api_key_header
            .as_deref()
            .or(cfg.api_key_header.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(ToString::to_string);
        let make_api_key_auth = |secret: String| match custom_header.clone() {
            Some(header_name) => RequestAuth::Header {
                name: header_name,
                value: secret,
            },
            None => RequestAuth::Bearer(secret),
        };
        match mode {
            AuthMode::None => Ok(ResolvedOpenAiAuth {
                auth: RequestAuth::None,
                is_wif: false,
            }),
            AuthMode::Wif => {
                let token = self.get_openai_token().await?;
                Ok(ResolvedOpenAiAuth {
                    auth: RequestAuth::Bearer(token),
                    is_wif: true,
                })
            }
            AuthMode::ApiKey => {
                let secret = resolve_model_then_provider_secret(
                    model.api_key.as_deref(),
                    model.api_key_env.as_deref(),
                    model.api_key_command.as_deref(),
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["OPENAI_API_KEY"],
                )
                .await?
                .ok_or_else(|| {
                    "OpenAI API key not found. Set OPENAI_API_KEY or [wif.openai].api_key / api_key_env / api_key_command."
                        .to_string()
                })?;
                Ok(ResolvedOpenAiAuth {
                    auth: make_api_key_auth(secret),
                    is_wif: false,
                })
            }
            AuthMode::Bearer => {
                let token = resolve_model_then_provider_secret(
                    model.bearer_token.as_deref(),
                    model.bearer_token_env.as_deref(),
                    model.bearer_token_command.as_deref(),
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["OPENAI_AUTH_TOKEN"],
                )
                .await?
                .ok_or_else(|| {
                    "OpenAI bearer token not found. Set OPENAI_AUTH_TOKEN or [wif.openai].bearer_token / bearer_token_env / bearer_token_command."
                        .to_string()
                })?;
                Ok(ResolvedOpenAiAuth {
                    auth: RequestAuth::Bearer(token),
                    is_wif: false,
                })
            }
            AuthMode::Adc => {
                Err("Auth mode `adc` is not supported for OpenAI Responses API.".to_string())
            }
            AuthMode::Auto => {
                if model.has_explicit_api_key_source()
                    && let Some(secret) = resolve_secret_source(
                        model.api_key.as_deref(),
                        model.api_key_env.as_deref(),
                        model.api_key_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedOpenAiAuth {
                        auth: make_api_key_auth(secret),
                        is_wif: false,
                    });
                }
                if model.has_explicit_bearer_source()
                    && let Some(token) = resolve_secret_source(
                        model.bearer_token.as_deref(),
                        model.bearer_token_env.as_deref(),
                        model.bearer_token_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedOpenAiAuth {
                        auth: RequestAuth::Bearer(token),
                        is_wif: false,
                    });
                }
                if cfg.has_wif_config() {
                    let token = self.get_openai_token().await?;
                    return Ok(ResolvedOpenAiAuth {
                        auth: RequestAuth::Bearer(token),
                        is_wif: true,
                    });
                }
                if let Some(secret) = resolve_secret_source(
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["OPENAI_API_KEY"],
                )
                .await?
                {
                    return Ok(ResolvedOpenAiAuth {
                        auth: make_api_key_auth(secret),
                        is_wif: false,
                    });
                }
                if let Some(token) = resolve_secret_source(
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["OPENAI_AUTH_TOKEN"],
                )
                .await?
                {
                    return Ok(ResolvedOpenAiAuth {
                        auth: RequestAuth::Bearer(token),
                        is_wif: false,
                    });
                }
                Err(
                    "OpenAI credentials not configured. Set OPENAI_API_KEY, OPENAI_AUTH_TOKEN, or configure [wif.openai] in ~/.buster/config.toml."
                        .to_string(),
                )
            }
        }
    }

    async fn resolve_vertex_anthropic_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<ResolvedVertexAuth, String> {
        let VertexAnthropicConfig {
            auth_mode,
            google_service_account,
            access_token,
            access_token_env,
            access_token_command,
            api_key,
            api_key_env,
            api_key_command,
            ..
        } = &self.config.vertex_anthropic;
        self.resolve_vertex_auth(
            model,
            *auth_mode,
            google_service_account.as_deref(),
            access_token.as_deref(),
            access_token_env.as_deref(),
            access_token_command.as_deref(),
            api_key.as_deref(),
            api_key_env.as_deref(),
            api_key_command.as_deref(),
        )
        .await
    }

    async fn resolve_vertex_gemini_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<ResolvedVertexAuth, String> {
        let VertexGeminiConfig {
            auth_mode,
            google_service_account,
            access_token,
            access_token_env,
            access_token_command,
            api_key,
            api_key_env,
            api_key_command,
            ..
        } = &self.config.vertex_gemini;
        self.resolve_vertex_auth(
            model,
            *auth_mode,
            google_service_account.as_deref(),
            access_token.as_deref(),
            access_token_env.as_deref(),
            access_token_command.as_deref(),
            api_key.as_deref(),
            api_key_env.as_deref(),
            api_key_command.as_deref(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_vertex_auth(
        &self,
        model: &ModelDefinition,
        provider_mode: AuthMode,
        google_service_account: Option<&str>,
        access_token: Option<&str>,
        access_token_env: Option<&str>,
        access_token_command: Option<&str>,
        api_key: Option<&str>,
        api_key_env: Option<&str>,
        api_key_command: Option<&str>,
    ) -> Result<ResolvedVertexAuth, String> {
        let mode = effective_auth_mode(model.auth_mode, provider_mode);
        let api_key_header =
            effective_header_name(model.api_key_header.as_deref(), None, "x-goog-api-key");
        match mode {
            AuthMode::None => Ok(ResolvedVertexAuth {
                auth: RequestAuth::None,
                is_cached_adc: false,
            }),
            AuthMode::ApiKey => {
                let secret = resolve_model_then_provider_secret(
                    model.api_key.as_deref(),
                    model.api_key_env.as_deref(),
                    model.api_key_command.as_deref(),
                    api_key,
                    api_key_env,
                    api_key_command,
                    &["VERTEX_API_KEY", "GOOGLE_API_KEY"],
                )
                .await?
                .ok_or_else(|| {
                    "Vertex API key not found. Set VERTEX_API_KEY, GOOGLE_API_KEY, or api_key in ~/.buster/config.toml."
                        .to_string()
                })?;
                Ok(ResolvedVertexAuth {
                    auth: RequestAuth::Header {
                        name: api_key_header,
                        value: secret,
                    },
                    is_cached_adc: false,
                })
            }
            AuthMode::Bearer => {
                let token = resolve_model_then_provider_secret(
                    model.bearer_token.as_deref(),
                    model.bearer_token_env.as_deref(),
                    model.bearer_token_command.as_deref(),
                    access_token,
                    access_token_env,
                    access_token_command,
                    &["GOOGLE_OAUTH_ACCESS_TOKEN"],
                )
                .await?
                .ok_or_else(|| {
                    "Vertex access token not found. Set GOOGLE_OAUTH_ACCESS_TOKEN or access_token / access_token_env / access_token_command."
                        .to_string()
                })?;
                Ok(ResolvedVertexAuth {
                    auth: RequestAuth::Bearer(token),
                    is_cached_adc: false,
                })
            }
            AuthMode::Adc | AuthMode::Wif => {
                let impersonate = google_service_account
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                if let Some(service_account) = impersonate {
                    let token = mint_gcp_access_token(&self.http, Some(service_account)).await?;
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Bearer(token),
                        is_cached_adc: false,
                    });
                }
                let token = self.get_vertex_access_token().await?;
                Ok(ResolvedVertexAuth {
                    auth: RequestAuth::Bearer(token),
                    is_cached_adc: true,
                })
            }
            AuthMode::Auto => {
                if model.has_explicit_api_key_source()
                    && let Some(secret) = resolve_secret_source(
                        model.api_key.as_deref(),
                        model.api_key_env.as_deref(),
                        model.api_key_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Header {
                            name: api_key_header,
                            value: secret,
                        },
                        is_cached_adc: false,
                    });
                }
                if model.has_explicit_bearer_source()
                    && let Some(token) = resolve_secret_source(
                        model.bearer_token.as_deref(),
                        model.bearer_token_env.as_deref(),
                        model.bearer_token_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Bearer(token),
                        is_cached_adc: false,
                    });
                }
                if let Some(secret) =
                    resolve_secret_source(api_key, api_key_env, api_key_command, &[]).await?
                {
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Header {
                            name: api_key_header,
                            value: secret,
                        },
                        is_cached_adc: false,
                    });
                }
                if let Some(token) = resolve_secret_source(
                    access_token,
                    access_token_env,
                    access_token_command,
                    &["GOOGLE_OAUTH_ACCESS_TOKEN"],
                )
                .await?
                {
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Bearer(token),
                        is_cached_adc: false,
                    });
                }
                let impersonate = google_service_account
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                if let Some(service_account) = impersonate {
                    let token = mint_gcp_access_token(&self.http, Some(service_account)).await?;
                    return Ok(ResolvedVertexAuth {
                        auth: RequestAuth::Bearer(token),
                        is_cached_adc: false,
                    });
                }
                let token = self.get_vertex_access_token().await?;
                Ok(ResolvedVertexAuth {
                    auth: RequestAuth::Bearer(token),
                    is_cached_adc: true,
                })
            }
        }
    }

    async fn resolve_gemini_api_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<RequestAuth, String> {
        let cfg = &self.config.gemini_api;
        let mode = effective_auth_mode(model.auth_mode, cfg.auth_mode);
        let header_name = effective_header_name(
            model.api_key_header.as_deref(),
            cfg.api_key_header.as_deref(),
            "x-goog-api-key",
        );
        match mode {
            AuthMode::None => Ok(RequestAuth::None),
            AuthMode::Bearer => {
                let token = resolve_model_then_provider_secret(
                    model.bearer_token.as_deref(),
                    model.bearer_token_env.as_deref(),
                    model.bearer_token_command.as_deref(),
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["GEMINI_AUTH_TOKEN", "GOOGLE_OAUTH_ACCESS_TOKEN"],
                )
                .await?
                .ok_or_else(|| {
                    "Gemini API bearer token not found. Set GEMINI_AUTH_TOKEN or [wif.gemini_api].bearer_token."
                        .to_string()
                })?;
                Ok(RequestAuth::Bearer(token))
            }
            AuthMode::ApiKey => {
                let secret = resolve_model_then_provider_secret(
                    model.api_key.as_deref(),
                    model.api_key_env.as_deref(),
                    model.api_key_command.as_deref(),
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
                )
                .await?
                .ok_or_else(|| {
                    "Gemini API key not found. Set GEMINI_API_KEY, GOOGLE_API_KEY, or [wif.gemini_api].api_key."
                        .to_string()
                })?;
                Ok(RequestAuth::Header {
                    name: header_name,
                    value: secret,
                })
            }
            AuthMode::Adc | AuthMode::Wif => Err(
                "Auth mode `adc`/`wif` is for Vertex AI; use `vertex_gemini` instead.".to_string(),
            ),
            AuthMode::Auto => {
                if model.has_explicit_api_key_source()
                    && let Some(secret) = resolve_secret_source(
                        model.api_key.as_deref(),
                        model.api_key_env.as_deref(),
                        model.api_key_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(RequestAuth::Header {
                        name: header_name,
                        value: secret,
                    });
                }
                if model.has_explicit_bearer_source()
                    && let Some(token) = resolve_secret_source(
                        model.bearer_token.as_deref(),
                        model.bearer_token_env.as_deref(),
                        model.bearer_token_command.as_deref(),
                        &[],
                    )
                    .await?
                {
                    return Ok(RequestAuth::Bearer(token));
                }
                if let Some(secret) = resolve_secret_source(
                    cfg.api_key.as_deref(),
                    cfg.api_key_env.as_deref(),
                    cfg.api_key_command.as_deref(),
                    &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
                )
                .await?
                {
                    return Ok(RequestAuth::Header {
                        name: header_name,
                        value: secret,
                    });
                }
                if let Some(token) = resolve_secret_source(
                    cfg.bearer_token.as_deref(),
                    cfg.bearer_token_env.as_deref(),
                    cfg.bearer_token_command.as_deref(),
                    &["GEMINI_AUTH_TOKEN"],
                )
                .await?
                {
                    return Ok(RequestAuth::Bearer(token));
                }
                Err(
                    "Gemini API credentials not configured. Set GEMINI_API_KEY, GOOGLE_API_KEY, or configure [wif.gemini_api] in ~/.buster/config.toml."
                        .to_string(),
                )
            }
        }
    }

    async fn resolve_openai_compatible_auth(
        &self,
        model: &ModelDefinition,
    ) -> Result<RequestAuth, String> {
        let cfg = &self.config.openai_compatible;
        let mode = effective_auth_mode(model.auth_mode, cfg.auth_mode);
        if matches!(mode, AuthMode::None) {
            return Ok(RequestAuth::None);
        }
        let custom_header = model
            .api_key_header
            .as_deref()
            .or(cfg.api_key_header.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(ToString::to_string);
        let wrap_secret = |secret: String| match custom_header.clone() {
            Some(header_name) => RequestAuth::Header {
                name: header_name,
                value: secret,
            },
            None => RequestAuth::Bearer(secret),
        };
        if matches!(mode, AuthMode::Bearer) {
            let token = resolve_model_then_provider_secret(
                model.bearer_token.as_deref(),
                model.bearer_token_env.as_deref(),
                model.bearer_token_command.as_deref(),
                cfg.bearer_token.as_deref(),
                cfg.bearer_token_env.as_deref(),
                cfg.bearer_token_command.as_deref(),
                &["OPENAI_COMPATIBLE_API_KEY"],
            )
            .await?
            .ok_or_else(|| {
                "OpenAI-compatible bearer token not found. Set bearer_token / bearer_token_env / bearer_token_command."
                    .to_string()
            })?;
            return Ok(RequestAuth::Bearer(token));
        }
        if matches!(mode, AuthMode::ApiKey) {
            let secret = resolve_model_then_provider_secret(
                model.api_key.as_deref(),
                model.api_key_env.as_deref(),
                model.api_key_command.as_deref(),
                cfg.api_key.as_deref(),
                cfg.api_key_env.as_deref(),
                cfg.api_key_command.as_deref(),
                &["OPENAI_COMPATIBLE_API_KEY"],
            )
            .await?
            .ok_or_else(|| {
                "OpenAI-compatible API key not found. Set OPENAI_COMPATIBLE_API_KEY or api_key / api_key_env / api_key_command."
                    .to_string()
            })?;
            return Ok(wrap_secret(secret));
        }
        if matches!(mode, AuthMode::Wif | AuthMode::Adc) {
            return Err(
                "Auth mode `wif`/`adc` is not supported for `openai_compatible` endpoints."
                    .to_string(),
            );
        }
        if let Some(secret) = resolve_secret_source(
            model.api_key.as_deref(),
            model.api_key_env.as_deref(),
            model.api_key_command.as_deref(),
            &[],
        )
        .await?
        {
            return Ok(wrap_secret(secret));
        }
        if let Some(token) = resolve_secret_source(
            model.bearer_token.as_deref(),
            model.bearer_token_env.as_deref(),
            model.bearer_token_command.as_deref(),
            &[],
        )
        .await?
        {
            return Ok(RequestAuth::Bearer(token));
        }
        if let Some(secret) = resolve_secret_source(
            cfg.api_key.as_deref(),
            cfg.api_key_env.as_deref(),
            cfg.api_key_command.as_deref(),
            &["OPENAI_COMPATIBLE_API_KEY"],
        )
        .await?
        {
            return Ok(wrap_secret(secret));
        }
        if let Some(token) = resolve_secret_source(
            cfg.bearer_token.as_deref(),
            cfg.bearer_token_env.as_deref(),
            cfg.bearer_token_command.as_deref(),
            &[],
        )
        .await?
        {
            return Ok(RequestAuth::Bearer(token));
        }
        Ok(RequestAuth::None)
    }

    async fn get_anthropic_token(&self) -> Result<String, String> {
        if let Some(cached) = self.anthropic_token.read().await.as_ref()
            && cached.is_valid()
        {
            return Ok(cached.value.clone());
        }
        let audience = self.config.anthropic.base_url.trim_end_matches('/');
        let id_token = mint_google_id_token(
            &self.http,
            &self.config.anthropic.google_service_account,
            audience,
        )
        .await?;
        let payload = build_anthropic_exchange_request(&self.config.anthropic, id_token);
        let exchange_url = format!("{audience}/v1/oauth/token");
        let response = self
            .http
            .post(exchange_url)
            .header(
                "anthropic-beta",
                format!("{ANTHROPIC_OAUTH_BETA},{ANTHROPIC_FEDERATION_BETA}"),
            )
            .json(&payload)
            .send()
            .await
            .map_err(|error| format!("Anthropic WIF exchange failed: {error}"))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Anthropic WIF exchange returned {status}: {body}"));
        }

        let parsed: TokenExchangeResponse = response
            .json()
            .await
            .map_err(|error| format!("failed parsing Anthropic WIF token: {error}"))?;
        let ttl_secs = parsed.expires_in.unwrap_or(600).max(90);
        let cached = CachedToken {
            value: parsed.access_token.clone(),
            expires_at: Instant::now() + Duration::from_secs(ttl_secs),
        };
        *self.anthropic_token.write().await = Some(cached);
        Ok(parsed.access_token)
    }

    async fn get_openai_token(&self) -> Result<String, String> {
        if let Some(cached) = self.openai_token.read().await.as_ref()
            && cached.is_valid()
        {
            return Ok(cached.value.clone());
        }
        let id_token = mint_google_id_token(
            &self.http,
            &self.config.openai.google_service_account,
            &self.config.openai.audience,
        )
        .await?;
        let payload = build_openai_exchange_request(&self.config.openai, id_token);
        let response = self
            .http
            .post(OPENAI_TOKEN_EXCHANGE_URL)
            .json(&payload)
            .send()
            .await
            .map_err(|error| format!("OpenAI WIF exchange failed: {error}"))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("OpenAI WIF exchange returned {status}: {body}"));
        }

        let parsed: TokenExchangeResponse = response
            .json()
            .await
            .map_err(|error| format!("failed parsing OpenAI WIF token: {error}"))?;
        let ttl_secs = parsed.expires_in.unwrap_or(3600).max(90);
        let cached = CachedToken {
            value: parsed.access_token.clone(),
            expires_at: Instant::now() + Duration::from_secs(ttl_secs),
        };
        *self.openai_token.write().await = Some(cached);
        Ok(parsed.access_token)
    }

    async fn get_vertex_access_token(&self) -> Result<String, String> {
        if let Some(cached) = self.vertex_token.read().await.as_ref()
            && cached.is_valid()
        {
            return Ok(cached.value.clone());
        }
        let token = mint_gcp_access_token(&self.http, None).await?;
        let cached = CachedToken {
            value: token.clone(),
            expires_at: Instant::now() + Duration::from_secs(3000),
        };
        *self.vertex_token.write().await = Some(cached);
        Ok(token)
    }
}

#[derive(Serialize)]
struct AnthropicExchangeRequest {
    grant_type: &'static str,
    assertion: String,
    federation_rule_id: String,
    organization_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    workspace_id: String,
}

#[derive(Serialize)]
struct OpenAiExchangeRequest {
    grant_type: &'static str,
    subject_token: String,
    subject_token_type: &'static str,
    identity_provider_id: String,
    service_account_id: String,
}

#[derive(Deserialize)]
struct TokenExchangeResponse {
    access_token: String,
    expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct MetadataAccessToken {
    access_token: String,
}

fn should_fallback_to_vertex_anthropic(error: &str) -> bool {
    error.contains("502")
        || error.contains("503")
        || error.contains("504")
        || error.contains("timed out")
        || error.contains("WIF exchange failed")
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504 | 529)
}

fn retry_delay(attempt: usize, retry_after_header: Option<&str>) -> Duration {
    if let Some(raw_header) = retry_after_header
        && let Ok(seconds) = raw_header.trim().parse::<u64>()
    {
        return Duration::from_secs(seconds.clamp(1, 30));
    }
    let backoff_secs = (2_u64).saturating_pow(attempt as u32).min(20);
    Duration::from_secs(backoff_secs)
}

fn anthropic_thinking_config(model: &str) -> Option<Value> {
    if model.contains("5-6") {
        Some(json!({ "type": "adaptive", "display": "summarized" }))
    } else if model.contains("4-6") {
        Some(json!({ "type": "adaptive" }))
    } else {
        None
    }
}

fn strip_anthropic_thinking_blocks(messages: &mut [Value]) {
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
            blocks.retain(|block| {
                !matches!(
                    block.get("type").and_then(Value::as_str),
                    Some("thinking" | "redacted_thinking")
                )
            });
        }
    }
}

fn build_anthropic_exchange_request(
    config: &AnthropicWifConfig,
    assertion: String,
) -> AnthropicExchangeRequest {
    AnthropicExchangeRequest {
        grant_type: ANTHROPIC_GRANT_TYPE,
        assertion,
        federation_rule_id: config.federation_rule_id.clone(),
        organization_id: config.organization_id.clone(),
        workspace_id: config.workspace_id.clone(),
    }
}

fn build_openai_exchange_request(
    config: &OpenAiWifConfig,
    subject_token: String,
) -> OpenAiExchangeRequest {
    OpenAiExchangeRequest {
        grant_type: OPENAI_GRANT_TYPE,
        subject_token,
        subject_token_type: OPENAI_ID_TOKEN_TYPE,
        identity_provider_id: config.identity_provider_id.clone(),
        service_account_id: config.service_account_id.clone(),
    }
}

async fn mint_google_id_token(
    http: &reqwest::Client,
    service_account: &str,
    audience: &str,
) -> Result<String, String> {
    if service_account.trim().is_empty() {
        let metadata_url = format!(
            "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/identity?audience={audience}&format=full"
        );
        let response = http
            .get(metadata_url)
            .header("Metadata-Flavor", "Google")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|error| format!("GCP metadata identity token request failed: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "GCP metadata identity token returned {}",
                response.status()
            ));
        }
        let token = response
            .text()
            .await
            .map_err(|error| format!("failed reading metadata identity token: {error}"))?
            .trim()
            .to_string();
        if token.is_empty() {
            return Err("GCP metadata returned empty identity token".to_string());
        }
        return Ok(token);
    }

    let output = Command::new("gcloud")
        .args([
            "auth",
            "print-identity-token",
            &format!("--impersonate-service-account={service_account}"),
            &format!("--audiences={audience}"),
            "--include-email",
        ])
        .output()
        .await
        .map_err(|error| format!("failed invoking gcloud for WIF ID token: {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "gcloud print-identity-token failed for {service_account}: {stderr}"
        ));
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if token.is_empty() {
        return Err("gcloud returned an empty identity token".to_string());
    }
    Ok(token)
}

fn effective_auth_mode(model_mode: AuthMode, provider_mode: AuthMode) -> AuthMode {
    if !model_mode.is_auto() {
        model_mode
    } else {
        provider_mode
    }
}

fn effective_base_url<'a>(model_override: Option<&'a str>, provider_default: &'a str) -> &'a str {
    model_override
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(provider_default)
}

fn effective_header_name(
    model_override: Option<&str>,
    provider_override: Option<&str>,
    fallback: &str,
) -> String {
    model_override
        .or(provider_override)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn vertex_host(
    model_base_url: Option<&str>,
    provider_base_url: Option<&str>,
    location: &str,
) -> String {
    if let Some(custom) = model_base_url
        .or(provider_base_url)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return custom.trim_end_matches('/').to_string();
    }
    if location == "global" || location.is_empty() {
        "https://aiplatform.googleapis.com".to_string()
    } else {
        format!("https://{location}-aiplatform.googleapis.com")
    }
}

fn vertex_gemini_endpoint(
    host: &str,
    project: &str,
    location: &str,
    model: &str,
    auth: &RequestAuth,
    stream: bool,
) -> Result<String, String> {
    let suffix = if stream {
        "streamGenerateContent?alt=sse"
    } else {
        "generateContent"
    };
    if !project.is_empty() {
        return Ok(format!(
            "{host}/v1beta1/projects/{project}/locations/{location}/publishers/google/models/{model}:{suffix}"
        ));
    }
    if matches!(auth, RequestAuth::Header { .. }) {
        return Ok(format!(
            "{host}/v1/publishers/google/models/{model}:{suffix}"
        ));
    }
    Err(
        "Vertex Gemini project is empty. Set [wif.vertex_gemini].project (or use an API key for Vertex Express Mode) in ~/.buster/config.toml."
            .to_string(),
    )
}

fn openai_compatible_chat_endpoint(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.contains("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn merge_headers(
    provider_headers: &BTreeMap<String, String>,
    model_headers: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut merged = provider_headers.clone();
    for (key, value) in model_headers {
        merged.insert(key.clone(), value.clone());
    }
    merged
}

fn openai_headers(config: &OpenAiWifConfig, model: &ModelDefinition) -> BTreeMap<String, String> {
    let mut headers = config.extra_headers.clone();
    if has_non_empty(&config.organization)
        && let Some(organization) = config.organization.as_deref()
    {
        headers.insert(
            "OpenAI-Organization".to_string(),
            organization.trim().to_string(),
        );
    }
    if has_non_empty(&config.project)
        && let Some(project) = config.project.as_deref()
    {
        headers.insert("OpenAI-Project".to_string(), project.trim().to_string());
    }
    for (key, value) in &model.extra_headers {
        headers.insert(key.clone(), value.clone());
    }
    headers
}

fn apply_request_auth_and_headers(
    mut request: reqwest::RequestBuilder,
    auth: &RequestAuth,
    extra_headers: &BTreeMap<String, String>,
) -> reqwest::RequestBuilder {
    request = match auth {
        RequestAuth::None => request,
        RequestAuth::Bearer(token) => request.header("authorization", format!("Bearer {token}")),
        RequestAuth::Header { name, value } => request.header(name.as_str(), value.as_str()),
    };
    for (header_name, header_value) in extra_headers {
        if !header_name.trim().is_empty() {
            request = request.header(header_name.as_str(), header_value.as_str());
        }
    }
    request
}

fn build_anthropic_request(
    http: &reqwest::Client,
    endpoint: &str,
    resolved_auth: &ResolvedAnthropicAuth,
    extra_headers: &BTreeMap<String, String>,
) -> reqwest::RequestBuilder {
    let mut merged = extra_headers.clone();
    let existing_beta_key = merged
        .keys()
        .find(|key| key.eq_ignore_ascii_case("anthropic-beta"))
        .cloned();
    if resolved_auth.include_oauth_beta {
        match existing_beta_key {
            Some(beta_key) => {
                let current = merged.get(&beta_key).cloned().unwrap_or_default();
                if !current.contains(ANTHROPIC_OAUTH_BETA) {
                    let combined = if current.trim().is_empty() {
                        ANTHROPIC_OAUTH_BETA.to_string()
                    } else {
                        format!("{ANTHROPIC_OAUTH_BETA},{current}")
                    };
                    merged.insert(beta_key, combined);
                }
            }
            None => {
                merged.insert(
                    "anthropic-beta".to_string(),
                    ANTHROPIC_OAUTH_BETA.to_string(),
                );
            }
        }
    }
    if !merged
        .keys()
        .any(|key| key.eq_ignore_ascii_case("anthropic-version"))
    {
        merged.insert(
            "anthropic-version".to_string(),
            ANTHROPIC_VERSION.to_string(),
        );
    }
    let request = http.post(endpoint);
    apply_request_auth_and_headers(request, &resolved_auth.auth, &merged)
}

fn gemini_api_thinking_config(model: &str, effort: ReasoningEffort) -> Option<Value> {
    let normalized = model.to_lowercase();
    if normalized.contains("2.5") || normalized.contains("2-5") {
        return Some(json!({ "includeThoughts": true }));
    }
    if normalized.contains("gemini-3") || normalized.contains("gemini-4") {
        let thinking_level = match effort {
            ReasoningEffort::Low => "LOW",
            ReasoningEffort::Medium => "MEDIUM",
            ReasoningEffort::High => "HIGH",
        };
        return Some(json!({
            "thinkingLevel": thinking_level,
            "includeThoughts": true,
        }));
    }
    None
}

fn resolve_static_secret_with_env<Lookup>(
    direct: Option<&str>,
    env_name: Option<&str>,
    fallback_envs: &[&str],
    mut lookup_env: Lookup,
) -> Option<String>
where
    Lookup: FnMut(&str) -> Option<String>,
{
    if let Some(value) = direct.map(str::trim).filter(|text| !text.is_empty()) {
        return Some(value.to_string());
    }
    if let Some(var_name) = env_name.map(str::trim).filter(|text| !text.is_empty())
        && let Some(value) = lookup_env(var_name)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    {
        return Some(value);
    }
    for fallback in fallback_envs {
        if let Some(value) = lookup_env(fallback)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
        {
            return Some(value);
        }
    }
    None
}

async fn run_secret_command(command: &str) -> Result<String, String> {
    let output = Command::new("sh")
        .args(["-c", command])
        .output()
        .await
        .map_err(|error| format!("failed running credential command `{command}`: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "credential command `{command}` exited with {}: {stderr}",
            output.status
        ));
    }
    let secret = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if secret.is_empty() {
        return Err(format!(
            "credential command `{command}` returned empty output"
        ));
    }
    Ok(secret)
}

async fn resolve_secret_source(
    direct: Option<&str>,
    env_name: Option<&str>,
    command: Option<&str>,
    fallback_envs: &[&str],
) -> Result<Option<String>, String> {
    if let Some(secret) =
        resolve_static_secret_with_env(direct, env_name, &[], |name| std::env::var(name).ok())
    {
        return Ok(Some(secret));
    }
    if let Some(cmd) = command.map(str::trim).filter(|text| !text.is_empty()) {
        let secret = run_secret_command(cmd).await?;
        return Ok(Some(secret));
    }
    Ok(resolve_static_secret_with_env(
        None,
        None,
        fallback_envs,
        |name| std::env::var(name).ok(),
    ))
}

async fn resolve_model_then_provider_secret(
    model_direct: Option<&str>,
    model_env: Option<&str>,
    model_command: Option<&str>,
    provider_direct: Option<&str>,
    provider_env: Option<&str>,
    provider_command: Option<&str>,
    fallback_envs: &[&str],
) -> Result<Option<String>, String> {
    if let Some(secret) = resolve_secret_source(model_direct, model_env, model_command, &[]).await?
    {
        return Ok(Some(secret));
    }
    resolve_secret_source(
        provider_direct,
        provider_env,
        provider_command,
        fallback_envs,
    )
    .await
}

async fn mint_gcp_access_token(
    http: &reqwest::Client,
    impersonate_service_account: Option<&str>,
) -> Result<String, String> {
    if let Some(service_account) = impersonate_service_account
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        let output = Command::new("gcloud")
            .args([
                "auth",
                "print-access-token",
                &format!("--impersonate-service-account={service_account}"),
            ])
            .output()
            .await
            .map_err(|error| format!("failed invoking gcloud for Vertex access token: {error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!(
                "gcloud print-access-token failed for {service_account}: {stderr}"
            ));
        }
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if token.is_empty() {
            return Err("gcloud returned an empty access token".to_string());
        }
        return Ok(token);
    }
    if let Ok(output) = Command::new("gcloud")
        .args(["auth", "application-default", "print-access-token"])
        .output()
        .await
        && output.status.success()
    {
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !token.is_empty() {
            return Ok(token);
        }
    }

    let response = http
        .get("http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token")
        .header("Metadata-Flavor", "Google")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|error| {
            format!(
                "GCP ADC unavailable (run `gcloud auth application-default login`): {error}"
            )
        })?;
    if !response.status().is_success() {
        return Err(format!("GCP metadata token returned {}", response.status()));
    }
    let parsed: MetadataAccessToken = response
        .json()
        .await
        .map_err(|error| format!("failed parsing metadata access token: {error}"))?;
    Ok(parsed.access_token)
}

async fn resolve_round_prompt_and_tools(
    tool_context: &ToolContext,
    fallback_spec: Option<&ProjectSpec>,
) -> (
    ProjectPhase,
    Option<ProjectSpec>,
    String,
    Vec<crate::daemon::tools::ToolSpec>,
) {
    let allow_subagents = tool_context.subagent_host.is_some();
    let (phase, live_spec, subagent_templates, repo_rules_summary) =
        if let Some(host) = tool_context.subagent_host.as_ref() {
            let (phase, live_spec) = host.project_phase_and_spec().await;
            let templates = host.subagent_templates().await;
            let pipeline = host.project_pipeline().await;
            (phase, live_spec, templates, pipeline.repo_rules_summary)
        } else {
            (
                ProjectPhase::Executing,
                fallback_spec.cloned(),
                Vec::new(),
                None,
            )
        };
    let effective_spec = live_spec.as_ref().or(fallback_spec);
    let saved_patterns = if tool_context.task_mode == TaskMode::Analysis {
        views::load_analysis_patterns(&tool_context.data_dir)
    } else {
        Vec::new()
    };
    let system_prompt = build_system_prompt(
        &tool_context.cwd,
        tool_context.access_level,
        allow_subagents,
        phase,
        effective_spec,
        tool_context.role_prompt.as_deref(),
        &subagent_templates,
        repo_rules_summary.as_deref(),
        tool_context.task_mode,
        tool_context.selected_pattern.as_ref(),
        &saved_patterns,
    );
    let specs = tool_specs(
        tool_context.access_level,
        allow_subagents,
        phase,
        tool_context.task_mode,
    );
    (phase, effective_spec.cloned(), system_prompt, specs)
}

fn is_parallelizable_subagent_tool(name: &str) -> bool {
    matches!(
        name,
        "subagent_assign_ticket" | "subagent_spawn" | "subagent_message"
    )
}

fn batch_raised_blocker(
    calls: &[PlannedToolCall],
    executions: &[crate::daemon::tools::ToolExecutionResult],
) -> bool {
    calls
        .iter()
        .zip(executions.iter())
        .any(|(call, execution)| {
            if execution.is_error {
                return false;
            }
            call.name == "project_raise_blocker"
                || (call.name == "project_run_review"
                    && execution.output.contains("awaiting_user_approval"))
                || (call.name == "project_prepare_pr_stack"
                    && execution.output.contains("awaiting_publish_approval"))
        })
}

enum PlainTextExitAction {
    AllowExit,
    ContinueWithPrompt(String),
    AutoBlocked,
}

fn extract_anthropic_plain_text(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_gemini_plain_text(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn enforce_orchestrator_exit_gate(
    phase: ProjectPhase,
    tool_context: &ToolContext,
    assistant_plain_text: &str,
    plain_text_nudges: &mut usize,
) -> PlainTextExitAction {
    if tool_context.task_mode == TaskMode::FastAnswer {
        return PlainTextExitAction::AllowExit;
    }
    let Some(host) = tool_context.subagent_host.as_ref() else {
        return PlainTextExitAction::AllowExit;
    };
    if tool_context.task_mode == TaskMode::Analysis {
        let pipeline = host.project_pipeline().await;
        if !pipeline.analysis_pattern_saved
            && tool_context.selected_pattern.is_none()
            && *plain_text_nudges < 1
        {
            *plain_text_nudges += 1;
            return PlainTextExitAction::ContinueWithPrompt(
                "Harness gate: Before finishing this analysis, call `analysis_pattern_save` once to store the reusable methodology (name, trigger, ordered steps, exact queries/commands, and caveats) so future runs can reuse it in one click, then present your final summary."
                    .to_string(),
            );
        }
        return PlainTextExitAction::AllowExit;
    }
    if phase == ProjectPhase::Scoping {
        if *plain_text_nudges < MAX_PLAIN_TEXT_NUDGES {
            *plain_text_nudges += 1;
            return PlainTextExitAction::ContinueWithPrompt(
                "Harness gate: Scoping cannot pause in plain text. Call `project_raise_blocker` right now with your structured `title`, `reason`, `action_required`, `questions`, and optional quick-click `options` so Buster shows the interactive popup (or call `project_finalize_scope` if scope is already confirmed)."
                    .to_string(),
            );
        }
        let trimmed_text = assistant_plain_text.trim();
        let fallback_reason = if trimmed_text.is_empty() {
            "Scoping requires your answers before starting execution.".to_string()
        } else {
            trimmed_text.chars().take(800).collect()
        };
        let blocker = ProjectBlocker {
            id: uuid::Uuid::new_v4().to_string(),
            title: "Scope & Decisions Needed".to_string(),
            reason: fallback_reason,
            action_required: "Answer the scoping questions or confirm defaults to start."
                .to_string(),
            questions: Vec::new(),
            options: vec!["Use suggested defaults and start".to_string()],
            ticket_id: None,
        };
        let _ = host.raise_blocker(blocker).await;
        return PlainTextExitAction::AutoBlocked;
    }
    if phase == ProjectPhase::Reviewing {
        let pipeline = host.project_pipeline().await;
        if !pipeline.review_passed && *plain_text_nudges < MAX_PLAIN_TEXT_NUDGES {
            *plain_text_nudges += 1;
            return PlainTextExitAction::ContinueWithPrompt(
                "Harness gate: Reviewing cannot stop in plain text. Call `project_run_review` now to run the cross-model audit, or call `project_raise_blocker` if user input is needed."
                    .to_string(),
            );
        }
        return PlainTextExitAction::AllowExit;
    }
    if phase == ProjectPhase::Stacking {
        let pipeline = host.project_pipeline().await;
        if !pipeline.stack_verified && *plain_text_nudges < MAX_PLAIN_TEXT_NUDGES {
            *plain_text_nudges += 1;
            return PlainTextExitAction::ContinueWithPrompt(
                "Harness gate: Stacking cannot stop in plain text. Call `project_prepare_pr_stack` to build and test the ordered PR stack, or call `project_raise_blocker` if blocked."
                    .to_string(),
            );
        }
        return PlainTextExitAction::AllowExit;
    }
    if phase == ProjectPhase::Publishing {
        let pipeline = host.project_pipeline().await;
        if pipeline.user_publish_approved
            && pipeline.published_pr_urls.is_empty()
            && *plain_text_nudges < MAX_PLAIN_TEXT_NUDGES
        {
            *plain_text_nudges += 1;
            return PlainTextExitAction::ContinueWithPrompt(
                "Harness gate: User approved publishing. Call `github_publish_stack` now to push branches and create draft PRs."
                    .to_string(),
            );
        }
        return PlainTextExitAction::AllowExit;
    }
    if phase != ProjectPhase::Executing {
        return PlainTextExitAction::AllowExit;
    }
    let open_tickets =
        views::open_project_tickets(&tool_context.data_dir, &tool_context.active_project_id);
    if open_tickets.is_empty() {
        return PlainTextExitAction::AllowExit;
    }

    let ticket_summary = open_tickets
        .iter()
        .take(8)
        .map(|ticket| format!("{} ({})", ticket.identifier, ticket.title))
        .collect::<Vec<_>>()
        .join(", ");

    if *plain_text_nudges < MAX_PLAIN_TEXT_NUDGES {
        *plain_text_nudges += 1;
        return PlainTextExitAction::ContinueWithPrompt(format!(
            "Harness gate: Execution cannot stop in plain text while {} open ticket(s) remain ({ticket_summary}). Do one of these right now: (1) dispatch the next unblocked ticket(s) via `subagent_assign_ticket`, (2) mark completed tickets `done` and call `project_complete`, or (3) call `project_raise_blocker` if user input or action is genuinely required so Buster shows the blocker popup.",
            open_tickets.len()
        ));
    }

    let trimmed_text = assistant_plain_text.trim();
    let fallback_reason = if trimmed_text.is_empty() {
        format!(
            "Agent paused with {} open ticket(s) remaining ({ticket_summary}).",
            open_tickets.len()
        )
    } else {
        trimmed_text.chars().take(600).collect()
    };
    let blocker = ProjectBlocker {
        id: uuid::Uuid::new_v4().to_string(),
        title: format!(
            "Input needed ({} open {})",
            open_tickets.len(),
            if open_tickets.len() == 1 {
                "ticket"
            } else {
                "tickets"
            }
        ),
        reason: fallback_reason,
        action_required:
            "Provide instructions or confirm how to proceed with the remaining tickets.".to_string(),
        questions: Vec::new(),
        options: vec!["Continue unblocked tickets now".to_string()],
        ticket_id: open_tickets.first().map(|ticket| ticket.identifier.clone()),
    };
    let _ = host.raise_blocker(blocker).await;
    PlainTextExitAction::AutoBlocked
}

async fn run_tracked_tool_batch(
    calls: &[PlannedToolCall],
    phase: ProjectPhase,
    spec: Option<&ProjectSpec>,
    tool_context: &ToolContext,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Vec<crate::daemon::tools::ToolExecutionResult> {
    let can_run_in_parallel = calls.len() > 1
        && calls
            .iter()
            .all(|call| is_parallelizable_subagent_tool(&call.name));
    if can_run_in_parallel {
        let futures = calls
            .iter()
            .map(|call| run_tracked_tool(call, phase, spec, tool_context, event_tx));
        return join_all(futures).await;
    }
    let mut results = Vec::with_capacity(calls.len());
    for call in calls {
        results.push(run_tracked_tool(call, phase, spec, tool_context, event_tx).await);
    }
    results
}

async fn run_tracked_tool(
    call: &PlannedToolCall,
    phase: ProjectPhase,
    spec: Option<&ProjectSpec>,
    tool_context: &ToolContext,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> crate::daemon::tools::ToolExecutionResult {
    if let Some(parse_error) = call.parse_error.as_deref() {
        return crate::daemon::tools::ToolExecutionResult {
            output: format!(
                "Tool call arguments JSON was invalid or truncated: {parse_error}. Retry with smaller or valid arguments."
            ),
            is_error: true,
        };
    }
    let summary = summarize_tool_call(&call.name, &call.args);
    let _ = event_tx.send(AgentStreamEvent::ToolStarted {
        id: call.id.clone(),
        name: call.name.clone(),
        summary,
    });
    let execution = execute_tool(&call.name, &call.args, phase, spec, tool_context).await;
    let _ = event_tx.send(AgentStreamEvent::ToolFinished {
        id: call.id.clone(),
        output: execution.output.clone(),
        is_error: execution.is_error,
    });
    execution
}

enum AnthropicBlockBuilder {
    Text(String),
    Thinking {
        thinking: String,
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
        raw_json: String,
    },
}

async fn consume_anthropic_sse(
    response: reqwest::Response,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<AnthropicSseOutput, StreamFailure> {
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut blocks: Vec<AnthropicBlockBuilder> = Vec::new();
    let mut active_slot: Option<usize> = None;
    let mut stop_reason: Option<String> = None;
    let mut emitted_output = false;

    while let Some(chunk_result) = stream.next().await {
        let bytes = chunk_result.map_err(|error| StreamFailure {
            message: format!("stream read error: {error}"),
            retryable: true,
            emitted_output,
        })?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(newline_index) = buffer.find('\n') {
            let line = buffer[..newline_index].trim().to_string();
            buffer.drain(..=newline_index);
            if let Some(data) = line.strip_prefix("data:") {
                let payload = data.trim();
                if payload.is_empty() || payload == "[DONE]" {
                    continue;
                }
                let Ok(json_value) = serde_json::from_str::<Value>(payload) else {
                    continue;
                };
                let event_type = json_value.get("type").and_then(Value::as_str).unwrap_or("");
                match event_type {
                    "content_block_start" => {
                        if let Some(block) = json_value.get("content_block") {
                            match block.get("type").and_then(Value::as_str) {
                                Some("tool_use") => {
                                    let id = block
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tool-call")
                                        .to_string();
                                    let name = block
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    blocks.push(AnthropicBlockBuilder::ToolUse {
                                        id,
                                        name,
                                        raw_json: String::new(),
                                    });
                                    active_slot = Some(blocks.len() - 1);
                                }
                                Some("thinking") => {
                                    blocks.push(AnthropicBlockBuilder::Thinking {
                                        thinking: String::new(),
                                        signature: String::new(),
                                    });
                                    active_slot = Some(blocks.len() - 1);
                                }
                                Some("redacted_thinking") => {
                                    let data = block
                                        .get("data")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    blocks.push(AnthropicBlockBuilder::RedactedThinking { data });
                                    active_slot = Some(blocks.len() - 1);
                                }
                                Some("text") => {
                                    blocks.push(AnthropicBlockBuilder::Text(String::new()));
                                    active_slot = Some(blocks.len() - 1);
                                }
                                _ => {
                                    active_slot = None;
                                }
                            }
                        }
                    }
                    "content_block_delta" => {
                        if let Some(delta) = json_value.get("delta") {
                            match delta.get("type").and_then(Value::as_str) {
                                Some("text_delta") => {
                                    if let Some(text) = delta.get("text").and_then(Value::as_str)
                                        && !text.is_empty()
                                    {
                                        if let Some(slot) = active_slot
                                            && let Some(AnthropicBlockBuilder::Text(buf)) =
                                                blocks.get_mut(slot)
                                        {
                                            buf.push_str(text);
                                        }
                                        let _ = event_tx
                                            .send(AgentStreamEvent::TextDelta(text.to_string()));
                                        emitted_output = true;
                                    }
                                }
                                Some("thinking_delta") => {
                                    if let Some(thought) =
                                        delta.get("thinking").and_then(Value::as_str)
                                        && !thought.is_empty()
                                    {
                                        if let Some(slot) = active_slot
                                            && let Some(AnthropicBlockBuilder::Thinking {
                                                thinking,
                                                ..
                                            }) = blocks.get_mut(slot)
                                        {
                                            thinking.push_str(thought);
                                        }
                                        let _ = event_tx.send(AgentStreamEvent::ThinkingDelta(
                                            thought.to_string(),
                                        ));
                                        emitted_output = true;
                                    }
                                }
                                Some("signature_delta") => {
                                    if let Some(sig) =
                                        delta.get("signature").and_then(Value::as_str)
                                        && let Some(slot) = active_slot
                                        && let Some(AnthropicBlockBuilder::Thinking {
                                            signature,
                                            ..
                                        }) = blocks.get_mut(slot)
                                    {
                                        signature.push_str(sig);
                                    }
                                }
                                Some("input_json_delta") => {
                                    if let Some(slot) = active_slot
                                        && let Some(AnthropicBlockBuilder::ToolUse {
                                            raw_json, ..
                                        }) = blocks.get_mut(slot)
                                        && let Some(partial) =
                                            delta.get("partial_json").and_then(Value::as_str)
                                    {
                                        raw_json.push_str(partial);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "content_block_stop" => {
                        active_slot = None;
                    }
                    "message_delta" => {
                        if let Some(reason) = json_value
                            .get("delta")
                            .and_then(|delta| delta.get("stop_reason"))
                            .and_then(Value::as_str)
                        {
                            stop_reason = Some(reason.to_string());
                        }
                    }
                    "error" => {
                        let error_type = json_value
                            .get("error")
                            .and_then(|err| err.get("type"))
                            .and_then(Value::as_str)
                            .unwrap_or("api_error");
                        let error_message = json_value
                            .get("error")
                            .and_then(|err| err.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or("Anthropic stream returned an error");
                        let retryable = matches!(
                            error_type,
                            "overloaded_error" | "rate_limit_error" | "api_error"
                        );
                        return Err(StreamFailure {
                            message: format!("Anthropic stream {error_type}: {error_message}"),
                            retryable,
                            emitted_output,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    let mut assistant_blocks = Vec::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        match block {
            AnthropicBlockBuilder::Text(text) if !text.is_empty() => {
                assistant_blocks.push(json!({ "type": "text", "text": text }));
            }
            AnthropicBlockBuilder::Thinking {
                thinking,
                signature,
            } if !signature.is_empty() => {
                assistant_blocks.push(json!({
                    "type": "thinking",
                    "thinking": thinking,
                    "signature": signature,
                }));
            }
            AnthropicBlockBuilder::RedactedThinking { data } if !data.is_empty() => {
                assistant_blocks.push(json!({
                    "type": "redacted_thinking",
                    "data": data,
                }));
            }
            AnthropicBlockBuilder::ToolUse { id, name, raw_json } => {
                let (args, parse_error) = if raw_json.trim().is_empty() {
                    (json!({}), None)
                } else {
                    match serde_json::from_str::<Value>(&raw_json) {
                        Ok(parsed) => (parsed, None),
                        Err(error) => (json!({}), Some(error.to_string())),
                    }
                };
                assistant_blocks.push(json!({
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": args,
                }));
                tool_calls.push(PlannedToolCall {
                    id,
                    name,
                    args,
                    parse_error,
                });
            }
            _ => {}
        }
    }
    Ok(AnthropicSseOutput {
        assistant_blocks,
        tool_calls,
        stop_reason,
    })
}

async fn consume_openai_sse(
    response: reqwest::Response,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<(String, Vec<PlannedToolCall>), String> {
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut full_text = String::new();
    let mut tool_calls = Vec::new();

    while let Some(chunk_result) = stream.next().await {
        let bytes = chunk_result.map_err(|error| format!("stream read error: {error}"))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(newline_index) = buffer.find('\n') {
            let line = buffer[..newline_index].trim().to_string();
            buffer.drain(..=newline_index);
            if let Some(data) = line.strip_prefix("data:") {
                let payload = data.trim();
                if payload.is_empty() || payload == "[DONE]" {
                    continue;
                }
                let Ok(json_value) = serde_json::from_str::<Value>(payload) else {
                    continue;
                };
                let event_type = json_value.get("type").and_then(Value::as_str).unwrap_or("");
                match event_type {
                    "response.output_text.delta" => {
                        if let Some(delta) = json_value.get("delta").and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            full_text.push_str(delta);
                            let _ = event_tx.send(AgentStreamEvent::TextDelta(delta.to_string()));
                        }
                    }
                    "response.reasoning_summary_text.delta" => {
                        if let Some(delta) = json_value.get("delta").and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            let _ =
                                event_tx.send(AgentStreamEvent::ThinkingDelta(delta.to_string()));
                        }
                    }
                    "response.reasoning_summary_part.done" => {
                        let _ = event_tx.send(AgentStreamEvent::ThinkingDelta("\n".to_string()));
                    }
                    "response.output_item.done" => {
                        if let Some(item) = json_value.get("item")
                            && item.get("type").and_then(Value::as_str) == Some("function_call")
                        {
                            let call_id = item
                                .get("call_id")
                                .or_else(|| item.get("id"))
                                .and_then(Value::as_str)
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("call-{}", uuid::Uuid::new_v4()));
                            let name = item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let raw_args = item
                                .get("arguments")
                                .and_then(Value::as_str)
                                .unwrap_or("{}");
                            let args = serde_json::from_str::<Value>(raw_args)
                                .unwrap_or_else(|_| json!({}));
                            tool_calls.push(PlannedToolCall {
                                id: call_id,
                                name,
                                args,
                                parse_error: None,
                            });
                        }
                    }
                    "error" => {
                        let message = json_value
                            .get("error")
                            .and_then(|err| err.get("message"))
                            .and_then(Value::as_str)
                            .or_else(|| json_value.get("message").and_then(Value::as_str))
                            .unwrap_or("OpenAI stream returned an error");
                        return Err(format!("OpenAI stream error: {message}"));
                    }
                    "response.failed" => {
                        let message = json_value
                            .get("response")
                            .and_then(|resp| resp.get("error"))
                            .and_then(|err| err.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or("OpenAI response failed");
                        return Err(format!("OpenAI response failed: {message}"));
                    }
                    _ => {}
                }
            }
        }
    }

    Ok((full_text, tool_calls))
}

async fn consume_vertex_sse(
    response: reqwest::Response,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<(Vec<Value>, Vec<PlannedToolCall>), String> {
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut model_parts: Vec<Value> = Vec::new();
    let mut tool_calls: Vec<PlannedToolCall> = Vec::new();

    while let Some(chunk_result) = stream.next().await {
        let bytes = chunk_result.map_err(|error| format!("stream read error: {error}"))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(newline_index) = buffer.find('\n') {
            let line = buffer[..newline_index].trim().to_string();
            buffer.drain(..=newline_index);
            if let Some(data) = line.strip_prefix("data:") {
                let payload = data.trim();
                if payload.is_empty() || payload == "[DONE]" {
                    continue;
                }
                let Ok(json_value) = serde_json::from_str::<Value>(payload) else {
                    continue;
                };
                if let Some(error_obj) = json_value.get("error") {
                    let message = error_obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Vertex stream returned an error");
                    return Err(format!("Vertex AI stream error: {message}"));
                }
                let Some(parts) = json_value
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|candidates| candidates.first())
                    .and_then(|candidate| candidate.get("content"))
                    .and_then(|content| content.get("parts"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for part in parts {
                    if let Some(function_call) = part.get("functionCall") {
                        let name = function_call
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let args = function_call
                            .get("args")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        let id = format!("gemini-call-{}", uuid::Uuid::new_v4());
                        model_parts.push(part.clone());
                        tool_calls.push(PlannedToolCall {
                            id,
                            name,
                            args,
                            parse_error: None,
                        });
                        continue;
                    }
                    let is_thought = part.get("thought").and_then(Value::as_bool) == Some(true);
                    if is_thought {
                        if let Some(thought_text) = part.get("text").and_then(Value::as_str)
                            && !thought_text.is_empty()
                        {
                            let _ = event_tx
                                .send(AgentStreamEvent::ThinkingDelta(thought_text.to_string()));
                        }
                        if part.get("thoughtSignature").is_some() {
                            model_parts.push(part.clone());
                        }
                        continue;
                    }
                    if let Some(text) = part.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        model_parts.push(part.clone());
                        let _ = event_tx.send(AgentStreamEvent::TextDelta(text.to_string()));
                    }
                }
            }
        }
    }

    Ok((model_parts, tool_calls))
}

#[derive(Default)]
struct OpenAiCompatToolCallAccumulator {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct OpenAiCompatSseState {
    full_text: String,
    tool_calls: BTreeMap<usize, OpenAiCompatToolCallAccumulator>,
}

fn apply_openai_compat_sse_chunk(
    payload: &str,
    state: &mut OpenAiCompatSseState,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<(), String> {
    let Ok(json_value) = serde_json::from_str::<Value>(payload) else {
        return Ok(());
    };
    if let Some(error_obj) = json_value.get("error") {
        let message = error_obj
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| error_obj.as_str())
            .unwrap_or("OpenAI-compatible stream returned an error");
        return Err(format!("OpenAI-compatible stream error: {message}"));
    }
    let Some(delta) = json_value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("delta"))
    else {
        return Ok(());
    };
    if let Some(reasoning) = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(Value::as_str)
        && !reasoning.is_empty()
    {
        let _ = event_tx.send(AgentStreamEvent::ThinkingDelta(reasoning.to_string()));
    }
    if let Some(content) = delta.get("content").and_then(Value::as_str)
        && !content.is_empty()
    {
        state.full_text.push_str(content);
        let _ = event_tx.send(AgentStreamEvent::TextDelta(content.to_string()));
    }
    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for (fallback_index, call_delta) in calls.iter().enumerate() {
            let slot_index = call_delta
                .get("index")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(fallback_index);
            let entry = state.tool_calls.entry(slot_index).or_default();
            if let Some(id) = call_delta.get("id").and_then(Value::as_str)
                && !id.is_empty()
            {
                entry.id = id.to_string();
            }
            if let Some(function_obj) = call_delta.get("function") {
                if let Some(name) = function_obj.get("name").and_then(Value::as_str)
                    && !name.is_empty()
                {
                    entry.name.push_str(name);
                }
                if let Some(args_fragment) = function_obj.get("arguments").and_then(Value::as_str) {
                    entry.arguments.push_str(args_fragment);
                }
            }
        }
    }
    Ok(())
}

fn finalize_openai_compat_tool_calls(
    accumulated: BTreeMap<usize, OpenAiCompatToolCallAccumulator>,
) -> Vec<PlannedToolCall> {
    accumulated
        .into_values()
        .filter(|entry| !entry.name.trim().is_empty())
        .map(|entry| {
            let call_id = if entry.id.trim().is_empty() {
                format!("compat-call-{}", uuid::Uuid::new_v4())
            } else {
                entry.id
            };
            let trimmed_args = entry.arguments.trim();
            let (args, parse_error) = if trimmed_args.is_empty() {
                (json!({}), None)
            } else {
                match serde_json::from_str::<Value>(trimmed_args) {
                    Ok(parsed) => (parsed, None),
                    Err(error) => (
                        json!({}),
                        Some(format!("invalid tool arguments JSON: {error}")),
                    ),
                }
            };
            PlannedToolCall {
                id: call_id,
                name: entry.name,
                args,
                parse_error,
            }
        })
        .collect()
}

async fn consume_openai_compatible_sse(
    response: reqwest::Response,
    event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<(String, Vec<PlannedToolCall>), String> {
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut state = OpenAiCompatSseState::default();

    while let Some(chunk_result) = stream.next().await {
        let bytes = chunk_result.map_err(|error| format!("stream read error: {error}"))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(newline_index) = buffer.find('\n') {
            let line = buffer[..newline_index].trim().to_string();
            buffer.drain(..=newline_index);
            if let Some(data) = line.strip_prefix("data:") {
                let payload = data.trim();
                if payload.is_empty() || payload == "[DONE]" {
                    continue;
                }
                apply_openai_compat_sse_chunk(payload, &mut state, event_tx)?;
            }
        }
    }

    Ok((
        state.full_text,
        finalize_openai_compat_tool_calls(state.tool_calls),
    ))
}

fn extract_openai_compat_message_text(parsed: &Value) -> String {
    let Some(content) = parsed
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
    else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    if let Some(parts) = content.as_array() {
        let mut combined = String::new();
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                combined.push_str(text);
            }
        }
        return combined;
    }
    String::new()
}

#[cfg(test)]
fn parse_anthropic_sse_delta(payload: &str) -> Option<String> {
    let json: Value = serde_json::from_str(payload).ok()?;
    if json.get("type")?.as_str()? == "content_block_delta" {
        let delta = json.get("delta")?;
        if delta.get("type")?.as_str()? == "text_delta" {
            return delta.get("text")?.as_str().map(ToString::to_string);
        }
    }
    None
}

#[cfg(test)]
fn parse_openai_sse_delta(payload: &str) -> Option<String> {
    let json: Value = serde_json::from_str(payload).ok()?;
    if json.get("type")?.as_str()? == "response.output_text.delta" {
        return json.get("delta")?.as_str().map(ToString::to_string);
    }
    None
}

#[cfg(test)]
fn parse_vertex_sse_delta(payload: &str) -> Option<String> {
    let json: Value = serde_json::from_str(payload).ok()?;
    let parts = json
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;
    let mut combined = String::new();
    for part in parts {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            combined.push_str(text);
        }
    }
    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_deltas_for_all_three_providers() {
        let anthropic_event = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello from Claude"}}"#;
        assert_eq!(
            parse_anthropic_sse_delta(anthropic_event).as_deref(),
            Some("Hello from Claude")
        );

        let openai_event = r#"{"type":"response.output_text.delta","delta":"Hello from GPT"}"#;
        assert_eq!(
            parse_openai_sse_delta(openai_event).as_deref(),
            Some("Hello from GPT")
        );

        let vertex_event = r#"{"candidates":[{"content":{"role":"model","parts":[{"thought":true,"text":"thinking"},{"text":"Hello from Gemini"}]}}]}"#;
        assert_eq!(
            parse_vertex_sse_delta(vertex_event).as_deref(),
            Some("Hello from Gemini")
        );
    }

    #[test]
    fn builds_expected_wif_exchange_payloads() {
        let anthropic_cfg = AnthropicWifConfig {
            federation_rule_id: "fdrl_example".to_string(),
            organization_id: "org_example".to_string(),
            workspace_id: "wrkspc_example".to_string(),
            ..AnthropicWifConfig::default()
        };
        let anthropic_payload =
            build_anthropic_exchange_request(&anthropic_cfg, "jwt-assertion".to_string());
        let anthropic_json = serde_json::to_value(anthropic_payload).unwrap();
        assert_eq!(
            anthropic_json["grant_type"],
            "urn:ietf:params:oauth:grant-type:jwt-bearer"
        );
        assert_eq!(anthropic_json["federation_rule_id"], "fdrl_example");
        assert_eq!(anthropic_json["organization_id"], "org_example");

        let openai_cfg = OpenAiWifConfig {
            identity_provider_id: "idp_example".to_string(),
            service_account_id: "user-example".to_string(),
            ..OpenAiWifConfig::default()
        };
        let openai_payload = build_openai_exchange_request(&openai_cfg, "jwt-subject".to_string());
        let openai_json = serde_json::to_value(openai_payload).unwrap();
        assert_eq!(
            openai_json["grant_type"],
            "urn:ietf:params:oauth:grant-type:token-exchange"
        );
        assert_eq!(openai_json["identity_provider_id"], "idp_example");
        assert_eq!(openai_json["service_account_id"], "user-example");
    }

    #[test]
    fn configures_adaptive_thinking_and_strips_on_phase_change() {
        assert_eq!(
            anthropic_thinking_config("claude-next-5-6"),
            Some(json!({ "type": "adaptive", "display": "summarized" }))
        );
        assert_eq!(
            anthropic_thinking_config("claude-sonnet-4-6"),
            Some(json!({ "type": "adaptive" }))
        );
        assert_eq!(anthropic_thinking_config("claude-3-7-sonnet"), None);

        let mut messages = vec![
            json!({
                "role": "assistant",
                "content": [
                    { "type": "thinking", "thinking": "plan", "signature": "sig" },
                    { "type": "redacted_thinking", "data": "abc" },
                    { "type": "tool_use", "id": "tool_1", "name": "project_finalize_scope", "input": {} }
                ]
            }),
            json!({
                "role": "user",
                "content": [
                    { "type": "tool_result", "tool_use_id": "tool_1", "content": "ok" }
                ]
            }),
        ];
        strip_anthropic_thinking_blocks(&mut messages);
        let remaining = messages[0]["content"].as_array().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0]["type"], "tool_use");
    }

    #[test]
    fn classifies_retryable_statuses_and_respects_retry_after() {
        assert!(is_retryable_status(reqwest::StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_status(reqwest::StatusCode::BAD_GATEWAY));
        assert!(is_retryable_status(
            reqwest::StatusCode::from_u16(529).unwrap()
        ));
        assert!(!is_retryable_status(reqwest::StatusCode::BAD_REQUEST));
        assert_eq!(retry_delay(0, Some("7")), Duration::from_secs(7));
        assert_eq!(retry_delay(0, Some("999")), Duration::from_secs(30));
        assert_eq!(retry_delay(0, None), Duration::from_secs(1));
        assert_eq!(retry_delay(2, None), Duration::from_secs(4));
    }

    struct RecordingBlockerHost {
        raised: tokio::sync::Mutex<Vec<ProjectBlocker>>,
    }

    impl crate::daemon::tools::SubagentHost for RecordingBlockerHost {
        fn spawn_and_run(
            &self,
            _name: String,
            _kind: crate::state::SubagentKind,
            _task: String,
            _role_prompt: String,
            _model_id: Option<String>,
            _template_id: Option<String>,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn message_subagent(
            &self,
            _id_or_name: String,
            _message: String,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn list_subagents(&self) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("[]".to_string()) })
        }

        fn remove_subagent(
            &self,
            _id_or_name: String,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn project_phase_and_spec(
            &self,
        ) -> crate::daemon::tools::BoxFuture<'_, (ProjectPhase, Option<ProjectSpec>)> {
            Box::pin(async { (ProjectPhase::Executing, None) })
        }

        fn project_pipeline(
            &self,
        ) -> crate::daemon::tools::BoxFuture<'_, crate::state::ProjectPipelineState> {
            Box::pin(async { crate::state::ProjectPipelineState::default() })
        }

        fn mark_brain_recalled(&self) -> crate::daemon::tools::BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn record_ticket_evidence(
            &self,
            _ticket_id: String,
            _worker_id: String,
        ) -> crate::daemon::tools::BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn finalize_scope(
            &self,
            _spec: ProjectSpec,
            _project_name: Option<String>,
            _tickets: Vec<crate::protocol::CreateTicketRequest>,
            _repo_rules_summary: Option<String>,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn start_review(
            &self,
            _summary: String,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn run_cross_model_review(
            &self,
            _diff_context: String,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn prepare_pr_stack(
            &self,
            _slices: Vec<crate::daemon::safeguards::PrStackSliceSpec>,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn publish_pr_stack(&self) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn mark_project_completed(
            &self,
            _summary: String,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn raise_blocker(
            &self,
            blocker: ProjectBlocker,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
            Box::pin(async move {
                self.raised.lock().await.push(blocker);
                Ok("blocked".to_string())
            })
        }

        fn subagent_templates(
            &self,
        ) -> crate::daemon::tools::BoxFuture<'_, Vec<crate::state::SubagentTemplate>> {
            Box::pin(async { crate::state::default_subagent_templates() })
        }
    }

    #[tokio::test]
    async fn exit_gate_nudges_and_auto_blocks_when_open_tickets_remain() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-exit-gate-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let host = std::sync::Arc::new(RecordingBlockerHost {
            raised: tokio::sync::Mutex::new(Vec::new()),
        });
        let context = ToolContext {
            cwd: temp_dir.clone(),
            data_dir: temp_dir.clone(),
            active_project_id: "project-test".to_string(),
            active_repo_id: "buster".to_string(),
            integrations: crate::config::IntegrationsConfig::default(),
            access_level: crate::state::AccessLevel::FullAccess,
            task_mode: TaskMode::Coding,
            selected_pattern: None,
            role_prompt: None,
            subagent_host: Some(host.clone()),
        };

        let mut nudges = 0;
        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Scoping,
                &context,
                "Which bundle ID?",
                &mut nudges
            )
            .await,
            PlainTextExitAction::ContinueWithPrompt(_)
        ));
        nudges = MAX_PLAIN_TEXT_NUDGES;
        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Scoping,
                &context,
                "Which bundle ID?",
                &mut nudges
            )
            .await,
            PlainTextExitAction::AutoBlocked
        ));
        assert_eq!(host.raised.lock().await.len(), 1);
        host.raised.lock().await.clear();
        nudges = 0;
        assert!(matches!(
            enforce_orchestrator_exit_gate(ProjectPhase::Executing, &context, "hi", &mut nudges)
                .await,
            PlainTextExitAction::AllowExit
        ));

        views::create_local_ticket(
            &temp_dir,
            crate::protocol::CreateTicketRequest {
                title: "Build stop endpoint".to_string(),
                description: String::new(),
                project_id: Some("project-test".to_string()),
            },
            "project-test",
        );

        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &context,
                "Reply commit ok",
                &mut nudges
            )
            .await,
            PlainTextExitAction::ContinueWithPrompt(_)
        ));
        assert_eq!(nudges, 1);

        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &context,
                "Reply commit ok",
                &mut nudges
            )
            .await,
            PlainTextExitAction::ContinueWithPrompt(_)
        ));
        assert_eq!(nudges, 2);

        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &context,
                "Need Xcode installed",
                &mut nudges
            )
            .await,
            PlainTextExitAction::AutoBlocked
        ));
        let raised = host.raised.lock().await;
        assert_eq!(raised.len(), 1);
        assert!(raised[0].reason.contains("Need Xcode installed"));
        assert_eq!(raised[0].ticket_id.as_deref(), Some("BUS-1"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn fast_answer_skips_exit_gates_and_analysis_nudges_once_for_pattern_save() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-mode-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let host = std::sync::Arc::new(RecordingBlockerHost {
            raised: tokio::sync::Mutex::new(Vec::new()),
        });
        let fast_ctx = ToolContext {
            cwd: temp_dir.clone(),
            data_dir: temp_dir.clone(),
            active_project_id: "project-fast".to_string(),
            active_repo_id: "buster".to_string(),
            integrations: crate::config::IntegrationsConfig::default(),
            access_level: crate::state::AccessLevel::FullAccess,
            task_mode: TaskMode::FastAnswer,
            selected_pattern: None,
            role_prompt: None,
            subagent_host: Some(host.clone()),
        };
        let mut nudges = 0;
        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &fast_ctx,
                "Port 7842",
                &mut nudges
            )
            .await,
            PlainTextExitAction::AllowExit
        ));
        assert_eq!(nudges, 0);

        let analysis_ctx = ToolContext {
            task_mode: TaskMode::Analysis,
            ..fast_ctx
        };
        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &analysis_ctx,
                "Analysis complete",
                &mut nudges
            )
            .await,
            PlainTextExitAction::ContinueWithPrompt(_)
        ));
        assert_eq!(nudges, 1);
        assert!(matches!(
            enforce_orchestrator_exit_gate(
                ProjectPhase::Executing,
                &analysis_ctx,
                "Analysis complete",
                &mut nudges
            )
            .await,
            PlainTextExitAction::AllowExit
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn resolves_static_secrets_in_expected_precedence_order() {
        let resolved_direct = resolve_static_secret_with_env(
            Some("sk-direct"),
            Some("CUSTOM_ENV"),
            &["FALLBACK_ENV"],
            |name| match name {
                "CUSTOM_ENV" => Some("sk-custom".to_string()),
                "FALLBACK_ENV" => Some("sk-fallback".to_string()),
                _ => None,
            },
        );
        assert_eq!(resolved_direct.as_deref(), Some("sk-direct"));

        let resolved_custom_env = resolve_static_secret_with_env(
            Some("   "),
            Some("CUSTOM_ENV"),
            &["FALLBACK_ENV"],
            |name| match name {
                "CUSTOM_ENV" => Some("sk-custom".to_string()),
                "FALLBACK_ENV" => Some("sk-fallback".to_string()),
                _ => None,
            },
        );
        assert_eq!(resolved_custom_env.as_deref(), Some("sk-custom"));

        let resolved_fallback =
            resolve_static_secret_with_env(None, Some("MISSING_ENV"), &["FALLBACK_ENV"], |name| {
                match name {
                    "FALLBACK_ENV" => Some("sk-fallback".to_string()),
                    _ => None,
                }
            });
        assert_eq!(resolved_fallback.as_deref(), Some("sk-fallback"));
    }

    #[tokio::test]
    async fn resolves_provider_auth_modes_and_per_model_overrides() {
        let mut wif_config = WifConfig::default();
        wif_config.anthropic.api_key = Some("sk-ant-provider".to_string());
        wif_config.openai.api_key = Some("sk-openai-provider".to_string());
        wif_config.gemini_api.api_key = Some("gemini-key-123".to_string());
        let client = WifClient::new(wif_config);

        let anthropic_model = ModelDefinition::simple(
            "claude",
            "Claude",
            WifProviderKind::Anthropic,
            "claude-sonnet-4-6",
        );
        let anthropic_auth = client
            .resolve_anthropic_auth(&anthropic_model)
            .await
            .unwrap();
        assert_eq!(
            anthropic_auth,
            ResolvedAnthropicAuth {
                auth: RequestAuth::Header {
                    name: "x-api-key".to_string(),
                    value: "sk-ant-provider".to_string(),
                },
                include_oauth_beta: false,
                is_wif: false,
            }
        );

        let mut bearer_model = anthropic_model.clone();
        bearer_model.bearer_token = Some("oauth-token-xyz".to_string());
        let bearer_auth = client.resolve_anthropic_auth(&bearer_model).await.unwrap();
        assert_eq!(
            bearer_auth,
            ResolvedAnthropicAuth {
                auth: RequestAuth::Bearer("oauth-token-xyz".to_string()),
                include_oauth_beta: true,
                is_wif: false,
            }
        );

        let mut azure_openai_model =
            ModelDefinition::simple("gpt", "GPT", WifProviderKind::OpenAi, "gpt-5.4");
        azure_openai_model.api_key_header = Some("api-key".to_string());
        let openai_auth = client
            .resolve_openai_auth(&azure_openai_model)
            .await
            .unwrap();
        assert_eq!(
            openai_auth,
            ResolvedOpenAiAuth {
                auth: RequestAuth::Header {
                    name: "api-key".to_string(),
                    value: "sk-openai-provider".to_string(),
                },
                is_wif: false,
            }
        );

        let gemini_model = ModelDefinition::simple(
            "gemini",
            "Gemini",
            WifProviderKind::GeminiApi,
            "gemini-2.5-pro",
        );
        let gemini_auth = client.resolve_gemini_api_auth(&gemini_model).await.unwrap();
        assert_eq!(
            gemini_auth,
            RequestAuth::Header {
                name: "x-goog-api-key".to_string(),
                value: "gemini-key-123".to_string(),
            }
        );

        let local_ollama_model = ModelDefinition::simple(
            "llama",
            "Llama",
            WifProviderKind::OpenAiCompatible,
            "llama3.3",
        );
        let mut no_auth_model = local_ollama_model.clone();
        no_auth_model.auth_mode = AuthMode::None;
        let ollama_auth = client
            .resolve_openai_compatible_auth(&no_auth_model)
            .await
            .unwrap();
        assert_eq!(ollama_auth, RequestAuth::None);

        assert_eq!(
            vertex_gemini_endpoint(
                "https://aiplatform.googleapis.com",
                "",
                "global",
                "gemini-2.5-pro",
                &RequestAuth::Header {
                    name: "x-goog-api-key".to_string(),
                    value: "key".to_string(),
                },
                false
            )
            .unwrap(),
            "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-2.5-pro:generateContent"
        );

        let mut command_model = local_ollama_model.clone();
        command_model.api_key_command = Some("printf 'sk-from-cmd'".to_string());
        let command_auth = client
            .resolve_openai_compatible_auth(&command_model)
            .await
            .unwrap();
        assert_eq!(command_auth, RequestAuth::Bearer("sk-from-cmd".to_string()));
    }

    #[test]
    fn parses_openai_compatible_sse_text_reasoning_and_tool_calls() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let mut state = OpenAiCompatSseState::default();

        apply_openai_compat_sse_chunk(
            r#"{"choices":[{"delta":{"reasoning_content":"Checking files..."}}]}"#,
            &mut state,
            &event_tx,
        )
        .unwrap();
        apply_openai_compat_sse_chunk(
            r#"{"choices":[{"delta":{"content":"Working on it"}}]}"#,
            &mut state,
            &event_tx,
        )
        .unwrap();
        apply_openai_compat_sse_chunk(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{\"path\":"}}]}}]}"#,
            &mut state,
            &event_tx,
        )
        .unwrap();
        apply_openai_compat_sse_chunk(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"src/main.rs\"}"}}]}}]}"#,
            &mut state,
            &event_tx,
        )
        .unwrap();

        assert_eq!(state.full_text, "Working on it");
        let calls = finalize_openai_compat_tool_calls(state.tool_calls);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].args["path"], "src/main.rs");
        assert!(calls[0].parse_error.is_none());

        let mut saw_thinking = false;
        let mut saw_text = false;
        while let Ok(event) = event_rx.try_recv() {
            match event {
                AgentStreamEvent::ThinkingDelta(text) if text == "Checking files..." => {
                    saw_thinking = true;
                }
                AgentStreamEvent::TextDelta(text) if text == "Working on it" => {
                    saw_text = true;
                }
                _ => {}
            }
        }
        assert!(saw_thinking);
        assert!(saw_text);
        assert_eq!(
            openai_compatible_chat_endpoint("https://openrouter.ai/api/v1/"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(
            openai_compatible_chat_endpoint(
                "https://example.openai.azure.com/openai/deployments/gpt/chat/completions?api-version=2024-10-21"
            ),
            "https://example.openai.azure.com/openai/deployments/gpt/chat/completions?api-version=2024-10-21"
        );
    }
}
