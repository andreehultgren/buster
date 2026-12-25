use std::fs;
use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::daemon::tools::resolve_project_dir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionedWorktree {
    pub path: String,
    pub branch: String,
    pub repo_root: String,
}

pub async fn provision_worktree(
    repo_path_raw: &str,
    data_dir: &Path,
    repo_id: &str,
    project_id: &str,
    project_name: &str,
    branch_prefix: &str,
) -> Option<ProvisionedWorktree> {
    let repo_root = resolve_project_dir(repo_path_raw);
    if !repo_root.exists() {
        return None;
    }

    let head_check = Command::new("git")
        .args(["-C", &repo_root.to_string_lossy(), "rev-parse", "--verify", "HEAD"])
        .output()
        .await
        .ok()?;
    if !head_check.status.success() {
        return None;
    }

    let worktrees_root = data_dir.join("worktrees").join(sanitize_segment(repo_id));
    if fs::create_dir_all(&worktrees_root).is_err() {
        return None;
    }
    let worktree_dir = worktrees_root.join(sanitize_segment(project_id));
    if worktree_dir.exists() {
        return None;
    }

    let slug = build_branch_slug(project_name, project_id);
    let clean_prefix = sanitize_segment(branch_prefix);
    let prefix = if clean_prefix.is_empty() {
        "buster".to_string()
    } else {
        clean_prefix
    };
    let branch_name = format!("{prefix}/{slug}");
    let worktree_str = worktree_dir.to_string_lossy().to_string();
    let repo_root_str = repo_root.to_string_lossy().to_string();

    let add_with_branch = Command::new("git")
        .args([
            "-C",
            &repo_root_str,
            "worktree",
            "add",
            "-b",
            &branch_name,
            &worktree_str,
            "HEAD",
        ])
        .output()
        .await
        .ok()?;

    if add_with_branch.status.success() {
        return Some(ProvisionedWorktree {
            path: worktree_str,
            branch: branch_name,
            repo_root: repo_root_str,
        });
    }

    let fallback_branch = format!(
        "{prefix}/{}-{}",
        slug,
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let add_fallback = Command::new("git")
        .args([
            "-C",
            &repo_root_str,
            "worktree",
            "add",
            "-b",
            &fallback_branch,
            &worktree_str,
            "HEAD",
        ])
        .output()
        .await
        .ok()?;

    if add_fallback.status.success() {
        return Some(ProvisionedWorktree {
            path: worktree_str,
            branch: fallback_branch,
            repo_root: repo_root_str,
        });
    }

    None
}

pub async fn remove_worktree(
    data_dir: &Path,
    repo_root: &str,
    worktree_path: &str,
    branch_name: Option<&str>,
) {
    let managed_root = data_dir.join("worktrees");
    let candidate = PathBuf::from(worktree_path);
    if !candidate.starts_with(&managed_root) {
        return;
    }
    let _ = Command::new("git")
        .args([
            "-C",
            repo_root,
            "worktree",
            "remove",
            "--force",
            worktree_path,
        ])
        .output()
        .await;
    if let Some(branch) = branch_name {
        let _ = Command::new("git")
            .args(["-C", repo_root, "branch", "-d", branch])
            .output()
            .await;
    }
}

fn build_branch_slug(project_name: &str, project_id: &str) -> String {
    let name_slug = sanitize_segment(project_name);
    let id_slug = sanitize_segment(project_id);
    let trimmed: String = name_slug.chars().take(32).collect();
    let trimmed = trimmed.trim_matches('-');
    if trimmed.is_empty() {
        id_slug
    } else {
        format!("{trimmed}-{id_slug}")
    }
}

fn sanitize_segment(raw: &str) -> String {
    let mut out = String::new();
    let mut previous_dash = false;
    for character in raw.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            previous_dash = false;
        } else if !previous_dash && !out.is_empty() {
            out.push('-');
            previous_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn provisions_and_removes_git_worktree_cleanly() {
        let base =
            std::env::temp_dir().join(format!("buster-wt-test-{}", uuid::Uuid::new_v4()));
        let repo_dir = base.join("repo");
        let data_dir = base.join("data");
        fs::create_dir_all(&repo_dir).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let repo_str = repo_dir.to_string_lossy().to_string();
        assert!(
            Command::new("git")
                .args(["-C", &repo_str, "init"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        fs::write(repo_dir.join("README.md"), "hello\n").unwrap();
        assert!(
            Command::new("git")
                .args(["-C", &repo_str, "add", "README.md"])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(
            Command::new("git")
                .args([
                    "-C",
                    &repo_str,
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "-m",
                    "init",
                ])
                .output()
                .await
                .unwrap()
                .status
                .success()
        );

        let provisioned = provision_worktree(
            &repo_str,
            &data_dir,
            "demo",
            "project-1",
            "Add sidebar archive",
            "buster",
        )
        .await
        .expect("worktree created");
        assert!(provisioned.branch.starts_with("buster/add-sidebar-archive-project-1"));
        assert!(Path::new(&provisioned.path).join("README.md").exists());

        remove_worktree(
            &data_dir,
            &provisioned.repo_root,
            &provisioned.path,
            Some(&provisioned.branch),
        )
        .await;
        assert!(!Path::new(&provisioned.path).exists());
    }
}
