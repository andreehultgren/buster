use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::daemon::views;
use crate::protocol::TicketStatus;
use crate::state::{HarnessSafeguards, PrStackItem, ProjectSpec};

const REMOTE_MUTATION_PATTERNS: &[&str] = &[
    "git push",
    "gh pr create",
    "gh pr merge",
    "gh pr comment",
    "gh pr review",
    "gh pr edit",
    "gh issue create",
    "gh release create",
];

#[derive(Clone, Debug)]
pub struct PrStackSliceSpec {
    pub branch_suffix: String,
    pub title: String,
    pub body: String,
    pub paths: Vec<String>,
}

pub fn check_tool_safeguards(
    tool_name: &str,
    args: &Value,
    spec: Option<&ProjectSpec>,
) -> Result<(), String> {
    if tool_name == "bash"
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        check_remote_write_lock(command)?;
    }

    let Some(safeguards) = spec.map(|project_spec| &project_spec.safeguards) else {
        return Ok(());
    };

    match tool_name {
        "edit" | "write" => {
            if !safeguards.allow_file_edits {
                return Err(
                    "Harness safeguard: file edits are disabled for this project.".to_string(),
                );
            }
            if let Some(raw_path) = args.get("path").and_then(Value::as_str) {
                validate_write_path(raw_path, safeguards)?;
            }
        }
        "bash" => {
            if !safeguards.allow_shell {
                return Err(
                    "Harness safeguard: shell commands are disabled for this project.".to_string(),
                );
            }
            if let Some(command) = args.get("command").and_then(Value::as_str) {
                validate_shell_command(command, safeguards)?;
            }
        }
        _ => {}
    }

    Ok(())
}

fn check_remote_write_lock(command: &str) -> Result<(), String> {
    let lowered = command.to_lowercase();
    for pattern in REMOTE_MUTATION_PATTERNS {
        if lowered.contains(pattern) {
            return Err(format!(
                "Harness remote-write lock blocked `{pattern}` in bash. Complete Reviewing, Stacking, and user publish confirmation, then use `github_publish_stack`."
            ));
        }
    }
    Ok(())
}

pub fn load_repo_rules(cwd: &Path) -> Option<String> {
    let mut candidates = vec![cwd.join("AGENTS.md"), cwd.join("CLAUDE.md")];
    if let Some(parent) = cwd.parent() {
        candidates.push(parent.join("AGENTS.md"));
    }
    let mut sections = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let canonical = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical);
        if let Ok(content) = fs::read_to_string(&candidate) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                let snippet: String = trimmed.chars().take(3500).collect();
                sections.push(format!(
                    "Source: {}\n{snippet}",
                    candidate.file_name().and_then(|n| n.to_str()).unwrap_or("AGENTS.md")
                ));
            }
        }
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

pub async fn collect_worktree_diff_for_review(cwd: &Path) -> Result<String, String> {
    let status = run_git_capture(cwd, &["status", "--short"]).await?;
    let diff_stat = run_git_capture(cwd, &["diff", "--stat", "HEAD"]).await.unwrap_or_default();
    let diff_full = run_git_capture(cwd, &["diff", "HEAD"]).await.unwrap_or_default();
    let clipped_diff: String = diff_full.chars().take(18000).collect();
    Ok(format!(
        "## git status --short\n{status}\n\n## git diff --stat HEAD\n{diff_stat}\n\n## git diff HEAD\n{clipped_diff}"
    ))
}
fn validate_write_path(raw_path: &str, safeguards: &HarnessSafeguards) -> Result<(), String> {
    let normalized = raw_path
        .trim()
        .trim_start_matches("./")
        .replace('\\', "/");

    for blocked in &safeguards.blocked_path_patterns {
        let pattern = blocked.trim().trim_start_matches("./").replace('\\', "/");
        if !pattern.is_empty() && path_matches(&normalized, &pattern) {
            return Err(format!(
                "Harness safeguard blocked write to `{raw_path}` (matched blocked pattern `{blocked}`)."
            ));
        }
    }

    if !safeguards.allowed_path_prefixes.is_empty() {
        let permitted = safeguards.allowed_path_prefixes.iter().any(|allowed| {
            let prefix = allowed.trim().trim_start_matches("./").replace('\\', "/");
            !prefix.is_empty() && path_matches(&normalized, &prefix)
        });
        if !permitted {
            return Err(format!(
                "Harness safeguard blocked write to `{raw_path}` (outside allowed paths: {}).",
                safeguards.allowed_path_prefixes.join(", ")
            ));
        }
    }

    Ok(())
}

fn validate_shell_command(command: &str, safeguards: &HarnessSafeguards) -> Result<(), String> {
    let lowered = command.to_lowercase();
    for blocked in &safeguards.blocked_command_patterns {
        let pattern = blocked.trim().to_lowercase();
        if !pattern.is_empty() && lowered.contains(&pattern) {
            return Err(format!(
                "Harness safeguard blocked shell command (matched blocked pattern `{blocked}`)."
            ));
        }
    }
    Ok(())
}

fn path_matches(path: &str, pattern: &str) -> bool {
    let trimmed_pattern = pattern.trim_end_matches('*').trim_end_matches('/');
    if trimmed_pattern.is_empty() {
        return false;
    }
    path == trimmed_pattern
        || path.starts_with(&format!("{trimmed_pattern}/"))
        || path.contains(trimmed_pattern)
}

pub async fn run_completion_gate(
    cwd: &Path,
    data_dir: &Path,
    project_id: &str,
    spec: Option<&ProjectSpec>,
) -> Result<Vec<String>, String> {
    let tickets_view = views::load_local_tickets(data_dir);
    let open_tickets: Vec<String> = tickets_view
        .tickets
        .into_iter()
        .filter(|ticket| ticket.project_id == project_id && ticket.status != TicketStatus::Done)
        .map(|ticket| format!("{} ({})", ticket.identifier, ticket.title))
        .collect();
    if !open_tickets.is_empty() {
        return Err(format!(
            "Harness completion gate rejected: unfinished tickets remain: {}",
            open_tickets.join(", ")
        ));
    }

    let Some(commands) = spec.map(|project_spec| &project_spec.verification_commands) else {
        return Ok(Vec::new());
    };
    run_verification_commands(cwd, commands).await
}

pub async fn run_verification_commands(
    cwd: &Path,
    commands: &[String],
) -> Result<Vec<String>, String> {
    let mut passed = Vec::new();

    for command_text in commands {
        let trimmed = command_text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let child = Command::new("/bin/zsh")
            .args(["-lc", trimmed])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                format!("Harness verification gate failed to spawn `{trimmed}`: {error}")
            })?;

        let output = match tokio::time::timeout(Duration::from_secs(180), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return Err(format!(
                    "Harness verification gate failed running `{trimmed}`: {error}"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "Harness verification gate timed out after 180s running `{trimmed}`."
                ));
            }
        };

        if !output.status.success() {
            let exit_code = output.status.code().unwrap_or(-1);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let combined = format!("{stdout}\n{stderr}");
            let snippet: String = combined.trim().chars().take(1200).collect();
            return Err(format!(
                "Harness verification gate failed on `{trimmed}` (exit {exit_code}):\n{snippet}"
            ));
        }
        passed.push(trimmed.to_string());
    }

    Ok(passed)
}

pub async fn prepare_and_verify_pr_stack(
    cwd: &Path,
    spec: Option<&ProjectSpec>,
    slices: &[PrStackSliceSpec],
    branch_prefix: &str,
) -> Result<Vec<PrStackItem>, String> {
    if slices.is_empty() {
        return Err("PR stack must contain at least one slice.".to_string());
    }
    let merge_commits = run_git_capture(cwd, &["rev-list", "--merges", "--count", "HEAD"])
        .await
        .unwrap_or_else(|_| "0".to_string());
    let _ = merge_commits;

    let base_branch = detect_base_branch(cwd).await;
    let base_ref = resolve_base_ref(cwd, &base_branch).await?;

    let mut changed_files = Vec::new();
    let status_out = run_git_capture(cwd, &["status", "--porcelain"]).await?;
    for line in status_out.lines() {
        if line.len() > 3 {
            let path = line[3..].trim();
            if !path.is_empty() {
                changed_files.push(path.to_string());
            }
        }
    }
    if let Some(safeguards) = spec.map(|project_spec| &project_spec.safeguards) {
        for changed in &changed_files {
            validate_write_path(changed, safeguards)?;
        }
    }

    let verification_commands = spec
        .map(|project_spec| project_spec.verification_commands.clone())
        .unwrap_or_default();

    let mut built_items: Vec<PrStackItem> = Vec::new();
    let mut parent_branch = base_branch.clone();
    let mut parent_ref = base_ref.clone();
    let staged_backup_needed = !changed_files.is_empty();

    if staged_backup_needed && slices.len() == 1 {
        let slice = &slices[0];
        let branch = normalize_branch_name(&slice.branch_suffix, branch_prefix);
        run_git_capture(cwd, &["checkout", "-B", &branch]).await?;
        if slice.paths.is_empty() {
            run_git_capture(cwd, &["add", "-A"]).await?;
        } else {
            let mut add_args = vec!["add", "--"];
            for path in &slice.paths {
                add_args.push(path.as_str());
            }
            run_git_capture(cwd, &add_args).await?;
        }
        let commit_message = format_commit_message(&slice.title, &slice.body);
        run_git_capture(cwd, &["commit", "-m", &commit_message]).await?;
        let sha = run_git_capture(cwd, &["rev-parse", "HEAD"]).await?;
        run_verification_commands(cwd, &verification_commands).await?;
        built_items.push(PrStackItem {
            branch,
            base_branch: parent_branch,
            title: slice.title.clone(),
            body: slice.body.clone(),
            commit_sha: sha.trim().to_string(),
            verified: true,
            pr_url: None,
        });
        return Ok(built_items);
    }

    if staged_backup_needed {
        let tip_branch = normalize_branch_name(
            &format!("stack-source-{}", uuid::Uuid::new_v4().simple()),
            branch_prefix,
        );
        run_git_capture(cwd, &["checkout", "-B", &tip_branch]).await?;
        run_git_capture(cwd, &["add", "-A"]).await?;
        run_git_capture(cwd, &["commit", "-m", "chore: snapshot worktree for PR stack"]).await?;
        let source_sha = run_git_capture(cwd, &["rev-parse", "HEAD"]).await?;
        let source_sha = source_sha.trim().to_string();

        for slice in slices {
            if slice.paths.is_empty() {
                return Err(format!(
                    "Multi-PR stack slice `{}` must specify explicit `paths`.",
                    slice.title
                ));
            }
            let branch = normalize_branch_name(&slice.branch_suffix, branch_prefix);
            run_git_capture(cwd, &["checkout", "-B", &branch, &parent_ref]).await?;
            let mut checkout_args = vec!["checkout", &source_sha, "--"];
            for path in &slice.paths {
                checkout_args.push(path.as_str());
            }
            run_git_capture(cwd, &checkout_args).await?;
            run_git_capture(cwd, &["add", "-A"]).await?;
            let commit_message = format_commit_message(&slice.title, &slice.body);
            run_git_capture(cwd, &["commit", "-m", &commit_message]).await?;
            let sha = run_git_capture(cwd, &["rev-parse", "HEAD"]).await?;
            let sha = sha.trim().to_string();
            run_verification_commands(cwd, &verification_commands).await?;
            built_items.push(PrStackItem {
                branch: branch.clone(),
                base_branch: parent_branch.clone(),
                title: slice.title.clone(),
                body: slice.body.clone(),
                commit_sha: sha.clone(),
                verified: true,
                pr_url: None,
            });
            parent_branch = branch;
            parent_ref = sha;
        }
        let _ = run_git_capture(cwd, &["branch", "-D", &tip_branch]).await;
        return Ok(built_items);
    }

    for slice in slices {
        let branch = normalize_branch_name(&slice.branch_suffix, branch_prefix);
        run_git_capture(cwd, &["checkout", "-B", &branch]).await?;
        let sha = run_git_capture(cwd, &["rev-parse", "HEAD"]).await?;
        run_verification_commands(cwd, &verification_commands).await?;
        built_items.push(PrStackItem {
            branch: branch.clone(),
            base_branch: parent_branch.clone(),
            title: slice.title.clone(),
            body: slice.body.clone(),
            commit_sha: sha.trim().to_string(),
            verified: true,
            pr_url: None,
        });
        parent_branch = branch;
    }
    Ok(built_items)
}

pub async fn publish_pr_stack(
    cwd: &Path,
    items: &[PrStackItem],
) -> Result<Vec<PrStackItem>, String> {
    if items.is_empty() {
        return Err("No verified PR stack items to publish.".to_string());
    }
    let mut published = Vec::with_capacity(items.len());
    let total = items.len();

    for (index, item) in items.iter().enumerate() {
        if matches!(item.branch.as_str(), "main" | "master") {
            return Err(format!("Refusing to push protected branch `{}`.", item.branch));
        }
        if !item.verified {
            return Err(format!(
                "Refusing to publish unverified stack branch `{}`.",
                item.branch
            ));
        }
        run_git_capture(
            cwd,
            &["push", "-u", "origin", &item.branch, "--force-with-lease"],
        )
        .await?;

        let stack_note = if total > 1 {
            format!("\n\n---\nPR {}/{} in stack (base: `{}`).", index + 1, total, item.base_branch)
        } else {
            String::new()
        };
        let full_body = format!("{}{stack_note}", item.body.trim());

        let pr_url = match run_gh_capture(
            cwd,
            &[
                "pr",
                "create",
                "--draft",
                "--base",
                &item.base_branch,
                "--head",
                &item.branch,
                "--title",
                &item.title,
                "--body",
                &full_body,
            ],
        )
        .await
        {
            Ok(url) => url.trim().to_string(),
            Err(_) => {
                let existing = run_gh_capture(
                    cwd,
                    &["pr", "view", &item.branch, "--json", "url", "-q", ".url"],
                )
                .await?;
                existing.trim().to_string()
            }
        };
        let mut updated = item.clone();
        updated.pr_url = Some(pr_url);
        published.push(updated);
    }
    Ok(published)
}

fn normalize_branch_name(raw: &str, branch_prefix: &str) -> String {
    let clean_prefix = branch_prefix.trim().trim_matches('/');
    let prefix_with_slash = if clean_prefix.is_empty() {
        "buster/".to_string()
    } else {
        format!("{clean_prefix}/")
    };
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.starts_with(&prefix_with_slash) {
        trimmed.to_string()
    } else {
        let mut slug = String::new();
        let mut prev_dash = false;
        for ch in trimmed.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                slug.push(ch.to_ascii_lowercase());
                prev_dash = false;
            } else if !prev_dash && !slug.is_empty() {
                slug.push('-');
                prev_dash = true;
            }
        }
        let clean = slug.trim_matches('-');
        if clean.is_empty() {
            format!("{prefix_with_slash}stack-pr")
        } else {
            format!("{prefix_with_slash}{clean}")
        }
    }
}

fn format_commit_message(title: &str, body: &str) -> String {
    let trimmed_body = body.trim();
    if trimmed_body.is_empty() {
        title.trim().to_string()
    } else {
        format!("{}\n\n{trimmed_body}", title.trim())
    }
}

async fn detect_base_branch(cwd: &Path) -> String {
    if let Ok(raw) = run_git_capture(cwd, &["symbolic-ref", "refs/remotes/origin/HEAD"]).await
        && let Some(name) = raw.trim().strip_prefix("refs/remotes/origin/")
        && !name.is_empty()
    {
        return name.to_string();
    }
    "main".to_string()
}

async fn resolve_base_ref(cwd: &Path, base_branch: &str) -> Result<String, String> {
    let remote_ref = format!("origin/{base_branch}");
    if run_git_capture(cwd, &["rev-parse", "--verify", &remote_ref])
        .await
        .is_ok()
    {
        return Ok(remote_ref);
    }
    if run_git_capture(cwd, &["rev-parse", "--verify", base_branch])
        .await
        .is_ok()
    {
        return Ok(base_branch.to_string());
    }
    run_git_capture(cwd, &["rev-parse", "HEAD"])
        .await
        .map(|sha| sha.trim().to_string())
}

async fn run_git_capture(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| format!("git {} failed to spawn: {error}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("git {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

async fn run_gh_capture(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("gh")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| format!("gh {} failed to spawn: {error}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("gh {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}
#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;
    use crate::protocol::CreateTicketRequest;

    #[test]
    fn enforces_path_and_command_safeguards_deterministically() {
        let spec = ProjectSpec {
            goal: "Refactor UI".to_string(),
            requirements: Vec::new(),
            safeguards: HarnessSafeguards {
                allow_file_edits: true,
                allow_shell: true,
                blocked_path_patterns: vec!["infra/".to_string(), ".env".to_string()],
                allowed_path_prefixes: vec!["src/".to_string()],
                blocked_command_patterns: vec!["git push".to_string(), "rm -rf".to_string()],
                notes: Vec::new(),
            },
            verification_commands: Vec::new(),
        };

        assert!(
            check_tool_safeguards("edit", &json!({ "path": "src/main.rs" }), Some(&spec)).is_ok()
        );
        assert!(
            check_tool_safeguards("write", &json!({ "path": "infra/prod.yaml" }), Some(&spec))
                .is_err()
        );
        assert!(
            check_tool_safeguards("write", &json!({ "path": "Cargo.toml" }), Some(&spec)).is_err()
        );
        assert!(
            check_tool_safeguards("bash", &json!({ "command": "cargo test" }), Some(&spec)).is_ok()
        );
        assert!(
            check_tool_safeguards(
                "bash",
                &json!({ "command": "git push origin main" }),
                Some(&spec)
            )
            .is_err()
        );
        assert!(
            check_tool_safeguards("bash", &json!({ "command": "gh pr create --fill" }), None)
                .is_err()
        );
    }

    #[tokio::test]
    async fn completion_gate_blocks_open_tickets_and_failing_checks() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-gate-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();

        let created = views::create_local_ticket(
            &temp_dir,
            CreateTicketRequest {
                title: "Finish gate".to_string(),
                description: String::new(),
                project_id: Some("project-1".to_string()),
            },
            "project-1",
        );
        let ticket_id = created.tickets[0].id.clone();

        let spec = ProjectSpec {
            goal: "Test gate".to_string(),
            requirements: Vec::new(),
            safeguards: HarnessSafeguards::default(),
            verification_commands: vec!["true".to_string()],
        };
        assert!(
            run_completion_gate(&temp_dir, &temp_dir, "project-1", Some(&spec))
                .await
                .is_err()
        );

        views::update_local_ticket(
            &temp_dir,
            &ticket_id,
            crate::protocol::UpdateTicketRequest {
                status: Some(TicketStatus::Done),
                ..Default::default()
            },
        );
        let passed = run_completion_gate(&temp_dir, &temp_dir, "project-1", Some(&spec))
            .await
            .expect("gate passes once tickets are done and checks succeed");
        assert_eq!(passed, vec!["true".to_string()]);

        let failing_spec = ProjectSpec {
            verification_commands: vec!["false".to_string()],
            ..spec
        };
        assert!(
            run_completion_gate(&temp_dir, &temp_dir, "project-1", Some(&failing_spec))
                .await
                .is_err()
        );
    }
}
