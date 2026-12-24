//! Counters of the Kaigi exit route. Their labels are fixed, so no peer can add a series.
use super::saturating_add;
use iroha_data_model::soranet::kaigi_route::KaigiRouteCloseV1;
use std::{
    fmt::Write as _,
    sync::atomic::{AtomicU64, Ordering},
};

const CODES: [&str; 8] = [
    "left",
    "refused",
    "expired",
    "revoked",
    "budget",
    "slow",
    "busy",
    "unavailable",
];
/// Index after the last code: the member's circuit ended with the route still open.
const CIRCUIT_CLOSED: usize = CODES.len();

/// Mutable counters of the Kaigi exit route.
#[derive(Debug, Default)]
pub struct KaigiMetrics {
    opened: AtomicU64,
    active: AtomicU64,
    renewed: AtomicU64,
    refused: [AtomicU64; CODES.len()],
    closed: [AtomicU64; CODES.len() + 1],
    to_hub_bytes: AtomicU64,
    to_member_bytes: AtomicU64,
}
impl KaigiMetrics {
    /// Count a route whose ticket was consumed. [`Self::record_closed`] must follow once.
    pub fn record_opened(&self) {
        saturating_add(&self.opened, 1);
        self.active.fetch_add(1, Ordering::Relaxed);
    }
    /// Count a route that ended with `code`, or with its circuit.
    pub fn record_closed(&self, code: Option<KaigiRouteCloseV1>) {
        self.active.fetch_sub(1, Ordering::Relaxed);
        saturating_add(
            &self.closed[code.map_or(CIRCUIT_CLOSED, |code| code as usize)],
            1,
        );
    }
    /// Count a route that was refused before its ticket was consumed.
    pub fn record_refused(&self, code: KaigiRouteCloseV1) {
        saturating_add(&self.refused[code as usize], 1);
    }
    /// Count a renewal the hub accepted.
    pub fn record_renewed(&self) {
        saturating_add(&self.renewed, 1);
    }
    /// Count record bodies passed to a hub.
    pub fn record_to_hub(&self, bytes: u64) {
        saturating_add(&self.to_hub_bytes, bytes);
    }
    /// Count record bodies passed to a member.
    pub fn record_to_member(&self, bytes: u64) {
        saturating_add(&self.to_member_bytes, bytes);
    }
    /// Read every counter.
    #[must_use]
    pub fn snapshot(&self) -> KaigiMetricsSnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        KaigiMetricsSnapshot {
            opened: read(&self.opened),
            active: read(&self.active),
            renewed: read(&self.renewed),
            refused: std::array::from_fn(|code| read(&self.refused[code])),
            closed: std::array::from_fn(|code| read(&self.closed[code])),
            to_hub_bytes: read(&self.to_hub_bytes),
            to_member_bytes: read(&self.to_member_bytes),
        }
    }
}

/// Values of the Kaigi route counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KaigiMetricsSnapshot {
    /// Routes whose ticket was consumed.
    pub opened: u64,
    /// Routes open now.
    pub active: u64,
    /// Renewals the hubs accepted.
    pub renewed: u64,
    /// Refused routes by close code.
    pub refused: [u64; CODES.len()],
    /// Ended routes by close code. The last entry counts routes that ended with their circuit.
    pub closed: [u64; CODES.len() + 1],
    /// Bytes of record bodies passed to hubs.
    pub to_hub_bytes: u64,
    /// Bytes of record bodies passed to members.
    pub to_member_bytes: u64,
}
impl KaigiMetricsSnapshot {
    /// Append the counters in the Prometheus text format under the relay's common `labels`.
    pub(super) fn render(&self, output: &mut String, labels: &str) {
        for (name, kind, help, value) in [
            (
                "soranet_kaigi_routes_opened_total",
                "counter",
                "Kaigi routes whose ticket was consumed.",
                self.opened,
            ),
            (
                "soranet_kaigi_routes_active",
                "gauge",
                "Kaigi routes open now.",
                self.active,
            ),
            (
                "soranet_kaigi_routes_renewed_total",
                "counter",
                "Kaigi route renewals accepted by a hub.",
                self.renewed,
            ),
        ] {
            let _ = writeln!(output, "# HELP {name} {help}\n# TYPE {name} {kind}");
            let _ = writeln!(output, "{name}{{{labels}}} {value}");
        }
        let family = |output: &mut String, name, help, label, series: &[(&str, u64)]| {
            let _ = writeln!(output, "# HELP {name} {help}\n# TYPE {name} counter");
            for (series, value) in series {
                let _ = writeln!(output, "{name}{{{labels},{label}=\"{series}\"}} {value}");
            }
        };
        let codes = |values: &[u64]| -> Vec<(&str, u64)> {
            CODES
                .into_iter()
                .chain(["circuit_closed"])
                .zip(values.iter().copied())
                .collect()
        };
        family(
            output,
            "soranet_kaigi_routes_refused_total",
            "Kaigi routes refused before their ticket was consumed, by close code.",
            "code",
            &codes(&self.refused),
        );
        family(
            output,
            "soranet_kaigi_routes_closed_total",
            "Kaigi routes ended, by close code.",
            "code",
            &codes(&self.closed),
        );
        family(
            output,
            "soranet_kaigi_forwarded_bytes_total",
            "Record bytes forwarded on Kaigi routes.",
            "direction",
            &[
                ("to_hub", self.to_hub_bytes),
                ("to_member", self.to_member_bytes),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_follow_routes_and_render_under_fixed_labels() {
        let metrics = KaigiMetrics::default();
        for _ in 0..3 {
            metrics.record_opened();
        }
        metrics.record_renewed();
        metrics.record_closed(Some(KaigiRouteCloseV1::Budget));
        metrics.record_closed(None);
        metrics.record_refused(KaigiRouteCloseV1::Unavailable);
        metrics.record_to_hub(5);
        metrics.record_to_hub(7);
        metrics.record_to_member(u64::MAX);
        metrics.record_to_member(1);
        let snapshot = metrics.snapshot();
        assert_eq!((snapshot.opened, snapshot.active), (3, 1));
        let mut rendered = String::new();
        snapshot.render(&mut rendered, "mode=\"exit\"");
        for line in [
            "soranet_kaigi_routes_opened_total{mode=\"exit\"} 3",
            "soranet_kaigi_routes_active{mode=\"exit\"} 1",
            "soranet_kaigi_routes_renewed_total{mode=\"exit\"} 1",
            "soranet_kaigi_routes_refused_total{mode=\"exit\",code=\"unavailable\"} 1",
            "soranet_kaigi_routes_refused_total{mode=\"exit\",code=\"left\"} 0",
            "soranet_kaigi_routes_closed_total{mode=\"exit\",code=\"budget\"} 1",
            "soranet_kaigi_routes_closed_total{mode=\"exit\",code=\"circuit_closed\"} 1",
            "soranet_kaigi_forwarded_bytes_total{mode=\"exit\",direction=\"to_hub\"} 12",
            "soranet_kaigi_forwarded_bytes_total{mode=\"exit\",direction=\"to_member\"} 18446744073709551615",
        ] {
            assert!(
                rendered.lines().any(|found| found == line),
                "{line}\n{rendered}"
            );
        }
        assert!(!rendered.contains("refused_total{mode=\"exit\",code=\"circuit_closed\"}"));
    }

    #[test]
    fn every_close_code_has_its_own_label() {
        for (index, label) in CODES.iter().enumerate() {
            let code = KaigiRouteCloseV1::from_u8(index as u8).expect("close code");
            assert_eq!(*label, format!("{code:?}").to_lowercase());
        }
        assert!(KaigiRouteCloseV1::from_u8(CODES.len() as u8).is_none());
    }
}
