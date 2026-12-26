use serde::{Deserialize, Serialize};

use crate::state::{
    AccessLevel, AnalysisPattern, ModelProfile, ProjectPhase, ReasoningEffort, SubagentKind,
    SubagentTemplate, TaskMode, WorkspaceState,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSummary {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleStatus {
    pub available: bool,
    pub running: bool,
    pub backend_state: String,
    pub tailscale_ipv4: Option<String>,
    pub dns_name: Option<String>,
    pub owner_login: Option<String>,
    pub allowed_logins: Vec<String>,
    pub bound_addresses: Vec<String>,
    pub serve_command: Option<String>,
}

impl Default for TailscaleStatus {
    fn default() -> Self {
        Self {
            available: false,
            running: false,
            backend_state: "Disconnected".to_string(),
            tailscale_ipv4: None,
            dns_name: None,
            owner_login: None,
            allowed_logins: Vec::new(),
            bound_addresses: Vec::new(),
            serve_command: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthSource {
    LocalToken,
    TailscaleDirect,
    TailscaleServe,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatedPeer {
    pub source: AuthSource,
    pub login: String,
    pub display_name: Option<String>,
    pub node_name: Option<String>,
    pub peer_ip: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub workspace: WorkspaceState,
    pub models: Vec<ModelSummary>,
    #[serde(default)]
    pub analysis_patterns: Vec<AnalysisPattern>,
    pub tailscale: TailscaleStatus,
    pub connected_clients: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub version: String,
    pub peer: AuthenticatedPeer,
    pub tailscale: TailscaleStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubmitPromptRequest {
    pub prompt: String,
    #[serde(default)]
    pub repo_id: Option<String>,
    pub project_id: Option<String>,
    pub subagent_id: Option<String>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub task_mode: Option<TaskMode>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub pattern_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetProjectGroupRequest {
    pub group: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetProjectArchivedRequest {
    pub archived: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetProjectPhaseRequest {
    pub phase: ProjectPhase,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolveProjectBlockerRequest {
    pub resolution: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubmitPromptResponse {
    pub project_id: String,
    pub subagent_id: Option<String>,
    pub message_index: usize,
    pub snapshot: WorkspaceSnapshot,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateSubagentRequest {
    pub name: String,
    pub kind: SubagentKind,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(default)]
    pub model_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateSettingsRequest {
    pub access_level: Option<AccessLevel>,
    pub model_profile: Option<ModelProfile>,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub active_model_id: Option<String>,
    #[serde(default)]
    pub subagent_templates: Option<Vec<SubagentTemplate>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ServerEvent {
    Snapshot(WorkspaceSnapshot),
    StateChanged(WorkspaceSnapshot),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubPr {
    pub number: u64,
    pub title: String,
    pub repository: String,
    pub url: String,
    pub is_draft: bool,
    pub updated_at: String,
    pub author: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GithubViewData {
    pub authored_prs: Vec<GithubPr>,
    pub review_requested_prs: Vec<GithubPr>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketStatus {
    Todo,
    InProgress,
    Done,
}

impl TicketStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Todo => Self::InProgress,
            Self::InProgress => Self::Done,
            Self::Done => Self::Todo,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketItem {
    pub id: String,
    pub identifier: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub status: TicketStatus,
    pub project_id: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateTicketRequest {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub project_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateTicketRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<TicketStatus>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TicketsViewData {
    pub tickets: Vec<TicketItem>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrainPriority {
    pub id: String,
    pub rank: u64,
    pub title: String,
    pub details: String,
    pub status: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrainEntry {
    pub id: String,
    pub title: String,
    pub source: String,
    pub tags: Vec<String>,
    pub url: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BrainViewData {
    pub total_count: usize,
    pub priorities: Vec<BrainPriority>,
    pub entries: Vec<BrainEntry>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BrainNoteResponse {
    pub id: String,
    pub title: String,
    pub content: String,
    pub source: String,
    pub tags: Vec<String>,
    pub url: String,
    pub updated_at: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentPerformanceStat {
    pub template_id: String,
    pub template_name: String,
    pub configured_model: String,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub total_tool_calls: usize,
    pub failed_tool_calls: usize,
    pub avg_duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentModificationSuggestion {
    pub action: String,
    pub template_id: String,
    pub name: String,
    pub purpose: String,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(default = "default_suggestion_kind")]
    pub default_kind: SubagentKind,
    #[serde(default)]
    pub suggested_model_id: Option<String>,
    pub rationale: String,
}

fn default_suggestion_kind() -> SubagentKind {
    SubagentKind::Temporary
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentReviewData {
    pub summary: String,
    #[serde(default)]
    pub stats: Vec<SubagentPerformanceStat>,
    #[serde(default)]
    pub suggestions: Vec<SubagentModificationSuggestion>,
    #[serde(default)]
    pub reviewed_at: String,
    pub error: Option<String>,
}
