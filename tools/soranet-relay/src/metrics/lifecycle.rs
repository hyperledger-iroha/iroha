//! Counters for what the relay could not complete or record in time.
use super::saturating_add;
use std::{
    fmt::Write as _,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// Mutable lifecycle counters.
#[derive(Debug, Default)]
pub struct LifecycleMetrics {
    late_circuits: AtomicU64,
    unfinished_circuits: AtomicU64,
    admin_accept_errors: AtomicU64,
    admission_faults: AtomicU64,
    lost_compliance_records: Arc<AtomicU64>,
}
impl LifecycleMetrics {
    /// Count circuits that were still open when the drain time was over.
    ///
    /// This is not exported, because nobody reads the metrics of a relay that has just stopped.
    pub fn record_late_circuits(&self, circuits: usize) {
        saturating_add(
            &self.late_circuits,
            u64::try_from(circuits).unwrap_or(u64::MAX),
        );
    }
    /// Count circuits whose last records were not completed in time.
    pub fn record_unfinished_circuits(&self, circuits: usize) {
        saturating_add(
            &self.unfinished_circuits,
            u64::try_from(circuits).unwrap_or(u64::MAX),
        );
    }
    /// Count a connection that the admin listener could not accept.
    pub fn record_admin_accept_error(&self) {
        saturating_add(&self.admin_accept_errors, 1);
    }
    /// Count a client that was refused because the relay could not check its credential.
    pub fn record_admission_fault(&self) {
        saturating_add(&self.admission_faults, 1);
    }
    /// The counter that the compliance log writes to.
    #[must_use]
    pub fn lost_compliance_records(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.lost_compliance_records)
    }
    /// Read every counter.
    #[must_use]
    pub fn snapshot(&self) -> LifecycleMetricsSnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        LifecycleMetricsSnapshot {
            late_circuits: read(&self.late_circuits),
            unfinished_circuits: read(&self.unfinished_circuits),
            admin_accept_errors: read(&self.admin_accept_errors),
            admission_faults: read(&self.admission_faults),
            lost_compliance_records: read(&self.lost_compliance_records),
        }
    }
}

/// Values of the lifecycle counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleMetricsSnapshot {
    /// Circuits that were still open when the drain time was over.
    pub late_circuits: u64,
    /// Circuits whose last records were not completed in time.
    pub unfinished_circuits: u64,
    /// Connections that the admin listener could not accept.
    pub admin_accept_errors: u64,
    /// Clients refused because the relay could not check their credential.
    pub admission_faults: u64,
    /// Compliance records that are not in the log.
    pub lost_compliance_records: u64,
}
impl LifecycleMetricsSnapshot {
    /// Append the counters in the Prometheus text format under the relay's common `labels`.
    pub(super) fn render(&self, output: &mut String, labels: &str) {
        for (name, help, value) in [
            (
                "soranet_circuits_unfinished_total",
                "Circuits whose last records were not completed in time.",
                self.unfinished_circuits,
            ),
            (
                "soranet_admin_accept_errors_total",
                "Connections that the admin listener could not accept.",
                self.admin_accept_errors,
            ),
            (
                "soranet_admission_faults_total",
                "Clients refused because the relay could not check their credential.",
                self.admission_faults,
            ),
            (
                "soranet_compliance_records_lost_total",
                "Compliance records that are not in the log.",
                self.lost_compliance_records,
            ),
        ] {
            let _ = writeln!(output, "# HELP {name} {help}\n# TYPE {name} counter");
            let _ = writeln!(output, "{name}{{{labels}}} {value}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_render_under_the_common_labels() {
        let metrics = LifecycleMetrics::default();
        metrics.record_late_circuits(3);
        metrics.record_late_circuits(0);
        metrics.record_unfinished_circuits(1);
        metrics.record_admin_accept_error();
        metrics.record_admin_accept_error();
        for _ in 0..5 {
            metrics.record_admission_fault();
        }
        metrics
            .lost_compliance_records()
            .fetch_add(4, Ordering::Relaxed);
        assert_eq!(metrics.snapshot().late_circuits, 3);
        let mut rendered = String::new();
        metrics.snapshot().render(&mut rendered, "mode=\"exit\"");
        for line in [
            "soranet_circuits_unfinished_total{mode=\"exit\"} 1",
            "soranet_admin_accept_errors_total{mode=\"exit\"} 2",
            "soranet_admission_faults_total{mode=\"exit\"} 5",
            "soranet_compliance_records_lost_total{mode=\"exit\"} 4",
        ] {
            assert!(
                rendered.lines().any(|found| found == line),
                "{line}\n{rendered}"
            );
        }
    }
}
