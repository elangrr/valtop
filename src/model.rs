use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChainKind {
    Cosmos,
    Gno,
    Evm,
}

impl fmt::Display for ChainKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChainKind::Cosmos => write!(f, "cosmos"),
            ChainKind::Gno => write!(f, "gno"),
            ChainKind::Evm => write!(f, "evm"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Healthy,
    Warning,
    Critical,
    Offline,
}

impl fmt::Display for HealthStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HealthStatus::Healthy => write!(f, "HEALTHY"),
            HealthStatus::Warning => write!(f, "WARNING"),
            HealthStatus::Critical => write!(f, "CRITICAL"),
            HealthStatus::Offline => write!(f, "OFFLINE"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalInfo {
    pub id: String,
    pub title: String,
    pub status: String,
    pub voting_end_time: Option<DateTime<Utc>>,
    pub voted: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeInfo {
    pub name: String,
    pub height: u64,
    pub blocks_remaining: i64,
    pub estimated_time: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidatorSnapshot {
    pub name: String,
    pub chain: ChainKind,
    pub chain_id: Option<String>,
    pub moniker: Option<String>,
    pub endpoint: String,
    pub status: HealthStatus,
    pub block_height: Option<u64>,
    pub reference_height: Option<u64>,
    pub sync_lag: Option<i64>,
    pub catching_up: Option<bool>,
    pub peers: Option<u32>,
    pub missed_blocks: Option<u64>,
    pub signing_window: Option<u64>,
    pub uptime_pct: Option<f64>,
    pub jailed: Option<bool>,
    pub tombstoned: Option<bool>,
    pub voting_power: Option<String>,
    pub commission_pct: Option<f64>,
    pub rpc_latency_ms: Option<u64>,
    pub gas_price_gwei: Option<f64>,
    pub proposals: Vec<ProposalInfo>,
    pub upcoming_upgrade: Option<UpgradeInfo>,
    /// Recent uptime/signing samples (0..=100) for sparkline rendering.
    pub signing_history: Vec<u64>,
    pub error: Option<String>,
    pub checked_at: DateTime<Utc>,
}

impl ValidatorSnapshot {
    pub fn offline(name: String, chain: ChainKind, endpoint: String, error: String) -> Self {
        Self {
            name,
            chain,
            chain_id: None,
            moniker: None,
            endpoint,
            status: HealthStatus::Offline,
            block_height: None,
            reference_height: None,
            sync_lag: None,
            catching_up: None,
            peers: None,
            missed_blocks: None,
            signing_window: None,
            uptime_pct: None,
            jailed: None,
            tombstoned: None,
            voting_power: None,
            commission_pct: None,
            rpc_latency_ms: None,
            gas_price_gwei: None,
            proposals: Vec::new(),
            upcoming_upgrade: None,
            signing_history: Vec::new(),
            error: Some(error),
            checked_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostMetrics {
    pub hostname: String,
    pub cpu_usage_pct: f32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub uptime_secs: u64,
    pub load_avg_1m: f64,
}

impl HostMetrics {
    pub fn memory_pct(&self) -> f32 {
        if self.memory_total_bytes == 0 {
            0.0
        } else {
            (self.memory_used_bytes as f64 / self.memory_total_bytes as f64 * 100.0) as f32
        }
    }

    pub fn disk_pct(&self) -> f32 {
        if self.disk_total_bytes == 0 {
            0.0
        } else {
            (self.disk_used_bytes as f64 / self.disk_total_bytes as f64 * 100.0) as f32
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertSeverity {
    Info,
    Warning,
    Critical,
    Recovery,
}

impl fmt::Display for AlertSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AlertSeverity::Info => write!(f, "INFO"),
            AlertSeverity::Warning => write!(f, "WARN"),
            AlertSeverity::Critical => write!(f, "CRIT"),
            AlertSeverity::Recovery => write!(f, "OK"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertEvent {
    pub id: String,
    pub target: String,
    pub rule: String,
    pub severity: AlertSeverity,
    pub message: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSnapshot {
    pub generated_at: DateTime<Utc>,
    pub host: HostMetrics,
    pub validators: Vec<ValidatorSnapshot>,
    pub recent_alerts: Vec<AlertEvent>,
}
