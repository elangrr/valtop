use crate::config::ValidatorConfig;
use crate::model::{ChainKind, HealthStatus, ValidatorSnapshot};
use chrono::Utc;
use reqwest::Client;
use serde_json::Value;
use std::time::Instant;

fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

fn parse_u64(val: &Value) -> Option<u64> {
    match val {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn parse_u32(val: &Value) -> Option<u32> {
    match val {
        Value::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}

fn parse_bool(val: &Value) -> Option<bool> {
    match val {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn parse_string_or_num(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn compute_lag(reference_height: u64, block_height: u64) -> i64 {
    let diff = reference_height as i128 - block_height as i128;
    diff.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn build_signing_history(catching_up: Option<bool>, sync_lag: Option<i64>) -> Vec<u64> {
    let score = if catching_up == Some(true) {
        match sync_lag {
            Some(lag) if lag > 0 => 80u64.saturating_sub((lag as u64).min(70)),
            _ => 50,
        }
    } else {
        match sync_lag {
            Some(lag) if lag > 2 => 100u64.saturating_sub((lag as u64).min(90)),
            _ => 100,
        }
    };
    vec![score; 12]
}

async fn fetch_json(client: &Client, url: &str) -> Result<Value, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("GET {url} failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("GET {url} returned HTTP {status}"));
    }

    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid JSON from {url}: {e}"))?;

    if let Some(err) = json.get("error").filter(|e| !e.is_null()) {
        return Err(format!("RPC error from {url}: {err}"));
    }

    Ok(json)
}

async fn fetch_peers(client: &Client, rpc_url: &str) -> Option<u32> {
    let url = join_url(rpc_url, "net_info");
    let json = fetch_json(client, &url).await.ok()?;
    let body = json.get("result").unwrap_or(&json);
    body.get("n_peers").and_then(parse_u32)
}

async fn fetch_reference_height(client: &Client, reference_rpc_url: &str) -> Option<u64> {
    let url = join_url(reference_rpc_url, "status");
    let json = fetch_json(client, &url).await.ok()?;
    let body = json.get("result").unwrap_or(&json);
    body.pointer("/sync_info/latest_block_height")
        .and_then(parse_u64)
}

pub async fn collect(client: &Client, cfg: &ValidatorConfig) -> ValidatorSnapshot {
    let status_url = join_url(&cfg.rpc_url, "status");
    let started = Instant::now();
    let status_json = match fetch_json(client, &status_url).await {
        Ok(v) => v,
        Err(err) => {
            return ValidatorSnapshot::offline(
                cfg.name.clone(),
                ChainKind::Gno,
                cfg.rpc_url.clone(),
                err,
            );
        }
    };
    let rpc_latency_ms = started.elapsed().as_millis() as u64;

    let body = status_json.get("result").unwrap_or(&status_json);

    let Some(block_height) = body
        .pointer("/sync_info/latest_block_height")
        .and_then(parse_u64)
    else {
        return ValidatorSnapshot::offline(
            cfg.name.clone(),
            ChainKind::Gno,
            cfg.rpc_url.clone(),
            "missing or invalid sync_info.latest_block_height in /status response".to_string(),
        );
    };

    let chain_id = body
        .pointer("/node_info/network")
        .and_then(parse_string_or_num);
    let moniker = body
        .pointer("/node_info/moniker")
        .and_then(parse_string_or_num);
    let catching_up = body.pointer("/sync_info/catching_up").and_then(parse_bool);
    let voting_power = body
        .pointer("/validator_info/voting_power")
        .and_then(parse_string_or_num);

    let (peers, reference_height) = tokio::join!(fetch_peers(client, &cfg.rpc_url), async {
        match cfg.reference_rpc_url.as_deref() {
            Some(ref_url) => fetch_reference_height(client, ref_url).await,
            None => None,
        }
    });

    let sync_lag = reference_height.map(|ref_h| compute_lag(ref_h, block_height));
    let signing_history = build_signing_history(catching_up, sync_lag);
    let status = if catching_up == Some(true) {
        HealthStatus::Warning
    } else {
        HealthStatus::Healthy
    };

    ValidatorSnapshot {
        name: cfg.name.clone(),
        chain: ChainKind::Gno,
        chain_id,
        moniker,
        endpoint: cfg.rpc_url.clone(),
        status,
        block_height: Some(block_height),
        reference_height,
        sync_lag,
        catching_up,
        peers,
        missed_blocks: None,
        signing_window: None,
        uptime_pct: None,
        jailed: None,
        tombstoned: None,
        voting_power,
        commission_pct: None,
        rpc_latency_ms: Some(rpc_latency_ms),
        gas_price_gwei: None,
        proposals: Vec::new(),
        upcoming_upgrade: None,
        signing_history,
        error: None,
        checked_at: Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::evaluate_health;
    use crate::config::ThresholdsConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_cfg(rpc_url: String, reference_rpc_url: Option<String>) -> ValidatorConfig {
        ValidatorConfig {
            name: "gno-val".to_string(),
            chain: ChainKind::Gno,
            rpc_url,
            rest_url: None,
            reference_rpc_url,
            valoper_address: None,
            valcons_address: None,
            account_address: None,
            min_peers: None,
            max_sync_lag: None,
        }
    }

    #[tokio::test]
    async fn collects_healthy_node_with_reference_lag() {
        let node_server = MockServer::start().await;
        let ref_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": "",
                "result": {
                    "node_info": {
                        "network": "test5",
                        "moniker": "gno-validator-01"
                    },
                    "sync_info": {
                        "latest_block_height": "123450",
                        "catching_up": false
                    },
                    "validator_info": {
                        "voting_power": "10"
                    }
                }
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/net_info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": "",
                "result": {
                    "n_peers": "18"
                }
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": "",
                "result": {
                    "sync_info": {
                        "latest_block_height": 123452
                    }
                }
            })))
            .mount(&ref_server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(format!("{}/", node_server.uri()), Some(ref_server.uri()));
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.chain, ChainKind::Gno);
        assert_eq!(snap.status, HealthStatus::Healthy);
        assert_eq!(snap.chain_id.as_deref(), Some("test5"));
        assert_eq!(snap.moniker.as_deref(), Some("gno-validator-01"));
        assert_eq!(snap.block_height, Some(123_450));
        assert_eq!(snap.reference_height, Some(123_452));
        assert_eq!(snap.sync_lag, Some(2));
        assert_eq!(snap.catching_up, Some(false));
        assert_eq!(snap.peers, Some(18));
        assert_eq!(snap.voting_power.as_deref(), Some("10"));
        assert!(snap.rpc_latency_ms.is_some());
        assert_eq!(snap.signing_history, vec![100; 12]);
        assert!(snap.error.is_none());
    }

    #[tokio::test]
    async fn collects_catching_up_behind_node_with_numeric_fields() {
        let node_server = MockServer::start().await;
        let ref_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": {
                    "node_info": {
                        "network": "portal-loop",
                        "moniker": "syncing-gno"
                    },
                    "sync_info": {
                        "latest_block_height": 50000,
                        "catching_up": true
                    },
                    "validator_info": {
                        "voting_power": 0
                    }
                }
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/net_info"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&node_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": {
                    "sync_info": {
                        "latest_block_height": "50040"
                    }
                }
            })))
            .mount(&ref_server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(node_server.uri(), Some(ref_server.uri()));
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.status, HealthStatus::Warning);
        assert_eq!(snap.block_height, Some(50_000));
        assert_eq!(snap.reference_height, Some(50_040));
        assert_eq!(snap.sync_lag, Some(40));
        assert_eq!(snap.catching_up, Some(true));
        assert_eq!(snap.peers, None);
        assert_eq!(snap.voting_power.as_deref(), Some("0"));
        assert_eq!(snap.signing_history.len(), 12);
        assert!(snap.signing_history.iter().all(|&v| v < 100));
        assert!(snap.error.is_none());
    }

    #[tokio::test]
    async fn handles_offline_and_malformed_responses_without_panicking() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(server.uri(), None);
        let snap = collect(&client, &cfg).await;
        assert_eq!(snap.status, HealthStatus::Offline);
        assert!(snap.block_height.is_none());
        assert!(snap.error.is_some());

        let bad_json_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{not valid json"))
            .mount(&bad_json_server)
            .await;

        let bad_cfg = make_cfg(bad_json_server.uri(), None);
        let bad_snap = collect(&client, &bad_cfg).await;
        assert_eq!(bad_snap.status, HealthStatus::Offline);
        assert!(bad_snap.block_height.is_none());
        assert!(bad_snap.error.is_some());

        let missing_height_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": {
                    "node_info": { "network": "test5" },
                    "sync_info": { "latest_block_height": "not-a-number" }
                }
            })))
            .mount(&missing_height_server)
            .await;

        let missing_cfg = make_cfg(missing_height_server.uri(), None);
        let missing_snap = collect(&client, &missing_cfg).await;
        assert_eq!(missing_snap.status, HealthStatus::Offline);
        assert!(missing_snap.block_height.is_none());
        assert!(missing_snap.error.is_some());
    }
}
