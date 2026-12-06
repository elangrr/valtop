use anyhow::{bail, Context, Result};
use chrono::Utc;
use clap::Parser;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use valtop::alerts::AlertEngine;
use valtop::collectors;
use valtop::config::Config;
use valtop::demo::DemoState;
use valtop::host::HostCollector;
use valtop::model::{AppSnapshot, HostMetrics, ValidatorSnapshot};

const STARTER_CONFIG: &str = include_str!("../valtop.example.toml");

#[derive(Debug, Parser)]
#[command(
    name = "valtop",
    version,
    about = "Read-only terminal dashboard and alerting tool for Cosmos SDK, Gno.land, and EVM validators"
)]
struct Cli {
    /// Path to valtop.toml configuration file.
    #[arg(short, long, default_value = "valtop.toml")]
    config: PathBuf,

    /// Run with built-in simulated multi-chain validator data (no config file required).
    #[arg(long)]
    demo: bool,

    /// Collect one snapshot, print summary (or JSON with --json), dispatch alerts if enabled, and exit.
    #[arg(long)]
    once: bool,

    /// Emit AppSnapshot as pretty JSON (implies --once).
    #[arg(long)]
    json: bool,

    /// Validate the config file, print a short summary, and exit.
    #[arg(long)]
    check_config: bool,

    /// Write a starter valtop.toml in the current directory if it does not already exist.
    #[arg(long)]
    init: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Cli::parse();

    if args.init {
        write_starter_config(&args.config)?;
        println!("Wrote starter config to {}", args.config.display());
        return Ok(());
    }

    if args.check_config {
        let cfg = Config::load_from_path(&args.config)?;
        print!("{}", format_config_summary(&args.config, &cfg));
        return Ok(());
    }

    if args.once || args.json {
        let snapshot = collect_once(&args).await?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&snapshot)?);
        } else {
            print!("{}", format_snapshot_summary(&snapshot));
        }
        return Ok(());
    }

    let cfg = if args.demo {
        Config::default()
    } else {
        Config::load_from_path(&args.config)?
    };

    valtop::ui::run_tui(cfg, args.demo).await
}

fn write_starter_config(path: &Path) -> Result<()> {
    if path.exists() {
        bail!("{} already exists; refusing to overwrite", path.display());
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("failed to create {}", path.display()))?;
    file.write_all(STARTER_CONFIG.as_bytes())
        .with_context(|| format!("failed to write starter config to {}", path.display()))?;
    Ok(())
}

fn format_config_summary(path: &Path, cfg: &Config) -> String {
    let mut out = String::new();
    out.push_str(&format!("Config OK: {}\n", path.display()));
    out.push_str(&format!(
        "Poll interval: {}s | RPC timeout: {}s | Host metrics: {}\n",
        cfg.general.poll_interval_secs,
        cfg.general.rpc_timeout_secs,
        if cfg.general.collect_host_metrics {
            "enabled"
        } else {
            "disabled"
        }
    ));

    out.push_str(&format!("Validators ({}):\n", cfg.validators.len()));
    if cfg.validators.is_empty() {
        out.push_str("  (none configured)\n");
    } else {
        for v in &cfg.validators {
            out.push_str(&format!("  - {} [{}] {}\n", v.name, v.chain, v.rpc_url));
        }
    }

    let mut channels = Vec::new();
    if cfg.alerts.telegram.is_some() {
        channels.push("telegram");
    }
    if cfg.alerts.discord.is_some() {
        channels.push("discord");
    }
    if cfg.alerts.webhook.is_some() {
        channels.push("webhook");
    }
    let channels_str = if channels.is_empty() {
        "none".to_string()
    } else {
        channels.join(", ")
    };

    out.push_str(&format!(
        "Alerts: {} | Channels: {} | Cooldown: {}s\n",
        if cfg.alerts.enabled {
            "enabled"
        } else {
            "disabled"
        },
        channels_str,
        cfg.alerts.cooldown_secs
    ));

    out
}

async fn collect_once(args: &Cli) -> Result<AppSnapshot> {
    if args.demo {
        let mut demo = DemoState::new();
        return Ok(demo.tick());
    }

    let cfg = Config::load_from_path(&args.config)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.general.rpc_timeout_secs))
        .user_agent(concat!("valtop/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to build HTTP client")?;

    let validators = collectors::collect_all(&client, &cfg).await;
    let host = if cfg.general.collect_host_metrics {
        let mut collector = HostCollector::new();
        collector.collect()
    } else {
        HostMetrics::default()
    };

    let now = Utc::now();
    let mut alert_engine = AlertEngine::new(cfg.alerts.clone(), cfg.thresholds.clone());
    let events = alert_engine.evaluate(&validators, &host, now);

    if cfg.alerts.enabled && !events.is_empty() {
        let errors = alert_engine.dispatch(&client, &events).await;
        for err in errors {
            eprintln!("alert dispatch error: {err}");
        }
    }

    let recent_alerts = if alert_engine.recent_alerts().is_empty() {
        events
    } else {
        alert_engine.recent_alerts().to_vec()
    };

    Ok(AppSnapshot {
        generated_at: now,
        host,
        validators,
        recent_alerts,
    })
}

fn format_validator_line(v: &ValidatorSnapshot) -> String {
    let height = v
        .block_height
        .map(|h| h.to_string())
        .unwrap_or_else(|| "-".to_string());
    let lag = v
        .sync_lag
        .map(|l| l.to_string())
        .unwrap_or_else(|| "-".to_string());
    let peers = v
        .peers
        .map(|p| p.to_string())
        .unwrap_or_else(|| "-".to_string());
    let uptime = v
        .uptime_pct
        .map(|u| format!("{u:.2}%"))
        .unwrap_or_else(|| "-".to_string());

    let mut line = format!(
        "  {:<18} {:<7} {:<8} height={:<10} lag={:<5} peers={:<4} uptime={}",
        v.name,
        v.chain.to_string(),
        v.status.to_string(),
        height,
        lag,
        peers,
        uptime
    );

    if let Some(err) = &v.error {
        line.push_str(&format!(" error=\"{err}\""));
    }
    line
}

fn format_snapshot_summary(snapshot: &AppSnapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "valtop snapshot @ {}\n",
        snapshot.generated_at.to_rfc3339()
    ));

    if !snapshot.host.hostname.is_empty()
        || snapshot.host.memory_total_bytes > 0
        || snapshot.host.disk_total_bytes > 0
    {
        let host_label = if snapshot.host.hostname.is_empty() {
            "localhost"
        } else {
            &snapshot.host.hostname
        };
        out.push_str(&format!(
            "Host ({}): cpu={:.1}% mem={:.1}% disk={:.1}% load1m={:.2}\n",
            host_label,
            snapshot.host.cpu_usage_pct,
            snapshot.host.memory_pct(),
            snapshot.host.disk_pct(),
            snapshot.host.load_avg_1m
        ));
    }

    out.push_str(&format!("Validators ({}):\n", snapshot.validators.len()));
    if snapshot.validators.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for v in &snapshot.validators {
            out.push_str(&format_validator_line(v));
            out.push('\n');
        }
    }

    if !snapshot.recent_alerts.is_empty() {
        out.push_str(&format!("Alerts ({}):\n", snapshot.recent_alerts.len()));
        for alert in &snapshot.recent_alerts {
            out.push_str(&format!(
                "  [{}] {} ({}): {}\n",
                alert.severity, alert.target, alert.rule, alert.message
            ));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;
    use valtop::model::ChainKind;

    #[test]
    fn parses_default_cli_flags() {
        let cli = Cli::try_parse_from(["valtop"]).unwrap();
        assert_eq!(cli.config, PathBuf::from("valtop.toml"));
        assert!(!cli.demo);
        assert!(!cli.once);
        assert!(!cli.json);
        assert!(!cli.check_config);
        assert!(!cli.init);
    }

    #[test]
    fn parses_demo_flag() {
        let cli = Cli::try_parse_from(["valtop", "--demo"]).unwrap();
        assert!(cli.demo);
        assert!(!cli.once);
        assert!(!cli.json);
    }

    #[test]
    fn parses_once_and_json_flags() {
        let cli = Cli::try_parse_from(["valtop", "--once", "--json"]).unwrap();
        assert!(cli.once);
        assert!(cli.json);
        assert!(!cli.demo);
    }

    #[test]
    fn parses_check_config_and_custom_config_path() {
        let cli = Cli::try_parse_from(["valtop", "--check-config", "-c", "custom.toml"]).unwrap();
        assert!(cli.check_config);
        assert_eq!(cli.config, PathBuf::from("custom.toml"));
    }

    #[test]
    fn parses_init_flag() {
        let cli = Cli::try_parse_from(["valtop", "--init"]).unwrap();
        assert!(cli.init);
        assert_eq!(cli.config, PathBuf::from("valtop.toml"));
    }

    #[test]
    fn starter_config_is_valid_toml() {
        let cfg: Config = toml::from_str(STARTER_CONFIG).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.validators.len(), 3);
        assert_eq!(cfg.validators[0].chain, ChainKind::Cosmos);
        assert_eq!(cfg.validators[1].chain, ChainKind::Gno);
        assert_eq!(cfg.validators[2].chain, ChainKind::Evm);
        assert!(cfg.alerts.telegram.is_some());
        assert!(cfg.alerts.discord.is_some());
        assert!(cfg.alerts.webhook.is_some());
    }

    #[test]
    fn init_writes_new_file_and_refuses_to_overwrite() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("valtop.toml");

        write_starter_config(&target).unwrap();
        let written = fs::read_to_string(&target).unwrap();
        assert_eq!(written, STARTER_CONFIG);

        fs::write(&target, "custom content").unwrap();
        let err = write_starter_config(&target).unwrap_err();
        assert!(err.to_string().contains("refusing to overwrite"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "custom content");
    }

    #[test]
    fn formats_snapshot_summary() {
        let snapshot = AppSnapshot {
            generated_at: Utc::now(),
            host: HostMetrics {
                hostname: "val-01".to_string(),
                cpu_usage_pct: 12.5,
                memory_used_bytes: 512,
                memory_total_bytes: 1024,
                disk_used_bytes: 250,
                disk_total_bytes: 1000,
                uptime_secs: 3600,
                load_avg_1m: 0.42,
            },
            validators: vec![ValidatorSnapshot::offline(
                "cosmoshub".to_string(),
                ChainKind::Cosmos,
                "http://127.0.0.1:26657".to_string(),
                "connection refused".to_string(),
            )],
            recent_alerts: Vec::new(),
        };

        let text = format_snapshot_summary(&snapshot);
        assert!(text.contains("Host (val-01)"));
        assert!(text.contains("cosmoshub"));
        assert!(text.contains("OFFLINE"));
        assert!(text.contains("connection refused"));
    }
}
