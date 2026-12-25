use anyhow::Result;

use buster::config::buster_data_dir;
use buster::daemon::{DaemonRuntime, bind_listeners, serve_listeners};

#[tokio::main]
async fn main() -> Result<()> {
    let mut port_override = None;
    let mut extra_logins = Vec::new();
    let mut status_only = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                if let Some(raw_port) = args.next() {
                    port_override = Some(raw_port.parse::<u16>()?);
                }
            }
            "--allow-login" => {
                if let Some(login) = args.next() {
                    extra_logins.push(login);
                }
            }
            "--status" => {
                status_only = true;
            }
            "--help" | "-h" => {
                println!(
                    "busterd — Tailscale-only local daemon for Buster\n\n\
                     USAGE:\n  busterd [--port PORT] [--allow-login LOGIN] [--status]\n\n\
                     OPTIONS:\n  --port PORT           Listen port (default 7842)\n  \
                     --allow-login LOGIN   Additional allowed Tailscale account login (repeatable)\n  \
                     --status              Print Tailscale binding/auth status and exit"
                );
                return Ok(());
            }
            other => {
                anyhow::bail!("unknown argument: {other}");
            }
        }
    }

    let data_dir = buster_data_dir()?;
    let runtime = DaemonRuntime::from_data_dir(data_dir, port_override, extra_logins)?;

    if status_only {
        let status = runtime.tailscale_status.read().await.clone();
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }

    let listeners = bind_listeners(&runtime).await?;
    let status = runtime.tailscale_status.read().await.clone();

    println!("busterd listening on: {}", status.bound_addresses.join(", "));
    println!(
        "Tailscale state: {} (IPv4: {}, DNS: {})",
        status.backend_state,
        status.tailscale_ipv4.as_deref().unwrap_or("none"),
        status.dns_name.as_deref().unwrap_or("none"),
    );
    println!(
        "Allowed Tailscale logins: {}",
        if status.allowed_logins.is_empty() {
            "(none — local token only until Tailscale login detected)".to_string()
        } else {
            status.allowed_logins.join(", ")
        }
    );
    if let Some(serve_cmd) = status.serve_command.as_deref() {
        println!("iOS HTTPS setup: {serve_cmd}");
    }

    serve_listeners(runtime, listeners).await
}
