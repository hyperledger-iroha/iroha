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
    /// Read every counter.
    #[must_use]
    pub fn snapshot(&self) -> PrivateReadMetricsSnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        PrivateReadMetricsSnapshot {
            refused: read(&self.refused),
            completed: read(&self.completed),
            failed: read(&self.failed),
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
        let mut rendered = String::new();
        metrics.snapshot().render(&mut rendered, "mode=\"exit\"");
        for line in [
            "soranet_private_read_refused_total{mode=\"exit\"} 1",
            "soranet_private_read_completed_total{mode=\"exit\"} 1",
            "soranet_private_read_failed_total{mode=\"exit\"} 2",
        ] {
            assert!(
                rendered.lines().any(|found| found == line),
                "{line}\n{rendered}"
            );
        }
    }
}
