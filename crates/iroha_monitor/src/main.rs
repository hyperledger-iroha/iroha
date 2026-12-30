//! Terminal and headless peer monitor. Live mode consumes Torii observations.
//! The same renderer drives the simulated cluster and deterministic snapshots.
mod analysis;
mod consensus;
mod operator;
mod overview;
mod views;
use overview::{fee_amount, format_headless_line, render_gas_trend, render_ui};
mod ascii;
mod etenraku;
mod fetch;
mod neon;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", feature = "linux-builtin-synth")
))]
mod synth;
mod theme;
use crate::{
    fetch::{NoticeLevel, PeerFetcher, PeerUpdate, spawn_stub_cluster},
    theme::{MusicStatus, ThemeOptions},
};
use axum::http::Uri;
use clap::{Parser, ValueEnum};
use eyre::{Result, eyre};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders},
};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal as _, Write},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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
    about = "Inspect Torii peers with --attach, or run the simulated demo by default",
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
    #[arg(long = "spawn-lite", conflicts_with_all = ["attach","committee_size","network_id","operator_private_key_file"])]
    spawn_lite: bool,
    /// Number of peers to spawn in stub mode
    #[arg(
        short = 'n',
        long = "peers",
        default_value_t = 4,
        conflicts_with_all = ["attach","committee_size","network_id","operator_private_key_file"]
    )]
    peers: usize,
    /// Expected number of validators for comparing observed round signers
    #[arg(long, requires = "attach", value_parser = consensus::committee_size)]
    committee_size: Option<usize>,
    /// Exact genesis network ID for operator reads, in checked hash form
    #[arg(long, requires_all = ["attach", "operator_private_key_file"])]
    network_id: Option<iroha_data_model::NetworkId>,
    /// Private operator key file for signed Sumeragi observations
    #[arg(long, requires_all = ["attach", "network_id"], value_name = "PATH")]
    operator_private_key_file: Option<std::path::PathBuf>,
    /// Show the festival animation before the dashboard
    #[arg(long, conflicts_with = "demo_snapshot")]
    intro: bool,
    /// Play Etenraku in the background (interactive default, press m to toggle)
    #[arg(long, conflicts_with_all = ["demo_snapshot", "no_audio", "midi_player"])]
    bgm: bool,
    /// Print a deterministic demo frame and exit
    #[arg(long, value_enum, requires = "spawn_lite", conflicts_with = "attach")]
    demo_snapshot: Option<Page>,
    /// Demo snapshot width
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u16).range(1..=500), requires = "demo_snapshot")]
    cols: u16,
    /// Demo snapshot height
    #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u16).range(1..=200), requires = "demo_snapshot")]
    rows: u16,
    /// Start with music off (press m to turn it on)
    #[arg(long = "no-audio", default_value_t = false)]
    no_audio: bool,
    /// Override the live ensemble with an external MIDI player
    #[arg(long = "midi-player", requires = "intro", conflicts_with = "no_audio")]
    midi_player: Option<String>,
    /// MIDI file path to feed to --midi-player (defaults to built-in demo)
    #[arg(long = "midi-file", requires = "midi_player")]
    midi_file: Option<String>,
    /// Plot the selected peer’s last-block gas readings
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
impl Args {
    fn theme_options(&self) -> ThemeOptions {
        ThemeOptions {
            animate: self.intro,
            audio: !self.no_audio,
            midi_player: self.midi_player.clone(),
            midi_file: self.midi_file.clone(),
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let interactive = interactive_terminal(io::stdin().is_terminal(), io::stdout().is_terminal());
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
    if let Some(page) = args.demo_snapshot {
        return overview::demo_snapshot(&args, endpoints, ascii_config, page);
    }
    let monitor_result = run_monitor(&args, endpoints, ascii_config, interactive).await;
    drop(stub_cluster);
    monitor_result
}
fn normalize_endpoints(raws: &[String]) -> Result<Vec<String>> {
    let mut normalized = Vec::with_capacity(raws.len());
    let mut seen = std::collections::BTreeSet::new();
    for raw in raws {
        let endpoint = normalize_endpoint(raw)?;
        // Use the HTTP client's host and default-port normalization so one
        // endpoint cannot inflate the fleet counts or repeat outage alerts.
        if !seen.insert(reqwest::Url::parse(&endpoint)?) {
            return Err(eyre!("duplicate Torii endpoint `{endpoint}`"));
        }
        normalized.push(endpoint);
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
    if uri
        .authority()
        .is_some_and(|authority| authority.as_str().contains('@'))
        || uri.query().is_some()
        || candidate.contains('#')
    {
        return Err(eyre!(
            "provide a Torii base URL without credentials, a query or a fragment"
        ));
    }
    Ok(candidate.trim_end_matches('/').to_owned())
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
    /// Every other panel row, like the gaps on a tube display.
    scan_line: Color,
    /// Plain borders fade from this color to `border_end` across the screen.
    border: Color,
    border_end: Color,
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
    background: Color::Rgb(7, 4, 18),
    panel: Color::Rgb(14, 9, 32),
    panel_alt: Color::Rgb(27, 15, 56),
    scan_line: Color::Rgb(9, 5, 23),
    border: Color::Rgb(0, 168, 214),
    border_end: Color::Rgb(206, 44, 168),
    text: Color::Rgb(216, 236, 255),
    muted: Color::Rgb(150, 136, 204),
    title: Color::Rgb(255, 255, 255),
    accent: Color::Rgb(0, 240, 255),
    accent_alt: Color::Rgb(255, 72, 196),
    healthy: Color::Rgb(57, 255, 136),
    warning: Color::Rgb(255, 212, 64),
    danger: Color::Rgb(255, 82, 92),
    pending: Color::Rgb(156, 144, 206),
    selected_bg: Color::Rgb(0, 240, 255),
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
    let mut app = AppState::new(endpoints, refresh, ascii_config, args.show_gas_trend);
    if !app.demo {
        app.committee_size = args.committee_size;
    }
    let operator = args
        .network_id
        .zip(args.operator_private_key_file.as_deref())
        .map(|(network, path)| operator::Operator::load(network, path))
        .transpose()?;
    let fetcher = app.fetcher(operator)?;
    let headless = |app, fetcher| {
        let limit = headless_limit_from_args(args);
        if let Some(limit) = limit {
            eprintln!(
                "iroha_monitor: automatic exit after {limit} headless frame(s); pass --headless-max-frames 0 to keep running"
            );
        }
        run_monitor_headless(app, fetcher, limit)
    };
    if !interactive {
        eprintln!(
            "iroha_monitor: stdin or stdout is redirected, falling back to headless output. Press Ctrl+C to exit."
        );
        return headless(app, fetcher).await;
    }
    if let Err(err) = crossterm::terminal::enable_raw_mode() {
        if should_fallback_to_headless(&err) {
            eprintln!(
                "iroha_monitor: terminal raw mode unavailable ({err}); falling back to headless output. Press Ctrl+C to exit."
            );
            return headless(app, fetcher).await;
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
            return headless(app, fetcher).await;
        }
        return Err(err.into());
    }
    // Restore the terminal even if a cursor query fails during initialization.
    let _guard = TerminalGuard;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    // Only open an audio device once all headless fallback paths are behind us.
    run_monitor_loop(app, fetcher, &mut terminal, args.theme_options()).await
}
struct TerminalGuard;
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(
            io::stdout(),
            crossterm::terminal::LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}

async fn run_monitor_headless(
    mut app: AppState,
    mut fetcher: PeerFetcher,
    mut max_frames: Option<usize>,
) -> Result<()> {
    // Keep one listener alive while writing frames and processing peer updates.
    // Recreating it in select! can lose Ctrl+C between iterations.
    let shutdown = signal::ctrl_c();
    tokio::pin!(shutdown);
    // Count observations, not placeholder startup frames. Slow peers have a bounded wait.
    let initial = time::sleep(fetch::STATUS_HTTP_TIMEOUT + Duration::from_millis(250));
    tokio::pin!(initial);
    while app.peers.iter().any(|slot| slot.latest.is_none()) {
        tokio::select! {
            update = fetcher.recv() => {
                let Some(update) = update else { break };
                app.update_peer(update);
            }
            _ = &mut initial => break,
            _ = &mut shutdown => return Ok(()),
        }
    }
    let mut ticker = time::interval(app.refresh);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            update = fetcher.recv() => {
                let Some(update) = update else { break };
                app.update_peer(update);
            }
            _ = ticker.tick() => {
                app.advance_animation();
                write_headless_frame(&mut app, io::stdout().lock())?;
                if !consume_headless_frame(&mut max_frames) { break; }
            }
            _ = &mut shutdown => break,
        }
    }
    Ok(())
}

fn write_headless_frame(app: &mut AppState, mut output: impl Write) -> io::Result<()> {
    writeln!(output, "{}", format_headless_line(app))?;
    // Only the headless loop consumes the log. Keep all events pending until
    // their frame has been written, including peers returning in the same tick.
    app.events.clear();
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
async fn run_monitor_loop(
    mut app: AppState,
    mut fetcher: PeerFetcher,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    theme: ThemeOptions,
) -> Result<()> {
    let mut playback = theme.play().await?;
    terminal.clear()?;
    let mut ticker = time::interval(app.refresh);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (tx_input, mut rx_input) = mpsc::channel::<InputEvent>(16);
    spawn_input_listener(tx_input);
    loop {
        match next_frame(&mut app, &mut fetcher, &mut rx_input, &mut ticker).await {
            FrameAction::Quit => break,
            FrameAction::ToggleMusic => playback.toggle(&theme).await,
            FrameAction::Resize => terminal.clear()?,
            FrameAction::Draw => {}
        }
        app.music = playback.status();
        terminal.draw(|frame| render_ui(frame, &app))?;
    }
    playback.stop().await;
    Ok(())
}

enum FrameAction {
    Draw,
    Resize,
    ToggleMusic,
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
                    InputEvent::Key(code, modifiers) => app.handle_key(code, modifiers),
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Page {
    Overview,
    Consensus,
    Pipeline,
    DataSpaces,
}
impl Page {
    const ALL: [Self; 4] = [
        Self::Overview,
        Self::Consensus,
        Self::Pipeline,
        Self::DataSpaces,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Consensus => "Consensus",
            Self::Pipeline => "Pipeline",
            Self::DataSpaces => "Data spaces",
        }
    }
}

struct AppState {
    refresh: Duration,
    music: MusicStatus,
    ascii: ascii::AsciiAnimator,
    peers: Vec<PeerSlot>,
    focus: Option<usize>,
    events: VecDeque<EventEntry>,
    show_gas_trend: bool,
    sort: PeerSort,
    filter_issues_only: bool,
    search_query: String,
    search_editing: bool,
    page: Page,
    scroll: usize,
    scroll_limit: std::cell::Cell<usize>,
    demo: bool,
    committee_size: Option<usize>,
    now: Instant,
    started: Instant,
    start_utc: Duration,
}
impl AppState {
    fn new(
        endpoints: Vec<String>,
        refresh: Duration,
        ascii_config: ascii::AsciiConfig,
        show_gas_trend: bool,
    ) -> Self {
        let demo = endpoints
            .first()
            .is_some_and(|url| url.starts_with("stub://"));
        let peers: Vec<_> = endpoints
            .into_iter()
            .enumerate()
            .map(|(i, endpoint)| PeerSlot::new(i, endpoint))
            .collect();
        let now = Instant::now();
        let start_utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            refresh,
            music: MusicStatus::Off,
            ascii: ascii::AsciiAnimator::with_config(ascii_config),
            focus: (!peers.is_empty()).then_some(0),
            committee_size: (demo
                && iroha_model_base::topology::is_valid_committee_size(peers.len()))
            .then_some(peers.len()),
            peers,
            events: VecDeque::new(),
            show_gas_trend,
            sort: PeerSort::Health,
            filter_issues_only: false,
            search_query: String::new(),
            search_editing: false,
            page: Page::Overview,
            scroll: 0,
            scroll_limit: std::cell::Cell::new(0),
            demo,
            now,
            started: now,
            start_utc,
        }
    }
    fn fetcher(&self, operator: Option<operator::Operator>) -> Result<PeerFetcher> {
        if self.peers.is_empty() {
            return Err(eyre!("no endpoints configured"));
        }
        PeerFetcher::new(
            self.peers.iter().map(|p| p.endpoint.clone()).collect(),
            self.refresh,
            operator,
        )
    }
    fn utc(&self) -> u64 {
        // A subsecond poll can cross a UTC second boundary. Round only the sum.
        self.start_utc
            .saturating_add(self.now.saturating_duration_since(self.started))
            .as_secs()
    }
    fn fresh_rounds(&self) -> impl Iterator<Item = &consensus::Round> {
        self.peers
            .iter()
            .filter(|p| p.history.fresh_height(self.now, self.refresh).is_some())
            .filter_map(PeerSlot::round)
    }
    fn mixed_instances(&self) -> bool {
        let mut rounds = self.fresh_rounds();
        rounds
            .next()
            .is_some_and(|first| rounds.any(|other| other.instance != first.instance))
    }
    fn tip(&self) -> Option<u64> {
        if self.mixed_instances() {
            return None;
        }
        self.peers
            .iter()
            .filter_map(|slot| slot.history.fresh_height(self.now, self.refresh))
            .max()
    }
    fn highest_round(&self) -> Option<(&consensus::Round, consensus::SignerReport)> {
        if self.mixed_instances() {
            return None;
        }
        let reference = self
            .fresh_rounds()
            .max_by_key(|r| (r.height, r.view, r.leader.is_some()))?;
        Some((
            reference,
            consensus::quorum(reference, self.fresh_rounds(), self.committee_size),
        ))
    }
    fn lane_rounds(&self) -> consensus::LaneRounds<'_> {
        let mut rounds = consensus::LaneRounds::default();
        if !self.mixed_instances() {
            for peer in &self.peers {
                if peer.history.fresh_height(self.now, self.refresh).is_some()
                    && let Some(snapshot) = &peer.latest
                {
                    for lane in snapshot.details.lanes() {
                        rounds.record(lane);
                    }
                }
            }
        }
        rounds
    }
    fn advance_animation(&mut self) {
        self.now = Instant::now();
        self.ascii.advance();
        self.refresh_health();
    }
    fn update_peer(&mut self, update: PeerUpdate) {
        self.record(update, Instant::now());
    }
    fn record(&mut self, update: PeerUpdate, now: Instant) {
        self.now = now;
        let utc = self.utc();
        let Some(slot) = self.peers.get_mut(update.index) else {
            return;
        };
        slot.update(
            update.snapshot,
            now,
            utc,
            &mut self.events,
            self.show_gas_trend,
        );
        self.refresh_health();
    }
    fn refresh_health(&mut self) {
        let tip = self.tip();
        let utc = self.utc();
        for slot in &mut self.peers {
            slot.assessment = slot.assess(self.now, self.refresh, tip);
            slot.transition(self.now, utc, &mut self.events);
        }
        self.normalize_focus();
    }
    fn scroll_start(&self, count: usize, height: usize) -> usize {
        let step = height.clamp(1, 5);
        let max = count.saturating_sub(height);
        self.scroll_limit.set(max.div_ceil(step) * 5);
        (self.scroll / 5 * step).min(max)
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
        self.scroll = 0;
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
        if self.filter_issues_only && slot.health == PeerHealth::Healthy {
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
        matches(&slot.endpoint) || matches(slot.display_name())
    }
    fn compare_peers(&self, left: usize, right: usize) -> std::cmp::Ordering {
        let (left, right) = (&self.peers[left], &self.peers[right]);
        let by_health = || right.health.cmp(&left.health);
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
    ) -> FrameAction {
        use crossterm::event::{KeyCode, KeyModifiers};
        if modifiers.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c')) {
            return FrameAction::Quit;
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
            return FrameAction::Draw;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return FrameAction::Quit,
            KeyCode::Char('m') if modifiers.is_empty() => return FrameAction::ToggleMusic,
            KeyCode::Char('n') | KeyCode::Right | KeyCode::Down => self.move_focus(FocusStep::Next),
            KeyCode::Char('p') | KeyCode::Left | KeyCode::Up => {
                self.move_focus(FocusStep::Previous)
            }
            KeyCode::Char(ch @ '1'..='4') => {
                self.page = Page::ALL[ch as usize - '1' as usize];
                self.scroll = 0;
            }
            KeyCode::Tab => {
                self.page = Page::ALL[(self.page as usize + 1) % Page::ALL.len()];
                self.scroll = 0;
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(5).min(self.scroll_limit.get())
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.min(self.scroll_limit.get()).saturating_sub(5)
            }
            KeyCode::Home => self.scroll = 0,
            KeyCode::Char('s') => self.cycle_sort(),
            KeyCode::Char('f') => self.toggle_issue_filter(),
            KeyCode::Char('/') => self.begin_search(),
            KeyCode::Char('x') => self.clear_search(),
            _ => {}
        }
        FrameAction::Draw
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
            self.scroll = 0;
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
            Self::Critical => "CRIT",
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
mod peer;
use peer::{EventEntry, PeerHealth, PeerSlot};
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
                    Ok(Event::Key(key)) if key.kind != event::KeyEventKind::Release => {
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
fn panel_style(foreground: Color) -> Style {
    Style::default().fg(foreground).bg(MONITOR_THEME.panel)
}
fn panel_block(title: impl Into<String>, border: Color) -> Block<'static> {
    let line = Style::default().fg(border);
    let title = Span::styled(
        title.into(),
        Style::default()
            .fg(MONITOR_THEME.title)
            .add_modifier(Modifier::BOLD),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(line)
        .style(panel_style(MONITOR_THEME.text));
    if title.content.is_empty() {
        return block;
    }
    // Plug the title into the frame. Callers fitting a title leave two columns.
    block.title(Line::from(vec![
        Span::styled("╡", line),
        title,
        Span::styled("╞", line),
    ]))
}
fn event_color(severity: EventSeverity) -> Color {
    match severity {
        EventSeverity::Info => MONITOR_THEME.accent,
        EventSeverity::Recovery => MONITOR_THEME.healthy,
        EventSeverity::Warning => MONITOR_THEME.warning,
        EventSeverity::Critical => MONITOR_THEME.danger,
    }
}
#[cfg(test)]
mod tests;
