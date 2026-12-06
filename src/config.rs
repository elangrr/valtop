use crate::model::ChainKind;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub thresholds: ThresholdsConfig,
    #[serde(default)]
    pub alerts: AlertsConfig,
    #[serde(default)]
    pub validators: Vec<ValidatorConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            thresholds: ThresholdsConfig::default(),
            alerts: AlertsConfig::default(),
            validators: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_rpc_timeout")]
    pub rpc_timeout_secs: u64,
    #[serde(default = "default_true")]
    pub collect_host_metrics: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: default_poll_interval(),
            rpc_timeout_secs: default_rpc_timeout(),
            collect_host_metrics: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdsConfig {
    #[serde(default = "default_max_sync_lag")]
    pub max_sync_lag: i64,
    #[serde(default = "default_min_peers")]
    pub min_peers: u32,
    #[serde(default = "default_missed_blocks_warn")]
    pub missed_blocks_warn: u64,
    #[serde(default = "default_missed_blocks_crit")]
    pub missed_blocks_crit: u64,
    #[serde(default = "default_upgrade_warn_blocks")]
    pub upgrade_warn_blocks: i64,
    #[serde(default = "default_host_warn_pct")]
    pub host_cpu_warn_pct: f32,
    #[serde(default = "default_host_warn_pct")]
    pub host_mem_warn_pct: f32,
    #[serde(default = "default_host_warn_pct")]
    pub host_disk_warn_pct: f32,
}

impl Default for ThresholdsConfig {
    fn default() -> Self {
        Self {
            max_sync_lag: default_max_sync_lag(),
            min_peers: default_min_peers(),
            missed_blocks_warn: default_missed_blocks_warn(),
            missed_blocks_crit: default_missed_blocks_crit(),
            upgrade_warn_blocks: default_upgrade_warn_blocks(),
            host_cpu_warn_pct: default_host_warn_pct(),
            host_mem_warn_pct: default_host_warn_pct(),
            host_disk_warn_pct: default_host_warn_pct(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_cooldown_secs")]
    pub cooldown_secs: u64,
    #[serde(default = "default_true")]
    pub notify_on_recovery: bool,
    pub telegram: Option<TelegramConfig>,
    pub discord: Option<DiscordConfig>,
    pub webhook: Option<WebhookConfig>,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cooldown_secs: default_cooldown_secs(),
            notify_on_recovery: true,
            telegram: None,
            discord: None,
            webhook: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub chat_id: String,
    /// Optional API base URL override (primarily for testing).
    pub api_base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscordConfig {
    pub webhook_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookConfig {
    pub url: String,
    pub bearer_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidatorConfig {
    pub name: String,
    pub chain: ChainKind,
    pub rpc_url: String,
    pub rest_url: Option<String>,
    pub reference_rpc_url: Option<String>,
    pub valoper_address: Option<String>,
    pub valcons_address: Option<String>,
    pub account_address: Option<String>,
    pub min_peers: Option<u32>,
    pub max_sync_lag: Option<i64>,
}

fn default_poll_interval() -> u64 {
    10
}
fn default_rpc_timeout() -> u64 {
    5
}
fn default_true() -> bool {
    true
}
fn default_max_sync_lag() -> i64 {
    10
}
fn default_min_peers() -> u32 {
    5
}
fn default_missed_blocks_warn() -> u64 {
    20
}
fn default_missed_blocks_crit() -> u64 {
    100
}
fn default_upgrade_warn_blocks() -> i64 {
    10_000
}
fn default_host_warn_pct() -> f32 {
    85.0
}
fn default_cooldown_secs() -> u64 {
    300
}

/// Resolve a value that may start with `env:VAR_NAME`.
pub fn resolve_env_value(raw: &str) -> Result<String> {
    if let Some(var_name) = raw.strip_prefix("env:") {
        std::env::var(var_name)
            .with_context(|| format!("environment variable `{var_name}` is not set"))
    } else {
        Ok(raw.to_string())
    }
}

fn validate_http_url(label: &str, url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        bail!("{label} must start with http:// or https:// (got `{trimmed}`)");
    }
    Ok(())
}

impl Config {
    pub fn load_from_path(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        let cfg: Config = toml::from_str(&content)
            .with_context(|| format!("failed to parse TOML in {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if self.general.poll_interval_secs == 0 {
            bail!("general.poll_interval_secs must be >= 1");
        }
        if self.general.rpc_timeout_secs == 0 {
            bail!("general.rpc_timeout_secs must be >= 1");
        }
        if self.thresholds.missed_blocks_crit < self.thresholds.missed_blocks_warn {
            bail!("thresholds.missed_blocks_crit must be >= thresholds.missed_blocks_warn");
        }
        for (idx, v) in self.validators.iter().enumerate() {
            if v.name.trim().is_empty() {
                bail!("validators[{idx}].name cannot be empty");
            }
            validate_http_url(&format!("validators[{idx}].rpc_url"), &v.rpc_url)?;
            if let Some(rest) = &v.rest_url {
                validate_http_url(&format!("validators[{idx}].rest_url"), rest)?;
            }
            if let Some(ref_rpc) = &v.reference_rpc_url {
                validate_http_url(&format!("validators[{idx}].reference_rpc_url"), ref_rpc)?;
            }
        }
        if let Some(discord) = &self.alerts.discord {
            if !discord.webhook_url.starts_with("env:") {
                validate_http_url("alerts.discord.webhook_url", &discord.webhook_url)?;
            }
        }
        if let Some(webhook) = &self.alerts.webhook {
            if !webhook.url.starts_with("env:") {
                validate_http_url("alerts.webhook.url", &webhook.url)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_config() {
        let raw = r#"
[[validators]]
name = "cosmoshub"
chain = "cosmos"
rpc_url = "http://127.0.0.1:26657"
"#;
        let cfg: Config = toml::from_str(raw).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.general.poll_interval_secs, 10);
        assert_eq!(cfg.validators.len(), 1);
        assert_eq!(cfg.validators[0].chain, ChainKind::Cosmos);
    }

    #[test]
    fn rejects_invalid_url() {
        let raw = r#"
[[validators]]
name = "bad"
chain = "evm"
rpc_url = "ftp://example.com"
"#;
        let cfg: Config = toml::from_str(raw).unwrap();
        assert!(cfg.validate().is_err());
    }
}
