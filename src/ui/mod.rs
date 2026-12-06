use crate::alerts::AlertEngine;
use crate::collectors;
use crate::config::Config;
use crate::demo::DemoState;
use crate::host::HostCollector;
use crate::model::{
    AlertSeverity, AppSnapshot, ChainKind, HealthStatus, HostMetrics, ValidatorSnapshot,
};
use anyhow::{Context, Result};
use chrono::Utc;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Sparkline, Table, TableState, Wrap,
};
use ratatui::{Frame, Terminal};
use reqwest::Client;
use std::io;
use std::time::{Duration, Instant};

pub struct AppState {
    pub snapshot: AppSnapshot,
    pub demo_mode: bool,
    pub selected: usize,
    pub chain_filter: Option<ChainKind>,
    pub show_alerts: bool,
    pub show_help: bool,
    pub force_refresh: bool,
    pub status_message: Option<String>,
}

impl AppState {
    pub fn new(snapshot: AppSnapshot) -> Self {
        Self::with_mode(snapshot, false)
    }

    pub fn with_mode(snapshot: AppSnapshot, demo_mode: bool) -> Self {
        Self {
            snapshot,
            demo_mode,
            selected: 0,
            chain_filter: None,
            show_alerts: false,
            show_help: false,
            force_refresh: false,
            status_message: None,
        }
    }

    pub fn update_snapshot(&mut self, snapshot: AppSnapshot) {
        self.snapshot = snapshot;
        self.clamp_selection();
    }

    pub fn filtered_validators(&self) -> Vec<&ValidatorSnapshot> {
        self.snapshot
            .validators
            .iter()
            .filter(|v| self.chain_filter.is_none_or(|c| v.chain == c))
            .collect()
    }

    pub fn selected_validator(&self) -> Option<&ValidatorSnapshot> {
        let filtered = self.filtered_validators();
        filtered.get(self.selected).copied()
    }

    fn clamp_selection(&mut self) {
        let len = self.filtered_validators().len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    /// Handle a single key press. Returns `true` when the application should quit.
    pub fn handle_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('q') => true,
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                } else if self.show_alerts {
                    self.show_alerts = false;
                }
                false
            }
            KeyCode::Char('?') => {
                self.show_help = !self.show_help;
                false
            }
            KeyCode::Char('a') => {
                self.show_alerts = !self.show_alerts;
                if self.show_alerts {
                    self.show_help = false;
                }
                false
            }
            KeyCode::Char('f') => {
                self.chain_filter = match self.chain_filter {
                    None => Some(ChainKind::Cosmos),
                    Some(ChainKind::Cosmos) => Some(ChainKind::Gno),
                    Some(ChainKind::Gno) => Some(ChainKind::Evm),
                    Some(ChainKind::Evm) => None,
                };
                self.selected = 0;
                self.clamp_selection();
                false
            }
            KeyCode::Char('r') => {
                self.force_refresh = true;
                false
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let len = self.filtered_validators().len();
                if len > 0 && self.selected + 1 < len {
                    self.selected += 1;
                }
                false
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                false
            }
            _ => false,
        }
    }
}

pub fn render(frame: &mut Frame<'_>, app: &AppState) {
    let area = frame.area();
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .split(area);

    render_header(frame, root[0], app);

    if app.show_alerts {
        render_alerts(frame, root[1], app);
    } else {
        render_overview(frame, root[1], app);
    }

    render_footer(frame, root[2], app);

    if app.show_help {
        render_help_overlay(frame, area);
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(inner);

    // Row 1: Title, mode badge, fleet summary counts, last updated timestamp.
    let mut healthy = 0usize;
    let mut warn = 0usize;
    let mut crit = 0usize;
    let mut offline = 0usize;
    for v in &app.snapshot.validators {
        match v.status {
            HealthStatus::Healthy => healthy += 1,
            HealthStatus::Warning => warn += 1,
            HealthStatus::Critical => crit += 1,
            HealthStatus::Offline => offline += 1,
        }
    }

    let (mode_label, mode_style) = if app.demo_mode {
        (
            " DEMO ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            " LIVE ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    };

    let updated = app.snapshot.generated_at.format("%H:%M:%S UTC").to_string();

    let mut summary_spans = vec![
        Span::styled(
            "valtop ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(mode_label, mode_style),
        Span::raw("  "),
        Span::styled(
            format!("Healthy:{healthy}"),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("Warn:{warn}"),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("Crit:{crit}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("Offline:{offline}"),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("Updated: {updated}"),
            Style::default().fg(Color::Gray),
        ),
    ];

    if let Some(msg) = &app.status_message {
        summary_spans.push(Span::raw("  "));
        summary_spans.push(Span::styled(
            msg.as_str(),
            Style::default().fg(Color::Yellow),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(summary_spans)), rows[0]);

    // Row 2: Host name + CPU / RAM / Disk compact gauges.
    if rows.len() > 1 && rows[1].height > 0 {
        let host = &app.snapshot.host;
        let host_label = if host.hostname.is_empty() {
            "host".to_string()
        } else {
            host.hostname.clone()
        };

        let host_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(18),
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
            ])
            .split(rows[1]);

        let host_info = Paragraph::new(Line::from(vec![
            Span::styled("Host: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                truncate_str(&host_label, 12),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        frame.render_widget(host_info, host_cols[0]);

        render_host_gauge(frame, host_cols[1], "CPU", host.cpu_usage_pct);
        render_host_gauge(frame, host_cols[2], "RAM", host.memory_pct());
        render_host_gauge(frame, host_cols[3], "DSK", host.disk_pct());
    }
}

fn render_host_gauge(frame: &mut Frame<'_>, area: Rect, label: &str, pct: f32) {
    let clamped = pct.clamp(0.0, 100.0);
    let color = if clamped >= 85.0 {
        Color::Red
    } else if clamped >= 70.0 {
        Color::Yellow
    } else {
        Color::Green
    };

    let gauge = Gauge::default()
        .gauge_style(Style::default().fg(color).bg(Color::DarkGray))
        .ratio((clamped / 100.0) as f64)
        .label(format!("{label} {clamped:4.1}%"));
    frame.render_widget(gauge, area);
}

fn render_overview(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let chunks = if area.width >= 100 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(area)
    };

    render_validator_table(frame, chunks[0], app);
    render_detail_pane(frame, chunks[1], app.selected_validator());
}

fn render_validator_table(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let filter_tag = match app.chain_filter {
        None => "All",
        Some(ChainKind::Cosmos) => "cosmos",
        Some(ChainKind::Gno) => "gno",
        Some(ChainKind::Evm) => "evm",
    };

    let filtered = app.filtered_validators();
    let title = format!(" Validators [Filter: {filter_tag}] ({}) ", filtered.len());

    let header = Row::new(vec![
        Cell::from("Status"),
        Cell::from("Name"),
        Cell::from("Chain"),
        Cell::from("Height"),
        Cell::from("Lag"),
        Cell::from("Peers"),
        Cell::from("Uptime/Miss"),
        Cell::from("Latency"),
    ])
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
    .bottom_margin(0);

    let rows: Vec<Row> = filtered
        .iter()
        .map(|v| {
            let (status_text, status_color) = status_badge(v.status);
            let chain_color = match v.chain {
                ChainKind::Cosmos => Color::Cyan,
                ChainKind::Gno => Color::Magenta,
                ChainKind::Evm => Color::Blue,
            };
            let height_str = v
                .block_height
                .map(format_u64)
                .unwrap_or_else(|| "-".to_string());
            let (lag_str, lag_color) = match v.sync_lag {
                Some(lag) if lag > 10 => (format!("+{lag}"), Color::Red),
                Some(lag) if lag > 0 => (format!("+{lag}"), Color::Yellow),
                Some(lag) => (lag.to_string(), Color::Green),
                None => ("-".to_string(), Color::DarkGray),
            };
            let peers_str = v
                .peers
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".to_string());
            let uptime_str = match (v.uptime_pct, v.missed_blocks) {
                (Some(u), Some(m)) => format!("{u:.2}%/{m}"),
                (Some(u), None) => format!("{u:.2}%"),
                (None, Some(m)) => format!("{m} miss"),
                (None, None) => "-".to_string(),
            };
            let latency_str = v
                .rpc_latency_ms
                .map(|ms| format!("{ms}ms"))
                .unwrap_or_else(|| "-".to_string());

            Row::new(vec![
                Cell::from(status_text).style(
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Cell::from(v.name.clone()).style(
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Cell::from(v.chain.to_string()).style(Style::default().fg(chain_color)),
                Cell::from(height_str),
                Cell::from(lag_str).style(Style::default().fg(lag_color)),
                Cell::from(peers_str),
                Cell::from(uptime_str),
                Cell::from(latency_str),
            ])
        })
        .collect();

    let widths = [
        Constraint::Length(7),
        Constraint::Min(14),
        Constraint::Length(7),
        Constraint::Length(12),
        Constraint::Length(6),
        Constraint::Length(6),
        Constraint::Length(12),
        Constraint::Length(8),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .row_highlight_style(
            Style::default()
                .bg(Color::Rgb(35, 50, 70))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut table_state = TableState::default();
    if !filtered.is_empty() {
        table_state.select(Some(app.selected.min(filtered.len() - 1)));
    }
    frame.render_stateful_widget(table, area, &mut table_state);
}

fn render_detail_pane(frame: &mut Frame<'_>, area: Rect, validator: Option<&ValidatorSnapshot>) {
    let title = match validator {
        Some(v) => format!(" Details: {} ", v.name),
        None => " Details ".to_string(),
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(v) = validator else {
        frame.render_widget(
            Paragraph::new("No validator matches the current filter.")
                .style(Style::default().fg(Color::DarkGray)),
            inner,
        );
        return;
    };

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let spark_height = if inner.height >= 12 { 4 } else { 2 };
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(5),
            Constraint::Length(spark_height),
            Constraint::Min(3),
        ])
        .split(inner);

    // 1. Metadata & chain-specific metrics
    let (status_text, status_color) = status_badge(v.status);
    let mut info_lines = vec![
        Line::from(vec![
            Span::styled("Status: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{status_text} ({})", v.status),
                Style::default()
                    .fg(status_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled("Chain: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!(
                    "{} ({})",
                    v.chain,
                    v.chain_id.as_deref().unwrap_or("unknown")
                ),
                Style::default().fg(Color::Cyan),
            ),
        ]),
        Line::from(vec![
            Span::styled("Moniker: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                v.moniker.as_deref().unwrap_or("-"),
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(vec![
            Span::styled("Endpoint: ", Style::default().fg(Color::DarkGray)),
            Span::styled(v.endpoint.as_str(), Style::default().fg(Color::Gray)),
        ]),
    ];

    if let Some(vp) = &v.voting_power {
        let comm = v
            .commission_pct
            .map(|c| format!("  Commission: {c:.1}%"))
            .unwrap_or_default();
        info_lines.push(Line::from(vec![
            Span::styled("Voting Power: ", Style::default().fg(Color::DarkGray)),
            Span::styled(vp.as_str(), Style::default().fg(Color::White)),
            Span::styled(comm, Style::default().fg(Color::Gray)),
        ]));
    }

    if let Some(gas) = v.gas_price_gwei {
        info_lines.push(Line::from(vec![
            Span::styled("Gas Price: ", Style::default().fg(Color::DarkGray)),
            Span::styled(format!("{gas:.2} gwei"), Style::default().fg(Color::White)),
        ]));
    }

    if let (Some(missed), Some(window)) = (v.missed_blocks, v.signing_window) {
        info_lines.push(Line::from(vec![
            Span::styled("Missed Blocks: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{missed} / {window}"),
                Style::default().fg(if missed > 0 {
                    Color::Yellow
                } else {
                    Color::Green
                }),
            ),
        ]));
    }

    if v.jailed == Some(true) || v.tombstoned == Some(true) {
        info_lines.push(Line::from(vec![Span::styled(
            format!(
                "ALERT: jailed={} tombstoned={}",
                v.jailed.unwrap_or(false),
                v.tombstoned.unwrap_or(false)
            ),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )]));
    }

    if let Some(err) = &v.error {
        info_lines.push(Line::from(vec![
            Span::styled("Error: ", Style::default().fg(Color::Red)),
            Span::styled(err.as_str(), Style::default().fg(Color::Red)),
        ]));
    }

    frame.render_widget(
        Paragraph::new(info_lines).wrap(Wrap { trim: true }),
        sections[0],
    );

    // 2. Signing History Sparkline
    let spark_color = match v.status {
        HealthStatus::Healthy => Color::Green,
        HealthStatus::Warning => Color::Yellow,
        HealthStatus::Critical | HealthStatus::Offline => Color::Red,
    };
    let sparkline = Sparkline::default()
        .block(
            Block::default()
                .title(" Signing History ")
                .borders(Borders::TOP)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .data(&v.signing_history)
        .max(100)
        .style(Style::default().fg(spark_color));
    frame.render_widget(sparkline, sections[1]);

    // 3. Governance Proposals & Upcoming Upgrade
    let mut gov_lines: Vec<Line> = Vec::new();
    if let Some(upg) = &v.upcoming_upgrade {
        let eta = upg
            .estimated_time
            .map(|dt| format!(" (ETA {})", dt.format("%Y-%m-%d %H:%M UTC")))
            .unwrap_or_default();
        gov_lines.push(Line::from(vec![
            Span::styled(
                "Upgrade: ",
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "{} @ #{} ({} blocks left){}",
                    upg.name,
                    format_u64(upg.height),
                    upg.blocks_remaining,
                    eta
                ),
                Style::default().fg(Color::White),
            ),
        ]));
    }

    if v.proposals.is_empty() && v.upcoming_upgrade.is_none() {
        gov_lines.push(Line::from(Span::styled(
            "No active governance proposals or scheduled upgrades.",
            Style::default().fg(Color::DarkGray),
        )));
    } else if !v.proposals.is_empty() {
        gov_lines.push(Line::from(Span::styled(
            "Governance Proposals:",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        for p in &v.proposals {
            let (vote_tag, vote_color) = match p.voted {
                Some(true) => ("[VOTED]", Color::Green),
                Some(false) => ("[UNVOTED]", Color::Yellow),
                None => ("[?]", Color::DarkGray),
            };
            gov_lines.push(Line::from(vec![
                Span::styled(format!("#{} ", p.id), Style::default().fg(Color::Gray)),
                Span::styled(
                    vote_tag,
                    Style::default().fg(vote_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(p.title.as_str(), Style::default().fg(Color::White)),
            ]));
        }
    }

    frame.render_widget(
        Paragraph::new(gov_lines)
            .block(
                Block::default()
                    .title(" Governance & Upgrades ")
                    .borders(Borders::TOP)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .wrap(Wrap { trim: true }),
        sections[2],
    );
}

fn render_alerts(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let alerts = &app.snapshot.recent_alerts;
    let title = format!(" Alerts ({}) — Press 'a' or Esc to return ", alerts.len());

    if alerts.is_empty() {
        let empty = Paragraph::new("No alerts recorded yet.")
            .style(Style::default().fg(Color::DarkGray))
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(empty, area);
        return;
    }

    let header = Row::new(vec![
        Cell::from("Time (UTC)"),
        Cell::from("Severity"),
        Cell::from("Target"),
        Cell::from("Rule"),
        Cell::from("Message"),
    ])
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );

    let rows: Vec<Row> = alerts
        .iter()
        .map(|a| {
            let sev_color = match a.severity {
                AlertSeverity::Critical => Color::Red,
                AlertSeverity::Warning => Color::Yellow,
                AlertSeverity::Info => Color::Cyan,
                AlertSeverity::Recovery => Color::Green,
            };
            Row::new(vec![
                Cell::from(a.timestamp.format("%Y-%m-%d %H:%M:%S").to_string())
                    .style(Style::default().fg(Color::Gray)),
                Cell::from(a.severity.to_string())
                    .style(Style::default().fg(sev_color).add_modifier(Modifier::BOLD)),
                Cell::from(a.target.clone()).style(Style::default().fg(Color::White)),
                Cell::from(a.rule.clone()).style(Style::default().fg(Color::Gray)),
                Cell::from(a.message.clone()),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(19),
            Constraint::Length(8),
            Constraint::Length(16),
            Constraint::Length(18),
            Constraint::Min(20),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );

    frame.render_widget(table, area);
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let filter_label = match app.chain_filter {
        None => "All",
        Some(ChainKind::Cosmos) => "Cosmos",
        Some(ChainKind::Gno) => "Gno",
        Some(ChainKind::Evm) => "Evm",
    };

    let key_style = Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let text_style = Style::default().fg(Color::Gray);

    let line = Line::from(vec![
        Span::styled(" j/k ", key_style),
        Span::styled(" Navigate  ", text_style),
        Span::styled(" f ", key_style),
        Span::styled(format!(" Filter:{filter_label}  "), text_style),
        Span::styled(" a ", key_style),
        Span::styled(
            if app.show_alerts {
                " Overview  "
            } else {
                " Alerts  "
            },
            text_style,
        ),
        Span::styled(" r ", key_style),
        Span::styled(" Refresh  ", text_style),
        Span::styled(" ? ", key_style),
        Span::styled(" Help  ", text_style),
        Span::styled(" q ", key_style),
        Span::styled(" Quit", text_style),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}

fn render_help_overlay(frame: &mut Frame<'_>, area: Rect) {
    let popup = centered_rect(64, 60, area);
    frame.render_widget(Clear, popup);

    let lines = vec![
        Line::from(Span::styled(
            "Keybindings",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  j / Down    Move selection down"),
        Line::from("  k / Up      Move selection up"),
        Line::from("  f           Cycle chain filter (All -> Cosmos -> Gno -> Evm)"),
        Line::from("  a           Toggle Alerts view"),
        Line::from("  r           Force immediate refresh"),
        Line::from("  ?           Toggle this Help overlay"),
        Line::from("  Esc         Close overlay / return to Overview"),
        Line::from("  q           Quit valtop"),
        Line::from(""),
        Line::from(Span::styled(
            "Status Legend",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("  ● OK   ", Style::default().fg(Color::Green)),
            Span::raw("Healthy validator"),
        ]),
        Line::from(vec![
            Span::styled("  ▲ WARN ", Style::default().fg(Color::Yellow)),
            Span::raw("Warning (lag, missed blocks, low peers)"),
        ]),
        Line::from(vec![
            Span::styled("  ✖ CRIT ", Style::default().fg(Color::Red)),
            Span::raw("Critical (jailed, severe lag/misses)"),
        ]),
        Line::from(vec![
            Span::styled("  ○ OFF  ", Style::default().fg(Color::DarkGray)),
            Span::raw("Offline / RPC unreachable"),
        ]),
    ];

    let block = Block::default()
        .title(" valtop Help (Press ? or Esc to close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: true }),
        popup,
    );
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

fn status_badge(status: HealthStatus) -> (&'static str, Color) {
    match status {
        HealthStatus::Healthy => ("● OK", Color::Green),
        HealthStatus::Warning => ("▲ WARN", Color::Yellow),
        HealthStatus::Critical => ("✖ CRIT", Color::Red),
        HealthStatus::Offline => ("○ OFF", Color::DarkGray),
    }
}

fn format_u64(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else if max_chars <= 1 {
        s.chars().take(max_chars).collect()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode().context("failed to enable terminal raw mode")?;
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err).context("failed to enter alternate screen");
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

pub async fn run_tui(cfg: Config, demo: bool) -> Result<()> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend).context("failed to initialize terminal")?;
    terminal.clear()?;

    let mut demo_state = DemoState::new();
    let client = Client::builder()
        .timeout(Duration::from_secs(cfg.general.rpc_timeout_secs))
        .build()
        .context("failed to build HTTP client")?;
    let mut host_collector = HostCollector::new();
    let mut alert_engine = AlertEngine::new(cfg.alerts.clone(), cfg.thresholds.clone());

    let poll_interval = if demo {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(cfg.general.poll_interval_secs.max(1))
    };

    let initial_snapshot = if demo {
        demo_state.tick()
    } else {
        AppSnapshot {
            generated_at: Utc::now(),
            host: HostMetrics::default(),
            validators: Vec::new(),
            recent_alerts: Vec::new(),
        }
    };

    let mut app = AppState::with_mode(initial_snapshot, demo);
    if !demo {
        app.force_refresh = true;
    }

    let mut last_poll = Instant::now();

    loop {
        terminal.draw(|f| render(f, &app))?;

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c')
                    {
                        break;
                    }
                    if app.handle_key(key.code) {
                        break;
                    }
                }
            }
        }

        if app.force_refresh || last_poll.elapsed() >= poll_interval {
            app.force_refresh = false;
            last_poll = Instant::now();

            if demo {
                app.update_snapshot(demo_state.tick());
            } else {
                let validators = collectors::collect_all(&client, &cfg).await;
                let host = if cfg.general.collect_host_metrics {
                    host_collector.collect()
                } else {
                    HostMetrics::default()
                };
                let now = Utc::now();
                let triggered = alert_engine.evaluate(&validators, &host, now);
                if !triggered.is_empty() {
                    let errs = alert_engine.dispatch(&client, &triggered).await;
                    if !errs.is_empty() {
                        app.status_message = Some(format!("Alert dispatch error: {}", errs[0]));
                    } else {
                        app.status_message = None;
                    }
                }
                let snapshot = AppSnapshot {
                    generated_at: now,
                    host,
                    validators,
                    recent_alerts: alert_engine.recent_alerts().to_vec(),
                };
                app.update_snapshot(snapshot);
            }
        }
    }

    terminal.show_cursor()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn demo_app() -> AppState {
        let mut demo = DemoState::new();
        AppState::with_mode(demo.tick(), true)
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn handle_key_navigation_filter_overlays_and_quit() {
        let mut app = demo_app();
        assert_eq!(app.selected, 0);
        assert_eq!(app.chain_filter, None);

        // Navigate down & up.
        assert!(!app.handle_key(KeyCode::Char('j')));
        assert_eq!(app.selected, 1);
        assert!(!app.handle_key(KeyCode::Down));
        assert_eq!(app.selected, 2);
        assert!(!app.handle_key(KeyCode::Char('k')));
        assert_eq!(app.selected, 1);
        assert!(!app.handle_key(KeyCode::Up));
        assert_eq!(app.selected, 0);
        // Saturates at 0.
        assert!(!app.handle_key(KeyCode::Char('k')));
        assert_eq!(app.selected, 0);

        // Cycle chain filter: None -> Cosmos -> Gno -> Evm -> None.
        assert!(!app.handle_key(KeyCode::Char('f')));
        assert_eq!(app.chain_filter, Some(ChainKind::Cosmos));
        assert!(app
            .filtered_validators()
            .iter()
            .all(|v| v.chain == ChainKind::Cosmos));

        assert!(!app.handle_key(KeyCode::Char('f')));
        assert_eq!(app.chain_filter, Some(ChainKind::Gno));
        assert!(app
            .filtered_validators()
            .iter()
            .all(|v| v.chain == ChainKind::Gno));

        assert!(!app.handle_key(KeyCode::Char('f')));
        assert_eq!(app.chain_filter, Some(ChainKind::Evm));
        assert!(app
            .filtered_validators()
            .iter()
            .all(|v| v.chain == ChainKind::Evm));

        assert!(!app.handle_key(KeyCode::Char('f')));
        assert_eq!(app.chain_filter, None);

        // Alerts toggle and Esc closes it.
        assert!(!app.show_alerts);
        assert!(!app.handle_key(KeyCode::Char('a')));
        assert!(app.show_alerts);
        assert!(!app.handle_key(KeyCode::Esc));
        assert!(!app.show_alerts);

        // Help toggle and Esc closes it.
        assert!(!app.show_help);
        assert!(!app.handle_key(KeyCode::Char('?')));
        assert!(app.show_help);
        assert!(!app.handle_key(KeyCode::Esc));
        assert!(!app.show_help);

        // Force refresh.
        assert!(!app.force_refresh);
        assert!(!app.handle_key(KeyCode::Char('r')));
        assert!(app.force_refresh);

        // Quit.
        assert!(app.handle_key(KeyCode::Char('q')));
    }

    #[test]
    fn render_wide_overview_alerts_and_help() {
        let mut app = demo_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();

        // Overview
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("valtop"));
        assert!(out.contains("DEMO"));
        assert!(out.contains("cosmoshub"));
        assert!(out.contains("Signing History"));
        assert!(out.contains("v22-gaia"));

        // Alerts view
        app.handle_key(KeyCode::Char('a'));
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("Alerts"));
        assert!(out.contains("missed_blocks"));

        // Help overlay
        app.handle_key(KeyCode::Char('?'));
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("valtop Help"));
        assert!(out.contains("Keybindings"));
    }

    #[test]
    fn render_narrow_overview_alerts_and_help() {
        let mut app = demo_app();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        // Overview (stacked layout on < 100 cols)
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("valtop"));
        assert!(out.contains("cosmoshub"));
        assert!(out.contains("Details:"));

        // Alerts view
        app.handle_key(KeyCode::Char('a'));
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("Alerts"));

        // Help overlay
        app.handle_key(KeyCode::Char('?'));
        terminal.draw(|f| render(f, &app)).unwrap();
        let out = buffer_text(&terminal);
        assert!(out.contains("valtop Help"));
    }
}
