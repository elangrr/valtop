use crate::config::Config;
use crate::model::AppSnapshot;
use anyhow::Result;
use crossterm::event::KeyCode;
use ratatui::Frame;

pub struct AppState {
    pub snapshot: AppSnapshot,
}

impl AppState {
    pub fn new(snapshot: AppSnapshot) -> Self {
        Self { snapshot }
    }

    pub fn update_snapshot(&mut self, snapshot: AppSnapshot) {
        self.snapshot = snapshot;
    }

    pub fn handle_key(&mut self, _code: KeyCode) -> bool {
        false
    }
}

pub fn render(_frame: &mut Frame<'_>, _app: &AppState) {}

pub async fn run_tui(_cfg: Config, _demo: bool) -> Result<()> {
    Ok(())
}
