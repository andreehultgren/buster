# Buster

A native macOS coding-agent orchestrator built in Rust (`gpui`), paired with a Tailscale-authenticated daemon (`busterd`) and a native SwiftUI iOS remote app (`apps/ios`).

## Architecture

- **`buster`** (`src/main.rs`) — Native macOS desktop UI (dark mode, Markdown, collapsible tool/thinking logs, interactive blocker popups, Quick Switcher, GitHub PRs, local Tickets, Brain MCP, Settings & Subagent Roster).
- **`busterd`** (`src/bin/busterd.rs`) — HTTP + WebSocket daemon binding `127.0.0.1:7842` and the local Tailscale IPv4, authenticated via local token or `tailscale whois` allowlist.
- **`buster-dev`** (`src/bin/buster-dev.rs`) — Auto-reloading dev runner watching `src/` and `Cargo.toml`.
- **`apps/ios`** — Native SwiftUI iOS remote (`BusterApp` + `BusterKit`) with automatic Tailscale/Bonjour discovery, plus an embedded OTA install page and mobile PWA served by `busterd`.

## 6-Phase Deterministic Harness

Every project runs inside its own git worktree and moves through six harness-enforced phases:

```mermaid
flowchart TD
    Start([New Project / Task]) --> Scope["1. Scoping<br/>Mandatory brain_recall + read repo"]
    Scope -->|Questions or decisions| ScopePopup[/"Blocker Popup<br/>(per-question inputs & options)"/]
    ScopePopup -->|User submits| Scope
    Scope -->|project_finalize_scope<br/>loads AGENTS.md & tickets| Exec["2. Executing (Orchestrator)<br/>bash/edit/write blocked on main agent"]

    Exec -->|Parallel dispatch<br/>required Settings template| Workers["Worker Subagents<br/>(shared git worktree + safeguards)"]
    Workers -->|Worker evidence recorded| Exec
    Exec -->|Genuine blocker<br/>fresh brain_recall gate first| ExecPopup[/"Blocker Popup<br/>(sidebar Blocked badge)"/]
    ExecPopup -->|User resolves| Exec
    Exec -->|project_start_review<br/>all tickets done + checks pass| Review["3. Reviewing (Dragonfly Fan-Out)<br/>Correctness · Simplify · Deploy · Comments · Dedup · Tests"]

    Review -->|Blocking findings or failed checks<br/>up to 3 autonomous cycles| AutoFix["Auto-Fix Subagent<br/>(Implementer + re-verify)"]
    AutoFix --> Review
    Review -->|0 blocking + checks pass| ReviewPopup[/"User Sign-Off Popup<br/>(Approve PR stack / Done locally / Request changes)"/]

    ReviewPopup -->|Request changes| Exec
    ReviewPopup -->|Done locally| Done([6. Completed])
    ReviewPopup -->|Approve & prepare PR stack| Stack["4. Stacking<br/>Atomic branches + per-commit tests & rules"]

    Stack -->|All commits verified| PubPopup[/"Publish Confirmation Popup<br/>(Publish draft PRs / Keep local)"/]
    PubPopup -->|Keep local branches| Done
    PubPopup -->|Approved| Publish["5. Publishing<br/>github_publish_stack (--force-with-lease + Draft PRs)"]
    Publish --> Done
```

1. **Scoping** — Requires Brain recall (`brain_recall`), ingests `AGENTS.md` / `CLAUDE.md` rules, and surfaces questions via structured blocker popups instead of plain text.
2. **Executing** — Main chat acts strictly as an orchestrator (`bash`/`edit`/`write` are blocked); assigns tickets to configured worker subagents in parallel and enforces worker evidence before marking tickets `done`.
3. **Reviewing** — Runs a parallel Dragonfly-style fan-out review (`correctness`, `simplification`, `deploy-edge`, `comments`, `dedup`, `tests`) with per-specialist model routing, confidence filtering, up to 3 autonomous fix-and-verify cycles, and user sign-off.
4. **Stacking** — Splits changes into atomic PR branches, checks safeguards, and runs all verification commands on every commit in the stack.
5. **Publishing** — Requires explicit user confirmation before pushing branches (`--force-with-lease`) and opening linked draft PRs via `gh`.
6. **Completed** — Records verified branches and PR URLs.

Remote writes (`git push`, `gh pr create/merge/comment`, etc.) are hard-blocked in shell tools across all earlier phases.

## Quickstart

### Prerequisites

- macOS with Rust toolchain (`rust-toolchain.toml`)
- Optional: [Tailscale](https://tailscale.com) for remote iOS control, `gh` CLI for GitHub views/publishing, Xcode for native iOS builds

### Run locally (with hot reload)

```bash
cargo run --bin buster-dev
```

Or run the daemon and desktop app separately:

```bash
cargo run --bin busterd
cargo run --bin buster
```

### Configuration (`~/.buster/config.toml`)

All personal/provider settings live outside the repo in `~/.buster/config.toml` (auto-created on first run):

```toml
port = 7842
allowed_tailscale_logins = ["you@example.com"]
branch_prefix = "yourname"

[wif.anthropic]
google_service_account = ""
federation_rule_id = ""
organization_id = ""
workspace_id = ""
base_url = "https://api.anthropic.com"

[wif.vertex_anthropic]
project = ""
location = "global"

[wif.openai]
google_service_account = ""
identity_provider_id = ""
service_account_id = ""
audience = "https://api.openai.com/v1"
base_url = "https://api.openai.com/v1"

[wif.vertex_gemini]
project = ""
location = "global"

[integrations]
brain_mcp_url = ""
brain_keychain_account = ""

[[models]]
id = "claude-sonnet-4-6"
name = "Claude Sonnet 4.6"
provider = "anthropic"
model = "claude-sonnet-4-6"
```

## Remote Control & Native iOS App

1. Expose `busterd` over private Tailscale HTTPS (tailnet-only):
   ```bash
   tailscale serve --bg http://127.0.0.1:7842
   ```
2. Open `https://<your-mac>.ts.net/` on your iPhone for the mobile PWA, or build & host the native signed `.ipa`:
   ```bash
   # Optional: store your Apple Team ID outside git in ~/.buster/ios/local.env
   # DEVELOPMENT_TEAM=YOUR_TEAM_ID
   bash apps/ios/scripts/build-ota.sh <YOUR_TEAM_ID>
   ```
   Then open `https://<your-mac>.ts.net/install` in Safari on your iPhone and tap **Install Native App**.

## Shortcuts

- `Cmd+K` — Quick Switcher
- `Cmd+N` — New Project
- `Cmd+.` — Stop active run
- `Cmd+,` — Settings & Subagent Roster
- `Cmd+L` — Focus composer
- `Cmd+1..4` — Chat / GitHub / Tickets / Brain
- `Cmd+B` / `Cmd+Shift+B` — Toggle sidebar / inspector
- Standard macOS text editing (`Opt+Left/Right`, `Cmd+Left/Right`, `Cmd+Backspace`, `Opt+Backspace`, `Cmd+Z` / `Cmd+Shift+Z`)

## Testing

```bash
cargo clippy --all-targets -- -D warnings
cargo test
cd apps/ios/BusterKit && swift build
```
