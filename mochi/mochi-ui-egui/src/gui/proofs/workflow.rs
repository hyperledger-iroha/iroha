//! A local proof follows the exact input graph across Contracts and Proofs.
//! Deployment and ledger calls always use their own review and authenticated instance.

use super::{Filter, ProofOrigin, ProofsView, file_name, is_kotodama_source, widgets};
use crate::gui::{Desktop, View};
use eframe::egui::{self, Ui};
use iroha_data_model::smart_contract::manifest::EntryPointKind;
use mochi_core::proofs::{SampleContract, source_graph_matches};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SourceState {
    /// A catalog or report snapshot, with no claim about the current local graph.
    Snapshot,
    Matched,
    Changed,
    Unavailable,
}

impl SourceState {
    pub(super) fn check(path: &Path, fingerprint: &str) -> Self {
        match source_graph_matches(path, fingerprint) {
            Ok(true) => Self::Matched,
            Ok(false) => Self::Changed,
            Err(_) => Self::Unavailable,
        }
    }

    pub(super) fn warning(self) -> Option<&'static str> {
        match self {
            Self::Changed => Some("Source changed"),
            Self::Unavailable => Some("Source unavailable"),
            Self::Matched | Self::Snapshot => None,
        }
    }
}

/// Only the displayed result is compared. Slow reads neither block a frame nor start more reads.
pub(super) struct SourceWatch {
    revision: u64,
    checked: Instant,
    pending: Option<Receiver<SourceState>>,
}

impl ProofsView {
    /// Ignore observations for replaced reports even when a new run used the same path.
    pub(super) fn watch_source(&mut self, index: usize, ui: &Ui) {
        const INTERVAL: Duration = Duration::from_secs(2);
        let Some(volume) = self.shelf.get_mut(index) else {
            return;
        };
        let (ProofOrigin::Verified(path), Some(fingerprint)) =
            (&volume.proof.origin, &volume.proof.graph_fingerprint)
        else {
            return;
        };
        let revision = volume.revision;
        if let Some(watch) = &mut self.source_watch {
            if let Some(receiver) = &watch.pending {
                let state = match receiver.try_recv() {
                    Ok(state) => state,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => SourceState::Unavailable,
                };
                watch.pending = None;
                watch.checked = Instant::now();
                if watch.revision == revision {
                    volume.source_state = state;
                }
            }
            if watch.revision == revision && watch.checked.elapsed() < INTERVAL {
                ui.ctx()
                    .request_repaint_after(INTERVAL.saturating_sub(watch.checked.elapsed()));
                return;
            }
        }
        let (sender, receiver) = mpsc::channel();
        let context = ui.ctx().clone();
        let path = path.clone();
        let fingerprint = fingerprint.clone();
        let spawn = std::thread::Builder::new()
            .name("mochi-proof-source".into())
            .spawn(move || {
                let _ = sender.send(SourceState::check(&path, &fingerprint));
                context.request_repaint();
            });
        if spawn.is_err() {
            volume.source_state = SourceState::Unavailable;
        }
        self.source_watch = Some(SourceWatch {
            revision,
            checked: Instant::now(),
            pending: spawn.ok().map(|_| receiver),
        });
        ui.ctx().request_repaint_after(INTERVAL);
    }

    pub(super) fn verified_index(&self, path: &Path) -> Option<usize> {
        self.shelf.iter().position(|volume| {
            matches!(&volume.proof.origin, ProofOrigin::Verified(source) if source == path)
        })
    }

    /// Keep the original snapshot available, even after the source on disk changes.
    pub(super) fn source_actions(&mut self, ui: &mut Ui) -> Option<std::path::PathBuf> {
        let volume = self.current()?;
        let mut prove = None;
        if let Some(reason) = volume.source_state.warning() {
            let message = format!(
                "{reason}. This result belongs to an earlier source. Prove the current .ko before relying on it."
            );
            widgets::banner(ui, widgets::Tone::Warning, &message, false);
        }
        let path = match &volume.proof.origin {
            ProofOrigin::Verified(path) => path.clone(),
            ProofOrigin::File(_) => {
                widgets::hint(
                    ui,
                    "Report from a file. Mochi has not re-checked these results.",
                );
                return None;
            }
            ProofOrigin::Bundled => {
                widgets::hint(
                    ui,
                    "These theorems describe Lean models of instructions. Select a petal to read its statement and reviewed Rust references.",
                );
                return None;
            }
        };
        let open = volume.report().totals.open();
        let proved = volume.seal_blocker().is_none() && self.run.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.strong(file_name(&path)).on_hover_text(path.display().to_string());
            if ui.add_enabled(self.run.is_none(), egui::Button::new("Prove again")).clicked() {
                prove = Some(path.clone());
            }
            if ui.button("Open in Contracts").on_hover_text("Fill the path for review. Nothing is submitted.").clicked() {
                self.use_source = Some(path.clone());
            }
            if open > 0 && ui.button("Inspect first issue").clicked() {
                self.filter = Filter::default();
                self.selected = self.reading_start();
                self.follow = true;
                self.reveal = true;
            }
            if proved {
                widgets::hint(ui, "The checked source met its stated conditions. Deployment has a separate review.");
            }
        });
        prove
    }

    pub(in crate::gui) fn take_source(&mut self) -> Option<std::path::PathBuf> {
        self.use_source.take()
    }
}

impl Desktop {
    /// Return to the same staged copy throughout the session, including any user edits.
    pub(in crate::gui) fn open_sample_contract(&mut self) {
        let path = match self.proofs.sample.as_ref() {
            Some(sample) => sample.path(),
            None => match SampleContract::create() {
                Ok(sample) => {
                    let path = sample.path();
                    self.proofs.sample = Some(sample);
                    path
                }
                Err(error) => {
                    self.error = Some(format!("Could not create the MochiShop example. {error}"));
                    return;
                }
            },
        };
        let Some(text) = path.to_str() else {
            self.error = Some("The temporary sample path cannot be shown as Unicode.".into());
            return;
        };
        self.stage_contract(text);
        self.reset_contract_options();
        self.locked = false;
        self.submit_proof(&path);
    }

    pub(in crate::gui) fn contract_proof_controls(&mut self, ui: &mut Ui) {
        let input = Path::new(&self.contract_path);
        if !is_kotodama_source(input) {
            if self.contract_path.is_empty()
                && ui
                    .add_enabled(!self.busy, egui::Button::new("Try MochiShop"))
                    .clicked()
            {
                self.open_sample_contract();
            }
            return;
        }
        let path = self.resolve_proof_path(input);
        let sample = self
            .proofs
            .sample
            .as_ref()
            .is_some_and(|sample| sample.path() == path);
        let index = self.proofs.verified_index(&path);
        if let Some(index) = index {
            self.proofs.watch_source(index, ui);
        }
        if sample {
            widgets::hint(
                ui,
                "MochiShop is a temporary example. It stores a cup count and quotes ten units per cup. Inspect the proof, then prepare deployment and review the fee.",
            );
        }
        let mut prove = false;
        ui.horizontal_wrapped(|ui| {
            let label = if index.is_some() {
                "Prove again"
            } else {
                "Prove"
            };
            prove = ui
                .add_enabled(self.proofs.run.is_none(), egui::Button::new(label))
                .on_hover_text("Check this source locally without signing or deploying anything.")
                .clicked();
            if let Some(run) = &self.proofs.run {
                ui.spinner();
                ui.label(format!("Proving {}", run.name));
            } else if let Some((_, issue)) = self
                .proofs
                .failed_source
                .as_ref()
                .filter(|(source, _)| source == &path)
            {
                widgets::banner(ui, widgets::Tone::Error, issue, false);
            } else if let Some(index) = index {
                let volume = &self.proofs.shelf[index];
                let totals = volume.report().totals;
                let palette = widgets::palette(ui);
                let (message, color) = if let Some(warning) = volume.source_state.warning() {
                    (format!("{warning}. Run the proof again."), palette.aka)
                } else if let Some(reason) = volume.seal_blocker() {
                    (
                        format!(
                            "Last run · {} of {} proved · {reason}",
                            totals.proved,
                            totals.all()
                        ),
                        palette.kinako,
                    )
                } else {
                    (
                        format!(
                            "Last run · {} of {} source obligations proved",
                            totals.proved,
                            totals.all()
                        ),
                        palette.matcha,
                    )
                };
                ui.colored_label(color, message);
                if ui.button("Open proof garden").clicked() {
                    self.proofs.current = index;
                    self.proofs.filter = Filter::default();
                    self.proofs.selected = self.proofs.reading_start();
                    self.proofs.follow = true;
                    self.view = View::Proofs;
                }
            } else {
                widgets::hint(ui, "Check the source locally before preparing deployment.");
            }
        });
        if prove {
            let path = self.contract_path.clone();
            self.submit_proof(Path::new(&path));
        }
    }

    /// Only offer these examples for a matching verified interface. Selecting never submits.
    pub(in crate::gui) fn sample_call_controls(&mut self, ui: &mut Ui) {
        let Some(instance) = &self.call.instance else {
            return;
        };
        if instance.name != "MochiShop" || instance.alias != self.call.alias
            || !instance.entrypoints.iter().any(|entry| {
                entry.name == "hajimari"
                    && entry.kind == EntryPointKind::Hajimari
                    && matches!(entry.params.as_slice(), [param] if param.name == "cups" && param.type_name == "int")
            })
            || !instance.entrypoints.iter().any(|entry| {
                entry.name == "quote"
                    && entry.kind == EntryPointKind::View
                    && entry.params.is_empty()
                    && entry.return_type.as_deref() == Some("int")
            })
        {
            return;
        }
        widgets::hint(
            ui,
            "Load the order, choose Review call, then Sign and submit call once. After it applies, load the quote and choose Run view. Three cups should return 30.",
        );
        ui.horizontal_wrapped(|ui| {
            let selected = if ui.button("1. Load order for 3 cups").clicked() {
                Some(("hajimari", r#"{"cups":"3"}"#))
            } else if ui.button("2. Load quote").clicked() {
                Some(("quote", "{}"))
            } else {
                None
            };
            if let Some((entry, args)) = selected
                && !self.select_call(entry, args)
            {
                self.error = Some(
                    "The example arguments do not match this interface. Refresh the contract."
                        .to_owned(),
                );
            }
        });
    }
}
