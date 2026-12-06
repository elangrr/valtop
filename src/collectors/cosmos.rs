use crate::config::ValidatorConfig;
use crate::model::{ChainKind, ValidatorSnapshot};
use reqwest::Client;

pub async fn collect(_client: &Client, cfg: &ValidatorConfig) -> ValidatorSnapshot {
    ValidatorSnapshot::offline(
        cfg.name.clone(),
        ChainKind::Cosmos,
        cfg.rpc_url.clone(),
        "not implemented yet".to_string(),
    )
}
