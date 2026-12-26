pub mod harness;
pub mod review;
pub mod safeguards;
pub mod tools;
pub mod views;
pub mod web;
pub mod wif;
pub mod worktree;

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, broadcast, mpsc};

use crate::config::{
    DaemonConfig, ModelDefinition, load_or_create_config, load_or_create_local_token,
    state_file_path,
};
use crate::daemon::harness::{HarnessRunContext, run_harness};
use crate::daemon::tools::{BoxFuture, SubagentHost};
use crate::daemon::wif::{AgentStreamEvent, WifClient};
use crate::protocol::{
    AuthenticatedPeer, BrainNoteResponse, BrainViewData, CreateSubagentRequest,
    CreateTicketRequest, GithubViewData, HealthResponse, ResolveProjectBlockerRequest, ServerEvent,
    SetProjectArchivedRequest, SetProjectGroupRequest, SetProjectPhaseRequest,
    SubagentModificationSuggestion, SubagentPerformanceStat, SubagentReviewData,
    SubmitPromptRequest, SubmitPromptResponse, TailscaleStatus, TicketsViewData,
    UpdateSettingsRequest, UpdateTicketRequest, WorkspaceSnapshot,
};
use crate::state::{
    Project, ProjectBlocker, ProjectPhase, ProjectPipelineState, ProjectSpec, SubagentKind,
    SubagentStatus, SubagentTemplate, TaskMode, WorkspaceState, default_repos,
};
use crate::tailscale::{
    CachedTailscaleWhois, TailscaleAuthorizer, TailscaleCli, WhoisLookup, normalize_allowlist,
};

pub struct DaemonRuntime {
    pub config: DaemonConfig,
    pub data_dir: PathBuf,
    pub state_path: PathBuf,
    pub workspace: RwLock<WorkspaceState>,
    pub wif_client: Arc<WifClient>,
    pub authorizer: TailscaleAuthorizer,
    pub tailscale_status: RwLock<TailscaleStatus>,
    pub events_tx: broadcast::Sender<ServerEvent>,
    pub connected_clients: AtomicUsize,
    pub active_turns: tokio::sync::Mutex<HashMap<String, tokio::task::AbortHandle>>,
}

impl DaemonRuntime {
    pub fn from_data_dir(
        data_dir: PathBuf,
        port_override: Option<u16>,
        extra_allowed_logins: Vec<String>,
    ) -> Result<Arc<Self>> {
        let mut config = load_or_create_config(&data_dir)?;
        if let Some(port) = port_override {
            config.port = port;
        }
        for login in extra_allowed_logins {
            if !config.allowed_tailscale_logins.contains(&login) {
                config.allowed_tailscale_logins.push(login);
            }
        }

        let local_token = load_or_create_local_token(&data_dir)?;
        let state_path = state_file_path(&data_dir);
        let workspace = load_workspace_state(&state_path);

        let (tailscale_status, whois): (TailscaleStatus, Option<Arc<dyn WhoisLookup>>) =
            match TailscaleCli::discover() {
                Some(cli) => {
                    let status = cli.probe_status(config.port, &config.allowed_tailscale_logins);
                    let lookup: Arc<dyn WhoisLookup> = Arc::new(CachedTailscaleWhois::new(cli));
                    (status, Some(lookup))
                }
                None => (
                    TailscaleStatus {
                        allowed_logins: normalize_allowlist(&config.allowed_tailscale_logins, None),
                        ..Default::default()
                    },
                    None,
                ),
            };

        let authorizer =
            TailscaleAuthorizer::new(tailscale_status.allowed_logins.clone(), local_token, whois);
        let wif_client = Arc::new(WifClient::new(config.wif.clone()));
        let (events_tx, _) = broadcast::channel(128);

        Ok(Arc::new(Self {
            config,
            data_dir,
            state_path,
            workspace: RwLock::new(workspace),
            wif_client,
            authorizer,
            tailscale_status: RwLock::new(tailscale_status),
            events_tx,
            connected_clients: AtomicUsize::new(0),
            active_turns: tokio::sync::Mutex::new(HashMap::new()),
        }))
    }

    pub fn for_testing(
        data_dir: PathBuf,
        config: DaemonConfig,
        authorizer: TailscaleAuthorizer,
        tailscale_status: TailscaleStatus,
    ) -> Arc<Self> {
        let state_path = state_file_path(&data_dir);
        let wif_client = Arc::new(WifClient::new(config.wif.clone()));
        let (events_tx, _) = broadcast::channel(128);
        Arc::new(Self {
            config,
            data_dir,
            state_path,
            workspace: RwLock::new(WorkspaceState::default()),
            wif_client,
            authorizer,
            tailscale_status: RwLock::new(tailscale_status),
            events_tx,
            connected_clients: AtomicUsize::new(0),
            active_turns: tokio::sync::Mutex::new(HashMap::new()),
        })
    }

    pub async fn snapshot(&self) -> WorkspaceSnapshot {
        let workspace = self.workspace.read().await.clone();
        let tailscale = self.tailscale_status.read().await.clone();
        let models = self
            .config
            .models
            .iter()
            .map(ModelDefinition::summary)
            .collect();
        let analysis_patterns = views::load_analysis_patterns(&self.data_dir);
        WorkspaceSnapshot {
            workspace,
            models,
            analysis_patterns,
            tailscale,
            connected_clients: self.connected_clients.load(Ordering::Relaxed),
        }
    }

    pub async fn persist_and_broadcast(&self) -> WorkspaceSnapshot {
        let snapshot = self.snapshot().await;
        if let Ok(serialized) = serde_json::to_string_pretty(&snapshot.workspace) {
            let _ = fs::write(&self.state_path, serialized);
        }
        let _ = self
            .events_tx
            .send(ServerEvent::StateChanged(snapshot.clone()));
        snapshot
    }

    pub async fn broadcast_snapshot(&self) -> WorkspaceSnapshot {
        let snapshot = self.snapshot().await;
        let _ = self
            .events_tx
            .send(ServerEvent::StateChanged(snapshot.clone()));
        snapshot
    }

    pub fn find_model(&self, model_id: &str) -> ModelDefinition {
        self.config
            .models
            .iter()
            .find(|model| model.id == model_id)
            .cloned()
            .unwrap_or_else(|| self.config.models[0].clone())
    }
}

pub fn build_router(runtime: Arc<DaemonRuntime>) -> Router {
    Router::new()
        .route("/", get(handle_web_index))
        .route("/manifest.webmanifest", get(handle_web_manifest))
        .route("/icon.svg", get(handle_web_icon))
        .route("/install", get(handle_ota_install_page))
        .route("/install/manifest.plist", get(handle_ota_manifest))
        .route("/install/Buster.ipa", get(handle_ota_ipa))
        .route("/api/v1/health", get(handle_health))
        .route("/api/v1/state", get(handle_state))
        .route("/api/v1/repos/{repo_id}/select", post(handle_select_repo))
        .route("/api/v1/projects", post(handle_new_project))
        .route(
            "/api/v1/projects/{project_id}",
            axum::routing::delete(handle_delete_project),
        )
        .route(
            "/api/v1/projects/{project_id}/select",
            post(handle_select_project),
        )
        .route(
            "/api/v1/projects/{project_id}/group",
            patch(handle_set_project_group),
        )
        .route(
            "/api/v1/projects/{project_id}/archive",
            patch(handle_set_project_archived),
        )
        .route(
            "/api/v1/projects/{project_id}/phase",
            patch(handle_set_project_phase),
        )
        .route(
            "/api/v1/projects/{project_id}/blocker/resolve",
            post(handle_resolve_project_blocker),
        )
        .route(
            "/api/v1/projects/{project_id}/blocker",
            axum::routing::delete(handle_clear_project_blocker),
        )
        .route(
            "/api/v1/projects/{project_id}/cancel",
            post(handle_cancel_project_turn),
        )
        .route(
            "/api/v1/projects/{project_id}/subagents",
            post(handle_create_subagent),
        )
        .route(
            "/api/v1/projects/{project_id}/subagents/clear-temporary",
            post(handle_clear_temporary_subagents),
        )
        .route(
            "/api/v1/projects/{project_id}/subagents/{subagent_id}/select",
            post(handle_select_subagent),
        )
        .route(
            "/api/v1/projects/{project_id}/subagents/{subagent_id}",
            axum::routing::delete(handle_delete_subagent),
        )
        .route("/api/v1/prompts", post(handle_submit_prompt))
        .route("/api/v1/settings", patch(handle_update_settings))
        .route(
            "/api/v1/settings/subagents/review",
            post(handle_review_subagents),
        )
        .route("/api/v1/events", get(handle_events_ws))
        .route("/api/v1/views/github", get(handle_github_view))
        .route(
            "/api/v1/views/tickets",
            get(handle_tickets_view).post(handle_create_ticket),
        )
        .route(
            "/api/v1/views/tickets/{ticket_id}",
            patch(handle_update_ticket).delete(handle_delete_ticket),
        )
        .route("/api/v1/views/brain", get(handle_brain_view))
        .route(
            "/api/v1/views/brain/memory/{memory_id}",
            get(handle_brain_memory),
        )
        .route(
            "/api/v1/analysis-patterns/{pattern_id}",
            axum::routing::delete(handle_delete_analysis_pattern),
        )
        .with_state(runtime)
}

pub async fn bind_listeners(
    runtime: &Arc<DaemonRuntime>,
) -> Result<Vec<(SocketAddr, TcpListener)>> {
    let port = runtime.config.port;
    let loopback_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let loopback_listener = TcpListener::bind(loopback_addr)
        .await
        .with_context(|| format!("failed binding loopback listener on {loopback_addr}"))?;
    let mut listeners = vec![(loopback_listener.local_addr()?, loopback_listener)];

    let maybe_tailscale_ip = {
        let status = runtime.tailscale_status.read().await;
        if status.running {
            status
                .tailscale_ipv4
                .as_deref()
                .and_then(|raw| raw.parse::<Ipv4Addr>().ok())
        } else {
            None
        }
    };

    if let Some(tailscale_ip) = maybe_tailscale_ip {
        let tailscale_addr = SocketAddr::new(IpAddr::V4(tailscale_ip), port);
        if let Ok(tailscale_listener) = TcpListener::bind(tailscale_addr).await
            && let Ok(local_addr) = tailscale_listener.local_addr()
        {
            listeners.push((local_addr, tailscale_listener));
        }
    }

    let bound_addresses: Vec<String> = listeners.iter().map(|(addr, _)| addr.to_string()).collect();
    {
        let mut status = runtime.tailscale_status.write().await;
        status.bound_addresses = bound_addresses;
    }

    Ok(listeners)
}

pub async fn serve(runtime: Arc<DaemonRuntime>) -> Result<()> {
    let listeners = bind_listeners(&runtime).await?;
    serve_listeners(runtime, listeners).await
}

/// Serves the given listeners and keeps watching Tailscale so the tailnet
/// address gets bound when Tailscale comes up after busterd started (or its IP
/// changes). Needed for the iOS remote to reach the Mac directly over the tailnet.
pub async fn serve_listeners(
    runtime: Arc<DaemonRuntime>,
    listeners: Vec<(SocketAddr, TcpListener)>,
) -> Result<()> {
    let router = build_router(runtime.clone());

    let mut handles = Vec::new();
    for (_addr, listener) in listeners {
        handles.push(spawn_listener(router.clone(), listener));
    }
    handles.push(tokio::spawn(watch_tailscale_binding(runtime, router)));

    for handle in handles {
        let _ = handle.await;
    }
    Ok(())
}

fn spawn_listener(router: Router, listener: TcpListener) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    })
}

const TAILSCALE_REPROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

async fn watch_tailscale_binding(runtime: Arc<DaemonRuntime>, router: Router) {
    let Some(cli) = TailscaleCli::discover() else {
        return;
    };
    let port = runtime.config.port;
    let mut tailnet: Option<(Ipv4Addr, tokio::task::JoinHandle<()>)> = None;
    // Adopt an address bound at startup by bind_listeners.
    {
        let status = runtime.tailscale_status.read().await;
        if let Some(ip) = status
            .tailscale_ipv4
            .as_deref()
            .and_then(|raw| raw.parse::<Ipv4Addr>().ok())
            && status
                .bound_addresses
                .contains(&SocketAddr::new(IpAddr::V4(ip), port).to_string())
        {
            tailnet = Some((ip, tokio::spawn(std::future::pending())));
        }
    }

    loop {
        tokio::time::sleep(TAILSCALE_REPROBE_INTERVAL).await;
        let configured = runtime.config.allowed_tailscale_logins.clone();
        let probe_cli = cli.clone();
        let Ok(fresh) =
            tokio::task::spawn_blocking(move || probe_cli.probe_status(port, &configured)).await
        else {
            continue;
        };
        let wanted = fresh
            .tailscale_ipv4
            .as_deref()
            .and_then(|raw| raw.parse::<Ipv4Addr>().ok())
            .filter(|_| fresh.running);

        let current = tailnet.as_ref().map(|(ip, _)| *ip);
        if wanted != current {
            // Drop a stale tailnet listener if the IP changed or Tailscale stopped
            // (startup-bound listeners can't be aborted; binding again is harmless).
            if let Some((_, handle)) = tailnet.take() {
                handle.abort();
            }
            if let Some(ip) = wanted {
                let addr = SocketAddr::new(IpAddr::V4(ip), port);
                match TcpListener::bind(addr).await {
                    Ok(listener) => {
                        eprintln!("busterd: Tailscale up, now listening on {addr}");
                        tailnet = Some((ip, spawn_listener(router.clone(), listener)));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                        tailnet = Some((ip, tokio::spawn(std::future::pending())));
                    }
                    Err(error) => eprintln!("busterd: failed binding {addr}: {error}"),
                }
            }
        }

        let mut status = runtime.tailscale_status.write().await;
        let mut bound = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port).to_string()];
        if let Some((ip, _)) = tailnet.as_ref() {
            bound.push(SocketAddr::new(IpAddr::V4(*ip), port).to_string());
        }
        status.running = fresh.running;
        status.backend_state = fresh.backend_state;
        status.tailscale_ipv4 = fresh.tailscale_ipv4;
        status.dns_name = fresh.dns_name;
        status.bound_addresses = bound;
    }
}

fn authorize(
    runtime: &DaemonRuntime,
    connect_info: ConnectInfo<SocketAddr>,
    headers: &HeaderMap,
) -> Result<AuthenticatedPeer, Response> {
    runtime
        .authorizer
        .authorize_request(connect_info.0.ip(), headers)
        .map_err(|reason| {
            (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": reason })),
            )
                .into_response()
        })
}

async fn handle_web_index(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(web::index_html_response())
}

async fn handle_web_manifest(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(web::manifest_response())
}

async fn handle_web_icon(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(web::icon_svg_response())
}

async fn handle_ota_install_page(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let base_url = resolve_ota_base_url(&runtime, &headers).await;
    Ok(web::ota_install_page_response(&runtime.data_dir, &base_url))
}

async fn handle_ota_manifest(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let base_url = resolve_ota_base_url(&runtime, &headers).await;
    Ok(web::ota_manifest_response(&base_url))
}

async fn handle_ota_ipa(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(web::ota_ipa_response(&runtime.data_dir))
}

async fn resolve_ota_base_url(runtime: &DaemonRuntime, headers: &HeaderMap) -> String {
    if let Some(host) = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return format!("https://{host}");
    }
    let ts = runtime.tailscale_status.read().await;
    if let Some(dns) = ts.dns_name.as_deref().filter(|value| !value.is_empty()) {
        return format!("https://{dns}");
    }
    format!("http://127.0.0.1:{}", runtime.config.port)
}
async fn handle_health(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<HealthResponse>, Response> {
    let peer = authorize(&runtime, connect_info, &headers)?;
    let tailscale = runtime.tailscale_status.read().await.clone();
    Ok(Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION").to_string(),
        peer,
        tailscale,
    }))
}

async fn handle_state(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(runtime.snapshot().await))
}

async fn handle_select_repo(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(repo_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.select_repo(&repo_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_select_project(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.select_project(&project_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_set_project_group(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(request): Json<SetProjectGroupRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.set_project_group(&project_id, request.group);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_set_project_archived(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(request): Json<SetProjectArchivedRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.set_project_archived(&project_id, request.archived);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_set_project_phase(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(request): Json<SetProjectPhaseRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.set_project_phase(&project_id, request.phase);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_resolve_project_blocker(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(request): Json<ResolveProjectBlockerRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let resolution = request.resolution.trim().to_string();
    if resolution.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "resolution cannot be empty" })),
        )
            .into_response());
    }
    let (cleared, phase, pipeline) = {
        let mut workspace = runtime.workspace.write().await;
        let phase = workspace
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.phase)
            .unwrap_or(ProjectPhase::Executing);
        let pipeline = workspace.project_pipeline(&project_id);
        (
            workspace.clear_project_blocker(&project_id),
            phase,
            pipeline,
        )
    };
    let lowered_resolution = resolution.to_lowercase();
    if phase == ProjectPhase::Reviewing && pipeline.review_passed {
        if lowered_resolution.contains("done locally") || lowered_resolution.contains("no github") {
            {
                let mut workspace = runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&project_id, |state| {
                    state.user_review_approved = true;
                });
                workspace.set_project_phase(&project_id, ProjectPhase::Completed);
            }
            return Ok(Json(runtime.persist_and_broadcast().await));
        }
        if lowered_resolution.contains("approve")
            || lowered_resolution.contains("pr stack")
            || lowered_resolution == "yes"
            || lowered_resolution == "ok"
        {
            {
                let mut workspace = runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&project_id, |state| {
                    state.user_review_approved = true;
                });
                workspace.set_project_phase(&project_id, ProjectPhase::Stacking);
            }
            let response = start_prompt_turn(
                runtime,
                SubmitPromptRequest {
                    prompt: format!(
                        "User approved final review ({resolution}). Project is now in Stacking phase: call `project_prepare_pr_stack` to build and test the ordered PR stack."
                    ),
                    repo_id: None,
                    project_id: Some(project_id),
                    subagent_id: None,
                    model_id: None,
                    task_mode: None,
                    title: None,
                    pattern_id: None,
                },
            )
            .await?;
            return Ok(Json(response.snapshot));
        }
        {
            let mut workspace = runtime.workspace.write().await;
            workspace.mutate_project_pipeline(&project_id, |state| {
                state.review_passed = false;
                state.user_review_approved = false;
            });
            workspace.set_project_phase(&project_id, ProjectPhase::Executing);
        }
    } else if phase == ProjectPhase::Publishing && pipeline.stack_verified {
        if lowered_resolution.contains("local")
            || lowered_resolution.contains("cancel")
            || lowered_resolution == "no"
        {
            {
                let mut workspace = runtime.workspace.write().await;
                workspace.set_project_phase(&project_id, ProjectPhase::Completed);
            }
            return Ok(Json(runtime.persist_and_broadcast().await));
        }
        {
            let mut workspace = runtime.workspace.write().await;
            workspace.mutate_project_pipeline(&project_id, |state| {
                state.user_publish_approved = true;
            });
        }
        let response = start_prompt_turn(
            runtime,
            SubmitPromptRequest {
                prompt: format!(
                    "User approved GitHub publish ({resolution}). Call `github_publish_stack` now to push branches and open draft PRs."
                ),
                repo_id: None,
                project_id: Some(project_id),
                subagent_id: None,
                model_id: None,
                task_mode: None,
                title: None,
                pattern_id: None,
            },
        )
        .await?;
        return Ok(Json(response.snapshot));
    }
    let prompt = match (phase, cleared) {
        (ProjectPhase::Scoping, Some(blocker)) => format!(
            "User responded to scoping popup ({}): {resolution}\n\nIf scope is now clear, call `project_finalize_scope` and start dispatching tickets; otherwise call `project_raise_blocker` for any remaining critical question.",
            blocker.title
        ),
        (ProjectPhase::Scoping, None) => format!(
            "User responded: {resolution}\n\nCall `project_finalize_scope` if ready, or `project_raise_blocker` if critical questions remain."
        ),
        (_, Some(blocker)) => format!(
            "Blocker resolved ({}): {resolution}\n\nContinue autonomous execution.",
            blocker.title
        ),
        (_, None) => format!("Blocker resolved: {resolution}\n\nContinue autonomous execution."),
    };
    let response = start_prompt_turn(
        runtime,
        SubmitPromptRequest {
            prompt,
            repo_id: None,
            project_id: Some(project_id),
            subagent_id: None,
            model_id: None,
            task_mode: None,
            title: None,
            pattern_id: None,
        },
    )
    .await?;
    Ok(Json(response.snapshot))
}

async fn handle_clear_project_blocker(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.clear_project_blocker(&project_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_cancel_project_turn(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    if let Some(abort_handle) = runtime.active_turns.lock().await.remove(&project_id) {
        abort_handle.abort();
    }
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.cancel_project_streaming(&project_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_delete_project(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let worktree_cleanup = {
        let mut workspace = runtime.workspace.write().await;
        let info = workspace
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .and_then(|project| {
                project.worktree_repo_root.clone().map(|repo_root| {
                    (
                        repo_root,
                        project.path.clone(),
                        project.worktree_branch.clone(),
                    )
                })
            });
        workspace.delete_project(&project_id);
        info
    };
    if let Some((repo_root, worktree_path, branch_name)) = worktree_cleanup {
        let data_dir = runtime.data_dir.clone();
        tokio::spawn(async move {
            worktree::remove_worktree(
                &data_dir,
                &repo_root,
                &worktree_path,
                branch_name.as_deref(),
            )
            .await;
        });
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_new_project(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.start_new_project();
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_create_subagent(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    Json(request): Json<CreateSubagentRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.create_subagent(
            &project_id,
            &request.name,
            request.kind,
            request.role_prompt,
            request.model_id,
        );
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_select_subagent(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((project_id, subagent_id)): Path<(String, String)>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.select_subagent(&project_id, &subagent_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_delete_subagent(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((project_id, subagent_id)): Path<(String, String)>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.remove_subagent(&project_id, &subagent_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_clear_temporary_subagents(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.clear_completed_temporary_subagents(&project_id);
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_update_settings(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<UpdateSettingsRequest>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    {
        let mut workspace = runtime.workspace.write().await;
        if let Some(access_level) = request.access_level {
            workspace.access_level = access_level;
        }
        if let Some(model_profile) = request.model_profile {
            workspace.model_profile = model_profile;
        }
        if let Some(reasoning_effort) = request.reasoning_effort {
            workspace.reasoning_effort = reasoning_effort;
        }
        if let Some(model_id) = request.active_model_id
            && runtime
                .config
                .models
                .iter()
                .any(|model| model.id == model_id)
        {
            workspace.set_active_model(model_id);
        }
        if let Some(templates) = request.subagent_templates {
            workspace.subagent_templates = templates;
        }
    }
    Ok(Json(runtime.persist_and_broadcast().await))
}

async fn handle_review_subagents(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<SubagentReviewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let (templates, active_model_id, stats, recent_runs_json, review_metrics_json) = {
        let workspace = runtime.workspace.read().await;
        let stats = compute_subagent_performance_stats(&workspace, &runtime.config.models);
        let recent_runs = collect_recent_subagent_runs(&workspace);
        let review_metrics: Vec<_> = workspace
            .projects
            .iter()
            .flat_map(|project| project.pipeline.review_metrics.iter().cloned())
            .collect();
        (
            workspace.subagent_templates.clone(),
            workspace.active_model_id.clone(),
            stats,
            recent_runs,
            review_metrics,
        )
    };
    let available_models: Vec<_> = runtime
        .config
        .models
        .iter()
        .map(|model| {
            serde_json::json!({
                "id": model.id,
                "name": model.name,
                "provider": model.provider.label(),
            })
        })
        .collect();
    let reviewer_model = runtime.find_model(&active_model_id);
    let system_prompt = "You review a coding orchestrator's subagent roster in Buster, including its Dragonfly review specialists (`reviewer`, `comment-reviewer`, `dedup-reviewer`, `tester`, plus optional `review-correctness`, `review-simplification`, `review-deploy`). Analyze configured subagents, observed execution stats, Dragonfly specialist metrics (findings, blocking catches, latency, errors), and available models. Recommend concrete model-to-purpose pairings (e.g. strongest cross-provider reasoning model for correctness/deploy review, fast high-value models for scouting, comments, dedup, or test review) and any prompt/roster updates. Respond ONLY with valid JSON matching: {\"summary\":\"1-2 concise sentences\",\"suggestions\":[{\"action\":\"update|add|remove\",\"template_id\":\"slug\",\"name\":\"Display Name\",\"purpose\":\"When orchestrator should pick this subagent\",\"role_prompt\":\"Concise worker instructions\",\"default_kind\":\"temporary|permanent\",\"suggested_model_id\":\"model-id-or-null\",\"rationale\":\"One short sentence why\"}]}. Keep suggestions to at most 6 concrete items. Only use model IDs from available_models (or null for Active model).";
    let user_payload = serde_json::json!({
        "active_model_id": active_model_id,
        "available_models": available_models,
        "configured_subagents": templates,
        "observed_stats": stats,
        "recent_runs": recent_runs_json,
        "dragonfly_review_metrics": review_metrics_json,
    });
    let raw_reply = runtime
        .wif_client
        .complete_single_turn_text(
            &reviewer_model,
            system_prompt,
            &serde_json::to_string_pretty(&user_payload).unwrap_or_default(),
        )
        .await;
    let reviewed_at = current_utc_stamp();
    match raw_reply {
        Ok(text) => {
            let (summary, suggestions, parse_error) =
                parse_subagent_review_response(&text, &runtime.config.models);
            Ok(Json(SubagentReviewData {
                summary,
                stats,
                suggestions,
                reviewed_at,
                error: parse_error,
            }))
        }
        Err(error) => Ok(Json(SubagentReviewData {
            summary: "Observed performance stats collected; model review failed.".to_string(),
            stats,
            suggestions: Vec::new(),
            reviewed_at,
            error: Some(error),
        })),
    }
}

fn compute_subagent_performance_stats(
    workspace: &WorkspaceState,
    models: &[ModelDefinition],
) -> Vec<SubagentPerformanceStat> {
    let mut stats: Vec<SubagentPerformanceStat> = workspace
        .subagent_templates
        .iter()
        .map(|template| {
            let configured_model = template
                .model_id
                .as_deref()
                .and_then(|id| models.iter().find(|model| model.id == id))
                .map(|model| model.name.clone())
                .unwrap_or_else(|| "Active model".to_string());
            let mut total_runs = 0;
            let mut completed_runs = 0;
            let mut failed_runs = 0;
            let mut total_tool_calls = 0;
            let mut failed_tool_calls = 0;
            let mut duration_sum: u64 = 0;
            let mut duration_count: u64 = 0;

            for project in &workspace.projects {
                for sub in &project.subagents {
                    let matches_template = sub
                        .template_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&template.id))
                        || (sub.template_id.is_none()
                            && sub
                                .name
                                .to_lowercase()
                                .contains(&template.id.to_lowercase()));
                    if !matches_template {
                        continue;
                    }
                    total_runs += 1;
                    match sub.status {
                        SubagentStatus::Completed => completed_runs += 1,
                        SubagentStatus::Failed => failed_runs += 1,
                        SubagentStatus::Idle | SubagentStatus::Running => {}
                    }
                    for message in &sub.messages {
                        total_tool_calls += message.tool_calls.len();
                        failed_tool_calls += message
                            .tool_calls
                            .iter()
                            .filter(|call| call.is_error)
                            .count();
                    }
                    if let Some(ms) = sub.last_duration_ms {
                        duration_sum += ms;
                        duration_count += 1;
                    }
                }
                for metric in &project.pipeline.review_metrics {
                    if metric.template_id.eq_ignore_ascii_case(&template.id) {
                        total_runs += 1;
                        if metric.had_error {
                            failed_runs += 1;
                        } else {
                            completed_runs += 1;
                        }
                        total_tool_calls += metric.findings_count;
                        failed_tool_calls += metric.blocking_count;
                        duration_sum += metric.duration_ms;
                        duration_count += 1;
                    }
                }
            }
            SubagentPerformanceStat {
                template_id: template.id.clone(),
                template_name: template.name.clone(),
                configured_model,
                total_runs,
                completed_runs,
                failed_runs,
                total_tool_calls,
                failed_tool_calls,
                avg_duration_ms: duration_sum.checked_div(duration_count),
            }
        })
        .collect();
    if stats.is_empty() {
        let mut total_runs = 0;
        let mut completed_runs = 0;
        let mut failed_runs = 0;
        for project in &workspace.projects {
            for sub in &project.subagents {
                total_runs += 1;
                if sub.status == SubagentStatus::Completed {
                    completed_runs += 1;
                } else if sub.status == SubagentStatus::Failed {
                    failed_runs += 1;
                }
            }
        }
        if total_runs > 0 {
            stats.push(SubagentPerformanceStat {
                template_id: "unassigned".to_string(),
                template_name: "Unassigned".to_string(),
                configured_model: "Active model".to_string(),
                total_runs,
                completed_runs,
                failed_runs,
                total_tool_calls: 0,
                failed_tool_calls: 0,
                avg_duration_ms: None,
            });
        }
    }
    stats
}

fn collect_recent_subagent_runs(workspace: &WorkspaceState) -> Vec<serde_json::Value> {
    let mut runs = Vec::new();
    for project in workspace.projects.iter().rev() {
        for sub in project.subagents.iter().rev() {
            let tool_calls: usize = sub.messages.iter().map(|msg| msg.tool_calls.len()).sum();
            let tool_errors: usize = sub
                .messages
                .iter()
                .flat_map(|msg| msg.tool_calls.iter())
                .filter(|call| call.is_error)
                .count();
            let last_preview: String = sub
                .messages
                .last()
                .map(|msg| msg.body.chars().take(180).collect())
                .unwrap_or_default();
            runs.push(serde_json::json!({
                "project": project.name,
                "subagent": sub.name,
                "template_id": sub.template_id,
                "model_id": sub.model_id,
                "status": sub.status.label(),
                "duration_ms": sub.last_duration_ms,
                "tool_calls": tool_calls,
                "tool_errors": tool_errors,
                "last_output_preview": last_preview,
            }));
            if runs.len() >= 20 {
                return runs;
            }
        }
    }
    runs
}

fn parse_subagent_review_response(
    raw_text: &str,
    models: &[ModelDefinition],
) -> (String, Vec<SubagentModificationSuggestion>, Option<String>) {
    let trimmed = raw_text.trim();
    let json_slice = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map(str::trim)
        .or_else(|| {
            let start = trimmed.find('{')?;
            let end = trimmed.rfind('}')?;
            trimmed.get(start..=end)
        })
        .unwrap_or(trimmed);
    let parsed: serde_json::Value = match serde_json::from_str(json_slice) {
        Ok(value) => value,
        Err(error) => {
            return (
                trimmed.chars().take(300).collect(),
                Vec::new(),
                Some(format!("Review response was not valid JSON: {error}")),
            );
        }
    };
    let summary = parsed
        .get("summary")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Review completed.")
        .trim()
        .to_string();
    let mut suggestions = Vec::new();
    if let Some(items) = parsed
        .get("suggestions")
        .and_then(serde_json::Value::as_array)
    {
        for item in items.iter().take(6) {
            let Ok(mut suggestion) =
                serde_json::from_value::<SubagentModificationSuggestion>(item.clone())
            else {
                continue;
            };
            if let Some(model_id) = suggestion.suggested_model_id.as_deref()
                && !models.iter().any(|model| model.id == model_id)
            {
                suggestion.suggested_model_id = None;
            }
            suggestions.push(suggestion);
        }
    }
    (summary, suggestions, None)
}

fn current_utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let minutes = (secs / 60) % 60;
    let hours = (secs / 3600) % 24;
    format!("{hours:02}:{minutes:02} UTC")
}

async fn handle_submit_prompt(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<SubmitPromptRequest>,
) -> Result<Json<SubmitPromptResponse>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let response = start_prompt_turn(runtime, request).await?;
    Ok(Json(response))
}

async fn start_prompt_turn(
    runtime: Arc<DaemonRuntime>,
    request: SubmitPromptRequest,
) -> Result<SubmitPromptResponse, Response> {
    let trimmed = request.prompt.trim().to_string();
    if trimmed.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "prompt cannot be empty" })),
        )
            .into_response());
    }

    let (project_id, subagent_id, message_index, needs_worktree) = {
        let mut workspace = runtime.workspace.write().await;
        let existed_before = request
            .project_id
            .as_deref()
            .or(workspace.active_project_id.as_deref())
            .is_some_and(|id| workspace.projects.iter().any(|project| project.id == id));
        let Some((project_id, subagent_id, message_index)) = workspace.begin_prompt_turn(
            &trimmed,
            request.repo_id.as_deref(),
            request.project_id.as_deref(),
            request.subagent_id.as_deref(),
            request.model_id.as_deref(),
            request.task_mode,
            request.title.as_deref(),
            request.pattern_id.as_deref(),
        ) else {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "unable to start prompt turn" })),
            )
                .into_response());
        };
        let needs_worktree = if !existed_before {
            workspace
                .projects
                .iter()
                .find(|item| item.id == project_id)
                .filter(|project| project.task_mode == TaskMode::Coding)
                .map(|project| {
                    (
                        project.repo_id.clone(),
                        project.path.clone(),
                        project.name.clone(),
                    )
                })
        } else {
            None
        };
        (project_id, subagent_id, message_index, needs_worktree)
    };

    if let Some((repo_id, repo_path, project_name)) = needs_worktree
        && let Some(provisioned) = worktree::provision_worktree(
            &repo_path,
            &runtime.data_dir,
            &repo_id,
            &project_id,
            &project_name,
            &runtime.config.branch_prefix,
        )
        .await
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.set_project_worktree(
            &project_id,
            provisioned.path,
            provisioned.branch,
            provisioned.repo_root,
        );
    }

    let run_context = {
        let workspace = runtime.workspace.read().await;
        let project = workspace
            .projects
            .iter()
            .find(|item| item.id == project_id)
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": "active project not found" })),
                )
                    .into_response()
            })?;
        let (history, role_prompt, model_override) = if let Some(sub_id) = subagent_id.as_deref() {
            let subagent = project.subagents.iter().find(|sub| sub.id == sub_id);
            (
                subagent
                    .map(|sub| sub.messages[..message_index].to_vec())
                    .unwrap_or_default(),
                subagent.map(|sub| sub.role_prompt.clone()),
                subagent.and_then(|sub| sub.model_id.clone()),
            )
        } else {
            (project.messages[..message_index].to_vec(), None, None)
        };
        let effective_model_id =
            model_override.unwrap_or_else(|| workspace.active_model_id.clone());
        let model_definition = runtime.find_model(&effective_model_id);
        let subagent_host: Option<Arc<dyn SubagentHost>> = if subagent_id.is_none() {
            Some(Arc::new(DaemonSubagentHost {
                runtime: runtime.clone(),
                project_id: project.id.clone(),
            }))
        } else {
            None
        };
        let selected_pattern = project
            .pattern_id
            .as_deref()
            .and_then(|pattern_id| views::find_analysis_pattern(&runtime.data_dir, pattern_id));
        HarnessRunContext {
            project_id: project.id,
            repo_id: project.repo_id,
            project_path: project.path,
            data_dir: runtime.data_dir.clone(),
            integrations: runtime.config.integrations.clone(),
            history,
            model: model_definition,
            access_level: workspace.access_level,
            reasoning_effort: workspace.reasoning_effort,
            task_mode: project.task_mode,
            selected_pattern,
            project_spec: project.spec,
            role_prompt,
            subagent_host,
        }
    };

    let snapshot = runtime.persist_and_broadcast().await;

    let runtime_for_turn = runtime.clone();
    let project_id_for_turn = project_id.clone();
    let subagent_id_for_turn = subagent_id.clone();
    let turn_key = project_id.clone();
    let runtime_for_cleanup = runtime.clone();
    let handle = tokio::spawn(async move {
        let _ = execute_turn_into_state(
            runtime_for_turn,
            project_id_for_turn.clone(),
            subagent_id_for_turn,
            message_index,
            run_context,
        )
        .await;
        runtime_for_cleanup
            .active_turns
            .lock()
            .await
            .remove(&project_id_for_turn);
    });
    if let Some(previous) = runtime
        .active_turns
        .lock()
        .await
        .insert(turn_key, handle.abort_handle())
    {
        previous.abort();
    }

    Ok(SubmitPromptResponse {
        project_id,
        subagent_id,
        message_index,
        snapshot,
    })
}

async fn execute_turn_into_state(
    runtime: Arc<DaemonRuntime>,
    project_id: String,
    subagent_id: Option<String>,
    message_index: usize,
    run_context: HarnessRunContext,
) -> Result<String, String> {
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AgentStreamEvent>();
    let wif_client = runtime.wif_client.clone();
    let runner_handle =
        tokio::spawn(async move { run_harness(run_context, wif_client, event_tx).await });

    let mut collected_text = String::new();
    let mut last_broadcast = Instant::now() - std::time::Duration::from_secs(1);
    let mut last_persist = Instant::now() - std::time::Duration::from_secs(2);
    while let Some(event) = event_rx.recv().await {
        let is_lifecycle_event = matches!(
            event,
            AgentStreamEvent::ToolStarted { .. } | AgentStreamEvent::ToolFinished { .. }
        );
        {
            let mut workspace = runtime.workspace.write().await;
            match event {
                AgentStreamEvent::TextDelta(chunk) => {
                    collected_text.push_str(&chunk);
                    workspace.append_assistant_delta(
                        &project_id,
                        subagent_id.as_deref(),
                        message_index,
                        &chunk,
                    );
                }
                AgentStreamEvent::ThinkingDelta(chunk) => {
                    workspace.append_assistant_thinking(
                        &project_id,
                        subagent_id.as_deref(),
                        message_index,
                        &chunk,
                    );
                }
                AgentStreamEvent::ToolStarted { id, name, summary } => {
                    workspace.record_tool_started(
                        &project_id,
                        subagent_id.as_deref(),
                        message_index,
                        id,
                        name,
                        summary,
                    );
                }
                AgentStreamEvent::ToolFinished {
                    id,
                    output,
                    is_error,
                } => {
                    workspace.record_tool_finished(
                        &project_id,
                        subagent_id.as_deref(),
                        message_index,
                        &id,
                        output,
                        is_error,
                    );
                }
            }
        }
        if is_lifecycle_event || last_persist.elapsed() >= std::time::Duration::from_millis(1000) {
            let _ = runtime.persist_and_broadcast().await;
            last_persist = Instant::now();
            last_broadcast = last_persist;
        } else if last_broadcast.elapsed() >= std::time::Duration::from_millis(50) {
            let _ = runtime.broadcast_snapshot().await;
            last_broadcast = Instant::now();
        }
    }

    let (fallback, failed, return_result) = match runner_handle.await {
        Ok(Ok(())) => (Some("Done.".to_string()), false, Ok(collected_text)),
        Ok(Err(error_message)) => {
            eprintln!("busterd turn error ({project_id}): {error_message}");
            (
                Some(format!("Harness error: {error_message}")),
                true,
                Err(error_message),
            )
        }
        Err(join_error) => {
            eprintln!("busterd turn task failed ({project_id}): {join_error}");
            (
                Some(format!("Harness task failed: {join_error}")),
                true,
                Err(format!("Harness task failed: {join_error}")),
            )
        }
    };
    {
        let mut workspace = runtime.workspace.write().await;
        workspace.finish_assistant_turn(
            &project_id,
            subagent_id.as_deref(),
            message_index,
            fallback.as_deref(),
            failed,
        );
    }
    let _ = runtime.persist_and_broadcast().await;
    return_result
}

struct DaemonSubagentHost {
    runtime: Arc<DaemonRuntime>,
    project_id: String,
}

impl DaemonSubagentHost {
    async fn run_subagent_turn(
        &self,
        subagent_id: String,
        prompt: String,
    ) -> Result<String, String> {
        let (message_index, run_context) = {
            let mut workspace = self.runtime.workspace.write().await;
            let message_index = workspace
                .begin_subagent_turn(&self.project_id, &subagent_id, &prompt)
                .ok_or_else(|| format!("subagent `{subagent_id}` not found"))?;
            let project = workspace
                .projects
                .iter()
                .find(|item| item.id == self.project_id)
                .cloned()
                .ok_or_else(|| "project not found".to_string())?;
            let subagent = project
                .subagents
                .iter()
                .find(|sub| sub.id == subagent_id)
                .cloned()
                .ok_or_else(|| format!("subagent `{subagent_id}` not found"))?;
            let model_id = subagent
                .model_id
                .unwrap_or_else(|| workspace.active_model_id.clone());
            let model_definition = self.runtime.find_model(&model_id);
            let run_context = HarnessRunContext {
                project_id: project.id,
                repo_id: project.repo_id,
                project_path: project.path,
                data_dir: self.runtime.data_dir.clone(),
                integrations: self.runtime.config.integrations.clone(),
                history: subagent.messages[..message_index].to_vec(),
                model: model_definition,
                access_level: workspace.access_level,
                reasoning_effort: workspace.reasoning_effort,
                task_mode: project.task_mode,
                selected_pattern: None,
                project_spec: project.spec,
                role_prompt: Some(subagent.role_prompt),
                subagent_host: None,
            };
            (message_index, run_context)
        };
        let _ = self.runtime.persist_and_broadcast().await;
        let started_at = Instant::now();
        let result = execute_turn_into_state(
            self.runtime.clone(),
            self.project_id.clone(),
            Some(subagent_id.clone()),
            message_index,
            run_context,
        )
        .await;
        let duration_ms = started_at.elapsed().as_millis() as u64;
        {
            let mut workspace = self.runtime.workspace.write().await;
            workspace.record_subagent_duration(&self.project_id, &subagent_id, duration_ms);
        }
        let _ = self.runtime.persist_and_broadcast().await;
        result
    }
}

impl SubagentHost for DaemonSubagentHost {
    fn spawn_and_run(
        &self,
        name: String,
        kind: SubagentKind,
        task: String,
        role_prompt: String,
        model_id: Option<String>,
        template_id: Option<String>,
    ) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let created = {
                let mut workspace = self.runtime.workspace.write().await;
                let created =
                    workspace.create_subagent(&self.project_id, &name, kind, role_prompt, model_id);
                if let Some(sub) = created.as_ref() {
                    workspace.set_subagent_template(&self.project_id, &sub.id, template_id);
                }
                created
            }
            .ok_or_else(|| "failed to create subagent on active project".to_string())?;
            let _ = self.runtime.persist_and_broadcast().await;
            let result = self.run_subagent_turn(created.id.clone(), task).await?;
            Ok(serde_json::json!({
                "subagent_id": created.id,
                "name": created.name,
                "kind": created.kind,
                "response": result,
            })
            .to_string())
        })
    }

    fn message_subagent(
        &self,
        id_or_name: String,
        message: String,
    ) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let resolved_id = {
                let workspace = self.runtime.workspace.read().await;
                let needle = id_or_name.trim();
                workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .and_then(|project| {
                        project
                            .subagents
                            .iter()
                            .find(|sub| sub.id == needle || sub.name.eq_ignore_ascii_case(needle))
                    })
                    .map(|sub| sub.id.clone())
            }
            .ok_or_else(|| format!("subagent `{id_or_name}` not found in this project"))?;
            let response = self.run_subagent_turn(resolved_id.clone(), message).await?;
            Ok(serde_json::json!({
                "subagent_id": resolved_id,
                "response": response,
            })
            .to_string())
        })
    }

    fn list_subagents(&self) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let workspace = self.runtime.workspace.read().await;
            let list: Vec<_> = workspace
                .projects
                .iter()
                .find(|item| item.id == self.project_id)
                .map(|project| {
                    project
                        .subagents
                        .iter()
                        .map(|sub| {
                            serde_json::json!({
                                "id": sub.id,
                                "name": sub.name,
                                "kind": sub.kind,
                                "status": sub.status,
                                "model_id": sub.model_id,
                                "messages": sub.messages.len(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()))
        })
    }

    fn remove_subagent(&self, id_or_name: String) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let removed = {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.remove_subagent(&self.project_id, &id_or_name)
            };
            if !removed {
                return Err(format!("subagent `{id_or_name}` not found in this project"));
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(format!("Removed subagent `{id_or_name}`"))
        })
    }

    fn project_phase_and_spec(&self) -> BoxFuture<'_, (ProjectPhase, Option<ProjectSpec>)> {
        Box::pin(async move {
            let workspace = self.runtime.workspace.read().await;
            workspace
                .projects
                .iter()
                .find(|item| item.id == self.project_id)
                .map(|project| (project.phase, project.spec.clone()))
                .unwrap_or((ProjectPhase::Executing, None))
        })
    }

    fn project_pipeline(&self) -> BoxFuture<'_, ProjectPipelineState> {
        Box::pin(async move {
            let workspace = self.runtime.workspace.read().await;
            workspace.project_pipeline(&self.project_id)
        })
    }

    fn mark_brain_recalled(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&self.project_id, |pipeline| {
                    pipeline.brain_recalled = true;
                    pipeline.brain_checked_for_blocker = true;
                });
            }
            let _ = self.runtime.persist_and_broadcast().await;
        })
    }

    fn record_ticket_evidence(&self, ticket_id: String, worker_id: String) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&self.project_id, |pipeline| {
                    pipeline.ticket_evidence.insert(ticket_id, worker_id);
                });
            }
            let _ = self.runtime.persist_and_broadcast().await;
        })
    }

    fn finalize_scope(
        &self,
        spec: ProjectSpec,
        project_name: Option<String>,
        tickets: Vec<CreateTicketRequest>,
        repo_rules_summary: Option<String>,
    ) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let mut created_identifiers = Vec::new();
            for ticket_req in tickets {
                let result = views::create_local_ticket(
                    &self.runtime.data_dir,
                    ticket_req,
                    &self.project_id,
                );
                if let Some(created) = result.tickets.first() {
                    created_identifiers.push(format!("{} ({})", created.identifier, created.title));
                }
            }
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.finalize_project_scope(&self.project_id, spec, project_name);
                workspace.mutate_project_pipeline(&self.project_id, |pipeline| {
                    pipeline.repo_rules_summary = repo_rules_summary;
                    pipeline.brain_checked_for_blocker = false;
                });
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "phase": "executing",
                "created_tickets": created_identifiers,
                "note": "Phase 2/6 (Executing) unlocked with repo rules loaded. Dispatch each ticket via subagent_assign_ticket, verify outputs, mark tickets done, then call project_start_review."
            })
            .to_string())
        })
    }

    fn start_review(&self, summary: String) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let (project_path, project_spec) = {
                let workspace = self.runtime.workspace.read().await;
                workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .map(|project| (project.path.clone(), project.spec.clone()))
                    .ok_or_else(|| "project not found".to_string())?
            };
            let cwd = crate::daemon::tools::resolve_project_dir(&project_path);
            let passed_checks = safeguards::run_completion_gate(
                &cwd,
                &self.runtime.data_dir,
                &self.project_id,
                project_spec.as_ref(),
            )
            .await?;
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.set_project_phase(&self.project_id, ProjectPhase::Reviewing);
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "phase": "reviewing",
                "passed_verification_commands": passed_checks,
                "summary": summary,
                "next_step": "Call project_run_review now for mandatory cross-model review."
            })
            .to_string())
        })
    }

    fn run_cross_model_review(
        &self,
        _initial_diff_context: String,
    ) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            const MAX_AUTO_REVIEW_CYCLES: usize = 3;
            let (
                project_path,
                spec,
                pipeline,
                reviewer_model_def,
                subagent_templates,
                implementer_template,
            ) = {
                let workspace = self.runtime.workspace.read().await;
                let project = workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .cloned()
                    .ok_or_else(|| "project not found".to_string())?;
                let active_model = self.runtime.find_model(&workspace.active_model_id);
                let configured_reviewer_id = workspace
                    .subagent_templates
                    .iter()
                    .find(|tpl| tpl.id.eq_ignore_ascii_case("reviewer"))
                    .and_then(|tpl| tpl.model_id.clone());
                let reviewer_def = if let Some(model_id) = configured_reviewer_id {
                    self.runtime.find_model(&model_id)
                } else {
                    self.runtime
                        .config
                        .models
                        .iter()
                        .find(|candidate| candidate.provider != active_model.provider)
                        .cloned()
                        .unwrap_or(active_model)
                };
                let implementer = workspace
                    .subagent_templates
                    .iter()
                    .find(|tpl| tpl.id.eq_ignore_ascii_case("implementer"))
                    .cloned();
                (
                    project.path,
                    project.spec,
                    project.pipeline,
                    reviewer_def,
                    workspace.subagent_templates.clone(),
                    implementer,
                )
            };

            let cwd = crate::daemon::tools::resolve_project_dir(&project_path);
            let verification_commands = spec
                .as_ref()
                .map(|item| item.verification_commands.clone())
                .unwrap_or_default();
            let mut auto_fix_rounds: usize = 0;
            let mut last_summary = String::new();
            let mut last_findings: Vec<String> = Vec::new();

            for cycle in 1..=MAX_AUTO_REVIEW_CYCLES {
                let outcome = review::run_dragonfly_fanout_review(
                    &cwd,
                    &self.runtime.data_dir,
                    &self.runtime.wif_client,
                    &reviewer_model_def,
                    &self.runtime.config.models,
                    &subagent_templates,
                    spec.as_ref(),
                    pipeline.repo_rules_summary.as_deref(),
                    cycle,
                )
                .await?;
                {
                    let mut workspace = self.runtime.workspace.write().await;
                    workspace.mutate_project_pipeline(&self.project_id, |state| {
                        state
                            .review_metrics
                            .extend(outcome.specialist_metrics.iter().cloned());
                    });
                }

                let mut findings: Vec<String> = outcome
                    .blocking_findings
                    .iter()
                    .map(|item| {
                        format!(
                            "[{} · {} · {}%] {} — {} (fix: {})",
                            item.reviewer,
                            item.severity,
                            item.confidence,
                            item.file_line,
                            item.what,
                            item.suggested_fix
                        )
                    })
                    .collect();

                if outcome.approved && findings.is_empty() {
                    if let Err(verify_error) =
                        safeguards::run_verification_commands(&cwd, &verification_commands).await
                    {
                        findings.push(format!("Verification failed after fixes: {verify_error}"));
                    } else {
                        let review_reason: String = format!(
                            "Reviewed by {}{}: {}",
                            reviewer_model_def.name,
                            if auto_fix_rounds > 0 {
                                format!(" ({auto_fix_rounds} auto-fix)")
                            } else {
                                String::new()
                            },
                            outcome.summary
                        )
                        .chars()
                        .take(140)
                        .collect();
                        let blocker = ProjectBlocker {
                            id: uuid::Uuid::new_v4().to_string(),
                            title: "Approve final review".to_string(),
                            reason: review_reason,
                            action_required: "Approve to build the verified PR stack, finish locally, or request changes.".to_string(),
                            questions: Vec::new(),
                            options: vec![
                                "Approve & prepare PR stack".to_string(),
                                "Done locally (no GitHub PR)".to_string(),
                            ],
                            ticket_id: None,
                        };
                        {
                            let mut workspace = self.runtime.workspace.write().await;
                            workspace.mutate_project_pipeline(&self.project_id, |state| {
                                state.review_passed = true;
                                state.review_summary = Some(outcome.summary.clone());
                                state.reviewer_model = Some(reviewer_model_def.name.clone());
                            });
                            workspace.set_project_blocker(&self.project_id, blocker);
                        }
                        let _ = self.runtime.persist_and_broadcast().await;
                        return Ok(serde_json::json!({
                            "status": "awaiting_user_approval",
                            "reviewer_model": reviewer_model_def.name,
                            "specialists_run": outcome.specialists_run,
                            "auto_fix_rounds": auto_fix_rounds,
                            "advisory_findings": outcome.advisory_findings,
                            "summary": outcome.summary,
                        })
                        .to_string());
                    }
                }

                last_summary = outcome.summary;
                last_findings = findings.clone();
                if cycle == MAX_AUTO_REVIEW_CYCLES {
                    break;
                }

                auto_fix_rounds += 1;
                let fix_task = format!(
                    "Dragonfly fan-out review ({}) flagged blocking issues on cycle {cycle}. Fix EVERY item below inside the shared worktree and run all verification checks before replying:\n- {}",
                    reviewer_model_def.name,
                    findings.join("\n- ")
                );
                let fix_role = implementer_template
                    .as_ref()
                    .map(|tpl| tpl.role_prompt.clone())
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or_else(|| {
                        "Fix every review finding cleanly at the root cause, verify all tests pass, and report files changed concisely.".to_string()
                    });
                let fix_model_id = implementer_template
                    .as_ref()
                    .and_then(|tpl| tpl.model_id.clone());
                let fix_template_id = implementer_template
                    .as_ref()
                    .map(|tpl| tpl.id.clone())
                    .or_else(|| Some("implementer".to_string()));
                let _ = self
                    .spawn_and_run(
                        format!("Review Fix #{auto_fix_rounds}"),
                        SubagentKind::Temporary,
                        fix_task,
                        fix_role,
                        fix_model_id,
                        fix_template_id,
                    )
                    .await;
            }
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&self.project_id, |state| {
                    state.review_passed = false;
                    state.review_summary = Some(last_summary.clone());
                    state.reviewer_model = Some(reviewer_model_def.name.clone());
                });
                workspace.set_project_phase(&self.project_id, ProjectPhase::Executing);
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Err(format!(
                "Dragonfly review ({}) still found {} blocking issue(s) after {auto_fix_rounds} autonomous fix round(s) and returned project to Executing:\n- {}",
                reviewer_model_def.name,
                last_findings.len(),
                last_findings.join("\n- ")
            ))
        })
    }

    fn prepare_pr_stack(
        &self,
        slices: Vec<safeguards::PrStackSliceSpec>,
    ) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let (project_path, spec, pipeline) = {
                let workspace = self.runtime.workspace.read().await;
                let project = workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .cloned()
                    .ok_or_else(|| "project not found".to_string())?;
                (project.path, project.spec, project.pipeline)
            };
            if !pipeline.review_passed || !pipeline.user_review_approved {
                return Err(
                    "Harness stacking gate: complete cross-model review and user sign-off before preparing a PR stack."
                        .to_string(),
                );
            }
            let cwd = crate::daemon::tools::resolve_project_dir(&project_path);
            let built_items = safeguards::prepare_and_verify_pr_stack(
                &cwd,
                spec.as_ref(),
                &slices,
                &self.runtime.config.branch_prefix,
            )
            .await?;
            let branch_list = built_items
                .iter()
                .map(|item| item.branch.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let reason: String = format!(
                "{} verified PR branch(es) passed all tests: {branch_list}",
                built_items.len()
            )
            .chars()
            .take(140)
            .collect();
            let blocker = ProjectBlocker {
                id: uuid::Uuid::new_v4().to_string(),
                title: "Publish draft PR stack to GitHub?".to_string(),
                reason,
                action_required:
                    "Approve to push verified branches and open linked draft PRs on GitHub."
                        .to_string(),
                questions: Vec::new(),
                options: vec![
                    "Publish draft PR stack to GitHub".to_string(),
                    "Keep local branches only".to_string(),
                ],
                ticket_id: None,
            };
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&self.project_id, |state| {
                    state.stack_items = built_items.clone();
                    state.stack_verified = true;
                    state.user_publish_approved = false;
                });
                workspace.set_project_phase(&self.project_id, ProjectPhase::Publishing);
                workspace.set_project_blocker(&self.project_id, blocker);
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "status": "awaiting_publish_approval",
                "stack": built_items,
            })
            .to_string())
        })
    }

    fn publish_pr_stack(&self) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let (project_path, pipeline) = {
                let workspace = self.runtime.workspace.read().await;
                let project = workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .cloned()
                    .ok_or_else(|| "project not found".to_string())?;
                (project.path, project.pipeline)
            };
            if !pipeline.stack_verified || !pipeline.user_publish_approved {
                return Err(
                    "Harness publish gate: verified PR stack and explicit user publish approval are required before pushing to GitHub."
                        .to_string(),
                );
            }
            let cwd = crate::daemon::tools::resolve_project_dir(&project_path);
            let published = safeguards::publish_pr_stack(&cwd, &pipeline.stack_items).await?;
            let urls: Vec<String> = published
                .iter()
                .filter_map(|item| item.pr_url.clone())
                .collect();
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.mutate_project_pipeline(&self.project_id, |state| {
                    state.stack_items = published.clone();
                    state.published_pr_urls = urls.clone();
                });
                workspace.set_project_phase(&self.project_id, ProjectPhase::Completed);
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "status": "completed",
                "published_pr_urls": urls,
            })
            .to_string())
        })
    }

    fn mark_project_completed(&self, summary: String) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let (project_path, project_spec) = {
                let workspace = self.runtime.workspace.read().await;
                workspace
                    .projects
                    .iter()
                    .find(|item| item.id == self.project_id)
                    .map(|project| (project.path.clone(), project.spec.clone()))
                    .ok_or_else(|| "project not found".to_string())?
            };
            let cwd = crate::daemon::tools::resolve_project_dir(&project_path);
            let passed_checks = safeguards::run_completion_gate(
                &cwd,
                &self.runtime.data_dir,
                &self.project_id,
                project_spec.as_ref(),
            )
            .await?;
            {
                let mut workspace = self.runtime.workspace.write().await;
                workspace.set_project_phase(&self.project_id, ProjectPhase::Completed);
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "status": "completed",
                "passed_verification_commands": passed_checks,
                "summary": summary,
            })
            .to_string())
        })
    }

    fn raise_blocker(&self, blocker: ProjectBlocker) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let title = blocker.title.clone();
            {
                let mut workspace = self.runtime.workspace.write().await;
                if !workspace.set_project_blocker(&self.project_id, blocker) {
                    return Err("active project not found".to_string());
                }
                workspace.mutate_project_pipeline(&self.project_id, |pipeline| {
                    pipeline.brain_checked_for_blocker = false;
                });
            }
            let _ = self.runtime.persist_and_broadcast().await;
            Ok(serde_json::json!({
                "status": "blocked",
                "title": title,
            })
            .to_string())
        })
    }

    fn subagent_templates(&self) -> BoxFuture<'_, Vec<SubagentTemplate>> {
        Box::pin(async move {
            let workspace = self.runtime.workspace.read().await;
            workspace.subagent_templates.clone()
        })
    }

    fn mark_analysis_pattern_saved(
        &self,
        pattern_id: String,
        pattern_name: String,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            {
                let mut workspace = self.runtime.workspace.write().await;
                if let Some(project) = workspace
                    .projects
                    .iter_mut()
                    .find(|item| item.id == self.project_id)
                {
                    project.pattern_id = Some(pattern_id);
                    project.pipeline.analysis_pattern_saved = true;
                    project.pipeline.saved_pattern_name = Some(pattern_name);
                }
            }
            let _ = self.runtime.persist_and_broadcast().await;
        })
    }
}

async fn handle_github_view(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<GithubViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(views::fetch_github_view().await))
}

async fn handle_tickets_view(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<TicketsViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(views::load_local_tickets(&runtime.data_dir)))
}

async fn handle_create_ticket(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<CreateTicketRequest>,
) -> Result<Json<TicketsViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let default_project = runtime
        .workspace
        .read()
        .await
        .active_project_id
        .clone()
        .unwrap_or_else(|| "buster".to_string());
    Ok(Json(views::create_local_ticket(
        &runtime.data_dir,
        request,
        &default_project,
    )))
}

async fn handle_update_ticket(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(ticket_id): Path<String>,
    Json(request): Json<UpdateTicketRequest>,
) -> Result<Json<TicketsViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(views::update_local_ticket(
        &runtime.data_dir,
        &ticket_id,
        request,
    )))
}

async fn handle_delete_ticket(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(ticket_id): Path<String>,
) -> Result<Json<TicketsViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(views::delete_local_ticket(
        &runtime.data_dir,
        &ticket_id,
    )))
}

async fn handle_delete_analysis_pattern(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(pattern_id): Path<String>,
) -> Result<Json<WorkspaceSnapshot>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    let _ = views::delete_analysis_pattern(&runtime.data_dir, &pattern_id);
    let snapshot = runtime.broadcast_snapshot().await;
    Ok(Json(snapshot))
}

async fn handle_brain_view(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<BrainViewData>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(
        views::fetch_brain_mcp_view(&runtime.config.integrations).await,
    ))
}

async fn handle_brain_memory(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(memory_id): Path<String>,
) -> Result<Json<BrainNoteResponse>, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(Json(
        views::fetch_brain_mcp_memory(&runtime.config.integrations, &memory_id).await,
    ))
}

async fn handle_events_ws(
    State(runtime): State<Arc<DaemonRuntime>>,
    connect_info: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Response> {
    let _peer = authorize(&runtime, connect_info, &headers)?;
    Ok(ws.on_upgrade(move |socket| drive_websocket(runtime, socket)))
}

async fn drive_websocket(runtime: Arc<DaemonRuntime>, socket: WebSocket) {
    runtime.connected_clients.fetch_add(1, Ordering::Relaxed);
    let mut event_rx = runtime.events_tx.subscribe();
    let (mut ws_sender, mut ws_receiver) = socket.split();

    let initial_snapshot = runtime.snapshot().await;
    if let Ok(payload) = serde_json::to_string(&ServerEvent::Snapshot(initial_snapshot)) {
        let _ = ws_sender.send(Message::Text(payload.into())).await;
    }

    let send_task = tokio::spawn(async move {
        while let Ok(event) = event_rx.recv().await {
            if let Ok(payload) = serde_json::to_string(&event)
                && ws_sender.send(Message::Text(payload.into())).await.is_err()
            {
                break;
            }
        }
    });

    while let Some(Ok(message)) = ws_receiver.next().await {
        if matches!(message, Message::Close(_)) {
            break;
        }
    }

    send_task.abort();
    runtime.connected_clients.fetch_sub(1, Ordering::Relaxed);
}

fn load_workspace_state(path: &PathBuf) -> WorkspaceState {
    let Ok(raw) = fs::read_to_string(path) else {
        return WorkspaceState::default();
    };
    if let Ok(mut state) = serde_json::from_str::<WorkspaceState>(&raw) {
        if state.repos.is_empty() {
            state.repos = default_repos();
        }
        for project in &mut state.projects {
            if !state.repos.iter().any(|repo| repo.id == project.repo_id) {
                let matched = state
                    .repos
                    .iter()
                    .find(|repo| repo.path == project.path || repo.id == project.id)
                    .map(|repo| repo.id.clone())
                    .unwrap_or_else(|| state.repos[0].id.clone());
                project.repo_id = matched;
            }
        }
        state
            .projects
            .retain(|project| !project.messages.is_empty() || !project.subagents.is_empty());
        if let Some(active_id) = state.active_project_id.as_deref()
            && !state.projects.iter().any(|project| project.id == active_id)
        {
            state.active_project_id = None;
            state.active_subagent_id = None;
        }
        return state;
    }
    let Ok(legacy) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return WorkspaceState::default();
    };
    let mut migrated = WorkspaceState::default();
    if let Some(chats) = legacy.get("chats").and_then(serde_json::Value::as_array) {
        for (index, chat) in chats.iter().enumerate() {
            let title = chat
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Imported project")
                .to_string();
            let messages = chat
                .get("messages")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            let repo_id = chat
                .get("project_id")
                .and_then(serde_json::Value::as_str)
                .filter(|id| migrated.repos.iter().any(|repo| repo.id == *id))
                .unwrap_or("buster")
                .to_string();
            let path = migrated
                .repos
                .iter()
                .find(|repo| repo.id == repo_id)
                .map(|repo| repo.path.clone())
                .unwrap_or_else(|| "~/buster".to_string());
            migrated.projects.push(Project {
                id: format!("imported-{}", index + 1),
                repo_id,
                group: None,
                archived: false,
                task_mode: TaskMode::Coding,
                pattern_id: None,
                phase: ProjectPhase::Executing,
                spec: None,
                blocker: None,
                pipeline: ProjectPipelineState::default(),
                name: title,
                path,
                worktree_branch: None,
                worktree_repo_root: None,
                messages,
                subagents: Vec::new(),
            });
        }
    }
    migrated
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::tailscale::TailscalePeerIdentity;

    struct StaticWhois {
        entries: HashMap<IpAddr, TailscalePeerIdentity>,
    }

    impl WhoisLookup for StaticWhois {
        fn lookup_ip(&self, ip: IpAddr) -> Result<TailscalePeerIdentity> {
            self.entries
                .get(&ip)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("unknown peer"))
        }
    }

    async fn spawn_test_daemon() -> (SocketAddr, Arc<DaemonRuntime>) {
        let temp_dir = std::env::temp_dir().join(format!("buster-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let mut entries = HashMap::new();
        entries.insert(
            "100.64.0.10".parse().unwrap(),
            TailscalePeerIdentity {
                login: "user@example.com".to_string(),
                display_name: Some("Test User".to_string()),
                node_name: Some("iphone.tail.ts.net".to_string()),
            },
        );
        let authorizer = TailscaleAuthorizer::new(
            vec!["user@example.com".to_string()],
            "test-local-token".to_string(),
            Some(Arc::new(StaticWhois { entries })),
        );
        let status = TailscaleStatus {
            available: true,
            running: true,
            backend_state: "Running".to_string(),
            tailscale_ipv4: Some("100.64.0.10".to_string()),
            dns_name: Some("my-mac.tailnet.ts.net".to_string()),
            owner_login: Some("user@example.com".to_string()),
            allowed_logins: vec!["user@example.com".to_string()],
            bound_addresses: vec!["127.0.0.1:0".to_string()],
            serve_command: None,
        };
        let runtime =
            DaemonRuntime::for_testing(temp_dir, DaemonConfig::default(), authorizer, status);
        let router = build_router(runtime.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        (addr, runtime)
    }

    #[tokio::test]
    async fn rejects_unauthenticated_and_allows_tailscale_or_local_token() {
        let (addr, _runtime) = spawn_test_daemon().await;
        let http = reqwest::Client::new();

        let unauth = http
            .get(format!("http://{addr}/api/v1/health"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::FORBIDDEN);

        let local_ok = http
            .get(format!("http://{addr}/api/v1/health"))
            .header("x-buster-local-token", "test-local-token")
            .send()
            .await
            .unwrap();
        assert_eq!(local_ok.status(), StatusCode::OK);

        let serve_ok = http
            .get(format!("http://{addr}/api/v1/health"))
            .header("tailscale-user-login", "user@example.com")
            .header("x-forwarded-for", "100.64.0.10")
            .send()
            .await
            .unwrap();
        assert_eq!(serve_ok.status(), StatusCode::OK);

        let serve_wrong_user = http
            .get(format!("http://{addr}/api/v1/health"))
            .header("tailscale-user-login", "stranger@example.com")
            .header("x-forwarded-for", "100.64.0.10")
            .send()
            .await
            .unwrap();
        assert_eq!(serve_wrong_user.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn settings_and_chat_selection_update_state() {
        let (addr, _runtime) = spawn_test_daemon().await;
        let http = reqwest::Client::new();

        let updated = http
            .patch(format!("http://{addr}/api/v1/settings"))
            .header("x-buster-local-token", "test-local-token")
            .json(&UpdateSettingsRequest {
                active_model_id: Some("claude-opus-4-6".to_string()),
                reasoning_effort: Some(crate::state::ReasoningEffort::Medium),
                ..Default::default()
            })
            .send()
            .await
            .unwrap();
        assert_eq!(updated.status(), StatusCode::OK);
        let snapshot: WorkspaceSnapshot = updated.json().await.unwrap();
        assert_eq!(snapshot.workspace.active_model_id, "claude-opus-4-6");
        assert_eq!(
            snapshot.workspace.reasoning_effort,
            crate::state::ReasoningEffort::Medium
        );

        let state_res = http
            .get(format!("http://{addr}/api/v1/state"))
            .header("x-buster-local-token", "test-local-token")
            .send()
            .await
            .unwrap();
        let snapshot: WorkspaceSnapshot = state_res.json().await.unwrap();
        assert_eq!(snapshot.workspace.active_model_id, "claude-opus-4-6");
        assert!(!snapshot.models.is_empty());
    }
}
