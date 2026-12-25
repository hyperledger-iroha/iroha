//! Counters of the private-read listener.
//!
//! They say how connections ended and carry no label for a peer, a neighbour
//! relay, a hop role or content.
use super::saturating_add;
use std::{
    fmt::Write as _,
    sync::atomic::{AtomicU64, Ordering},
};

/// Mutable private-read counters.
#[derive(Debug, Default)]
pub struct PrivateReadMetrics {
    refused: AtomicU64,
    completed: AtomicU64,
    failed: AtomicU64,
    ledger_faults: AtomicU64,
}
impl PrivateReadMetrics {
    /// Count a connection that found every slot taken.
    pub fn record_refused(&self) {
        saturating_add(&self.refused, 1);
    }
    /// Count an admitted connection that has ended.
    pub fn record_ended(&self, complete: bool) {
        saturating_add(
            if complete {
                &self.completed
            } else {
                &self.failed
            },
            1,
        );
    }
    /// Record how many tickets the ledger has refused through its own fault since the start.
    /// Returns whether these are the first ones.
    pub fn observe_ledger_faults(&self, total: u64) -> bool {
        self.ledger_faults.fetch_max(total, Ordering::Relaxed) == 0 && total != 0
    }
    /// Read every counter.
    #[must_use]
    pub fn snapshot(&self) -> PrivateReadMetricsSnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        PrivateReadMetricsSnapshot {
            refused: read(&self.refused),
            completed: read(&self.completed),
            failed: read(&self.failed),
            ledger_faults: read(&self.ledger_faults),
        }
    }
}

/// Values of the private-read counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrivateReadMetricsSnapshot {
    /// Connections refused before the TLS handshake because every slot was taken.
    pub refused: u64,
    /// Complete circuits.
    pub completed: u64,
    /// Every other admitted connection, including peers without a valid ticket.
    pub failed: u64,
    /// Tickets refused because the ledger of spent tickets is full or cannot be used.
    pub ledger_faults: u64,
}
impl PrivateReadMetricsSnapshot {
    /// Append the counters in the Prometheus text format under the relay's common `labels`.
    pub(super) fn render(&self, output: &mut String, labels: &str) {
        for (name, help, value) in [
            (
                "soranet_private_read_refused_total",
                "Private-read connections refused because every slot was taken.",
                self.refused,
            ),
            (
                "soranet_private_read_completed_total",
                "Complete private-read circuits.",
                self.completed,
            ),
            (
                "soranet_private_read_failed_total",
                "Admitted private-read connections that did not complete a circuit.",
                self.failed,
            ),
            (
                "soranet_private_read_ledger_faults_total",
                "Private-read tickets refused because the ledger of this relay is full or cannot be used.",
                self.ledger_faults,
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
        let metrics = PrivateReadMetrics::default();
        metrics.record_refused();
        metrics.record_ended(true);
        metrics.record_ended(false);
        metrics.record_ended(false);
        for (total, first) in [(0, false), (2, true), (3, false), (2, false)] {
            assert_eq!(metrics.observe_ledger_faults(total), first, "{total}");
        }
        let mut rendered = String::new();
        metrics.snapshot().render(&mut rendered, "mode=\"exit\"");
        for line in [
            "soranet_private_read_refused_total{mode=\"exit\"} 1",
            "soranet_private_read_completed_total{mode=\"exit\"} 1",
            "soranet_private_read_failed_total{mode=\"exit\"} 2",
            "soranet_private_read_ledger_faults_total{mode=\"exit\"} 3",
        ] {
            assert!(
                rendered.lines().any(|found| found == line),
                "{line}\n{rendered}"
            );
        }
    }
}
