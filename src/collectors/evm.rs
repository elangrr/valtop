use crate::config::ValidatorConfig;
use crate::model::{ChainKind, HealthStatus, ValidatorSnapshot};
use chrono::Utc;
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Instant;

fn parse_hex_u128(val: &Value) -> Option<u128> {
    let raw = val.as_str()?.trim();
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))?;
    if hex.is_empty() {
        return None;
    }
    u128::from_str_radix(hex, 16).ok()
}

fn parse_hex_u64(val: &Value) -> Option<u64> {
    parse_hex_u128(val).and_then(|v| u64::try_from(v).ok())
}

fn parse_hex_u32(val: &Value) -> Option<u32> {
    parse_hex_u128(val).and_then(|v| u32::try_from(v).ok())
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

async fn rpc_call(client: &Client, url: &str, method: &str) -> Result<Value, String> {
    let payload = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": [],
        "id": 1
    });

    let resp = client
        .post(url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("{method} request to {url} failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("{method} returned HTTP {status}"));
    }

    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("{method} returned invalid JSON: {e}"))?;

    if let Some(err) = json.get("error").filter(|e| !e.is_null()) {
        return Err(format!("{method} RPC error: {err}"));
    }

    json.get("result")
        .cloned()
        .ok_or_else(|| format!("{method} response missing result field"))
}

async fn fetch_block_number(client: &Client, url: &str) -> Result<u64, String> {
    let result = rpc_call(client, url, "eth_blockNumber").await?;
    parse_hex_u64(&result)
        .ok_or_else(|| format!("eth_blockNumber returned invalid hex value: {result}"))
}

async fn fetch_chain_id(client: &Client, url: &str) -> Option<String> {
    let result = rpc_call(client, url, "eth_chainId").await.ok()?;
    parse_hex_u128(&result).map(|id| id.to_string())
}

async fn fetch_syncing(client: &Client, url: &str) -> Option<bool> {
    let result = rpc_call(client, url, "eth_syncing").await.ok()?;
    match result {
        Value::Bool(false) => Some(false),
        Value::Bool(true) | Value::Object(_) => Some(true),
        _ => None,
    }
}

async fn fetch_peer_count(client: &Client, url: &str) -> Option<u32> {
    let result = rpc_call(client, url, "net_peerCount").await.ok()?;
    parse_hex_u32(&result)
}

async fn fetch_gas_price_gwei(client: &Client, url: &str) -> Option<f64> {
    let result = rpc_call(client, url, "eth_gasPrice").await.ok()?;
    parse_hex_u128(&result).map(|wei| wei as f64 / 1e9)
}

pub async fn collect(client: &Client, cfg: &ValidatorConfig) -> ValidatorSnapshot {
    let started = Instant::now();
    let block_height = match fetch_block_number(client, &cfg.rpc_url).await {
        Ok(height) => height,
        Err(err) => {
            return ValidatorSnapshot::offline(
                cfg.name.clone(),
                ChainKind::Evm,
                cfg.rpc_url.clone(),
                err,
            );
        }
    };
    let rpc_latency_ms = started.elapsed().as_millis() as u64;

    let (chain_id, catching_up, peers, gas_price_gwei, reference_height) = tokio::join!(
        fetch_chain_id(client, &cfg.rpc_url),
        fetch_syncing(client, &cfg.rpc_url),
        fetch_peer_count(client, &cfg.rpc_url),
        fetch_gas_price_gwei(client, &cfg.rpc_url),
        async {
            match cfg.reference_rpc_url.as_deref() {
                Some(ref_url) => fetch_block_number(client, ref_url).await.ok(),
                None => None,
            }
        }
    );

    let sync_lag = reference_height.map(|ref_h| compute_lag(ref_h, block_height));
    let signing_history = build_signing_history(catching_up, sync_lag);
    let status = if catching_up == Some(true) {
        HealthStatus::Warning
    } else {
        HealthStatus::Healthy
    };

    ValidatorSnapshot {
        name: cfg.name.clone(),
        chain: ChainKind::Evm,
        chain_id,
        moniker: None,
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
        voting_power: None,
        commission_pct: None,
        rpc_latency_ms: Some(rpc_latency_ms),
        gas_price_gwei,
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
    use wiremock::matchers::{body_partial_json, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_cfg(rpc_url: String, reference_rpc_url: Option<String>) -> ValidatorConfig {
        ValidatorConfig {
            name: "eth-node".to_string(),
            chain: ChainKind::Evm,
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
    async fn collects_healthy_evm_node_with_reference_lag() {
        let node_server = MockServer::start().await;
        let ref_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_blockNumber" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x1406f40"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_chainId" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0xa4b1"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_syncing" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": false
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "net_peerCount" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x19"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_gasPrice" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x3b9aca00"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_blockNumber" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x1406f42"
            })))
            .mount(&ref_server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(node_server.uri(), Some(ref_server.uri()));
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.chain, ChainKind::Evm);
        assert_eq!(snap.status, HealthStatus::Healthy);
        assert_eq!(snap.block_height, Some(0x140_6f40));
        assert_eq!(snap.reference_height, Some(0x140_6f42));
        assert_eq!(snap.sync_lag, Some(2));
        assert_eq!(snap.chain_id.as_deref(), Some("42161"));
        assert_eq!(snap.catching_up, Some(false));
        assert_eq!(snap.peers, Some(25));
        assert!((snap.gas_price_gwei.unwrap() - 1.0).abs() < 1e-9);
        assert!(snap.rpc_latency_ms.is_some());
        assert_eq!(snap.signing_history, vec![100; 12]);
        assert!(snap.error.is_none());
    }

    #[tokio::test]
    async fn collects_syncing_node_and_tolerates_unsupported_optional_methods() {
        let node_server = MockServer::start().await;
        let ref_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_blockNumber" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x100"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_chainId" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x1"
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_syncing" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "startingBlock": "0x0",
                    "currentBlock": "0x100",
                    "highestBlock": "0x120"
                }
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "net_peerCount" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32601, "message": "Method not found" }
            })))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_gasPrice" })))
            .respond_with(ResponseTemplate::new(500))
            .mount(&node_server)
            .await;

        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "eth_blockNumber" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0x120"
            })))
            .mount(&ref_server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(node_server.uri(), Some(ref_server.uri()));
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.status, HealthStatus::Warning);
        assert_eq!(snap.chain_id.as_deref(), Some("1"));
        assert_eq!(snap.block_height, Some(256));
        assert_eq!(snap.reference_height, Some(288));
        assert_eq!(snap.sync_lag, Some(32));
        assert_eq!(snap.catching_up, Some(true));
        assert_eq!(snap.peers, None);
        assert_eq!(snap.gas_price_gwei, None);
        assert_eq!(snap.signing_history.len(), 12);
        assert!(snap.signing_history.iter().all(|&v| v < 100));
        assert!(snap.error.is_none());
    }

    #[tokio::test]
    async fn handles_offline_and_malformed_responses_without_panicking() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(502))
            .mount(&server)
            .await;

        let client = Client::new();
        let cfg = make_cfg(server.uri(), None);
        let snap = collect(&client, &cfg).await;
        assert_eq!(snap.status, HealthStatus::Offline);
        assert!(snap.block_height.is_none());
        assert!(snap.error.is_some());

        let bad_json_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not-json"))
            .mount(&bad_json_server)
            .await;

        let bad_snap = collect(&client, &make_cfg(bad_json_server.uri(), None)).await;
        assert_eq!(bad_snap.status, HealthStatus::Offline);
        assert!(bad_snap.block_height.is_none());
        assert!(bad_snap.error.is_some());

        let bad_hex_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": "0xzzzz"
            })))
            .mount(&bad_hex_server)
            .await;

        let bad_hex_snap = collect(&client, &make_cfg(bad_hex_server.uri(), None)).await;
        assert_eq!(bad_hex_snap.status, HealthStatus::Offline);
        assert!(bad_hex_snap.block_height.is_none());
        assert!(bad_hex_snap.error.is_some());
    }
}
