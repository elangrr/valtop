use crate::model::HostMetrics;
use std::path::Path;
use sysinfo::{Disks, System};

/// Collects local host CPU, memory, disk, uptime, and load metrics via `sysinfo`.
pub struct HostCollector {
    system: System,
    disks: Disks,
}

impl Default for HostCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl HostCollector {
    /// Initializes system and disk handles with an initial refresh so CPU deltas
    /// can be computed on subsequent [`collect`](Self::collect) calls.
    pub fn new() -> Self {
        let mut system = System::new();
        system.refresh_cpu_usage();
        system.refresh_memory();
        let disks = Disks::new_with_refreshed_list();
        Self { system, disks }
    }

    /// Refreshes and returns a snapshot of local host resource metrics.
    pub fn collect(&mut self) -> HostMetrics {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.disks.refresh(true);

        let hostname = System::host_name()
            .filter(|h| !h.trim().is_empty())
            .unwrap_or_else(|| "localhost".to_string());

        let raw_cpu = self.system.global_cpu_usage();
        let cpu_usage_pct = if raw_cpu.is_finite() {
            raw_cpu.clamp(0.0, 100.0)
        } else {
            0.0
        };

        let memory_total_bytes = self.system.total_memory();
        let memory_used_bytes = self.system.used_memory().min(memory_total_bytes);

        let (disk_used_bytes, disk_total_bytes) = self.select_disk_usage();

        let uptime_secs = System::uptime();
        let load_avg_1m = System::load_average().one;

        HostMetrics {
            hostname,
            cpu_usage_pct,
            memory_used_bytes,
            memory_total_bytes,
            disk_used_bytes,
            disk_total_bytes,
            uptime_secs,
            load_avg_1m,
        }
    }

    /// Selects the root (`/`) mount if present with non-zero capacity, otherwise
    /// falls back to the largest mounted disk so this works across Linux, macOS,
    /// and Windows.
    fn select_disk_usage(&self) -> (u64, u64) {
        let root_disk = self
            .disks
            .list()
            .iter()
            .find(|d| d.mount_point() == Path::new("/") && d.total_space() > 0);

        let chosen = root_disk.or_else(|| self.disks.list().iter().max_by_key(|d| d.total_space()));

        match chosen {
            Some(disk) => {
                let total = disk.total_space();
                let available = disk.available_space();
                let used = total.saturating_sub(available);
                (used, total)
            }
            None => (0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_returns_valid_metrics() {
        let mut collector = HostCollector::new();
        let metrics = collector.collect();

        assert!(
            metrics.memory_total_bytes > 0,
            "expected positive total memory, got {}",
            metrics.memory_total_bytes
        );
        assert!(!metrics.hostname.is_empty(), "expected non-empty hostname");
        assert!(
            (0.0..=100.0).contains(&metrics.cpu_usage_pct),
            "cpu_usage_pct out of range: {}",
            metrics.cpu_usage_pct
        );
        assert!(
            (0.0..=100.0).contains(&metrics.memory_pct()),
            "memory_pct out of range: {}",
            metrics.memory_pct()
        );
        assert!(
            (0.0..=100.0).contains(&metrics.disk_pct()),
            "disk_pct out of range: {}",
            metrics.disk_pct()
        );
        assert!(metrics.memory_used_bytes <= metrics.memory_total_bytes);
        assert!(metrics.disk_used_bytes <= metrics.disk_total_bytes);
    }

    #[test]
    fn default_constructor_works() {
        let mut collector = HostCollector::default();
        let metrics = collector.collect();
        assert!(metrics.memory_total_bytes > 0);
        assert!(!metrics.hostname.is_empty());
    }
}
