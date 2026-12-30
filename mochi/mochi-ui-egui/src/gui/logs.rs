//! Validator and supervisor logs: a followed tail with level colors and a text filter.
//!
//! Following reads the shared workspace in the background. It never marks the desktop busy, so
//! a developer can read why a start is slow while that start is still running.

use super::{
    Desktop, Message, UiResult, View,
    widgets::{self, icon},
};
use eframe::egui::{self, Color32, FontId, RichText, Ui, text::LayoutJob};
use mochi_core::developer::{ManagedPhase, PreparedLocalnet};
use std::time::{Duration, Instant};

/// How often an open log is read again while its environment runs.
pub(super) const FOLLOW_INTERVAL: Duration = Duration::from_secs(2);
/// Bytes of the tail each read shows.
const TAIL_BYTES: usize = 64 * 1024;
/// Logs keep a dark page in both themes, like the terminal they come from.
const PAGE: Color32 = Color32::from_rgb(24, 20, 31);
const PLAIN: Color32 = Color32::from_rgb(222, 214, 230);
const QUIET: Color32 = Color32::from_rgb(150, 140, 162);
const WARNING: Color32 = Color32::from_rgb(244, 196, 108);
const FAILURE: Color32 = Color32::from_rgb(255, 138, 148);

/// Which log a read covers: the supervisor, or one validator by index.
type Source = Option<usize>;

/// How the Logs view reads and filters its tail.
pub(super) struct LogsView {
    /// Read the open log again while its environment runs.
    pub(super) follow: bool,
    /// Show only lines at warning level or above.
    pub(super) problems: bool,
    pub(super) filter: String,
    /// The log the latest read covers and when that read started; `None` reads at once.
    pub(super) read: Option<(Source, Instant)>,
    /// A background read is in flight; there is never more than one.
    pub(super) pending: bool,
    /// Why the latest background read failed.
    pub(super) error: Option<String>,
}

impl Default for LogsView {
    fn default() -> Self {
        Self {
            follow: true,
            problems: false,
            filter: String::new(),
            read: None,
            pending: false,
            error: None,
        }
    }
}

/// Severity of one log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Level {
    Quiet,
    Info,
    Warning,
    Error,
}

/// The level a line names among its first words, as the node's log formats write it. Free text
/// later in the line never sets a level.
fn named_level(line: &str) -> Option<Level> {
    line.split_whitespace().take(4).find_map(|word| {
        match word.trim_matches(|c: char| !c.is_ascii_alphabetic()) {
            "ERROR" => Some(Level::Error),
            "WARN" => Some(Level::Warning),
            "INFO" => Some(Level::Info),
            "DEBUG" | "TRACE" => Some(Level::Quiet),
            _ => None,
        }
    })
}

/// Every line with its level. A line without one continues the entry above it, so an error's
/// details stay with the error.
pub(super) fn leveled(text: &str) -> impl Iterator<Item = (Level, &str)> {
    let mut level = Level::Info;
    text.lines().map(move |line| {
        level = named_level(line).unwrap_or(level);
        (level, line)
    })
}

/// The lines a filter leaves, colored by level, with how many of the total they are.
fn page(text: &str, filter: &str, problems: bool, width: f32) -> (LayoutJob, usize, usize) {
    let filter = filter.trim().to_lowercase();
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let (mut shown, mut total) = (0, 0);
    for (level, line) in leveled(text) {
        total += 1;
        if (problems && level < Level::Warning)
            || !(filter.is_empty() || line.to_lowercase().contains(&filter))
        {
            continue;
        }
        shown += 1;
        let color = match level {
            Level::Quiet => QUIET,
            Level::Info => PLAIN,
            Level::Warning => WARNING,
            Level::Error => FAILURE,
        };
        let format = egui::TextFormat::simple(FontId::monospace(12.5), color);
        job.append(line, 0.0, format.clone());
        job.append("\n", 0.0, format);
    }
    (job, shown, total)
}

impl Desktop {
    /// Open the Logs view on one log.
    pub(super) fn show_logs(&mut self, source: Source) {
        self.choose_log(source);
        self.view = View::Logs;
    }

    /// Switch logs. The previous tail is withdrawn, so it never appears under another name.
    fn choose_log(&mut self, source: Source) {
        self.logs_source = source;
        self.logs.clear();
        self.logs_view.read = None;
        self.logs_view.error = None;
    }

    /// When the open log is due for a background read; `None` while nothing is scheduled.
    pub(super) fn logs_due(&self) -> Option<Duration> {
        let selected = self.selected.as_ref()?;
        if self.view != View::Logs || self.logs_view.pending || self.workspace.is_none() {
            return None;
        }
        match self.logs_view.read {
            Some((source, started)) if source == self.logs_source => {
                let running = self.starting.is_some()
                    || matches!(selected.phase, ManagedPhase::Ready | ManagedPhase::Starting);
                (self.logs_view.follow && running)
                    .then(|| FOLLOW_INTERVAL.saturating_sub(started.elapsed()))
            }
            _ => Some(Duration::ZERO),
        }
    }

    /// Read the open log in the background when it is due.
    pub(super) fn poll_logs(&mut self) {
        if self.logs_due() != Some(Duration::ZERO) {
            return;
        }
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), self.selected.as_ref())
        else {
            return;
        };
        let network = selected.network.clone();
        let source = self.logs_source;
        self.logs_view.pending = true;
        self.logs_view.read = Some((source, Instant::now()));
        self.sender.spawn(self.epoch, move || Message::LogTail {
            source,
            result: workspace
                .logs(&network, source, TAIL_BYTES)
                .map_err(|error| error.to_string()),
            prepared: network.prepared().clone(),
        });
    }

    /// Show a background read only for the log and generation still on screen.
    pub(super) fn record_log_tail(
        &mut self,
        prepared: &PreparedLocalnet,
        source: Source,
        result: UiResult<String>,
    ) {
        self.logs_view.pending = false;
        let shown = self
            .selected
            .as_ref()
            .map(|selected| selected.network.prepared());
        if source != self.logs_source
            || super::validate_retained_selection(shown, prepared).is_err()
        {
            return;
        }
        match result {
            Ok(logs) => {
                self.logs = logs;
                self.logs_view.error = None;
            }
            // The last tail stays: it may hold the reason the log can no longer be read.
            Err(error) => self.logs_view.error = Some(error),
        }
    }

    /// Read the newest part of the chosen log once, as the developer asked.
    pub(super) fn read_logs(&mut self) {
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), self.selected.as_ref())
        else {
            return;
        };
        let network = selected.network.clone();
        let source = self.logs_source;
        self.logs_view.read = Some((source, Instant::now()));
        self.logs_view.error = None;
        self.spawn("Reading logs", move || {
            Message::Logs(
                workspace
                    .logs(&network, source, TAIL_BYTES)
                    .map_err(|e| e.to_string()),
            )
        });
    }

    pub(super) fn logs(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        widgets::page_title(
            ui,
            "Logs",
            "The newest 64 KiB of a validator or supervisor log, read from the shared workspace.",
        );
        let Some(selected) = &self.selected else {
            self.network_prompt(
                ui,
                icon::LOGS,
                "The logs of an environment's supervisor and validators appear here.",
            );
            return;
        };
        let peers = selected.network.prepared().peers.len();
        let running = matches!(selected.phase, ManagedPhase::Ready | ManagedPhase::Starting)
            || self.starting.is_some();
        let mut read = false;
        ui.horizontal_wrapped(|ui| {
            let mut options = vec![(None, "Supervisor".to_owned())];
            options
                .extend((0..peers).map(|index| (Some(index), format!("Validator {}", index + 1))));
            let labels = options
                .iter()
                .map(|(source, label)| (*source, label.as_str()))
                .collect::<Vec<_>>();
            let mut source = self.logs_source;
            if widgets::segmented(ui, &mut source, &labels) {
                self.choose_log(source);
            }
            ui.add_enabled(
                running,
                egui::Checkbox::new(&mut self.logs_view.follow, "Follow"),
            )
            .on_hover_text("Read this log again every two seconds")
            .on_disabled_hover_text("A stopped environment writes no new lines");
            if !(running && self.logs_view.follow) {
                read = ui
                    .add_enabled(!self.busy, egui::Button::new("Read latest logs"))
                    .clicked();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.logs_view.filter)
                    .hint_text("Filter lines")
                    .desired_width(260.0),
            );
            ui.checkbox(&mut self.logs_view.problems, "Warnings and errors only");
        });
        if read {
            self.read_logs();
        }
        if let Some(error) = &self.logs_view.error {
            widgets::banner(ui, widgets::Tone::Warning, error, false);
        }
        ui.add_space(4.0);
        // The page fills what is left of the window, so only the log itself scrolls.
        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 76.0).max(220.0);
        egui::Frame::new()
            .fill(PAGE)
            .corner_radius(egui::CornerRadius::same(14))
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let (job, shown, total) = page(
                    &self.logs,
                    &self.logs_view.filter,
                    self.logs_view.problems,
                    ui.available_width() - 12.0,
                );
                ui.horizontal(|ui| {
                    let status = if total == 0 {
                        String::new()
                    } else if shown == total {
                        format!("{total} lines")
                    } else {
                        format!("{shown} of {total} lines")
                    };
                    ui.label(RichText::new(status).small().color(QUIET));
                    if !self.logs.is_empty() {
                        widgets::copy_button(ui, &self.logs, "logs");
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt(("mochi-log", self.logs_source))
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if shown > 0 {
                            ui.add(egui::Label::new(job).wrap().selectable(true));
                            return;
                        }
                        let text = if total > 0 {
                            "No line matches this filter."
                        } else if self.logs_view.error.is_some() {
                            "There is nothing to show yet."
                        } else if self.logs_view.pending || self.logs_view.read.is_none() {
                            "Reading the log…"
                        } else {
                            "This log is empty."
                        };
                        ui.label(RichText::new(text).monospace().color(palette.faint));
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{render_frame, text_position};

    const TAIL: &str = "\
2026-12-30T04:00:00Z  INFO iroha: started
2026-12-30T04:00:01Z  WARN torii: slow request
    retried once
2026-12-30T04:00:02Z ERROR kura: cannot append
    caused by: disk full
2026-12-30T04:00:03Z DEBUG core: the word ERROR in a message changes nothing";

    #[test]
    fn continuation_lines_keep_the_level_of_their_entry() {
        let levels = leveled(TAIL).map(|(level, _)| level).collect::<Vec<_>>();
        assert_eq!(
            levels,
            [
                Level::Info,
                Level::Warning,
                Level::Warning,
                Level::Error,
                Level::Error,
                Level::Quiet,
            ]
        );
        assert_eq!(named_level("[ERROR] kura"), Some(Level::Error));
        assert_eq!(named_level("an ordinary line about a warning"), None);
    }

    #[test]
    fn filters_count_what_they_leave() {
        let count = |filter: &str, problems| {
            let (job, shown, total) = page(TAIL, filter, problems, 400.0);
            assert_eq!(total, 6);
            assert_eq!(job.text.lines().count(), shown);
            shown
        };
        assert_eq!(count("", false), 6);
        assert_eq!(count("", true), 4);
        assert_eq!(count(" DISK full ", true), 1);
        assert_eq!(count("missing", false), 0);
    }

    #[test]
    fn logs_without_an_environment_offer_one_and_schedule_nothing() {
        let context = egui::Context::default();
        let mut desktop = Desktop::model("unused".into());
        desktop.view = View::Logs;
        assert_eq!(desktop.logs_due(), None);
        desktop.poll_logs();
        assert!(!desktop.logs_view.pending && !desktop.busy);
        let mut draw = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| desktop.logs(ui));
        };
        let _ = render_frame(&context, Vec::new(), &mut draw);
        let output = render_frame(&context, Vec::new(), &mut draw);
        assert!(text_position(&output, "Follow").is_none());
    }

    #[test]
    fn a_background_read_never_blocks_the_desktop_or_covers_another_log() {
        use crate::gui::{attachment_tests, inspect_workspace};
        let (_temporary, workspace, runtime) = attachment_tests::workspace();
        let network = attachment_tests::prepare_selected(&workspace, &runtime);
        let mut desktop = Desktop::model(workspace.project_path().into());
        desktop.replace_workspace(inspect_workspace(workspace).unwrap());
        desktop.error = Some("the developer's own message".into());
        desktop.show_logs(Some(0));
        assert_eq!(desktop.logs_due(), Some(Duration::ZERO));
        desktop.poll();
        assert!(desktop.logs_view.pending && !desktop.busy);
        let update = desktop
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        desktop.sender.send(update).unwrap();
        desktop.poll();
        // This validator never started, so its log does not exist. That is not a banner.
        assert!(!desktop.logs_view.pending && desktop.logs_view.error.is_some());
        assert_eq!(
            desktop.error.as_deref(),
            Some("the developer's own message")
        );
        // A stopped environment writes nothing new, so an idle window stays idle.
        assert_eq!(desktop.logs_due(), None);
        desktop.selected.as_mut().unwrap().phase = ManagedPhase::Ready;
        assert!(desktop.logs_due().is_some_and(|due| due <= FOLLOW_INTERVAL));
        desktop.logs_view.follow = false;
        assert_eq!(desktop.logs_due(), None);
        // A late read of the previous choice is dropped.
        desktop.show_logs(None);
        desktop.record_log_tail(network.prepared(), Some(0), Ok("validator 1".into()));
        assert!(desktop.logs.is_empty());
        desktop.record_log_tail(network.prepared(), None, Ok("supervisor".into()));
        assert_eq!(desktop.logs, "supervisor");
    }

    #[test]
    fn opening_another_log_withdraws_the_previous_tail() {
        let mut desktop = Desktop::model("unused".into());
        desktop.logs = TAIL.into();
        desktop.logs_view.error = Some("old".into());
        desktop.show_logs(Some(2));
        assert_eq!(desktop.view, View::Logs);
        assert_eq!(desktop.logs_source, Some(2));
        assert!(desktop.logs.is_empty() && desktop.logs_view.error.is_none());
    }
}
