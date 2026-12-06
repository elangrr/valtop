pub mod cosmos;
pub mod evm;
pub mod gno;

use crate::config::{Config, ThresholdsConfig, ValidatorConfig};
use crate::model::{ChainKind, HealthStatus, ValidatorSnapshot};
use futures::future::join_all;
use reqwest::Client;

/// Compute the overall health status of a validator snapshot using configured thresholds.
pub fn evaluate_health(
    snap: &mut ValidatorSnapshot,
    cfg: &ValidatorConfig,
    thresholds: &ThresholdsConfig,
) {
    if snap.error.is_some() || snap.block_height.is_none() {
        snap.status = HealthStatus::Offline;
        return;
    }

    if snap.jailed == Some(true) || snap.tombstoned == Some(true) {
        snap.status = HealthStatus::Critical;
        return;
    }

    let max_lag = cfg.max_sync_lag.unwrap_or(thresholds.max_sync_lag);
    let min_peers = cfg.min_peers.unwrap_or(thresholds.min_peers);

    let mut status = HealthStatus::Healthy;

    if let Some(missed) = snap.missed_blocks {
        if missed >= thresholds.missed_blocks_crit {
            status = status.max(HealthStatus::Critical);
        } else if missed >= thresholds.missed_blocks_warn {
            status = status.max(HealthStatus::Warning);
        }
    }

    if let Some(lag) = snap.sync_lag {
        if lag > max_lag.saturating_mul(5) {
            status = status.max(HealthStatus::Critical);
        } else if lag > max_lag {
            status = status.max(HealthStatus::Warning);
        }
    }

    if snap.catching_up == Some(true) {
        status = status.max(HealthStatus::Warning);
    }

    if let Some(peers) = snap.peers {
        if peers == 0 {
            status = status.max(HealthStatus::Critical);
        } else if peers < min_peers {
            status = status.max(HealthStatus::Warning);
        }
    }

    snap.status = status;
}

/// Poll all configured validators concurrently.
pub async fn collect_all(client: &Client, cfg: &Config) -> Vec<ValidatorSnapshot> {
    let futs = cfg.validators.iter().map(|v| async move {
        let mut snap = match v.chain {
            ChainKind::Cosmos => cosmos::collect(client, v).await,
            ChainKind::Gno => gno::collect(client, v).await,
            ChainKind::Evm => evm::collect(client, v).await,
        };
        evaluate_health(&mut snap, v, &cfg.thresholds);
        snap
    });
    join_all(futs).await
}
