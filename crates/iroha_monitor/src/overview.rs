//! Shared navigation, fleet observations, diagnosis and the selected peer's gas history.
use super::{
    AppState, Args, MONITOR_THEME as T, MusicStatus, Page, PeerHealth, PeerSlot, PeerUpdate, ascii,
    fetch::{MetricsSnapshot, stub_snapshot},
    panel_block,
    peer::timestamp,
    views,
};
use ratatui::{
    Frame, Terminal,
    backend::TestBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Row, Sparkline, Table, Wrap},
};
use std::{
    fmt::Display,
    io::{self, Write},
    time::Duration,
};

fn value(n: Option<impl Display>) -> String {
    n.map_or_else(|| "—".into(), |n| n.to_string())
}

fn age(slot: &PeerSlot) -> String {
    slot.assessment
        .age
        .map_or_else(|| "—".into(), |d| format!("{:.1}s", d.as_secs_f64()))
}

pub(super) fn fee_amount(metrics: &MetricsSnapshot) -> String {
    let Some(units) = metrics.fee_units else {
        return "—".into();
    };
    match metrics.fee_scale {
        None => format!("{units} units"),
        Some(0) => units.to_string(),
        // Avoid unbounded padding even on a malformed exposition.
        Some(scale) if scale > 38 => format!("{units}e-{scale}"),
        Some(scale) => {
            let places = usize::try_from(scale).expect("bounded decimal scale");
            let mut digits = format!("{units:0width$}", width = places + 1);
            digits.insert(digits.len() - places, '.');
            digits
        }
    }
}

fn badge(app: &AppState) -> &'static str {
    if app.demo { "DEMO" } else { "LIVE" }
}

fn summary(app: &AppState) -> String {
    let total = app.peers.len();
    let mut online = 0;
    let mut aligned = 0;
    let mut attention = 0;
    for peer in &app.peers {
        online += usize::from(peer.history.fresh_height(app.now, app.refresh).is_some());
        aligned += usize::from(peer.assessment.lag == Some(0));
        attention += usize::from(!matches!(
            peer.health,
            PeerHealth::Healthy | PeerHealth::Pending
        ));
    }
    if app.mixed_instances() {
        return format!("Mixed instances   Fresh {online}/{total}   Lag unavailable");
    }
    format!(
        "Tip {}   Fresh {online}/{total}   At tip {aligned}/{total}   Attention {attention}",
        value(app.tip())
    )
}

fn append_lanes(
    output: &mut String,
    lanes: &[super::consensus::Lane],
    global: Option<&super::consensus::Round>,
) {
    use std::fmt::Write as _;
    let _ = write!(output, " Sumeragi lanes {}", lanes.len());
    for lane in lanes {
        let _ = write!(
            output,
            " [data space {} lane {} {} from global {}",
            lane.dataspace,
            lane.lane,
            lane.state(global),
            lane.active_from
        );
        if let Some(height) = lane.closing {
            let _ = write!(output, " closing at global {height}");
        }
        if let Some(round) = &lane.instance {
            let _ = write!(
                output,
                " round {} view {} certified {} applied {}",
                round.height, round.view, round.committed_height, round.applied_height
            );
        }
        let _ = write!(output, " merged {}", lane.merged);
        if lane.merged > 0 {
            let _ = write!(output, " at global {}", lane.merged_at);
        }
        let _ = write!(output, " rescued {}]", lane.rescued);
    }
}

pub(super) fn format_headless_line(app: &AppState) -> String {
    use std::fmt::Write as _;
    let mut output = format!(
        "[headless] {} {} UTC  {}",
        badge(app),
        timestamp(app.utc()),
        summary(app)
    );
    // Headless runs have no user selection. Compare the highest fresh round
    // even when the first endpoint is offline or denies access.
    if !app.mixed_instances()
        && let Some(round) = app
            .fresh_rounds()
            .max_by_key(|r| (r.height, r.view, r.leader.is_some()))
    {
        let conflict = app.fresh_rounds().any(|other| {
            other.height == round.height
                && other.view == round.view
                && other.leader.is_some()
                && other.leader != round.leader
        });
        let comparison = if conflict {
            "conflicting leaders".into()
        } else {
            super::consensus::quorum(round, app.fresh_rounds(), app.committee_size)
        };
        let _ = write!(
            output,
            "   Round {} view {} · {comparison}",
            round.height, round.view
        );
    }
    for peer in &app.peers {
        let status = peer.latest.as_ref().and_then(|s| s.status.as_ref());
        let gas = peer.latest.as_ref().and_then(|s| s.metrics.gas_used);
        let _ = write!(
            output,
            " | {} {} height {} lag {} age {} tx {}/{} queued {} in-flight {} TPS {} gas {}",
            peer.display_name(),
            peer.health.label(),
            value(status.map(|s| s.blocks)),
            value(peer.assessment.lag),
            age(peer),
            value(status.map(|s| s.txs_approved)),
            value(status.map(|s| s.txs_rejected)),
            value(status.map(|s| s.queue_queued)),
            value(status.map(|s| s.queue_inflight)),
            value(peer.assessment.tps.map(|t| format!("{t:.2}"))),
            value(gas)
        );
        if let Some(sample) = &peer.latest {
            let _ = write!(
                output,
                " fees {} p95-ms {}",
                fee_amount(&sample.metrics),
                value(peer.assessment.commit_p95_ms)
            );
            let details = &sample.details;
            if let Some(round) = &details.global {
                let _ = write!(
                    output,
                    " committed {} applied {} round {} view {}",
                    round.committed_height, round.applied_height, round.height, round.view
                );
            }
            if peer.health != PeerHealth::Offline {
                match (&details.global_error, &details.lanes_error) {
                    (Some(global), Some(lanes)) if global == lanes => {
                        let _ = write!(output, " round and lanes unavailable ({global})");
                    }
                    (global, lanes) => {
                        if let Some(reason) = global {
                            let _ = write!(output, " round unavailable ({reason})");
                        }
                        if let Some(reason) = lanes {
                            let _ = write!(output, " lanes unavailable ({reason})");
                        } else if let Some(lanes) = &details.lanes {
                            append_lanes(&mut output, lanes, details.global.as_ref());
                        }
                    }
                }
            }
        }
        if peer.health != PeerHealth::Healthy
            || peer
                .latest
                .as_ref()
                .and_then(|s| s.primary_notice())
                .is_some()
        {
            let _ = write!(output, " {}", peer.note());
        }
    }
    if let Some(event) = app.events.back() {
        let _ = write!(
            output,
            " | {} {} {}",
            timestamp(event.utc),
            event.severity.label(),
            event.message
        );
    }
    output
}

fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub(super) fn render_ui(frame: &mut Frame<'_>, app: &AppState) {
    let size = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(T.background).fg(T.text)),
        size,
    );
    let mode = Span::styled(
        format!(" {} ", badge(app)),
        bold(T.selected_fg).bg(if app.demo { T.accent_alt } else { T.healthy }),
    );
    let mut title = vec![mode, Span::styled("  Iroha Monitor   ", bold(T.title))];
    if size.width >= 70 {
        title.push(Span::styled(summary(app), bold(T.text)));
        if size.width >= 98 {
            title.push(Span::styled(
                format!(
                    "   {} UTC  ·  {} ms",
                    timestamp(app.utc()),
                    app.refresh.as_millis()
                ),
                Style::default().fg(T.muted),
            ));
        }
    } else {
        title.push(Span::raw(format!("Tip {}", value(app.tip()))));
    }
    if size.height < 6 || size.width < 35 {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(title),
                Line::from(summary(app)),
                Line::from("Resize for details · q quit"),
            ])
            .wrap(Wrap { trim: true }),
            size,
        );
        return;
    }
    let [heading, tabs, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(size);
    frame.render_widget(Paragraph::new(Line::from(title)), heading);
    let tabs_text = Page::ALL
        .iter()
        .enumerate()
        .map(|(i, &page)| {
            let label = if size.width < 58 && page != app.page {
                format!(" [{}] ", i + 1)
            } else {
                format!(" [{}] {}  ", i + 1, page.label())
            };
            Span::styled(
                label,
                if page == app.page {
                    bold(T.accent).bg(T.panel_alt)
                } else {
                    Style::default().fg(T.muted)
                },
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(Line::from(tabs_text)).style(Style::default().bg(T.panel)),
        tabs,
    );
    match app.page {
        Page::Overview => render_overview(frame, body, app),
        Page::Consensus => views::render_consensus(frame, body, app),
        Page::Pipeline => views::render_pipeline(frame, body, app),
        Page::DataSpaces => views::render_data_spaces(frame, body, app),
    }
    let help = if app.search_editing {
        format!(" {}   Enter apply · Esc cancel", app.search_status())
    } else {
        let music = match app.music {
            MusicStatus::On => "m music on",
            MusicStatus::Off => "m music off",
            MusicStatus::Unavailable => "m retry music",
        };
        let sort = app.sort.label();
        let filter = app.filter_label();
        let controls = match size.width {
            _ if !app.search_query.is_empty() => format!("x clear  {}", app.search_status()),
            ..=40 => "/ search".to_owned(),
            41..=48 => "↑↓ peer  / search".to_owned(),
            49..=77 => "↑↓ peer  f issues  / find".to_owned(),
            78..=91 => format!("↑↓ peer  s {sort}  f {filter}  / find  x clear  PgUp/Dn"),
            _ => format!("↑↓ peer  s sort:{sort}  f:{filter}  / search  x clear  PgUp/Dn scroll"),
        };
        format!(" q quit  {music}  {controls}")
    };
    frame.render_widget(
        Paragraph::new(help).style(Style::default().fg(if app.search_editing {
            T.accent
        } else {
            T.muted
        })),
        footer,
    );
}

fn render_overview(frame: &mut Frame<'_>, mut area: Rect, app: &AppState) {
    let visible = app.visible_peer_indices();
    if area.width < 70 && area.height >= 12 {
        let [header, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(summary(app)), header);
        area = body;
    }
    let desired = u16::try_from(visible.len())
        .unwrap_or(u16::MAX)
        .saturating_add(3)
        .max(4);
    let wide = area.width >= 112;
    let trend = app.show_gas_trend && area.height >= if wide { 19 } else { 25 };
    let reserve = if wide { 9 } else { 13 } + if trend { 5 } else { 0 };
    let height = if area.height < 11 {
        area.height
    } else {
        desired.min(area.height.saturating_sub(reserve).max(4))
    };
    let [table, mut rest] =
        Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(area);
    peer_table(frame, table, app, &visible);
    if rest.height < 3 {
        return;
    }
    if trend {
        let [top, chart] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(5)]).areas(rest);
        render_gas_trend(frame, chart, app);
        rest = top;
    }
    let [mut focus, events] = if wide {
        Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)]).areas(rest)
    } else {
        Layout::vertical([
            Constraint::Length(9.min(rest.height.saturating_sub(3))),
            Constraint::Fill(1),
        ])
        .areas(rest)
    };
    if focus.height >= 17 && focus.width >= 52 {
        let [top, art] =
            Layout::vertical([Constraint::Length(10), Constraint::Fill(1)]).areas(focus);
        focus = top;
        let lines = app
            .ascii
            .frame_with_height(art.width - 2, Some(usize::from(art.height - 2)));
        frame.render_widget(
            Paragraph::new(lines.join("\n"))
                .style(Style::default().fg(T.muted))
                .block(panel_block("Festival Signal", T.border)),
            art,
        );
    }
    selected_peer(frame, focus, app);
    activity(frame, events, app);
}

fn peer_table(frame: &mut Frame<'_>, area: Rect, app: &AppState, visible: &[usize]) {
    let capacity = usize::from(area.height.saturating_sub(3));
    let start = app
        .focus_position(visible)
        .saturating_sub(capacity / 2)
        .min(visible.len().saturating_sub(capacity));
    let end = (start + capacity).min(visible.len());
    let range = if visible.is_empty() {
        "no matches".into()
    } else {
        format!("{}-{end}/{}", start + 1, visible.len())
    };
    let title = format!(
        "Peer Mesh  {range}  ·  {}  ·  {}",
        app.sort.label(),
        app.filter_label()
    );
    let height_width = visible
        .iter()
        .map(|&idx| app.peers[idx].latest_height().checked_ilog10().unwrap_or(0) as u16 + 1)
        .max()
        .unwrap_or(0)
        .max(10);
    let columns = [
        ("Height", height_width),
        ("Lag", 6),
        ("Health", 8),
        ("View", 5),
        ("RTT ms", 7),
        ("Queue", 7),
        ("Gas", 8),
        ("TPS", 8),
        ("p95 ms", 7),
        ("Sample", 8),
    ];
    // Drop lower-priority columns before they can squeeze diagnosis out of view.
    let mut remaining = area.width.saturating_sub(2);
    let mut widths = Vec::new();
    for (i, &(_, width)) in columns.iter().enumerate() {
        let reserve = if i < 3 { 6 } else { 19 };
        if remaining < width + 1 + reserve {
            break;
        }
        remaining -= width + 1;
        widths.push(Constraint::Length(width));
    }
    let count = widths.len();
    let header =
        Row::new(std::iter::once("  Peer").chain(columns[..count].iter().map(|col| col.0)))
            .style(bold(T.muted));
    let rows = visible[start..end].iter().enumerate().map(|(i, &idx)| {
        let p = &app.peers[idx];
        let selected = app.focus == Some(idx);
        let prefix = if selected { "› " } else { "  " };
        let mut cells = vec![format!(
            "{prefix}{}",
            p.short_name(usize::from(remaining.saturating_sub(2)))
        )];
        let status = p.latest.as_ref().and_then(|s| s.status.as_ref());
        let values = [
            value(status.map(|s| s.blocks)),
            value(p.assessment.lag),
            p.health.label().into(),
            value(p.round().map(|r| r.view)),
            value(
                p.latest
                    .as_ref()
                    .and_then(|s| s.latency)
                    .map(|t| t.as_millis()),
            ),
            value(status.map(|s| s.queue_size)),
            value(p.latest.as_ref().and_then(|s| s.metrics.gas_used)),
            value(p.assessment.tps.map(|t| format!("{t:.2}"))),
            value(p.assessment.commit_p95_ms),
            age(p),
        ];
        cells.extend(
            values
                .into_iter()
                .zip(&columns[..count])
                .map(|(text, &(_, width))| {
                    if Span::raw(&text).width() > usize::from(width) {
                        "…".into()
                    } else {
                        text
                    }
                }),
        );
        let style = if selected {
            bold(T.selected_fg).bg(T.selected_bg)
        } else {
            Style::default()
                .fg(if p.health == PeerHealth::Healthy {
                    T.text
                } else {
                    p.health.color()
                })
                .bg(if i % 2 == 0 { T.panel } else { T.panel_alt })
        };
        Row::new(cells).style(style)
    });
    let sizes = std::iter::once(Constraint::Fill(1)).chain(widths);
    frame.render_widget(
        Table::new(rows, sizes)
            .header(header)
            .block(panel_block(title, T.border)),
        area,
    );
}

fn selected_peer(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let Some((_, p)) = app.selected_peer() else {
        frame.render_widget(
            Paragraph::new("No matching peers · f issues · x clear search")
                .block(panel_block("Selected Peer", T.border)),
            area,
        );
        return;
    };
    let color = p.health.color();
    let block = panel_block(
        format!(
            "Selected Peer  ·  {}  ·  {}",
            p.short_name(usize::from(area.width.saturating_sub(30))),
            p.health.label()
        ),
        color,
    );
    let mut lines = vec![
        Line::styled(p.note(), bold(color)),
        Line::from(p.endpoint.clone()),
    ];
    if let Some(snapshot) = &p.latest
        && let Some(status) = &snapshot.status
    {
        lines.push(Line::from(format!(
            "Height {}   Lag {}   Sample age {}",
            status.blocks,
            value(p.assessment.lag),
            age(p)
        )));
        lines.push(Line::from(format!(
            "Approved {}   Rejected {}   Queue {}",
            status.txs_approved, status.txs_rejected, status.queue_size
        )));
        lines.push(Line::from(format!(
            "TPS {}   Commit p95 {} ms   View changes {}",
            value(p.assessment.tps.map(|t| format!("{t:.2}"))),
            value(p.assessment.commit_p95_ms),
            status.view_changes
        )));
        let metrics = &snapshot.metrics;
        lines.push(Line::from(format!(
            "Block gas {}   Fees {}   RTT {} ms",
            value(metrics.gas_used),
            fee_amount(metrics),
            value(snapshot.latency.map(|d| d.as_millis()))
        )));
        lines.push(Line::from(format!(
            "Chain age {}s   Connections {}",
            status.uptime.0.as_secs(),
            status.peers
        )));
    } else if let Some(since) = p.outage {
        lines.push(Line::from(format!(
            "No status for {}s",
            app.now.saturating_duration_since(since).as_secs()
        )));
        lines.push(Line::from(format!(
            "Last height {}   Last seen {} ago",
            value(p.last_height),
            age(p)
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }).block(block),
        area,
    );
}

fn activity(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let mut lines = Vec::new();
    if app.events.is_empty() {
        lines.push(Line::from("Connecting · waiting for a response"));
    }
    for event in app.events.iter().rev() {
        // Wrap explicitly so Page Up and Page Down follow the actual line count.
        let mut prefix = vec![
            Span::styled(timestamp(event.utc), Style::default().fg(T.muted)),
            Span::styled(
                format!(" {:<4} ", event.severity.label()),
                event.severity.style().add_modifier(Modifier::BOLD),
            ),
        ];
        let mut width = usize::from(area.width.saturating_sub(16)).max(1);
        let mut rest = event.message.as_str();
        while !rest.is_empty() {
            let end = rest
                .char_indices()
                .nth(width)
                .map_or(rest.len(), |(i, _)| i);
            prefix.push(Span::raw(&rest[..end]));
            lines.push(Line::from(std::mem::take(&mut prefix)));
            rest = &rest[end..];
            width = usize::from(area.width.saturating_sub(2)).max(1);
        }
    }
    let start = app.scroll_start(lines.len(), usize::from(area.height.saturating_sub(2)));
    let block = panel_block("Alerts & Activity  ·  UTC", T.border);
    frame.render_widget(
        Paragraph::new(lines.into_iter().skip(start).collect::<Vec<_>>()).block(block),
        area,
    );
}

pub(super) fn render_gas_trend(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let Some((_, slot)) = app.selected_peer() else {
        return;
    };
    let label = format!("Gas Trend  ·  {}", slot.short_name(20));
    render_trend(frame, area, &label, slot.gas.iter().copied(), T.accent);
}

/// Share the newest visible readings and the range calculation between charts.
pub(super) fn render_trend(
    frame: &mut Frame<'_>,
    area: Rect,
    label: &str,
    readings: impl DoubleEndedIterator<Item = Option<u64>>,
    color: Color,
) {
    let width = usize::from(area.width.saturating_sub(2));
    let mut samples = readings.rev().take(width).collect::<Vec<_>>();
    samples.reverse();
    let max = samples.iter().flatten().max().copied();
    let min = samples.iter().flatten().min().copied();
    let now = samples.last().copied().flatten();
    let title = format!(
        "{label}  ·  now {}  min {}  max {}",
        value(now),
        value(min),
        value(max)
    );
    let block = panel_block(title, color);
    if let Some(max) = max {
        let mut plot = block.inner(area);
        frame.render_widget(block, area);
        // Newest values line up at the right edge, including during warm-up.
        let padding = u16::try_from(width - samples.len()).unwrap_or_default();
        plot.x += padding;
        plot.width -= padding;
        frame.render_widget(
            Sparkline::default()
                .data(samples)
                .absent_value_symbol("·")
                .max(max.max(1))
                .style(Style::default().fg(color)),
            plot,
        );
    } else {
        frame.render_widget(Paragraph::new("No observations").block(block), area);
    }
}

/// The capture script uses the actual terminal renderer with a reproducible clock.
pub(super) fn demo_snapshot(
    args: &Args,
    endpoints: Vec<String>,
    config: ascii::AsciiConfig,
    page: Page,
) -> eyre::Result<()> {
    let mut app = AppState::new(
        endpoints,
        Duration::from_millis(args.refresh_ms.max(200)),
        config,
        args.show_gas_trend,
    );
    app.page = page;
    app.start_utc = 1_700_000_000;
    // Include a full observation window at the default refresh interval.
    for tick in 0..=75 {
        let elapsed = app.refresh * tick;
        for index in 0..app.peers.len() {
            let snapshot = stub_snapshot(index + 1, app.peers.len(), elapsed);
            app.record(PeerUpdate { index, snapshot }, app.started + elapsed);
        }
        app.ascii.advance();
    }
    let mut terminal = Terminal::new(TestBackend::new(args.cols, args.rows))?;
    terminal.draw(|frame| render_ui(frame, &app))?;
    let mut out = io::stdout().lock();
    for row in terminal
        .backend()
        .buffer()
        .content()
        .chunks(usize::from(args.cols))
    {
        let mut text = String::new();
        let mut cells = row.iter();
        while let Some(cell) = cells.next() {
            text.push_str(cell.symbol());
            // A wide glyph owns the following blank continuation cells.
            for _ in 1..Span::raw(cell.symbol()).width() {
                cells.next();
            }
        }
        writeln!(out, "{}", text.trim_end())?;
    }
    Ok(())
}
