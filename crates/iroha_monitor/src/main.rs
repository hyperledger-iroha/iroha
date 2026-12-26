//! Animated Iroha monitor with torii ASCII art and festival metrics.
//!
//! The intro and interactive UI require both stdin and stdout to be terminals.
//! Interactive updates share a short redraw window independent of polling.
//! Redirecting either stream selects headless summaries with the same frame cap
//! as a terminal setup failure.
mod ascii;
mod etenraku;
mod fetch;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-builtin-synth")
))]
mod synth;
mod theme;
use crate::{
    fetch::{
        NoticeLevel, PeerFetcher, PeerSnapshot, PeerUpdate, STATUS_BODY_LIMIT, StatusPayload,
        spawn_stub_cluster,
    },
    theme::{ThemeIntro, ThemeOptions},
};
use axum::http::Uri;
use clap::{Parser, ValueEnum};
use eyre::{Result, eyre};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Cell, Paragraph, Row, Sparkline, Table, Wrap},
};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal as _, Write},
    ops::Range,
    time::Duration,
};
use tokio::{signal, sync::mpsc, time, time::MissedTickBehavior};
#[derive(ValueEnum, Clone, Copy, Debug)]
enum ArtThemeArg {
    Night,
    Dawn,
    Sakura,
}
impl From<ArtThemeArg> for ascii::AsciiTheme {
    fn from(value: ArtThemeArg) -> Self {
        match value {
            ArtThemeArg::Night => ascii::AsciiTheme::Night,
            ArtThemeArg::Dawn => ascii::AsciiTheme::Dawn,
            ArtThemeArg::Sakura => ascii::AsciiTheme::Sakura,
        }
    }
}
#[derive(Parser, Debug, Clone)]
#[command(
    name = "iroha_monitor",
    about = "Festive Iroha monitor with ASCII torii",
    version
)]
#[allow(clippy::struct_excessive_bools)] // CLI toggles map directly to user flags; refactor would degrade UX.
struct Args {
    /// Refresh interval in milliseconds
    #[arg(short = 'i', long = "interval", default_value_t = 800)]
    refresh_ms: u64,
    /// Attach to existing peer Torii endpoints instead of local stubs
    #[arg(long = "attach", value_name = "URL", num_args = 1..)]
    attach: Vec<String>,
    /// Spawn animated local stubs instead of real peers
    #[arg(long = "spawn-lite", default_value_t = false)]
    spawn_lite: bool,
    /// Number of peers to spawn in stub mode
    #[arg(short = 'n', long = "peers", default_value_t = 4)]
    peers: usize,
    /// Skip the animated intro (useful for automated tests)
    #[arg(long = "no-theme", default_value_t = false)]
    no_theme: bool,
    /// Disable audio playback of the Etenraku theme
    #[arg(long = "no-audio", default_value_t = false)]
    no_audio: bool,
    /// External MIDI player command (optional)
    #[arg(long = "midi-player")]
    midi_player: Option<String>,
    /// MIDI file path to feed to --midi-player (defaults to built-in demo)
    #[arg(long = "midi-file")]
    midi_file: Option<String>,
    /// Render the gas history sparkline panel
    #[arg(long = "show-gas-trend", default_value_t = false)]
    show_gas_trend: bool,
    /// Speed multiplier for the ASCII animation (1 = default)
    #[arg(long = "art-speed", default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..=8))]
    art_speed: u16,
    /// Set the ASCII art palette (night, dawn, sakura)
    #[arg(long = "art-theme", value_enum, default_value_t = ArtThemeArg::Night)]
    art_theme: ArtThemeArg,
    /// Maximum frames in headless mode, including redirected input or output (0 = unlimited)
    #[arg(long = "headless-max-frames")]
    headless_max_frames: Option<u64>,
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let interactive = interactive_terminal(io::stdin().is_terminal(), io::stdout().is_terminal());
    let theme_playback = if args.no_theme || !interactive {
        None
    } else {
        let intro = ThemeIntro::new();
        let options = ThemeOptions {
            audio: !args.no_audio,
            midi_player: args.midi_player.clone(),
            midi_file: args.midi_file.clone(),
        };
        Some(intro.play(options).await?)
    };
    let attach_endpoints = if args.spawn_lite || args.attach.is_empty() {
        None
    } else {
        Some(normalize_endpoints(&args.attach)?)
    };
    let (endpoints, stub_cluster) = if let Some(endpoints) = attach_endpoints {
        (endpoints, None)
    } else {
        let cluster = spawn_stub_cluster(args.peers.max(1)).await?;
        let urls = cluster.urls().to_vec();
        (urls, Some(cluster))
    };
    let ascii_config = ascii::AsciiConfig {
        speed: args.art_speed,
        theme: args.art_theme.into(),
    };
    let monitor_result = run_monitor(&args, endpoints, ascii_config, interactive).await;
    if let Some(mut playback) = theme_playback {
        playback.stop().await;
    }
    drop(stub_cluster);
    monitor_result
}
fn normalize_endpoints(raws: &[String]) -> Result<Vec<String>> {
    let mut normalized = Vec::with_capacity(raws.len());
    for raw in raws {
        normalized.push(normalize_endpoint(raw)?);
    }
    Ok(normalized)
}
fn normalize_endpoint(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(eyre!("Torii endpoint cannot be empty"));
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let uri: Uri = candidate
        .parse()
        .map_err(|err| eyre!("invalid Torii endpoint `{trimmed}`: {err}"))?;
    match uri.scheme_str() {
        Some("http" | "https") => {}
        Some(other) => {
            return Err(eyre!(
                "unsupported scheme `{other}` for Torii endpoint `{trimmed}` (expected http or https)"
            ));
        }
        None => {
            return Err(eyre!(
                "Torii endpoint `{trimmed}` is missing a scheme; try prefixing with http://"
            ));
        }
    }
    if uri.host().is_none() {
        return Err(eyre!(
            "Torii endpoint `{trimmed}` is missing a host component"
        ));
    }
    Ok(candidate)
}
/// Frame budget for headless fallback when no explicit cap is provided.
///
/// With the default 800 ms refresh cadence this keeps the process alive for
/// just over three minutes, which is long enough for demos yet short enough to
/// avoid CI hangs when raw terminal access is unavailable.
const DEFAULT_HEADLESS_MAX_FRAMES: usize = 240;
#[derive(Clone, Copy)]
struct MonitorTheme {
    background: Color,
    panel: Color,
    panel_alt: Color,
    border: Color,
    text: Color,
    muted: Color,
    title: Color,
    accent: Color,
    accent_alt: Color,
    healthy: Color,
    warning: Color,
    danger: Color,
    pending: Color,
    selected_bg: Color,
    selected_fg: Color,
}
const MONITOR_THEME: MonitorTheme = MonitorTheme {
    background: Color::Rgb(5, 9, 18),
    panel: Color::Rgb(10, 17, 30),
    panel_alt: Color::Rgb(14, 24, 40),
    border: Color::Rgb(54, 71, 92),
    text: Color::Rgb(221, 230, 239),
    muted: Color::Rgb(123, 139, 158),
    title: Color::Rgb(247, 249, 251),
    accent: Color::Rgb(94, 211, 255),
    accent_alt: Color::Rgb(255, 184, 108),
    healthy: Color::Rgb(69, 213, 155),
    warning: Color::Rgb(247, 202, 99),
    danger: Color::Rgb(255, 106, 122),
    pending: Color::Rgb(137, 150, 166),
    selected_bg: Color::Rgb(94, 211, 255),
    selected_fg: Color::Black,
};
fn interactive_terminal(stdin_is_terminal: bool, stdout_is_terminal: bool) -> bool {
    stdin_is_terminal && stdout_is_terminal
}
fn headless_limit_from_args(args: &Args) -> Option<usize> {
    match args.headless_max_frames {
        Some(0) => None,
        Some(value) => usize::try_from(value).ok(),
        None => Some(DEFAULT_HEADLESS_MAX_FRAMES),
    }
}
async fn run_monitor(
    args: &Args,
    endpoints: Vec<String>,
    ascii_config: ascii::AsciiConfig,
    interactive: bool,
) -> Result<()> {
    let refresh = Duration::from_millis(args.refresh_ms.max(200));
    let headless = |endpoints| {
        let limit = headless_limit_from_args(args);
        if let Some(limit) = limit {
            eprintln!(
                "iroha_monitor: automatic exit after {limit} headless frame(s); pass --headless-max-frames 0 to keep running"
            );
        }
        run_monitor_headless(endpoints, refresh, ascii_config, args.show_gas_trend, limit)
    };
    if !interactive {
        eprintln!(
            "iroha_monitor: stdin or stdout is redirected, falling back to headless output. Press Ctrl+C to exit."
        );
        return headless(endpoints).await;
    }
    if let Err(err) = crossterm::terminal::enable_raw_mode() {
        if should_fallback_to_headless(&err) {
            eprintln!(
                "iroha_monitor: terminal raw mode unavailable ({err}); falling back to headless output. Press Ctrl+C to exit."
            );
            return headless(endpoints).await;
        }
        return Err(err.into());
    }
    let mut stdout = io::stdout();
    if let Err(err) = crossterm::execute!(stdout, crossterm::terminal::EnterAlternateScreen) {
        let _ = crossterm::terminal::disable_raw_mode();
        if should_fallback_to_headless(&err) {
            eprintln!(
                "iroha_monitor: alternate-screen access denied ({err}); using headless fallback. Press Ctrl+C to exit."
            );
            return headless(endpoints).await;
        }
        return Err(err.into());
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let result = run_monitor_loop(
        endpoints,
        refresh,
        &mut terminal,
        ascii_config,
        args.show_gas_trend,
    )
    .await;
    crossterm::terminal::disable_raw_mode()?;
    crossterm::execute!(
        terminal.backend_mut(),
        crossterm::terminal::LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    result
}
async fn run_monitor_headless(
    endpoints: Vec<String>,
    refresh: Duration,
    ascii_config: ascii::AsciiConfig,
    show_gas_trend: bool,
    mut max_frames: Option<usize>,
) -> Result<()> {
    if endpoints.is_empty() {
        return Err(eyre!("no endpoints configured"));
    }
    let mut fetcher = PeerFetcher::new(endpoints.clone(), refresh)?;
    let mut app = AppState::new(endpoints, refresh, ascii_config, show_gas_trend);
    let mut ticker = time::interval(refresh);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut printer = HeadlessPrinter::default();
    printer.render(&app)?;
    if !consume_headless_frame(&mut max_frames) {
        return finish_headless(&mut printer);
    }
    loop {
        tokio::select! {
            update = fetcher.recv() => {
                if let Some(update) = update {
                    app.update_peer(update);
                } else {
                    break;
                }
            }
            _ = ticker.tick() => {
                app.advance_animation();
                if let Err(err) = printer.render(&app) {
                    return Err(err.into());
                }
                if !consume_headless_frame(&mut max_frames) {
                    break;
                }
            }
            _ = signal::ctrl_c() => {
                break;
            }
        }
    }
    finish_headless(&mut printer)
}
fn finish_headless(printer: &mut HeadlessPrinter) -> Result<()> {
    printer.finish()?;
    Ok(())
}
fn consume_headless_frame(limit: &mut Option<usize>) -> bool {
    limit.as_mut().is_none_or(|remaining| {
        if *remaining == 0 {
            false
        } else {
            *remaining -= 1;
            *remaining > 0
        }
    })
}
fn should_fallback_to_headless(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotConnected
    ) || err
        .raw_os_error()
        .is_some_and(|code| matches!(code, 1 | 6 | 25))
}
#[derive(Default)]
struct HeadlessPrinter {
    last_line_len: usize,
}
impl HeadlessPrinter {
    fn render(&mut self, app: &AppState) -> io::Result<()> {
        let mut line = format_headless_line(app);
        if line.len() < self.last_line_len {
            let padding = " ".repeat(self.last_line_len - line.len());
            line.push_str(&padding);
        }
        let mut stdout = io::stdout();
        write!(stdout, "\r{line}")?;
        stdout.flush()?;
        self.last_line_len = line.len();
        Ok(())
    }
    fn finish(&mut self) -> io::Result<()> {
        if self.last_line_len == 0 {
            return Ok(());
        }
        let mut stdout = io::stdout();
        writeln!(stdout)?;
        stdout.flush()?;
        self.last_line_len = 0;
        Ok(())
    }
}
async fn run_monitor_loop(
    endpoints: Vec<String>,
    refresh: Duration,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    ascii_config: ascii::AsciiConfig,
    show_gas_trend: bool,
) -> Result<()> {
    if endpoints.is_empty() {
        return Err(eyre!("no endpoints configured"));
    }
    let mut fetcher = PeerFetcher::new(endpoints.clone(), refresh)?;
    let mut app = AppState::new(endpoints, refresh, ascii_config, show_gas_trend);
    let mut ticker = time::interval(refresh);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (tx_input, mut rx_input) = mpsc::channel::<InputEvent>(16);
    spawn_input_listener(tx_input);
    loop {
        match next_frame(&mut app, &mut fetcher, &mut rx_input, &mut ticker).await {
            FrameAction::Quit => break,
            FrameAction::Resize => terminal.clear()?,
            FrameAction::Draw => {}
        }
        terminal.draw(|frame| render_ui(frame, &app))?;
    }
    Ok(())
}

enum FrameAction {
    Draw,
    Resize,
    Quit,
}

/// Batch updates from the same poll, including the animation tick, into one
/// frame. The first event sets the deadline so later updates cannot postpone
/// it. Input always draws immediately and includes any pending updates.
async fn next_frame(
    app: &mut AppState,
    fetcher: &mut PeerFetcher,
    input: &mut mpsc::Receiver<InputEvent>,
    ticker: &mut time::Interval,
) -> FrameAction {
    const FRAME_WINDOW: Duration = Duration::from_millis(33);
    let mut pending = false;
    let mut redraw = std::pin::pin!(time::sleep(Duration::ZERO));
    loop {
        tokio::select! {
            update = fetcher.recv() => {
                let Some(update) = update else { return FrameAction::Quit };
                app.update_peer(update);
            }
            Some(event) = input.recv() => {
                return match event {
                    InputEvent::Key(code, modifiers) if app.handle_key(code, modifiers) => FrameAction::Quit,
                    InputEvent::Key(..) => FrameAction::Draw,
                    InputEvent::Resize => FrameAction::Resize,
                };
            }
            _ = ticker.tick() => app.advance_animation(),
            _ = &mut redraw, if pending => return FrameAction::Draw,
            _ = signal::ctrl_c() => return FrameAction::Quit,
        }
        if !pending {
            redraw.as_mut().reset(time::Instant::now() + FRAME_WINDOW);
            pending = true;
        }
    }
}
const MAX_GAS_HISTORY: usize = 180;
struct AppState {
    refresh: Duration,
    ascii: ascii::AsciiAnimator,
    peers: Vec<PeerSlot>,
    // Always a visible peer, or None when the current filters hide every peer.
    focus: Option<usize>,
    events: VecDeque<EventEntry>,
    show_gas_trend: bool,
    gas_history: VecDeque<u64>,
    sort: PeerSort,
    filter_issues_only: bool,
    search_query: String,
    search_editing: bool,
}
impl AppState {
    fn new(
        endpoints: Vec<String>,
        refresh: Duration,
        ascii_config: ascii::AsciiConfig,
        show_gas_trend: bool,
    ) -> Self {
        let peers: Vec<_> = endpoints.into_iter().map(PeerSlot::new).collect();
        let mut events = VecDeque::new();
        push_event(&mut events, EventSeverity::Info, {
            let peer_count = peers.len();
            format!("UPLINK ESTABLISHED. {peer_count} TARGETS ACQUIRED.")
        });
        Self {
            refresh,
            ascii: ascii::AsciiAnimator::with_config(ascii_config),
            focus: (!peers.is_empty()).then_some(0),
            peers,
            events,
            show_gas_trend,
            gas_history: VecDeque::with_capacity(MAX_GAS_HISTORY),
            sort: PeerSort::Health,
            filter_issues_only: false,
            search_query: String::new(),
            search_editing: false,
        }
    }
    fn advance_animation(&mut self) {
        self.record_gas_snapshot();
        self.ascii.advance();
    }
    fn record_gas_snapshot(&mut self) {
        if !self.show_gas_trend {
            return;
        }
        let mut total = 0u64;
        for slot in &self.peers {
            if let Some(snapshot) = &slot.latest
                && let Some(g) = snapshot.metrics.gas_used
            {
                total = total.saturating_add(g);
            }
        }
        self.gas_history.push_back(total);
        while self.gas_history.len() > MAX_GAS_HISTORY {
            self.gas_history.pop_front();
        }
    }
    fn update_peer(&mut self, update: PeerUpdate) {
        let Some(slot) = self.peers.get_mut(update.index) else {
            return;
        };
        slot.update(update.snapshot, &mut self.events);
        // Only this peer can have entered or left the visible set.
        if self.focus == Some(update.index) {
            self.normalize_focus();
        } else if self.focus.is_none() && self.is_visible(update.index) {
            self.focus = Some(update.index);
        }
    }
    fn focus_position(&self, visible: &[usize]) -> usize {
        self.focus
            .and_then(|index| visible.iter().position(|&candidate| candidate == index))
            .unwrap_or(0)
    }
    fn move_focus(&mut self, step: FocusStep) {
        let visible = self.visible_peer_indices();
        if visible.is_empty() {
            return;
        }
        let pos = self.focus_position(&visible);
        let next = match step {
            FocusStep::Next => (pos + 1) % visible.len(),
            FocusStep::Previous => pos.checked_sub(1).unwrap_or(visible.len() - 1),
        };
        self.focus = Some(visible[next]);
    }
    fn ascii_lines(&self, width: u16, max_lines: Option<u16>) -> Vec<String> {
        let limit = max_lines.map(usize::from);
        self.ascii.frame_with_height(width, limit)
    }
    fn gas_history(&self) -> impl Iterator<Item = u64> + '_ {
        self.gas_history.iter().copied()
    }
    fn matching_peers(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.peers.len()).filter(|&index| self.is_visible(index))
    }
    fn visible_peer_indices(&self) -> Vec<usize> {
        let mut visible: Vec<_> = self.matching_peers().collect();
        visible.sort_by(|&left, &right| self.compare_peers(left, right));
        visible
    }
    fn is_visible(&self, index: usize) -> bool {
        let slot = &self.peers[index];
        if self.filter_issues_only && matches!(peer_health(slot), PeerHealth::Healthy) {
            return false;
        }
        if self.search_query.is_empty() {
            return true;
        }
        let needle = self.search_query.as_bytes();
        let matches = |text: &str| {
            text.as_bytes()
                .windows(needle.len())
                .any(|part| part.eq_ignore_ascii_case(needle))
        };
        matches(&slot.endpoint) || slot.alias().is_some_and(matches)
    }
    fn compare_peers(&self, left: usize, right: usize) -> std::cmp::Ordering {
        let (left, right) = (&self.peers[left], &self.peers[right]);
        let by_health = || peer_health_rank(right).cmp(&peer_health_rank(left));
        let by_height = || right.latest_height().cmp(&left.latest_height());
        let by_name = || left.display_name().cmp(right.display_name());
        match self.sort {
            PeerSort::Health => by_health().then_with(by_height).then_with(by_name),
            PeerSort::Height => by_height().then_with(by_health).then_with(by_name),
            PeerSort::Latency => right
                .latency_millis()
                .cmp(&left.latency_millis())
                .then_with(by_health)
                .then_with(by_name),
            PeerSort::Name => by_name().then_with(by_height),
        }
    }
    fn selected_peer(&self) -> Option<(usize, &PeerSlot)> {
        let idx = self.focus?;
        Some((idx, &self.peers[idx]))
    }
    fn latest_event(&self) -> Option<&str> {
        self.events.back().map(|entry| entry.message.as_str())
    }
    fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.normalize_focus();
    }
    fn toggle_issue_filter(&mut self) {
        self.filter_issues_only = !self.filter_issues_only;
        self.normalize_focus();
    }
    fn begin_search(&mut self) {
        self.search_editing = true;
    }
    fn clear_search(&mut self) {
        self.search_query.clear();
        self.search_editing = false;
        self.normalize_focus();
    }
    fn handle_key(
        &mut self,
        code: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
    ) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        if modifiers.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c')) {
            return true;
        }
        if self.search_editing {
            match code {
                KeyCode::Esc => {
                    self.clear_search();
                }
                KeyCode::Enter => {
                    self.search_editing = false;
                    self.normalize_focus();
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.normalize_focus();
                }
                KeyCode::Char(ch)
                    if !modifiers.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
                {
                    self.search_query.push(ch);
                    self.normalize_focus();
                }
                _ => {}
            }
            return false;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Char('n') | KeyCode::Right | KeyCode::Down => self.move_focus(FocusStep::Next),
            KeyCode::Char('p') | KeyCode::Left | KeyCode::Up => {
                self.move_focus(FocusStep::Previous)
            }
            KeyCode::Char('s') => self.cycle_sort(),
            KeyCode::Char('f') => self.toggle_issue_filter(),
            KeyCode::Char('/') => self.begin_search(),
            KeyCode::Char('x') => self.clear_search(),
            _ => {}
        }
        false
    }
    fn filter_label(&self) -> &'static str {
        if self.filter_issues_only {
            "issues"
        } else {
            "all"
        }
    }
    fn search_status(&self) -> String {
        if self.search_query.is_empty() {
            if self.search_editing {
                "search /".to_string()
            } else {
                "search off".to_string()
            }
        } else if self.search_editing {
            format!("search /{}_", self.search_query)
        } else {
            format!("search /{}", self.search_query)
        }
    }
    fn normalize_focus(&mut self) {
        if !self.focus.is_some_and(|index| self.is_visible(index)) {
            // min_by preserves the first equal peer, like the stable table sort.
            let first = self
                .matching_peers()
                .min_by(|&left, &right| self.compare_peers(left, right));
            self.focus = first;
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusStep {
    Next,
    Previous,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeerSort {
    Health,
    Height,
    Latency,
    Name,
}
impl PeerSort {
    fn label(self) -> &'static str {
        match self {
            Self::Health => "health",
            Self::Height => "height",
            Self::Latency => "latency",
            Self::Name => "name",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::Health => Self::Height,
            Self::Height => Self::Latency,
            Self::Latency => Self::Name,
            Self::Name => Self::Health,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventSeverity {
    Info,
    Recovery,
    Warning,
    Critical,
}
impl EventSeverity {
    fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Recovery => "OK",
            Self::Warning => "WARN",
            Self::Critical => "DOWN",
        }
    }
    fn style(self) -> Style {
        Style::default().fg(event_color(self))
    }
}
impl From<NoticeLevel> for EventSeverity {
    fn from(value: NoticeLevel) -> Self {
        match value {
            NoticeLevel::Info => Self::Info,
            NoticeLevel::Warning => Self::Warning,
            NoticeLevel::Critical => Self::Critical,
        }
    }
}
#[derive(Clone, Debug)]
struct EventEntry {
    severity: EventSeverity,
    message: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeerHealth {
    Pending,
    Healthy,
    Degraded,
    Offline,
}
impl PeerHealth {
    fn label(self) -> &'static str {
        match self {
            Self::Pending => "INIT",
            Self::Healthy => "OK",
            Self::Degraded => "WARN",
            Self::Offline => "DOWN",
        }
    }
}
struct PeerSlot {
    endpoint: String,
    latest: Option<PeerSnapshot>,
}
impl PeerSlot {
    fn new(endpoint: String) -> Self {
        Self {
            endpoint,
            latest: None,
        }
    }
    fn update(&mut self, snapshot: PeerSnapshot, events: &mut VecDeque<EventEntry>) {
        let name = snapshot
            .status
            .as_ref()
            .and_then(|s| s.alias.as_deref())
            .unwrap_or(&self.endpoint);
        let was_online = self
            .latest
            .as_ref()
            .is_some_and(|previous| previous.status.is_some());
        let is_online = snapshot.status.is_some();
        if self.latest.is_none() && is_online {
            push_event(
                events,
                EventSeverity::Recovery,
                format!("{name}: telemetry online"),
            );
        } else if was_online && !is_online {
            push_event(
                events,
                EventSeverity::Critical,
                format!("{name}: status endpoint unavailable"),
            );
        } else if !was_online && is_online {
            push_event(
                events,
                EventSeverity::Recovery,
                format!("{name}: telemetry restored"),
            );
        }
        let current_alert = self.latest.as_ref().and_then(PeerSnapshot::primary_notice);
        let next_alert = snapshot.primary_notice();
        if next_alert != current_alert {
            match (current_alert, next_alert) {
                (_, Some(alert)) => {
                    push_event(
                        events,
                        alert.level.into(),
                        format!("{name}: {}", alert.message),
                    );
                }
                (Some(_), None) if is_online => {
                    push_event(
                        events,
                        EventSeverity::Recovery,
                        format!("{name}: warning cleared"),
                    );
                }
                _ => {}
            }
        }
        self.latest = Some(snapshot);
    }
    fn alias(&self) -> Option<&str> {
        self.latest.as_ref()?.status.as_ref()?.alias.as_deref()
    }
    fn display_name(&self) -> &str {
        self.alias().unwrap_or(&self.endpoint)
    }
    fn latest_height(&self) -> u64 {
        self.latest
            .as_ref()
            .and_then(|snapshot| snapshot.status.as_ref()?.blocks)
            .unwrap_or(0)
    }
    fn latency_millis(&self) -> u128 {
        self.latest
            .as_ref()
            .and_then(|snapshot| snapshot.latency)
            .map_or(u128::MAX, |latency| latency.as_millis())
    }
}
enum InputEvent {
    Key(crossterm::event::KeyCode, crossterm::event::KeyModifiers),
    Resize,
}
fn spawn_input_listener(tx: mpsc::Sender<InputEvent>) {
    std::thread::spawn(move || {
        use crossterm::event::{self, Event};
        use std::time::Duration;
        loop {
            if event::poll(Duration::from_millis(100)).unwrap_or(false) {
                match event::read() {
                    Ok(Event::Key(key)) => {
                        if tx
                            .blocking_send(InputEvent::Key(key.code, key.modifiers))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(Event::Resize(_, _)) => {
                        let _ = tx.blocking_send(InputEvent::Resize);
                    }
                    Err(_) => break,
                    _ => {}
                }
            }
        }
    });
}
fn push_event(queue: &mut VecDeque<EventEntry>, severity: EventSeverity, msg: String) {
    const MAX_EVENTS: usize = 32;
    queue.push_back(EventEntry {
        severity,
        message: msg,
    });
    while queue.len() > MAX_EVENTS {
        queue.pop_front();
    }
}
fn render_ui(frame: &mut ratatui::Frame<'_>, app: &AppState) {
    let size = frame.area();
    paint_background(frame, size);
    if size.width < 90 || size.height < 20 {
        render_compact_ui(frame, app);
        return;
    }
    let header_height = if size.height >= 30 { 8 } else { 7 };
    let body_height = size.height - header_height - 1;
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_height),
            Constraint::Length(body_height),
            Constraint::Length(1),
        ])
        .split(size);
    if layout[0].width >= 110 {
        let header_split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(72), Constraint::Percentage(28)])
            .split(layout[0]);
        render_overview_panel(frame, header_split[0], app);
        render_banner_panel(frame, header_split[1], app);
    } else {
        render_overview_panel(frame, layout[0], app);
    }
    let body_split = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(64), Constraint::Percentage(36)])
        .split(layout[1]);
    render_peer_table(frame, body_split[0], app);
    let side_constraints = if app.show_gas_trend && body_split[1].height >= 17 {
        vec![
            Constraint::Length(7),
            Constraint::Min(6),
            Constraint::Length(5),
        ]
    } else {
        vec![Constraint::Length(7), Constraint::Min(0)]
    };
    let side_split = Layout::default()
        .direction(Direction::Vertical)
        .constraints(side_constraints)
        .split(body_split[1]);
    render_focus_panel(frame, side_split[0], app);
    render_events(frame, side_split[1], app);
    if let Some(&trend) = side_split.get(2) {
        render_gas_trend(frame, trend, app);
    }
    render_footer(frame, layout[2], app);
}
fn format_summary_text(app: &AppState) -> String {
    let stats = collect_summary(app);
    format!(
        "online {}/{} • healthy {} • degraded {} • down {} • blocks {}/{} • tx {}/{} • gas {} • avg lat {} • refresh {} ms",
        stats.online,
        stats.peer_count,
        stats.healthy,
        stats.degraded,
        stats.offline,
        compact_u64(stats.blocks),
        compact_u64(stats.non_empty),
        compact_u64(stats.approved),
        compact_u64(stats.rejected),
        compact_u64(stats.gas),
        metric_with_unit(stats.avg_latency_ms, " ms"),
        app.refresh.as_millis()
    )
}
fn peer_table_title(app: &AppState, total: usize, window: &Range<usize>) -> String {
    if total == 0 {
        if app.peers.is_empty() {
            return "Peer Mesh".to_string();
        }
        return format!("Peer Mesh  no matches  {}", app.search_status());
    }
    // A header-only table still names the first matching row.
    format!(
        "Peer Mesh  rows {}-{}/{total}  sort {}  filter {}  {}",
        window.start + 1,
        window.end.max(1),
        app.sort.label(),
        app.filter_label(),
        app.search_status()
    )
}
fn format_headless_line(app: &AppState) -> String {
    let summary = format_summary_text(app);
    app.latest_event().map_or_else(
        || format!("[headless] {summary}"),
        |event| format!("[headless] {summary} • {event}"),
    )
}
fn paint_background(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect) {
    frame.render_widget(
        Block::default().style(Style::default().bg(MONITOR_THEME.background)),
        area,
    );
}
fn panel_style(foreground: Color) -> Style {
    Style::default().fg(foreground).bg(MONITOR_THEME.panel)
}
fn panel_block(title: impl Into<String>, border: Color) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .style(panel_style(MONITOR_THEME.text))
        .title(Span::styled(
            title.into(),
            Style::default()
                .fg(MONITOR_THEME.title)
                .add_modifier(Modifier::BOLD),
        ))
}
fn text_panel<'a>(
    title: impl Into<String>,
    border: Color,
    content: impl Into<Text<'a>>,
) -> Paragraph<'a> {
    Paragraph::new(content)
        .block(panel_block(title, border))
        .style(panel_style(MONITOR_THEME.text))
        .wrap(Wrap { trim: true })
}
fn label_span(label: impl Into<String>) -> Span<'static> {
    Span::styled(
        label.into(),
        Style::default()
            .fg(MONITOR_THEME.muted)
            .add_modifier(Modifier::BOLD),
    )
}
fn value_span(value: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(
        value.into(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}
fn muted_span(value: impl Into<String>) -> Span<'static> {
    Span::styled(value.into(), Style::default().fg(MONITOR_THEME.muted))
}
fn separator_span() -> Span<'static> {
    Span::styled("  |  ", Style::default().fg(MONITOR_THEME.border))
}
fn metric_line<const N: usize>(metrics: [(&'static str, String, Color); N]) -> Line<'static> {
    let mut spans = Vec::with_capacity(4 * N);
    for (label, value, color) in metrics {
        if !spans.is_empty() {
            spans.push(separator_span());
        }
        spans.extend([label_span(label), Span::raw(" "), value_span(value, color)]);
    }
    Line::from(spans)
}
fn compact_metric(value: Option<u64>) -> String {
    value.map_or_else(|| "-".into(), compact_u64)
}
fn metric_with_unit(value: Option<impl std::fmt::Display>, unit: &str) -> String {
    value.map_or_else(|| "-".into(), |value| format!("{value}{unit}"))
}
fn health_color(health: PeerHealth) -> Color {
    match health {
        PeerHealth::Pending => MONITOR_THEME.pending,
        PeerHealth::Healthy => MONITOR_THEME.healthy,
        PeerHealth::Degraded => MONITOR_THEME.warning,
        PeerHealth::Offline => MONITOR_THEME.danger,
    }
}
fn event_color(severity: EventSeverity) -> Color {
    match severity {
        EventSeverity::Info => MONITOR_THEME.accent,
        EventSeverity::Recovery => MONITOR_THEME.healthy,
        EventSeverity::Warning => MONITOR_THEME.warning,
        EventSeverity::Critical => MONITOR_THEME.danger,
    }
}
fn overview_lines(app: &AppState) -> Vec<Line<'static>> {
    let stats = collect_summary(app);
    let theme = &MONITOR_THEME;
    let online = format!("{}/{} online", stats.online, stats.peer_count);
    let blocks = format!(
        "{} blocks / {} non-empty",
        compact_u64(stats.blocks),
        compact_u64(stats.non_empty)
    );
    let txs = format!(
        "{} ok / {} rej",
        compact_u64(stats.approved),
        compact_u64(stats.rejected)
    );
    let filter_color = if app.filter_issues_only {
        theme.warning
    } else {
        theme.text
    };
    let search_color = if app.search_editing {
        theme.accent
    } else {
        theme.text
    };
    vec![
        metric_line([
            ("NETWORK", online, theme.accent),
            ("OK", stats.healthy.to_string(), theme.healthy),
            ("WARN", stats.degraded.to_string(), theme.warning),
            ("DOWN", stats.offline.to_string(), theme.danger),
            ("REPORTED", stats.reported.to_string(), theme.text),
        ]),
        metric_line([
            ("LEDGER", blocks, theme.text),
            ("QUEUE", compact_u64(stats.queue), theme.accent_alt),
        ]),
        metric_line([
            ("FLOW", txs, theme.text),
            ("GAS", compact_u64(stats.gas), theme.accent),
            (
                "AVG LAT",
                metric_with_unit(stats.avg_latency_ms, " ms"),
                theme.text,
            ),
        ]),
        metric_line([
            ("VIEW", format!("sort {}", app.sort.label()), theme.text),
            ("FILTER", app.filter_label().into(), filter_color),
            ("SEARCH", app.search_status(), search_color),
            (
                "REFRESH",
                format!("{} ms", app.refresh.as_millis()),
                theme.muted,
            ),
        ]),
        overview_focus_line(app),
    ]
}
fn overview_focus_line(app: &AppState) -> Line<'static> {
    let mut focus = Vec::new();
    focus.push(label_span("FOCUS"));
    focus.push(Span::raw(" "));
    if let Some((_, slot)) = app.selected_peer() {
        let health = peer_health(slot);
        focus.push(value_span(slot.display_name(), MONITOR_THEME.title));
        focus.push(Span::raw("  "));
        focus.push(value_span(health.label(), health_color(health)));
        focus.push(Span::raw("  "));
        focus.push(Span::styled(
            peer_note(slot),
            Style::default().fg(MONITOR_THEME.text),
        ));
    } else if app.peers.is_empty() {
        focus.push(muted_span("no peers configured"));
    } else {
        focus.push(muted_span("no peers match the current view"));
    }
    Line::from(focus)
}
fn render_peer_table(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, app: &AppState) {
    if area.height < 3 || area.width < 20 {
        return;
    }
    let visible = app.visible_peer_indices();
    let window = visible_peer_window(app, &visible, area.height);
    let title = peer_table_title(app, visible.len(), &window);
    let header = Row::new(["Peer", "Height", "Tx ok/rej", "Q", "Gas", "RTT", "Signal"]).style(
        Style::default()
            .fg(MONITOR_THEME.selected_fg)
            .bg(MONITOR_THEME.accent)
            .add_modifier(Modifier::BOLD),
    );
    let rows = visible[window]
        .iter()
        .enumerate()
        .map(|(offset, &idx)| peer_row(&app.peers[idx], app.focus == Some(idx), offset));
    let widths = [
        Constraint::Percentage(22),
        Constraint::Percentage(10),
        Constraint::Percentage(15),
        Constraint::Percentage(10),
        Constraint::Percentage(10),
        Constraint::Percentage(9),
        Constraint::Percentage(24),
    ];
    let table = Table::new(rows, widths)
        .header(header)
        .block(panel_block(title, MONITOR_THEME.border));
    frame.render_widget(table, area);
}
fn render_gas_trend(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, app: &AppState) {
    if area.height < 3 || area.width < 16 {
        return;
    }
    let data: Vec<u64> = app.gas_history().collect();
    let latest = data.last().copied().unwrap_or(0);
    let (min, max) = data
        .iter()
        .copied()
        .fold((u64::MAX, 0u64), |(min, max), value| {
            (min.min(value), max.max(value))
        });
    let min = if min == u64::MAX { 0 } else { min };
    let max = max.max(1);
    let title = format!(
        "Gas Trend  min {}  max {}  now {}",
        compact_u64(min),
        compact_u64(max),
        compact_u64(latest)
    );
    let block = panel_block(title, MONITOR_THEME.accent);
    if data.is_empty() {
        let help = Paragraph::new("Waiting for gas metrics...")
            .block(block)
            .style(panel_style(MONITOR_THEME.muted));
        frame.render_widget(help, area);
        return;
    }
    let spark = Sparkline::default()
        .block(block)
        .style(panel_style(MONITOR_THEME.accent))
        .data(&data)
        .max(max);
    frame.render_widget(spark, area);
}
fn peer_row(slot: &PeerSlot, selected: bool, offset: usize) -> Row<'_> {
    let theme = &MONITOR_THEME;
    let health = peer_health(slot);
    let color = health_color(health);
    let name_color = if health == PeerHealth::Healthy {
        theme.title
    } else {
        color
    };
    let snapshot = slot.latest.as_ref();
    let status = snapshot.and_then(|sample| sample.status.as_ref());
    let txs = status.map_or_else(
        || "-".into(),
        |status| {
            format!(
                "{}/{}",
                compact_u64(status.txs_approved.unwrap_or(0)),
                compact_u64(status.txs_rejected.unwrap_or(0))
            )
        },
    );
    let blocks = compact_metric(status.and_then(|status| status.blocks));
    let queue = compact_metric(status.and_then(|status| status.queue_size));
    let gas = compact_metric(snapshot.and_then(|sample| sample.metrics.gas_used));
    let latency = snapshot
        .and_then(|sample| sample.latency)
        .map(|value| value.as_millis());
    let note = if snapshot.is_some() {
        peer_note(slot)
    } else {
        "waiting for first sample".into()
    };
    let style = if selected {
        Style::default()
            .fg(theme.selected_fg)
            .bg(theme.selected_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        let background = if offset.is_multiple_of(2) {
            theme.panel
        } else {
            theme.panel_alt
        };
        Style::default().fg(theme.text).bg(background)
    };
    let plain = |value, color| Cell::from(Span::styled(value, Style::default().fg(color)));
    let bold = |color| Style::default().fg(color).add_modifier(Modifier::BOLD);
    Row::new([
        Cell::from(Span::styled(slot.display_name(), bold(name_color))),
        plain(blocks, theme.text),
        plain(txs, theme.text),
        plain(queue, theme.accent_alt),
        plain(gas, theme.accent),
        plain(metric_with_unit(latency, "ms"), theme.text),
        Cell::from(Span::styled(
            format!("{} {note}", health.label()),
            bold(color),
        )),
    ])
    .style(style)
}
fn render_events(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, app: &AppState) {
    if area.height < 3 || area.width < 20 {
        return;
    }
    let lines: Vec<Line<'_>> = if app.events.is_empty() {
        vec![Line::from(Span::styled(
            "Waiting for peer activity...",
            Style::default().fg(MONITOR_THEME.muted),
        ))]
    } else {
        app.events
            .iter()
            .rev()
            .map(|msg| {
                Line::from(vec![
                    Span::styled(
                        format!("[{}] ", msg.severity.label()),
                        msg.severity.style().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(&msg.message, Style::default().fg(MONITOR_THEME.text)),
                ])
            })
            .collect()
    };
    let events = text_panel(
        format!("Alerts & Activity  last {}", app.events.len()),
        MONITOR_THEME.border,
        lines,
    );
    frame.render_widget(events, area);
}
fn render_compact_ui(frame: &mut ratatui::Frame<'_>, app: &AppState) {
    let size = frame.area();
    if size.height < 8 || size.width < 42 {
        let summary = text_panel(
            "Iroha Monitor",
            MONITOR_THEME.accent,
            format_summary_text(app),
        );
        frame.render_widget(summary, size);
        return;
    }
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(0)])
        .split(size);
    render_overview_panel(frame, layout[0], app);
    if layout[1].height >= 8 {
        let body = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(4)])
            .split(layout[1]);
        render_peer_table(frame, body[0], app);
        render_events(frame, body[1], app);
    } else {
        render_peer_table(frame, layout[1], app);
    }
}
fn render_overview_panel(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    app: &AppState,
) {
    if area.height < 3 || area.width < 20 {
        return;
    }
    let overview = text_panel(
        "Iroha Monitor - Live Network",
        MONITOR_THEME.accent,
        overview_lines(app),
    );
    frame.render_widget(overview, area);
}
fn render_banner_panel(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    app: &AppState,
) {
    if area.height < 3 || area.width < 16 {
        return;
    }
    let banner_lines = app.ascii_lines(
        area.width.saturating_sub(2),
        Some(area.height.saturating_sub(2)),
    );
    let banner = Paragraph::new(banner_lines.join("\n"))
        .block(panel_block("Festival Signal", MONITOR_THEME.accent_alt))
        .style(panel_style(MONITOR_THEME.muted));
    frame.render_widget(banner, area);
}
fn render_focus_panel(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, app: &AppState) {
    if area.height < 3 || area.width < 20 {
        return;
    }
    let (title, border, lines) = match app.selected_peer() {
        Some((index, slot)) => {
            let health = peer_health(slot);
            (
                format!("Selected Peer - {}", health.label()),
                health_color(health),
                selected_peer_focus_lines(app, index, slot, health),
            )
        }
        None => {
            let message = if app.peers.is_empty() {
                "No peers configured"
            } else {
                "No peers match the current view"
            };
            (
                "Selected Peer".to_string(),
                MONITOR_THEME.border,
                vec![Line::from(muted_span(message))],
            )
        }
    };
    let panel = text_panel(title, border, lines);
    frame.render_widget(panel, area);
}
fn selected_peer_focus_lines(
    app: &AppState,
    index: usize,
    slot: &PeerSlot,
    health: PeerHealth,
) -> Vec<Line<'static>> {
    let color = health_color(health);
    let header = Line::from(vec![
        label_span("PEER"),
        Span::raw(" "),
        value_span(slot.display_name(), MONITOR_THEME.title),
        separator_span(),
        value_span(health.label(), color),
        Span::raw(format!("  {}/{}", index + 1, app.peers.len())),
    ]);
    let mut rows = vec![header, endpoint_line(slot)];
    if let Some(snapshot) = &slot.latest
        && let Some(status) = &snapshot.status
    {
        rows.extend(snapshot_lines(snapshot, status));
    }
    rows.push(Line::from(vec![
        label_span("NOTE"),
        Span::raw(" "),
        Span::styled(peer_note(slot), Style::default().fg(color)),
    ]));
    rows
}
fn endpoint_line(slot: &PeerSlot) -> Line<'static> {
    Line::from(vec![
        label_span("ENDPOINT"),
        Span::raw(" "),
        Span::styled(
            slot.endpoint.clone(),
            Style::default().fg(MONITOR_THEME.text),
        ),
    ])
}
fn snapshot_lines(snapshot: &PeerSnapshot, status: &StatusPayload) -> [Line<'static>; 3] {
    let theme = &MONITOR_THEME;
    let txs = format!(
        "{} / {}",
        compact_metric(status.txs_approved),
        compact_metric(status.txs_rejected)
    );
    let latency = snapshot.latency.map(|value| value.as_millis());
    [
        metric_line([
            ("HEIGHT", compact_metric(status.blocks), theme.text),
            ("TX", txs, theme.text),
            ("QUEUE", compact_metric(status.queue_size), theme.accent_alt),
        ]),
        metric_line([
            ("LATENCY", metric_with_unit(latency, " ms"), theme.text),
            (
                "COMMIT",
                metric_with_unit(status.commit_time_ms, " ms"),
                theme.text,
            ),
            (
                "VIEWS",
                metric_with_unit(status.view_changes, ""),
                theme.warning,
            ),
        ]),
        metric_line([
            ("UPTIME", metric_with_unit(status.uptime, " s"), theme.text),
            (
                "GAS",
                compact_metric(snapshot.metrics.gas_used),
                theme.accent,
            ),
            (
                "FEES",
                compact_metric(snapshot.metrics.fee_units),
                theme.text,
            ),
        ]),
    ]
}
fn render_footer(frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, app: &AppState) {
    if area.height == 0 {
        return;
    }
    let selected = app
        .selected_peer()
        .map(|(_, slot)| format!("selected {}", slot.display_name()));
    let mut spans = vec![
        label_span("q"),
        muted_span(" quit"),
        separator_span(),
        label_span("arrows n/p"),
        muted_span(" focus"),
        separator_span(),
        label_span("s"),
        muted_span(format!(" sort:{}", app.sort.label())),
        separator_span(),
        label_span("f"),
        muted_span(format!(
            " issues:{}",
            if app.filter_issues_only { "on" } else { "off" }
        )),
        separator_span(),
        label_span("/"),
        muted_span(" search"),
        separator_span(),
        label_span("x"),
        muted_span(" clear"),
        separator_span(),
        muted_span(app.search_status()),
    ];
    if let Some(selected) = selected {
        spans.push(separator_span());
        spans.push(value_span(selected, MONITOR_THEME.text));
        spans.push(separator_span());
        spans.push(muted_span(format!("body limit {STATUS_BODY_LIMIT} bytes")));
    }
    let footer = Paragraph::new(Line::from(spans)).style(
        Style::default()
            .fg(MONITOR_THEME.muted)
            .bg(MONITOR_THEME.background),
    );
    frame.render_widget(footer, area);
}
#[derive(Default)]
struct SummaryStats {
    peer_count: usize,
    online: usize,
    healthy: usize,
    degraded: usize,
    offline: usize,
    reported: u64,
    blocks: u64,
    non_empty: u64,
    approved: u64,
    rejected: u64,
    queue: u64,
    gas: u64,
    avg_latency_ms: Option<u128>,
}
fn collect_summary(app: &AppState) -> SummaryStats {
    let mut stats = SummaryStats {
        peer_count: app.peers.len(),
        ..SummaryStats::default()
    };
    let mut latency_total = 0u128;
    let mut latency_count = 0u128;
    for slot in &app.peers {
        match peer_health(slot) {
            PeerHealth::Healthy => stats.healthy += 1,
            PeerHealth::Degraded => stats.degraded += 1,
            PeerHealth::Offline => stats.offline += 1,
            PeerHealth::Pending => continue,
        }
        let Some(snapshot) = &slot.latest else {
            continue;
        };
        if let Some(status) = &snapshot.status {
            stats.online += 1;
            stats.blocks += status.blocks.unwrap_or(0);
            stats.non_empty += status.blocks_non_empty.unwrap_or(0);
            stats.approved += status.txs_approved.unwrap_or(0);
            stats.rejected += status.txs_rejected.unwrap_or(0);
            stats.queue += status.queue_size.unwrap_or(0);
            stats.reported = stats.reported.max(status.peers.unwrap_or(0));
        }
        stats.gas += snapshot.metrics.gas_used.unwrap_or(0);
        if let Some(latency) = snapshot.latency {
            latency_total += latency.as_millis();
            latency_count += 1;
        }
    }
    stats.avg_latency_ms = latency_total.checked_div(latency_count);
    stats
}
fn visible_peer_window(app: &AppState, visible: &[usize], area_height: u16) -> Range<usize> {
    let capacity = usize::from(area_height.saturating_sub(3));
    if capacity == 0 || visible.len() <= capacity {
        return 0..visible.len().min(capacity);
    }
    let start = app
        .focus_position(visible)
        .saturating_sub(capacity / 2)
        .min(visible.len() - capacity);
    start..start + capacity
}
fn peer_health(slot: &PeerSlot) -> PeerHealth {
    let Some(snapshot) = &slot.latest else {
        return PeerHealth::Pending;
    };
    if snapshot.status.is_none() {
        return PeerHealth::Offline;
    }
    snapshot
        .primary_notice()
        .map_or(PeerHealth::Healthy, |notice| match notice.level {
            NoticeLevel::Info => PeerHealth::Healthy,
            NoticeLevel::Warning => PeerHealth::Degraded,
            NoticeLevel::Critical => PeerHealth::Offline,
        })
}
fn peer_note(slot: &PeerSlot) -> String {
    if let Some(snapshot) = &slot.latest {
        if let Some(notice) = snapshot.primary_notice() {
            return notice.message.clone();
        }
        if let Some(status) = &snapshot.status {
            if let Some(commit_time_ms) = status.commit_time_ms {
                return format!("commit {commit_time_ms} ms");
            }
            if let Some(view_changes) = status.view_changes {
                return format!("view changes {view_changes}");
            }
            if let Some(uptime) = status.uptime {
                return format!("uptime {uptime} s");
            }
        }
        return "nominal".to_string();
    }
    "awaiting data".to_string()
}
fn peer_health_rank(slot: &PeerSlot) -> u8 {
    match peer_health(slot) {
        PeerHealth::Offline => 3,
        PeerHealth::Degraded => 2,
        PeerHealth::Pending => 1,
        PeerHealth::Healthy => 0,
    }
}
fn compact_u64(value: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("B", 1_000_000_000), ("M", 1_000_000), ("k", 1_000)];
    for (suffix, scale) in UNITS {
        if value >= scale {
            let scale_u128 = u128::from(scale);
            return if value >= scale.saturating_mul(10) {
                let rounded = (u128::from(value) + scale_u128 / 2) / scale_u128;
                format!("{rounded}{suffix}")
            } else {
                let tenths = (u128::from(value) * 10 + scale_u128 / 2) / scale_u128;
                let whole = tenths / 10;
                let frac = tenths % 10;
                format!("{whole}.{frac}{suffix}")
            };
        }
    }
    value.to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{
        MetricsSnapshot, NoticeKind, PeerNotice, PeerSnapshot, PeerUpdate, StatusPayload,
    };
    use ratatui::backend::TestBackend;
    use std::time::Duration;
    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }
    #[test]
    fn normalize_endpoint_adds_http_scheme() {
        let endpoint = normalize_endpoint("torii.local:8080").expect("normalize endpoint");
        assert_eq!(endpoint, "http://torii.local:8080");
    }
    #[test]
    fn normalize_endpoint_rejects_invalid_scheme() {
        let err = normalize_endpoint("ssh://torii.local").unwrap_err();
        assert!(
            err.to_string().contains("unsupported scheme"),
            "unexpected error: {err:?}"
        );
    }
    #[test]
    fn push_event_caps_history() {
        let mut events = VecDeque::new();
        for i in 0..48 {
            push_event(&mut events, EventSeverity::Info, format!("event {i}"));
        }
        assert!(events.len() <= 32);
        assert_eq!(events.front().unwrap().message, "event 16");
        assert_eq!(events.back().unwrap().message, "event 47");
    }
    #[test]
    fn gas_history_records_and_caps() {
        let mut app = AppState::new(
            vec!["http://stub".into()],
            Duration::from_millis(200),
            ascii::AsciiConfig::default(),
            true,
        );
        for i in 0..(MAX_GAS_HISTORY + 10) {
            let snapshot = PeerSnapshot {
                status: None,
                metrics: MetricsSnapshot {
                    gas_used: Some(i as u64),
                    fee_units: None,
                    fee_scale: None,
                },
                latency: None,
                notices: Vec::new(),
            };
            app.update_peer(PeerUpdate { index: 0, snapshot });
            app.advance_animation();
        }
        let samples: Vec<u64> = app.gas_history().collect();
        assert!(samples.len() <= MAX_GAS_HISTORY);
        assert_eq!(samples.last().copied(), Some((MAX_GAS_HISTORY + 9) as u64));
    }
    #[test]
    fn summary_and_headless_line_include_metrics_and_events() {
        let refresh = Duration::from_millis(1_000);
        let mut app = AppState::new(
            vec!["http://peer-0".to_string()],
            refresh,
            ascii::AsciiConfig::default(),
            true,
        );
        let initial_line = format_headless_line(&app);
        assert!(
            initial_line.contains("UPLINK ESTABLISHED"),
            "expected initial line to mention awakening, got `{initial_line}`"
        );
        let status = StatusPayload {
            alias: Some("peer-0".to_string()),
            peers: Some(4),
            blocks: Some(10),
            blocks_non_empty: Some(6),
            txs_approved: Some(7),
            txs_rejected: Some(1),
            queue_size: Some(2),
            ..Default::default()
        };
        let snapshot = PeerSnapshot {
            status: Some(status),
            metrics: MetricsSnapshot {
                gas_used: Some(50),
                fee_units: None,
                fee_scale: None,
            },
            latency: Some(Duration::from_millis(30)),
            notices: Vec::new(),
        };
        app.update_peer(PeerUpdate { index: 0, snapshot });
        let summary = format_summary_text(&app);
        assert!(
            summary.contains("online 1/1"),
            "unexpected summary `{summary}`"
        );
        assert!(
            summary.contains("blocks 10/6"),
            "unexpected summary `{summary}`"
        );
        assert!(summary.contains("tx 7/1"), "unexpected summary `{summary}`");
        assert!(summary.contains("gas 50"), "unexpected summary `{summary}`");
        assert!(
            summary.contains("avg lat 30 ms"),
            "unexpected summary `{summary}`"
        );
        let headless_line = format_headless_line(&app);
        assert!(
            headless_line.contains("telemetry online"),
            "expected join event in `{headless_line}`"
        );
    }
    #[test]
    fn overview_lines_surface_health_and_controls() {
        let mut app = AppState::new(
            vec!["http://peer-a".to_string(), "http://peer-b".to_string()],
            Duration::from_millis(800),
            ascii::AsciiConfig::default(),
            false,
        );
        app.update_peer(PeerUpdate {
            index: 0,
            snapshot: PeerSnapshot {
                status: Some(StatusPayload {
                    alias: Some("alpha".to_string()),
                    peers: Some(2),
                    blocks: Some(42),
                    blocks_non_empty: Some(40),
                    txs_approved: Some(12),
                    queue_size: Some(3),
                    ..Default::default()
                }),
                metrics: MetricsSnapshot {
                    gas_used: Some(900),
                    fee_units: None,
                    fee_scale: None,
                },
                latency: Some(Duration::from_millis(25)),
                notices: Vec::new(),
            },
        });
        app.update_peer(PeerUpdate {
            index: 1,
            snapshot: PeerSnapshot {
                status: None,
                metrics: MetricsSnapshot::default(),
                latency: None,
                notices: vec![PeerNotice {
                    level: NoticeLevel::Critical,
                    kind: NoticeKind::StatusFetchFailed,
                    message: "status unreachable".to_string(),
                }],
            },
        });
        let lines = overview_lines(&app)
            .iter()
            .map(line_text)
            .collect::<Vec<_>>();
        assert!(
            lines[0].contains("NETWORK 1/2 online")
                && lines[0].contains("OK 1")
                && lines[0].contains("DOWN 1"),
            "unexpected network line: {}",
            lines[0]
        );
        assert!(lines[1].contains("LEDGER 42 blocks / 40 non-empty"));
        assert!(lines[2].contains("GAS 900"));
        assert!(lines[3].contains("VIEW sort health"));
        assert!(lines[4].contains("FOCUS"));
    }
    #[test]
    fn peer_updates_only_emit_warning_state_changes() {
        let mut events = VecDeque::new();
        let mut slot = PeerSlot::new("http://peer-0".to_string());
        let warning_snapshot = PeerSnapshot {
            status: Some(StatusPayload {
                alias: Some("peer-0".to_string()),
                ..Default::default()
            }),
            metrics: MetricsSnapshot::default(),
            latency: None,
            notices: vec![PeerNotice {
                level: NoticeLevel::Warning,
                kind: NoticeKind::MetricsFetchFailed,
                message: "metrics timeout".to_string(),
            }],
        };
        slot.update(warning_snapshot.clone(), &mut events);
        let first_len = events.len();
        slot.update(warning_snapshot, &mut events);
        assert_eq!(
            events.len(),
            first_len,
            "repeating the same warning should not flood the event log"
        );
    }
    #[test]
    fn render_ui_handles_narrow_terminal() {
        let mut app = AppState::new(
            vec!["stub://peer/1/3".to_string()],
            Duration::from_millis(500),
            ascii::AsciiConfig::default(),
            false,
        );
        app.advance_animation();
        let backend = TestBackend::new(48, 16);
        let mut terminal = Terminal::new(backend).expect("setup test backend");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            terminal
                .draw(|frame| render_ui(frame, &app))
                .expect("render should succeed on narrow terminals");
        }));
        assert!(
            result.is_ok(),
            "render_ui panicked on narrow terminal: {result:?}"
        );
    }
    #[test]
    fn interactive_monitor_requires_terminal_input_and_output() {
        assert!(interactive_terminal(true, true));
        assert!(!interactive_terminal(true, false));
        assert!(!interactive_terminal(false, true));
        assert!(!interactive_terminal(false, false));
    }
    #[test]
    fn headless_frame_limit_preserves_default_and_unlimited_modes() {
        let mut args = Args::parse_from(["iroha_monitor"]);
        assert_eq!(
            headless_limit_from_args(&args),
            Some(DEFAULT_HEADLESS_MAX_FRAMES)
        );
        args.headless_max_frames = Some(0);
        assert_eq!(headless_limit_from_args(&args), None);
    }
    #[test]
    fn headless_fallback_accepts_non_tty_errors() {
        let err = io::Error::from_raw_os_error(6);
        assert!(should_fallback_to_headless(&err));
    }
    #[test]
    fn visible_peers_follow_sort_filter_and_search() {
        let mut app = AppState::new(
            vec![
                "http://peer-a".to_string(),
                "http://peer-b".to_string(),
                "http://peer-c".to_string(),
            ],
            Duration::from_millis(500),
            ascii::AsciiConfig::default(),
            false,
        );
        let healthy = PeerSnapshot {
            status: Some(StatusPayload {
                alias: Some("alpha".to_string()),
                blocks: Some(12),
                ..Default::default()
            }),
            metrics: MetricsSnapshot::default(),
            latency: Some(Duration::from_millis(20)),
            notices: Vec::new(),
        };
        let degraded = PeerSnapshot {
            status: Some(StatusPayload {
                alias: Some("beta".to_string()),
                blocks: Some(20),
                ..Default::default()
            }),
            metrics: MetricsSnapshot::default(),
            latency: Some(Duration::from_millis(85)),
            notices: vec![PeerNotice {
                level: NoticeLevel::Warning,
                kind: NoticeKind::MetricsFetchFailed,
                message: "metrics timeout".to_string(),
            }],
        };
        let offline = PeerSnapshot {
            status: None,
            metrics: MetricsSnapshot::default(),
            latency: None,
            notices: vec![PeerNotice {
                level: NoticeLevel::Critical,
                kind: NoticeKind::StatusFetchFailed,
                message: "status unreachable".to_string(),
            }],
        };
        app.update_peer(PeerUpdate {
            index: 0,
            snapshot: healthy,
        });
        app.update_peer(PeerUpdate {
            index: 1,
            snapshot: degraded,
        });
        app.update_peer(PeerUpdate {
            index: 2,
            snapshot: offline,
        });
        assert_eq!(app.visible_peer_indices(), vec![2, 1, 0]);
        app.toggle_issue_filter();
        assert_eq!(app.visible_peer_indices(), vec![2, 1]);
        app.search_query = "beta".to_string();
        app.normalize_focus();
        assert_eq!(app.visible_peer_indices(), vec![1]);
        assert_eq!(app.focus, Some(1));
        app.search_query = "peer-c".to_string();
        app.normalize_focus();
        assert_eq!(app.visible_peer_indices(), vec![2]);
        app.search_query.clear();
        app.sort = PeerSort::Name;
        app.normalize_focus();
        assert_eq!(app.visible_peer_indices(), vec![1, 2]);
    }
    #[tokio::test]
    async fn interactive_frame_renders_a_response_before_the_next_poll() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let refresh = Duration::from_secs(60);
        let endpoints = vec!["stub://peer/1/1".to_owned()];
        let mut fetcher = PeerFetcher::new(endpoints.clone(), refresh).unwrap();
        let mut app = AppState::new(endpoints, refresh, ascii::AsciiConfig::default(), true);
        let (tx, mut input) = mpsc::channel(2);
        let mut ticker = time::interval_at(time::Instant::now() + refresh, refresh);
        let action = time::timeout(
            Duration::from_secs(10),
            next_frame(&mut app, &mut fetcher, &mut input, &mut ticker),
        )
        .await
        .expect("the first response should trigger a redraw without an animation tick");
        assert!(matches!(action, FrameAction::Draw));
        assert_eq!(app.peers[0].latest_height(), 43);
        assert!(app.gas_history.is_empty(), "only ticks should add samples");

        tx.try_send(InputEvent::Resize).unwrap();
        tx.try_send(InputEvent::Key(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(matches!(
            next_frame(&mut app, &mut fetcher, &mut input, &mut ticker).await,
            FrameAction::Resize
        ));
        assert!(matches!(
            next_frame(&mut app, &mut fetcher, &mut input, &mut ticker).await,
            FrameAction::Quit
        ));
    }
    #[test]
    fn focus_tracks_visibility_across_updates_and_navigation() {
        let mut app = AppState::new(
            vec!["peer-0".into(), "peer-1".into(), "peer-2".into()],
            Duration::from_millis(500),
            ascii::AsciiConfig::default(),
            false,
        );
        let update = |index, alias: &str, blocks| PeerUpdate {
            index,
            snapshot: PeerSnapshot {
                status: Some(StatusPayload {
                    alias: Some(alias.into()),
                    blocks: Some(blocks),
                    ..Default::default()
                }),
                metrics: MetricsSnapshot::default(),
                latency: None,
                notices: Vec::new(),
            },
        };
        app.search_query = "祭A".into();
        app.normalize_focus();
        assert!(app.selected_peer().is_none());
        app.update_peer(update(2, "祭a", 5));
        assert_eq!(app.focus, Some(2));
        app.update_peer(update(0, "祭a", 9));
        app.update_peer(update(1, "祭a", 9));
        // A newly higher peer must not steal focus. The one-row window follows it.
        let visible = app.visible_peer_indices();
        assert_eq!(visible, [0, 1, 2]);
        assert_eq!(visible_peer_window(&app, &visible, 4), 2..3);
        app.move_focus(FocusStep::Next);
        assert_eq!(app.focus, Some(0));
        app.move_focus(FocusStep::Previous);
        assert_eq!(app.focus, Some(2));

        app.update_peer(update(2, "hidden", 10));
        let (index, slot) = app.selected_peer().expect("first peer among equal ranks");
        assert_eq!(index, 0);
        let mut terminal = Terminal::new(TestBackend::new(110, 6)).unwrap();
        terminal
            .draw(|frame| render_peer_table(frame, frame.area(), &app))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        assert!(
            cells
                .windows(3)
                .any(|row| row[0].symbol() == "祭" && row[2].symbol() == "a")
        );
        let rows = selected_peer_focus_lines(&app, index, slot, peer_health(slot));
        assert!(line_text(&rows[0]).contains("祭a"));
        app.toggle_issue_filter();
        assert!(app.selected_peer().is_none());
        app.update_peer(update(1, "祭a", 12));
        assert!(app.selected_peer().is_none());
        app.toggle_issue_filter();
        assert_eq!(app.focus, Some(1));
    }
    #[test]
    fn peer_window_centers_focus_and_clamps_at_the_edges() {
        let mut app = AppState::new(
            (0..6).map(|index| format!("peer-{index}")).collect(),
            Duration::from_secs(1),
            ascii::AsciiConfig::default(),
            false,
        );
        let visible = [5, 3, 2, 1, 0];
        assert_eq!(visible_peer_window(&app, &visible, 6), 2..5);
        app.focus = Some(2);
        assert_eq!(visible_peer_window(&app, &visible, 6), 1..4);
        app.focus = Some(5);
        assert_eq!(visible_peer_window(&app, &visible, 6), 0..3);
        assert_eq!(visible_peer_window(&app, &visible, 10), 0..5);
        let empty = visible_peer_window(&app, &visible, 3);
        assert!(empty.is_empty());
        assert!(peer_table_title(&app, visible.len(), &empty).contains("rows 1-1/5"));
    }
    #[test]
    fn partial_snapshots_keep_distinct_table_and_detail_formats() {
        let mut app = AppState::new(
            vec!["alpha".into(), "beta".into(), "gamma".into()],
            Duration::from_secs(1),
            ascii::AsciiConfig::default(),
            false,
        );
        let status = StatusPayload {
            blocks: Some(42),
            uptime: Some(90),
            ..Default::default()
        };
        let snapshot = PeerSnapshot {
            status: Some(status.clone()),
            latency: Some(Duration::from_millis(7)),
            metrics: MetricsSnapshot {
                fee_units: Some(19),
                ..Default::default()
            },
            notices: Vec::new(),
        };
        let [ledger, timing, resources] =
            snapshot_lines(&snapshot, &status).map(|line| line_text(&line));
        assert_eq!(ledger, "HEIGHT 42  |  TX - / -  |  QUEUE -");
        assert_eq!(timing, "LATENCY 7 ms  |  COMMIT -  |  VIEWS -");
        assert_eq!(resources, "UPTIME 90 s  |  GAS -  |  FEES 19");
        app.update_peer(PeerUpdate { index: 0, snapshot });
        app.update_peer(PeerUpdate {
            index: 1,
            snapshot: PeerSnapshot {
                status: None,
                latency: Some(Duration::from_millis(14)),
                metrics: MetricsSnapshot {
                    gas_used: Some(3),
                    ..Default::default()
                },
                notices: Vec::new(),
            },
        });
        let stats = collect_summary(&app);
        assert_eq!(
            (stats.online, stats.offline, stats.gas, stats.avg_latency_ms),
            (1, 1, 3, Some(10))
        );
        app.show_gas_trend = true;
        app.record_gas_snapshot();
        let mut terminal = Terminal::new(TestBackend::new(240, 38)).unwrap();
        terminal.draw(|frame| render_ui(frame, &app)).unwrap();
        let cells: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(cells.contains("0/0"));
        assert!(cells.contains("7ms"));
        assert!(cells.contains("INIT waiting for first sample"));
        assert!(cells.contains("Selected Peer - OK"));
        assert!(cells.contains("Gas Trend"));
        assert!(cells.contains("Alerts & Activity"));
        assert!(cells.contains("Festival Signal"));
    }
    #[test]
    fn peer_table_title_tracks_window_filter_and_search() {
        let mut app = AppState::new(
            vec![
                "http://peer-a".to_string(),
                "http://peer-b".to_string(),
                "http://peer-c".to_string(),
            ],
            Duration::from_millis(500),
            ascii::AsciiConfig::default(),
            false,
        );
        app.filter_issues_only = true;
        app.search_query = "beta".to_string();
        let title = peer_table_title(&app, 1, &(0..1));
        assert!(title.contains("Peer Mesh  rows 1-1/1"));
        assert!(title.contains("filter issues"));
        assert!(title.contains("search /beta"));
        app.search_query = "missing".to_string();
        let title = peer_table_title(&app, 0, &(0..0));
        assert!(title.contains("no matches"));
        assert!(title.contains("search /missing"));
    }
}
