use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolActivity {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub output: String,
    pub is_error: bool,
    pub completed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub body: String,
    #[serde(default)]
    pub thinking: String,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub tool_calls: Vec<ToolActivity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentKind {
    Temporary,
    Permanent,
}

impl SubagentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Temporary => "temp",
            Self::Permanent => "perm",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Idle,
    Running,
    Completed,
    Failed,
}

impl SubagentStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Running => "Running",
            Self::Completed => "Done",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subagent {
    pub id: String,
    pub name: String,
    pub kind: SubagentKind,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub last_duration_ms: Option<u64>,
    pub status: SubagentStatus,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPhase {
    Scoping,
    Executing,
    Reviewing,
    Stacking,
    Publishing,
    Completed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskMode {
    FastAnswer,
    Analysis,
    #[default]
    Coding,
}

impl TaskMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::FastAnswer => "Fast answer",
            Self::Analysis => "Analysis",
            Self::Coding => "Coding",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::FastAnswer => "Fast",
            Self::Analysis => "Analysis",
            Self::Coding => "Coding",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::FastAnswer => "Direct answer — no scoping, worktree, or verification",
            Self::Analysis => "Investigate & store a reusable skill/pattern for next time",
            Self::Coding => "Full pipeline — scope, subagents, review & PR stack",
        }
    }

    pub fn cta_label(self) -> &'static str {
        match self {
            Self::FastAnswer => "Get answer",
            Self::Analysis => "Run analysis",
            Self::Coding => "Start coding",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::FastAnswer => "What do you want to know?",
            Self::Analysis => "What should we analyze? (metrics, timeframe, scope...)",
            Self::Coding => "Describe the feature, bug, or refactor to build...",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisPattern {
    pub id: String,
    pub name: String,
    pub trigger: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub queries_or_commands: Vec<String>,
    #[serde(default)]
    pub caveats: Vec<String>,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub source_project_id: Option<String>,
    #[serde(default)]
    pub updated_at: String,
}

impl ProjectPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scoping => "Scoping",
            Self::Executing => "Executing",
            Self::Reviewing => "Reviewing",
            Self::Stacking => "Stacking",
            Self::Publishing => "Publishing",
            Self::Completed => "Completed",
        }
    }

    pub fn step_index(self) -> usize {
        match self {
            Self::Scoping => 0,
            Self::Executing => 1,
            Self::Reviewing => 2,
            Self::Stacking => 3,
            Self::Publishing => 4,
            Self::Completed => 5,
        }
    }
}

fn default_existing_project_phase() -> ProjectPhase {
    ProjectPhase::Executing
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessSafeguards {
    #[serde(default = "default_true")]
    pub allow_file_edits: bool,
    #[serde(default = "default_true")]
    pub allow_shell: bool,
    #[serde(default)]
    pub blocked_path_patterns: Vec<String>,
    #[serde(default)]
    pub allowed_path_prefixes: Vec<String>,
    #[serde(default)]
    pub blocked_command_patterns: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Default for HarnessSafeguards {
    fn default() -> Self {
        Self {
            allow_file_edits: true,
            allow_shell: true,
            blocked_path_patterns: Vec::new(),
            allowed_path_prefixes: Vec::new(),
            blocked_command_patterns: Vec::new(),
            notes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrStackItem {
    pub branch: String,
    pub base_branch: String,
    pub title: String,
    pub body: String,
    pub commit_sha: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub pr_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialistReviewMetric {
    pub specialist_id: String,
    pub template_id: String,
    pub model_id: String,
    pub model_name: String,
    pub findings_count: usize,
    pub blocking_count: usize,
    pub duration_ms: u64,
    pub had_error: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPipelineState {
    #[serde(default)]
    pub brain_recalled: bool,
    #[serde(default)]
    pub brain_checked_for_blocker: bool,
    #[serde(default)]
    pub repo_rules_summary: Option<String>,
    #[serde(default)]
    pub ticket_evidence: BTreeMap<String, String>,
    #[serde(default)]
    pub review_passed: bool,
    #[serde(default)]
    pub review_summary: Option<String>,
    #[serde(default)]
    pub reviewer_model: Option<String>,
    #[serde(default)]
    pub review_metrics: Vec<SpecialistReviewMetric>,
    #[serde(default)]
    pub user_review_approved: bool,
    #[serde(default)]
    pub stack_items: Vec<PrStackItem>,
    #[serde(default)]
    pub stack_verified: bool,
    #[serde(default)]
    pub user_publish_approved: bool,
    #[serde(default)]
    pub published_pr_urls: Vec<String>,
    #[serde(default)]
    pub analysis_pattern_saved: bool,
    #[serde(default)]
    pub saved_pattern_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSpec {
    pub goal: String,
    #[serde(default)]
    pub requirements: Vec<String>,
    #[serde(default)]
    pub safeguards: HarnessSafeguards,
    #[serde(default)]
    pub verification_commands: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentTemplate {
    pub id: String,
    pub name: String,
    pub purpose: String,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(default = "default_temporary_subagent_kind")]
    pub default_kind: SubagentKind,
    #[serde(default)]
    pub model_id: Option<String>,
}

fn default_temporary_subagent_kind() -> SubagentKind {
    SubagentKind::Temporary
}

pub fn default_subagent_templates() -> Vec<SubagentTemplate> {
    vec![
        SubagentTemplate {
            id: "scout".to_string(),
            name: "Scout".to_string(),
            purpose: "Read-heavy codebase exploration, dependency discovery, and locating files before changes".to_string(),
            role_prompt: "Explore the codebase thoroughly, gather exact file paths and facts, and report concisely without making unnecessary edits.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
        SubagentTemplate {
            id: "implementer".to_string(),
            name: "Implementer".to_string(),
            purpose: "Focused feature implementation, bug fixes, and targeted code edits for a ticket".to_string(),
            role_prompt: "Implement the assigned change cleanly inside the shared worktree, run focused checks, and return a concise summary of files changed and test output.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
        SubagentTemplate {
            id: "reviewer".to_string(),
            name: "Reviewer".to_string(),
            purpose: "Default Dragonfly reviewer for correctness, simplification, and deployment edge-case audits".to_string(),
            role_prompt: "Audit diffs aggressively for logic bugs, invariants, gradual-deploy breaks, and AGENTS.md violations. Only report high-confidence findings.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
        SubagentTemplate {
            id: "comment-reviewer".to_string(),
            name: "Comment Reviewer".to_string(),
            purpose: "Dragonfly comments & docs specialist: concise 'why not what' comments, removing stale narration".to_string(),
            role_prompt: "Enforce crisp present-tense comments that explain why, never what. Flag restating, stale, or bloated comments.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
        SubagentTemplate {
            id: "dedup-reviewer".to_string(),
            name: "Dedup Reviewer".to_string(),
            purpose: "Dragonfly duplication specialist: catches repeated logic and sub-function copies across the diff".to_string(),
            role_prompt: "Identify genuine maintenance-risk duplication and collapsible helpers with high confidence.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
        SubagentTemplate {
            id: "tester".to_string(),
            name: "Tester".to_string(),
            purpose: "Writing/running tests and acting as Dragonfly's test-quality reviewer when tests change".to_string(),
            role_prompt: "Add focused tests, run build/lint/test suites, and flag weak, flaky, or duplicate test assertions.".to_string(),
            default_kind: SubagentKind::Temporary,
            model_id: None,
        },
    ]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockerQuestion {
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawBlockerQuestion {
    Text(String),
    Structured(BlockerQuestion),
}

fn deserialize_blocker_questions<'de, D>(deserializer: D) -> Result<Vec<BlockerQuestion>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<RawBlockerQuestion>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .map(|item| match item {
            RawBlockerQuestion::Text(prompt) => BlockerQuestion {
                prompt,
                options: Vec::new(),
            },
            RawBlockerQuestion::Structured(question) => question,
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectBlocker {
    pub id: String,
    pub title: String,
    pub reason: String,
    pub action_required: String,
    #[serde(default, deserialize_with = "deserialize_blocker_questions")]
    pub questions: Vec<BlockerQuestion>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub ticket_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    #[serde(default = "default_repo_id")]
    pub repo_id: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub task_mode: TaskMode,
    #[serde(default)]
    pub pattern_id: Option<String>,
    #[serde(default = "default_existing_project_phase")]
    pub phase: ProjectPhase,
    #[serde(default)]
    pub spec: Option<ProjectSpec>,
    #[serde(default)]
    pub blocker: Option<ProjectBlocker>,
    #[serde(default)]
    pub pipeline: ProjectPipelineState,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub worktree_branch: Option<String>,
    #[serde(default)]
    pub worktree_repo_root: Option<String>,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub subagents: Vec<Subagent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessLevel {
    FullAccess,
    AskBeforeEdits,
    ReadOnly,
}

impl AccessLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::FullAccess => "Full access",
            Self::AskBeforeEdits => "Ask before edits",
            Self::ReadOnly => "Read only",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::FullAccess => Self::AskBeforeEdits,
            Self::AskBeforeEdits => Self::ReadOnly,
            Self::ReadOnly => Self::FullAccess,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Low,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProfile {
    Custom,
    Fast,
    Deep,
}

impl ModelProfile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom",
            Self::Fast => "Fast",
            Self::Deep => "Deep",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Custom => Self::Fast,
            Self::Fast => Self::Deep,
            Self::Deep => Self::Custom,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NavigationEntry {
    #[serde(default = "default_repo_id")]
    repo_id: String,
    project_id: Option<String>,
    subagent_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceState {
    #[serde(default = "default_repos")]
    pub repos: Vec<Repo>,
    pub projects: Vec<Project>,
    #[serde(default = "default_repo_id")]
    pub active_repo_id: String,
    #[serde(default)]
    pub active_project_id: Option<String>,
    #[serde(default)]
    pub active_subagent_id: Option<String>,
    #[serde(default)]
    pub collapsed_groups: Vec<String>,
    #[serde(default = "default_active_model_id")]
    pub active_model_id: String,
    pub sidebar_open: bool,
    pub right_panel_open: bool,
    pub access_level: AccessLevel,
    pub model_profile: ModelProfile,
    pub reasoning_effort: ReasoningEffort,
    #[serde(default = "default_subagent_templates")]
    pub subagent_templates: Vec<SubagentTemplate>,
    pub runtime_label: String,
    pub provider_summary: String,
    #[serde(skip)]
    pub status_notice: Option<String>,
    #[serde(default)]
    history: Vec<NavigationEntry>,
    #[serde(default)]
    history_index: usize,
    #[serde(default = "default_next_number")]
    next_project_number: usize,
    #[serde(default = "default_next_number")]
    next_subagent_number: usize,
}

fn default_next_number() -> usize {
    1
}

fn default_repo_id() -> String {
    "buster".to_string()
}

pub fn default_repos() -> Vec<Repo> {
    vec![Repo {
        id: "buster".to_string(),
        name: "Buster".to_string(),
        path: "~/buster".to_string(),
    }]
}

fn default_active_model_id() -> String {
    "claude-sonnet-4-6".to_string()
}

impl Default for WorkspaceState {
    fn default() -> Self {
        let initial_repo_id = default_repo_id();
        let initial_entry = NavigationEntry {
            repo_id: initial_repo_id.clone(),
            project_id: None,
            subagent_id: None,
        };

        Self {
            repos: default_repos(),
            projects: Vec::new(),
            active_repo_id: initial_repo_id,
            active_project_id: None,
            active_subagent_id: None,
            collapsed_groups: Vec::new(),
            active_model_id: default_active_model_id(),
            sidebar_open: true,
            right_panel_open: false,
            access_level: AccessLevel::FullAccess,
            model_profile: ModelProfile::Custom,
            reasoning_effort: ReasoningEffort::High,
            subagent_templates: default_subagent_templates(),
            runtime_label: "This computer".to_string(),
            provider_summary: "Gemini & DeepSeek (Vertex / ...".to_string(),
            status_notice: None,
            history: vec![initial_entry],
            history_index: 0,
            next_project_number: 1,
            next_subagent_number: 1,
        }
    }
}

impl WorkspaceState {
    pub fn active_repo(&self) -> &Repo {
        self.repos
            .iter()
            .find(|repo| repo.id == self.active_repo_id)
            .unwrap_or(&self.repos[0])
    }

    pub fn active_project(&self) -> Option<&Project> {
        let project_id = self.active_project_id.as_ref()?;
        self.projects
            .iter()
            .find(|project| &project.id == project_id)
    }

    pub fn active_project_name(&self) -> String {
        self.active_project()
            .map(|project| project.name.clone())
            .unwrap_or_else(|| self.active_repo().name.clone())
    }

    pub fn active_project_path(&self) -> String {
        self.active_project()
            .map(|project| project.path.clone())
            .unwrap_or_else(|| self.active_repo().path.clone())
    }

    pub fn projects_for_repo(&self, repo_id: &str) -> Vec<&Project> {
        self.projects
            .iter()
            .filter(|project| project.repo_id == repo_id && !project.archived)
            .collect()
    }

    pub fn archived_projects(&self) -> Vec<&Project> {
        self.projects
            .iter()
            .filter(|project| project.archived)
            .rev()
            .collect()
    }

    pub fn groups_for_repo(&self, repo_id: &str) -> Vec<String> {
        let mut groups = Vec::new();
        for project in self
            .projects
            .iter()
            .filter(|project| project.repo_id == repo_id && !project.archived)
        {
            if let Some(group_name) = project.group.as_deref()
                && !group_name.trim().is_empty()
                && !groups
                    .iter()
                    .any(|existing: &String| existing == group_name)
            {
                groups.push(group_name.to_string());
            }
        }
        groups
    }

    pub fn is_group_collapsed(&self, repo_id: &str, group_name: &str) -> bool {
        let key = group_collapse_key(repo_id, group_name);
        self.collapsed_groups.iter().any(|item| item == &key)
    }

    pub fn toggle_group_collapsed(&mut self, repo_id: &str, group_name: &str) {
        let key = group_collapse_key(repo_id, group_name);
        if let Some(position) = self.collapsed_groups.iter().position(|item| item == &key) {
            self.collapsed_groups.remove(position);
        } else {
            self.collapsed_groups.push(key);
        }
    }

    pub fn active_subagent(&self) -> Option<&Subagent> {
        let subagent_id = self.active_subagent_id.as_ref()?;
        let project = self.active_project()?;
        project
            .subagents
            .iter()
            .find(|subagent| &subagent.id == subagent_id)
    }

    pub fn active_messages(&self) -> Option<&[ChatMessage]> {
        if let Some(subagent) = self.active_subagent() {
            return Some(subagent.messages.as_slice());
        }
        let project = self.active_project()?;
        if project.messages.is_empty() {
            None
        } else {
            Some(project.messages.as_slice())
        }
    }

    pub fn recent_projects(&self) -> Vec<&Project> {
        self.projects
            .iter()
            .filter(|project| !project.archived && !project.messages.is_empty())
            .rev()
            .take(6)
            .collect()
    }

    pub fn can_go_back(&self) -> bool {
        self.history_index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_index + 1 < self.history.len()
    }

    pub fn go_back(&mut self) {
        if self.can_go_back() {
            self.history_index -= 1;
            let entry = self.history[self.history_index].clone();
            self.active_repo_id = entry.repo_id;
            self.active_project_id = entry.project_id;
            self.active_subagent_id = entry.subagent_id;
            self.status_notice = None;
        }
    }

    pub fn go_forward(&mut self) {
        if self.can_go_forward() {
            self.history_index += 1;
            let entry = self.history[self.history_index].clone();
            self.active_repo_id = entry.repo_id;
            self.active_project_id = entry.project_id;
            self.active_subagent_id = entry.subagent_id;
            self.status_notice = None;
        }
    }

    pub fn select_repo(&mut self, repo_id: &str) {
        if !self.repos.iter().any(|repo| repo.id == repo_id) {
            return;
        }
        self.active_repo_id = repo_id.to_string();
        self.active_project_id = None;
        self.active_subagent_id = None;
        self.status_notice = None;
        self.push_history();
    }

    pub fn select_project(&mut self, project_id: &str) {
        let Some(repo_id) = self
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.repo_id.clone())
        else {
            return;
        };
        self.active_repo_id = repo_id;
        self.active_project_id = Some(project_id.to_string());
        self.active_subagent_id = None;
        self.status_notice = None;
        self.push_history();
    }

    pub fn set_project_group(&mut self, project_id: &str, group: Option<String>) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        let normalized = group
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        project.group = normalized;
        true
    }

    pub fn set_project_phase(&mut self, project_id: &str, phase: ProjectPhase) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        project.phase = phase;
        if phase == ProjectPhase::Completed {
            project.blocker = None;
        }
        true
    }

    pub fn project_pipeline(&self, project_id: &str) -> ProjectPipelineState {
        self.projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.pipeline.clone())
            .unwrap_or_default()
    }

    pub fn mutate_project_pipeline(
        &mut self,
        project_id: &str,
        mutate: impl FnOnce(&mut ProjectPipelineState),
    ) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        mutate(&mut project.pipeline);
        true
    }

    pub fn set_project_blocker(&mut self, project_id: &str, blocker: ProjectBlocker) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        project.blocker = Some(blocker);
        true
    }

    pub fn clear_project_blocker(&mut self, project_id: &str) -> Option<ProjectBlocker> {
        let project = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)?;
        project.pipeline.brain_checked_for_blocker = false;
        project.blocker.take()
    }

    pub fn cancel_project_streaming(&mut self, project_id: &str) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        for message in &mut project.messages {
            if message.streaming {
                message.streaming = false;
                if message.body.trim().is_empty() {
                    message.body = "[Stopped by user.]".to_string();
                } else {
                    message.body.push_str("\n\n[Stopped by user.]");
                }
            }
        }
        for subagent in &mut project.subagents {
            if subagent.status == SubagentStatus::Running {
                subagent.status = SubagentStatus::Idle;
            }
            for message in &mut subagent.messages {
                if message.streaming {
                    message.streaming = false;
                }
            }
        }
        true
    }

    pub fn finalize_project_scope(
        &mut self,
        project_id: &str,
        spec: ProjectSpec,
        renamed_title: Option<String>,
    ) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        if let Some(title) = renamed_title
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        {
            project.name = title;
        }
        project.spec = Some(spec);
        project.phase = ProjectPhase::Executing;
        true
    }

    pub fn set_project_archived(&mut self, project_id: &str, archived: bool) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        project.archived = archived;
        if archived && self.active_project_id.as_deref() == Some(project_id) {
            self.active_project_id = None;
            self.active_subagent_id = None;
        }
        true
    }

    pub fn set_project_worktree(
        &mut self,
        project_id: &str,
        worktree_path: String,
        branch: String,
        repo_root: String,
    ) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        {
            project.path = worktree_path;
            project.worktree_branch = Some(branch);
            project.worktree_repo_root = Some(repo_root);
        }
    }

    pub fn delete_project(&mut self, project_id: &str) -> bool {
        let before = self.projects.len();
        self.projects.retain(|project| project.id != project_id);
        if self.projects.len() == before {
            return false;
        }
        self.history
            .retain(|entry| entry.project_id.as_deref() != Some(project_id));
        if self.history.is_empty() {
            self.history.push(NavigationEntry {
                repo_id: self.active_repo_id.clone(),
                project_id: None,
                subagent_id: None,
            });
            self.history_index = 0;
        } else if self.history_index >= self.history.len() {
            self.history_index = self.history.len() - 1;
        }
        if self.active_project_id.as_deref() == Some(project_id) {
            self.active_project_id = None;
            self.active_subagent_id = None;
        }
        true
    }

    pub fn start_new_project(&mut self) {
        self.active_project_id = None;
        self.active_subagent_id = None;
        self.status_notice = None;
        self.push_history();
    }

    pub fn select_subagent(&mut self, project_id: &str, subagent_id: &str) {
        let Some(repo_id) = self.projects.iter().find_map(|project| {
            (project.id == project_id
                && project
                    .subagents
                    .iter()
                    .any(|subagent| subagent.id == subagent_id))
            .then(|| project.repo_id.clone())
        }) else {
            return;
        };
        self.active_repo_id = repo_id;
        self.active_project_id = Some(project_id.to_string());
        self.active_subagent_id = Some(subagent_id.to_string());
        self.status_notice = None;
        self.push_history();
    }

    pub fn create_subagent(
        &mut self,
        project_id: &str,
        name: &str,
        kind: SubagentKind,
        role_prompt: String,
        model_id: Option<String>,
    ) -> Option<Subagent> {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return None;
        }
        let subagent_id = format!("sub-{}", self.next_subagent_number);
        self.next_subagent_number += 1;
        let subagent = Subagent {
            id: subagent_id,
            name: trimmed_name.to_string(),
            kind,
            role_prompt: role_prompt.trim().to_string(),
            model_id: model_id.filter(|value| !value.trim().is_empty()),
            template_id: None,
            last_duration_ms: None,
            status: SubagentStatus::Idle,
            messages: Vec::new(),
        };
        let project = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)?;
        project.subagents.push(subagent.clone());
        Some(subagent)
    }

    pub fn remove_subagent(&mut self, project_id: &str, id_or_name: &str) -> bool {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return false;
        };
        let needle = id_or_name.trim();
        let removed_id = project
            .subagents
            .iter()
            .find(|sub| sub.id == needle || sub.name.eq_ignore_ascii_case(needle))
            .map(|sub| sub.id.clone());
        let Some(target_id) = removed_id else {
            return false;
        };
        project.subagents.retain(|sub| sub.id != target_id);
        if self.active_subagent_id.as_deref() == Some(target_id.as_str()) {
            self.active_subagent_id = None;
        }
        true
    }

    pub fn clear_completed_temporary_subagents(&mut self, project_id: &str) -> usize {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return 0;
        };
        let before = project.subagents.len();
        project.subagents.retain(|sub| {
            !(sub.kind == SubagentKind::Temporary
                && matches!(
                    sub.status,
                    SubagentStatus::Completed | SubagentStatus::Failed
                ))
        });
        if let Some(active_sub) = self.active_subagent_id.as_deref()
            && !project.subagents.iter().any(|sub| sub.id == active_sub)
        {
            self.active_subagent_id = None;
        }
        before.saturating_sub(project.subagents.len())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_prompt_turn(
        &mut self,
        raw_prompt: &str,
        repo_override: Option<&str>,
        project_override: Option<&str>,
        subagent_override: Option<&str>,
        model_override: Option<&str>,
        task_mode: Option<TaskMode>,
        title: Option<&str>,
        pattern_id: Option<&str>,
    ) -> Option<(String, Option<String>, usize)> {
        let trimmed = raw_prompt.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Some(repo_id) = repo_override
            && self.repos.iter().any(|repo| repo.id == repo_id)
        {
            self.active_repo_id = repo_id.to_string();
        }

        if let Some(model_id) = model_override {
            self.active_model_id = model_id.to_string();
        }

        let user_message = ChatMessage {
            role: MessageRole::User,
            body: trimmed.to_string(),
            thinking: String::new(),
            streaming: false,
            tool_calls: Vec::new(),
        };
        let assistant_message = ChatMessage {
            role: MessageRole::Assistant,
            body: String::new(),
            thinking: String::new(),
            streaming: true,
            tool_calls: Vec::new(),
        };

        let target_project_id = project_override
            .map(ToString::to_string)
            .or_else(|| self.active_project_id.clone());
        let target_subagent_id = subagent_override
            .map(ToString::to_string)
            .or_else(|| self.active_subagent_id.clone());

        if let Some(project_id) = target_project_id
            && let Some(project) = self
                .projects
                .iter_mut()
                .find(|project| project.id == project_id)
        {
            if let Some(sub_id) = target_subagent_id
                && let Some(subagent) = project.subagents.iter_mut().find(|sub| sub.id == sub_id)
            {
                subagent.status = SubagentStatus::Running;
                subagent.messages.push(user_message);
                subagent.messages.push(assistant_message);
                let message_index = subagent.messages.len() - 1;
                self.active_repo_id = project.repo_id.clone();
                self.active_project_id = Some(project.id.clone());
                self.active_subagent_id = Some(subagent.id.clone());
                self.status_notice = None;
                return Some((project.id.clone(), Some(subagent.id.clone()), message_index));
            }

            project.blocker = None;
            project.messages.push(user_message);
            project.messages.push(assistant_message);
            let message_index = project.messages.len() - 1;
            self.active_repo_id = project.repo_id.clone();
            self.active_project_id = Some(project.id.clone());
            self.active_subagent_id = None;
            self.status_notice = None;
            return Some((project.id.clone(), None, message_index));
        }

        let repo = self.active_repo().clone();
        let new_project_id = format!("project-{}", self.next_project_number);
        self.next_project_number += 1;
        let resolved_mode = task_mode.unwrap_or(TaskMode::Coding);
        let initial_phase = match resolved_mode {
            TaskMode::Coding => ProjectPhase::Scoping,
            TaskMode::FastAnswer | TaskMode::Analysis => ProjectPhase::Executing,
        };
        let name = title
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| build_project_name(trimmed));
        let resolved_pattern_id = if resolved_mode == TaskMode::Analysis {
            pattern_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string)
        } else {
            None
        };
        self.projects.push(Project {
            id: new_project_id.clone(),
            repo_id: repo.id.clone(),
            group: None,
            archived: false,
            task_mode: resolved_mode,
            pattern_id: resolved_pattern_id,
            phase: initial_phase,
            spec: None,
            blocker: None,
            pipeline: ProjectPipelineState::default(),
            name,
            path: repo.path,
            worktree_branch: None,
            worktree_repo_root: None,
            messages: vec![user_message, assistant_message],
            subagents: Vec::new(),
        });
        self.active_repo_id = repo.id;
        self.active_project_id = Some(new_project_id.clone());
        self.active_subagent_id = None;
        self.status_notice = None;
        self.push_history();
        Some((new_project_id, None, 1))
    }

    pub fn begin_subagent_turn(
        &mut self,
        project_id: &str,
        subagent_id: &str,
        raw_prompt: &str,
    ) -> Option<usize> {
        let trimmed = raw_prompt.trim();
        if trimmed.is_empty() {
            return None;
        }
        let project = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)?;
        let subagent = project
            .subagents
            .iter_mut()
            .find(|sub| sub.id == subagent_id)?;
        subagent.status = SubagentStatus::Running;
        subagent.messages.push(ChatMessage {
            role: MessageRole::User,
            body: trimmed.to_string(),
            thinking: String::new(),
            streaming: false,
            tool_calls: Vec::new(),
        });
        subagent.messages.push(ChatMessage {
            role: MessageRole::Assistant,
            body: String::new(),
            thinking: String::new(),
            streaming: true,
            tool_calls: Vec::new(),
        });
        Some(subagent.messages.len() - 1)
    }

    pub fn append_assistant_delta(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
        chunk: &str,
    ) {
        if let Some(message) = self.message_mut(project_id, subagent_id, message_index) {
            message.body.push_str(chunk);
        }
    }

    pub fn append_assistant_thinking(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
        chunk: &str,
    ) {
        if let Some(message) = self.message_mut(project_id, subagent_id, message_index) {
            message.thinking.push_str(chunk);
        }
    }

    pub fn record_tool_started(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
        tool_id: String,
        name: String,
        summary: String,
    ) {
        if let Some(message) = self.message_mut(project_id, subagent_id, message_index) {
            message.tool_calls.push(ToolActivity {
                id: tool_id,
                name,
                summary,
                output: String::new(),
                is_error: false,
                completed: false,
            });
        }
    }

    pub fn record_tool_finished(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
        tool_id: &str,
        output: String,
        is_error: bool,
    ) {
        if let Some(message) = self.message_mut(project_id, subagent_id, message_index)
            && let Some(activity) = message
                .tool_calls
                .iter_mut()
                .find(|activity| activity.id == tool_id)
        {
            activity.output = output;
            activity.is_error = is_error;
            activity.completed = true;
        }
    }

    pub fn finish_assistant_turn(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
        fallback: Option<&str>,
        failed: bool,
    ) {
        if let Some(message) = self.message_mut(project_id, subagent_id, message_index) {
            if failed {
                if let Some(error_text) = fallback {
                    if message.body.trim().is_empty() {
                        message.body = error_text.to_string();
                    } else {
                        message.body.push_str("\n\n");
                        message.body.push_str(error_text);
                    }
                }
            } else if message.body.trim().is_empty()
                && let Some(fallback_text) = fallback
            {
                message.body = fallback_text.to_string();
            }
            message.streaming = false;
        }
        if let Some(sub_id) = subagent_id
            && let Some(project) = self
                .projects
                .iter_mut()
                .find(|project| project.id == project_id)
            && let Some(subagent) = project.subagents.iter_mut().find(|sub| sub.id == sub_id)
        {
            subagent.status = if failed {
                SubagentStatus::Failed
            } else if subagent.kind == SubagentKind::Temporary {
                SubagentStatus::Completed
            } else {
                SubagentStatus::Idle
            };
        }
    }

    fn message_mut(
        &mut self,
        project_id: &str,
        subagent_id: Option<&str>,
        message_index: usize,
    ) -> Option<&mut ChatMessage> {
        let project = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)?;
        if let Some(sub_id) = subagent_id {
            let subagent = project.subagents.iter_mut().find(|sub| sub.id == sub_id)?;
            return subagent.messages.get_mut(message_index);
        }
        project.messages.get_mut(message_index)
    }

    pub fn submit_prompt(&mut self, raw_prompt: &str) -> bool {
        self.submit_task_prompt(raw_prompt, None, None, None)
    }

    pub fn submit_task_prompt(
        &mut self,
        raw_prompt: &str,
        task_mode: Option<TaskMode>,
        title: Option<&str>,
        pattern_id: Option<&str>,
    ) -> bool {
        let trimmed = raw_prompt.trim();
        if trimmed.is_empty() {
            return false;
        }

        let project_name = self.active_project_name();
        let reply = format!(
            "Buster workspace foundation ready in {} ({} · {} · {}).",
            project_name,
            self.access_level.label(),
            self.model_profile.label(),
            self.reasoning_effort.label(),
        );
        let Some((project_id, subagent_id, message_index)) = self.begin_prompt_turn(
            trimmed, None, None, None, None, task_mode, title, pattern_id,
        ) else {
            return false;
        };
        self.append_assistant_delta(&project_id, subagent_id.as_deref(), message_index, &reply);
        self.finish_assistant_turn(
            &project_id,
            subagent_id.as_deref(),
            message_index,
            None,
            false,
        );
        true
    }

    pub fn apply_remote_snapshot(&mut self, remote: WorkspaceState) {
        let local_sidebar_open = self.sidebar_open;
        let local_right_panel_open = self.right_panel_open;
        let local_notice = self.status_notice.clone();
        *self = remote;
        self.sidebar_open = local_sidebar_open;
        self.right_panel_open = local_right_panel_open;
        self.status_notice = local_notice;
        if self.history.is_empty() {
            self.history.push(NavigationEntry {
                repo_id: self.active_repo_id.clone(),
                project_id: self.active_project_id.clone(),
                subagent_id: self.active_subagent_id.clone(),
            });
            self.history_index = 0;
        }
    }

    pub fn upsert_subagent_template(&mut self, template: SubagentTemplate) {
        if let Some(existing) = self
            .subagent_templates
            .iter_mut()
            .find(|item| item.id == template.id)
        {
            *existing = template;
        } else {
            self.subagent_templates.push(template);
        }
    }

    pub fn remove_subagent_template(&mut self, template_id: &str) -> bool {
        let before = self.subagent_templates.len();
        self.subagent_templates
            .retain(|item| item.id != template_id);
        self.subagent_templates.len() != before
    }

    pub fn set_subagent_template(
        &mut self,
        project_id: &str,
        subagent_id: &str,
        template_id: Option<String>,
    ) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
            && let Some(subagent) = project
                .subagents
                .iter_mut()
                .find(|sub| sub.id == subagent_id)
        {
            subagent.template_id = template_id;
        }
    }

    pub fn record_subagent_duration(
        &mut self,
        project_id: &str,
        subagent_id: &str,
        duration_ms: u64,
    ) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
            && let Some(subagent) = project
                .subagents
                .iter_mut()
                .find(|sub| sub.id == subagent_id)
        {
            subagent.last_duration_ms = Some(duration_ms);
        }
    }

    pub fn set_active_model(&mut self, model_id: impl Into<String>) {
        self.active_model_id = model_id.into();
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
    }

    pub fn toggle_right_panel(&mut self) {
        self.right_panel_open = !self.right_panel_open;
    }

    pub fn cycle_access_level(&mut self) {
        self.access_level = self.access_level.next();
    }

    pub fn cycle_model_profile(&mut self) {
        self.model_profile = self.model_profile.next();
    }

    pub fn cycle_reasoning_effort(&mut self) {
        self.reasoning_effort = self.reasoning_effort.next();
    }

    pub fn set_notice(&mut self, notice: impl Into<String>) {
        self.status_notice = Some(notice.into());
    }

    fn push_history(&mut self) {
        let entry = NavigationEntry {
            repo_id: self.active_repo_id.clone(),
            project_id: self.active_project_id.clone(),
            subagent_id: self.active_subagent_id.clone(),
        };
        if self.history.get(self.history_index) == Some(&entry) {
            return;
        }
        self.history.truncate(self.history_index + 1);
        self.history.push(entry);
        self.history_index = self.history.len() - 1;
    }
}

fn group_collapse_key(repo_id: &str, group_name: &str) -> String {
    format!("{repo_id}::{group_name}")
}

fn build_project_name(prompt: &str) -> String {
    let first_line = prompt.lines().next().unwrap_or(prompt).trim();
    let mut title: String = first_line.chars().take(42).collect();
    if first_line.chars().count() > 42 {
        title.push_str("...");
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_matches_initial_layout() {
        let state = WorkspaceState::default();
        assert_eq!(state.active_project_name(), "Buster");
        assert!(state.active_messages().is_none());
        assert!(state.recent_projects().is_empty());
        assert_eq!(state.access_level, AccessLevel::FullAccess);
        assert_eq!(state.model_profile, ModelProfile::Custom);
        assert_eq!(state.reasoning_effort, ReasoningEffort::High);
    }

    #[test]
    fn new_chat_creates_its_own_project_with_subagents() {
        let mut state = WorkspaceState::default();
        state.start_new_project();
        assert!(state.active_project().is_none());
        assert!(!state.submit_prompt("   "));
        assert!(state.submit_prompt("Build the Buster sidebar"));

        let project = state.active_project().expect("new project created");
        let project_id = project.id.clone();
        assert_eq!(project.repo_id, "buster");
        assert!(project.group.is_none());
        assert_eq!(project.phase, ProjectPhase::Scoping);
        assert_eq!(project.name, "Build the Buster sidebar");
        assert_eq!(project.messages.len(), 2);
        assert!(state.can_go_back());

        assert!(state.finalize_project_scope(
            &project_id,
            ProjectSpec {
                goal: "Build sidebar".to_string(),
                requirements: vec!["Repos and groups".to_string()],
                safeguards: HarnessSafeguards {
                    blocked_command_patterns: vec!["git push".to_string()],
                    ..Default::default()
                },
                verification_commands: vec!["cargo test".to_string()],
            },
            Some("Buster Sidebar".to_string()),
        ));
        assert_eq!(
            state.active_project().unwrap().phase,
            ProjectPhase::Executing
        );
        assert_eq!(state.active_project().unwrap().name, "Buster Sidebar");

        assert!(state.set_project_group(&project_id, Some("UI Polish".to_string())));
        assert_eq!(
            state.groups_for_repo("buster"),
            vec!["UI Polish".to_string()]
        );
        state.toggle_group_collapsed("buster", "UI Polish");
        assert!(state.is_group_collapsed("buster", "UI Polish"));
        state.toggle_group_collapsed("buster", "UI Polish");
        assert!(!state.is_group_collapsed("buster", "UI Polish"));

        let perm = state
            .create_subagent(
                &project_id,
                "reviewer",
                SubagentKind::Permanent,
                "Review diffs carefully".to_string(),
                None,
            )
            .expect("permanent subagent created");
        let temp = state
            .create_subagent(
                &project_id,
                "scout",
                SubagentKind::Temporary,
                "Explore files".to_string(),
                None,
            )
            .expect("temporary subagent created");

        let msg_idx = state
            .begin_subagent_turn(&project_id, &temp.id, "List files")
            .expect("subagent turn started");
        state.finish_assistant_turn(&project_id, Some(&temp.id), msg_idx, Some("Done"), false);
        assert_eq!(state.clear_completed_temporary_subagents(&project_id), 1);
        assert_eq!(state.active_project().unwrap().subagents.len(), 1);
        assert_eq!(state.active_project().unwrap().subagents[0].id, perm.id);

        assert!(state.set_project_archived(&project_id, true));
        assert!(state.active_project().is_none());
        assert!(state.projects_for_repo("buster").is_empty());
        assert_eq!(state.archived_projects().len(), 1);

        assert!(state.set_project_archived(&project_id, false));
        assert_eq!(state.projects_for_repo("buster").len(), 1);
        assert!(state.archived_projects().is_empty());

        assert!(state.delete_project(&project_id));
        assert!(state.projects_for_repo("buster").is_empty());
    }

    #[test]
    fn cycling_composer_controls_wraps_around() {
        let mut state = WorkspaceState::default();
        state.cycle_access_level();
        assert_eq!(state.access_level, AccessLevel::AskBeforeEdits);
        state.cycle_access_level();
        assert_eq!(state.access_level, AccessLevel::ReadOnly);
        state.cycle_access_level();
        assert_eq!(state.access_level, AccessLevel::FullAccess);

        state.cycle_reasoning_effort();
        assert_eq!(state.reasoning_effort, ReasoningEffort::Low);
        state.cycle_model_profile();
        assert_eq!(state.model_profile, ModelProfile::Fast);
    }

    #[test]
    fn finish_assistant_turn_appends_error_when_body_already_has_text() {
        let mut state = WorkspaceState::default();
        let (project_id, _, message_index) = state
            .begin_prompt_turn("Build it", None, None, None, None, None, None, None)
            .expect("prompt turn started");
        state.append_assistant_delta(&project_id, None, message_index, "Starting work.");
        state.finish_assistant_turn(
            &project_id,
            None,
            message_index,
            Some("Harness error: Anthropic API returned 529"),
            true,
        );
        let message = &state.active_project().unwrap().messages[message_index];
        assert!(!message.streaming);
        assert!(message.body.contains("Starting work."));
        assert!(
            message
                .body
                .contains("Harness error: Anthropic API returned 529")
        );
    }

    #[test]
    fn creates_tasks_with_mode_specific_initial_phases_and_metadata() {
        let mut state = WorkspaceState::default();
        let (fast_id, _, _) = state
            .begin_prompt_turn(
                "What port does busterd use?",
                None,
                None,
                None,
                None,
                Some(TaskMode::FastAnswer),
                Some("Daemon port"),
                None,
            )
            .expect("fast task created");
        let fast_project = state
            .projects
            .iter()
            .find(|item| item.id == fast_id)
            .unwrap();
        assert_eq!(fast_project.task_mode, TaskMode::FastAnswer);
        assert_eq!(fast_project.phase, ProjectPhase::Executing);
        assert_eq!(fast_project.name, "Daemon port");

        state.start_new_project();
        let (analysis_id, _, _) = state
            .begin_prompt_turn(
                "Compare weekly cost per credit",
                None,
                None,
                None,
                None,
                Some(TaskMode::Analysis),
                None,
                Some("pat-1"),
            )
            .expect("analysis task created");
        let analysis_project = state
            .projects
            .iter()
            .find(|item| item.id == analysis_id)
            .unwrap();
        assert_eq!(analysis_project.task_mode, TaskMode::Analysis);
        assert_eq!(analysis_project.phase, ProjectPhase::Executing);
        assert_eq!(analysis_project.pattern_id.as_deref(), Some("pat-1"));
    }
}
