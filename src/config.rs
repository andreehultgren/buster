use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::protocol::ModelSummary;

pub const DEFAULT_DAEMON_PORT: u16 = 7842;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WifProviderKind {
    Anthropic,
    VertexAnthropic,
    #[serde(alias = "openai")]
    OpenAi,
    VertexGemini,
    #[serde(alias = "gemini")]
    GeminiApi,
    #[serde(
        rename = "openai_compatible",
        alias = "open_ai_compatible",
        alias = "openai_compat"
    )]
    OpenAiCompatible,
}

impl WifProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::VertexAnthropic => "vertex-anthropic",
            Self::OpenAi => "openai",
            Self::VertexGemini => "vertex-gemini",
            Self::GeminiApi => "gemini-api",
            Self::OpenAiCompatible => "openai-compatible",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    Auto,
    Wif,
    ApiKey,
    Bearer,
    Adc,
    None,
}

impl AuthMode {
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnthropicWifConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_dev_google_service_account")]
    pub google_service_account: String,
    #[serde(default = "default_anthropic_rule_id")]
    pub federation_rule_id: String,
    #[serde(default = "default_anthropic_org_id")]
    pub organization_id: String,
    #[serde(default = "default_anthropic_workspace_id")]
    pub workspace_id: String,
    #[serde(default = "default_anthropic_base_url")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl AnthropicWifConfig {
    pub fn has_wif_config(&self) -> bool {
        !self.federation_rule_id.trim().is_empty() && !self.organization_id.trim().is_empty()
    }

    pub fn has_explicit_api_key_source(&self) -> bool {
        has_non_empty(&self.api_key)
            || has_non_empty(&self.api_key_env)
            || has_non_empty(&self.api_key_command)
    }

    pub fn has_explicit_bearer_source(&self) -> bool {
        has_non_empty(&self.bearer_token)
            || has_non_empty(&self.bearer_token_env)
            || has_non_empty(&self.bearer_token_command)
    }
}

impl Default for AnthropicWifConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            google_service_account: default_dev_google_service_account(),
            federation_rule_id: default_anthropic_rule_id(),
            organization_id: default_anthropic_org_id(),
            workspace_id: default_anthropic_workspace_id(),
            base_url: default_anthropic_base_url(),
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            api_key_header: None,
            bearer_token: None,
            bearer_token_env: None,
            bearer_token_command: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiWifConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_dev_google_service_account")]
    pub google_service_account: String,
    #[serde(default = "default_openai_idp_id")]
    pub identity_provider_id: String,
    #[serde(default = "default_openai_service_account_id")]
    pub service_account_id: String,
    #[serde(default = "default_openai_audience")]
    pub audience: String,
    #[serde(default = "default_openai_base_url")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl OpenAiWifConfig {
    pub fn has_wif_config(&self) -> bool {
        !self.identity_provider_id.trim().is_empty() && !self.service_account_id.trim().is_empty()
    }

    pub fn has_explicit_api_key_source(&self) -> bool {
        has_non_empty(&self.api_key)
            || has_non_empty(&self.api_key_env)
            || has_non_empty(&self.api_key_command)
    }

    pub fn has_explicit_bearer_source(&self) -> bool {
        has_non_empty(&self.bearer_token)
            || has_non_empty(&self.bearer_token_env)
            || has_non_empty(&self.bearer_token_command)
    }
}

impl Default for OpenAiWifConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            google_service_account: default_dev_google_service_account(),
            identity_provider_id: default_openai_idp_id(),
            service_account_id: default_openai_service_account_id(),
            audience: default_openai_audience(),
            base_url: default_openai_base_url(),
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            api_key_header: None,
            bearer_token: None,
            bearer_token_env: None,
            bearer_token_command: None,
            organization: None,
            project: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VertexGeminiConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_vertex_project")]
    pub project: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_service_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for VertexGeminiConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            project: default_vertex_project(),
            location: default_vertex_location(),
            google_service_account: None,
            access_token: None,
            access_token_env: None,
            access_token_command: None,
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            base_url: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VertexAnthropicConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_vertex_anthropic_project")]
    pub project: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_service_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for VertexAnthropicConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            project: default_vertex_anthropic_project(),
            location: default_vertex_location(),
            google_service_account: None,
            access_token: None,
            access_token_env: None,
            access_token_command: None,
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            base_url: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeminiApiConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_gemini_api_base_url")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for GeminiApiConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            base_url: default_gemini_api_base_url(),
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            api_key_header: None,
            bearer_token: None,
            bearer_token_env: None,
            bearer_token_command: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiCompatibleConfig {
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default = "default_openai_compatible_base_url")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for OpenAiCompatibleConfig {
    fn default() -> Self {
        Self {
            auth_mode: AuthMode::Auto,
            base_url: default_openai_compatible_base_url(),
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            api_key_header: None,
            bearer_token: None,
            bearer_token_env: None,
            bearer_token_command: None,
            extra_headers: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifConfig {
    #[serde(default)]
    pub anthropic: AnthropicWifConfig,
    #[serde(default)]
    pub vertex_anthropic: VertexAnthropicConfig,
    #[serde(default)]
    pub openai: OpenAiWifConfig,
    #[serde(default)]
    pub vertex_gemini: VertexGeminiConfig,
    #[serde(default)]
    pub gemini_api: GeminiApiConfig,
    #[serde(default)]
    pub openai_compatible: OpenAiCompatibleConfig,
}

fn default_dev_google_service_account() -> String {
    String::new()
}

fn default_anthropic_rule_id() -> String {
    String::new()
}

fn default_anthropic_org_id() -> String {
    String::new()
}

fn default_anthropic_workspace_id() -> String {
    String::new()
}

fn default_anthropic_base_url() -> String {
    "https://api.anthropic.com".to_string()
}

fn default_openai_idp_id() -> String {
    String::new()
}

fn default_openai_service_account_id() -> String {
    String::new()
}

fn default_openai_audience() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_openai_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_vertex_project() -> String {
    String::new()
}

fn default_vertex_anthropic_project() -> String {
    String::new()
}

fn default_vertex_location() -> String {
    "global".to_string()
}

fn default_gemini_api_base_url() -> String {
    "https://generativelanguage.googleapis.com".to_string()
}

fn default_openai_compatible_base_url() -> String {
    "http://127.0.0.1:11434/v1".to_string()
}

fn default_branch_prefix() -> String {
    "buster".to_string()
}

pub fn has_non_empty(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|text| !text.trim().is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDefinition {
    pub id: String,
    pub name: String,
    pub provider: WifProviderKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "AuthMode::is_auto")]
    pub auth_mode: AuthMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_command: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

impl ModelDefinition {
    pub fn summary(&self) -> ModelSummary {
        ModelSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            provider: self.provider.label().to_string(),
            model: self.model.clone(),
        }
    }

    pub fn simple(id: &str, name: &str, provider: WifProviderKind, model: &str) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            provider,
            model: model.to_string(),
            auth_mode: AuthMode::Auto,
            base_url: None,
            api_key: None,
            api_key_env: None,
            api_key_command: None,
            api_key_header: None,
            bearer_token: None,
            bearer_token_env: None,
            bearer_token_command: None,
            extra_headers: BTreeMap::new(),
        }
    }

    pub fn has_explicit_api_key_source(&self) -> bool {
        has_non_empty(&self.api_key)
            || has_non_empty(&self.api_key_env)
            || has_non_empty(&self.api_key_command)
    }

    pub fn has_explicit_bearer_source(&self) -> bool {
        has_non_empty(&self.bearer_token)
            || has_non_empty(&self.bearer_token_env)
            || has_non_empty(&self.bearer_token_command)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationsConfig {
    #[serde(default)]
    pub brain_mcp_url: Option<String>,
    #[serde(default)]
    pub brain_keychain_account: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub allowed_tailscale_logins: Vec<String>,
    #[serde(default = "default_branch_prefix")]
    pub branch_prefix: String,
    #[serde(default, alias = "providers", alias = "auth")]
    pub wif: WifConfig,
    #[serde(default)]
    pub integrations: IntegrationsConfig,
    #[serde(default = "default_models")]
    pub models: Vec<ModelDefinition>,
}

fn default_port() -> u16 {
    DEFAULT_DAEMON_PORT
}

pub fn default_models() -> Vec<ModelDefinition> {
    vec![
        ModelDefinition::simple(
            "claude-sonnet-4-6",
            "Claude Sonnet 4.6",
            WifProviderKind::Anthropic,
            "claude-sonnet-4-6",
        ),
        ModelDefinition::simple(
            "claude-opus-4-6",
            "Claude Opus 4.6",
            WifProviderKind::Anthropic,
            "claude-opus-4-6",
        ),
        ModelDefinition::simple("gpt-5-4", "GPT-5.4", WifProviderKind::OpenAi, "gpt-5.4"),
        ModelDefinition::simple(
            "gemini-2-5-pro",
            "Gemini 2.5 Pro",
            WifProviderKind::VertexGemini,
            "gemini-2.5-pro",
        ),
    ]
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_DAEMON_PORT,
            allowed_tailscale_logins: Vec::new(),
            branch_prefix: default_branch_prefix(),
            wif: WifConfig::default(),
            integrations: IntegrationsConfig::default(),
            models: default_models(),
        }
    }
}

pub fn buster_data_dir() -> Result<PathBuf> {
    if let Ok(override_dir) = std::env::var("BUSTER_HOME")
        && !override_dir.trim().is_empty()
    {
        let path = PathBuf::from(override_dir);
        fs::create_dir_all(&path)?;
        return Ok(path);
    }
    let home_dir = dirs::home_dir().context("unable to resolve home directory")?;
    let path = home_dir.join(".buster");
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn load_or_create_config(data_dir: &Path) -> Result<DaemonConfig> {
    let config_path = data_dir.join("config.toml");
    if config_path.exists() {
        let raw = fs::read_to_string(&config_path)
            .with_context(|| format!("failed reading {}", config_path.display()))?;
        let mut parsed: DaemonConfig = toml::from_str(&raw)
            .with_context(|| format!("failed parsing {}", config_path.display()))?;
        if parsed.models.is_empty() {
            parsed.models = default_models();
        }
        return Ok(parsed);
    }
    let default_config = DaemonConfig::default();
    let serialized = toml::to_string_pretty(&default_config)?;
    fs::write(&config_path, serialized)?;
    Ok(default_config)
}

pub fn load_or_create_local_token(data_dir: &Path) -> Result<String> {
    let token_path = data_dir.join("local-token");
    if token_path.exists() {
        let existing = fs::read_to_string(&token_path)?.trim().to_string();
        if !existing.is_empty() {
            return Ok(existing);
        }
    }
    let generated = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    write_private_file(&token_path, &generated)?;
    Ok(generated)
}

pub fn read_local_token(data_dir: &Path) -> Result<Option<String>> {
    let token_path = data_dir.join("local-token");
    if !token_path.exists() {
        return Ok(None);
    }
    let token = fs::read_to_string(&token_path)?.trim().to_string();
    if token.is_empty() {
        return Ok(None);
    }
    Ok(Some(token))
}

pub fn state_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("state.json")
}

fn write_private_file(path: &Path, content: &str) -> Result<()> {
    fs::write(path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_wif_config_and_multi_auth_provider_configs() {
        let legacy_toml = r#"
port = 7842
allowed_tailscale_logins = ["user@example.com"]
branch_prefix = "dev"

[wif.anthropic]
google_service_account = "sa@example.iam.gserviceaccount.com"
federation_rule_id = "fdrl_123"
organization_id = "org_123"
workspace_id = "wrkspc_123"
base_url = "https://api.anthropic.com"

[wif.vertex_anthropic]
project = "example-project"
location = "global"

[wif.openai]
google_service_account = "sa@example.iam.gserviceaccount.com"
identity_provider_id = "idp_123"
service_account_id = "user-123"
audience = "https://api.openai.com/v1"
base_url = "https://api.openai.com/v1"

[wif.vertex_gemini]
project = "example-project"
location = "global"

[[models]]
id = "claude-sonnet-4-6"
name = "Claude Sonnet 4.6"
provider = "anthropic"
model = "claude-sonnet-4-6"

[[models]]
id = "gpt-5-4"
name = "GPT-5.4"
provider = "open_ai"
model = "gpt-5.4"
"#;
        let legacy: DaemonConfig = toml::from_str(legacy_toml).unwrap();
        assert!(legacy.wif.anthropic.has_wif_config());
        assert!(legacy.wif.openai.has_wif_config());
        assert_eq!(legacy.models.len(), 2);
        assert_eq!(legacy.models[0].auth_mode, AuthMode::Auto);
        assert_eq!(legacy.models[1].provider, WifProviderKind::OpenAi);

        let multi_auth_toml = r#"
[providers.anthropic]
auth_mode = "api_key"
api_key_env = "MY_ANTHROPIC_KEY"

[providers.openai]
api_key_command = "printf sk-test"
organization = "org_abc"

[providers.gemini_api]
api_key_env = "GEMINI_API_KEY"

[providers.openai_compatible]
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"
[providers.openai_compatible.extra_headers]
HTTP-Referer = "https://example.com"

[[models]]
id = "gpt-alias"
name = "GPT Alias"
provider = "openai"
model = "gpt-5.4"

[[models]]
id = "gemini-studio"
name = "Gemini Studio"
provider = "gemini_api"
model = "gemini-2.5-pro"

[[models]]
id = "local-ollama"
name = "Local Llama"
provider = "openai_compatible"
model = "llama3.3"
auth_mode = "none"
base_url = "http://127.0.0.1:11434/v1"
"#;
        let multi: DaemonConfig = toml::from_str(multi_auth_toml).unwrap();
        assert_eq!(multi.wif.anthropic.auth_mode, AuthMode::ApiKey);
        assert_eq!(
            multi.wif.anthropic.api_key_env.as_deref(),
            Some("MY_ANTHROPIC_KEY")
        );
        assert_eq!(multi.wif.openai.organization.as_deref(), Some("org_abc"));
        assert_eq!(
            multi
                .wif
                .openai_compatible
                .extra_headers
                .get("HTTP-Referer")
                .map(String::as_str),
            Some("https://example.com")
        );
        assert_eq!(multi.models[0].provider, WifProviderKind::OpenAi);
        assert_eq!(multi.models[1].provider, WifProviderKind::GeminiApi);
        assert_eq!(multi.models[2].provider, WifProviderKind::OpenAiCompatible);
        assert_eq!(multi.models[2].auth_mode, AuthMode::None);
    }
}
