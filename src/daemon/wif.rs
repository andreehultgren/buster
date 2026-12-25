use std::time::{Duration, Instant};

use futures_util::{StreamExt, future::join_all};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{RwLock, mpsc};

use crate::config::{
    AnthropicWifConfig, OpenAiWifConfig, VertexAnthropicConfig, VertexGeminiConfig, WifConfig,
    WifProviderKind,
};
use crate::daemon::tools::{
    ToolContext, build_system_prompt, execute_tool, summarize_tool_call, tool_specs,
};
use crate::daemon::views;
use crate::state::{
    ChatMessage, MessageRole, ProjectBlocker, ProjectPhase, ProjectSpec, ReasoningEffort,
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
        provider: WifProviderKind,
        model: &str,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        initial_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        match provider {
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
                        if should_fallback_to_vertex_anthropic(&direct_error) =>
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
        }
    }

    pub async fn complete_single_turn_text(
        &self,
        provider: WifProviderKind,
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        match provider {
            WifProviderKind::Anthropic => {
                match self
                    .complete_anthropic_once(model, system_prompt, user_prompt)
                    .await
                {
                    Ok(text) => Ok(text),
                    Err(direct_error) if should_fallback_to_vertex_anthropic(&direct_error) => self
                        .complete_vertex_anthropic_once(model, system_prompt, user_prompt)
                        .await
                        .map_err(|vertex_error| {
                            format!("{direct_error} (Vertex fallback failed: {vertex_error})")
                        }),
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
        }
    }

    async fn complete_anthropic_once(
        &self,
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let endpoint = format!(
            "{}/v1/messages",
            self.config.anthropic.base_url.trim_end_matches('/')
        );
        let bearer = self.get_anthropic_token().await?;
        let mut body = json!({
            "model": model,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": [{ "role": "user", "content": user_prompt }],
            "output_config": { "effort": "medium" },
        });
        if let Some(thinking_config) = anthropic_thinking_config(model) {
            body["thinking"] = thinking_config;
        }
        let response = self
            .http
            .post(&endpoint)
            .header("authorization", format!("Bearer {bearer}"))
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("anthropic-beta", ANTHROPIC_OAUTH_BETA)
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
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let VertexAnthropicConfig { project, location } = &self.config.vertex_anthropic;
        let host = if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        };
        let endpoint = format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/anthropic/models/{model}:rawPredict"
        );
        let access_token = self.get_vertex_access_token().await?;
        let mut body = json!({
            "anthropic_version": VERTEX_ANTHROPIC_VERSION,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": [{ "role": "user", "content": user_prompt }],
            "output_config": { "effort": "medium" },
        });
        if let Some(thinking_config) = anthropic_thinking_config(model) {
            body["thinking"] = thinking_config;
        }
        let response = self
            .http
            .post(&endpoint)
            .header("authorization", format!("Bearer {access_token}"))
            .header("x-goog-user-project", project)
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
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let endpoint = format!(
            "{}/responses",
            self.config.openai.base_url.trim_end_matches('/')
        );
        let bearer = self.get_openai_token().await?;
        let response = self
            .http
            .post(&endpoint)
            .header("authorization", format!("Bearer {bearer}"))
            .json(&json!({
                "model": model,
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
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<String, String> {
        let VertexGeminiConfig { project, location } = &self.config.vertex_gemini;
        let host = if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        };
        let endpoint = format!(
            "{host}/v1beta1/projects/{project}/locations/{location}/publishers/google/models/{model}:generateContent"
        );
        let access_token = self.get_vertex_access_token().await?;
        let response = self
            .http
            .post(&endpoint)
            .header("authorization", format!("Bearer {access_token}"))
            .header("x-goog-user-project", project)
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

    #[allow(clippy::too_many_arguments)]
    async fn run_anthropic_loop(
        &self,
        model: &str,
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

        let endpoint = format!(
            "{}/v1/messages",
            self.config.anthropic.base_url.trim_end_matches('/')
        );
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
                "model": model,
                "max_tokens": ANTHROPIC_MAX_TOKENS,
                "cache_control": { "type": "ephemeral" },
                "system": system_prompt,
                "tools": anthropic_tools,
                "stream": true,
                "messages": messages,
                "output_config": { "effort": effort },
            });
            if let Some(thinking_config) = anthropic_thinking_config(model) {
                body["thinking"] = thinking_config;
            }

            let sse_output = self
                .run_anthropic_round_with_retries(&endpoint, &body, &event_tx)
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
        endpoint: &str,
        body: &Value,
        event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<AnthropicSseOutput, StreamFailure> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let bearer = self
                .get_anthropic_token()
                .await
                .map_err(|message| StreamFailure {
                    message,
                    retryable: false,
                    emitted_output: false,
                })?;
            let send_result = self
                .http
                .post(endpoint)
                .header("authorization", format!("Bearer {bearer}"))
                .header("anthropic-version", ANTHROPIC_VERSION)
                .header("anthropic-beta", ANTHROPIC_OAUTH_BETA)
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
                if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed_auth {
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
        model: &str,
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

        let VertexAnthropicConfig { project, location } = &self.config.vertex_anthropic;
        let host = if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        };
        let endpoint = format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/anthropic/models/{model}:streamRawPredict"
        );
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
            if let Some(thinking_config) = anthropic_thinking_config(model) {
                body["thinking"] = thinking_config;
            }

            let sse_output = self
                .run_vertex_anthropic_round_with_retries(&endpoint, project, &body, &event_tx)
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
        endpoint: &str,
        project: &str,
        body: &Value,
        event_tx: &mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<AnthropicSseOutput, StreamFailure> {
        let mut refreshed_auth = false;
        for attempt in 0..=MAX_REQUEST_RETRIES {
            let access_token = self
                .get_vertex_access_token()
                .await
                .map_err(|message| StreamFailure {
                    message,
                    retryable: false,
                    emitted_output: false,
                })?;
            let send_result = self
                .http
                .post(endpoint)
                .header("authorization", format!("Bearer {access_token}"))
                .header("x-goog-user-project", project)
                .json(body)
                .send()
                .await;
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
                if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed_auth {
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
        model: &str,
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
        let endpoint = format!(
            "{}/responses",
            self.config.openai.base_url.trim_end_matches('/')
        );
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
            let bearer = self.get_openai_token().await?;
            let response = self
                .http
                .post(&endpoint)
                .header("authorization", format!("Bearer {bearer}"))
                .json(&json!({
                    "model": model,
                    "instructions": system_prompt,
                    "input": input,
                    "tools": openai_tools,
                    "reasoning": { "effort": effort, "summary": "auto" },
                    "stream": true,
                }))
                .send()
                .await
                .map_err(|error| format!("OpenAI request failed: {error}"))?;

            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                return Err(format!("OpenAI API returned {status}: {body}"));
            }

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
        model: &str,
        history: &[ChatMessage],
        tool_context: &ToolContext,
        fallback_spec: Option<ProjectSpec>,
        reasoning_effort: ReasoningEffort,
        event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
    ) -> Result<(), String> {
        let VertexGeminiConfig { project, location } = &self.config.vertex_gemini;
        let host = if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        };
        let endpoint = format!(
            "{host}/v1beta1/projects/{project}/locations/{location}/publishers/google/models/{model}:streamGenerateContent?alt=sse"
        );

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
            let access_token = self.get_vertex_access_token().await?;
            let response = self
                .http
                .post(&endpoint)
                .header("authorization", format!("Bearer {access_token}"))
                .header("x-goog-user-project", project)
                .json(&json!({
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
                }))
                .send()
                .await
                .map_err(|error| format!("Vertex Gemini request failed: {error}"))?;

            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                return Err(format!("Vertex AI returned {status}: {body}"));
            }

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
        let token = mint_gcp_access_token(&self.http).await?;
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

async fn mint_gcp_access_token(http: &reqwest::Client) -> Result<String, String> {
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
    let (phase, live_spec, subagent_templates, repo_rules_summary) = if let Some(host) =
        tool_context.subagent_host.as_ref()
    {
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
    let system_prompt = build_system_prompt(
        &tool_context.cwd,
        tool_context.access_level,
        allow_subagents,
        phase,
        effective_spec,
        tool_context.role_prompt.as_deref(),
        &subagent_templates,
        repo_rules_summary.as_deref(),
    );
    let specs = tool_specs(tool_context.access_level, allow_subagents, phase);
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
    calls.iter().zip(executions.iter()).any(|(call, execution)| {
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
    let Some(host) = tool_context.subagent_host.as_ref() else {
        return PlainTextExitAction::AllowExit;
    };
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
        action_required: "Provide instructions or confirm how to proceed with the remaining tickets."
            .to_string(),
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
                                            raw_json,
                                            ..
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
        let anthropic_payload = build_anthropic_exchange_request(
            &anthropic_cfg,
            "jwt-assertion".to_string(),
        );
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
        let openai_payload = build_openai_exchange_request(
            &openai_cfg,
            "jwt-subject".to_string(),
        );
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

        fn publish_pr_stack(
            &self,
        ) -> crate::daemon::tools::BoxFuture<'_, Result<String, String>> {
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
        let temp_dir = std::env::temp_dir().join(format!(
            "buster-exit-gate-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let host = std::sync::Arc::new(RecordingBlockerHost {
            raised: tokio::sync::Mutex::new(Vec::new()),
        });
        let context = ToolContext {
            cwd: temp_dir.clone(),
            data_dir: temp_dir.clone(),
            active_project_id: "project-test".to_string(),
            integrations: crate::config::IntegrationsConfig::default(),
            access_level: crate::state::AccessLevel::FullAccess,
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
}
