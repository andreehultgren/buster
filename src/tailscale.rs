use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use axum::http::HeaderMap;
use serde::Deserialize;

use crate::protocol::{AuthSource, AuthenticatedPeer, TailscaleStatus};

const MACOS_TAILSCALE_BIN: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
const WHOIS_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailscalePeerIdentity {
    pub login: String,
    pub display_name: Option<String>,
    pub node_name: Option<String>,
}

pub trait WhoisLookup: Send + Sync {
    fn lookup_ip(&self, ip: IpAddr) -> Result<TailscalePeerIdentity>;
}

#[derive(Clone, Debug)]
pub struct TailscaleCli {
    binary_path: PathBuf,
}

impl TailscaleCli {
    pub fn discover() -> Option<Self> {
        if let Ok(explicit_path) = std::env::var("BUSTER_TAILSCALE_BIN") {
            let candidate = PathBuf::from(explicit_path);
            if candidate.exists() {
                return Some(Self {
                    binary_path: candidate,
                });
            }
        }
        if let Ok(output) = Command::new("which").arg("tailscale").output()
            && output.status.success()
        {
            let resolved = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !resolved.is_empty() {
                return Some(Self {
                    binary_path: PathBuf::from(resolved),
                });
            }
        }
        let macos_app_bin = Path::new(MACOS_TAILSCALE_BIN);
        if macos_app_bin.exists() {
            return Some(Self {
                binary_path: macos_app_bin.to_path_buf(),
            });
        }
        None
    }

    pub fn binary_path(&self) -> &Path {
        &self.binary_path
    }

    pub fn probe_status(&self, port: u16, configured_allowlist: &[String]) -> TailscaleStatus {
        let output = match Command::new(&self.binary_path)
            .args(["status", "--json"])
            .output()
        {
            Ok(output) if output.status.success() => output,
            _ => {
                return TailscaleStatus {
                    available: true,
                    running: false,
                    backend_state: "Unavailable".to_string(),
                    allowed_logins: normalize_allowlist(configured_allowlist, None),
                    ..Default::default()
                };
            }
        };

        let parsed: RawTailscaleStatus = match serde_json::from_slice(&output.stdout) {
            Ok(parsed) => parsed,
            Err(_) => {
                return TailscaleStatus {
                    available: true,
                    running: false,
                    backend_state: "ParseError".to_string(),
                    allowed_logins: normalize_allowlist(configured_allowlist, None),
                    ..Default::default()
                };
            }
        };

        let backend_state = parsed
            .backend_state
            .unwrap_or_else(|| "Unknown".to_string());
        let running = backend_state == "Running";
        let self_node = parsed.self_node.unwrap_or_default();
        let tailscale_ipv4 = self_node
            .tailscale_ips
            .iter()
            .find_map(|raw_ip| raw_ip.parse::<Ipv4Addr>().ok())
            .map(|addr| addr.to_string());
        let dns_name = self_node
            .dns_name
            .map(|name| name.trim_end_matches('.').to_string())
            .filter(|name| !name.is_empty());
        let owner_login = self_node
            .user_id
            .and_then(|user_id| parsed.users.get(&user_id.to_string()))
            .and_then(|user| user.login_name.clone())
            .filter(|login| !login.is_empty());
        let allowed_logins = normalize_allowlist(configured_allowlist, owner_login.as_deref());
        let serve_command = Some(format!(
            "{} serve --bg http://127.0.0.1:{}",
            self.binary_path.display(),
            port
        ));

        TailscaleStatus {
            available: true,
            running,
            backend_state,
            tailscale_ipv4,
            dns_name,
            owner_login,
            allowed_logins,
            bound_addresses: Vec::new(),
            serve_command,
        }
    }
}

pub struct CachedTailscaleWhois {
    cli: TailscaleCli,
    cache: Mutex<HashMap<IpAddr, (Instant, TailscalePeerIdentity)>>,
}

impl CachedTailscaleWhois {
    pub fn new(cli: TailscaleCli) -> Self {
        Self {
            cli,
            cache: Mutex::new(HashMap::new()),
        }
    }
}

impl WhoisLookup for CachedTailscaleWhois {
    fn lookup_ip(&self, ip: IpAddr) -> Result<TailscalePeerIdentity> {
        if let Ok(guard) = self.cache.lock()
            && let Some((cached_at, identity)) = guard.get(&ip)
            && cached_at.elapsed() < WHOIS_CACHE_TTL
        {
            return Ok(identity.clone());
        }

        let output = Command::new(self.cli.binary_path())
            .args(["whois", "--json", &ip.to_string()])
            .output()
            .context("failed invoking tailscale whois")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(anyhow!("tailscale whois failed for {ip}: {stderr}"));
        }

        let parsed: RawWhoisResponse =
            serde_json::from_slice(&output.stdout).context("failed parsing tailscale whois json")?;
        let profile = parsed
            .user_profile
            .ok_or_else(|| anyhow!("missing UserProfile in tailscale whois response"))?;
        let login = profile
            .login_name
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| anyhow!("missing LoginName in tailscale whois response"))?;
        let identity = TailscalePeerIdentity {
            login,
            display_name: profile.display_name,
            node_name: parsed
                .node
                .and_then(|node| node.name)
                .map(|name| name.trim_end_matches('.').to_string()),
        };

        if let Ok(mut guard) = self.cache.lock() {
            guard.insert(ip, (Instant::now(), identity.clone()));
        }
        Ok(identity)
    }
}

#[derive(Clone)]
pub struct TailscaleAuthorizer {
    allowed_logins: HashSet<String>,
    local_token: String,
    whois: Option<Arc<dyn WhoisLookup>>,
}

impl TailscaleAuthorizer {
    pub fn new(
        allowed_logins: Vec<String>,
        local_token: String,
        whois: Option<Arc<dyn WhoisLookup>>,
    ) -> Self {
        let normalized = allowed_logins
            .into_iter()
            .map(|login| login.trim().to_lowercase())
            .filter(|login| !login.is_empty())
            .collect();
        Self {
            allowed_logins: normalized,
            local_token,
            whois,
        }
    }

    pub fn authorize_request(
        &self,
        peer_ip: IpAddr,
        headers: &HeaderMap,
    ) -> Result<AuthenticatedPeer, String> {
        if is_tailscale_ip(peer_ip) {
            return self.authorize_tailscale_ip(peer_ip, AuthSource::TailscaleDirect);
        }

        if peer_ip.is_loopback() {
            if let Some(provided_token) = extract_local_token(headers)
                && constant_time_eq(provided_token.as_bytes(), self.local_token.as_bytes())
            {
                return Ok(AuthenticatedPeer {
                    source: AuthSource::LocalToken,
                    login: "local-macos".to_string(),
                    display_name: Some("Local Mac".to_string()),
                    node_name: Some("localhost".to_string()),
                    peer_ip: peer_ip.to_string(),
                });
            }

            if let Some(forwarded_login) = header_str(headers, "tailscale-user-login") {
                let normalized_login = forwarded_login.trim().to_lowercase();
                if !self.is_login_allowed(&normalized_login) {
                    return Err(format!(
                        "Tailscale account '{forwarded_login}' is not authorized"
                    ));
                }
                if let Some(forwarded_ip) = extract_first_forwarded_ip(headers) {
                    if !is_tailscale_ip(forwarded_ip) {
                        return Err(format!(
                            "forwarded client IP {forwarded_ip} is not a Tailscale address"
                        ));
                    }
                    let verified =
                        self.authorize_tailscale_ip(forwarded_ip, AuthSource::TailscaleServe)?;
                    if verified.login.to_lowercase() != normalized_login {
                        return Err("Tailscale-User-Login does not match whois identity".to_string());
                    }
                    return Ok(verified);
                }
                return Err(
                    "Tailscale Serve requests must include a verifiable X-Forwarded-For Tailscale IP"
                        .to_string(),
                );
            }

            return Err("missing valid local token or Tailscale identity".to_string());
        }

        Err(format!(
            "rejected non-Tailscale client address {peer_ip}"
        ))
    }

    fn authorize_tailscale_ip(
        &self,
        client_ip: IpAddr,
        source: AuthSource,
    ) -> Result<AuthenticatedPeer, String> {
        let Some(whois) = self.whois.as_ref() else {
            return Err("Tailscale whois verification is unavailable".to_string());
        };
        if self.allowed_logins.is_empty() {
            return Err("no allowed Tailscale logins configured".to_string());
        }
        let identity = whois
            .lookup_ip(client_ip)
            .map_err(|error| format!("Tailscale identity lookup failed: {error}"))?;
        if !self.is_login_allowed(&identity.login) {
            return Err(format!(
                "Tailscale account '{}' is not authorized",
                identity.login
            ));
        }
        Ok(AuthenticatedPeer {
            source,
            login: identity.login,
            display_name: identity.display_name,
            node_name: identity.node_name,
            peer_ip: client_ip.to_string(),
        })
    }

    fn is_login_allowed(&self, login: &str) -> bool {
        self.allowed_logins.contains(&login.trim().to_lowercase())
    }
}

pub fn is_tailscale_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            octets[0] == 100 && (octets[1] & 0b1100_0000) == 64
        }
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0
        }
    }
}

pub fn normalize_allowlist(configured: &[String], owner_login: Option<&str>) -> Vec<String> {
    let mut result = Vec::new();
    for login in configured {
        let normalized = login.trim().to_lowercase();
        if !normalized.is_empty() && !result.contains(&normalized) {
            result.push(normalized);
        }
    }
    if result.is_empty()
        && let Some(owner) = owner_login
    {
        let normalized = owner.trim().to_lowercase();
        if !normalized.is_empty() {
            result.push(normalized);
        }
    }
    result
}

fn extract_local_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(token) = header_str(headers, "x-buster-local-token") {
        return Some(token.trim());
    }
    if let Some(auth_header) = header_str(headers, "authorization")
        && let Some(bearer) = auth_header.strip_prefix("Bearer ")
    {
        return Some(bearer.trim());
    }
    None
}

fn extract_first_forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let raw = header_str(headers, "x-forwarded-for")?;
    let first = raw.split(',').next()?.trim();
    first.parse::<IpAddr>().ok()
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left_byte, right_byte) in left.iter().zip(right.iter()) {
        diff |= left_byte ^ right_byte;
    }
    diff == 0
}

#[derive(Default, Deserialize)]
struct RawTailscaleStatus {
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
    #[serde(rename = "Self")]
    self_node: Option<RawSelfNode>,
    #[serde(rename = "User", default)]
    users: HashMap<String, RawUserProfile>,
}

#[derive(Default, Deserialize)]
struct RawSelfNode {
    #[serde(rename = "TailscaleIPs", default)]
    tailscale_ips: Vec<String>,
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(rename = "UserID")]
    user_id: Option<u64>,
}

#[derive(Deserialize)]
struct RawWhoisResponse {
    #[serde(rename = "Node")]
    node: Option<RawWhoisNode>,
    #[serde(rename = "UserProfile")]
    user_profile: Option<RawUserProfile>,
}

#[derive(Deserialize)]
struct RawWhoisNode {
    #[serde(rename = "Name")]
    name: Option<String>,
}

#[derive(Deserialize)]
struct RawUserProfile {
    #[serde(rename = "LoginName")]
    login_name: Option<String>,
    #[serde(rename = "DisplayName")]
    display_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    struct MockWhois {
        entries: HashMap<IpAddr, TailscalePeerIdentity>,
    }

    impl WhoisLookup for MockWhois {
        fn lookup_ip(&self, ip: IpAddr) -> Result<TailscalePeerIdentity> {
            self.entries
                .get(&ip)
                .cloned()
                .ok_or_else(|| anyhow!("unknown peer"))
        }
    }

    fn build_authorizer() -> TailscaleAuthorizer {
        let mut entries = HashMap::new();
        entries.insert(
            "100.64.0.10".parse().unwrap(),
            TailscalePeerIdentity {
                login: "user@example.com".to_string(),
                display_name: Some("Test User".to_string()),
                node_name: Some("iphone.tail.ts.net".to_string()),
            },
        );
        entries.insert(
            "100.100.10.20".parse().unwrap(),
            TailscalePeerIdentity {
                login: "other@example.com".to_string(),
                display_name: Some("Other".to_string()),
                node_name: Some("other.tail.ts.net".to_string()),
            },
        );
        TailscaleAuthorizer::new(
            vec!["user@example.com".to_string()],
            "secret-local-token".to_string(),
            Some(Arc::new(MockWhois { entries })),
        )
    }

    #[test]
    fn identifies_tailscale_ip_ranges() {
        assert!(is_tailscale_ip("100.64.0.1".parse().unwrap()));
        assert!(is_tailscale_ip("100.127.255.254".parse().unwrap()));
        assert!(is_tailscale_ip("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(!is_tailscale_ip("192.168.1.20".parse().unwrap()));
        assert!(!is_tailscale_ip("100.128.0.1".parse().unwrap()));
        assert!(!is_tailscale_ip("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn allows_authorized_tailscale_direct_peer() {
        let authorizer = build_authorizer();
        let headers = HeaderMap::new();
        let peer = authorizer
            .authorize_request("100.64.0.10".parse().unwrap(), &headers)
            .expect("allowed peer");
        assert_eq!(peer.source, AuthSource::TailscaleDirect);
        assert_eq!(peer.login, "user@example.com");
    }

    #[test]
    fn rejects_unauthorized_tailscale_account() {
        let authorizer = build_authorizer();
        let headers = HeaderMap::new();
        let result = authorizer.authorize_request("100.100.10.20".parse().unwrap(), &headers);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_lan_and_unauthenticated_loopback() {
        let authorizer = build_authorizer();
        let headers = HeaderMap::new();
        assert!(
            authorizer
                .authorize_request("192.168.1.50".parse().unwrap(), &headers)
                .is_err()
        );
        assert!(
            authorizer
                .authorize_request("127.0.0.1".parse().unwrap(), &headers)
                .is_err()
        );
    }

    #[test]
    fn allows_local_token_and_verified_tailscale_serve() {
        let authorizer = build_authorizer();
        let mut local_headers = HeaderMap::new();
        local_headers.insert(
            "x-buster-local-token",
            HeaderValue::from_static("secret-local-token"),
        );
        let local_peer = authorizer
            .authorize_request("127.0.0.1".parse().unwrap(), &local_headers)
            .expect("local token accepted");
        assert_eq!(local_peer.source, AuthSource::LocalToken);

        let mut serve_headers = HeaderMap::new();
        serve_headers.insert(
            "tailscale-user-login",
            HeaderValue::from_static("user@example.com"),
        );
        serve_headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("100.64.0.10"),
        );
        let serve_peer = authorizer
            .authorize_request("127.0.0.1".parse().unwrap(), &serve_headers)
            .expect("verified serve accepted");
        assert_eq!(serve_peer.source, AuthSource::TailscaleServe);

        let mut spoofed_headers = HeaderMap::new();
        spoofed_headers.insert(
            "tailscale-user-login",
            HeaderValue::from_static("user@example.com"),
        );
        assert!(
            authorizer
                .authorize_request("127.0.0.1".parse().unwrap(), &spoofed_headers)
                .is_err()
        );
    }
}
