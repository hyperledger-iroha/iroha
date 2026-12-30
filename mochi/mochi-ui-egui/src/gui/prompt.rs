//! What a view shows while it has no running environment: why, and the control that fixes it.

use super::{
    Desktop, LocalnetDialog,
    widgets::{self, icon},
};
use eframe::egui::{self, RichText, Ui, Vec2};
use mochi_core::developer::ManagedPhase;

/// Existing environments offered beside Quickstart; the environment menu lists the rest.
const OFFERED: usize = 4;

/// What the prompt's buttons ask for.
enum Choice {
    Quickstart,
    Name,
    Open(String),
    Start,
}

impl Desktop {
    /// Whether the pending start is bringing up the selected environment. Its last observed
    /// status stays authoritative until the start reports.
    pub(super) fn starting_selected(&self) -> bool {
        self.selected.as_ref().is_some_and(|selected| {
            self.starting.as_ref() == Some(&selected.network.prepared().context.name)
        })
    }

    /// The selected environment's phase as shown: a start in progress reads as Starting even
    /// before the first observation of its validators.
    pub(super) fn shown_phase(&self) -> Option<ManagedPhase> {
        Some(match self.selected.as_ref()?.phase {
            ManagedPhase::Stopped | ManagedPhase::Failed if self.starting_selected() => {
                ManagedPhase::Starting
            }
            phase => phase,
        })
    }

    /// Why an action that needs a running environment is unavailable now.
    pub(super) fn blocked(&self) -> Option<&'static str> {
        if let Some(reason) = self.blocked_locally() {
            Some(reason)
        } else if self.selected.is_none() {
            Some("Start or select an environment first")
        } else if !self.ready() {
            Some("Start this environment first")
        } else {
            None
        }
    }

    /// Why an action that only needs the workspace is unavailable now.
    pub(super) fn blocked_locally(&self) -> Option<&'static str> {
        if self.workspace.is_none() {
            Some("Open a workspace first")
        } else if self.busy {
            Some("Wait for the current task to finish")
        } else {
            None
        }
    }

    /// The running start, in words: which environment, for how long and when Mochi gives up.
    pub(super) fn startup_status(&self, ui: &mut Ui, name: &str) {
        let palette = widgets::palette(ui);
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().color(palette.sakura));
            ui.label(
                RichText::new(format!(
                    "Starting {name} · {}",
                    widgets::elapsed(self.busy_since.elapsed())
                ))
                .strong()
                .color(palette.text),
            );
        });
        widgets::hint(
            ui,
            &format!(
                "Four validators check their genesis and connect. Mochi waits up to {} for them.",
                widgets::elapsed(self.localnet_startup_timeout)
            ),
        );
    }

    /// Fill a view that needs a running environment. `purpose` says what will appear here.
    pub(super) fn network_prompt(&mut self, ui: &mut Ui, glyph: &str, purpose: &str) {
        let palette = widgets::palette(ui);
        let current = self.selected.as_ref().map(|selected| {
            (
                selected.network.prepared().context.name.clone(),
                selected.phase,
            )
        });
        let mut choice = None;
        widgets::card(ui, |ui| {
            if let Some(name) = &self.starting {
                self.startup_status(ui, name);
                return;
            }
            let title = match &current {
                _ if self.workspace.is_none() && self.busy => "Opening your workspace…".to_owned(),
                _ if self.workspace.is_none() => "No workspace is open".to_owned(),
                None => "No environment selected".to_owned(),
                Some((name, ManagedPhase::Starting)) => format!("{name} is starting"),
                Some((name, ManagedPhase::Failed)) => format!("{name} did not start"),
                Some((name, _)) => format!("{name} is stopped"),
            };
            widgets::empty_state(ui, glyph, &title, purpose);
            if self.workspace.is_none() {
                return;
            }
            let available = !self.busy;
            ui.vertical_centered(|ui| {
                match &current {
                    Some((_, ManagedPhase::Starting)) => {
                        ui.add(egui::Spinner::new().color(palette.sakura));
                    }
                    Some((name, _)) => {
                        if ui
                            .add_enabled(
                                available,
                                widgets::primary_button(
                                    palette,
                                    &format!("{}  Start {name}", icon::START),
                                )
                                .min_size(Vec2::new(170.0, 36.0)),
                            )
                            .clicked()
                        {
                            choice = Some(Choice::Start);
                        }
                    }
                    None => {
                        if ui
                            .add_enabled(
                                available,
                                widgets::primary_button(
                                    palette,
                                    &format!("{}  Quickstart a localnet", icon::QUICKSTART),
                                )
                                .min_size(Vec2::new(200.0, 36.0)),
                            )
                            .clicked()
                        {
                            choice = Some(Choice::Quickstart);
                        }
                        ui.add_space(4.0);
                        if self.names.is_empty() {
                            if ui
                                .add_enabled(available, egui::Button::new("New localnet…"))
                                .clicked()
                            {
                                choice = Some(Choice::Name);
                            }
                        } else {
                            widgets::hint(ui, "or open one you already have");
                            for name in self.names.iter().take(OFFERED) {
                                if ui
                                    .add_enabled(
                                        available,
                                        egui::Button::new(format!("{}  {name}", icon::FOLDER)),
                                    )
                                    .on_hover_text("Opening an environment does not start it")
                                    .clicked()
                                {
                                    choice = Some(Choice::Open(name.clone()));
                                }
                            }
                        }
                    }
                }
                ui.add_space(12.0);
            });
        });
        match choice {
            Some(Choice::Quickstart) => self.quickstart(),
            Some(Choice::Name) => self.localnet_dialog = Some(LocalnetDialog::new(&self.names)),
            Some(Choice::Open(name)) => self.select(name),
            Some(Choice::Start) => self.lifecycle(true),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::{render_frame, text_position};

    fn shows(desktop: &mut Desktop, texts: &[&str]) {
        let context = egui::Context::default();
        let mut draw = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                desktop.network_prompt(ui, icon::BLOCKS, "Blocks stream here.");
            });
        };
        let _ = render_frame(&context, Vec::new(), &mut draw);
        let output = render_frame(&context, Vec::new(), &mut draw);
        for text in texts {
            assert!(text_position(&output, text).is_some(), "{text}");
        }
    }

    #[test]
    fn a_prompt_names_what_is_missing() {
        let mut desktop = Desktop::model("unused".into());
        shows(
            &mut desktop,
            &["No workspace is open", "Blocks stream here."],
        );
        assert_eq!(desktop.blocked(), Some("Open a workspace first"));
        desktop.busy = true;
        shows(&mut desktop, &["Opening your workspace…"]);
        assert_eq!(desktop.blocked_locally(), Some("Open a workspace first"));
        desktop.starting = Some("demo".into());
        shows(&mut desktop, &["Starting demo · 0 s"]);
    }

    #[test]
    fn a_stopped_environment_offers_start_and_an_unselected_one_can_be_opened() {
        use crate::gui::{View, attachment_tests, inspect_workspace};
        let (_temporary, workspace, runtime) = attachment_tests::workspace();
        let _network = attachment_tests::prepare_selected(&workspace, &runtime);
        let mut desktop = Desktop::model(workspace.project_path().into());
        desktop.replace_workspace(inspect_workspace(workspace).unwrap());
        let start = format!("{}  Start original", icon::START);
        shows(&mut desktop, &["original is stopped", &start]);
        assert_eq!(desktop.blocked(), Some("Start this environment first"));
        assert_eq!(desktop.shown_phase(), Some(ManagedPhase::Stopped));
        desktop.starting = Some("another".into());
        assert_eq!(desktop.shown_phase(), Some(ManagedPhase::Stopped));
        desktop.starting = Some("original".into());
        assert_eq!(desktop.shown_phase(), Some(ManagedPhase::Starting));
        desktop.starting = None;
        // Opening State while stopped offers Start instead of failing a query.
        desktop.view = View::State;
        let output = render_frame(&egui::Context::default(), Vec::new(), &mut |ui| {
            egui::CentralPanel::default().show(ui, |ui| desktop.state(ui));
        });
        assert!(text_position(&output, &start).is_some());
        assert!(!desktop.busy && desktop.state_read.is_none());
        // Transactions has nothing to keep, so it offers the same.
        let output = render_frame(&egui::Context::default(), Vec::new(), &mut |ui| {
            egui::CentralPanel::default().show(ui, |ui| desktop.transactions(ui));
        });
        assert!(text_position(&output, &start).is_some());
        desktop.clear_network();
        assert_eq!(desktop.shown_phase(), None);
        let open = format!("{}  original", icon::FOLDER);
        shows(&mut desktop, &["No environment selected", &open]);
        assert_eq!(
            desktop.blocked(),
            Some("Start or select an environment first")
        );
    }
}
