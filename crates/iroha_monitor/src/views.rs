//! Peer comparisons and selected-peer diagnostics for consensus, pipeline and data spaces.
use std::{collections::BTreeMap, fmt::Display, time::Duration};

use iroha_torii_shared::status::{
    NexusDataspaceCatalogStatus, NexusDataspaceTeuStatus, NexusLaneTeuStatus,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table},
};

use super::{
    AppState, MONITOR_THEME as THEME, PeerHealth, PeerSlot,
    analysis::Assessment,
    consensus::{Lane, LaneRounds, Round},
    fee_amount,
    fetch::PeerSnapshot,
    panel_block, render_gas_trend,
};

const UNKNOWN: &str = "—";

fn value(number: Option<impl Display>) -> String {
    number.map_or_else(|| UNKNOWN.into(), |n| n.to_string())
}

fn rate(number: Option<f64>) -> String {
    match number {
        Some(n) if n > 0.0 && n < 0.01 => "<0.01".into(),
        Some(n) => format!("{n:.2}"),
        None => UNKNOWN.into(),
    }
}

fn age(duration: Option<Duration>) -> String {
    match duration {
        None => UNKNOWN.into(),
        Some(d) if d.as_secs() < 1 => format!("{} ms", d.as_millis()),
        Some(d) if d.subsec_millis() == 0 => format!("{} s", d.as_secs()),
        Some(d) => format!("{}.{:03} s", d.as_secs(), d.subsec_millis()),
    }
}

fn key(id: &str) -> String {
    if id.len() > 22 && id.is_ascii() {
        format!("{}…{}", &id[..10], &id[id.len() - 8..])
    } else {
        id.to_owned()
    }
}

/// Pack whole label/value pairs across each line. The same lines determine the
/// scroll bounds, so narrow terminals keep access to fields below the fold.
struct Report {
    width: usize,
    lines: Vec<Line<'static>>,
}

impl Report {
    fn new(area: Rect) -> Self {
        Self {
            width: usize::from(area.width.saturating_sub(2)),
            lines: Vec::new(),
        }
    }

    fn heading(&mut self, text: impl Into<String>, color: Color) {
        let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
        let span = Span::styled(text.into(), style);
        if span.width() <= self.width {
            self.lines.push(Line::from(span));
            return;
        }
        // Preserve the end of long peer errors, aliases and lane warnings.
        let mut row = String::new();
        let mut used = 0;
        for grapheme in span.styled_graphemes(style) {
            let width = Span::raw(grapheme.symbol).width();
            if used > 0 && used + width > self.width {
                self.lines
                    .push(Line::styled(std::mem::take(&mut row), style));
                used = 0;
            }
            row.push_str(grapheme.symbol);
            used += width;
        }
        self.lines.push(Line::styled(row, style));
    }

    fn fields<const N: usize>(&mut self, fields: [(&str, String); N]) {
        let mut line = Line::default();
        for (label, text) in fields {
            let label = Span::styled(format!("{label} "), Style::default().fg(THEME.muted));
            let text = Span::styled(text, Style::default().fg(THEME.text));
            if !line.spans.is_empty() {
                if line.width() + 3 + label.width() + text.width() > self.width {
                    self.lines.push(std::mem::take(&mut line));
                } else {
                    line.push_span("   ");
                }
            }
            if label.width() + text.width() > self.width {
                // Preserve an entire counter on one line when only its label
                // would cause wrapping. Never present a prefix as a full value.
                self.heading(label.content.trim_end(), THEME.muted);
                self.heading(text.content, THEME.text);
                continue;
            }
            line.push_span(label);
            line.push_span(text);
        }
        if !line.spans.is_empty() {
            self.lines.push(line);
        }
    }

    fn render(self, frame: &mut Frame<'_>, area: Rect, app: &AppState) {
        let height = usize::from(area.height.saturating_sub(2));
        let count = self.lines.len();
        // PgUp/Dn move five lines. Shrink that step for shorter viewports
        // so successive pages never skip a diagnostic.
        let start = app.scroll_start(count, height);
        let mut title = if count > height && height > 0 {
            let range = format!("{}-{}/{count}", start + 1, start + height);
            if range.len() + 24 <= self.width {
                format!("{range} PgUp/Dn  ")
            } else {
                format!("{range}  ")
            }
        } else {
            String::new()
        };
        let mut border = THEME.accent;
        if let Some((_, slot)) = app.selected_peer() {
            if slot.health > PeerHealth::Pending {
                border = slot.health.color();
                if title.len() + slot.health.label().len() + 10 < self.width {
                    title.push_str(slot.health.label());
                    title.push_str("  ");
                }
            }
            title.push_str(&slot.short_name(self.width.saturating_sub(title.len() + 2)));
        }
        let visible: Vec<_> = self.lines.into_iter().skip(start).take(height).collect();
        frame.render_widget(
            Paragraph::new(visible).block(panel_block(title, border)),
            area,
        );
    }
}

#[derive(Clone, Copy)]
enum Comparison {
    Consensus,
    Pipeline,
}

impl Comparison {
    /// Drop trailing columns as space tightens. Exact values remain available in the report.
    fn columns(self) -> &'static [(&'static str, u16)] {
        match self {
            Self::Consensus => &[
                ("Committed", 10),
                ("Applied", 10),
                ("State", 8),
                ("View", 6),
                ("Progress", 10),
                ("Lag", 6),
                ("Changes", 8),
                ("Commit ms", 10),
                ("Sample", 9),
            ],
            Self::Pipeline => &[
                ("OK/s", 8),
                ("Rej/s", 8),
                ("State", 8),
                ("Queued", 8),
                ("In flight", 9),
                ("Rej %", 7),
                ("p95 ms", 8),
                ("Queue Δ", 9),
                ("Capacity", 9),
            ],
        }
    }

    fn row(self, slot: &PeerSlot) -> Vec<String> {
        let sample = &slot.assessment;
        let status = slot.latest.as_ref().and_then(|s| s.status.as_ref());
        match self {
            Self::Consensus => {
                let round = slot.round();
                vec![
                    value(round.map(|r| r.committed_height)),
                    value(round.map(|r| r.applied_height)),
                    slot.health.label().into(),
                    value(round.map(|r| r.view)),
                    sample.compact_progress().into(),
                    value(sample.lag),
                    value(status.map(|s| s.view_changes)),
                    value(status.filter(|s| s.blocks > 0).map(|s| s.commit_time_ms)),
                    age(sample.age),
                ]
            }
            Self::Pipeline => vec![
                rate(sample.tps),
                rate(sample.rejected_per_sec),
                slot.health.label().into(),
                value(status.map(|s| s.queue_queued)),
                value(status.map(|s| s.queue_inflight)),
                rate(sample.reject_pct),
                value(sample.commit_p95_ms),
                value(sample.queue_delta),
                value(
                    status
                        .and_then(|s| s.sumeragi.as_ref())
                        .map(|s| s.tx_queue_capacity),
                ),
            ],
        }
    }

    fn table(self, frame: &mut Frame<'_>, area: Rect, app: &AppState, visible: &[usize]) {
        // Keep a short peer ID visible alongside the selection marker and borders.
        const MIN_NAME_WIDTH: u16 = 15;
        let mut room = area.width.saturating_sub(MIN_NAME_WIDTH + 4);
        let columns = self.columns();
        let count = columns
            .iter()
            .take_while(|(_, width)| {
                if room <= *width {
                    return false;
                }
                room -= width + 1;
                true
            })
            .count();
        let columns = &columns[..count];
        let widths = std::iter::once(Constraint::Fill(1))
            .chain(columns.iter().map(|&(_, width)| Constraint::Length(width)));
        let header = Row::new(std::iter::once("Peer").chain(columns.iter().map(|c| c.0))).style(
            Style::default()
                .fg(THEME.muted)
                .add_modifier(Modifier::BOLD),
        );
        let capacity = usize::from(area.height.saturating_sub(3));
        let start = app
            .focus_position(visible)
            .saturating_sub(capacity / 2)
            .min(visible.len().saturating_sub(capacity));
        let end = (start + capacity).min(visible.len());
        let name_width = usize::from(room + MIN_NAME_WIDTH);
        let rows = visible[start..end].iter().map(|&index| {
            let slot = &app.peers[index];
            let selected = app.focus == Some(index);
            let marker = if selected { '›' } else { ' ' };
            let alert = if count < 3 && slot.health > PeerHealth::Pending {
                '!'
            } else {
                ' '
            };
            let name = Cell::from(format!("{marker}{alert}{}", slot.short_name(name_width)));
            let cells = self
                .row(slot)
                .into_iter()
                .zip(columns)
                .map(|(text, &(_, width))| {
                    // Never display the leading digits of a truncated height as the real height.
                    let span = Span::raw(text);
                    if span.width() > usize::from(width) {
                        Cell::from("…")
                    } else {
                        Cell::from(span)
                    }
                });
            let style = if selected {
                Style::default().fg(THEME.selected_fg).bg(THEME.selected_bg)
            } else if slot.health == PeerHealth::Healthy {
                Style::default().fg(THEME.text)
            } else {
                Style::default().fg(slot.health.color())
            };
            Row::new(std::iter::once(name).chain(cells)).style(style)
        });
        let title = match self {
            Self::Consensus => "Sumeragi rounds",
            Self::Pipeline => "Pipeline  ·  up to 60 s",
        };
        let title = format!("{title}   {}-{end}/{}", start + 1, visible.len());
        frame.render_widget(
            Table::new(rows, widths)
                .header(header)
                .block(panel_block(title, THEME.border)),
            area,
        );
    }

    fn render(self, frame: &mut Frame<'_>, mut area: Rect, app: &AppState) {
        let visible = app.visible_peer_indices();
        if visible.is_empty() {
            frame.render_widget(Paragraph::new("No peers match the current view"), area);
            return;
        }
        if matches!(self, Self::Pipeline) && app.show_gas_trend && area.height >= 19 {
            let [rest, trend] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(5)]).areas(area);
            render_gas_trend(frame, trend, app);
            area = rest;
        }
        if area.width >= 42 && area.height >= 12 {
            let height = (area.height / 2)
                .min(u16::try_from(visible.len().saturating_add(3)).unwrap_or(u16::MAX));
            let [top, rest] =
                Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(area);
            self.table(frame, top, app, &visible);
            area = rest;
        }
        let mut report = Report::new(area);
        inspect_peer(&mut report, app, |report, snapshot, sample| match self {
            Self::Consensus => consensus_report(report, snapshot, sample, app),
            Self::Pipeline => pipeline_report(report, snapshot, sample),
        });
        // Keep the full diagnosis visible before using spare rows for recent history.
        let reserved = u16::try_from(report.lines.len() + 2).unwrap_or(u16::MAX);
        let chart_height = (area.height.saturating_sub(reserved) / 3).min(8);
        if matches!(self, Self::Pipeline)
            && area.width >= 72
            && chart_height >= 4
            && let Some((_, slot)) = app.selected_peer()
            && slot.assessment.tps.is_some()
        {
            let [detail, queue, approved, commits] = Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(chart_height),
                Constraint::Length(chart_height),
                Constraint::Length(chart_height),
            ])
            .areas(area);
            area = detail;
            use super::overview::render_trend;
            let history = &slot.history;
            render_trend(
                frame,
                queue,
                "Queue by sample",
                history.queue_depths().map(Some),
                THEME.accent_alt,
            );
            render_trend(
                frame,
                approved,
                "Approvals between samples",
                history.approval_deltas().map(Some),
                THEME.healthy,
            );
            render_trend(
                frame,
                commits,
                "Commit ms by observed height",
                history.commit_times().map(Some),
                THEME.accent,
            );
        }
        report.render(frame, area, app);
    }
}

fn inspect_peer(
    report: &mut Report,
    app: &AppState,
    inspect: impl FnOnce(&mut Report, &PeerSnapshot, &Assessment),
) {
    let Some((_, slot)) = app.selected_peer() else {
        report.heading("No peers match the current view", THEME.muted);
        return;
    };
    let Some(snapshot) = slot.latest.as_ref() else {
        report.heading("Waiting for the first sample", THEME.muted);
        return;
    };
    let sample = &slot.assessment;
    if snapshot.status.is_none() {
        report.heading("Status unavailable", THEME.warning);
        if let Some(since) = slot.outage {
            report.fields([(
                "No status for",
                format!("{}s", app.now.saturating_duration_since(since).as_secs()),
            )]);
        }
        if let Some(height) = slot.last_height {
            report.fields([
                ("Last height", height.to_string()),
                ("Last seen", age(sample.age)),
            ]);
        }
    } else if sample.stale {
        report.heading(format!("Stale sample · {}", age(sample.age)), THEME.warning);
    }
    inspect(report, snapshot, sample);
}

pub(super) fn render_consensus(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    Comparison::Consensus.render(frame, area, app);
}

fn consensus_report(
    report: &mut Report,
    snapshot: &PeerSnapshot,
    sample: &Assessment,
    app: &AppState,
) {
    let details = &snapshot.details;
    let mixed = app.mixed_instances();
    if mixed {
        report.heading("Mixed instances · no shared tip or quorum", THEME.warning);
    }
    if let Some(round) = &details.global {
        if let Some(reason) = &round.halted {
            report.heading(format!("Halted · {reason}"), THEME.danger);
        }
        for (active, label) in [
            (round.awaiting, "Awaiting configuration"),
            (round.unanchored, "Unanchored key"),
        ] {
            if active {
                report.heading(label, THEME.warning);
            }
        }
        report.fields([
            ("Round", round.height.to_string()),
            ("View", round.view.to_string()),
            ("Stage", round.stage.to_string()),
            ("High QC view", value(round.high_qc_view)),
        ]);
        report.fields([
            ("Committed", round.committed_height.to_string()),
            ("Applied", round.applied_height.to_string()),
        ]);
        // Core reports abstention both for observers and for members whose
        // key cannot sign. It does not identify the peer's expected role.
        let role = match round.signer.as_deref() {
            Some(signer) if !round.abstaining => ("Validator key", key(signer)),
            Some(signer) => ("Abstaining key", key(signer)),
            None if round.awaiting || round.unanchored => ("Role", UNKNOWN.into()),
            None if round.abstaining => ("Role", "Observer · abstaining".into()),
            None => ("Role", "Observer".into()),
        };
        report.fields([
            (
                "Leader",
                round.leader.as_deref().map_or_else(|| UNKNOWN.into(), key),
            ),
            role,
        ]);
        if mixed {
            report.fields([("Selected instance", key(&round.instance))]);
        }
    } else {
        let reason = details
            .global_error
            .as_deref()
            .unwrap_or("no round reported");
        report.heading(format!("Round unavailable · {reason}"), THEME.warning);
    }
    // This compares same-round signer reports. Votes and certificates are
    // outside the scope of the peer observations.
    if !mixed {
        if snapshot.status.is_none() || sample.stale {
            report.heading("Quorum unknown • no fresh status", THEME.muted);
        } else if let Some(round) = &details.global {
            let observation =
                super::consensus::quorum(round, app.fresh_rounds(), app.committee_size);
            let color = if observation.warning.is_some() {
                THEME.warning
            } else {
                THEME.accent
            };
            report.heading(format!("Selected round  ·  {}", observation.text), color);
        } else {
            report.heading("Quorum unknown • no round", THEME.muted);
        }
    }
    if let Some(status) = &snapshot.status {
        let since_block = (status.last_block_committed_at_ms != 0)
            .then(|| Duration::from_millis(status.time_since_last_block_ms));
        report.fields([
            ("Progress", sample.progress_description()),
            ("View changes", status.view_changes.to_string()),
            ("Since block", age(since_block)),
            (
                "Commit ms",
                value((status.blocks > 0).then_some(status.commit_time_ms)),
            ),
        ]);
        report.fields([
            ("Status height", status.blocks.to_string()),
            ("Lag to observed tip", value(sample.lag)),
            ("Sample age", age(sample.age)),
        ]);
        report.fields([
            ("Mode", value(status.sumeragi.as_ref().map(|s| &s.mode_tag))),
            ("Connections", status.peers.to_string()),
        ]);
    }
}

pub(super) fn render_pipeline(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    Comparison::Pipeline.render(frame, area, app);
}

fn pipeline_report(report: &mut Report, snapshot: &PeerSnapshot, sample: &Assessment) {
    let Some(status) = &snapshot.status else {
        return;
    };
    if sample.unmerged {
        report.heading("Lane work unmerged · see Data spaces", THEME.title);
    }
    report.fields([
        ("Approved/s", rate(sample.tps)),
        ("Rejected/s", rate(sample.rejected_per_sec)),
        ("Reject %", rate(sample.reject_pct)),
    ]);
    report.fields([
        ("Queued", status.queue_queued.to_string()),
        ("In flight", status.queue_inflight.to_string()),
        ("Total", status.queue_size.to_string()),
        ("Change", value(sample.queue_delta)),
    ]);
    if let Some(queue) = &status.sumeragi {
        if sample.saturated {
            let causes = [
                (queue.tx_queue_saturated_by_count, "count"),
                (queue.tx_queue_saturated_by_bytes, "bytes"),
            ]
            .into_iter()
            .filter_map(|(on, label)| on.then_some(label))
            .collect::<Vec<_>>();
            report.heading(
                format!("Queue saturated  {}", causes.join(" + ")),
                THEME.danger,
            );
        }
        // Torii reports age pressure independently of admission capacity.
        if !sample.stale && queue.tx_queue_saturated_by_age {
            report.heading("Queue age budget reached", THEME.warning);
        }
        report.fields([
            ("Depth", queue.tx_queue_depth.to_string()),
            ("Capacity", queue.tx_queue_capacity.to_string()),
            (
                "Oldest",
                age((queue.tx_queue_depth != 0)
                    .then(|| Duration::from_millis(queue.tx_queue_oldest_queued_age_ms))),
            ),
            ("Bytes", queue.tx_queue_retained_bytes.to_string()),
            ("Byte limit", queue.tx_queue_max_retained_bytes.to_string()),
        ]);
    } else {
        report.heading("Queue limits unavailable", THEME.muted);
    }
    report.fields([
        (
            "Commit ms",
            value((status.blocks > 0).then_some(status.commit_time_ms)),
        ),
        ("Sample p95 ms", value(sample.commit_p95_ms)),
    ]);
    report.fields([
        ("Approved", status.txs_approved.to_string()),
        ("Rejected", status.txs_rejected.to_string()),
        ("Rejected in 5m", status.txs_rejected_recent_5m.to_string()),
    ]);
    report.fields([
        ("Block gas", value(snapshot.metrics.gas_used)),
        ("Fees", fee_amount(&snapshot.metrics)),
        ("Sample age", age(sample.age)),
    ]);
}

/// Each source covers a different subset of routes. A catalog entry alone
/// establishes neither a running lane instance nor a data space root.
#[derive(Default)]
struct Route<'a> {
    catalog: Option<&'a NexusDataspaceCatalogStatus>,
    queue: Option<&'a NexusDataspaceTeuStatus>,
    schedule: Option<&'a NexusLaneTeuStatus>,
    certificate: Option<&'a Lane>,
}

impl Route<'_> {
    fn space_alias(&self) -> Option<&str> {
        self.catalog
            .map(|c| c.alias.as_str())
            .filter(|a| !a.is_empty())
            .or_else(|| {
                self.queue
                    .map(|q| q.alias.as_str())
                    .filter(|a| !a.is_empty())
            })
            .or_else(|| self.schedule.and_then(|s| s.dataspace_alias.as_deref()))
    }

    fn append(
        &self,
        report: &mut Report,
        id: u32,
        global: Option<&Round>,
        observations: Option<&LaneRounds<'_>>,
    ) {
        let alias = self
            .catalog
            .map(|c| c.lane_alias.as_str())
            .or_else(|| self.schedule.map(|s| s.alias.as_str()))
            .unwrap_or_default();
        let sealed = self.catalog.map_or_else(
            || {
                self.schedule
                    .is_some_and(|s| s.manifest_required && !s.manifest_ready)
            },
            |c| c.sealed,
        );
        let mut label = format!("Lane {id}");
        if !alias.is_empty() {
            label.push_str("  ");
            label.push_str(alias);
        }
        if let Some(lane) = self.certificate {
            label.push_str("  ");
            label.push_str(lane.state(global));
            if observations.is_some() && lane.has_unmerged_work() {
                label.push_str(" · unmerged");
            }
        } else if id == 0 {
            label.push_str("  Global route");
        }
        if sealed {
            label.push_str("  SEALED");
        }
        report.heading(
            label,
            if sealed || self.certificate.is_some_and(|c| c.issue(global).is_some()) {
                THEME.danger
            } else {
                THEME.title
            },
        );
        if let Some(lane) = self.certificate {
            if let Some(round) = &lane.instance {
                if let Some(reason) = &round.halted {
                    report.heading(format!("Halted · {reason}"), THEME.danger);
                }
                report.fields([
                    ("Round", round.height.to_string()),
                    ("View", round.view.to_string()),
                    (
                        "Leader",
                        round.leader.as_deref().map_or_else(|| UNKNOWN.into(), key),
                    ),
                    (
                        "Role",
                        if round.unanchored || round.awaiting {
                            UNKNOWN
                        } else if round.signer.is_none() {
                            "Observer"
                        } else if round.abstaining {
                            "Abstaining"
                        } else {
                            "Validator"
                        }
                        .into(),
                    ),
                ]);
                report.fields([
                    ("Certified tip", round.committed_height.to_string()),
                    ("Applied", round.applied_height.to_string()),
                    ("Merged", lane.merged.to_string()),
                ]);
                if let Some(observation) = observations.and_then(|all| all.compare(lane)) {
                    let color = if observation.warning.is_some() {
                        THEME.warning
                    } else {
                        THEME.muted
                    };
                    report.heading(observation.text, color);
                }
            } else {
                report.fields([("Merged", lane.merged.to_string())]);
            }
            report.fields([
                ("Active from global", lane.active_from.to_string()),
                (
                    "Last merge at global",
                    value((lane.merged > 0).then_some(lane.merged_at)),
                ),
                ("Rescued", lane.rescued.to_string()),
                ("Committee", lane.committee_size.to_string()),
                ("Incarnation", lane.incarnation_prefix()),
            ]);
            if let Some(height) = lane.closing {
                report.fields([("Closing at global", height.to_string())]);
            }
        } else if id != 0 {
            report.fields([
                ("Certified tip", UNKNOWN.into()),
                ("Merged", UNKNOWN.into()),
            ]);
        }
        if let Some(queue) = self.queue {
            report.fields([("Backlog TEU", queue.backlog.to_string())]);
        }
        if let Some(s) = self.schedule {
            // The scheduler gauge may reflect capped pending work. It is
            // distinct from execution totals and from lane certification.
            report.fields([
                ("Scheduler TEU", s.committed.to_string()),
                ("TEU capacity", s.capacity.to_string()),
                ("Relay lag (slots)", s.finality_lag_slots.to_string()),
                ("Breaker level", s.trigger_level.to_string()),
            ]);
        }
    }
}

fn data_spaces_report(
    report: &mut Report,
    snapshot: &PeerSnapshot,
    sample: &Assessment,
    app: &AppState,
) {
    // Keep all joins scoped to this reporting peer and to both identifiers.
    let mut spaces = BTreeMap::<u64, BTreeMap<u32, Route<'_>>>::new();
    if let Some(status) = &snapshot.status {
        for c in &status.dataspace_catalog {
            spaces
                .entry(c.dataspace_id)
                .or_default()
                .entry(c.lane_id)
                .or_default()
                .catalog = Some(c);
        }
        for s in &status.teu_lane_commit {
            spaces
                .entry(s.dataspace_id)
                .or_default()
                .entry(s.lane_id)
                .or_default()
                .schedule = Some(s);
        }
        if sample.sealed_lanes > 0 {
            let count = sample.sealed_lanes;
            let unit = if count == 1 { "lane" } else { "lanes" };
            report.heading(format!("{count} sealed {unit} reported"), THEME.warning);
        }
    }
    if let Some(reason) = &snapshot.details.lanes_error {
        report.heading(
            format!("Lane certificates unavailable · {reason}"),
            THEME.warning,
        );
    } else if matches!(snapshot.details.lanes.as_deref(), Some([])) {
        report.heading("No Sumeragi lane records reported", THEME.muted);
    }
    for lane in snapshot.details.lanes() {
        spaces
            .entry(lane.dataspace)
            .or_default()
            .entry(lane.lane)
            .or_default()
            .certificate = Some(lane);
    }
    // StateTelemetry::refresh_dataspace_metadata_cache pre-populates every
    // lane × data space pair. A queue record alone cannot establish a route.
    if let Some(status) = &snapshot.status {
        for q in &status.teu_dataspace_backlog {
            if let Some(route) = spaces
                .get_mut(&q.dataspace_id)
                .and_then(|lanes| lanes.get_mut(&q.lane_id))
            {
                route.queue = Some(q);
            } else if q.backlog != 0 {
                report.heading("Queue without a reported route", THEME.warning);
                report.fields([
                    ("Data space", q.dataspace_id.to_string()),
                    ("Lane", q.lane_id.to_string()),
                    ("Backlog TEU", q.backlog.to_string()),
                ]);
            }
        }
    }
    if spaces.is_empty() && snapshot.status.is_some() && snapshot.details.lanes_error.is_none() {
        report.heading("No data space routes reported by this peer", THEME.muted);
    }
    let observations = (snapshot.status.is_some() && !sample.stale).then(|| app.lane_rounds());
    for (id, lanes) in spaces {
        let alias = lanes
            .values()
            .find_map(Route::space_alias)
            .unwrap_or_default();
        let count = lanes.len();
        let unit = if count == 1 { "lane" } else { "lanes" };
        let name = if alias.is_empty() {
            format!("Data space {id}")
        } else {
            format!("Data space {id}  {alias}")
        };
        let mut heading = format!("{name}  ·  {count} {unit}");
        if snapshot.details.lanes.is_some() {
            let local = lanes
                .values()
                .filter(|route| route.certificate.is_some_and(|c| c.instance.is_some()))
                .count();
            let noun = if local == 1 { "instance" } else { "instances" };
            heading.push_str(&format!("  ·  {local} local {noun}"));
        }
        report.heading(heading, THEME.accent);
        for (lane, route) in lanes {
            route.append(
                report,
                lane,
                snapshot.details.global.as_ref(),
                observations.as_ref(),
            );
        }
    }
}

pub(super) fn render_data_spaces(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let mut report = Report::new(area);
    inspect_peer(&mut report, app, |report, snapshot, sample| {
        data_spaces_report(report, snapshot, sample, app)
    });
    report.render(frame, area, app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ascii,
        fetch::{PeerUpdate, StatusPayload},
    };
    use iroha_torii_shared::status::SumeragiConsensusStatus;
    use ratatui::{Terminal, backend::TestBackend};

    fn app_with(snapshot: PeerSnapshot) -> AppState {
        let mut app = AppState::new(
            vec!["http://localhost:8080".into()],
            Duration::from_secs(1),
            ascii::AsciiConfig::default(),
            false,
        );
        app.update_peer(PeerUpdate { index: 0, snapshot });
        app
    }

    fn screen(
        app: &AppState,
        width: u16,
        height: u16,
        render: fn(&mut Frame<'_>, Rect, &AppState),
    ) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, area, app);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(usize::from(width))
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn consensus_separates_round_from_committed_and_applied_tips() {
        let mut snapshot = PeerSnapshot {
            status: Some(StatusPayload {
                blocks: 10_001,
                view_changes: 3,
                ..StatusPayload::default()
            }),
            ..PeerSnapshot::default()
        };
        snapshot.details.global = Some(Round {
            height: 10_007,
            committed_height: 10_006,
            applied_height: 10_001,
            view: 8,
            high_qc_view: Some(6),
            leader: Some("leader-a".into()),
            signer: Some("signer-b".into()),
            ..Round::default()
        });
        let app = app_with(snapshot);
        let text = screen(&app, 80, 22, render_consensus);
        for label in [
            "Round 10007",
            "View 8",
            "Committed 10006",
            "Applied 10001",
            "Leader leader-a",
            "View changes 3",
        ] {
            assert!(text.contains(label), "{label} missing in {text}");
        }
        assert_eq!(key("1234567890abcdefgh12345678"), "1234567890…12345678");
        assert_eq!(age(Some(Duration::from_secs(2))), "2 s");
        assert_eq!(age(Some(Duration::from_millis(1999))), "1.999 s");
        assert_eq!(rate(Some(0.001)), "<0.01");
    }

    #[test]
    fn observer_abstention_is_neutral_and_unknown_threshold_is_explicit() {
        let mut snapshot = PeerSnapshot {
            status: Some(StatusPayload::default()),
            ..Default::default()
        };
        snapshot.details.global = Some(Round {
            abstaining: true,
            ..Default::default()
        });
        let app = app_with(snapshot);
        let text = screen(&app, 100, 20, render_consensus);
        assert!(text.contains("Role Observer · abstaining"), "{text}");
        assert!(text.contains("threshold unknown"), "{text}");
        assert!(!text.contains("WARN"), "{text}");
        assert!(!text.contains("Validator key"), "{text}");
    }

    #[test]
    fn rejoining_without_a_signer_does_not_imply_observer_status() {
        for (awaiting, unanchored) in [(true, false), (false, true)] {
            let mut snapshot = PeerSnapshot {
                status: Some(StatusPayload::default()),
                ..Default::default()
            };
            snapshot.details.global = Some(Round {
                awaiting,
                unanchored,
                abstaining: true,
                ..Default::default()
            });
            let text = screen(&app_with(snapshot), 100, 22, render_consensus);
            assert!(
                text.contains("Role —") && !text.contains("Observer"),
                "{text}"
            );
        }
    }

    #[test]
    fn mixed_instances_never_show_one_shared_tip_or_signer_set() {
        let mut app = AppState::new(
            vec!["http://a".into(), "http://b".into()],
            Duration::from_secs(1),
            ascii::AsciiConfig::default(),
            false,
        );
        for (index, instance) in ["east", "west"].into_iter().enumerate() {
            let mut snapshot = PeerSnapshot {
                status: Some(StatusPayload {
                    blocks: if index == 0 { 10 } else { 500 },
                    ..Default::default()
                }),
                ..Default::default()
            };
            snapshot.details.global = Some(Round {
                instance: instance.into(),
                signer: Some(format!("signer-{index}")),
                ..Default::default()
            });
            app.update_peer(PeerUpdate { index, snapshot });
        }
        let text = screen(&app, 100, 25, render_consensus);
        assert!(text.contains("Mixed instances"), "{text}");
        assert!(text.contains("Selected instance east"), "{text}");
        assert!(text.contains("Validator key signer-0"), "{text}");
        assert!(text.contains("Lag to observed tip —"), "{text}");
        assert!(!text.contains(" observed /"), "{text}");
    }

    #[test]
    fn wide_counters_are_explicit_in_tables_and_exact_in_compact_details() {
        let mut snapshot = PeerSnapshot {
            status: Some(StatusPayload {
                blocks: u64::MAX,
                ..Default::default()
            }),
            ..Default::default()
        };
        snapshot.details.global = Some(Round {
            committed_height: u64::MAX,
            applied_height: u64::MAX,
            view: u64::MAX,
            ..Default::default()
        });
        let app = app_with(snapshot);
        let text = screen(&app, 42, 28, render_consensus);
        assert_eq!(
            text.lines().nth(2).unwrap().matches('…').count(),
            2,
            "{text}"
        );
        assert!(text.contains(&format!("Committed {}", u64::MAX)), "{text}");
        assert!(text.contains(&format!("Applied {}", u64::MAX)), "{text}");
        assert!(text.contains(&format!("View {}", u64::MAX)), "{text}");
    }

    #[test]
    fn pipeline_distinguishes_unobserved_rates_and_reports_saturation() {
        let mut status = StatusPayload {
            blocks: 4,
            observed_at_ms: 1000,
            queue_size: 13,
            queue_queued: 10,
            queue_inflight: 3,
            commit_time_ms: 111,
            sumeragi: Some(SumeragiConsensusStatus {
                tx_queue_depth: 10,
                tx_queue_capacity: 13,
                tx_queue_saturated: true,
                tx_queue_saturated_by_count: true,
                ..Default::default()
            }),
            ..StatusPayload::default()
        };
        let mut app = app_with(PeerSnapshot {
            status: Some(status.clone()),
            ..Default::default()
        });
        let text = screen(&app, 80, 20, render_pipeline);
        assert!(text.contains("Approved/s —"), "{text}");
        status.observed_at_ms += 2_000;
        status.txs_approved = 18;
        status.txs_rejected = 2;
        app.update_peer(PeerUpdate {
            index: 0,
            snapshot: PeerSnapshot {
                status: Some(status),
                ..Default::default()
            },
        });
        let text = screen(&app, 120, 20, render_pipeline);
        for label in [
            "Approved/s 9.00",
            "Rejected/s 1.00",
            "Reject % 10.00",
            "Queued 10",
            "In flight 3",
            "Queue saturated  count",
            "Sample p95 ms 111",
        ] {
            assert!(text.contains(label), "{label} missing in {text}");
        }
        assert!(!text.contains("Queue age budget reached"), "{text}");
    }

    #[test]
    fn pipeline_reports_age_pressure_separately_from_capacity_only_while_fresh() {
        for saturated in [false, true] {
            let mut app = app_with(PeerSnapshot {
                status: Some(StatusPayload {
                    queue_size: 2,
                    queue_queued: 2,
                    sumeragi: Some(SumeragiConsensusStatus {
                        tx_queue_depth: 2,
                        tx_queue_capacity: if saturated { 2 } else { 100 },
                        tx_queue_saturated: saturated,
                        tx_queue_saturated_by_count: saturated,
                        tx_queue_saturated_by_bytes: saturated,
                        tx_queue_saturated_by_age: true,
                        tx_queue_oldest_queued_age_ms: 23_611,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
            let text = screen(&app, 120, 24, render_pipeline);
            assert!(text.contains("Queue age budget reached"), "{text}");
            assert!(text.contains("Oldest 23.611 s"), "{text}");
            assert_eq!(text.contains("Queue saturated"), saturated, "{text}");
            if saturated {
                assert!(text.contains("Queue saturated  count + bytes"), "{text}");
                assert!(!text.contains("+ age"), "{text}");
            }

            app.now += Duration::from_secs(5);
            app.refresh_health();
            let text = screen(&app, 120, 24, render_pipeline);
            assert!(text.contains("Stale sample"), "{text}");
            assert!(!text.contains("Queue age budget reached"), "{text}");
            assert!(!text.contains("Queue saturated"), "{text}");
        }
    }

    #[test]
    fn data_spaces_group_multiple_lanes_without_inventing_certificates() {
        let mut snapshot = PeerSnapshot {
            status: Some(StatusPayload {
                dataspace_catalog: vec![NexusDataspaceCatalogStatus {
                    dataspace_id: 5,
                    alias: "Retail".into(),
                    lane_id: 1,
                    lane_alias: "red".into(),
                    sealed: true,
                    ..Default::default()
                }],
                teu_dataspace_backlog: vec![NexusDataspaceTeuStatus {
                    dataspace_id: 5,
                    lane_id: 2,
                    backlog: 42,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        snapshot.details.lanes = Some(vec![Lane {
            lane: 2,
            dataspace: 5,
            merged: 7,
            instance: Some(Round {
                committed_height: 9,
                halted: Some("Driver anomaly".into()),
                ..Round::default()
            }),
            ..Lane::default()
        }]);
        let mut app = app_with(snapshot);
        let text = screen(&app, 80, 19, render_data_spaces);
        for label in [
            "Data space 5  Retail  ·  2 lanes",
            "Lane 1  red  SEALED",
            "Certified tip —",
            "HALTED",
            "Certified tip 9",
            "Merged 7",
            "Backlog TEU 42",
        ] {
            assert!(text.contains(label), "{label} missing in {text}");
        }
        app.scroll = usize::MAX;
        let small = screen(&app, 42, 6, render_data_spaces);
        assert!(small.contains("Backlog TEU 42"), "{small}");
        assert!(small.contains("PgUp/Dn"));
    }

    #[test]
    fn scheduler_queue_matrix_does_not_create_routes_or_cross_assign_work() {
        let mut status = StatusPayload::default();
        for id in 1..=2_u32 {
            status.teu_lane_commit.push(NexusLaneTeuStatus {
                dataspace_id: u64::from(id),
                lane_id: id,
                capacity: 800,
                committed: 51,
                finality_lag_slots: 4,
                ..Default::default()
            });
            for space in 1..=2_u64 {
                status.teu_dataspace_backlog.push(NexusDataspaceTeuStatus {
                    dataspace_id: space,
                    lane_id: id,
                    backlog: if space == u64::from(id) {
                        space * 10
                    } else {
                        0
                    },
                    ..Default::default()
                });
            }
        }
        let app = app_with(PeerSnapshot {
            status: Some(status),
            ..Default::default()
        });
        let text = screen(&app, 100, 22, render_data_spaces);
        assert_eq!(text.matches("·  1 lane").count(), 2, "{text}");
        assert!(text.contains("Backlog TEU 10"), "{text}");
        assert!(text.contains("Backlog TEU 20"), "{text}");
        assert!(!text.contains("Backlog TEU 0"), "{text}");
        assert!(text.contains("Scheduler TEU 51"), "{text}");
        assert!(text.contains("TEU capacity 800"), "{text}");
        assert!(text.contains("Relay lag (slots) 4"), "{text}");
    }

    #[test]
    fn partial_observations_are_explained_on_compact_terminals() {
        let mut snapshot = PeerSnapshot::default();
        snapshot.details.global_error = Some("403".into());
        snapshot.details.lanes_error = Some("503".into());
        let app = app_with(snapshot);
        assert!(screen(&app, 48, 10, render_consensus).contains("Round unavailable · 403"));
        assert!(screen(&app, 48, 10, render_pipeline).contains("Status unavailable"));
        assert!(
            screen(&app, 48, 10, render_data_spaces)
                .contains("Lane certificates unavailable · 503")
        );
    }

    #[test]
    fn compact_comparisons_keep_similar_endpoints_distinct() {
        let app = AppState::new(
            vec![
                "http://127.0.0.1:8080".into(),
                "http://127.0.0.1:8081".into(),
                "https://validator.payments.example:8082".into(),
                "https://validator.payments.example:8083".into(),
            ],
            Duration::from_secs(1),
            ascii::AsciiConfig::default(),
            false,
        );
        for render in [render_consensus, render_pipeline] {
            let text = screen(&app, 42, 16, render);
            for index in 0..app.peers.len() {
                let row = text.lines().nth(index + 2).unwrap();
                assert!(row.contains(&format!(":{}", 8080 + index)), "{text}");
                if index >= 2 {
                    assert!(row.contains(&format!("#{}…", index + 1)), "{text}");
                }
            }
        }
    }

    #[test]
    fn five_line_paging_keeps_short_viewports_contiguous() {
        let mut app = app_with(PeerSnapshot::default());
        let draw = |frame: &mut Frame<'_>, area: Rect, app: &AppState| {
            let mut report = Report::new(area);
            for n in 0..9 {
                report.heading(format!("observation {n}"), THEME.text);
            }
            report.render(frame, area, app);
        };
        for page in 0..3 {
            app.scroll = page * 5;
            let text = screen(&app, 42, 5, draw);
            for row in 0..3 {
                assert!(
                    text.contains(&format!("observation {}", page * 3 + row)),
                    "{text}"
                );
            }
        }
    }
}
