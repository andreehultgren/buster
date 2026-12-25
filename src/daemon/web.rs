use std::fs;
use std::path::Path;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

pub fn manifest_response() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/manifest+json; charset=utf-8")],
        MANIFEST_JSON,
    )
        .into_response()
}

pub fn icon_svg_response() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        ICON_SVG,
    )
        .into_response()
}

pub fn index_html_response() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        INDEX_HTML,
    )
        .into_response()
}

pub fn ota_install_page_response(data_dir: &Path, base_https_url: &str) -> Response {
    let ipa_ready = ota_ipa_path(data_dir).is_file();
    let manifest_url = format!("{base_https_url}/install/manifest.plist");
    let itms_url = format!("itms-services://?action=download-manifest&url={manifest_url}");
    let body = if ipa_ready {
        format!(
            r##"<!doctype html><html><head><meta charset="utf-8"/><meta name="viewport" content="width=device-width,initial-scale=1"/><title>Install Buster iOS</title><style>body{{margin:0;background:#141414;color:#f0f0f0;font-family:-apple-system,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;min-height:100dvh;padding:24px;}}.card{{background:#1e1e1e;border:1px solid #2f2f2f;border-radius:16px;padding:24px;max-width:360px;width:100%;text-align:center;}}a.btn{{display:block;margin-top:16px;background:#f0f0f0;color:#141414;text-decoration:none;font-weight:600;padding:13px 16px;border-radius:12px;font-size:15px;}}p{{color:#9a9a9a;font-size:13px;line-height:1.5;}}</style></head><body><div class="card"><h2 style="margin:0 0 8px">Buster for iOS</h2><p>Native SwiftUI app signed for your device over Tailscale HTTPS.</p><a class="btn" href="{itms_url}">Install Native App</a></div></body></html>"##
        )
    } else {
        r##"<!doctype html><html><head><meta charset="utf-8"/><meta name="viewport" content="width=device-width,initial-scale=1"/><title>Install Buster iOS</title><style>body{margin:0;background:#141414;color:#f0f0f0;font-family:-apple-system,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;min-height:100dvh;padding:24px;}.card{background:#1e1e1e;border:1px solid #2f2f2f;border-radius:16px;padding:24px;max-width:420px;width:100%;}code{background:#141414;padding:2px 6px;border-radius:6px;font-size:12px;}p{color:#9a9a9a;font-size:13px;line-height:1.5;}</style></head><body><div class="card"><h2 style="margin:0 0 8px">Signed .ipa not built yet</h2><p>Sign in to Xcode with your Apple Developer account on your Mac, then run:</p><p><code>bash apps/ios/scripts/build-ota.sh &lt;TEAM_ID&gt;</code></p><p>Refresh this page to tap <strong>Install Native App</strong>.</p></div></body></html>"##.to_string()
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}

pub fn ota_manifest_response(base_https_url: &str) -> Response {
    let ipa_url = format!("{base_https_url}/install/Buster.ipa");
    let plist = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>items</key>
  <array>
    <dict>
      <key>assets</key>
      <array>
        <dict>
          <key>kind</key>
          <string>software-package</string>
          <key>url</key>
          <string>{ipa_url}</string>
        </dict>
      </array>
      <key>metadata</key>
      <dict>
        <key>bundle-identifier</key>
        <string>dev.buster.ios</string>
        <key>bundle-version</key>
        <string>0.1.0</string>
        <key>kind</key>
        <string>software</string>
        <key>title</key>
        <string>Buster</string>
      </dict>
    </dict>
  </array>
</dict>
</plist>"##
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        plist,
    )
        .into_response()
}

pub fn ota_ipa_response(data_dir: &Path) -> Response {
    let path = ota_ipa_path(data_dir);
    match fs::read(&path) {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"Buster.ipa\""),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "Signed Buster.ipa not found. Run apps/ios/scripts/build-ota.sh <TEAM_ID> first.",
        )
            .into_response(),
    }
}

fn ota_ipa_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("ios").join("Buster.ipa")
}
const MANIFEST_JSON: &str = r##"{
  "name": "Buster",
  "short_name": "Buster",
  "start_url": "/",
  "display": "standalone",
  "background_color": "#141414",
  "theme_color": "#141414",
  "icons": [
    { "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any maskable" }
  ]
}"##;

const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">
  <rect width="512" height="512" rx="112" fill="#141414"/>
  <circle cx="256" cy="256" r="142" fill="none" stroke="#ececec" stroke-width="26"/>
</svg>"##;

const INDEX_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,viewport-fit=cover"/>
<meta name="apple-mobile-web-app-capable" content="yes"/>
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent"/>
<meta name="apple-mobile-web-app-title" content="Buster"/>
<meta name="theme-color" content="#141414"/>
<link rel="manifest" href="/manifest.webmanifest"/>
<link rel="icon" href="/icon.svg" type="image/svg+xml"/>
<link rel="apple-touch-icon" href="/icon.svg"/>
<title>Buster</title>
<style>
:root{
  --bg:#141414;--card:#1e1e1e;--card2:#262626;--border:#2f2f2f;
  --text:#f0f0f0;--muted:#9a9a9a;--subtle:#6e6e6e;
  --red:#d45b5b;--red-bg:rgba(212,91,91,.16);
  --amber:#e0a458;--amber-bg:rgba(224,164,88,.16);
  --green:#5fa876;--green-bg:rgba(95,168,118,.16);
  --blue:#6fa8dc;
}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;}
html,body{margin:0;padding:0;height:100%;background:var(--bg);color:var(--text);font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;overflow:hidden;}
#app{display:flex;flex-direction:column;height:100dvh;padding-top:env(safe-area-inset-top);}
header{display:flex;align-items:center;justify-content:space-between;padding:12px 16px;border-bottom:1px solid var(--border);flex:none;gap:10px;}
header h1{margin:0;font-size:17px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}
.row{display:flex;align-items:center;gap:8px;}
.col{display:flex;flex-direction:column;gap:8px;}
.dot{width:8px;height:8px;border-radius:999px;flex:none;}
.dot.live{background:var(--green);}.dot.warn{background:var(--amber);}.dot.err{background:var(--red);}
main{flex:1;min-height:0;overflow-y:auto;-webkit-overflow-scrolling:touch;padding:14px 16px 24px;}
nav{display:flex;border-top:1px solid var(--border);background:#181818;padding-bottom:env(safe-area-inset-bottom);flex:none;}
nav button{flex:1;background:none;border:0;color:var(--muted);padding:10px 4px;font-size:11px;display:flex;flex-direction:column;align-items:center;gap:3px;position:relative;}
nav button.active{color:var(--text);font-weight:600;}
.tab-badge{position:absolute;top:6px;right:calc(50% - 20px);background:var(--red);color:#141414;font-size:10px;font-weight:700;padding:1px 5px;border-radius:999px;}
.section-title{font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--subtle);margin:14px 0 8px;}
.card{background:var(--card);border:1px solid var(--border);border-radius:12px;padding:12px;margin-bottom:8px;}
.card.clickable{cursor:pointer;}
.card.clickable:active{background:var(--card2);}
.pill{font-size:11px;font-weight:600;padding:2px 7px;border-radius:999px;display:inline-flex;align-items:center;gap:5px;white-space:nowrap;}
.pill.red{background:var(--red-bg);color:#f48c8c;}
.pill.amber{background:var(--amber-bg);color:var(--amber);}
.pill.green{background:var(--green-bg);color:#7fd49a;}
.pill.neutral{background:var(--card2);color:var(--muted);}
.muted{color:var(--muted);font-size:13px;}
.subtle{color:var(--subtle);font-size:12px;}
.btn{background:var(--card2);color:var(--text);border:1px solid var(--border);border-radius:9px;padding:8px 12px;font-size:13px;font-weight:500;}
.btn.primary{background:#f0f0f0;color:#141414;border-color:#f0f0f0;font-weight:600;}
.btn.danger{background:var(--red);color:#141414;border-color:var(--red);font-weight:600;}
.btn.sm{padding:5px 9px;font-size:12px;border-radius:7px;}
.icon-btn{background:none;border:0;color:var(--text);font-size:15px;padding:4px 8px;border-radius:8px;}
.msg{margin-bottom:14px;}
.msg.user{display:flex;justify-content:flex-end;}
.msg.user .bubble{background:#2a2a2a;border-radius:16px;padding:9px 13px;max-width:85%;font-size:14px;line-height:1.45;white-space:pre-wrap;}
.msg.assistant .body{font-size:14px;line-height:1.5;white-space:pre-wrap;word-break:break-word;}
details{background:var(--card);border:1px solid var(--border);border-radius:9px;padding:7px 10px;margin-bottom:8px;font-size:12px;}
summary{cursor:pointer;color:var(--muted);font-weight:500;}
pre{white-space:pre-wrap;word-break:break-word;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:11px;color:var(--muted);margin:6px 0 0;max-height:220px;overflow:auto;}
.composer{display:flex;align-items:flex-end;gap:8px;padding:10px 12px calc(10px + env(safe-area-inset-bottom));border-top:1px solid var(--border);background:#181818;flex:none;}
.composer textarea,input,select{background:var(--card);color:var(--text);border:1px solid var(--border);border-radius:10px;padding:9px 11px;font-size:14px;font-family:inherit;outline:none;width:100%;}
.composer textarea{resize:none;max-height:120px;line-height:1.35;}
.send-btn{width:36px;height:36px;border-radius:999px;border:0;background:#f0f0f0;color:#141414;font-size:16px;font-weight:700;flex:none;display:flex;align-items:center;justify-content:center;}
.send-btn.stop{background:var(--red);color:#141414;}
.chips{display:flex;gap:6px;overflow-x:auto;padding-bottom:4px;margin-bottom:10px;}
.chip{background:var(--card);border:1px solid var(--border);color:var(--text);border-radius:999px;padding:5px 10px;font-size:12px;display:inline-flex;align-items:center;gap:6px;white-space:nowrap;flex:none;}
.modal-bg{position:fixed;inset:0;background:rgba(0,0,0,.68);display:flex;align-items:flex-end;justify-content:center;z-index:50;padding:12px;}
.modal{background:var(--card);border:1px solid var(--border);border-radius:16px;width:100%;max-width:560px;max-height:84dvh;display:flex;flex-direction:column;overflow:hidden;}
.modal-head{display:flex;align-items:center;justify-content:space-between;padding:14px 16px;border-bottom:1px solid var(--border);gap:8px;}
.modal-body{padding:14px 16px;overflow-y:auto;display:flex;flex-direction:column;gap:12px;}
.modal-foot{padding:12px 16px;border-top:1px solid var(--border);display:flex;gap:8px;}
.opt-pill{background:var(--card2);color:var(--text);border:1px solid var(--border);border-radius:999px;padding:6px 10px;font-size:12px;}
.opt-pill.sel{background:#f0f0f0;color:#141414;border-color:#f0f0f0;font-weight:600;}
.banner-red{background:var(--red-bg);border:1px solid rgba(212,91,91,.45);border-radius:10px;padding:10px 12px;display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:10px;}
</style>
</head>
<body>
<div id="app"></div>
<script>
const state = {
  tab: 'projects',
  snapshot: null,
  live: false,
  activeProjectId: null,
  activeSubagentId: null,
  creatingRepoId: null,
  draft: '',
  tickets: null,
  prs: null,
  brain: null,
  brainNote: null,
  review: null,
  reviewing: false,
  blockerOpen: false,
  dismissedBlockers: new Set(),
  blockerAnswers: ['', '', ''],
  blockerReply: '',
  lastBlockerId: null,
  toast: null,
};

async function api(method, path, body) {
  const opts = { method, headers: { 'Accept': 'application/json' } };
  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  const res = await fetch(path, opts);
  if (!res.ok) {
    let msg = res.statusText;
    try { const j = await res.json(); if (j.error) msg = j.error; } catch {}
    throw new Error(msg);
  }
  return res.json();
}

function showToast(msg) {
  state.toast = msg;
  render();
  setTimeout(() => { if (state.toast === msg) { state.toast = null; render(); } }, 3000);
}

function connectWs() {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const ws = new WebSocket(`${proto}//${location.host}/api/v1/events`);
  ws.onopen = () => { state.live = true; render(); };
  ws.onmessage = (ev) => {
    try {
      const msg = JSON.parse(ev.data);
      if (msg.payload) {
        applySnapshot(msg.payload);
      }
    } catch {}
  };
  ws.onclose = () => {
    state.live = false;
    render();
    setTimeout(connectWs, 2500);
  };
}

function applySnapshot(snap) {
  state.snapshot = snap;
  const proj = currentProject();
  if (proj && !state.activeSubagentId && proj.blocker) {
    if (proj.blocker.id !== state.lastBlockerId) {
      state.lastBlockerId = proj.blocker.id;
      state.blockerAnswers = ['', '', ''];
      state.blockerReply = '';
      if (!state.dismissedBlockers.has(proj.blocker.id)) {
        state.blockerOpen = true;
      }
    }
  } else if (!proj || !proj.blocker) {
    state.blockerOpen = false;
  }
  render();
}

async function bootstrap() {
  try {
    const snap = await api('GET', '/api/v1/state');
    applySnapshot(snap);
  } catch (e) {
    showToast(e.message);
  }
  connectWs();
}

function wsState() { return state.snapshot?.workspace; }
function projects() { return wsState()?.projects || []; }
function currentProject() { return projects().find(p => p.id === state.activeProjectId) || null; }
function currentSubagent() {
  const p = currentProject();
  if (!p || !state.activeSubagentId) return null;
  return (p.subagents || []).find(s => s.id === state.activeSubagentId) || null;
}
function phaseStep(phase) {
  const map = { scoping: 1, executing: 2, reviewing: 3, stacking: 4, publishing: 5, completed: 6 };
  return map[phase] || 2;
}
function modelName(id) {
  if (!id) return 'Active model';
  return (state.snapshot?.models || []).find(m => m.id === id)?.name || id;
}
function esc(s) {
  return String(s ?? '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}

async function loadTab(tab) {
  state.tab = tab;
  state.activeProjectId = null;
  state.activeSubagentId = null;
  state.creatingRepoId = null;
  state.brainNote = null;
  render();
  try {
    if (tab === 'tickets') { state.tickets = await api('GET', '/api/v1/views/tickets'); render(); }
    if (tab === 'prs') { state.prs = await api('GET', '/api/v1/views/github'); render(); }
    if (tab === 'brain') { state.brain = await api('GET', '/api/v1/views/brain'); render(); }
  } catch (e) { showToast(e.message); }
}

function openProject(id) {
  state.tab = 'projects';
  state.activeProjectId = id;
  state.activeSubagentId = null;
  state.creatingRepoId = null;
  const p = currentProject();
  if (p?.blocker && !state.dismissedBlockers.has(p.blocker.id)) {
    state.lastBlockerId = p.blocker.id;
    state.blockerOpen = true;
  }
  render();
  scrollChatBottom();
}

function openSubagent(subId) {
  state.activeSubagentId = subId;
  state.blockerOpen = false;
  render();
  scrollChatBottom();
}

function scrollChatBottom() {
  setTimeout(() => {
    const el = document.querySelector('main');
    if (el) el.scrollTop = el.scrollHeight;
  }, 30);
}

async function sendPrompt() {
  const text = state.draft.trim();
  if (!text) return;
  state.draft = '';
  const payload = { prompt: text };
  if (state.creatingRepoId) payload.repo_id = state.creatingRepoId;
  if (state.activeProjectId) payload.project_id = state.activeProjectId;
  if (state.activeSubagentId) payload.subagent_id = state.activeSubagentId;
  render();
  try {
    const res = await api('POST', '/api/v1/prompts', payload);
    state.activeProjectId = res.project_id;
    state.creatingRepoId = null;
    applySnapshot(res.snapshot);
    scrollChatBottom();
  } catch (e) { showToast(e.message); }
}

async function cancelTurn() {
  if (!state.activeProjectId) return;
  try {
    const snap = await api('POST', `/api/v1/projects/${encodeURIComponent(state.activeProjectId)}/cancel`);
    applySnapshot(snap);
  } catch (e) { showToast(e.message); }
}

async function submitBlocker() {
  const p = currentProject();
  if (!p?.blocker) return;
  const lines = [];
  (p.blocker.questions || []).slice(0, 3).forEach((q, idx) => {
    const ans = (state.blockerAnswers[idx] || '').trim();
    if (ans) lines.push(`${idx + 1}. ${q.prompt} -> ${ans}`);
  });
  if (state.blockerReply.trim()) lines.push(state.blockerReply.trim());
  const resolution = lines.join('\n').trim();
  if (!resolution) return;
  state.blockerOpen = false;
  try {
    const snap = await api('POST', `/api/v1/projects/${encodeURIComponent(p.id)}/blocker/resolve`, { resolution });
    applySnapshot(snap);
  } catch (e) { showToast(e.message); }
}

async function clearBlocker() {
  const p = currentProject();
  if (!p) return;
  state.blockerOpen = false;
  try {
    const snap = await api('DELETE', `/api/v1/projects/${encodeURIComponent(p.id)}/blocker`);
    applySnapshot(snap);
  } catch (e) { showToast(e.message); }
}

async function updateSetting(patch) {
  try {
    const snap = await api('PATCH', '/api/v1/settings', patch);
    applySnapshot(snap);
  } catch (e) { showToast(e.message); }
}

async function runRosterReview() {
  state.reviewing = true;
  render();
  try {
    state.review = await api('POST', '/api/v1/settings/subagents/review');
  } catch (e) { showToast(e.message); }
  state.reviewing = false;
  render();
}

async function applySuggestion(idx) {
  if (!state.review) return;
  const s = state.review.suggestions.splice(idx, 1)[0];
  if (!s) return;
  let list = [...(wsState()?.subagent_templates || [])];
  if ((s.action || '').toLowerCase() === 'remove') {
    list = list.filter(t => t.id !== s.template_id);
  } else {
    const item = {
      id: s.template_id, name: s.name, purpose: s.purpose,
      role_prompt: s.role_prompt || '', default_kind: s.default_kind || 'temporary',
      model_id: s.suggested_model_id || null
    };
    const i = list.findIndex(t => t.id === item.id);
    if (i >= 0) list[i] = item; else list.push(item);
  }
  await updateSetting({ subagent_templates: list });
}

async function cycleTicket(t) {
  const next = t.status === 'todo' ? 'in_progress' : t.status === 'in_progress' ? 'done' : 'todo';
  try {
    state.tickets = await api('PATCH', `/api/v1/views/tickets/${encodeURIComponent(t.id)}`, { status: next });
    render();
  } catch (e) { showToast(e.message); }
}

function renderProjectsList() {
  const repos = wsState()?.repos || [];
  let html = '';
  for (const repo of repos) {
    const items = projects().filter(p => (p.repo_id || 'buster') === repo.id && !p.archived).reverse();
    html += `<div class="row" style="justify-content:space-between;margin:12px 0 8px">
      <span class="section-title" style="margin:0">${esc(repo.name)}</span>
      <button class="btn sm" onclick="state.creatingRepoId='${esc(repo.id)}';state.activeProjectId=null;render()">+ New</button>
    </div>`;
    if (!items.length) html += `<div class="subtle" style="margin-bottom:10px">No projects</div>`;
    for (const p of items) {
      const runningSubs = (p.subagents || []).filter(s => s.status === 'running').length;
      const streaming = (p.messages || []).slice(-1)[0]?.streaming;
      const badge = p.blocker
        ? `<span class="pill red">Blocked</span>`
        : (runningSubs > 0 ? `<span class="pill amber">${runningSubs} working</span>`
          : (streaming ? `<span class="pill amber">Working</span>` : ''));
      const preview = p.blocker ? p.blocker.title : ((p.messages || []).filter(m => m.body).slice(-1)[0]?.body || '');
      html += `<div class="card clickable" onclick="openProject('${esc(p.id)}')">
        <div class="row" style="justify-content:space-between;margin-bottom:4px">
          <strong style="font-size:14px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(p.name)}</strong>
          ${badge}
        </div>
        ${preview ? `<div class="muted" style="overflow:hidden;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;margin-bottom:4px">${esc(preview)}</div>` : ''}
        <div class="subtle">Step ${phaseStep(p.phase)}/6 · ${esc(p.phase || 'executing')}${(p.subagents||[]).length ? ` · ${p.subagents.length} subagents` : ''}</div>
      </div>`;
    }
  }
  return html;
}

function renderChat() {
  const p = currentProject();
  const sub = currentSubagent();
  const msgs = sub ? (sub.messages || []) : (p ? (p.messages || []) : []);
  const runningSubs = p ? (p.subagents || []).filter(s => s.status === 'running') : [];
  let html = '';
  if (p && !sub) {
    html += `<div class="row" style="justify-content:space-between;margin-bottom:10px;flex-wrap:wrap">
      <div class="row">
        <span class="pill neutral">Step ${phaseStep(p.phase)}/6 · ${esc(p.phase || 'executing')}</span>
        ${runningSubs.length ? `<span class="pill amber">Waiting on ${runningSubs.length} subagent${runningSubs.length>1?'s':''}</span>`
          : (msgs.slice(-1)[0]?.streaming ? `<span class="pill amber">Working…</span>` : '')}
      </div>
    </div>`;
    if (p.blocker) {
      html += `<div class="banner-red">
        <div style="min-width:0;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:13px;color:#f48c8c;font-weight:600">Blocked: ${esc(p.blocker.title)}</div>
        <button class="btn danger sm" onclick="state.blockerOpen=true;render()">Resolve</button>
        <button class="icon-btn" style="color:#f48c8c" onclick="clearBlocker()">×</button>
      </div>`;
    }
    if ((p.subagents || []).length) {
      html += `<div class="chips">` + p.subagents.map(s => {
        const cls = s.status === 'running' ? 'warn' : s.status === 'completed' ? 'live' : s.status === 'failed' ? 'err' : '';
        return `<button class="chip" onclick="openSubagent('${esc(s.id)}')"><span class="dot ${cls}" style="${!cls?'background:#666':''}"></span>${esc(s.name)}</button>`;
      }).join('') + `</div>`;
    }
  }
  if (!msgs.length) {
    html += `<div class="subtle" style="text-align:center;margin-top:48px">Send a message to start.</div>`;
  }
  for (const m of msgs) {
    if (m.role === 'user') {
      html += `<div class="msg user"><div class="bubble">${esc(m.body)}</div></div>`;
    } else {
      const tools = m.tool_calls || [];
      const anyErr = tools.some(t => t.is_error);
      const activeTool = tools.find(t => !t.completed);
      html += `<div class="msg assistant">`;
      if (m.thinking && m.thinking.trim()) {
        html += `<details><summary>Thought process</summary><pre>${esc(m.thinking)}</pre></details>`;
      }
      if (tools.length) {
        const tDot = activeTool ? 'warn' : anyErr ? 'err' : 'live';
        const tLabel = activeTool ? `Running ${activeTool.name} · ${tools.length} tools` : `${tools.length} tool${tools.length===1?'':'s'} called`;
        html += `<details><summary><span class="dot ${tDot}" style="display:inline-block;margin-right:6px"></span>${esc(tLabel)}</summary>`
          + tools.map(t => `<div style="margin-top:8px"><strong>${esc(t.name)}</strong> <span class="subtle">${esc(t.summary)}</span><pre>${esc((t.output||'').slice(0,1200))}</pre></div>`).join('')
          + `</details>`;
      }
      if (m.body) html += `<div class="body">${esc(m.body)}</div>`;
      if (m.streaming) {
        const liveText = (!sub && runningSubs.length) ? `Waiting on ${runningSubs.length} subagent${runningSubs.length>1?'s':''}…`
          : activeTool ? `Running ${activeTool.name}…` : (m.body ? 'Working…' : 'Thinking…');
        html += `<div style="margin-top:8px"><span class="pill amber"><span class="dot warn"></span>${esc(liveText)}</span></div>`;
      }
      html += `</div>`;
    }
  }
  return html;
}

function renderTickets() {
  const items = state.tickets?.tickets || [];
  if (!items.length) return `<div class="subtle">No tickets yet.</div>`;
  return items.map(t => `<div class="card clickable" onclick='cycleTicket(${JSON.stringify({id:t.id,status:t.status})})'>
    <div class="row" style="justify-content:space-between">
      <strong style="${t.status==='done'?'text-decoration:line-through;color:var(--muted)':''}">${esc(t.title)}</strong>
      <span class="pill ${t.status==='done'?'green':t.status==='in_progress'?'amber':'neutral'}">${esc(t.status)}</span>
    </div>
    <div class="subtle" style="margin-top:4px">${esc(t.identifier)}${t.description ? ' · ' + esc(t.description) : ''}</div>
  </div>`).join('');
}

function renderPrs() {
  const d = state.prs;
  if (!d) return `<div class="subtle">Loading PRs…</div>`;
  const section = (title, list) => !list?.length ? '' : `<div class="section-title">${title} (${list.length})</div>` + list.map(pr => `
    <a href="${esc(pr.url)}" target="_blank" style="text-decoration:none;color:inherit">
      <div class="card">
        <div class="row" style="justify-content:space-between"><strong>${esc(pr.title)}</strong>${pr.is_draft?'<span class="pill neutral">Draft</span>':''}</div>
        <div class="subtle" style="margin-top:4px">${esc(pr.repository)}#${pr.number}${pr.author?' · '+esc(pr.author):''}</div>
      </div>
    </a>`).join('');
  return section('Review requested', d.review_requested_prs) + section('Authored', d.authored_prs) || `<div class="subtle">No open PRs.</div>`;
}

function renderBrain() {
  if (state.brainNote) {
    const n = state.brainNote;
    return `<button class="btn sm" style="margin-bottom:10px" onclick="state.brainNote=null;render()">← Back</button>
      <div class="card"><strong style="font-size:15px">${esc(n.title)}</strong>
      <div class="body" style="margin-top:10px;white-space:pre-wrap;font-size:13px">${esc(n.content)}</div></div>`;
  }
  const d = state.brain;
  if (!d) return `<div class="subtle">Loading Brain…</div>`;
  let html = '';
  if ((d.priorities || []).length) {
    html += `<div class="section-title">Priorities</div>` + d.priorities.map(p => `<div class="card"><strong>${p.rank}. ${esc(p.title)}</strong><div class="muted" style="margin-top:3px">${esc(p.details)}</div></div>`).join('');
  }
  html += `<div class="section-title">Recent Memories (${d.total_count || 0})</div>` + (d.entries || []).slice(0, 30).map(e => `
    <div class="card clickable" onclick="openBrainNote('${esc(e.id)}')">
      <strong>${esc(e.title)}</strong>
      <div class="subtle" style="margin-top:3px">${esc((e.tags||[]).join(' · '))}</div>
    </div>`).join('');
  return html;
}

async function openBrainNote(id) {
  try {
    state.brainNote = await api('GET', `/api/v1/views/brain/memory/${encodeURIComponent(id)}`);
    render();
  } catch (e) { showToast(e.message); }
}

function renderSettings() {
  const ws = wsState();
  const models = state.snapshot?.models || [];
  if (!ws) return '';
  const templates = ws.subagent_templates || [];
  let html = `<div class="card col">
    <label class="subtle">Active Model</label>
    <select onchange="updateSetting({active_model_id:this.value})">
      ${models.map(m => `<option value="${esc(m.id)}" ${m.id===ws.active_model_id?'selected':''}>${esc(m.name)}</option>`).join('')}
    </select>
    <label class="subtle">Access</label>
    <select onchange="updateSetting({access_level:this.value})">
      ${[['full_access','Full access'],['ask_before_edits','Ask before edits'],['read_only','Read only']].map(([v,l]) => `<option value="${v}" ${v===ws.access_level?'selected':''}>${l}</option>`).join('')}
    </select>
    <label class="subtle">Reasoning</label>
    <select onchange="updateSetting({reasoning_effort:this.value})">
      ${['low','medium','high'].map(v => `<option value="${v}" ${v===ws.reasoning_effort?'selected':''}>${v}</option>`).join('')}
    </select>
  </div>
  <div class="row" style="justify-content:space-between;margin:14px 0 8px">
    <span class="section-title" style="margin:0">Subagents (${templates.length})</span>
    <button class="btn primary sm" onclick="runRosterReview()" ${state.reviewing?'disabled':''}>${state.reviewing?'Reviewing…':'Review Roster'}</button>
  </div>`;
  if (state.review) {
    html += `<div class="card col"><div class="muted">${esc(state.review.summary)}</div>`
      + (state.review.suggestions || []).map((s, idx) => `<div style="border-top:1px solid var(--border);padding-top:8px" class="row">
          <div style="flex:1;min-width:0"><strong>${esc(s.name)}</strong> <span class="pill neutral">${esc(modelName(s.suggested_model_id))}</span><div class="subtle">${esc(s.rationale)}</div></div>
          <button class="btn sm" onclick="applySuggestion(${idx})">Apply</button>
        </div>`).join('')
      + `</div>`;
  }
  html += templates.map(t => `<div class="card">
    <div class="row" style="justify-content:space-between"><strong>${esc(t.name)}</strong><span class="pill neutral">${esc(modelName(t.model_id))}</span></div>
    <div class="muted" style="margin-top:4px">${esc(t.purpose)}</div>
  </div>`).join('');
  return html;
}

function renderBlockerModal() {
  const p = currentProject();
  if (!state.blockerOpen || !p?.blocker || state.activeSubagentId) return '';
  const b = p.blocker;
  const qs = (b.questions || []).slice(0, 3);
  return `<div class="modal-bg" onclick="state.dismissedBlockers.add('${esc(b.id)}');state.blockerOpen=false;render()">
    <div class="modal" onclick="event.stopPropagation()">
      <div class="modal-head">
        <div class="row" style="min-width:0;flex:1"><span class="dot err"></span><strong style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(b.title)}</strong></div>
        <div class="row">
          <button class="icon-btn subtle" onclick="clearBlocker()">Clear</button>
          <button class="icon-btn" onclick="state.dismissedBlockers.add('${esc(b.id)}');state.blockerOpen=false;render()">×</button>
        </div>
      </div>
      <div class="modal-body">
        <div style="font-size:14px">${esc(b.action_required)}</div>
        <div class="muted">${esc(b.reason)}</div>
        ${qs.map((q, idx) => `<div class="col" style="gap:6px">
          <div style="font-size:13px;font-weight:500">${idx + 1}. ${esc(q.prompt)}</div>
          ${(q.options||[]).length ? `<div class="row" style="flex-wrap:wrap">${q.options.map(opt => `<button class="opt-pill ${state.blockerAnswers[idx]===opt?'sel':''}" onclick='state.blockerAnswers[${idx}]=${JSON.stringify(opt)};render()'>${esc(opt)}</button>`).join('')}</div>` : ''}
          <input value="${esc(state.blockerAnswers[idx]||'')}" placeholder="Answer…" oninput="state.blockerAnswers[${idx}]=this.value"/>
        </div>`).join('')}
        ${(b.options||[]).length ? `<div class="row" style="flex-wrap:wrap">${b.options.map(opt => `<button class="opt-pill ${state.blockerReply===opt?'sel':''}" onclick='state.blockerReply=${JSON.stringify(opt)};render()'>${esc(opt)}</button>`).join('')}</div>` : ''}
      </div>
      <div class="modal-foot">
        <input value="${esc(state.blockerReply)}" placeholder="Reply to unblock…" oninput="state.blockerReply=this.value"/>
        <button class="btn primary" style="flex:none" onclick="submitBlocker()">Submit</button>
      </div>
    </div>
  </div>`;
}

function render() {
  const root = document.getElementById('app');
  const inChat = state.tab === 'projects' && (state.activeProjectId || state.creatingRepoId);
  const p = currentProject();
  const sub = currentSubagent();
  const blockedCount = projects().filter(x => !x.archived && x.blocker).length;
  const title = inChat ? (sub ? `@${sub.name}` : (p ? p.name : 'New Project'))
    : ({ projects:'Buster', tickets:'Tickets', prs:'Pull Requests', brain:'Brain', settings:'Settings' }[state.tab]);
  const streaming = sub ? sub.status === 'running' : ((p?.messages || []).slice(-1)[0]?.streaming || false);

  let mainHtml = '';
  if (inChat) mainHtml = renderChat();
  else if (state.tab === 'projects') mainHtml = renderProjectsList();
  else if (state.tab === 'tickets') mainHtml = renderTickets();
  else if (state.tab === 'prs') mainHtml = renderPrs();
  else if (state.tab === 'brain') mainHtml = renderBrain();
  else if (state.tab === 'settings') mainHtml = renderSettings();

  root.innerHTML = `
    <header>
      <div class="row" style="min-width:0;flex:1">
        ${inChat ? `<button class="icon-btn" onclick="${sub ? 'state.activeSubagentId=null;render()' : 'state.activeProjectId=null;state.creatingRepoId=null;render()'}">←</button>` : ''}
        <h1>${esc(title)}</h1>
      </div>
      <div class="row"><span class="dot ${state.live?'live':'err'}"></span></div>
    </header>
    ${state.toast ? `<div style="background:var(--card2);padding:8px 16px;font-size:12px;color:var(--amber);text-align:center">${esc(state.toast)}</div>` : ''}
    <main>${mainHtml}</main>
    ${inChat ? `<div class="composer">
      <textarea rows="1" placeholder="${streaming?'Agent working…':'Message Buster'}" oninput="state.draft=this.value" onkeydown="if(event.key==='Enter'&&!event.shiftKey){event.preventDefault();sendPrompt();}">${esc(state.draft)}</textarea>
      ${streaming
        ? `<button class="send-btn stop" onclick="cancelTurn()">■</button>`
        : `<button class="send-btn" onclick="sendPrompt()">↑</button>`}
    </div>` : `<nav>
      <button class="${state.tab==='projects'?'active':''}" onclick="loadTab('projects')">Projects${blockedCount?`<span class="tab-badge">${blockedCount}</span>`:''}</button>
      <button class="${state.tab==='tickets'?'active':''}" onclick="loadTab('tickets')">Tickets</button>
      <button class="${state.tab==='prs'?'active':''}" onclick="loadTab('prs')">PRs</button>
      <button class="${state.tab==='brain'?'active':''}" onclick="loadTab('brain')">Brain</button>
      <button class="${state.tab==='settings'?'active':''}" onclick="loadTab('settings')">Settings</button>
    </nav>`}
    ${renderBlockerModal()}
  `;
}

bootstrap();
</script>
</body>
</html>
"##;
