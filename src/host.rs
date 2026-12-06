use crate::model::HostMetrics;

#[derive(Default)]
pub struct HostCollector;

impl HostCollector {
    pub fn new() -> Self {
        Self
    }

    pub fn collect(&mut self) -> HostMetrics {
        HostMetrics::default()
    }
}
