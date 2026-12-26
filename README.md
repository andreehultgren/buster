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

All personal and provider settings live outside the repo in `~/.buster/config.toml` (auto-created on first run). Provider sections can be written under `[wif.*]` or `[providers.*]`.

#### Supported authentication methods

- **API keys** — direct (`api_key`), custom env var (`api_key_env`), secret-manager command (`api_key_command`, e.g. `security find-generic-password ...` or `op read ...`), or standard env vars (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `OPENAI_COMPATIBLE_API_KEY`), with optional custom header (`api_key_header`, e.g. `api-key` for Azure OpenAI).
- **Bearer / OAuth tokens** — `bearer_token`, `bearer_token_env`, `bearer_token_command`, or `ANTHROPIC_AUTH_TOKEN` / `OPENAI_AUTH_TOKEN` / `GEMINI_AUTH_TOKEN`.
- **Workload Identity Federation (WIF)** — GCP ID token (`gcloud` impersonation or GCE metadata) exchanged for Anthropic 1P or OpenAI OAuth tokens.
- **Google Cloud Vertex AI** — GCP ADC (`gcloud auth application-default login` or GCE metadata), service account impersonation (`google_service_account`), direct/command access tokens (`access_token*` / `GOOGLE_OAUTH_ACCESS_TOKEN`), or Vertex AI Express Mode API keys.
- **Gemini AI Studio (`gemini_api`)** — Google AI Studio `v1beta` API via `x-goog-api-key` or bearer token.
- **OpenAI-compatible endpoints (`openai_compatible`)** — OpenRouter, Ollama, LM Studio, vLLM, Groq, LiteLLM, Azure Chat Completions, etc., with optional auth (no auth needed for local servers), `extra_headers`, and per-model `base_url` / credential overrides.
- **Explicit mode pinning** — optional `auth_mode` (`"auto"`, `"wif"`, `"api_key"`, `"bearer"`, `"adc"`, `"none"`) at the provider or `[[models]]` level.

```toml
port = 7842
allowed_tailscale_logins = ["you@example.com"]
branch_prefix = "yourname"

# Anthropic (auto-detects WIF if configured, else ANTHROPIC_API_KEY / ANTHROPIC_AUTH_TOKEN)
[wif.anthropic]
base_url = "https://api.anthropic.com"
# api_key_env = "ANTHROPIC_API_KEY"
# api_key_command = "op read op://Private/Anthropic/api_key"
# bearer_token_env = "ANTHROPIC_AUTH_TOKEN"
# Or WIF:
# google_service_account = "sa@project.iam.gserviceaccount.com"
# federation_rule_id = "fdrl_..."
# organization_id = "org_..."
# workspace_id = "wrkspc_..."

# OpenAI Responses API (auto-detects WIF if configured, else OPENAI_API_KEY / OPENAI_AUTH_TOKEN)
[wif.openai]
base_url = "https://api.openai.com/v1"
# api_key_env = "OPENAI_API_KEY"
# organization = "org_..."
# project = "proj_..."

# Vertex AI (GCP ADC, metadata, SA impersonation, access token, or Express Mode API key)
[wif.vertex_anthropic]
project = ""
location = "global"

[wif.vertex_gemini]
project = ""
location = "global"

# Gemini AI Studio (GEMINI_API_KEY / GOOGLE_API_KEY)
[wif.gemini_api]
base_url = "https://generativelanguage.googleapis.com"

# OpenAI-compatible (OpenRouter, Ollama, LM Studio, vLLM, Groq, LiteLLM, Azure)
[wif.openai_compatible]
base_url = "http://127.0.0.1:11434/v1"

[integrations]
brain_mcp_url = ""
brain_keychain_account = ""

[[models]]
id = "claude-sonnet-4-6"
name = "Claude Sonnet 4.6"
provider = "anthropic"
model = "claude-sonnet-4-6"

[[models]]
id = "gpt-5-4"
name = "GPT-5.4"
provider = "openai"
model = "gpt-5.4"

[[models]]
id = "gemini-2-5-pro"
name = "Gemini 2.5 Pro"
provider = "gemini_api"
model = "gemini-2.5-pro"

[[models]]
id = "local-llama"
name = "Llama 3.3 (Ollama)"
provider = "openai_compatible"
model = "llama3.3"
auth_mode = "none"
base_url = "http://127.0.0.1:11434/v1"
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
