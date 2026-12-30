//! Stable peer identity, observed health transitions and incident timing.
use super::{
    Color, EventSeverity, MONITOR_THEME as THEME,
    analysis::{Assessment, History, Progress},
    consensus::{Lane, Round},
    fetch::{NoticeKind, NoticeLevel, PeerSnapshot},
};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

const SIGNED_READ_FAILED: &str = "Signed read failed · check Consensus and Data spaces";

#[derive(Debug)]
pub(super) struct EventEntry {
    pub utc: u64,
    pub severity: EventSeverity,
    pub message: String,
}

pub(super) fn timestamp(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn push_event(
    events: &mut VecDeque<EventEntry>,
    utc: u64,
    severity: EventSeverity,
    message: String,
) {
    if events.len() >= 32 {
        events.pop_front();
    }
    events.push_back(EventEntry {
        utc,
        severity,
        message,
    });
}

// Descending severity is also the default sort order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum PeerHealth {
    Healthy,
    Pending,
    Metrics,
    Degraded,
    Behind,
    Stale,
    Stalled,
    Invalid,
    Unavailable,
    Offline,
    Halted,
}

impl PeerHealth {
    pub fn label(self) -> &'static str {
        match self {
            Self::Healthy => "OK",
            Self::Pending => "INIT",
            Self::Metrics => "METRICS",
            Self::Degraded => "WARN",
            Self::Behind => "BEHIND",
            Self::Stale => "STALE",
            Self::Stalled => "STALLED",
            Self::Invalid => "INVALID",
            Self::Unavailable => "NO DATA",
            Self::Offline => "DOWN",
            Self::Halted => "HALTED",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Self::Healthy => THEME.healthy,
            Self::Pending => THEME.pending,
            Self::Offline | Self::Halted => THEME.danger,
            _ => THEME.warning,
        }
    }
}

pub(super) struct PeerSlot {
    pub endpoint: String,
    name: String,
    ordinal: usize,
    pub latest: Option<PeerSnapshot>,
    pub history: History,
    pub assessment: Assessment,
    pub health: PeerHealth,
    pub gas: VecDeque<Option<u64>>,
    pub last_height: Option<u64>,
    pub outage: Option<Instant>,
    lag_since: Option<Instant>,
    signed_failure_since: Option<Instant>,
    reconnecting_lanes: bool,
    starting_lanes: BTreeMap<[u8; 32], Instant>,
    reported: PeerHealth,
    reported_since: Option<Instant>,
}

impl PeerSlot {
    pub fn new(index: usize, endpoint: String) -> Self {
        let name = if endpoint.starts_with("stub://") {
            format!("peer-{}", index + 1)
        } else {
            endpoint
                .split_once("://")
                .map_or(endpoint.as_str(), |(_, host)| host)
                .to_owned()
        };
        Self {
            endpoint,
            name,
            ordinal: index + 1,
            latest: None,
            history: History::default(),
            assessment: Assessment::default(),
            health: PeerHealth::Pending,
            gas: VecDeque::new(),
            last_height: None,
            outage: None,
            lag_since: None,
            signed_failure_since: None,
            reconnecting_lanes: false,
            starting_lanes: BTreeMap::new(),
            reported: PeerHealth::Pending,
            reported_since: None,
        }
    }
    pub fn display_name(&self) -> &str {
        &self.name
    }

    // Clipped URLs keep an invariant identifier and the distinguishable suffix/port.
    pub fn short_name(&self, width: usize) -> String {
        if self.name.len() <= width {
            return self.name.clone();
        }
        let prefix = format!("#{}…", self.ordinal);
        let n = width.saturating_sub(prefix.chars().count());
        let suffix = self
            .name
            .chars()
            .skip(self.name.chars().count().saturating_sub(n));
        prefix + &suffix.collect::<String>()
    }

    pub fn latest_height(&self) -> u64 {
        self.latest
            .as_ref()
            .and_then(|s| s.status.as_ref())
            .map_or(0, |s| s.blocks)
    }
    pub fn latency_millis(&self) -> u128 {
        self.latest
            .as_ref()
            .and_then(|s| s.latency)
            .map_or(u128::MAX, |d| d.as_millis())
    }
    pub fn round(&self) -> Option<&Round> {
        self.latest.as_ref()?.details.global.as_ref()
    }

    pub fn update(
        &mut self,
        mut sample: PeerSnapshot,
        now: Instant,
        utc: u64,
        events: &mut VecDeque<EventEntry>,
        show_gas: bool,
    ) {
        // A returning peer can expose restored lane records before its drivers
        // publish their first rounds. Only a transport outage opens this window.
        // A failed signed read alone must not excuse a missing local instance.
        if self.health == PeerHealth::Offline {
            self.reconnecting_lanes = true;
            self.starting_lanes.clear();
        }
        if let (Some(global), Some(lanes)) = (&sample.details.global, &mut sample.details.lanes) {
            // Consume the window on the first complete pair of consensus reads.
            // Partial polls and advancing heights never reset an existing timer.
            let reconnected = std::mem::take(&mut self.reconnecting_lanes);
            let previous = std::mem::take(&mut self.starting_lanes);
            for lane in lanes {
                if lane.instance.is_some() || global.applied_height < lane.active_from {
                    continue;
                }
                let since = previous.get(&lane.incarnation).copied().or_else(|| {
                    (reconnected || global.applied_height == lane.active_from).then_some(now)
                });
                if let Some(since) = since {
                    self.starting_lanes.insert(lane.incarnation, since);
                    lane.starting = now.saturating_duration_since(since) < Duration::from_secs(5);
                }
            }
        }
        let recovering = self.outage.is_some() && sample.status.is_some();
        if let Some(status) = &sample.status {
            self.history.record(status, now);
            self.last_height = Some(status.blocks);
            if let Some(start) = self.outage.take() {
                push_event(
                    events,
                    utc,
                    EventSeverity::Recovery,
                    format!(
                        "{}: telemetry restored after {}s",
                        self.name,
                        now.saturating_duration_since(start).as_secs()
                    ),
                );
            } else if self.latest.is_none() {
                push_event(
                    events,
                    utc,
                    EventSeverity::Recovery,
                    format!("{}: telemetry online", self.name),
                );
            }
        } else {
            self.history.interrupted();
            self.outage.get_or_insert(now);
        }
        if show_gas {
            if self.gas.len() == 180 {
                self.gas.pop_front();
            }
            self.gas.push_back(sample.metrics.gas_used);
        }
        let before = self.latest.as_ref().and_then(PeerSnapshot::primary_notice);
        let after = sample.primary_notice();
        // A crash can break a pooled connection before new connections are
        // refused. Keep the latest diagnostic without opening a second incident.
        let still_offline = self.health == PeerHealth::Offline
            && after.is_some_and(|notice| notice.kind == NoticeKind::StatusFetchFailed)
            && !sample.received_response();
        if before != after && !still_offline {
            // Keep routine capability announcements out of the recovery burst.
            if let Some(alert) =
                after.filter(|notice| !recovering || notice.level != NoticeLevel::Info)
            {
                push_event(
                    events,
                    utc,
                    alert.level.into(),
                    format!(
                        "{}: {}",
                        self.name,
                        alert.message.replace(&self.endpoint, "")
                    ),
                );
            } else if self.latest.as_ref().is_some_and(|s| s.status.is_some())
                && sample.status.is_some()
            {
                push_event(
                    events,
                    utc,
                    EventSeverity::Recovery,
                    format!("{}: telemetry notice cleared", self.name),
                );
            }
        }
        self.latest = Some(sample);
    }

    /// Combine the public status window with the latest lane read. A restarted
    /// peer may have an empty queue while durable frames await a global merge.
    pub fn assess(&self, now: Instant, refresh: Duration, tip: Option<u64>) -> Assessment {
        let mut assessment = self.history.assess(now, refresh, tip);
        // A global height advance may merge only some lanes. A gap on another
        // lane is independent of both queue progress and the stall timer.
        if !assessment.stale
            && let Some(sample) = &self.latest
            && sample.status.is_some()
        {
            assessment.unmerged = sample.details.lanes().iter().any(Lane::has_unmerged_work);
        }
        assessment
    }

    // Signed read failures have their own incident lifetime, independent of lag.
    fn primary_health(&self) -> PeerHealth {
        let Some(sample) = &self.latest else {
            return PeerHealth::Pending;
        };
        if self.round().is_some_and(|r| r.halted.is_some()) {
            return PeerHealth::Halted;
        }
        if sample.status.is_none() {
            return match sample.primary_notice().map(|n| n.kind) {
                Some(NoticeKind::StatusFetchFailed) if !sample.received_response() => {
                    PeerHealth::Offline
                }
                Some(NoticeKind::StatusParseFailed | NoticeKind::StatusPayloadTooLarge) => {
                    PeerHealth::Invalid
                }
                _ => PeerHealth::Unavailable,
            };
        }
        if self.assessment.stale {
            return PeerHealth::Stale;
        }
        if self.assessment.progress == Progress::Stalled {
            return PeerHealth::Stalled;
        }
        if self.assessment.lag.is_some_and(|n| n > 0) {
            return PeerHealth::Behind;
        }
        if self.assessment.saturated
            || self.assessment.sealed_lanes > 0
            || self.round().is_some_and(|r| r.unanchored || r.awaiting)
            || sample.details.lane_issue().is_some()
        {
            return PeerHealth::Degraded;
        }
        if sample
            .primary_notice()
            .is_some_and(|notice| notice.level != NoticeLevel::Info)
        {
            return PeerHealth::Metrics;
        }
        PeerHealth::Healthy
    }

    fn track_signed_reads(&mut self, now: Instant, utc: u64, events: &mut VecDeque<EventEntry>) {
        // A returning peer can catch up within the lag grace period. Retain
        // signed read failures even when the next poll resolves both issues.
        let signed = self.latest.as_ref().filter(|sample| {
            sample.status.is_some() && !self.assessment.stale && sample.details.signed
        });
        if signed.is_some_and(|sample| sample.details.signed_read_failed()) {
            if self.signed_failure_since.is_none() {
                self.signed_failure_since = Some(now);
                push_event(
                    events,
                    utc,
                    EventSeverity::Warning,
                    format!("{}: {SIGNED_READ_FAILED}", self.name),
                );
            }
        } else if let Some(start) = self.signed_failure_since.take()
            && signed.is_some_and(|sample| {
                sample.details.global.is_some() && sample.details.lanes.is_some()
            })
        {
            let elapsed = now.saturating_duration_since(start).as_secs();
            push_event(
                events,
                utc,
                EventSeverity::Recovery,
                format!("{}: Signed reads restored after {elapsed}s", self.name),
            );
        }
    }

    pub fn transition(&mut self, now: Instant, utc: u64, events: &mut VecDeque<EventEntry>) {
        self.track_signed_reads(now, utc, events);
        let primary = self.primary_health();
        self.health = if self.signed_failure_since.is_some() {
            primary.max(PeerHealth::Degraded)
        } else {
            primary
        };
        // Keep sub-poll discrepancies out of the incident log, even when a
        // different alert remains active before and after the discrepancy.
        let since = if primary == PeerHealth::Behind {
            let start = *self.lag_since.get_or_insert(now);
            if now.saturating_duration_since(start) < Duration::from_secs(2) {
                return;
            }
            start
        } else {
            self.lag_since = None;
            now
        };
        if self.reported == primary {
            return;
        }
        let previous = std::mem::replace(&mut self.reported, primary);
        let previous_since = self.reported_since.take();
        let severity = match primary {
            PeerHealth::Healthy => {
                if let Some(start) = previous_since {
                    let elapsed = now.saturating_duration_since(start).as_secs();
                    push_event(
                        events,
                        utc,
                        EventSeverity::Recovery,
                        format!(
                            "{}: {} cleared after {elapsed}s",
                            self.name,
                            previous.label()
                        ),
                    );
                }
                return;
            }
            PeerHealth::Halted => EventSeverity::Critical,
            PeerHealth::Stale | PeerHealth::Stalled | PeerHealth::Degraded | PeerHealth::Behind => {
                EventSeverity::Warning
            }
            // HTTP notices and outage recovery already include the relevant cause.
            _ => return,
        };
        self.reported_since = Some(since);
        push_event(
            events,
            utc,
            severity,
            format!(
                "{}: {} · {}",
                self.name,
                primary.label(),
                self.primary_note(primary)
            ),
        );
    }

    pub fn note(&self) -> String {
        if self.signed_failure_since.is_none() {
            return self.primary_note(self.health);
        }
        let primary = self.primary_health();
        if primary == PeerHealth::Healthy && !self.assessment.unmerged {
            return SIGNED_READ_FAILED.into();
        }
        format!("{} · {SIGNED_READ_FAILED}", self.primary_note(primary))
    }

    fn primary_note(&self, health: PeerHealth) -> String {
        let mut note = match health {
            PeerHealth::Pending => "Waiting for first poll".into(),
            PeerHealth::Stale => "Observation stopped updating · check status source".into(),
            PeerHealth::Behind => {
                let lag = self.assessment.lag.unwrap_or_default();
                let unit = if lag == 1 { "block" } else { "blocks" };
                format!("{lag} {unit} behind observed tip · check sync")
            }
            PeerHealth::Stalled => {
                "Queued work without progress for 15s · inspect consensus".into()
            }
            PeerHealth::Halted => {
                format!(
                    "Consensus halted · {}",
                    self.round()
                        .and_then(|r| r.halted.as_deref())
                        .unwrap_or("check node logs")
                )
            }
            PeerHealth::Degraded if self.assessment.saturated => {
                "Queue saturated · inspect pipeline".into()
            }
            PeerHealth::Degraded if self.assessment.sealed_lanes > 0 => {
                "Sealed lanes · check governance manifests".into()
            }
            PeerHealth::Degraded
                if let Some((lane, issue)) =
                    self.latest.as_ref().and_then(|s| s.details.lane_issue()) =>
            {
                format!("Lane {} {issue} · inspect Data spaces", lane.lane)
            }
            PeerHealth::Degraded => "Check configuration and anchor in Consensus".into(),
            _ => {
                let Some(notice) = self
                    .latest
                    .as_ref()
                    .and_then(PeerSnapshot::primary_notice)
                    .filter(|n| {
                        n.level != NoticeLevel::Info || n.kind == NoticeKind::MetricsUnavailable
                    })
                else {
                    return self.assessment.progress_description();
                };
                notice.message.replace(&self.endpoint, "")
            }
        };
        // The returning peer may be behind the fleet and still have locally
        // applied frames beyond its own merge frontier. Surface both facts.
        if self.assessment.unmerged {
            note.push_str(" · unmerged");
        }
        note
    }
}
