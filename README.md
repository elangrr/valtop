# valtop

`valtop` is a read-only, single-binary Rust terminal dashboard and alerting tool for Cosmos SDK, Gno.land, and EVM validators. It polls your nodes over HTTP RPC and REST, checks local host CPU, memory, and disk usage, and sends alerts to Telegram, Discord, or a generic webhook when something goes wrong.

## Read-only guarantee

`valtop` only issues read-only RPC and REST queries and reads local system stats. It never opens validator key files, never signs messages or blocks, and never broadcasts transactions. You can run it on a validator host or from a separate monitoring box with no access to signing keys.

## Quick start

Build from source with Rust 1.80+ (Cargo):

```bash
git clone https://github.com/elangrr/valtop.git
cd valtop
cargo build --release
./target/release/valtop --demo
```

Or install directly with Cargo:

```bash
cargo install --path .
valtop --demo
```

Once published to crates.io, you can install it with:

```bash
cargo install valtop
```

Create a starter config in the current directory, edit it for your endpoints, and verify it before running:

```bash
valtop --init
valtop --check-config
valtop
```

Pass `-c` / `--config` to use a different config path:

```bash
valtop -c /etc/valtop/valtop.toml
```

## Configuration

`valtop` reads a TOML file (`valtop.toml` by default). See [valtop.example.toml](valtop.example.toml) for a full commented example.

- `[general]` controls `poll_interval_secs`, `rpc_timeout_secs`, and `collect_host_metrics`.
- `[thresholds]` sets defaults for `max_sync_lag`, `min_peers`, `missed_blocks_warn`, `missed_blocks_crit`, `upgrade_warn_blocks`, and local host warning percentages (`host_cpu_warn_pct`, `host_mem_warn_pct`, `host_disk_warn_pct`).
- `[alerts]` configures `enabled`, `cooldown_secs`, `notify_on_recovery`, and optional `[alerts.telegram]`, `[alerts.discord]`, and `[alerts.webhook]` blocks.
- `[[validators]]` defines one entry per node. Set `chain` to `"cosmos"`, `"gno"`, or `"evm"`, provide `rpc_url`, and add optional chain fields such as `rest_url`, `reference_rpc_url`, `valoper_address`, `valcons_address`, `account_address`, `min_peers`, and `max_sync_lag`.

## Keybindings

In interactive TUI mode:

| Key | Action |
| --- | --- |
| `j` / `Down` | Select next validator |
| `k` / `Up` | Select previous validator |
| `f` | Cycle chain filter (All, Cosmos, Gno, EVM) |
| `a` | Toggle alerts view |
| `r` | Force an immediate refresh |
| `?` | Toggle help overlay |
| `Esc` | Close active overlay or view |
| `q` | Quit |

## Headless and JSON mode

Use `--once` to collect a single snapshot, print a plain text summary, dispatch alerts if `[alerts].enabled = true`, and exit. Add `--json` to emit the full `AppSnapshot` as pretty-printed JSON (`--json` implies `--once`).

```bash
# One-shot text summary
valtop --once -c valtop.toml

# Machine-readable JSON output for scripts or jq
valtop --once --json -c valtop.toml | jq '.validators[] | {name, status, block_height, sync_lag}'

# Test JSON output without a config file
valtop --demo --json
```

This works well from a cron job or systemd timer if you want alerting without keeping the TUI open.

## Alerting

Alert secrets do not need to live in `valtop.toml`. Any alert token or webhook URL that starts with `env:` is resolved from that environment variable at runtime:

```toml
[alerts]
enabled = true
cooldown_secs = 300
notify_on_recovery = true

[alerts.telegram]
bot_token = "env:TELEGRAM_BOT_TOKEN"
chat_id = "env:TELEGRAM_CHAT_ID"

[alerts.discord]
webhook_url = "env:DISCORD_WEBHOOK_URL"

[alerts.webhook]
url = "env:VALTOP_WEBHOOK_URL"
bearer_token = "env:VALTOP_WEBHOOK_TOKEN"
```

Export the variables before starting `valtop`:

```bash
export TELEGRAM_BOT_TOKEN="123456:your-bot-token"
export TELEGRAM_CHAT_ID="-1001234567890"
export DISCORD_WEBHOOK_URL="https://discord.com/api/webhooks/..."
export VALTOP_WEBHOOK_URL="https://hooks.example.com/valtop"
export VALTOP_WEBHOOK_TOKEN="secret-bearer-token"
valtop -c valtop.toml
```

Run `valtop --check-config` to verify the TOML structure and see which validators and alert channels are loaded.

## License

MIT. See [LICENSE](LICENSE).
