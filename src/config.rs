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
    OpenAi,
    VertexGemini,
}

impl WifProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic-wif",
            Self::VertexAnthropic => "vertex-anthropic-adc",
            Self::OpenAi => "openai-wif",
            Self::VertexGemini => "vertex-gemini-adc",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnthropicWifConfig {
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
}

impl Default for AnthropicWifConfig {
    fn default() -> Self {
        Self {
            google_service_account: default_dev_google_service_account(),
            federation_rule_id: default_anthropic_rule_id(),
            organization_id: default_anthropic_org_id(),
            workspace_id: default_anthropic_workspace_id(),
            base_url: default_anthropic_base_url(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiWifConfig {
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
}

impl Default for OpenAiWifConfig {
    fn default() -> Self {
        Self {
            google_service_account: default_dev_google_service_account(),
            identity_provider_id: default_openai_idp_id(),
            service_account_id: default_openai_service_account_id(),
            audience: default_openai_audience(),
            base_url: default_openai_base_url(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VertexGeminiConfig {
    #[serde(default = "default_vertex_project")]
    pub project: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
}

impl Default for VertexGeminiConfig {
    fn default() -> Self {
        Self {
            project: default_vertex_project(),
            location: default_vertex_location(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VertexAnthropicConfig {
    #[serde(default = "default_vertex_anthropic_project")]
    pub project: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
}

impl Default for VertexAnthropicConfig {
    fn default() -> Self {
        Self {
            project: default_vertex_anthropic_project(),
            location: default_vertex_location(),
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

fn default_branch_prefix() -> String {
    "buster".to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDefinition {
    pub id: String,
    pub name: String,
    pub provider: WifProviderKind,
    pub model: String,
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
    #[serde(default)]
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
        ModelDefinition {
            id: "claude-sonnet-4-6".to_string(),
            name: "Claude Sonnet 4.6".to_string(),
            provider: WifProviderKind::Anthropic,
            model: "claude-sonnet-4-6".to_string(),
        },
        ModelDefinition {
            id: "claude-opus-4-6".to_string(),
            name: "Claude Opus 4.6".to_string(),
            provider: WifProviderKind::Anthropic,
            model: "claude-opus-4-6".to_string(),
        },
        ModelDefinition {
            id: "gpt-5-4".to_string(),
            name: "GPT-5.4".to_string(),
            provider: WifProviderKind::OpenAi,
            model: "gpt-5.4".to_string(),
        },
        ModelDefinition {
            id: "gemini-2-5-pro".to_string(),
            name: "Gemini 2.5 Pro".to_string(),
            provider: WifProviderKind::VertexGemini,
            model: "gemini-2.5-pro".to_string(),
        },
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
