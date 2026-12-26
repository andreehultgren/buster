use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::time::Instant;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::config::ModelDefinition;
use crate::daemon::wif::WifClient;
use crate::state::{ProjectSpec, SpecialistReviewMetric, SubagentTemplate};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AreaRiskScore {
    pub area: String,
    pub files: Vec<String>,
    pub potential_for_bugs: u8,
    pub potential_for_simplification: u8,
    pub touches_wire_or_schema: bool,
    pub touches_tests: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub reviewer: String,
    pub severity: String,
    pub file_line: String,
    pub title: String,
    pub what: String,
    pub suggested_fix: String,
    pub confidence: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DragonflyReviewOutcome {
    pub approved: bool,
    pub summary: String,
    pub specialists_run: Vec<String>,
    pub areas: Vec<AreaRiskScore>,
    pub blocking_findings: Vec<ReviewFinding>,
    pub advisory_findings: Vec<ReviewFinding>,
    pub existing_pr_threads: Vec<String>,
    pub specialist_metrics: Vec<SpecialistReviewMetric>,
}

#[derive(Clone, Debug)]
struct DiffBundle {
    base_ref: String,
    head_sha: String,
    branch_name: String,
    changed_files: Vec<String>,
    status_short: String,
    diff_stat: String,
    full_diff: String,
    existing_pr_threads: Vec<String>,
}

#[derive(Clone, Debug)]
struct SpecialistTask {
    id: String,
    min_confidence: u8,
    system_prompt: String,
    focus_areas: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub async fn run_dragonfly_fanout_review(
    cwd: &Path,
    data_dir: &Path,
    wif_client: &WifClient,
    default_reviewer_model: &ModelDefinition,
    available_models: &[ModelDefinition],
    subagent_templates: &[SubagentTemplate],
    spec: Option<&ProjectSpec>,
    repo_rules_summary: Option<&str>,
    cycle: usize,
) -> Result<DragonflyReviewOutcome, String> {
    let bundle = collect_diff_bundle(cwd).await?;
    let areas = score_changed_areas(&bundle.changed_files, &bundle.full_diff);
    let specialists = build_specialist_fanout(&areas);
    let specialists_run: Vec<String> = specialists.iter().map(|item| item.id.clone()).collect();

    let shared_payload = json!({
        "cycle": cycle,
        "base_ref": bundle.base_ref,
        "branch": bundle.branch_name,
        "goal": spec.map(|item| item.goal.as_str()).unwrap_or(""),
        "requirements": spec.map(|item| item.requirements.clone()).unwrap_or_default(),
        "repo_rules": repo_rules_summary,
        "areas": areas,
        "changed_files": bundle.changed_files,
        "git_status": bundle.status_short,
        "diff_stat": bundle.diff_stat,
        "existing_pr_threads": bundle.existing_pr_threads,
        "diff": bundle.full_diff,
    });

    let futures = specialists.iter().map(|specialist| {
        let (template_id, assigned_model, custom_prompt) = resolve_specialist_assignment(
            &specialist.id,
            subagent_templates,
            available_models,
            default_reviewer_model,
        );
        let system_prompt = if custom_prompt.trim().is_empty() {
            specialist.system_prompt.clone()
        } else {
            format!(
                "{}\n\nAdditional profile guidance:\n{}",
                specialist.system_prompt,
                custom_prompt.trim()
            )
        };
        let mut payload = shared_payload.clone();
        payload["assigned_specialist"] = json!(specialist.id);
        payload["assigned_template"] = json!(template_id);
        payload["focus_areas"] = json!(specialist.focus_areas);
        payload["min_confidence"] = json!(specialist.min_confidence);
        let user_prompt = serde_json::to_string_pretty(&payload).unwrap_or_default();
        let specialist_id = specialist.id.clone();
        let min_confidence = specialist.min_confidence;
        async move {
            let started_at = Instant::now();
            let raw = wif_client
                .complete_single_turn_text(&assigned_model, &system_prompt, &user_prompt)
                .await;
            let duration_ms = started_at.elapsed().as_millis() as u64;
            (
                specialist_id,
                template_id,
                assigned_model,
                min_confidence,
                duration_ms,
                raw,
            )
        }
    });

    let specialist_results = join_all(futures).await;
    let mut all_findings: Vec<ReviewFinding> = Vec::new();
    let mut specialist_errors: Vec<String> = Vec::new();
    let mut specialist_metrics: Vec<SpecialistReviewMetric> = Vec::new();

    for (specialist_id, template_id, assigned_model, min_confidence, duration_ms, result) in
        specialist_results
    {
        match result {
            Ok(raw_text) => {
                let parsed = parse_specialist_findings(&specialist_id, min_confidence, &raw_text);
                let blocking_count = parsed
                    .iter()
                    .filter(|item| {
                        item.severity == "critical"
                            || (item.severity == "medium" && item.confidence >= 85)
                    })
                    .count();
                specialist_metrics.push(SpecialistReviewMetric {
                    specialist_id: specialist_id.clone(),
                    template_id,
                    model_id: assigned_model.id.clone(),
                    model_name: assigned_model.name.clone(),
                    findings_count: parsed.len(),
                    blocking_count,
                    duration_ms,
                    had_error: false,
                });
                all_findings.extend(parsed);
            }
            Err(error) => {
                specialist_metrics.push(SpecialistReviewMetric {
                    specialist_id: specialist_id.clone(),
                    template_id,
                    model_id: assigned_model.id.clone(),
                    model_name: assigned_model.name.clone(),
                    findings_count: 0,
                    blocking_count: 0,
                    duration_ms,
                    had_error: true,
                });
                specialist_errors.push(format!("{specialist_id}: {error}"));
            }
        }
    }

    let deduped = deduplicate_and_sort_findings(all_findings);
    let mut blocking_findings = Vec::new();
    let mut advisory_findings = Vec::new();
    for finding in deduped {
        let is_blocking = finding.severity == "critical"
            || (finding.severity == "medium" && finding.confidence >= 85);
        if is_blocking {
            blocking_findings.push(finding);
        } else {
            advisory_findings.push(finding);
        }
    }

    let approved = blocking_findings.is_empty() && specialist_errors.is_empty();
    let summary = if !specialist_errors.is_empty() {
        format!(
            "Dragonfly review ({} specialists) hit error: {}",
            specialists_run.len(),
            specialist_errors.join("; ")
        )
    } else if approved {
        format!(
            "Dragonfly passed ({} specialists, 0 blocking, {} advisory).",
            specialists_run.len(),
            advisory_findings.len()
        )
    } else {
        format!(
            "Dragonfly flagged {} blocking and {} advisory issue(s) across {} specialists.",
            blocking_findings.len(),
            advisory_findings.len(),
            specialists_run.len()
        )
    };

    write_review_stamp(
        data_dir,
        &bundle.head_sha,
        &bundle.branch_name,
        blocking_findings.len(),
        advisory_findings.len(),
        &specialists_run,
    );

    Ok(DragonflyReviewOutcome {
        approved,
        summary,
        specialists_run,
        areas,
        blocking_findings,
        advisory_findings,
        existing_pr_threads: bundle.existing_pr_threads,
        specialist_metrics,
    })
}

pub fn resolve_specialist_assignment(
    specialist_id: &str,
    templates: &[SubagentTemplate],
    available_models: &[ModelDefinition],
    default_reviewer_model: &ModelDefinition,
) -> (String, ModelDefinition, String) {
    let candidate_ids: &[&str] = match specialist_id {
        "correctness" => &[
            "review-correctness",
            "correctness-reviewer",
            "correctness",
            "reviewer",
        ],
        "simplification" => &[
            "review-simplification",
            "simplification-reviewer",
            "simplification",
            "reviewer",
        ],
        "deploy-edge" => &[
            "review-deploy",
            "deploy-reviewer",
            "deploy-edge",
            "reviewer",
        ],
        "comments" => &[
            "comment-reviewer",
            "review-comments",
            "comments",
            "reviewer",
        ],
        "dedup" => &["dedup-reviewer", "review-dedup", "dedup", "reviewer"],
        "tests" => &["test-reviewer", "review-tests", "tester", "reviewer"],
        _ => &["reviewer"],
    };
    for candidate in candidate_ids {
        if let Some(template) = templates.iter().find(|item| {
            item.id.eq_ignore_ascii_case(candidate) || item.name.eq_ignore_ascii_case(candidate)
        }) {
            let model = template
                .model_id
                .as_deref()
                .and_then(|id| available_models.iter().find(|model| model.id == id))
                .cloned()
                .unwrap_or_else(|| default_reviewer_model.clone());
            return (template.id.clone(), model, template.role_prompt.clone());
        }
    }
    (
        "reviewer".to_string(),
        default_reviewer_model.clone(),
        String::new(),
    )
}
pub fn score_changed_areas(changed_files: &[String], full_diff: &str) -> Vec<AreaRiskScore> {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in changed_files {
        let area = classify_area(path);
        grouped.entry(area).or_default().push(path.clone());
    }

    let lowered_diff = full_diff.to_lowercase();
    grouped
        .into_iter()
        .map(|(area, files)| {
            let touches_tests = files.iter().any(|path| is_test_path(path));
            let touches_wire_or_schema = files.iter().any(|path| is_wire_or_schema_path(path))
                || lowered_diff.contains("serde")
                || lowered_diff.contains("migration")
                || lowered_diff.contains("feature_flag");

            let mut bug_score: u8 = 4;
            if files.len() >= 3 {
                bug_score = bug_score.saturating_add(2);
            }
            if files.iter().any(|path| is_high_risk_code_path(path)) {
                bug_score = bug_score.saturating_add(3);
            }
            if touches_wire_or_schema {
                bug_score = bug_score.saturating_add(1);
            }

            let mut simplify_score: u8 = 3;
            if files.len() >= 3 || full_diff.lines().count() >= 180 {
                simplify_score = simplify_score.saturating_add(3);
            }
            if full_diff.lines().count() >= 400 {
                simplify_score = simplify_score.saturating_add(2);
            }

            AreaRiskScore {
                area,
                files,
                potential_for_bugs: bug_score.min(10),
                potential_for_simplification: simplify_score.min(10),
                touches_wire_or_schema,
                touches_tests,
            }
        })
        .collect()
}

fn build_specialist_fanout(areas: &[AreaRiskScore]) -> Vec<SpecialistTask> {
    let mut tasks = Vec::new();

    let high_bug_areas: Vec<String> = areas
        .iter()
        .filter(|area| area.potential_for_bugs >= 6)
        .map(|area| area.area.clone())
        .collect();
    let correctness_focus = if high_bug_areas.is_empty() {
        areas.iter().map(|area| area.area.clone()).collect()
    } else {
        high_bug_areas
    };
    tasks.push(SpecialistTask {
        id: "correctness".to_string(),
        min_confidence: 80,
        focus_areas: correctness_focus,
        system_prompt: concat!(
            "You are Dragonfly's Correctness reviewer. Trace every code path touched by the diff for logic errors, broken invariants, null/empty edge cases, race conditions, resource leaks, missing error handling, security bugs, and AGENTS.md/CLAUDE.md rule violations. ",
            "Rate every finding 0-100 confidence and ONLY report issues with confidence >= 80 that hold up under scrutiny. ",
            "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"one concise sentence\",\"suggested_fix\":\"concrete fix\",\"confidence\":85}]}."
        )
        .to_string(),
    });

    let simplify_areas: Vec<String> = areas
        .iter()
        .filter(|area| area.potential_for_simplification >= 6)
        .map(|area| area.area.clone())
        .collect();
    if !simplify_areas.is_empty() {
        tasks.push(SpecialistTask {
            id: "simplification".to_string(),
            min_confidence: 80,
            focus_areas: simplify_areas,
            system_prompt: concat!(
                "You are Dragonfly's Simplification reviewer. Identify over-engineering, dead branches, redundant state, unnecessary abstractions, or bloated control flow introduced by this diff. ",
                "Do not emit cosmetic style nits. Rate confidence 0-100 and ONLY report high-value simplifications with confidence >= 80. ",
                "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"one concise sentence\",\"suggested_fix\":\"concrete simplification\",\"confidence\":85}]}."
            )
            .to_string(),
        });
    }

    let wire_areas: Vec<String> = areas
        .iter()
        .filter(|area| area.touches_wire_or_schema)
        .map(|area| area.area.clone())
        .collect();
    if !wire_areas.is_empty() {
        tasks.push(SpecialistTask {
            id: "deploy-edge".to_string(),
            min_confidence: 80,
            focus_areas: wire_areas,
            system_prompt: concat!(
                "You are Dragonfly's Deployment Edge-Cases reviewer. Deploys are gradual (~10 minutes) so old and new clients/servers/state files coexist and call each other in mixed versions. ",
                "Check wire formats, JSON/serde compatibility, defaults, enums, schemas, migrations, and feature flags for backward/forward breakage. ",
                "Rate confidence 0-100 and ONLY report real compatibility risks with confidence >= 80. ",
                "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"one concise sentence\",\"suggested_fix\":\"concrete compatibility fix\",\"confidence\":85}]}."
            )
            .to_string(),
        });
    }

    tasks.push(SpecialistTask {
        id: "comments".to_string(),
        min_confidence: 70,
        focus_areas: areas.iter().map(|area| area.area.clone()).collect(),
        system_prompt: concat!(
            "You are Dragonfly's Comment & Docs reviewer. Comments must earn their keep: explain why never what, declarative present tense, no narration ('now we also'), no signature-restating docs, no commented-out code, no bare TODOs, no inaccurate comments. ",
            "Rate confidence 0-100 and ONLY report findings with confidence >= 70. ",
            "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"one concise sentence\",\"suggested_fix\":\"delete or concise rewrite\",\"confidence\":80}]}."
        )
        .to_string(),
    });

    tasks.push(SpecialistTask {
        id: "dedup".to_string(),
        min_confidence: 80,
        focus_areas: areas.iter().map(|area| area.area.clone()).collect(),
        system_prompt: concat!(
            "You are Dragonfly's Duplication reviewer. Find genuine maintenance-risk duplication introduced by this diff: blocks copied 2-3x with small edits, sub-function copies of existing helpers, or repetitive logic collapsible into a table/helper. ",
            "Ignore coincidence between independent owners. Rate confidence 0-100 and ONLY report genuine duplicates with confidence >= 80. ",
            "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"what duplicates what\",\"suggested_fix\":\"smallest consolidation\",\"confidence\":85}]}."
        )
        .to_string(),
    });

    let test_areas: Vec<String> = areas
        .iter()
        .filter(|area| area.touches_tests)
        .map(|area| area.area.clone())
        .collect();
    if !test_areas.is_empty() {
        tasks.push(SpecialistTask {
            id: "tests".to_string(),
            min_confidence: 70,
            focus_areas: test_areas,
            system_prompt: concat!(
                "You are Dragonfly's Test Quality reviewer. Check added/modified tests for assertions that cannot meaningfully fail, duplicate test coverage, brittle timing/flakiness, and missing edge-case coverage for the changed production code. ",
                "Rate confidence 0-100 and ONLY report findings with confidence >= 70. ",
                "Respond ONLY with valid JSON: {\"findings\":[{\"severity\":\"critical|medium|low\",\"file_line\":\"path:line\",\"title\":\"short title\",\"what\":\"one concise sentence\",\"suggested_fix\":\"concrete test fix\",\"confidence\":80}]}."
            )
            .to_string(),
        });
    }

    tasks
}

pub fn parse_specialist_findings(
    specialist_id: &str,
    min_confidence: u8,
    raw_text: &str,
) -> Vec<ReviewFinding> {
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
    let Ok(parsed) = serde_json::from_str::<Value>(json_slice) else {
        return Vec::new();
    };
    let Some(items) = parsed.get("findings").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let confidence = item
            .get("confidence")
            .and_then(Value::as_u64)
            .map(|value| value.min(100) as u8)
            .unwrap_or(0);
        if confidence < min_confidence {
            continue;
        }
        let severity = match item
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("medium")
            .to_lowercase()
            .as_str()
        {
            "critical" | "high" => "critical",
            "low" | "nit" | "nits" => "low",
            _ => "medium",
        }
        .to_string();
        let file_line = item
            .get("file_line")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .trim()
            .to_string();
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Review finding")
            .trim()
            .to_string();
        let what = item
            .get("what")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let suggested_fix = item
            .get("suggested_fix")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() && what.is_empty() {
            continue;
        }
        out.push(ReviewFinding {
            reviewer: specialist_id.to_string(),
            severity,
            file_line,
            title,
            what,
            suggested_fix,
            confidence,
        });
    }
    out
}

pub fn deduplicate_and_sort_findings(findings: Vec<ReviewFinding>) -> Vec<ReviewFinding> {
    let mut unique: BTreeMap<String, ReviewFinding> = BTreeMap::new();
    for finding in findings {
        let key = format!(
            "{}::{}",
            finding.file_line.to_lowercase(),
            finding.title.to_lowercase()
        );
        match unique.get(&key) {
            Some(existing) if existing.confidence >= finding.confidence => {}
            _ => {
                unique.insert(key, finding);
            }
        }
    }
    let mut sorted: Vec<ReviewFinding> = unique.into_values().collect();
    sorted.sort_by(|left, right| {
        severity_rank(&left.severity)
            .cmp(&severity_rank(&right.severity))
            .then_with(|| right.confidence.cmp(&left.confidence))
            .then_with(|| left.file_line.cmp(&right.file_line))
    });
    sorted
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "critical" => 0,
        "medium" => 1,
        _ => 2,
    }
}

fn classify_area(path: &str) -> String {
    let normalized = path.trim().trim_start_matches("./").replace('\\', "/");
    let segments: Vec<&str> = normalized.split('/').collect();
    match segments.as_slice() {
        [first, second, ..] => format!("{first}/{second}"),
        [only] => (*only).to_string(),
        [] => "root".to_string(),
    }
}

fn is_test_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("test")
        || lower.contains("spec.")
        || lower.contains("__tests__")
        || lower.ends_with("_test.go")
        || lower.ends_with("_test.rs")
}

fn is_wire_or_schema_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("protocol")
        || lower.contains("schema")
        || lower.contains("migration")
        || lower.contains("proto")
        || lower.contains("api")
        || lower.contains("state.rs")
        || lower.contains("config.rs")
}

fn is_high_risk_code_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("daemon")
        || lower.contains("auth")
        || lower.contains("safeguard")
        || lower.contains("wif")
        || lower.contains("tailscale")
        || lower.contains("billing")
        || lower.contains("inference")
}

async fn collect_diff_bundle(cwd: &Path) -> Result<DiffBundle, String> {
    let branch_name = run_cmd(cwd, "git", &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .map(|out| out.trim().to_string())
        .unwrap_or_else(|_| "HEAD".to_string());
    let head_sha = run_cmd(cwd, "git", &["rev-parse", "HEAD"])
        .await
        .map(|out| out.trim().to_string())
        .unwrap_or_else(|_| "uncommitted".to_string());
    let base_ref = detect_review_base_ref(cwd).await;
    let status_short = run_cmd(cwd, "git", &["status", "--short"])
        .await
        .unwrap_or_default();

    let mut changed_files: Vec<String> = Vec::new();
    for line in status_short.lines() {
        if line.len() > 3 {
            let file = line[3..].trim();
            if !file.is_empty() && !changed_files.contains(&file.to_string()) {
                changed_files.push(file.to_string());
            }
        }
    }
    if let Ok(committed_files) = run_cmd(
        cwd,
        "git",
        &["diff", "--name-only", &format!("{base_ref}...HEAD")],
    )
    .await
    {
        for line in committed_files.lines() {
            let file = line.trim();
            if !file.is_empty() && !changed_files.contains(&file.to_string()) {
                changed_files.push(file.to_string());
            }
        }
    }

    let diff_stat = run_cmd(cwd, "git", &["diff", "--stat", &base_ref])
        .await
        .or_else(|_| Ok::<String, String>(String::new()))
        .unwrap_or_default();
    let raw_diff = run_cmd(cwd, "git", &["diff", &base_ref])
        .await
        .or_else(|_| Ok::<String, String>(String::new()))
        .unwrap_or_default();
    let full_diff: String = raw_diff.chars().take(24000).collect();
    let existing_pr_threads = collect_existing_pr_comments(cwd).await;

    Ok(DiffBundle {
        base_ref,
        head_sha,
        branch_name,
        changed_files,
        status_short,
        diff_stat,
        full_diff,
        existing_pr_threads,
    })
}

async fn detect_review_base_ref(cwd: &Path) -> String {
    if let Ok(raw) = run_cmd(cwd, "git", &["symbolic-ref", "refs/remotes/origin/HEAD"]).await
        && let Some(branch) = raw.trim().strip_prefix("refs/remotes/origin/")
    {
        let candidate = format!("origin/{branch}");
        if run_cmd(cwd, "git", &["rev-parse", "--verify", &candidate])
            .await
            .is_ok()
        {
            return candidate;
        }
    }
    for candidate in ["origin/main", "origin/master", "HEAD"] {
        if run_cmd(cwd, "git", &["rev-parse", "--verify", candidate])
            .await
            .is_ok()
        {
            return candidate.to_string();
        }
    }
    "HEAD".to_string()
}

async fn collect_existing_pr_comments(cwd: &Path) -> Vec<String> {
    let Ok(raw) = run_cmd(
        cwd,
        "gh",
        &[
            "pr",
            "view",
            "--json",
            "reviews,comments",
            "-q",
            ".comments[].body",
        ],
    )
    .await
    else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(15)
        .map(|line| line.chars().take(240).collect())
        .collect()
}

fn write_review_stamp(
    data_dir: &Path,
    head_sha: &str,
    branch: &str,
    blocking: usize,
    advisory: usize,
    specialists: &[String],
) {
    let stamp_dir = data_dir.join("reviewed");
    if fs::create_dir_all(&stamp_dir).is_err() {
        return;
    }
    let safe_sha: String = head_sha
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    if safe_sha.is_empty() {
        return;
    }
    let content = format!(
        "branch={branch} blocking={blocking} advisory={advisory} specialists={}\n",
        specialists.join(",")
    );
    let _ = fs::write(stamp_dir.join(safe_sha), content);
}

async fn run_cmd(cwd: &Path, program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| format!("{program} failed: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(stderr);
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_areas_and_builds_expected_dragonfly_fanout() {
        let files = vec![
            "src/daemon/wif.rs".to_string(),
            "src/protocol.rs".to_string(),
            "src/daemon/wif_test.rs".to_string(),
        ];
        let big_diff = "+line\n".repeat(220);
        let areas = score_changed_areas(&files, &big_diff);
        let specialists = build_specialist_fanout(&areas);
        let ids: Vec<&str> = specialists.iter().map(|item| item.id.as_str()).collect();
        assert!(ids.contains(&"correctness"));
        assert!(ids.contains(&"simplification"));
        assert!(ids.contains(&"deploy-edge"));
        assert!(ids.contains(&"comments"));
        assert!(ids.contains(&"dedup"));
        assert!(ids.contains(&"tests"));
    }

    #[test]
    fn filters_low_confidence_and_deduplicates_findings() {
        let raw = r#"{"findings":[
            {"severity":"critical","file_line":"src/a.rs:10","title":"Nil deref","what":"Panics on empty","suggested_fix":"Check empty","confidence":92},
            {"severity":"medium","file_line":"src/a.rs:10","title":"Nil deref","what":"Dup lower conf","suggested_fix":"Check empty","confidence":81},
            {"severity":"low","file_line":"src/b.rs:5","title":"Nit","what":"Minor nit","suggested_fix":"None","confidence":60}
        ]}"#;
        let parsed = parse_specialist_findings("correctness", 80, raw);
        assert_eq!(parsed.len(), 2);
        let deduped = deduplicate_and_sort_findings(parsed);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].severity, "critical");
        assert_eq!(deduped[0].confidence, 92);
    }

    #[test]
    fn resolves_per_specialist_models_from_settings_templates() {
        let models = crate::config::default_models();
        let default_reviewer = models
            .iter()
            .find(|item| item.id == "gpt-5-4")
            .unwrap()
            .clone();
        let mut templates = crate::state::default_subagent_templates();
        for template in &mut templates {
            if template.id == "comment-reviewer" {
                template.model_id = Some("claude-sonnet-4-6".to_string());
            }
            if template.id == "dedup-reviewer" {
                template.model_id = Some("gemini-2-5-pro".to_string());
            }
        }

        let (tpl_comments, model_comments, _) =
            resolve_specialist_assignment("comments", &templates, &models, &default_reviewer);
        assert_eq!(tpl_comments, "comment-reviewer");
        assert_eq!(model_comments.id, "claude-sonnet-4-6");

        let (tpl_dedup, model_dedup, _) =
            resolve_specialist_assignment("dedup", &templates, &models, &default_reviewer);
        assert_eq!(tpl_dedup, "dedup-reviewer");
        assert_eq!(model_dedup.id, "gemini-2-5-pro");

        let (tpl_correctness, model_correctness, _) =
            resolve_specialist_assignment("correctness", &templates, &models, &default_reviewer);
        assert_eq!(tpl_correctness, "reviewer");
        assert_eq!(model_correctness.id, "gpt-5-4");
    }
}
