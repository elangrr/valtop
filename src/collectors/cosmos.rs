use crate::config::ValidatorConfig;
use crate::model::{ChainKind, HealthStatus, ProposalInfo, UpgradeInfo, ValidatorSnapshot};
use chrono::{DateTime, Datelike, Utc};
use futures::future::join_all;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::time::Instant;

const SIGNING_HISTORY_LEN: usize = 20;

/// Collect read-only health, staking, slashing, governance, and upgrade metrics
/// for a Cosmos SDK / CometBFT validator.
pub async fn collect(client: &Client, cfg: &ValidatorConfig) -> ValidatorSnapshot {
    let rpc_base = trim_trailing_slash(&cfg.rpc_url);

    // 1. Fetch /status and measure RPC latency.
    let status_url = format!("{rpc_base}/status");
    let start = Instant::now();
    let status_resp = client.get(&status_url).send().await;
    let rpc_latency_ms = start.elapsed().as_millis() as u64;

    let status_json = match status_resp {
        Ok(resp) => {
            if !resp.status().is_success() {
                return ValidatorSnapshot::offline(
                    cfg.name.clone(),
                    ChainKind::Cosmos,
                    cfg.rpc_url.clone(),
                    format!("RPC /status returned HTTP {}", resp.status().as_u16()),
                );
            }
            match resp.json::<Value>().await {
                Ok(v) => v,
                Err(e) => {
                    return ValidatorSnapshot::offline(
                        cfg.name.clone(),
                        ChainKind::Cosmos,
                        cfg.rpc_url.clone(),
                        format!("failed to parse RPC /status JSON: {e}"),
                    );
                }
            }
        }
        Err(e) => {
            return ValidatorSnapshot::offline(
                cfg.name.clone(),
                ChainKind::Cosmos,
                cfg.rpc_url.clone(),
                format!("RPC /status request failed: {e}"),
            );
        }
    };

    let parsed_status = match parse_rpc_status(&status_json) {
        Some(s) => s,
        None => {
            return ValidatorSnapshot::offline(
                cfg.name.clone(),
                ChainKind::Cosmos,
                cfg.rpc_url.clone(),
                "RPC /status response missing valid result.sync_info.latest_block_height"
                    .to_string(),
            );
        }
    };

    let block_height = parsed_status.latest_block_height;

    // 2. Run all best-effort follow-up calls concurrently (non-fatal if any fail).
    let net_info_fut = fetch_net_info(client, rpc_base);
    let ref_height_fut = async {
        match cfg.reference_rpc_url.as_deref() {
            Some(ref_url) if !ref_url.trim().is_empty() => {
                fetch_reference_height(client, trim_trailing_slash(ref_url)).await
            }
            _ => None,
        }
    };

    let rest_base = cfg
        .rest_url
        .as_deref()
        .map(trim_trailing_slash)
        .filter(|s| !s.is_empty());

    let staking_fut = async {
        match (rest_base, cfg.valoper_address.as_deref()) {
            (Some(base), Some(valoper)) if !valoper.trim().is_empty() => {
                fetch_staking_validator(client, base, valoper.trim()).await
            }
            _ => None,
        }
    };

    let slashing_info_fut = async {
        match (rest_base, cfg.valcons_address.as_deref()) {
            (Some(base), Some(valcons)) if !valcons.trim().is_empty() => {
                fetch_slashing_info(client, base, valcons.trim()).await
            }
            _ => None,
        }
    };

    let slashing_params_fut = async {
        match (rest_base, cfg.valcons_address.as_deref()) {
            (Some(base), Some(valcons)) if !valcons.trim().is_empty() => {
                fetch_slashing_params(client, base).await
            }
            _ => None,
        }
    };

    let gov_fut = async {
        match rest_base {
            Some(base) => {
                let account = cfg
                    .account_address
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                fetch_active_proposals(client, base, account).await
            }
            None => Vec::new(),
        }
    };

    let upgrade_fut = async {
        match rest_base {
            Some(base) => fetch_upgrade_plan(client, base, block_height).await,
            None => None,
        }
    };

    let (
        peers,
        reference_height,
        staking,
        slashing_info,
        signing_window,
        proposals,
        upcoming_upgrade,
    ) = tokio::join!(
        net_info_fut,
        ref_height_fut,
        staking_fut,
        slashing_info_fut,
        slashing_params_fut,
        gov_fut,
        upgrade_fut,
    );

    let sync_lag = reference_height.map(|ref_h| (ref_h as i64) - (block_height as i64));

    let mut moniker = parsed_status.moniker;
    let mut voting_power = parsed_status.voting_power;
    let mut jailed = None;
    let mut commission_pct = None;

    if let Some(st) = staking {
        if let Some(m) = st.moniker {
            moniker = Some(m);
        }
        if let Some(j) = st.jailed {
            jailed = Some(j);
        }
        if let Some(vp) = st.voting_power {
            voting_power = Some(vp);
        }
        if let Some(c) = st.commission_pct {
            commission_pct = Some(c);
        }
    }

    let missed_blocks = slashing_info.as_ref().and_then(|s| s.missed_blocks);
    let tombstoned = slashing_info.as_ref().and_then(|s| s.tombstoned);

    let (uptime_pct, signing_history) = match (missed_blocks, signing_window) {
        (Some(missed), Some(window)) if window > 0 => {
            let uptime = compute_uptime_pct(missed, window);
            let history = build_signing_history(uptime, missed);
            (Some(uptime), history)
        }
        _ => (None, Vec::new()),
    };

    ValidatorSnapshot {
        name: cfg.name.clone(),
        chain: ChainKind::Cosmos,
        chain_id: parsed_status.chain_id,
        moniker,
        endpoint: cfg.rpc_url.clone(),
        status: HealthStatus::Healthy,
        block_height: Some(block_height),
        reference_height,
        sync_lag,
        catching_up: parsed_status.catching_up,
        peers,
        missed_blocks,
        signing_window,
        uptime_pct,
        jailed,
        tombstoned,
        voting_power,
        commission_pct,
        rpc_latency_ms: Some(rpc_latency_ms),
        gas_price_gwei: None,
        proposals,
        upcoming_upgrade,
        signing_history,
        error: None,
        checked_at: Utc::now(),
    }
}

struct RpcStatus {
    chain_id: Option<String>,
    moniker: Option<String>,
    latest_block_height: u64,
    catching_up: Option<bool>,
    voting_power: Option<String>,
}

struct StakingInfo {
    moniker: Option<String>,
    jailed: Option<bool>,
    voting_power: Option<String>,
    commission_pct: Option<f64>,
}

struct SlashingInfo {
    missed_blocks: Option<u64>,
    tombstoned: Option<bool>,
}

fn trim_trailing_slash(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

fn parse_u64_value(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        Some(n)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<u64>().ok()
    } else {
        None
    }
}

fn parse_u32_value(v: &Value) -> Option<u32> {
    parse_u64_value(v).and_then(|n| u32::try_from(n).ok())
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_rpc_status(json: &Value) -> Option<RpcStatus> {
    let result = json.get("result")?;
    let sync_info = result.get("sync_info")?;
    let latest_block_height = sync_info
        .get("latest_block_height")
        .and_then(parse_u64_value)?;

    let catching_up = sync_info.get("catching_up").and_then(Value::as_bool);
    let node_info = result.get("node_info");
    let chain_id = non_empty_str(node_info.and_then(|n| n.get("network")));
    let moniker = non_empty_str(node_info.and_then(|n| n.get("moniker")));
    let voting_power = non_empty_str(
        result
            .get("validator_info")
            .and_then(|v| v.get("voting_power")),
    );

    Some(RpcStatus {
        chain_id,
        moniker,
        latest_block_height,
        catching_up,
        voting_power,
    })
}

async fn get_json(client: &Client, url: &str) -> Option<Value> {
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn fetch_net_info(client: &Client, rpc_base: &str) -> Option<u32> {
    let url = format!("{rpc_base}/net_info");
    let json = get_json(client, &url).await?;
    json.get("result")
        .and_then(|r| r.get("n_peers"))
        .and_then(parse_u32_value)
}

async fn fetch_reference_height(client: &Client, ref_rpc_base: &str) -> Option<u64> {
    let url = format!("{ref_rpc_base}/status");
    let json = get_json(client, &url).await?;
    parse_rpc_status(&json).map(|s| s.latest_block_height)
}

async fn fetch_staking_validator(
    client: &Client,
    rest_base: &str,
    valoper: &str,
) -> Option<StakingInfo> {
    let url = format!("{rest_base}/cosmos/staking/v1beta1/validators/{valoper}");
    let json = get_json(client, &url).await?;
    let validator = json.get("validator")?;

    let moniker = non_empty_str(validator.get("description").and_then(|d| d.get("moniker")));
    let jailed = validator.get("jailed").and_then(Value::as_bool);
    let voting_power = non_empty_str(validator.get("tokens"))
        .or_else(|| non_empty_str(validator.get("voting_power")));

    let commission_pct = validator
        .get("commission")
        .and_then(|c| c.get("commission_rates"))
        .and_then(|r| r.get("rate"))
        .and_then(Value::as_str)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|rate| rate * 100.0);

    Some(StakingInfo {
        moniker,
        jailed,
        voting_power,
        commission_pct,
    })
}

async fn fetch_slashing_info(
    client: &Client,
    rest_base: &str,
    valcons: &str,
) -> Option<SlashingInfo> {
    let url = format!("{rest_base}/cosmos/slashing/v1beta1/signing_infos/{valcons}");
    let json = get_json(client, &url).await?;
    let info = json.get("val_signing_info")?;

    let missed_blocks = info.get("missed_blocks_counter").and_then(parse_u64_value);
    let tombstoned = info.get("tombstoned").and_then(Value::as_bool);

    Some(SlashingInfo {
        missed_blocks,
        tombstoned,
    })
}

async fn fetch_slashing_params(client: &Client, rest_base: &str) -> Option<u64> {
    let url = format!("{rest_base}/cosmos/slashing/v1beta1/params");
    let json = get_json(client, &url).await?;
    json.get("params")
        .and_then(|p| p.get("signed_blocks_window"))
        .and_then(parse_u64_value)
}

fn compute_uptime_pct(missed_blocks: u64, signing_window: u64) -> f64 {
    if signing_window == 0 {
        return 0.0;
    }
    let signed = signing_window.saturating_sub(missed_blocks);
    ((signed as f64) / (signing_window as f64) * 100.0).clamp(0.0, 100.0)
}

fn build_signing_history(uptime_pct: f64, missed_blocks: u64) -> Vec<u64> {
    if missed_blocks == 0 || uptime_pct >= 100.0 {
        return vec![100; SIGNING_HISTORY_LEN];
    }

    let target = uptime_pct.round().clamp(0.0, 100.0) as u64;
    // Keep earlier buckets near 100% and taper the trailing buckets toward the current uptime
    // so the sparkline reflects recent dips while staying in 0..=100.
    let dip_buckets = ((100.0 - uptime_pct) / 5.0)
        .ceil()
        .clamp(1.0, SIGNING_HISTORY_LEN as f64) as usize;
    let stable_buckets = SIGNING_HISTORY_LEN.saturating_sub(dip_buckets);

    let mut history = Vec::with_capacity(SIGNING_HISTORY_LEN);
    history.resize(stable_buckets, 100);
    for idx in 0..dip_buckets {
        let progress = (idx + 1) as f64 / dip_buckets as f64;
        let sample = (100.0 - (100.0 - target as f64) * progress)
            .round()
            .clamp(0.0, 100.0) as u64;
        history.push(sample);
    }

    history
}

async fn fetch_active_proposals(
    client: &Client,
    rest_base: &str,
    account_address: Option<&str>,
) -> Vec<ProposalInfo> {
    let v1_url = format!(
        "{rest_base}/cosmos/gov/v1/proposals?proposal_status=PROPOSAL_STATUS_VOTING_PERIOD"
    );
    let (used_v1, json) = match get_json(client, &v1_url).await {
        Some(v) if v.get("proposals").and_then(Value::as_array).is_some() => (true, v),
        _ => {
            let v1beta1_url = format!("{rest_base}/cosmos/gov/v1beta1/proposals?proposal_status=2");
            match get_json(client, &v1beta1_url).await {
                Some(v) => (false, v),
                None => return Vec::new(),
            }
        }
    };

    let Some(items) = json.get("proposals").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut proposals: Vec<ProposalInfo> = items.iter().filter_map(parse_proposal).collect();

    if let Some(account) = account_address {
        let vote_futs = proposals.iter().map(|p| {
            let id = p.id.clone();
            async move { fetch_proposal_vote(client, rest_base, &id, account, used_v1).await }
        });
        let votes = join_all(vote_futs).await;
        for (proposal, voted) in proposals.iter_mut().zip(votes) {
            proposal.voted = voted;
        }
    }

    proposals
}

fn parse_proposal(item: &Value) -> Option<ProposalInfo> {
    let id = non_empty_str(item.get("id"))
        .or_else(|| non_empty_str(item.get("proposal_id")))
        .or_else(|| {
            item.get("id")
                .and_then(Value::as_u64)
                .map(|n| n.to_string())
        })
        .or_else(|| {
            item.get("proposal_id")
                .and_then(Value::as_u64)
                .map(|n| n.to_string())
        })?;

    let title = non_empty_str(item.get("title"))
        .or_else(|| non_empty_str(item.get("content").and_then(|c| c.get("title"))))
        .or_else(|| {
            non_empty_str(
                item.get("messages")
                    .and_then(Value::as_array)
                    .and_then(|msgs| msgs.first())
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.get("title")),
            )
        })
        .unwrap_or_else(|| format!("Proposal #{id}"));

    let status = non_empty_str(item.get("status"))
        .unwrap_or_else(|| "PROPOSAL_STATUS_VOTING_PERIOD".to_string());

    let voting_end_time = item
        .get("voting_end_time")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_utc);

    Some(ProposalInfo {
        id,
        title,
        status,
        voting_end_time,
        voted: None,
    })
}

async fn fetch_proposal_vote(
    client: &Client,
    rest_base: &str,
    proposal_id: &str,
    account: &str,
    use_v1: bool,
) -> Option<bool> {
    let primary_version = if use_v1 { "v1" } else { "v1beta1" };
    let url =
        format!("{rest_base}/cosmos/gov/{primary_version}/proposals/{proposal_id}/votes/{account}");
    let resp = client.get(&url).send().await.ok()?;
    match resp.status() {
        StatusCode::OK => Some(true),
        StatusCode::NOT_FOUND => Some(false),
        _ => None,
    }
}

async fn fetch_upgrade_plan(
    client: &Client,
    rest_base: &str,
    current_height: u64,
) -> Option<UpgradeInfo> {
    let url = format!("{rest_base}/cosmos/upgrade/v1beta1/current_plan");
    let json = get_json(client, &url).await?;
    let plan = json.get("plan")?;
    if plan.is_null() {
        return None;
    }

    let name = non_empty_str(plan.get("name"))?;
    let height = plan.get("height").and_then(parse_u64_value)?;
    if height == 0 {
        return None;
    }

    let blocks_remaining = (height as i64) - (current_height as i64);
    let estimated_time = plan
        .get("time")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339_utc)
        .filter(|dt| dt.year() > 1);

    Some(UpgradeInfo {
        name,
        height,
        blocks_remaining,
        estimated_time,
    })
}

fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::evaluate_health;
    use crate::config::ThresholdsConfig;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_validator_config(
        rpc_url: String,
        rest_url: Option<String>,
        reference_rpc_url: Option<String>,
    ) -> ValidatorConfig {
        ValidatorConfig {
            name: "cosmoshub-val".to_string(),
            chain: ChainKind::Cosmos,
            rpc_url,
            rest_url,
            reference_rpc_url,
            valoper_address: Some("cosmosvaloper1testoperator".to_string()),
            valcons_address: Some("cosmosvalcons1testconsensus".to_string()),
            account_address: Some("cosmos1testaccount".to_string()),
            min_peers: None,
            max_sync_lag: None,
        }
    }

    #[test]
    fn computes_uptime_and_signing_history() {
        assert!((compute_uptime_pct(0, 10_000) - 100.0).abs() < f64::EPSILON);
        assert!((compute_uptime_pct(500, 10_000) - 95.0).abs() < f64::EPSILON);
        assert!((compute_uptime_pct(15_000, 10_000) - 0.0).abs() < f64::EPSILON);

        let perfect = build_signing_history(100.0, 0);
        assert_eq!(perfect.len(), SIGNING_HISTORY_LEN);
        assert!(perfect.iter().all(|&v| v == 100));

        let degraded = build_signing_history(80.0, 2_000);
        assert_eq!(degraded.len(), SIGNING_HISTORY_LEN);
        assert!(degraded.iter().all(|&v| v <= 100));
        assert_eq!(*degraded.last().unwrap(), 80);
    }

    #[test]
    fn parses_proposal_title_fallbacks() {
        let v1 = json!({
            "id": "42",
            "title": "Upgrade to v19",
            "status": "PROPOSAL_STATUS_VOTING_PERIOD",
            "voting_end_time": "2026-12-20T12:00:00Z"
        });
        let p1 = parse_proposal(&v1).unwrap();
        assert_eq!(p1.id, "42");
        assert_eq!(p1.title, "Upgrade to v19");
        assert!(p1.voting_end_time.is_some());

        let v1beta1 = json!({
            "proposal_id": "7",
            "content": { "title": "Legacy Param Change" },
            "status": "PROPOSAL_STATUS_VOTING_PERIOD"
        });
        let p2 = parse_proposal(&v1beta1).unwrap();
        assert_eq!(p2.id, "7");
        assert_eq!(p2.title, "Legacy Param Change");

        let legacy_msg = json!({
            "id": "99",
            "messages": [{ "content": { "title": "Wrapped Legacy Content" } }],
            "status": "PROPOSAL_STATUS_VOTING_PERIOD"
        });
        let p3 = parse_proposal(&legacy_msg).unwrap();
        assert_eq!(p3.title, "Wrapped Legacy Content");
    }

    #[tokio::test]
    async fn collects_healthy_cosmos_validator_full_stack() {
        let rpc_server = MockServer::start().await;
        let rest_server = MockServer::start().await;
        let ref_rpc_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": {
                    "node_info": {
                        "network": "cosmoshub-4",
                        "moniker": "rpc-moniker"
                    },
                    "sync_info": {
                        "latest_block_height": "20000000",
                        "catching_up": false
                    },
                    "validator_info": {
                        "voting_power": "1500000"
                    }
                }
            })))
            .mount(&rpc_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/net_info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": {
                    "n_peers": "42"
                }
            })))
            .mount(&rpc_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": {
                    "node_info": {
                        "network": "cosmoshub-4",
                        "moniker": "reference-node"
                    },
                    "sync_info": {
                        "latest_block_height": "20000003",
                        "catching_up": false
                    }
                }
            })))
            .mount(&ref_rpc_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/staking/v1beta1/validators/cosmosvaloper1testoperator",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "validator": {
                    "jailed": false,
                    "tokens": "1500000000000",
                    "description": {
                        "moniker": "Staking Moniker"
                    },
                    "commission": {
                        "commission_rates": {
                            "rate": "0.050000000000000000"
                        }
                    }
                }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/slashing/v1beta1/signing_infos/cosmosvalcons1testconsensus",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "val_signing_info": {
                    "missed_blocks_counter": "5",
                    "tombstoned": false
                }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/slashing/v1beta1/params"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "params": {
                    "signed_blocks_window": "10000"
                }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/gov/v1/proposals"))
            .and(query_param(
                "proposal_status",
                "PROPOSAL_STATUS_VOTING_PERIOD",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "proposals": [
                    {
                        "id": "901",
                        "title": "Enable IBC Fee Middleware",
                        "status": "PROPOSAL_STATUS_VOTING_PERIOD",
                        "voting_end_time": "2026-12-15T00:00:00Z"
                    },
                    {
                        "id": "902",
                        "messages": [
                            { "content": { "title": "Community Pool Spend" } }
                        ],
                        "status": "PROPOSAL_STATUS_VOTING_PERIOD",
                        "voting_end_time": "2026-12-18T00:00:00Z"
                    }
                ]
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/gov/v1/proposals/901/votes/cosmos1testaccount",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "vote": { "proposal_id": "901", "voter": "cosmos1testaccount" }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/gov/v1/proposals/902/votes/cosmos1testaccount",
            ))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "code": 5,
                "message": "vote not found"
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/upgrade/v1beta1/current_plan"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "plan": {
                    "name": "v20-gaia",
                    "time": "0001-01-01T00:00:00Z",
                    "height": "20005000"
                }
            })))
            .mount(&rest_server)
            .await;

        let cfg = test_validator_config(
            format!("{}/", rpc_server.uri()),
            Some(format!("{}/", rest_server.uri())),
            Some(ref_rpc_server.uri()),
        );
        let client = Client::new();
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.status, HealthStatus::Healthy);
        assert_eq!(snap.chain, ChainKind::Cosmos);
        assert_eq!(snap.chain_id.as_deref(), Some("cosmoshub-4"));
        assert_eq!(snap.moniker.as_deref(), Some("Staking Moniker"));
        assert_eq!(snap.block_height, Some(20_000_000));
        assert_eq!(snap.reference_height, Some(20_000_003));
        assert_eq!(snap.sync_lag, Some(3));
        assert_eq!(snap.catching_up, Some(false));
        assert_eq!(snap.peers, Some(42));
        assert_eq!(snap.missed_blocks, Some(5));
        assert_eq!(snap.signing_window, Some(10_000));
        assert!((snap.uptime_pct.unwrap() - 99.95).abs() < 1e-6);
        assert_eq!(snap.jailed, Some(false));
        assert_eq!(snap.tombstoned, Some(false));
        assert_eq!(snap.voting_power.as_deref(), Some("1500000000000"));
        assert!((snap.commission_pct.unwrap() - 5.0).abs() < 1e-6);
        assert!(snap.rpc_latency_ms.is_some());
        assert_eq!(snap.signing_history.len(), SIGNING_HISTORY_LEN);
        assert!(snap.error.is_none());

        assert_eq!(snap.proposals.len(), 2);
        assert_eq!(snap.proposals[0].id, "901");
        assert_eq!(snap.proposals[0].title, "Enable IBC Fee Middleware");
        assert_eq!(snap.proposals[0].voted, Some(true));
        assert_eq!(snap.proposals[1].id, "902");
        assert_eq!(snap.proposals[1].title, "Community Pool Spend");
        assert_eq!(snap.proposals[1].voted, Some(false));

        let upgrade = snap.upcoming_upgrade.expect("upgrade plan expected");
        assert_eq!(upgrade.name, "v20-gaia");
        assert_eq!(upgrade.height, 20_005_000);
        assert_eq!(upgrade.blocks_remaining, 5_000);
        assert!(upgrade.estimated_time.is_none());
    }

    #[tokio::test]
    async fn collects_jailed_and_high_missed_blocks_validator_with_gov_v1beta1_fallback() {
        let rpc_server = MockServer::start().await;
        let rest_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": {
                    "node_info": {
                        "network": "osmosis-1",
                        "moniker": "osmo-val"
                    },
                    "sync_info": {
                        "latest_block_height": "15000000",
                        "catching_up": false
                    },
                    "validator_info": {
                        "voting_power": "0"
                    }
                }
            })))
            .mount(&rpc_server)
            .await;

        // /net_info fails -> non-fatal
        Mock::given(method("GET"))
            .and(path("/net_info"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&rpc_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/staking/v1beta1/validators/cosmosvaloper1testoperator",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "validator": {
                    "jailed": true,
                    "tokens": "0",
                    "description": { "moniker": "Jailed Validator" },
                    "commission": {
                        "commission_rates": { "rate": "0.10" }
                    }
                }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/slashing/v1beta1/signing_infos/cosmosvalcons1testconsensus",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "val_signing_info": {
                    "missed_blocks_counter": "2500",
                    "tombstoned": false
                }
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/slashing/v1beta1/params"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "params": {
                    "signed_blocks_window": "10000"
                }
            })))
            .mount(&rest_server)
            .await;

        // gov v1 returns 501 -> falls back to v1beta1
        Mock::given(method("GET"))
            .and(path("/cosmos/gov/v1/proposals"))
            .respond_with(ResponseTemplate::new(501))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/gov/v1beta1/proposals"))
            .and(query_param("proposal_status", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "proposals": [
                    {
                        "proposal_id": "12",
                        "content": { "title": "Legacy Gov Proposal" },
                        "status": "PROPOSAL_STATUS_VOTING_PERIOD",
                        "voting_end_time": "2026-12-25T00:00:00Z"
                    }
                ]
            })))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/cosmos/gov/v1beta1/proposals/12/votes/cosmos1testaccount",
            ))
            .respond_with(ResponseTemplate::new(404))
            .mount(&rest_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/cosmos/upgrade/v1beta1/current_plan"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "plan": null
            })))
            .mount(&rest_server)
            .await;

        let cfg = test_validator_config(rpc_server.uri(), Some(rest_server.uri()), None);
        let client = Client::new();
        let mut snap = collect(&client, &cfg).await;
        evaluate_health(&mut snap, &cfg, &ThresholdsConfig::default());

        assert_eq!(snap.status, HealthStatus::Critical);
        assert_eq!(snap.jailed, Some(true));
        assert_eq!(snap.tombstoned, Some(false));
        assert_eq!(snap.missed_blocks, Some(2_500));
        assert!((snap.uptime_pct.unwrap() - 75.0).abs() < 1e-6);
        assert!((snap.commission_pct.unwrap() - 10.0).abs() < 1e-6);
        assert!(snap.peers.is_none());
        assert!(snap.upcoming_upgrade.is_none());
        assert_eq!(snap.signing_history.len(), SIGNING_HISTORY_LEN);
        assert_eq!(*snap.signing_history.last().unwrap(), 75);
        assert_eq!(snap.proposals.len(), 1);
        assert_eq!(snap.proposals[0].id, "12");
        assert_eq!(snap.proposals[0].title, "Legacy Gov Proposal");
        assert_eq!(snap.proposals[0].voted, Some(false));
    }

    #[tokio::test]
    async fn handles_offline_and_malformed_rpc_without_panicking() {
        let rpc_server = MockServer::start().await;
        let client = Client::new();

        // Case 1: Malformed JSON body on /status
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{not-valid-json"))
            .mount(&rpc_server)
            .await;

        let cfg = test_validator_config(rpc_server.uri(), None, None);
        let snap = collect(&client, &cfg).await;
        assert_eq!(snap.status, HealthStatus::Offline);
        assert!(snap.block_height.is_none());
        assert!(snap
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("failed to parse RPC /status JSON"));

        // Case 2: Valid JSON but missing latest_block_height
        let rpc_server_missing = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": {
                    "sync_info": {}
                }
            })))
            .mount(&rpc_server_missing)
            .await;

        let cfg_missing = test_validator_config(rpc_server_missing.uri(), None, None);
        let snap_missing = collect(&client, &cfg_missing).await;
        assert_eq!(snap_missing.status, HealthStatus::Offline);
        assert!(snap_missing.error.is_some());

        // Case 3: HTTP 503 error
        let rpc_server_503 = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&rpc_server_503)
            .await;

        let cfg_503 = test_validator_config(rpc_server_503.uri(), None, None);
        let snap_503 = collect(&client, &cfg_503).await;
        assert_eq!(snap_503.status, HealthStatus::Offline);
        assert!(snap_503
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("HTTP 503"));
    }
}
