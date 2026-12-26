pub mod composer;
pub mod markdown;
pub mod sidebar;
pub mod text_input;
pub mod views;
pub mod workspace;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString,
    Subscription, Window, actions, div, prelude::*, px, rgb, rgba,
};
use tokio::sync::mpsc;

use crate::components::sidebar::render_sidebar;
use crate::components::text_input::{TextInput, TextInputEvent};
use crate::components::workspace::render_workspace;
use crate::theme::Theme;
use buster::client::{ClientCommand, DaemonBridge, DaemonClient, DaemonUpdate};
use buster::config::default_models;
use buster::protocol::{
    BrainNoteResponse, BrainViewData, CreateSubagentRequest, CreateTicketRequest, GithubViewData,
    ModelSummary, SubagentModificationSuggestion, SubagentReviewData, SubmitPromptRequest,
    TailscaleStatus, TicketStatus, TicketsViewData, UpdateSettingsRequest, UpdateTicketRequest,
    WorkspaceSnapshot,
};
use buster::state::{
    AnalysisPattern, ProjectPhase, SubagentKind, SubagentTemplate, TaskMode, WorkspaceState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveView {
    Chat,
    Github,
    Tickets,
    Brain,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GithubTab {
    Authored,
    ReviewRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicketFilter {
    All,
    Todo,
    InProgress,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrainTab {
    Priorities,
    Memories,
}

actions!(
    buster_app,
    [
        NewChat,
        ToggleCommandPalette,
        OpenSettings,
        CancelActiveTurn,
        FocusComposer,
        SwitchToChat,
        SwitchToGithub,
        SwitchToTickets,
        SwitchToBrain,
        ToggleSidebar,
        ToggleRightPanel,
        NavigateBack,
        NavigateForward,
        ClosePopups,
    ]
);

pub struct BusterApp {
    state: WorkspaceState,
    models: Vec<ModelSummary>,
    analysis_patterns: Vec<AnalysisPattern>,
    new_task_mode: TaskMode,
    new_task_pattern_id: Option<String>,
    new_task_title_input: Entity<TextInput>,
    new_task_prompt_input: Entity<TextInput>,
    tailscale: TailscaleStatus,
    daemon_connected: bool,
    model_menu_open: bool,
    model_menu_closed_at: Option<Instant>,
    command_palette_open: bool,
    command_palette_input: Entity<TextInput>,
    archived_open: bool,
    expanded_tool_groups: HashSet<String>,
    expanded_thinking_groups: HashSet<String>,
    dismissed_blocker_ids: HashSet<String>,
    active_view: ActiveView,
    github_tab: GithubTab,
    github_loading: bool,
    github_data: GithubViewData,
    ticket_filter: TicketFilter,
    tickets_loading: bool,
    tickets_data: TicketsViewData,
    ticket_input: Entity<TextInput>,
    subagent_name_input: Entity<TextInput>,
    group_input: Entity<TextInput>,
    blocker_input: Entity<TextInput>,
    blocker_question_inputs: [Entity<TextInput>; 3],
    blocker_inputs_for_id: Option<String>,
    template_editing_id: Option<String>,
    template_name_input: Entity<TextInput>,
    template_purpose_input: Entity<TextInput>,
    template_prompt_input: Entity<TextInput>,
    template_kind: SubagentKind,
    template_model_id: Option<String>,
    subagent_review_loading: bool,
    subagent_review: Option<SubagentReviewData>,
    brain_tab: BrainTab,
    brain_loading: bool,
    brain_data: BrainViewData,
    selected_brain_id: Option<String>,
    selected_brain_note: Option<BrainNoteResponse>,
    daemon: Arc<DaemonBridge>,
    composer_input: Entity<TextInput>,
    focus_handle: FocusHandle,
    _input_subscription: Subscription,
    _ticket_input_subscription: Subscription,
    _subagent_input_subscription: Subscription,
    _group_input_subscription: Subscription,
    _blocker_input_subscription: Subscription,
    _blocker_question_subscriptions: [Subscription; 3],
    _template_input_subscriptions: [Subscription; 3],
    _palette_input_subscription: Subscription,
    _new_task_subscriptions: [Subscription; 2],
}

impl BusterApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let composer_input = cx.new(|cx| TextInput::new("Ask Buster anything...", cx));
        let input_subscription = cx.subscribe(
            &composer_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(prompt) = event;
                app.submit_prompt(prompt, cx);
            },
        );
        let ticket_input = cx.new(|cx| TextInput::new("Add a local ticket and press Enter...", cx));
        let ticket_input_subscription =
            cx.subscribe(&ticket_input, |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(title) = event;
                app.create_ticket(title, cx);
            });
        let subagent_name_input = cx.new(|cx| TextInput::new("Subagent name...", cx));
        let subagent_input_subscription = cx.subscribe(
            &subagent_name_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(name) = event;
                app.create_subagent(name, SubagentKind::Permanent, cx);
            },
        );
        let group_input = cx.new(|cx| TextInput::new("Group name...", cx));
        let group_input_subscription =
            cx.subscribe(&group_input, |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(name) = event;
                app.set_active_project_group(Some(name.clone()), cx);
            });
        let blocker_input = cx.new(|cx| TextInput::new_single_line("Reply to unblock...", cx));
        let blocker_input_subscription = cx.subscribe(
            &blocker_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(resolution) = event;
                app.submit_blocker(None, Some(resolution), cx);
            },
        );
        let blocker_q0 = cx.new(|cx| TextInput::new_single_line("Answer...", cx));
        let blocker_q1 = cx.new(|cx| TextInput::new_single_line("Answer...", cx));
        let blocker_q2 = cx.new(|cx| TextInput::new_single_line("Answer...", cx));
        let sub_q0 = cx.subscribe(&blocker_q0, |app, _entity, event: &TextInputEvent, cx| {
            let TextInputEvent::Submit(answer) = event;
            app.submit_blocker(Some((0, answer)), None, cx);
        });
        let sub_q1 = cx.subscribe(&blocker_q1, |app, _entity, event: &TextInputEvent, cx| {
            let TextInputEvent::Submit(answer) = event;
            app.submit_blocker(Some((1, answer)), None, cx);
        });
        let sub_q2 = cx.subscribe(&blocker_q2, |app, _entity, event: &TextInputEvent, cx| {
            let TextInputEvent::Submit(answer) = event;
            app.submit_blocker(Some((2, answer)), None, cx);
        });
        let blocker_question_inputs = [blocker_q0, blocker_q1, blocker_q2];
        let blocker_question_subscriptions = [sub_q0, sub_q1, sub_q2];
        let template_name_input =
            cx.new(|cx| TextInput::new_single_line("Name (e.g. Swift Specialist)", cx));
        let template_purpose_input = cx.new(|cx| {
            TextInput::new_single_line(
                "Purpose — when should the orchestrator pick this subagent?",
                cx,
            )
        });
        let template_prompt_input =
            cx.new(|cx| TextInput::new_single_line("System instructions (optional)", cx));
        let sub_tpl_name = cx.subscribe(
            &template_name_input,
            |app, _entity, _event: &TextInputEvent, cx| {
                app.save_subagent_template(cx);
            },
        );
        let sub_tpl_purpose = cx.subscribe(
            &template_purpose_input,
            |app, _entity, _event: &TextInputEvent, cx| {
                app.save_subagent_template(cx);
            },
        );
        let sub_tpl_prompt = cx.subscribe(
            &template_prompt_input,
            |app, _entity, _event: &TextInputEvent, cx| {
                app.save_subagent_template(cx);
            },
        );
        let template_input_subscriptions = [sub_tpl_name, sub_tpl_purpose, sub_tpl_prompt];
        let command_palette_input =
            cx.new(|cx| TextInput::new_single_line("Jump to project, subagent, or view...", cx));
        let palette_input_subscription = cx.subscribe(
            &command_palette_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(query) = event;
                app.execute_first_palette_match(query, cx);
            },
        );
        let new_task_mode = TaskMode::Coding;
        let new_task_title_input = cx.new(|cx| TextInput::new_single_line("Title (optional)", cx));
        let new_task_title_sub = cx.subscribe(
            &new_task_title_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(_) = event;
                app.submit_new_task(None, cx);
            },
        );
        let new_task_prompt_input = cx.new(|cx| TextInput::new(new_task_mode.placeholder(), cx));
        let new_task_prompt_sub = cx.subscribe(
            &new_task_prompt_input,
            |app, _entity, event: &TextInputEvent, cx| {
                let TextInputEvent::Submit(prompt) = event;
                app.submit_new_task(Some(prompt.as_str()), cx);
            },
        );
        let (update_tx, mut update_rx) = mpsc::unbounded_channel::<DaemonUpdate>();
        let daemon = DaemonClient::spawn_background_runtime(update_tx);
        let models = default_models()
            .iter()
            .map(|model| model.summary())
            .collect();

        cx.spawn(async move |weak_app, cx| {
            loop {
                let mut pending = Vec::new();
                while let Ok(update) = update_rx.try_recv() {
                    pending.push(update);
                }
                if !pending.is_empty() {
                    let updated = weak_app.update(cx, |app, cx| {
                        for update in pending {
                            app.apply_daemon_update(update, cx);
                        }
                    });
                    if updated.is_err() {
                        break;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
            }
        })
        .detach();

        Self {
            state: WorkspaceState::default(),
            models,
            analysis_patterns: Vec::new(),
            new_task_mode,
            new_task_pattern_id: None,
            new_task_title_input,
            new_task_prompt_input,
            tailscale: TailscaleStatus::default(),
            daemon_connected: false,
            model_menu_open: false,
            model_menu_closed_at: None,
            command_palette_open: false,
            command_palette_input,
            archived_open: false,
            expanded_tool_groups: HashSet::new(),
            expanded_thinking_groups: HashSet::new(),
            dismissed_blocker_ids: HashSet::new(),
            active_view: ActiveView::Chat,
            github_tab: GithubTab::Authored,
            github_loading: false,
            github_data: GithubViewData::default(),
            ticket_filter: TicketFilter::All,
            tickets_loading: false,
            tickets_data: TicketsViewData::default(),
            ticket_input,
            subagent_name_input,
            group_input,
            blocker_input,
            blocker_question_inputs,
            blocker_inputs_for_id: None,
            template_editing_id: None,
            template_name_input,
            template_purpose_input,
            template_prompt_input,
            template_kind: SubagentKind::Temporary,
            template_model_id: None,
            subagent_review_loading: false,
            subagent_review: None,
            brain_tab: BrainTab::Priorities,
            brain_loading: false,
            brain_data: BrainViewData::default(),
            selected_brain_id: None,
            selected_brain_note: None,
            daemon,
            composer_input,
            focus_handle: cx.focus_handle(),
            _input_subscription: input_subscription,
            _ticket_input_subscription: ticket_input_subscription,
            _subagent_input_subscription: subagent_input_subscription,
            _group_input_subscription: group_input_subscription,
            _blocker_input_subscription: blocker_input_subscription,
            _blocker_question_subscriptions: blocker_question_subscriptions,
            _template_input_subscriptions: template_input_subscriptions,
            _palette_input_subscription: palette_input_subscription,
            _new_task_subscriptions: [new_task_title_sub, new_task_prompt_sub],
        }
    }

    fn apply_daemon_update(&mut self, update: DaemonUpdate, cx: &mut Context<Self>) {
        match update {
            DaemonUpdate::Snapshot(snapshot) => self.apply_daemon_snapshot(*snapshot, cx),
            DaemonUpdate::Github(data) => {
                self.github_data = data;
                self.github_loading = false;
                cx.notify();
            }
            DaemonUpdate::Tickets(data) => {
                self.tickets_data = data;
                self.tickets_loading = false;
                cx.notify();
            }
            DaemonUpdate::Brain(data) => {
                let auto_select = if self.selected_brain_id.is_none() {
                    data.entries.first().map(|entry| entry.id.clone())
                } else {
                    None
                };
                self.brain_data = data;
                self.brain_loading = false;
                if let Some(first_id) = auto_select {
                    self.select_brain_memory(&first_id, cx);
                } else {
                    cx.notify();
                }
            }
            DaemonUpdate::BrainNote(note) => {
                self.selected_brain_note = Some(note);
                cx.notify();
            }
            DaemonUpdate::SubagentReview(review) => {
                self.subagent_review = Some(review);
                self.subagent_review_loading = false;
                cx.notify();
            }
        }
    }

    fn apply_daemon_snapshot(&mut self, snapshot: WorkspaceSnapshot, cx: &mut Context<Self>) {
        self.state.apply_remote_snapshot(snapshot.workspace);
        self.models = snapshot.models;
        self.analysis_patterns = snapshot.analysis_patterns;
        if let Some(selected_id) = self.new_task_pattern_id.as_deref()
            && !self
                .analysis_patterns
                .iter()
                .any(|pattern| pattern.id == selected_id)
        {
            self.new_task_pattern_id = None;
        }
        self.tailscale = snapshot.tailscale;
        self.daemon_connected = true;
        cx.notify();
    }

    pub fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        let handle = if self.state.active_project_id.is_none() {
            self.new_task_prompt_input.focus_handle(cx)
        } else {
            self.composer_input.focus_handle(cx)
        };
        window.focus(&handle, cx);
    }

    pub fn set_new_task_mode(
        &mut self,
        mode: TaskMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_task_mode = mode;
        if mode != TaskMode::Analysis {
            self.new_task_pattern_id = None;
        }
        self.new_task_prompt_input.update(cx, |input, cx| {
            input.set_placeholder(mode.placeholder(), cx);
        });
        let handle = self.new_task_prompt_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn select_new_task_pattern(&mut self, pattern_id: Option<String>, cx: &mut Context<Self>) {
        self.new_task_pattern_id = pattern_id;
        cx.notify();
    }

    pub fn delete_analysis_pattern(&mut self, pattern_id: &str, cx: &mut Context<Self>) {
        self.analysis_patterns
            .retain(|pattern| pattern.id != pattern_id);
        if self.new_task_pattern_id.as_deref() == Some(pattern_id) {
            self.new_task_pattern_id = None;
        }
        self.daemon
            .send(ClientCommand::DeleteAnalysisPattern(pattern_id.to_string()));
        cx.notify();
    }

    pub fn trigger_submit_new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.new_task_prompt_input.read(cx).text_snapshot();
        if prompt.trim().is_empty() {
            let handle = self.new_task_prompt_input.focus_handle(cx);
            window.focus(&handle, cx);
            return;
        }
        self.submit_new_task(Some(prompt.as_str()), cx);
        self.new_task_title_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.new_task_prompt_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        let handle = self.composer_input.focus_handle(cx);
        window.focus(&handle, cx);
    }

    pub fn submit_new_task(&mut self, prompt_override: Option<&str>, cx: &mut Context<Self>) {
        let prompt_owned = prompt_override
            .map(ToString::to_string)
            .unwrap_or_else(|| self.new_task_prompt_input.read(cx).text_snapshot());
        let trimmed_prompt = prompt_owned.trim();
        if trimmed_prompt.is_empty() {
            return;
        }
        let title_snapshot = self.new_task_title_input.read(cx).text_snapshot();
        let title = {
            let trimmed = title_snapshot.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let mode = self.new_task_mode;
        let pattern_id = if mode == TaskMode::Analysis {
            self.new_task_pattern_id.clone()
        } else {
            None
        };
        self.new_task_title_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.new_task_prompt_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.new_task_pattern_id = None;
        if self.daemon_connected {
            self.daemon
                .send(ClientCommand::SubmitPrompt(SubmitPromptRequest {
                    prompt: trimmed_prompt.to_string(),
                    repo_id: Some(self.state.active_repo_id.clone()),
                    project_id: None,
                    subagent_id: None,
                    model_id: Some(self.state.active_model_id.clone()),
                    task_mode: Some(mode),
                    title,
                    pattern_id,
                }));
        } else if self.state.submit_task_prompt(
            trimmed_prompt,
            Some(mode),
            title.as_deref(),
            pattern_id.as_deref(),
        ) {
            cx.notify();
        }
    }

    pub fn submit_prompt(&mut self, prompt: &str, cx: &mut Context<Self>) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.daemon_connected {
            self.daemon
                .send(ClientCommand::SubmitPrompt(SubmitPromptRequest {
                    prompt: trimmed.to_string(),
                    repo_id: Some(self.state.active_repo_id.clone()),
                    project_id: self.state.active_project_id.clone(),
                    subagent_id: self.state.active_subagent_id.clone(),
                    model_id: Some(self.state.active_model_id.clone()),
                    task_mode: None,
                    title: None,
                    pattern_id: None,
                }));
        } else if self.state.submit_prompt(trimmed) {
            cx.notify();
        }
    }

    pub fn trigger_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer_input.update(cx, |input, cx| {
            input.submit_current(window, cx);
        });
    }

    pub fn select_repo(&mut self, repo_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.active_view = ActiveView::Chat;
        self.state.select_repo(repo_id);
        self.daemon
            .send(ClientCommand::SelectRepo(repo_id.to_string()));
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn select_project(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_view = ActiveView::Chat;
        self.state.select_project(project_id);
        self.daemon
            .send(ClientCommand::SelectProject(project_id.to_string()));
        let handle = self.composer_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn toggle_group_collapsed(
        &mut self,
        repo_id: &str,
        group_name: &str,
        cx: &mut Context<Self>,
    ) {
        self.state.toggle_group_collapsed(repo_id, group_name);
        cx.notify();
    }

    pub fn trigger_set_project_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.group_input.read(cx).text_snapshot();
        self.group_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        let normalized = name.trim().to_string();
        self.set_active_project_group((!normalized.is_empty()).then_some(normalized), cx);
    }

    pub fn set_active_project_group(&mut self, group: Option<String>, cx: &mut Context<Self>) {
        let Some(project_id) = self.state.active_project_id.clone() else {
            return;
        };
        self.state.set_project_group(&project_id, group.clone());
        self.daemon
            .send(ClientCommand::SetProjectGroup { project_id, group });
        cx.notify();
    }

    pub fn delete_group(&mut self, repo_id: &str, group_name: &str, cx: &mut Context<Self>) {
        let project_ids: Vec<String> = self
            .state
            .projects
            .iter()
            .filter(|project| {
                project.repo_id == repo_id && project.group.as_deref() == Some(group_name)
            })
            .map(|project| project.id.clone())
            .collect();
        for project_id in project_ids {
            self.state.set_project_group(&project_id, None);
            self.daemon.send(ClientCommand::SetProjectGroup {
                project_id,
                group: None,
            });
        }
        cx.notify();
    }

    pub fn toggle_archived_section(&mut self, cx: &mut Context<Self>) {
        self.archived_open = !self.archived_open;
        cx.notify();
    }

    pub fn toggle_tool_group(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.expanded_tool_groups.remove(key) {
            self.expanded_tool_groups.insert(key.to_string());
        }
        cx.notify();
    }

    pub fn toggle_thinking_group(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.expanded_thinking_groups.remove(key) {
            self.expanded_thinking_groups.insert(key.to_string());
        }
        cx.notify();
    }

    pub fn set_project_archived(
        &mut self,
        project_id: &str,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        self.state.set_project_archived(project_id, archived);
        self.daemon.send(ClientCommand::SetProjectArchived {
            project_id: project_id.to_string(),
            archived,
        });
        cx.notify();
    }

    pub fn set_project_phase(
        &mut self,
        project_id: &str,
        phase: ProjectPhase,
        cx: &mut Context<Self>,
    ) {
        self.state.set_project_phase(project_id, phase);
        self.daemon.send(ClientCommand::SetProjectPhase {
            project_id: project_id.to_string(),
            phase,
        });
        cx.notify();
    }

    pub fn resolve_active_blocker(&mut self, raw_resolution: &str, cx: &mut Context<Self>) {
        let resolution = raw_resolution.trim();
        if resolution.is_empty() {
            return;
        }
        let Some(project_id) = self.state.active_project_id.clone() else {
            return;
        };
        if let Some(cleared) = self.state.clear_project_blocker(&project_id) {
            self.dismissed_blocker_ids.remove(&cleared.id);
        }
        self.reset_blocker_question_inputs(cx);
        self.daemon.send(ClientCommand::ResolveProjectBlocker {
            project_id,
            resolution: resolution.to_string(),
        });
        cx.notify();
    }

    pub fn select_blocker_question_option(
        &mut self,
        question_index: usize,
        option: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self.blocker_question_inputs.get(question_index) {
            input.update(cx, |field, cx| field.set_text(option, cx));
        }
        cx.notify();
    }

    pub fn select_blocker_option(&mut self, option: &str, cx: &mut Context<Self>) {
        self.blocker_input
            .update(cx, |field, cx| field.set_text(option, cx));
        cx.notify();
    }

    pub fn submit_blocker(
        &mut self,
        submitted_question: Option<(usize, &str)>,
        submitted_general: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(questions) = self
            .state
            .active_project()
            .and_then(|project| project.blocker.as_ref())
            .map(|blocker| blocker.questions.clone())
        else {
            return;
        };
        let mut answered_lines = Vec::new();
        for (index, question) in questions.iter().take(3).enumerate() {
            let answer = match submitted_question {
                Some((submitted_idx, text)) if submitted_idx == index => text.trim().to_string(),
                _ => self.blocker_question_inputs[index]
                    .read(cx)
                    .text_snapshot()
                    .trim()
                    .to_string(),
            };
            if !answer.is_empty() {
                answered_lines.push(format!("{}. {} -> {answer}", index + 1, question.prompt));
            }
        }
        let general_reply = match submitted_general {
            Some(text) => text.trim().to_string(),
            None => self
                .blocker_input
                .read(cx)
                .text_snapshot()
                .trim()
                .to_string(),
        };
        if !general_reply.is_empty() {
            answered_lines.push(general_reply);
        }
        if answered_lines.is_empty() {
            return;
        }
        let combined = answered_lines.join("\n");
        self.resolve_active_blocker(&combined, cx);
    }

    fn sync_blocker_inputs_if_needed(&mut self, cx: &mut Context<Self>) {
        let current_blocker_id = self
            .state
            .active_project()
            .and_then(|project| project.blocker.as_ref())
            .map(|blocker| blocker.id.clone());
        if current_blocker_id != self.blocker_inputs_for_id {
            self.blocker_inputs_for_id = current_blocker_id;
            self.reset_blocker_question_inputs(cx);
        }
    }

    fn reset_blocker_question_inputs(&mut self, cx: &mut Context<Self>) {
        for input in &self.blocker_question_inputs {
            input.update(cx, |field, cx| field.set_text("", cx));
        }
        self.blocker_input
            .update(cx, |field, cx| field.set_text("", cx));
    }

    pub fn dismiss_blocker_popup(&mut self, blocker_id: &str, cx: &mut Context<Self>) {
        self.dismissed_blocker_ids.insert(blocker_id.to_string());
        cx.notify();
    }

    pub fn reopen_blocker_popup(
        &mut self,
        blocker_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismissed_blocker_ids.remove(blocker_id);
        let handle = self.blocker_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn clear_project_blocker(&mut self, project_id: &str, cx: &mut Context<Self>) {
        if let Some(cleared) = self.state.clear_project_blocker(project_id) {
            self.dismissed_blocker_ids.remove(&cleared.id);
        }
        self.daemon
            .send(ClientCommand::ClearProjectBlocker(project_id.to_string()));
        cx.notify();
    }

    pub fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self.state.active_project_id.clone() else {
            return;
        };
        self.state.cancel_project_streaming(&project_id);
        self.daemon
            .send(ClientCommand::CancelProjectTurn(project_id));
        cx.notify();
    }

    pub fn copy_text_to_clipboard(&mut self, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.show_notice("Copied to clipboard", cx);
    }

    pub fn jump_to_next_blocked_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blocked: Vec<(String, String)> = self
            .state
            .projects
            .iter()
            .filter(|project| !project.archived)
            .filter_map(|project| {
                let blocker = project.blocker.as_ref()?;
                Some((project.id.clone(), blocker.id.clone()))
            })
            .collect();
        if blocked.is_empty() {
            self.show_notice("No blocked projects", cx);
            return;
        }
        let current_id = self.state.active_project_id.as_deref();
        let target = blocked
            .iter()
            .find(|(project_id, _)| Some(project_id.as_str()) != current_id)
            .or_else(|| blocked.first())
            .cloned();
        if let Some((project_id, blocker_id)) = target {
            self.dismissed_blocker_ids.remove(&blocker_id);
            self.select_project(&project_id, window, cx);
        }
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_palette_open = true;
        self.command_palette_input
            .update(cx, |field, cx| field.set_text("", cx));
        let handle = self.command_palette_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        if self.command_palette_open {
            self.command_palette_open = false;
            cx.notify();
        }
    }

    fn execute_first_palette_match(&mut self, raw_query: &str, cx: &mut Context<Self>) {
        let query = raw_query.trim().to_lowercase();
        self.command_palette_open = false;
        if query.is_empty() {
            cx.notify();
            return;
        }
        if "settings".contains(&query) || "subagents".contains(&query) {
            self.open_view(ActiveView::Settings, cx);
            return;
        }
        if "github".contains(&query) || "prs".contains(&query) {
            self.open_view(ActiveView::Github, cx);
            return;
        }
        if "tickets".contains(&query) {
            self.open_view(ActiveView::Tickets, cx);
            return;
        }
        if "brain".contains(&query) {
            self.open_view(ActiveView::Brain, cx);
            return;
        }
        if let Some(project_id) = self
            .state
            .projects
            .iter()
            .filter(|project| !project.archived)
            .find(|project| project.name.to_lowercase().contains(&query))
            .map(|project| project.id.clone())
        {
            self.active_view = ActiveView::Chat;
            self.state.select_project(&project_id);
            self.daemon.send(ClientCommand::SelectProject(project_id));
        }
        cx.notify();
    }

    pub fn delete_project(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.state.delete_project(project_id);
        self.daemon
            .send(ClientCommand::DeleteProject(project_id.to_string()));
        cx.notify();
    }

    pub fn start_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_view = ActiveView::Chat;
        self.model_menu_open = false;
        self.new_task_pattern_id = None;
        self.new_task_title_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.new_task_prompt_input.update(cx, |input, cx| {
            input.clear(window, cx);
            input.set_placeholder(self.new_task_mode.placeholder(), cx);
        });
        self.state.start_new_project();
        self.daemon.send(ClientCommand::NewProject);
        let handle = self.new_task_prompt_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn select_subagent(
        &mut self,
        project_id: &str,
        subagent_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_view = ActiveView::Chat;
        self.state.select_subagent(project_id, subagent_id);
        self.daemon.send(ClientCommand::SelectSubagent {
            project_id: project_id.to_string(),
            subagent_id: subagent_id.to_string(),
        });
        let handle = self.composer_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn trigger_create_subagent(
        &mut self,
        kind: SubagentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.subagent_name_input.read(cx).text_snapshot();
        if name.trim().is_empty() {
            return;
        }
        self.subagent_name_input.update(cx, |input, cx| {
            input.clear(window, cx);
        });
        self.create_subagent(&name, kind, cx);
    }

    pub fn create_subagent(&mut self, raw_name: &str, kind: SubagentKind, cx: &mut Context<Self>) {
        let trimmed = raw_name.trim();
        let Some(project_id) = self.state.active_project_id.clone() else {
            self.show_notice("Start a project first to add subagents", cx);
            return;
        };
        if trimmed.is_empty() {
            return;
        }
        let role_prompt = match kind {
            SubagentKind::Permanent => {
                format!("You are `{trimmed}`, a permanent specialist subagent for this project.")
            }
            SubagentKind::Temporary => {
                format!("You are `{trimmed}`, a focused temporary subagent for a single task.")
            }
        };
        self.state
            .create_subagent(&project_id, trimmed, kind, role_prompt.clone(), None);
        self.daemon.send(ClientCommand::CreateSubagent {
            project_id,
            request: CreateSubagentRequest {
                name: trimmed.to_string(),
                kind,
                role_prompt,
                model_id: None,
            },
        });
        cx.notify();
    }

    pub fn delete_subagent(&mut self, project_id: &str, subagent_id: &str, cx: &mut Context<Self>) {
        self.state.remove_subagent(project_id, subagent_id);
        self.daemon.send(ClientCommand::DeleteSubagent {
            project_id: project_id.to_string(),
            subagent_id: subagent_id.to_string(),
        });
        cx.notify();
    }

    pub fn clear_temporary_subagents(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.state.clear_completed_temporary_subagents(project_id);
        self.daemon.send(ClientCommand::ClearTemporarySubagents(
            project_id.to_string(),
        ));
        cx.notify();
    }

    pub fn open_view(&mut self, view: ActiveView, cx: &mut Context<Self>) {
        self.active_view = view;
        self.state.status_notice = None;
        match view {
            ActiveView::Github => {
                if self.github_data.authored_prs.is_empty()
                    && self.github_data.review_requested_prs.is_empty()
                    && !self.github_loading
                {
                    self.refresh_github(cx);
                    return;
                }
            }
            ActiveView::Tickets => {
                if self.tickets_data.tickets.is_empty() && !self.tickets_loading {
                    self.refresh_tickets(cx);
                    return;
                }
            }
            ActiveView::Brain => {
                if self.brain_data.entries.is_empty() && !self.brain_loading {
                    self.refresh_brain(cx);
                    return;
                }
            }
            ActiveView::Settings | ActiveView::Chat => {}
        }
        cx.notify();
    }

    pub fn toggle_template_kind(&mut self, cx: &mut Context<Self>) {
        self.template_kind = match self.template_kind {
            SubagentKind::Temporary => SubagentKind::Permanent,
            SubagentKind::Permanent => SubagentKind::Temporary,
        };
        cx.notify();
    }

    pub fn cycle_template_model(&mut self, cx: &mut Context<Self>) {
        if self.models.is_empty() {
            self.template_model_id = None;
            cx.notify();
            return;
        }
        self.template_model_id = match self.template_model_id.as_deref() {
            None => Some(self.models[0].id.clone()),
            Some(current) => match self.models.iter().position(|model| model.id == current) {
                Some(idx) if idx + 1 < self.models.len() => Some(self.models[idx + 1].id.clone()),
                _ => None,
            },
        };
        cx.notify();
    }

    pub fn edit_subagent_template(&mut self, template_id: &str, cx: &mut Context<Self>) {
        let Some(template) = self
            .state
            .subagent_templates
            .iter()
            .find(|item| item.id == template_id)
            .cloned()
        else {
            return;
        };
        self.template_editing_id = Some(template.id);
        self.template_kind = template.default_kind;
        self.template_model_id = template.model_id;
        self.template_name_input
            .update(cx, |field, cx| field.set_text(&template.name, cx));
        self.template_purpose_input
            .update(cx, |field, cx| field.set_text(&template.purpose, cx));
        self.template_prompt_input
            .update(cx, |field, cx| field.set_text(&template.role_prompt, cx));
        cx.notify();
    }

    pub fn cancel_edit_subagent_template(&mut self, cx: &mut Context<Self>) {
        self.template_editing_id = None;
        self.template_kind = SubagentKind::Temporary;
        self.template_model_id = None;
        self.template_name_input
            .update(cx, |field, cx| field.set_text("", cx));
        self.template_purpose_input
            .update(cx, |field, cx| field.set_text("", cx));
        self.template_prompt_input
            .update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    pub fn save_subagent_template(&mut self, cx: &mut Context<Self>) {
        let name = self
            .template_name_input
            .read(cx)
            .text_snapshot()
            .trim()
            .to_string();
        let purpose = self
            .template_purpose_input
            .read(cx)
            .text_snapshot()
            .trim()
            .to_string();
        let role_prompt = self
            .template_prompt_input
            .read(cx)
            .text_snapshot()
            .trim()
            .to_string();
        if name.is_empty() || purpose.is_empty() {
            return;
        }
        let id = self
            .template_editing_id
            .clone()
            .unwrap_or_else(|| slugify_template_id(&name));
        let template = SubagentTemplate {
            id,
            name,
            purpose,
            role_prompt,
            default_kind: self.template_kind,
            model_id: self.template_model_id.clone(),
        };
        self.state.upsert_subagent_template(template);
        self.persist_subagent_templates();
        self.cancel_edit_subagent_template(cx);
    }

    pub fn delete_subagent_template(&mut self, template_id: &str, cx: &mut Context<Self>) {
        if self.template_editing_id.as_deref() == Some(template_id) {
            self.cancel_edit_subagent_template(cx);
        }
        if self.state.remove_subagent_template(template_id) {
            self.persist_subagent_templates();
        }
        cx.notify();
    }

    fn persist_subagent_templates(&self) {
        self.daemon
            .send(ClientCommand::UpdateSettings(UpdateSettingsRequest {
                subagent_templates: Some(self.state.subagent_templates.clone()),
                ..Default::default()
            }));
    }

    pub fn run_subagent_review(&mut self, cx: &mut Context<Self>) {
        if self.subagent_review_loading {
            return;
        }
        self.subagent_review_loading = true;
        self.daemon.send(ClientCommand::ReviewSubagents);
        cx.notify();
    }

    pub fn apply_subagent_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(suggestion) = self.subagent_review.as_mut().and_then(|review| {
            if index < review.suggestions.len() {
                Some(review.suggestions.remove(index))
            } else {
                None
            }
        }) else {
            return;
        };
        self.apply_single_suggestion(suggestion);
        self.persist_subagent_templates();
        cx.notify();
    }

    pub fn apply_all_subagent_suggestions(&mut self, cx: &mut Context<Self>) {
        let suggestions: Vec<SubagentModificationSuggestion> = self
            .subagent_review
            .as_mut()
            .map(|review| std::mem::take(&mut review.suggestions))
            .unwrap_or_default();
        if suggestions.is_empty() {
            return;
        }
        for suggestion in suggestions {
            self.apply_single_suggestion(suggestion);
        }
        self.persist_subagent_templates();
        cx.notify();
    }

    fn apply_single_suggestion(&mut self, suggestion: SubagentModificationSuggestion) {
        match suggestion.action.to_lowercase().as_str() {
            "remove" => {
                self.state.remove_subagent_template(&suggestion.template_id);
            }
            _ => {
                let id = if suggestion.template_id.trim().is_empty() {
                    slugify_template_id(&suggestion.name)
                } else {
                    suggestion.template_id
                };
                self.state.upsert_subagent_template(SubagentTemplate {
                    id,
                    name: suggestion.name,
                    purpose: suggestion.purpose,
                    role_prompt: suggestion.role_prompt,
                    default_kind: suggestion.default_kind,
                    model_id: suggestion.suggested_model_id,
                });
            }
        }
    }

    pub fn refresh_github(&mut self, cx: &mut Context<Self>) {
        self.github_loading = true;
        self.daemon.send(ClientCommand::LoadGithub);
        cx.notify();
    }

    pub fn set_github_tab(&mut self, tab: GithubTab, cx: &mut Context<Self>) {
        self.github_tab = tab;
        cx.notify();
    }

    pub fn refresh_tickets(&mut self, cx: &mut Context<Self>) {
        self.tickets_loading = true;
        self.daemon.send(ClientCommand::LoadTickets);
        cx.notify();
    }

    pub fn set_ticket_filter(&mut self, filter: TicketFilter, cx: &mut Context<Self>) {
        self.ticket_filter = filter;
        cx.notify();
    }

    pub fn trigger_create_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ticket_input.update(cx, |input, cx| {
            input.submit_current(window, cx);
        });
    }

    pub fn create_ticket(&mut self, raw_title: &str, _cx: &mut Context<Self>) {
        let trimmed = raw_title.trim();
        if trimmed.is_empty() {
            return;
        }
        self.daemon
            .send(ClientCommand::CreateTicket(CreateTicketRequest {
                title: trimmed.to_string(),
                description: String::new(),
                project_id: self.state.active_project_id.clone(),
            }));
    }

    pub fn cycle_ticket_status(
        &mut self,
        ticket_id: &str,
        current: TicketStatus,
        cx: &mut Context<Self>,
    ) {
        self.daemon.send(ClientCommand::UpdateTicket {
            ticket_id: ticket_id.to_string(),
            request: UpdateTicketRequest {
                status: Some(current.next()),
                ..Default::default()
            },
        });
        cx.notify();
    }

    pub fn delete_ticket(&mut self, ticket_id: &str, cx: &mut Context<Self>) {
        self.daemon
            .send(ClientCommand::DeleteTicket(ticket_id.to_string()));
        cx.notify();
    }

    pub fn refresh_brain(&mut self, cx: &mut Context<Self>) {
        self.brain_loading = true;
        self.daemon.send(ClientCommand::LoadBrain);
        cx.notify();
    }

    pub fn set_brain_tab(&mut self, tab: BrainTab, cx: &mut Context<Self>) {
        self.brain_tab = tab;
        cx.notify();
    }

    pub fn select_brain_memory(&mut self, memory_id: &str, cx: &mut Context<Self>) {
        self.selected_brain_id = Some(memory_id.to_string());
        self.daemon
            .send(ClientCommand::LoadBrainMemory(memory_id.to_string()));
        cx.notify();
    }

    pub fn ask_buster_about(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.active_view = ActiveView::Chat;
        self.state.start_new_project();
        self.daemon.send(ClientCommand::NewProject);
        self.submit_prompt(prompt, cx);
        let handle = self.composer_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.state.toggle_sidebar();
        cx.notify();
    }

    pub fn toggle_right_panel(&mut self, cx: &mut Context<Self>) {
        self.state.toggle_right_panel();
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        self.state.go_back();
        cx.notify();
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        self.state.go_forward();
        cx.notify();
    }

    pub fn cycle_access_level(&mut self, cx: &mut Context<Self>) {
        self.state.cycle_access_level();
        self.daemon
            .send(ClientCommand::UpdateSettings(UpdateSettingsRequest {
                access_level: Some(self.state.access_level),
                ..Default::default()
            }));
        cx.notify();
    }

    pub fn cycle_reasoning_effort(&mut self, cx: &mut Context<Self>) {
        self.state.cycle_reasoning_effort();
        self.daemon
            .send(ClientCommand::UpdateSettings(UpdateSettingsRequest {
                reasoning_effort: Some(self.state.reasoning_effort),
                ..Default::default()
            }));
        cx.notify();
    }

    pub fn toggle_model_menu(&mut self, cx: &mut Context<Self>) {
        if self.model_menu_open {
            self.close_model_menu(cx);
            return;
        }
        if let Some(closed_at) = self.model_menu_closed_at
            && closed_at.elapsed() < Duration::from_millis(250)
        {
            self.model_menu_closed_at = None;
            return;
        }
        self.model_menu_open = true;
        cx.notify();
    }

    pub fn close_model_menu(&mut self, cx: &mut Context<Self>) {
        if self.model_menu_open {
            self.model_menu_open = false;
            self.model_menu_closed_at = Some(Instant::now());
            cx.notify();
        }
    }

    pub fn select_model(&mut self, model_id: &str, cx: &mut Context<Self>) {
        self.state.set_active_model(model_id);
        self.model_menu_open = false;
        self.model_menu_closed_at = None;
        self.daemon
            .send(ClientCommand::UpdateSettings(UpdateSettingsRequest {
                active_model_id: Some(model_id.to_string()),
                ..Default::default()
            }));
        cx.notify();
    }

    pub fn show_notice(&mut self, notice: &str, cx: &mut Context<Self>) {
        self.state.set_notice(notice);
        cx.notify();
    }

    fn on_new_chat(&mut self, _: &NewChat, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new_project(window, cx);
    }

    fn on_toggle_command_palette(
        &mut self,
        _: &ToggleCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette_open {
            self.close_command_palette(cx);
            self.focus_composer(window, cx);
        } else {
            self.open_command_palette(window, cx);
        }
    }

    fn on_open_settings(&mut self, _: &OpenSettings, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_view(ActiveView::Settings, cx);
    }

    fn on_cancel_active_turn(
        &mut self,
        _: &CancelActiveTurn,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_active_turn(cx);
    }

    fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_view = ActiveView::Chat;
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn on_switch_to_chat(&mut self, _: &SwitchToChat, window: &mut Window, cx: &mut Context<Self>) {
        self.open_view(ActiveView::Chat, cx);
        self.focus_composer(window, cx);
    }

    fn on_switch_to_github(
        &mut self,
        _: &SwitchToGithub,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_view(ActiveView::Github, cx);
    }

    fn on_switch_to_tickets(
        &mut self,
        _: &SwitchToTickets,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_view(ActiveView::Tickets, cx);
    }

    fn on_switch_to_brain(
        &mut self,
        _: &SwitchToBrain,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_view(ActiveView::Brain, cx);
    }

    fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar(cx);
    }

    fn on_toggle_right_panel(
        &mut self,
        _: &ToggleRightPanel,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_right_panel(cx);
    }

    fn on_navigate_back(&mut self, _: &NavigateBack, _window: &mut Window, cx: &mut Context<Self>) {
        self.go_back(cx);
    }

    fn on_navigate_forward(
        &mut self,
        _: &NavigateForward,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_forward(cx);
    }

    fn on_close_popups(&mut self, _: &ClosePopups, _window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette_open {
            self.close_command_palette(cx);
            return;
        }
        self.close_model_menu(cx);
        if let Some(blocker_id) = self
            .state
            .active_project()
            .and_then(|project| project.blocker.as_ref())
            .map(|blocker| blocker.id.clone())
        {
            self.dismissed_blocker_ids.insert(blocker_id);
            cx.notify();
        }
    }
}

impl Focusable for BusterApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for BusterApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_blocker_inputs_if_needed(cx);
        let sidebar_open = self.state.sidebar_open;
        let palette_open = self.command_palette_open;
        div()
            .relative()
            .size_full()
            .bg(Theme::workspace_bg())
            .text_color(Theme::text_primary())
            .flex()
            .flex_row()
            .track_focus(&self.focus_handle(cx))
            .on_action(cx.listener(Self::on_new_chat))
            .on_action(cx.listener(Self::on_toggle_command_palette))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_cancel_active_turn))
            .on_action(cx.listener(Self::on_focus_composer))
            .on_action(cx.listener(Self::on_switch_to_chat))
            .on_action(cx.listener(Self::on_switch_to_github))
            .on_action(cx.listener(Self::on_switch_to_tickets))
            .on_action(cx.listener(Self::on_switch_to_brain))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_right_panel))
            .on_action(cx.listener(Self::on_navigate_back))
            .on_action(cx.listener(Self::on_navigate_forward))
            .on_action(cx.listener(Self::on_close_popups))
            .when(sidebar_open, |root| {
                root.child(render_sidebar(
                    &self.state,
                    self.active_view,
                    self.archived_open,
                    cx,
                ))
            })
            .child(render_workspace(self, cx))
            .when(palette_open, |root| {
                root.child(render_command_palette(self, cx))
            })
    }
}

fn render_command_palette(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let query = app
        .command_palette_input
        .read(cx)
        .text_snapshot()
        .trim()
        .to_lowercase();
    let projects: Vec<(String, String, bool)> = app
        .state
        .projects
        .iter()
        .filter(|project| !project.archived)
        .filter(|project| query.is_empty() || project.name.to_lowercase().contains(&query))
        .take(8)
        .map(|project| {
            (
                project.id.clone(),
                project.name.clone(),
                project.blocker.is_some(),
            )
        })
        .collect();
    let views: Vec<(&'static str, &'static str, ActiveView)> = [
        ("Github", "Cmd+2", ActiveView::Github),
        ("Tickets", "Cmd+3", ActiveView::Tickets),
        ("Brain", "Cmd+4", ActiveView::Brain),
        ("Settings & Subagents", "Cmd+,", ActiveView::Settings),
    ]
    .into_iter()
    .filter(|(label, _, _)| query.is_empty() || label.to_lowercase().contains(&query))
    .collect();

    div()
        .id("command-palette-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x00000088))
        .flex()
        .items_start()
        .justify_center()
        .pt(px(96.0))
        .px(px(24.0))
        .on_scroll(|_event, _window, cx| cx.stop_propagation())
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.close_command_palette(cx);
        }))
        .child(
            div()
                .id("command-palette-card")
                .w(px(520.0))
                .max_w_full()
                .max_h(px(420.0))
                .rounded(px(14.0))
                .bg(Theme::composer_card_bg())
                .border_1()
                .border_color(Theme::composer_card_border())
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_click(|_event, _window, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(11.0))
                        .border_b_1()
                        .border_color(Theme::divider())
                        .child(app.command_palette_input.clone()),
                )
                .child(
                    div()
                        .id("command-palette-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .when(query.is_empty() || "new project".contains(&query), |list| {
                            list.child(
                                div()
                                    .id("palette-new-project")
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                    .on_click(cx.listener(|app, _event, window, cx| {
                                        app.close_command_palette(cx);
                                        app.start_new_project(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Theme::text_primary())
                                            .child("New project"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(Theme::text_subtle())
                                            .child("Cmd+N"),
                                    ),
                            )
                        })
                        .children(projects.into_iter().map(|(project_id, name, blocked)| {
                            let select_id = project_id.clone();
                            div()
                                .id(SharedString::from(format!("palette-proj-{project_id}")))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(7.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                .on_click(cx.listener(move |app, _event, window, cx| {
                                    app.close_command_palette(cx);
                                    app.select_project(&select_id, window, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(Theme::text_primary())
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(if blocked {
                                            rgb(0xf48c8c).into()
                                        } else {
                                            Theme::text_subtle()
                                        })
                                        .child(if blocked { "Blocked" } else { "Project" }),
                                )
                        }))
                        .children(views.into_iter().map(|(label, shortcut, target_view)| {
                            div()
                                .id(SharedString::from(format!("palette-view-{label}")))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(7.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    app.close_command_palette(cx);
                                    app.open_view(target_view, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(Theme::text_secondary())
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(Theme::text_subtle())
                                        .child(shortcut),
                                )
                        })),
                ),
        )
}

fn slugify_template_id(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("agent-{}", uuid::Uuid::new_v4().simple())
    } else {
        trimmed
    }
}
