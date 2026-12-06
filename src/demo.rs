use crate::model::{
    AlertEvent, AlertSeverity, AppSnapshot, ChainKind, HealthStatus, HostMetrics, ProposalInfo,
    UpgradeInfo, ValidatorSnapshot,
};
use chrono::{Duration, Utc};

const HISTORY_LEN: usize = 24;

#[derive(Debug, Clone)]
pub struct DemoState {
    tick_count: u64,
    cosmos_history: Vec<u64>,
    osmosis_history: Vec<u64>,
    celestia_history: Vec<u64>,
    gno_history: Vec<u64>,
    eth_history: Vec<u64>,
    arb_history: Vec<u64>,
}

impl Default for DemoState {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoState {
    pub fn new() -> Self {
        Self {
            tick_count: 0,
            cosmos_history: vec![
                100, 100, 99, 100, 100, 100, 99, 100, 100, 100, 100, 99, 100, 100, 100, 100, 99,
                100, 100, 100, 100, 100, 99, 100,
            ],
            osmosis_history: vec![
                98, 97, 96, 97, 95, 96, 94, 95, 96, 94, 93, 95, 94, 93, 92, 94, 95, 93, 92, 94, 93,
                94, 95, 93,
            ],
            celestia_history: vec![
                100, 100, 100, 100, 99, 100, 100, 100, 100, 100, 100, 100, 99, 100, 100, 100, 100,
                100, 100, 100, 100, 99, 100, 100,
            ],
            gno_history: vec![
                100, 99, 100, 100, 99, 100, 100, 100, 98, 99, 100, 100, 100, 99, 100, 100, 100, 99,
                100, 100, 100, 100, 99, 100,
            ],
            eth_history: vec![
                100, 100, 100, 99, 100, 100, 100, 100, 100, 99, 100, 100, 100, 100, 100, 100, 99,
                100, 100, 100, 100, 100, 100, 100,
            ],
            arb_history: vec![
                99, 100, 100, 99, 100, 100, 98, 99, 100, 100, 99, 100, 100, 100, 99, 100, 100, 99,
                100, 100, 100, 99, 100, 100,
            ],
        }
    }

    pub fn tick(&mut self) -> AppSnapshot {
        self.tick_count += 1;
        let t = self.tick_count;
        let now = Utc::now();

        // Advance signing history buffers deterministically with subtle variation.
        push_sample(
            &mut self.cosmos_history,
            if t.is_multiple_of(7) { 99 } else { 100 },
        );
        push_sample(&mut self.osmosis_history, 92 + (t % 5));
        push_sample(
            &mut self.celestia_history,
            if t.is_multiple_of(11) { 99 } else { 100 },
        );
        push_sample(
            &mut self.gno_history,
            if t.is_multiple_of(5) { 99 } else { 100 },
        );
        push_sample(
            &mut self.eth_history,
            if t.is_multiple_of(9) { 99 } else { 100 },
        );
        push_sample(
            &mut self.arb_history,
            if t.is_multiple_of(4) { 99 } else { 100 },
        );

        let cosmos_height = 23_450_100 + t;
        let cosmos_upgrade_height = 23_458_500;
        let cosmos_blocks_left = (cosmos_upgrade_height as i64 - cosmos_height as i64).max(0);

        let osmosis_height = 24_812_400 + t;
        let osmosis_lag = 12 + (t % 4) as i64;
        let osmosis_missed = 24 + (t % 5);

        let celestia_height = 3_912_040 + t;
        let gno_height = 1_482_300 + t;
        let eth_height = 21_480_900 + t;
        let arb_height = 289_104_200 + t * 8;

        let validators = vec![
            ValidatorSnapshot {
                name: "cosmoshub".to_string(),
                chain: ChainKind::Cosmos,
                chain_id: Some("cosmoshub-4".to_string()),
                moniker: Some("valtop-cosmos".to_string()),
                endpoint: "http://10.0.1.11:26657".to_string(),
                status: HealthStatus::Healthy,
                block_height: Some(cosmos_height),
                reference_height: Some(cosmos_height),
                sync_lag: Some(0),
                catching_up: Some(false),
                peers: Some(46 + (t % 5) as u32),
                missed_blocks: Some(2),
                signing_window: Some(10_000),
                uptime_pct: Some(99.98),
                jailed: Some(false),
                tombstoned: Some(false),
                voting_power: Some("1,482,910 ATOM".to_string()),
                commission_pct: Some(5.0),
                rpc_latency_ms: Some(18 + (t * 3 % 9)),
                gas_price_gwei: None,
                proposals: vec![
                    ProposalInfo {
                        id: "948".to_string(),
                        title: "Gaia v22 Software Upgrade".to_string(),
                        status: "VOTING_PERIOD".to_string(),
                        voting_end_time: Some(now + Duration::hours(36)),
                        voted: Some(true),
                    },
                    ProposalInfo {
                        id: "951".to_string(),
                        title: "Community Pool Spend: IBC Relayer Incentives".to_string(),
                        status: "VOTING_PERIOD".to_string(),
                        voting_end_time: Some(now + Duration::hours(74)),
                        voted: Some(false),
                    },
                ],
                upcoming_upgrade: Some(UpgradeInfo {
                    name: "v22-gaia".to_string(),
                    height: cosmos_upgrade_height,
                    blocks_remaining: cosmos_blocks_left,
                    estimated_time: Some(now + Duration::seconds(cosmos_blocks_left * 6)),
                }),
                signing_history: self.cosmos_history.clone(),
                error: None,
                checked_at: now,
            },
            ValidatorSnapshot {
                name: "osmosis".to_string(),
                chain: ChainKind::Cosmos,
                chain_id: Some("osmosis-1".to_string()),
                moniker: Some("valtop-osmo".to_string()),
                endpoint: "http://10.0.1.12:26657".to_string(),
                status: HealthStatus::Warning,
                block_height: Some(osmosis_height),
                reference_height: Some(osmosis_height + osmosis_lag as u64),
                sync_lag: Some(osmosis_lag),
                catching_up: Some(false),
                peers: Some(14 + (t % 3) as u32),
                missed_blocks: Some(osmosis_missed),
                signing_window: Some(10_000),
                uptime_pct: Some(100.0 - (osmosis_missed as f64 / 100.0)),
                jailed: Some(false),
                tombstoned: Some(false),
                voting_power: Some("892,400 OSMO".to_string()),
                commission_pct: Some(5.0),
                rpc_latency_ms: Some(74 + (t * 7 % 23)),
                gas_price_gwei: None,
                proposals: vec![ProposalInfo {
                    id: "862".to_string(),
                    title: "Adjust Superfluid Staking Risk Factor".to_string(),
                    status: "VOTING_PERIOD".to_string(),
                    voting_end_time: Some(now + Duration::hours(19)),
                    voted: Some(false),
                }],
                upcoming_upgrade: None,
                signing_history: self.osmosis_history.clone(),
                error: None,
                checked_at: now,
            },
            ValidatorSnapshot {
                name: "celestia".to_string(),
                chain: ChainKind::Cosmos,
                chain_id: Some("celestia".to_string()),
                moniker: Some("valtop-tia".to_string()),
                endpoint: "http://10.0.1.13:26657".to_string(),
                status: HealthStatus::Healthy,
                block_height: Some(celestia_height),
                reference_height: Some(celestia_height),
                sync_lag: Some(0),
                catching_up: Some(false),
                peers: Some(38 + (t % 4) as u32),
                missed_blocks: Some(0),
                signing_window: Some(10_000),
                uptime_pct: Some(100.0),
                jailed: Some(false),
                tombstoned: Some(false),
                voting_power: Some("540,120 TIA".to_string()),
                commission_pct: Some(7.5),
                rpc_latency_ms: Some(14 + (t * 2 % 7)),
                gas_price_gwei: None,
                proposals: Vec::new(),
                upcoming_upgrade: None,
                signing_history: self.celestia_history.clone(),
                error: None,
                checked_at: now,
            },
            ValidatorSnapshot {
                name: "gnoland-onyx".to_string(),
                chain: ChainKind::Gno,
                chain_id: Some("test5".to_string()),
                moniker: Some("valtop-gno".to_string()),
                endpoint: "http://10.0.2.21:26657".to_string(),
                status: HealthStatus::Healthy,
                block_height: Some(gno_height),
                reference_height: Some(gno_height),
                sync_lag: Some(0),
                catching_up: Some(false),
                peers: Some(21 + (t % 4) as u32),
                missed_blocks: Some(1),
                signing_window: Some(1_000),
                uptime_pct: Some(99.90),
                jailed: Some(false),
                tombstoned: Some(false),
                voting_power: Some("100,000 GNOT".to_string()),
                commission_pct: None,
                rpc_latency_ms: Some(22 + (t * 5 % 11)),
                gas_price_gwei: None,
                proposals: Vec::new(),
                upcoming_upgrade: None,
                signing_history: self.gno_history.clone(),
                error: None,
                checked_at: now,
            },
            ValidatorSnapshot {
                name: "ethereum-reth".to_string(),
                chain: ChainKind::Evm,
                chain_id: Some("1".to_string()),
                moniker: Some("valtop-reth".to_string()),
                endpoint: "http://10.0.3.31:8545".to_string(),
                status: HealthStatus::Healthy,
                block_height: Some(eth_height),
                reference_height: Some(eth_height),
                sync_lag: Some(0),
                catching_up: Some(false),
                peers: Some(52 + (t % 6) as u32),
                missed_blocks: None,
                signing_window: None,
                uptime_pct: Some(99.96),
                jailed: None,
                tombstoned: None,
                voting_power: None,
                commission_pct: None,
                rpc_latency_ms: Some(11 + (t * 3 % 8)),
                gas_price_gwei: Some(12.4 + ((t % 6) as f64) * 0.9),
                proposals: Vec::new(),
                upcoming_upgrade: None,
                signing_history: self.eth_history.clone(),
                error: None,
                checked_at: now,
            },
            ValidatorSnapshot {
                name: "arbitrum-nitro".to_string(),
                chain: ChainKind::Evm,
                chain_id: Some("42161".to_string()),
                moniker: Some("valtop-arb".to_string()),
                endpoint: "http://10.0.3.32:8547".to_string(),
                status: HealthStatus::Healthy,
                block_height: Some(arb_height),
                reference_height: Some(arb_height + (t % 2)),
                sync_lag: Some((t % 2) as i64),
                catching_up: Some(false),
                peers: Some(33 + (t % 5) as u32),
                missed_blocks: None,
                signing_window: None,
                uptime_pct: Some(99.94),
                jailed: None,
                tombstoned: None,
                voting_power: None,
                commission_pct: None,
                rpc_latency_ms: Some(16 + (t * 4 % 10)),
                gas_price_gwei: Some(0.08 + ((t % 5) as f64) * 0.01),
                proposals: Vec::new(),
                upcoming_upgrade: None,
                signing_history: self.arb_history.clone(),
                error: None,
                checked_at: now,
            },
        ];

        const GIB: u64 = 1024 * 1024 * 1024;
        let host = HostMetrics {
            hostname: "val-prod-eu-01".to_string(),
            cpu_usage_pct: 36.5 + ((t % 7) as f32) * 1.8,
            memory_used_bytes: 38 * GIB + (t % 5) * (256 * 1024 * 1024),
            memory_total_bytes: 64 * GIB,
            disk_used_bytes: 1_210 * GIB + (t * 16 * 1024 * 1024),
            disk_total_bytes: 2_048 * GIB,
            uptime_secs: 42 * 86_400 + t * 2,
            load_avg_1m: 2.15 + ((t % 6) as f64) * 0.12,
        };

        let recent_alerts = vec![
            AlertEvent {
                id: "demo-1".to_string(),
                target: "osmosis".to_string(),
                rule: "missed_blocks".to_string(),
                severity: AlertSeverity::Warning,
                message: format!(
                    "osmosis missed {osmosis_missed} blocks in window (lag: +{osmosis_lag})"
                ),
                timestamp: now - Duration::minutes(3),
            },
            AlertEvent {
                id: "demo-2".to_string(),
                target: "cosmoshub".to_string(),
                rule: "upcoming_upgrade".to_string(),
                severity: AlertSeverity::Info,
                message: format!(
                    "Upgrade v22-gaia scheduled at height {cosmos_upgrade_height} ({cosmos_blocks_left} blocks left)"
                ),
                timestamp: now - Duration::minutes(12),
            },
            AlertEvent {
                id: "demo-3".to_string(),
                target: "gnoland-onyx".to_string(),
                rule: "low_peers".to_string(),
                severity: AlertSeverity::Recovery,
                message: "Peer count recovered above minimum threshold (21 peers)".to_string(),
                timestamp: now - Duration::minutes(28),
            },
        ];

        AppSnapshot {
            generated_at: now,
            host,
            validators,
            recent_alerts,
        }
    }
}

fn push_sample(history: &mut Vec<u64>, sample: u64) {
    history.push(sample.min(100));
    if history.len() > HISTORY_LEN {
        let excess = history.len() - HISTORY_LEN;
        history.drain(0..excess);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_tick_advances_heights_and_covers_all_chains() {
        let mut demo = DemoState::new();
        let snap1 = demo.tick();
        let snap2 = demo.tick();

        assert_eq!(snap1.validators.len(), 6);
        assert_eq!(snap2.validators.len(), 6);

        let has_cosmos = snap1
            .validators
            .iter()
            .any(|v| v.chain == ChainKind::Cosmos);
        let has_gno = snap1.validators.iter().any(|v| v.chain == ChainKind::Gno);
        let has_evm = snap1.validators.iter().any(|v| v.chain == ChainKind::Evm);
        assert!(has_cosmos && has_gno && has_evm);

        // Every validator's block height should advance between ticks.
        for (v1, v2) in snap1.validators.iter().zip(snap2.validators.iter()) {
            assert_eq!(v1.name, v2.name);
            let h1 = v1.block_height.expect("demo validator should have height");
            let h2 = v2.block_height.expect("demo validator should have height");
            assert!(h2 > h1, "expected height to advance for {}", v1.name);
            assert_eq!(v2.signing_history.len(), HISTORY_LEN);
        }

        // Includes healthy and warning validators, active proposal, upcoming upgrade, and alerts.
        assert!(snap1
            .validators
            .iter()
            .any(|v| v.status == HealthStatus::Healthy));
        assert!(snap1
            .validators
            .iter()
            .any(|v| v.status == HealthStatus::Warning));
        assert!(snap1.validators.iter().any(|v| !v.proposals.is_empty()));
        assert!(snap1
            .validators
            .iter()
            .any(|v| v.upcoming_upgrade.is_some()));
        assert!(!snap1.recent_alerts.is_empty());
        assert!(snap1.host.memory_total_bytes > 0);
        assert!(snap1.host.disk_total_bytes > 0);
    }
}
