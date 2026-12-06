use crate::model::{AppSnapshot, HostMetrics};
use chrono::Utc;

#[derive(Default)]
pub struct DemoState;

impl DemoState {
    pub fn new() -> Self {
        Self
    }

    pub fn tick(&mut self) -> AppSnapshot {
        AppSnapshot {
            generated_at: Utc::now(),
            host: HostMetrics::default(),
            validators: Vec::new(),
            recent_alerts: Vec::new(),
        }
    }
}
