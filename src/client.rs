use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::config::{
    DEFAULT_DAEMON_PORT, buster_data_dir, load_or_create_config, read_local_token,
};
use crate::protocol::{
    BrainNoteResponse, BrainViewData, CreateSubagentRequest, CreateTicketRequest, GithubViewData,
    ResolveProjectBlockerRequest, ServerEvent, SetProjectArchivedRequest, SetProjectGroupRequest,
    SetProjectPhaseRequest, SubagentReviewData, SubmitPromptRequest, SubmitPromptResponse,
    TicketsViewData, UpdateSettingsRequest, UpdateTicketRequest, WorkspaceSnapshot,
};
use crate::state::ProjectPhase;

#[derive(Clone, Debug)]
pub enum DaemonUpdate {
    Snapshot(Box<WorkspaceSnapshot>),
    Github(GithubViewData),
    Tickets(TicketsViewData),
    Brain(BrainViewData),
    BrainNote(BrainNoteResponse),
    SubagentReview(SubagentReviewData),
}

#[derive(Clone)]
pub struct DaemonClient {
    base_url: String,
    ws_url: String,
    local_token: String,
    http: reqwest::Client,
}

impl DaemonClient {
    pub fn from_local_environment() -> Result<Self> {
        let data_dir = buster_data_dir()?;
        let config = load_or_create_config(&data_dir).unwrap_or_default();
        let port = std::env::var("BUSTER_DAEMON_PORT")
            .ok()
            .and_then(|raw| raw.parse::<u16>().ok())
            .unwrap_or(config.port);
        let base_url = std::env::var("BUSTER_DAEMON_URL")
            .unwrap_or_else(|_| format!("http://127.0.0.1:{port}"));
        let ws_url = base_url
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1)
            + "/api/v1/events";
        let local_token = read_local_token(&data_dir)?.unwrap_or_default();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            base_url,
            ws_url,
            local_token,
            http,
        })
    }

    pub fn spawn_background_runtime(
        update_tx: mpsc::UnboundedSender<DaemonUpdate>,
    ) -> Arc<DaemonBridge> {
        let (command_tx, mut command_rx) = mpsc::unbounded_channel::<ClientCommand>();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => return,
            };
            runtime.block_on(async move {
                let client = match ensure_connected_client().await {
                    Ok(client) => client,
                    Err(_) => return,
                };

                if let Ok(initial) = client.fetch_state().await {
                    let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(initial)));
                }

                let ws_client = client.clone();
                let ws_tx = update_tx.clone();
                tokio::spawn(async move {
                    loop {
                        let _ = ws_client.stream_events(&ws_tx).await;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                });

                while let Some(command) = command_rx.recv().await {
                    match command {
                        ClientCommand::SelectRepo(repo_id) => {
                            if let Ok(snapshot) = client.select_repo(&repo_id).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SelectProject(project_id) => {
                            if let Ok(snapshot) = client.select_project(&project_id).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SetProjectGroup { project_id, group } => {
                            if let Ok(snapshot) = client.set_project_group(&project_id, group).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SetProjectArchived {
                            project_id,
                            archived,
                        } => {
                            if let Ok(snapshot) =
                                client.set_project_archived(&project_id, archived).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SetProjectPhase { project_id, phase } => {
                            if let Ok(snapshot) = client.set_project_phase(&project_id, phase).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::ResolveProjectBlocker {
                            project_id,
                            resolution,
                        } => {
                            if let Ok(snapshot) = client
                                .resolve_project_blocker(&project_id, &resolution)
                                .await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::ClearProjectBlocker(project_id) => {
                            if let Ok(snapshot) = client.clear_project_blocker(&project_id).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::CancelProjectTurn(project_id) => {
                            if let Ok(snapshot) = client.cancel_project_turn(&project_id).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::DeleteProject(project_id) => {
                            if let Ok(snapshot) = client.delete_project(&project_id).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::NewProject => {
                            if let Ok(snapshot) = client.start_new_project().await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::CreateSubagent {
                            project_id,
                            request,
                        } => {
                            if let Ok(snapshot) = client.create_subagent(&project_id, request).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SelectSubagent {
                            project_id,
                            subagent_id,
                        } => {
                            if let Ok(snapshot) =
                                client.select_subagent(&project_id, &subagent_id).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::DeleteSubagent {
                            project_id,
                            subagent_id,
                        } => {
                            if let Ok(snapshot) =
                                client.delete_subagent(&project_id, &subagent_id).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::ClearTemporarySubagents(project_id) => {
                            if let Ok(snapshot) =
                                client.clear_temporary_subagents(&project_id).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::SubmitPrompt(request) => {
                            if let Ok(response) = client.submit_prompt(request).await {
                                let _ = update_tx
                                    .send(DaemonUpdate::Snapshot(Box::new(response.snapshot)));
                            }
                        }
                        ClientCommand::UpdateSettings(request) => {
                            if let Ok(snapshot) = client.update_settings(request).await {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::LoadGithub => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone.fetch_github_view().await.unwrap_or_else(
                                    |error| GithubViewData {
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    },
                                );
                                let _ = tx_clone.send(DaemonUpdate::Github(data));
                            });
                        }
                        ClientCommand::LoadTickets => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone.fetch_tickets_view().await.unwrap_or_else(
                                    |error| TicketsViewData {
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    },
                                );
                                let _ = tx_clone.send(DaemonUpdate::Tickets(data));
                            });
                        }
                        ClientCommand::CreateTicket(request) => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone
                                    .create_ticket(request)
                                    .await
                                    .unwrap_or_else(|error| TicketsViewData {
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    });
                                let _ = tx_clone.send(DaemonUpdate::Tickets(data));
                            });
                        }
                        ClientCommand::UpdateTicket { ticket_id, request } => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone
                                    .update_ticket(&ticket_id, request)
                                    .await
                                    .unwrap_or_else(|error| TicketsViewData {
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    });
                                let _ = tx_clone.send(DaemonUpdate::Tickets(data));
                            });
                        }
                        ClientCommand::DeleteTicket(ticket_id) => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone
                                    .delete_ticket(&ticket_id)
                                    .await
                                    .unwrap_or_else(|error| TicketsViewData {
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    });
                                let _ = tx_clone.send(DaemonUpdate::Tickets(data));
                            });
                        }
                        ClientCommand::DeleteAnalysisPattern(pattern_id) => {
                            if let Ok(snapshot) = client.delete_analysis_pattern(&pattern_id).await
                            {
                                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
                            }
                        }
                        ClientCommand::LoadBrain => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data =
                                    client_clone
                                        .fetch_brain_view()
                                        .await
                                        .unwrap_or_else(|error| BrainViewData {
                                            error: Some(error.to_string()),
                                            ..Default::default()
                                        });
                                let _ = tx_clone.send(DaemonUpdate::Brain(data));
                            });
                        }
                        ClientCommand::ReviewSubagents => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let review =
                                    client_clone
                                        .review_subagents()
                                        .await
                                        .unwrap_or_else(|error| SubagentReviewData {
                                            error: Some(error.to_string()),
                                            ..Default::default()
                                        });
                                let _ = tx_clone.send(DaemonUpdate::SubagentReview(review));
                            });
                        }
                        ClientCommand::LoadBrainMemory(memory_id) => {
                            let client_clone = client.clone();
                            let tx_clone = update_tx.clone();
                            tokio::spawn(async move {
                                let data = client_clone
                                    .fetch_brain_memory(&memory_id)
                                    .await
                                    .unwrap_or_else(|error| BrainNoteResponse {
                                        id: memory_id,
                                        error: Some(error.to_string()),
                                        ..Default::default()
                                    });
                                let _ = tx_clone.send(DaemonUpdate::BrainNote(data));
                            });
                        }
                    }
                }
            });
        });
        Arc::new(DaemonBridge { command_tx })
    }

    pub async fn health(&self) -> Result<()> {
        let response = self
            .http
            .get(format!("{}/api/v1/health", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?;
        if response.status().is_success() {
            Ok(())
        } else {
            anyhow::bail!("daemon health check returned {}", response.status())
        }
    }

    pub async fn fetch_state(&self) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .get(format!("{}/api/v1/state", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn select_repo(&self, repo_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!("{}/api/v1/repos/{repo_id}/select", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn select_project(&self, project_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/select",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn set_project_group(
        &self,
        project_id: &str,
        group: Option<String>,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .patch(format!(
                "{}/api/v1/projects/{project_id}/group",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&SetProjectGroupRequest { group })
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn set_project_archived(
        &self,
        project_id: &str,
        archived: bool,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .patch(format!(
                "{}/api/v1/projects/{project_id}/archive",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&SetProjectArchivedRequest { archived })
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn set_project_phase(
        &self,
        project_id: &str,
        phase: ProjectPhase,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .patch(format!(
                "{}/api/v1/projects/{project_id}/phase",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&SetProjectPhaseRequest { phase })
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn resolve_project_blocker(
        &self,
        project_id: &str,
        resolution: &str,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/blocker/resolve",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&ResolveProjectBlockerRequest {
                resolution: resolution.to_string(),
            })
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn clear_project_blocker(&self, project_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .delete(format!(
                "{}/api/v1/projects/{project_id}/blocker",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn cancel_project_turn(&self, project_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/cancel",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn delete_project(&self, project_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .delete(format!("{}/api/v1/projects/{project_id}", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn start_new_project(&self) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!("{}/api/v1/projects", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn create_subagent(
        &self,
        project_id: &str,
        request: CreateSubagentRequest,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/subagents",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn select_subagent(
        &self,
        project_id: &str,
        subagent_id: &str,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/subagents/{subagent_id}/select",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn delete_subagent(
        &self,
        project_id: &str,
        subagent_id: &str,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .delete(format!(
                "{}/api/v1/projects/{project_id}/subagents/{subagent_id}",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn clear_temporary_subagents(&self, project_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/projects/{project_id}/subagents/clear-temporary",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn submit_prompt(
        &self,
        request: SubmitPromptRequest,
    ) -> Result<SubmitPromptResponse> {
        let response = self
            .http
            .post(format!("{}/api/v1/prompts", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn update_settings(
        &self,
        request: UpdateSettingsRequest,
    ) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .patch(format!("{}/api/v1/settings", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn review_subagents(&self) -> Result<SubagentReviewData> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/settings/subagents/review",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn fetch_github_view(&self) -> Result<GithubViewData> {
        let response = self
            .http
            .get(format!("{}/api/v1/views/github", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn fetch_tickets_view(&self) -> Result<TicketsViewData> {
        let response = self
            .http
            .get(format!("{}/api/v1/views/tickets", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn create_ticket(&self, request: CreateTicketRequest) -> Result<TicketsViewData> {
        let response = self
            .http
            .post(format!("{}/api/v1/views/tickets", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn update_ticket(
        &self,
        ticket_id: &str,
        request: UpdateTicketRequest,
    ) -> Result<TicketsViewData> {
        let response = self
            .http
            .patch(format!(
                "{}/api/v1/views/tickets/{ticket_id}",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn delete_ticket(&self, ticket_id: &str) -> Result<TicketsViewData> {
        let response = self
            .http
            .delete(format!(
                "{}/api/v1/views/tickets/{ticket_id}",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn delete_analysis_pattern(&self, pattern_id: &str) -> Result<WorkspaceSnapshot> {
        let response = self
            .http
            .delete(format!(
                "{}/api/v1/analysis-patterns/{pattern_id}",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn fetch_brain_view(&self) -> Result<BrainViewData> {
        let response = self
            .http
            .get(format!("{}/api/v1/views/brain", self.base_url))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn fetch_brain_memory(&self, memory_id: &str) -> Result<BrainNoteResponse> {
        let response = self
            .http
            .get(format!(
                "{}/api/v1/views/brain/memory/{memory_id}",
                self.base_url
            ))
            .header("x-buster-local-token", &self.local_token)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json().await?)
    }

    async fn stream_events(&self, update_tx: &mpsc::UnboundedSender<DaemonUpdate>) -> Result<()> {
        let mut request = self.ws_url.as_str().into_client_request()?;
        if let Ok(header_value) = HeaderValue::from_str(&self.local_token) {
            request
                .headers_mut()
                .insert("x-buster-local-token", header_value);
        }
        let (ws_stream, _) = tokio_tungstenite::connect_async(request).await?;
        let (_, mut ws_read) = ws_stream.split();
        while let Some(Ok(message)) = ws_read.next().await {
            if let tokio_tungstenite::tungstenite::Message::Text(raw) = message
                && let Ok(event) = serde_json::from_str::<ServerEvent>(raw.as_str())
            {
                let snapshot = match event {
                    ServerEvent::Snapshot(snapshot) | ServerEvent::StateChanged(snapshot) => {
                        snapshot
                    }
                };
                let _ = update_tx.send(DaemonUpdate::Snapshot(Box::new(snapshot)));
            }
        }
        Ok(())
    }
}

pub enum ClientCommand {
    SelectRepo(String),
    SelectProject(String),
    SetProjectGroup {
        project_id: String,
        group: Option<String>,
    },
    SetProjectArchived {
        project_id: String,
        archived: bool,
    },
    SetProjectPhase {
        project_id: String,
        phase: ProjectPhase,
    },
    ResolveProjectBlocker {
        project_id: String,
        resolution: String,
    },
    ClearProjectBlocker(String),
    CancelProjectTurn(String),
    DeleteProject(String),
    NewProject,
    CreateSubagent {
        project_id: String,
        request: CreateSubagentRequest,
    },
    SelectSubagent {
        project_id: String,
        subagent_id: String,
    },
    DeleteSubagent {
        project_id: String,
        subagent_id: String,
    },
    ClearTemporarySubagents(String),
    SubmitPrompt(SubmitPromptRequest),
    UpdateSettings(UpdateSettingsRequest),
    LoadGithub,
    LoadTickets,
    CreateTicket(CreateTicketRequest),
    UpdateTicket {
        ticket_id: String,
        request: UpdateTicketRequest,
    },
    DeleteTicket(String),
    DeleteAnalysisPattern(String),
    LoadBrain,
    ReviewSubagents,
    LoadBrainMemory(String),
}

pub struct DaemonBridge {
    command_tx: mpsc::UnboundedSender<ClientCommand>,
}

impl DaemonBridge {
    pub fn send(&self, command: ClientCommand) {
        let _ = self.command_tx.send(command);
    }
}

async fn ensure_connected_client() -> Result<DaemonClient> {
    if let Ok(client) = DaemonClient::from_local_environment()
        && client.health().await.is_ok()
    {
        return Ok(client);
    }

    if std::env::var("BUSTER_DAEMON_URL").is_err()
        && std::env::var("BUSTER_DAEMON_MANAGED").is_err()
    {
        let _ = spawn_sibling_daemon();
        for _attempt in 0..20 {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if let Ok(client) = DaemonClient::from_local_environment()
                && client.health().await.is_ok()
            {
                return Ok(client);
            }
        }
    }

    DaemonClient::from_local_environment().context("unable to connect to busterd")
}

fn spawn_sibling_daemon() -> Result<()> {
    let current_exe = std::env::current_exe()?;
    let sibling = current_exe
        .parent()
        .map(|parent| parent.join("busterd"))
        .context("unable to resolve busterd binary path")?;
    if !sibling.exists() {
        anyhow::bail!("busterd binary not found alongside buster");
    }
    let port = std::env::var("BUSTER_DAEMON_PORT")
        .ok()
        .and_then(|raw| raw.parse::<u16>().ok())
        .unwrap_or(DEFAULT_DAEMON_PORT);
    Command::new(sibling)
        .args(["--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
