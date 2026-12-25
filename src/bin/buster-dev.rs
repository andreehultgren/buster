use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReloadScope {
    None,
    AppOnly,
    DaemonAndApp,
}

struct ManagedProcesses {
    daemon: Option<Child>,
    app: Option<Child>,
    port: u16,
}

impl ManagedProcesses {
    fn new(port: u16) -> Self {
        Self {
            daemon: None,
            app: None,
            port,
        }
    }

    fn stop_app(&mut self) {
        if let Some(mut child) = self.app.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop_daemon(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop_all(&mut self) {
        self.stop_app();
        self.stop_daemon();
    }

    fn start_daemon(&mut self, bin_dir: &Path) -> Result<()> {
        self.stop_daemon();
        let daemon_bin = bin_dir.join("busterd");
        let child = Command::new(&daemon_bin)
            .args(["--port", &self.port.to_string()])
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("failed spawning {}", daemon_bin.display()))?;
        self.daemon = Some(child);
        std::thread::sleep(Duration::from_millis(250));
        Ok(())
    }

    fn start_app(&mut self, bin_dir: &Path) -> Result<()> {
        self.stop_app();
        let app_bin = bin_dir.join("buster");
        let child = Command::new(&app_bin)
            .env("BUSTER_DAEMON_PORT", self.port.to_string())
            .env("BUSTER_DAEMON_MANAGED", "1")
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("failed spawning {}", app_bin.display()))?;
        self.app = Some(child);
        Ok(())
    }
}

impl Drop for ManagedProcesses {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn main() -> Result<()> {
    let mut port = buster::config::DEFAULT_DAEMON_PORT;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                if let Some(raw_port) = args.next() {
                    port = raw_port.parse::<u16>()?;
                }
            }
            "--help" | "-h" => {
                println!(
                    "buster-dev — auto-reloading dev runner for busterd + buster\n\n\
                     USAGE:\n  cargo run --bin buster-dev -- [--port PORT]"
                );
                return Ok(());
            }
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }

    let project_root = std::env::current_dir()?;
    let bin_dir = project_root.join("target").join("debug");

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_signal = shutdown.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::spawn(move || {
        let _ = runtime.block_on(tokio::signal::ctrl_c());
        shutdown_signal.store(true, Ordering::SeqCst);
    });

    let mut processes = ManagedProcesses::new(port);
    let mut last_snapshot = snapshot_sources(&project_root)?;

    println!("[buster-dev] Initial build...");
    if build_binaries(&project_root, ReloadScope::DaemonAndApp)? {
        processes.start_daemon(&bin_dir)?;
        processes.start_app(&bin_dir)?;
        println!("[buster-dev] Watching src/ and Cargo.toml for changes (Ctrl-C to stop)");
    } else {
        println!("[buster-dev] Initial build failed; waiting for next save...");
    }

    while !shutdown.load(Ordering::SeqCst) {
        std::thread::sleep(POLL_INTERVAL);
        let current_snapshot = snapshot_sources(&project_root)?;
        let scope = detect_reload_scope(&last_snapshot, &current_snapshot);
        if scope == ReloadScope::None {
            continue;
        }

        std::thread::sleep(DEBOUNCE_WINDOW);
        let settled_snapshot = snapshot_sources(&project_root)?;
        let final_scope = detect_reload_scope(&last_snapshot, &settled_snapshot);
        last_snapshot = settled_snapshot;

        match final_scope {
            ReloadScope::None => continue,
            ReloadScope::AppOnly => println!("[buster-dev] UI change detected — rebuilding buster..."),
            ReloadScope::DaemonAndApp => {
                println!("[buster-dev] Core/daemon change detected — rebuilding busterd + buster...")
            }
        }

        if !build_binaries(&project_root, final_scope)? {
            println!("[buster-dev] Build failed — keeping previous window alive until fixed.");
            continue;
        }

        match final_scope {
            ReloadScope::AppOnly => {
                processes.start_app(&bin_dir)?;
                println!("[buster-dev] Reloaded buster.");
            }
            ReloadScope::DaemonAndApp => {
                processes.start_daemon(&bin_dir)?;
                processes.start_app(&bin_dir)?;
                println!("[buster-dev] Reloaded busterd + buster.");
            }
            ReloadScope::None => {}
        }
    }

    println!("[buster-dev] Stopping buster + busterd...");
    processes.stop_all();
    Ok(())
}

fn build_binaries(project_root: &Path, scope: ReloadScope) -> Result<bool> {
    let mut command = Command::new("cargo");
    command.current_dir(project_root).arg("build");
    match scope {
        ReloadScope::AppOnly => {
            command.args(["--bin", "buster"]);
        }
        ReloadScope::DaemonAndApp | ReloadScope::None => {
            command.args(["--bin", "busterd", "--bin", "buster"]);
        }
    }
    let status = command.status().context("failed running cargo build")?;
    Ok(status.success())
}

fn snapshot_sources(project_root: &Path) -> Result<BTreeMap<PathBuf, SystemTime>> {
    let mut files = BTreeMap::new();
    let cargo_toml = project_root.join("Cargo.toml");
    if let Ok(metadata) = fs::metadata(&cargo_toml)
        && let Ok(modified) = metadata.modified()
    {
        files.insert(PathBuf::from("Cargo.toml"), modified);
    }
    let src_dir = project_root.join("src");
    if src_dir.exists() {
        collect_rust_files(project_root, &src_dir, &mut files)?;
    }
    Ok(files)
}

fn collect_rust_files(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<PathBuf, SystemTime>,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(root, &path, files)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs")
            && let Ok(metadata) = entry.metadata()
            && let Ok(modified) = metadata.modified()
        {
            let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            files.insert(relative, modified);
        }
    }
    Ok(())
}

fn detect_reload_scope(
    previous: &BTreeMap<PathBuf, SystemTime>,
    current: &BTreeMap<PathBuf, SystemTime>,
) -> ReloadScope {
    let mut scope = ReloadScope::None;
    for (path, modified) in current {
        if previous.get(path) != Some(modified) {
            scope = merge_scope(scope, scope_for_path(path));
        }
    }
    for path in previous.keys() {
        if !current.contains_key(path) {
            scope = merge_scope(scope, scope_for_path(path));
        }
    }
    scope
}

fn scope_for_path(relative_path: &Path) -> ReloadScope {
    let normalized = relative_path.to_string_lossy();
    if normalized.ends_with("buster-dev.rs") {
        return ReloadScope::None;
    }
    if normalized.starts_with("src/components/")
        || normalized == "src/theme.rs"
        || normalized == "src/assets.rs"
        || normalized == "src/main.rs"
    {
        return ReloadScope::AppOnly;
    }
    ReloadScope::DaemonAndApp
}

fn merge_scope(left: ReloadScope, right: ReloadScope) -> ReloadScope {
    match (left, right) {
        (ReloadScope::DaemonAndApp, _) | (_, ReloadScope::DaemonAndApp) => {
            ReloadScope::DaemonAndApp
        }
        (ReloadScope::AppOnly, _) | (_, ReloadScope::AppOnly) => ReloadScope::AppOnly,
        (ReloadScope::None, ReloadScope::None) => ReloadScope::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_ui_vs_daemon_changes() {
        assert_eq!(
            scope_for_path(Path::new("src/components/sidebar.rs")),
            ReloadScope::AppOnly
        );
        assert_eq!(
            scope_for_path(Path::new("src/theme.rs")),
            ReloadScope::AppOnly
        );
        assert_eq!(
            scope_for_path(Path::new("src/tailscale.rs")),
            ReloadScope::DaemonAndApp
        );
        assert_eq!(
            scope_for_path(Path::new("Cargo.toml")),
            ReloadScope::DaemonAndApp
        );
        assert_eq!(
            scope_for_path(Path::new("src/bin/buster-dev.rs")),
            ReloadScope::None
        );
    }
}
