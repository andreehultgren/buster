use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::config::IntegrationsConfig;
use crate::protocol::{
    BrainEntry, BrainNoteResponse, BrainPriority, BrainViewData, CreateTicketRequest, GithubPr,
    GithubViewData, TicketItem, TicketStatus, TicketsViewData, UpdateTicketRequest,
};
use crate::state::AnalysisPattern;

const CODEX_MCP_KEYCHAIN_SERVICE: &str = "Codex MCP Credentials";
static TICKETS_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_tickets_store() -> std::sync::MutexGuard<'static, ()> {
    TICKETS_FILE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub async fn fetch_github_view() -> GithubViewData {
    let authored_task = run_gh_pr_search(&[
        "search",
        "prs",
        "--author=@me",
        "--state=open",
        "--limit=25",
        "--json",
        "number,title,repository,url,isDraft,updatedAt,author",
    ]);
    let review_task = run_gh_pr_search(&[
        "search",
        "prs",
        "--review-requested=@me",
        "--state=open",
        "--limit=20",
        "--json",
        "number,title,repository,url,isDraft,updatedAt,author",
    ]);

    let (authored_result, review_result) = tokio::join!(authored_task, review_task);
    match (authored_result, review_result) {
        (Ok(authored_prs), Ok(review_requested_prs)) => GithubViewData {
            authored_prs,
            review_requested_prs,
            error: None,
        },
        (Ok(authored_prs), Err(review_error)) => GithubViewData {
            authored_prs,
            review_requested_prs: Vec::new(),
            error: Some(review_error),
        },
        (Err(authored_error), Ok(review_requested_prs)) => GithubViewData {
            authored_prs: Vec::new(),
            review_requested_prs,
            error: Some(authored_error),
        },
        (Err(authored_error), Err(_)) => GithubViewData {
            authored_prs: Vec::new(),
            review_requested_prs: Vec::new(),
            error: Some(authored_error),
        },
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct LocalTicketsStore {
    next_number: usize,
    tickets: Vec<TicketItem>,
}

pub fn load_local_tickets(data_dir: &Path) -> TicketsViewData {
    let store = read_tickets_store(data_dir);
    TicketsViewData {
        tickets: store.tickets,
        error: None,
    }
}

pub fn create_local_ticket(
    data_dir: &Path,
    request: CreateTicketRequest,
    default_project_id: &str,
) -> TicketsViewData {
    let _guard = lock_tickets_store();
    let trimmed_title = request.title.trim();
    if trimmed_title.is_empty() {
        let mut view = load_local_tickets(data_dir);
        view.error = Some("Ticket title cannot be empty".to_string());
        return view;
    }
    let mut store = read_tickets_store(data_dir);
    let number = store.next_number.max(1);
    store.next_number = number + 1;
    let ticket = TicketItem {
        id: uuid::Uuid::new_v4().to_string(),
        identifier: format!("BUS-{number}"),
        title: trimmed_title.to_string(),
        description: request.description.trim().to_string(),
        status: TicketStatus::Todo,
        project_id: request
            .project_id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| default_project_id.to_string()),
        updated_at: current_date_stamp(),
    };
    store.tickets.insert(0, ticket);
    let error = write_tickets_store(data_dir, &store).err();
    TicketsViewData {
        tickets: store.tickets,
        error,
    }
}

pub fn update_local_ticket(
    data_dir: &Path,
    ticket_id: &str,
    request: UpdateTicketRequest,
) -> TicketsViewData {
    let _guard = lock_tickets_store();
    let mut store = read_tickets_store(data_dir);
    if let Some(ticket) = store.tickets.iter_mut().find(|item| item.id == ticket_id) {
        if let Some(title) = request.title {
            let trimmed = title.trim();
            if !trimmed.is_empty() {
                ticket.title = trimmed.to_string();
            }
        }
        if let Some(description) = request.description {
            ticket.description = description.trim().to_string();
        }
        if let Some(status) = request.status {
            ticket.status = status;
        }
        ticket.updated_at = current_date_stamp();
    }
    let error = write_tickets_store(data_dir, &store).err();
    TicketsViewData {
        tickets: store.tickets,
        error,
    }
}

pub fn delete_local_ticket(data_dir: &Path, ticket_id: &str) -> TicketsViewData {
    let _guard = lock_tickets_store();
    let mut store = read_tickets_store(data_dir);
    store.tickets.retain(|item| item.id != ticket_id);
    let error = write_tickets_store(data_dir, &store).err();
    TicketsViewData {
        tickets: store.tickets,
        error,
    }
}

pub fn find_local_ticket(data_dir: &Path, id_or_identifier: &str) -> Option<TicketItem> {
    let _guard = lock_tickets_store();
    let needle = id_or_identifier.trim();
    read_tickets_store(data_dir)
        .tickets
        .into_iter()
        .find(|ticket| ticket.id == needle || ticket.identifier.eq_ignore_ascii_case(needle))
}

pub fn open_project_tickets(data_dir: &Path, project_id: &str) -> Vec<TicketItem> {
    let _guard = lock_tickets_store();
    read_tickets_store(data_dir)
        .tickets
        .into_iter()
        .filter(|ticket| ticket.project_id == project_id && ticket.status != TicketStatus::Done)
        .collect()
}

fn tickets_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("tickets.json")
}

fn read_tickets_store(data_dir: &Path) -> LocalTicketsStore {
    let path = tickets_file_path(data_dir);
    let Ok(raw) = fs::read_to_string(path) else {
        return LocalTicketsStore {
            next_number: 1,
            tickets: Vec::new(),
        };
    };
    serde_json::from_str(&raw).unwrap_or(LocalTicketsStore {
        next_number: 1,
        tickets: Vec::new(),
    })
}

fn write_tickets_store(data_dir: &Path, store: &LocalTicketsStore) -> Result<(), String> {
    let serialized = serde_json::to_string_pretty(store)
        .map_err(|error| format!("failed serializing tickets: {error}"))?;
    fs::write(tickets_file_path(data_dir), serialized)
        .map_err(|error| format!("failed writing tickets: {error}"))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AnalysisPatternsStore {
    patterns: Vec<AnalysisPattern>,
}

static PATTERNS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_patterns_store() -> std::sync::MutexGuard<'static, ()> {
    PATTERNS_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn patterns_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("analysis-patterns.json")
}

fn read_patterns_store(data_dir: &Path) -> AnalysisPatternsStore {
    let path = patterns_file_path(data_dir);
    let Ok(raw) = fs::read_to_string(path) else {
        return AnalysisPatternsStore::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_patterns_store(data_dir: &Path, store: &AnalysisPatternsStore) -> Result<(), String> {
    let serialized = serde_json::to_string_pretty(store)
        .map_err(|error| format!("failed serializing analysis patterns: {error}"))?;
    fs::write(patterns_file_path(data_dir), serialized)
        .map_err(|error| format!("failed writing analysis patterns: {error}"))
}

pub fn load_analysis_patterns(data_dir: &Path) -> Vec<AnalysisPattern> {
    let _guard = lock_patterns_store();
    read_patterns_store(data_dir).patterns
}

pub fn find_analysis_pattern(data_dir: &Path, id_or_name: &str) -> Option<AnalysisPattern> {
    let _guard = lock_patterns_store();
    let needle = id_or_name.trim();
    if needle.is_empty() {
        return None;
    }
    read_patterns_store(data_dir)
        .patterns
        .into_iter()
        .find(|pattern| pattern.id == needle || pattern.name.eq_ignore_ascii_case(needle))
}

pub fn search_analysis_patterns(data_dir: &Path, query: Option<&str>) -> Vec<AnalysisPattern> {
    let _guard = lock_patterns_store();
    let all = read_patterns_store(data_dir).patterns;
    let Some(raw_query) = query.map(str::trim).filter(|value| !value.is_empty()) else {
        return all;
    };
    let tokens: Vec<String> = raw_query
        .to_lowercase()
        .split_whitespace()
        .map(ToString::to_string)
        .collect();
    all.into_iter()
        .filter(|pattern| {
            let haystack = format!(
                "{} {} {} {}",
                pattern.name,
                pattern.trigger,
                pattern.steps.join(" "),
                pattern.queries_or_commands.join(" ")
            )
            .to_lowercase();
            tokens.iter().any(|token| haystack.contains(token))
        })
        .collect()
}

pub fn save_analysis_pattern(
    data_dir: &Path,
    mut pattern: AnalysisPattern,
) -> Result<AnalysisPattern, String> {
    let _guard = lock_patterns_store();
    pattern.name = pattern.name.trim().to_string();
    pattern.trigger = pattern.trigger.trim().to_string();
    if pattern.name.is_empty() {
        return Err("Analysis pattern `name` cannot be empty.".to_string());
    }
    if pattern.trigger.is_empty() {
        return Err("Analysis pattern `trigger` cannot be empty.".to_string());
    }
    pattern.updated_at = current_date_stamp();
    let mut store = read_patterns_store(data_dir);
    if let Some(existing_idx) = store
        .patterns
        .iter()
        .position(|item| item.id == pattern.id || item.name.eq_ignore_ascii_case(&pattern.name))
    {
        let existing_id = store.patterns[existing_idx].id.clone();
        if pattern.id.trim().is_empty() {
            pattern.id = existing_id;
        }
        store.patterns.remove(existing_idx);
    } else if pattern.id.trim().is_empty() {
        pattern.id = format!("pat-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    store.patterns.insert(0, pattern.clone());
    write_patterns_store(data_dir, &store)?;
    Ok(pattern)
}

pub fn delete_analysis_pattern(data_dir: &Path, pattern_id: &str) -> Vec<AnalysisPattern> {
    let _guard = lock_patterns_store();
    let mut store = read_patterns_store(data_dir);
    store.patterns.retain(|item| item.id != pattern_id);
    let _ = write_patterns_store(data_dir, &store);
    store.patterns
}

fn current_date_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let shifted = days_since_epoch + 719_468;
    let era = if shifted >= 0 {
        shifted / 146_097
    } else {
        (shifted - 146_096) / 146_097
    };
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_part + 2) / 5 + 1) as u32;
    let month = if month_part < 10 {
        (month_part + 3) as u32
    } else {
        (month_part - 9) as u32
    };
    let adjusted_year = year + i64::from(month <= 2);
    (adjusted_year, month, day)
}

pub async fn fetch_brain_mcp_view(integrations: &IntegrationsConfig) -> BrainViewData {
    let http = build_http_client();
    let credentials = match load_and_ensure_brain_credentials(&http, integrations).await {
        Ok(credentials) => credentials,
        Err(error_message) => {
            return BrainViewData {
                error: Some(error_message),
                ..Default::default()
            };
        }
    };

    let memories_future = call_brain_mcp_tool(
        &http,
        &credentials.url,
        &credentials.access_token,
        "list_memories",
        json!({ "limit": 60 }),
    );
    let priorities_future = call_brain_mcp_tool(
        &http,
        &credentials.url,
        &credentials.access_token,
        "get_priorities",
        json!({ "include_done": false }),
    );

    let (memories_res, priorities_res) = tokio::join!(memories_future, priorities_future);
    let mut error = None;

    let (total_count, entries) = match memories_res {
        Ok(structured) => parse_memories_list(&structured),
        Err(err) => {
            error = Some(err);
            (0, Vec::new())
        }
    };

    let priorities = match priorities_res {
        Ok(structured) => parse_priorities_list(&structured),
        Err(err) => {
            if error.is_none() {
                error = Some(err);
            }
            Vec::new()
        }
    };

    BrainViewData {
        total_count,
        priorities,
        entries,
        error,
    }
}

pub async fn fetch_brain_mcp_memory(
    integrations: &IntegrationsConfig,
    memory_id: &str,
) -> BrainNoteResponse {
    let http = build_http_client();
    let credentials = match load_and_ensure_brain_credentials(&http, integrations).await {
        Ok(credentials) => credentials,
        Err(error_message) => {
            return BrainNoteResponse {
                id: memory_id.to_string(),
                error: Some(error_message),
                ..Default::default()
            };
        }
    };

    match call_brain_mcp_tool(
        &http,
        &credentials.url,
        &credentials.access_token,
        "get_memory",
        json!({ "id": memory_id }),
    )
    .await
    {
        Ok(structured) => parse_memory_detail(memory_id, &structured),
        Err(err) => BrainNoteResponse {
            id: memory_id.to_string(),
            error: Some(err),
            ..Default::default()
        },
    }
}

async fn run_gh_pr_search(args: &[&str]) -> Result<Vec<GithubPr>, String> {
    let output = Command::new("gh")
        .args(args)
        .output()
        .await
        .map_err(|error| format!("failed invoking `gh`: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "gh pr search failed".to_string()
        } else {
            stderr
        });
    }
    let parsed: Vec<RawGhPr> = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("failed parsing gh PR JSON: {error}"))?;
    Ok(parsed
        .into_iter()
        .map(|item| GithubPr {
            number: item.number,
            title: item.title,
            repository: item
                .repository
                .and_then(|repo| repo.name_with_owner.or(repo.name))
                .unwrap_or_default(),
            url: item.url,
            is_draft: item.is_draft,
            updated_at: short_iso_date(&item.updated_at),
            author: item.author.and_then(|author| author.login),
        })
        .collect())
}

struct ResolvedBrainCredentials {
    url: String,
    access_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredMcpKeychainEntry {
    server_name: Option<String>,
    url: Option<String>,
    client_id: Option<String>,
    issuer: Option<String>,
    expires_at: Option<u64>,
    token_response: Option<StoredOAuthTokenResponse>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredOAuthTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    token_type: Option<String>,
}

fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn load_and_ensure_brain_credentials(
    http: &reqwest::Client,
    integrations: &IntegrationsConfig,
) -> Result<ResolvedBrainCredentials, String> {
    let Some(account) = integrations
        .brain_keychain_account
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Err(
            "Brain MCP is not configured. Set `integrations.brain_mcp_url` and `integrations.brain_keychain_account` in `~/.buster/config.toml`."
                .to_string(),
        );
    };

    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            CODEX_MCP_KEYCHAIN_SERVICE,
            "-a",
            account,
            "-w",
        ])
        .output()
        .await
        .map_err(|error| format!("failed reading macOS Keychain for Brain MCP: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Brain MCP OAuth credentials not found in macOS Keychain ({account}). Sign in to your Brain MCP in Codex first."
        ));
    }

    let raw_json = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let mut entry: StoredMcpKeychainEntry = serde_json::from_str(&raw_json)
        .map_err(|error| format!("failed parsing Brain MCP Keychain JSON: {error}"))?;
    let Some(mcp_url) = integrations
        .brain_mcp_url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| entry.url.clone())
    else {
        return Err(
            "Brain MCP URL is missing. Set `integrations.brain_mcp_url` in `~/.buster/config.toml`."
                .to_string(),
        );
    };

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let needs_refresh = entry
        .expires_at
        .map(|expires_at| expires_at <= now_ms + 60_000)
        .unwrap_or(false);

    let token_response = entry
        .token_response
        .clone()
        .ok_or_else(|| "Brain MCP Keychain entry is missing token_response".to_string())?;

    if !needs_refresh && !token_response.access_token.is_empty() {
        return Ok(ResolvedBrainCredentials {
            url: mcp_url,
            access_token: token_response.access_token,
        });
    }

    let refresh_token = token_response
        .refresh_token
        .ok_or_else(|| "Brain MCP token expired and no refresh_token is stored".to_string())?;
    let issuer = entry
        .issuer
        .clone()
        .ok_or_else(|| "Brain MCP Keychain entry is missing issuer".to_string())?;
    let client_id = entry
        .client_id
        .clone()
        .ok_or_else(|| "Brain MCP Keychain entry is missing client_id".to_string())?;

    let metadata_url = format!(
        "{}/.well-known/oauth-authorization-server",
        issuer.trim_end_matches('/')
    );
    let meta_response = http
        .get(metadata_url)
        .send()
        .await
        .map_err(|error| format!("failed discovering Brain OAuth metadata: {error}"))?;
    let meta_json: Value = meta_response
        .json()
        .await
        .map_err(|error| format!("failed parsing Brain OAuth metadata: {error}"))?;
    let token_endpoint = meta_json
        .get("token_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "Brain OAuth metadata missing token_endpoint".to_string())?;

    let refresh_response = http
        .post(token_endpoint)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
            ("client_id", client_id.as_str()),
        ])
        .send()
        .await
        .map_err(|error| format!("Brain OAuth token refresh failed: {error}"))?;
    if !refresh_response.status().is_success() {
        let status = refresh_response.status();
        return Err(format!("Brain OAuth refresh returned {status}"));
    }
    let refreshed: StoredOAuthTokenResponse = refresh_response
        .json()
        .await
        .map_err(|error| format!("failed parsing refreshed Brain OAuth token: {error}"))?;

    let access_token = refreshed.access_token.clone();
    let ttl_secs = refreshed.expires_in.unwrap_or(3600);
    entry.token_response = Some(refreshed);
    entry.expires_at = Some(now_ms + ttl_secs * 1000);

    if let Ok(updated_json) = serde_json::to_string(&entry) {
        let _ = Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                CODEX_MCP_KEYCHAIN_SERVICE,
                "-a",
                account,
                "-w",
                &updated_json,
            ])
            .output()
            .await;
    }

    Ok(ResolvedBrainCredentials {
        url: mcp_url,
        access_token,
    })
}

async fn call_brain_mcp_tool(
    http: &reqwest::Client,
    url: &str,
    access_token: &str,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let response = http
        .post(url)
        .header("authorization", format!("Bearer {access_token}"))
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        }))
        .send()
        .await
        .map_err(|error| format!("Brain MCP `{tool_name}` request failed: {error}"))?;

    if !response.status().is_success() {
        let status = response.status();
        return Err(format!("Brain MCP `{tool_name}` returned {status}"));
    }

    let raw_body = response
        .text()
        .await
        .map_err(|error| format!("failed reading Brain MCP response: {error}"))?;
    let rpc_json = parse_mcp_rpc_payload(&raw_body)?;
    if let Some(rpc_error) = rpc_json.get("error") {
        return Err(format!("Brain MCP error: {rpc_error}"));
    }
    if let Some(structured) = rpc_json.pointer("/result/structuredContent") {
        return Ok(structured.clone());
    }
    Err(format!(
        "Brain MCP `{tool_name}` returned no structuredContent"
    ))
}

fn parse_mcp_rpc_payload(raw_body: &str) -> Result<Value, String> {
    for line in raw_body.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let trimmed = data.trim();
            if !trimmed.is_empty()
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
            {
                return Ok(parsed);
            }
        }
    }
    serde_json::from_str::<Value>(raw_body)
        .map_err(|error| format!("failed parsing Brain MCP payload: {error}"))
}

fn parse_memories_list(structured: &Value) -> (usize, Vec<BrainEntry>) {
    let total = structured.get("total").and_then(Value::as_u64).unwrap_or(0) as usize;
    let items = structured
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let entries = items
        .into_iter()
        .map(|item| BrainEntry {
            id: item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            title: item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Untitled")
                .to_string(),
            source: item
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            tags: item
                .get("tags")
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            url: item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            updated_at: short_iso_date(
                item.get("updated_at").and_then(Value::as_str).unwrap_or(""),
            ),
        })
        .collect();
    (total, entries)
}

fn parse_priorities_list(structured: &Value) -> Vec<BrainPriority> {
    let items = structured
        .get("priorities")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    items
        .into_iter()
        .map(|item| BrainPriority {
            id: item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            rank: item.get("rank").and_then(Value::as_u64).unwrap_or(0),
            title: item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            details: item
                .get("details")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            status: item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active")
                .to_string(),
            updated_at: short_iso_date(
                item.get("updated_at").and_then(Value::as_str).unwrap_or(""),
            ),
        })
        .collect()
}

fn parse_memory_detail(memory_id: &str, structured: &Value) -> BrainNoteResponse {
    let content = structured
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    BrainNoteResponse {
        id: structured
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(memory_id)
            .to_string(),
        title: structured
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Untitled")
            .to_string(),
        content,
        source: structured
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        tags: structured
            .get("tags")
            .and_then(Value::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        url: structured
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        updated_at: short_iso_date(
            structured
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        error: None,
    }
}

fn short_iso_date(raw: &str) -> String {
    raw.get(..10).unwrap_or(raw).to_string()
}

#[derive(Deserialize)]
struct RawGhRepo {
    name: Option<String>,
    #[serde(rename = "nameWithOwner")]
    name_with_owner: Option<String>,
}

#[derive(Deserialize)]
struct RawGhAuthor {
    login: Option<String>,
}

#[derive(Deserialize)]
struct RawGhPr {
    number: u64,
    title: String,
    repository: Option<RawGhRepo>,
    url: String,
    #[serde(rename = "isDraft", default)]
    is_draft: bool,
    #[serde(rename = "updatedAt", default)]
    updated_at: String,
    author: Option<RawGhAuthor>,
}

pub async fn call_brain_mcp_raw(
    integrations: &IntegrationsConfig,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let http = build_http_client();
    let credentials = load_and_ensure_brain_credentials(&http, integrations).await?;
    let response = http
        .post(&credentials.url)
        .header(
            "authorization",
            format!("Bearer {}", credentials.access_token),
        )
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        }))
        .send()
        .await
        .map_err(|error| format!("Brain MCP `{tool_name}` request failed: {error}"))?;

    if !response.status().is_success() {
        let status = response.status();
        return Err(format!("Brain MCP `{tool_name}` returned {status}"));
    }

    let raw_body = response
        .text()
        .await
        .map_err(|error| format!("failed reading Brain MCP response: {error}"))?;
    let rpc_json = parse_mcp_rpc_payload(&raw_body)?;
    if let Some(rpc_error) = rpc_json.get("error") {
        return Err(format!("Brain MCP error: {rpc_error}"));
    }
    if let Some(structured) = rpc_json.pointer("/result/structuredContent") {
        return Ok(structured.clone());
    }
    if let Some(text) = rpc_json
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
    {
        return Ok(json!({ "text": text }));
    }
    Ok(rpc_json.get("result").cloned().unwrap_or(Value::Null))
}

pub async fn fetch_github_pr_detail(
    number: u64,
    repo: Option<&str>,
    cwd: &Path,
) -> Result<String, String> {
    let mut command = Command::new("gh");
    command.args([
        "pr",
        "view",
        &number.to_string(),
        "--json",
        "number,title,state,isDraft,url,headRefName,baseRefName,author,body,additions,deletions,changedFiles,reviewDecision,statusCheckRollup",
    ]);
    if let Some(repo_slug) = repo.filter(|value| !value.trim().is_empty()) {
        command.args(["--repo", repo_slug]);
    } else if cwd.exists() {
        command.current_dir(cwd);
    }
    let output = command
        .output()
        .await
        .map_err(|error| format!("failed invoking `gh pr view`: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "gh pr view failed".to_string()
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn resolve_local_ticket_id(data_dir: &Path, id_or_identifier: &str) -> Option<String> {
    let store = read_tickets_store(data_dir);
    let needle = id_or_identifier.trim();
    store
        .tickets
        .iter()
        .find(|ticket| ticket.id == needle || ticket.identifier.eq_ignore_ascii_case(needle))
        .map(|ticket| ticket.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_tickets_crud_persists_cleanly() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-tickets-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();

        let created = create_local_ticket(
            &temp_dir,
            CreateTicketRequest {
                title: "Wire Brain MCP".to_string(),
                description: "Load memories and priorities".to_string(),
                project_id: None,
            },
            "buster",
        );
        assert!(created.error.is_none());
        assert_eq!(created.tickets.len(), 1);
        assert_eq!(created.tickets[0].identifier, "BUS-1");
        assert_eq!(created.tickets[0].status, TicketStatus::Todo);

        let ticket_id = created.tickets[0].id.clone();
        let updated = update_local_ticket(
            &temp_dir,
            &ticket_id,
            UpdateTicketRequest {
                status: Some(TicketStatus::InProgress),
                ..Default::default()
            },
        );
        assert_eq!(updated.tickets[0].status, TicketStatus::InProgress);

        let deleted = delete_local_ticket(&temp_dir, &ticket_id);
        assert!(deleted.tickets.is_empty());
    }

    #[test]
    fn parses_mcp_sse_payload_for_brain() {
        let sse = "event: message\ndata: {\"result\":{\"structuredContent\":{\"total\":2,\"items\":[{\"id\":\"m1\",\"title\":\"Cost Notes\",\"source\":\"Slack\",\"tags\":[\"cost\"],\"url\":\"https://example.com\",\"updated_at\":\"2026-12-21T10:00:00Z\"}]}}}\n";
        let parsed = parse_mcp_rpc_payload(sse).unwrap();
        let (total, entries) =
            parse_memories_list(parsed.pointer("/result/structuredContent").unwrap());
        assert_eq!(total, 2);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Cost Notes");
    }

    #[test]
    fn analysis_patterns_save_upsert_search_and_delete() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-patterns-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();

        let saved = save_analysis_pattern(
            &temp_dir,
            AnalysisPattern {
                id: String::new(),
                name: "Weekly Cost Per Credit".to_string(),
                trigger: "When checking weekly LLM cost per credit trend".to_string(),
                steps: vec!["Query ClickHouse llm_cost_total".to_string()],
                queries_or_commands: vec!["bq query --use_legacy_sql=false ...".to_string()],
                caveats: vec!["Exclude internal test orgs".to_string()],
                repo_id: Some("buster".to_string()),
                source_project_id: Some("project-1".to_string()),
                updated_at: String::new(),
            },
        )
        .unwrap();
        assert!(saved.id.starts_with("pat-"));
        assert_eq!(load_analysis_patterns(&temp_dir).len(), 1);

        let updated = save_analysis_pattern(
            &temp_dir,
            AnalysisPattern {
                id: String::new(),
                name: "weekly cost per credit".to_string(),
                trigger: "Updated trigger".to_string(),
                steps: vec!["Step 1".to_string(), "Step 2".to_string()],
                queries_or_commands: Vec::new(),
                caveats: Vec::new(),
                repo_id: Some("buster".to_string()),
                source_project_id: Some("project-2".to_string()),
                updated_at: String::new(),
            },
        )
        .unwrap();
        assert_eq!(updated.id, saved.id);
        assert_eq!(load_analysis_patterns(&temp_dir).len(), 1);

        let hits = search_analysis_patterns(&temp_dir, Some("credit"));
        assert_eq!(hits.len(), 1);
        assert!(search_analysis_patterns(&temp_dir, Some("unrelated")).is_empty());

        let remaining = delete_analysis_pattern(&temp_dir, &saved.id);
        assert!(remaining.is_empty());
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
