use crate::config::{resolve_env_value, AlertsConfig, ThresholdsConfig};
use crate::model::{AlertEvent, AlertSeverity, HealthStatus, HostMetrics, ValidatorSnapshot};
use chrono::{DateTime, Duration, Utc};
use reqwest::Client;
use serde_json::json;
use std::collections::{BTreeMap, HashSet};

const MAX_RECENT_ALERTS: usize = 100;
const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";

#[derive(Debug, Clone)]
struct ActiveAlert {
    target: String,
    rule: String,
    severity: AlertSeverity,
    last_notified: DateTime<Utc>,
}

/// Evaluates validator and host alert rules with deduplication, cooldowns,
/// severity escalation, recovery notifications, and async webhook dispatch.
pub struct AlertEngine {
    config: AlertsConfig,
    thresholds: ThresholdsConfig,
    active: BTreeMap<String, ActiveAlert>,
    /// Most recent alert events, stored newest-first and capped at 100 entries.
    recent: Vec<AlertEvent>,
    seq: u64,
}

impl AlertEngine {
    pub fn new(config: AlertsConfig, thresholds: ThresholdsConfig) -> Self {
        Self {
            config,
            thresholds,
            active: BTreeMap::new(),
            recent: Vec::new(),
            seq: 0,
        }
    }

    /// Evaluates all validator and host rules against the current snapshots,
    /// updating active alert state and returning newly emitted events (including
    /// escalations, post-cooldown re-fires, and recoveries).
    pub fn evaluate(
        &mut self,
        validators: &[ValidatorSnapshot],
        host: &HostMetrics,
        now: DateTime<Utc>,
    ) -> Vec<AlertEvent> {
        let mut candidates: Vec<(String, String, AlertSeverity, String)> = Vec::new();

        for v in validators {
            self.evaluate_validator(v, &mut candidates);
        }
        self.evaluate_host(host, &mut candidates);

        let mut firing_keys: HashSet<String> = HashSet::with_capacity(candidates.len());
        let mut emitted: Vec<AlertEvent> = Vec::new();
        let cooldown = Duration::seconds(self.config.cooldown_secs as i64);

        for (target, rule, severity, message) in candidates {
            let key = format!("{target}:{rule}");
            firing_keys.insert(key.clone());

            let should_emit = match self.active.get_mut(&key) {
                None => {
                    self.active.insert(
                        key.clone(),
                        ActiveAlert {
                            target: target.clone(),
                            rule: rule.clone(),
                            severity,
                            last_notified: now,
                        },
                    );
                    true
                }
                Some(existing) => {
                    let escalated = severity_rank(severity) > severity_rank(existing.severity);
                    let cooldown_elapsed =
                        now.signed_duration_since(existing.last_notified) >= cooldown;

                    if escalated || cooldown_elapsed {
                        existing.severity = severity;
                        existing.last_notified = now;
                        true
                    } else {
                        existing.severity = severity;
                        false
                    }
                }
            };

            if should_emit {
                emitted.push(self.make_event(target, rule, severity, message, now));
            }
        }

        // Check for cleared conditions and emit recovery notifications if configured.
        let cleared_keys: Vec<String> = self
            .active
            .keys()
            .filter(|k| !firing_keys.contains(*k))
            .cloned()
            .collect();

        for key in cleared_keys {
            if let Some(prev) = self.active.remove(&key) {
                if self.config.notify_on_recovery {
                    let message = format!(
                        "{} recovered from {} ({})",
                        prev.target, prev.rule, prev.severity
                    );
                    emitted.push(self.make_event(
                        prev.target,
                        prev.rule,
                        AlertSeverity::Recovery,
                        message,
                        now,
                    ));
                }
            }
        }

        // Record emitted events newest-first, capped at MAX_RECENT_ALERTS.
        if !emitted.is_empty() {
            for event in emitted.iter().rev() {
                self.recent.insert(0, event.clone());
            }
            self.recent.truncate(MAX_RECENT_ALERTS);
        }

        emitted
    }

    /// Dispatches alert events to all enabled channels (Telegram, Discord, generic
    /// webhook). Never panics on network or configuration errors; returns a list
    /// of human-readable error strings for any failed deliveries.
    pub async fn dispatch(&self, client: &Client, events: &[AlertEvent]) -> Vec<String> {
        if !self.config.enabled || events.is_empty() {
            return Vec::new();
        }

        let mut errors = Vec::new();

        if let Some(tg) = &self.config.telegram {
            match (
                resolve_env_value(&tg.bot_token),
                resolve_env_value(&tg.chat_id),
            ) {
                (Ok(token), Ok(chat_id)) => {
                    let base = tg
                        .api_base_url
                        .as_deref()
                        .unwrap_or(DEFAULT_TELEGRAM_API_BASE)
                        .trim_end_matches('/');
                    let url = format!("{base}/bot{token}/sendMessage");

                    for event in events {
                        let payload = json!({
                            "chat_id": chat_id,
                            "text": format_event_text(event),
                        });
                        match client.post(&url).json(&payload).send().await {
                            Ok(resp) if resp.status().is_success() => {}
                            Ok(resp) => {
                                let status = resp.status();
                                let body = resp.text().await.unwrap_or_default();
                                errors.push(format!(
                                    "telegram delivery failed for {} ({}): HTTP {} {}",
                                    event.target,
                                    event.rule,
                                    status,
                                    body.trim()
                                ));
                            }
                            Err(err) => {
                                errors.push(format!(
                                    "telegram delivery error for {} ({}): {}",
                                    event.target, event.rule, err
                                ));
                            }
                        }
                    }
                }
                (Err(err), _) => errors.push(format!("telegram bot_token error: {err}")),
                (_, Err(err)) => errors.push(format!("telegram chat_id error: {err}")),
            }
        }

        if let Some(discord) = &self.config.discord {
            match resolve_env_value(&discord.webhook_url) {
                Ok(webhook_url) => {
                    for event in events {
                        let payload = json!({
                            "content": format_event_text(event),
                        });
                        match client.post(&webhook_url).json(&payload).send().await {
                            Ok(resp) if resp.status().is_success() => {}
                            Ok(resp) => {
                                let status = resp.status();
                                let body = resp.text().await.unwrap_or_default();
                                errors.push(format!(
                                    "discord delivery failed for {} ({}): HTTP {} {}",
                                    event.target,
                                    event.rule,
                                    status,
                                    body.trim()
                                ));
                            }
                            Err(err) => {
                                errors.push(format!(
                                    "discord delivery error for {} ({}): {}",
                                    event.target, event.rule, err
                                ));
                            }
                        }
                    }
                }
                Err(err) => errors.push(format!("discord webhook_url error: {err}")),
            }
        }

        if let Some(webhook) = &self.config.webhook {
            let resolved_url = resolve_env_value(&webhook.url);
            let resolved_token = webhook
                .bearer_token
                .as_deref()
                .map(resolve_env_value)
                .transpose();

            match (resolved_url, resolved_token) {
                (Ok(url), Ok(token)) => {
                    for event in events {
                        let mut req = client.post(&url).json(event);
                        if let Some(ref tok) = token {
                            req = req.bearer_auth(tok);
                        }
                        match req.send().await {
                            Ok(resp) if resp.status().is_success() => {}
                            Ok(resp) => {
                                let status = resp.status();
                                let body = resp.text().await.unwrap_or_default();
                                errors.push(format!(
                                    "webhook delivery failed for {} ({}): HTTP {} {}",
                                    event.target,
                                    event.rule,
                                    status,
                                    body.trim()
                                ));
                            }
                            Err(err) => {
                                errors.push(format!(
                                    "webhook delivery error for {} ({}): {}",
                                    event.target, event.rule, err
                                ));
                            }
                        }
                    }
                }
                (Err(err), _) => errors.push(format!("webhook url error: {err}")),
                (_, Err(err)) => errors.push(format!("webhook bearer_token error: {err}")),
            }
        }

        errors
    }

    /// Returns the most recent alert events (newest first, up to 100 entries).
    pub fn recent_alerts(&self) -> &[AlertEvent] {
        &self.recent
    }

    fn evaluate_validator(
        &self,
        v: &ValidatorSnapshot,
        out: &mut Vec<(String, String, AlertSeverity, String)>,
    ) {
        let target = &v.name;

        // 1. node_down
        if v.status == HealthStatus::Offline {
            let detail = v
                .error
                .as_deref()
                .unwrap_or("validator endpoint unreachable");
            out.push((
                target.clone(),
                "node_down".to_string(),
                AlertSeverity::Critical,
                format!("{} is offline: {}", target, detail),
            ));
        }

        // 2. jailed / tombstoned
        if v.tombstoned == Some(true) {
            out.push((
                target.clone(),
                "jailed".to_string(),
                AlertSeverity::Critical,
                format!("{} is tombstoned", target),
            ));
        } else if v.jailed == Some(true) {
            out.push((
                target.clone(),
                "jailed".to_string(),
                AlertSeverity::Critical,
                format!("{} is jailed", target),
            ));
        }

        // 3. missed_blocks
        if let Some(missed) = v.missed_blocks {
            if missed >= self.thresholds.missed_blocks_crit {
                out.push((
                    target.clone(),
                    "missed_blocks".to_string(),
                    AlertSeverity::Critical,
                    format!(
                        "{} missed {} blocks (critical threshold: {})",
                        target, missed, self.thresholds.missed_blocks_crit
                    ),
                ));
            } else if missed >= self.thresholds.missed_blocks_warn {
                out.push((
                    target.clone(),
                    "missed_blocks".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "{} missed {} blocks (warning threshold: {})",
                        target, missed, self.thresholds.missed_blocks_warn
                    ),
                ));
            }
        }

        // 4. sync_lag
        if let Some(lag) = v.sync_lag {
            let crit_lag = self.thresholds.max_sync_lag.saturating_mul(5);
            if lag > crit_lag {
                out.push((
                    target.clone(),
                    "sync_lag".to_string(),
                    AlertSeverity::Critical,
                    format!(
                        "{} is {} blocks behind reference (critical threshold: >{})",
                        target, lag, crit_lag
                    ),
                ));
            } else if lag > self.thresholds.max_sync_lag {
                out.push((
                    target.clone(),
                    "sync_lag".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "{} is {} blocks behind reference (warning threshold: >{})",
                        target, lag, self.thresholds.max_sync_lag
                    ),
                ));
            }
        }

        // 5. low_peers
        if let Some(peers) = v.peers {
            if peers == 0 {
                out.push((
                    target.clone(),
                    "low_peers".to_string(),
                    AlertSeverity::Critical,
                    format!("{} has 0 connected peers", target),
                ));
            } else if peers < self.thresholds.min_peers {
                out.push((
                    target.clone(),
                    "low_peers".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "{} has only {} peers (minimum: {})",
                        target, peers, self.thresholds.min_peers
                    ),
                ));
            }
        }

        // 6. upgrade_soon
        if let Some(upgrade) = &v.upcoming_upgrade {
            if upgrade.blocks_remaining > 0
                && upgrade.blocks_remaining <= self.thresholds.upgrade_warn_blocks
            {
                out.push((
                    target.clone(),
                    "upgrade_soon".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "{} upgrade '{}' at height {} in {} blocks",
                        target, upgrade.name, upgrade.height, upgrade.blocks_remaining
                    ),
                ));
            }
        }
    }

    fn evaluate_host(
        &self,
        host: &HostMetrics,
        out: &mut Vec<(String, String, AlertSeverity, String)>,
    ) {
        let target = if host.hostname.trim().is_empty() {
            "host".to_string()
        } else {
            host.hostname.clone()
        };

        if host.cpu_usage_pct > 0.0 && host.cpu_usage_pct >= self.thresholds.host_cpu_warn_pct {
            out.push((
                target.clone(),
                "host_cpu".to_string(),
                AlertSeverity::Warning,
                format!(
                    "host {} CPU usage at {:.1}% (threshold: {:.1}%)",
                    target, host.cpu_usage_pct, self.thresholds.host_cpu_warn_pct
                ),
            ));
        }

        if host.memory_total_bytes > 0 {
            let mem_pct = host.memory_pct();
            if mem_pct >= self.thresholds.host_mem_warn_pct {
                out.push((
                    target.clone(),
                    "host_mem".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "host {} memory usage at {:.1}% (threshold: {:.1}%)",
                        target, mem_pct, self.thresholds.host_mem_warn_pct
                    ),
                ));
            }
        }

        if host.disk_total_bytes > 0 {
            let disk_pct = host.disk_pct();
            if disk_pct >= self.thresholds.host_disk_warn_pct {
                out.push((
                    target,
                    "host_disk".to_string(),
                    AlertSeverity::Warning,
                    format!(
                        "host disk usage at {:.1}% (threshold: {:.1}%)",
                        disk_pct, self.thresholds.host_disk_warn_pct
                    ),
                ));
            }
        }
    }

    fn make_event(
        &mut self,
        target: String,
        rule: String,
        severity: AlertSeverity,
        message: String,
        timestamp: DateTime<Utc>,
    ) -> AlertEvent {
        self.seq += 1;
        AlertEvent {
            id: format!("{}:{}:{}", target, rule, self.seq),
            target,
            rule,
            severity,
            message,
            timestamp,
        }
    }
}

fn severity_rank(severity: AlertSeverity) -> u8 {
    match severity {
        AlertSeverity::Recovery => 0,
        AlertSeverity::Info => 1,
        AlertSeverity::Warning => 2,
        AlertSeverity::Critical => 3,
    }
}

fn format_event_text(event: &AlertEvent) -> String {
    format!(
        "[{}] {} ({}): {}",
        event.severity, event.target, event.rule, event.message
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DiscordConfig, TelegramConfig, WebhookConfig};
    use crate::model::{ChainKind, UpgradeInfo};
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn healthy_validator(name: &str) -> ValidatorSnapshot {
        ValidatorSnapshot {
            name: name.to_string(),
            chain: ChainKind::Cosmos,
            chain_id: Some("cosmoshub-4".to_string()),
            moniker: Some(name.to_string()),
            endpoint: "http://127.0.0.1:26657".to_string(),
            status: HealthStatus::Healthy,
            block_height: Some(1_000_000),
            reference_height: Some(1_000_000),
            sync_lag: Some(0),
            catching_up: Some(false),
            peers: Some(25),
            missed_blocks: Some(0),
            signing_window: Some(10_000),
            uptime_pct: Some(100.0),
            jailed: Some(false),
            tombstoned: Some(false),
            voting_power: Some("1000".to_string()),
            commission_pct: Some(5.0),
            rpc_latency_ms: Some(15),
            gas_price_gwei: None,
            proposals: Vec::new(),
            upcoming_upgrade: None,
            signing_history: Vec::new(),
            error: None,
            checked_at: Utc::now(),
        }
    }

    fn healthy_host() -> HostMetrics {
        HostMetrics {
            hostname: "val-node-1".to_string(),
            cpu_usage_pct: 20.0,
            memory_used_bytes: 4_000,
            memory_total_bytes: 10_000,
            disk_used_bytes: 3_000,
            disk_total_bytes: 10_000,
            uptime_secs: 3600,
            load_avg_1m: 0.5,
        }
    }

    #[test]
    fn fires_all_validator_and_host_rules() {
        let mut engine = AlertEngine::new(AlertsConfig::default(), ThresholdsConfig::default());
        let now = Utc::now();

        let mut v_down = ValidatorSnapshot::offline(
            "cosmos-down".into(),
            ChainKind::Cosmos,
            "http://127.0.0.1:26657".into(),
            "connection refused".into(),
        );
        v_down.jailed = Some(true);

        let mut v_issues = healthy_validator("cosmos-issues");
        v_issues.missed_blocks = Some(25); // >= 20 warn, < 100 crit
        v_issues.sync_lag = Some(60); // > 10 * 5 = 50 crit
        v_issues.peers = Some(2); // < 5 warn
        v_issues.upcoming_upgrade = Some(UpgradeInfo {
            name: "v19".into(),
            height: 1_005_000,
            blocks_remaining: 5_000, // <= 10_000
            estimated_time: None,
        });

        let mut host = healthy_host();
        host.disk_used_bytes = 9_000; // 90% >= 85%

        let events = engine.evaluate(&[v_down, v_issues], &host, now);

        let find = |target: &str, rule: &str| {
            events
                .iter()
                .find(|e| e.target == target && e.rule == rule)
                .cloned()
        };

        assert_eq!(
            find("cosmos-down", "node_down").unwrap().severity,
            AlertSeverity::Critical
        );
        assert_eq!(
            find("cosmos-down", "jailed").unwrap().severity,
            AlertSeverity::Critical
        );
        assert_eq!(
            find("cosmos-issues", "missed_blocks").unwrap().severity,
            AlertSeverity::Warning
        );
        assert_eq!(
            find("cosmos-issues", "sync_lag").unwrap().severity,
            AlertSeverity::Critical
        );
        assert_eq!(
            find("cosmos-issues", "low_peers").unwrap().severity,
            AlertSeverity::Warning
        );
        assert_eq!(
            find("cosmos-issues", "upgrade_soon").unwrap().severity,
            AlertSeverity::Warning
        );
        assert_eq!(
            find("val-node-1", "host_disk").unwrap().severity,
            AlertSeverity::Warning
        );
        assert_eq!(engine.recent_alerts().len(), events.len());
    }

    #[test]
    fn cooldown_suppresses_and_refires_after_expiry() {
        let cfg = AlertsConfig {
            cooldown_secs: 300,
            ..Default::default()
        };
        let mut engine = AlertEngine::new(cfg, ThresholdsConfig::default());

        let t0 = Utc::now();
        let mut v = healthy_validator("val1");
        v.peers = Some(2); // low_peers Warning
        let host = healthy_host();

        let e1 = engine.evaluate(&[v.clone()], &host, t0);
        assert_eq!(e1.len(), 1);
        assert_eq!(e1[0].rule, "low_peers");

        // Within cooldown: suppressed.
        let e2 = engine.evaluate(&[v.clone()], &host, t0 + Duration::seconds(120));
        assert!(e2.is_empty());

        // After cooldown: re-fires.
        let e3 = engine.evaluate(&[v], &host, t0 + Duration::seconds(300));
        assert_eq!(e3.len(), 1);
        assert_eq!(e3[0].rule, "low_peers");
        assert_eq!(engine.recent_alerts().len(), 2);
    }

    #[test]
    fn severity_escalation_bypasses_cooldown() {
        let cfg = AlertsConfig {
            cooldown_secs: 600,
            ..Default::default()
        };
        let mut engine = AlertEngine::new(cfg, ThresholdsConfig::default());

        let t0 = Utc::now();
        let host = healthy_host();

        let mut v = healthy_validator("val1");
        v.missed_blocks = Some(25); // Warning
        let e1 = engine.evaluate(&[v.clone()], &host, t0);
        assert_eq!(e1.len(), 1);
        assert_eq!(e1[0].severity, AlertSeverity::Warning);

        // Escalate to Critical 10 seconds later (well within 600s cooldown).
        v.missed_blocks = Some(120); // Critical
        let e2 = engine.evaluate(&[v.clone()], &host, t0 + Duration::seconds(10));
        assert_eq!(e2.len(), 1);
        assert_eq!(e2[0].rule, "missed_blocks");
        assert_eq!(e2[0].severity, AlertSeverity::Critical);

        // Staying Critical within cooldown is suppressed.
        let e3 = engine.evaluate(&[v], &host, t0 + Duration::seconds(20));
        assert!(e3.is_empty());
    }

    #[test]
    fn recovery_emits_when_condition_clears() {
        let cfg = AlertsConfig {
            notify_on_recovery: true,
            ..Default::default()
        };
        let mut engine = AlertEngine::new(cfg, ThresholdsConfig::default());

        let t0 = Utc::now();
        let host = healthy_host();

        let mut v = healthy_validator("val1");
        v.peers = Some(0); // Critical
        let e1 = engine.evaluate(&[v.clone()], &host, t0);
        assert_eq!(e1.len(), 1);
        assert_eq!(e1[0].severity, AlertSeverity::Critical);

        // Peers recover.
        v.peers = Some(15);
        let e2 = engine.evaluate(&[v.clone()], &host, t0 + Duration::seconds(30));
        assert_eq!(e2.len(), 1);
        assert_eq!(e2[0].rule, "low_peers");
        assert_eq!(e2[0].severity, AlertSeverity::Recovery);

        // Subsequent healthy polls emit nothing.
        let e3 = engine.evaluate(&[v], &host, t0 + Duration::seconds(60));
        assert!(e3.is_empty());

        // Newest alert in recent_alerts is the Recovery event.
        assert_eq!(engine.recent_alerts()[0].severity, AlertSeverity::Recovery);
    }

    #[test]
    fn recent_alerts_capped_at_100() {
        let cfg = AlertsConfig {
            cooldown_secs: 0,
            ..Default::default()
        };
        let mut engine = AlertEngine::new(cfg, ThresholdsConfig::default());
        let host = healthy_host();
        let mut v = healthy_validator("val1");
        v.peers = Some(0);

        let base = Utc::now();
        for i in 0..120 {
            engine.evaluate(&[v.clone()], &host, base + Duration::seconds(i));
        }
        assert_eq!(engine.recent_alerts().len(), 100);
        // Newest first.
        assert!(engine.recent_alerts()[0].timestamp >= engine.recent_alerts()[99].timestamp);
    }

    #[tokio::test]
    async fn dispatch_telegram_discord_and_webhook_mocks() {
        let server = MockServer::start().await;

        let event = AlertEvent {
            id: "val1:node_down:1".into(),
            target: "val1".into(),
            rule: "node_down".into(),
            severity: AlertSeverity::Critical,
            message: "val1 is offline: timeout".into(),
            timestamp: Utc::now(),
        };
        let expected_text = format_event_text(&event);

        Mock::given(method("POST"))
            .and(path("/botTEST_TOKEN/sendMessage"))
            .and(body_json(json!({
                "chat_id": "123456",
                "text": expected_text,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/discord-hook"))
            .and(body_json(json!({
                "content": expected_text,
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/generic-hook"))
            .and(header("authorization", "Bearer secret-bearer"))
            .and(body_json(&event))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let cfg = AlertsConfig {
            enabled: true,
            cooldown_secs: 300,
            notify_on_recovery: true,
            telegram: Some(TelegramConfig {
                bot_token: "TEST_TOKEN".into(),
                chat_id: "123456".into(),
                api_base_url: Some(server.uri()),
            }),
            discord: Some(DiscordConfig {
                webhook_url: format!("{}/discord-hook", server.uri()),
            }),
            webhook: Some(WebhookConfig {
                url: format!("{}/generic-hook", server.uri()),
                bearer_token: Some("secret-bearer".into()),
            }),
        };

        let engine = AlertEngine::new(cfg, ThresholdsConfig::default());
        let client = Client::new();
        let errors = engine.dispatch(&client, &[event]).await;

        assert!(errors.is_empty(), "expected no errors, got {:?}", errors);
    }

    #[tokio::test]
    async fn dispatch_disabled_does_not_send() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let cfg = AlertsConfig {
            enabled: false,
            webhook: Some(WebhookConfig {
                url: format!("{}/hook", server.uri()),
                bearer_token: None,
            }),
            ..Default::default()
        };

        let event = AlertEvent {
            id: "val1:node_down:1".into(),
            target: "val1".into(),
            rule: "node_down".into(),
            severity: AlertSeverity::Critical,
            message: "offline".into(),
            timestamp: Utc::now(),
        };

        let engine = AlertEngine::new(cfg, ThresholdsConfig::default());
        let client = Client::new();
        let errors = engine.dispatch(&client, &[event]).await;
        assert!(errors.is_empty());
    }

    #[tokio::test]
    async fn dispatch_collects_http_and_env_errors_without_panicking() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/fail-hook"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .expect(1)
            .mount(&server)
            .await;

        let cfg = AlertsConfig {
            enabled: true,
            telegram: Some(TelegramConfig {
                bot_token: "env:VALTOP_NONEXISTENT_TOKEN_FOR_TEST".into(),
                chat_id: "123".into(),
                api_base_url: Some(server.uri()),
            }),
            discord: None,
            webhook: Some(WebhookConfig {
                url: format!("{}/fail-hook", server.uri()),
                bearer_token: None,
            }),
            ..Default::default()
        };

        let event = AlertEvent {
            id: "val1:node_down:1".into(),
            target: "val1".into(),
            rule: "node_down".into(),
            severity: AlertSeverity::Critical,
            message: "offline".into(),
            timestamp: Utc::now(),
        };

        let engine = AlertEngine::new(cfg, ThresholdsConfig::default());
        let client = Client::new();
        let errors = engine.dispatch(&client, &[event]).await;
        assert_eq!(errors.len(), 2, "expected 2 errors, got {:?}", errors);
        assert!(errors[0].contains("telegram"));
        assert!(errors[1].contains("500"));
    }
}
