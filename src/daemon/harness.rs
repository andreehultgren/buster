use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::config::{IntegrationsConfig, ModelDefinition};
use crate::daemon::tools::{SubagentHost, ToolContext, resolve_project_dir};
use crate::daemon::wif::{AgentStreamEvent, WifClient};
use crate::state::{AccessLevel, ChatMessage, ProjectSpec, ReasoningEffort};

#[derive(Clone)]
pub struct HarnessRunContext {
    pub project_id: String,
    pub project_path: String,
    pub data_dir: PathBuf,
    pub integrations: IntegrationsConfig,
    pub history: Vec<ChatMessage>,
    pub model: ModelDefinition,
    pub access_level: AccessLevel,
    pub reasoning_effort: ReasoningEffort,
    pub project_spec: Option<ProjectSpec>,
    pub role_prompt: Option<String>,
    pub subagent_host: Option<Arc<dyn SubagentHost>>,
}

pub async fn run_harness(
    run_context: HarnessRunContext,
    wif_client: Arc<WifClient>,
    event_tx: mpsc::UnboundedSender<AgentStreamEvent>,
) -> Result<(), String> {
    let tool_context = ToolContext {
        cwd: resolve_project_dir(&run_context.project_path),
        data_dir: run_context.data_dir,
        active_project_id: run_context.project_id,
        integrations: run_context.integrations,
        access_level: run_context.access_level,
        role_prompt: run_context.role_prompt,
        subagent_host: run_context.subagent_host,
    };
    wif_client
        .run_agent_turn(
            run_context.model.provider,
            &run_context.model.model,
            &run_context.history,
            &tool_context,
            run_context.project_spec,
            run_context.reasoning_effort,
            event_tx,
        )
        .await
}
