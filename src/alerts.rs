use crate::config::{AlertsConfig, ThresholdsConfig};
use crate::model::{AlertEvent, HostMetrics, ValidatorSnapshot};
use chrono::{DateTime, Utc};
use reqwest::Client;

pub struct AlertEngine {
    recent: Vec<AlertEvent>,
}

impl AlertEngine {
    pub fn new(_config: AlertsConfig, _thresholds: ThresholdsConfig) -> Self {
        Self { recent: Vec::new() }
    }

    pub fn evaluate(
        &mut self,
        _validators: &[ValidatorSnapshot],
        _host: &HostMetrics,
        _now: DateTime<Utc>,
    ) -> Vec<AlertEvent> {
        Vec::new()
    }

    pub async fn dispatch(&self, _client: &Client, _events: &[AlertEvent]) -> Vec<String> {
        Vec::new()
    }

    pub fn recent_alerts(&self) -> &[AlertEvent] {
        &self.recent
    }
}
