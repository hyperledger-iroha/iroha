//! Proofs: the formal-proving view over contract verification and the instruction catalog.
//!
//! Every obligation or theorem is one petal of a garden. The iroha's first kana number the work:
//! い write it, ろ pledge it, は prove it, に seal it. The view presents reports
//! (`iroha.proof_report.v1`) and starts verification; it never decides what is proved.

mod brush;
mod deed;
mod garden;
mod hero;
#[cfg(test)]
pub(crate) mod samples;
mod source;
mod stages;
#[cfg(test)]
mod tests;
mod words;
mod workflow;

use workflow::{SourceState, SourceWatch};

use super::{brand::Brand, widgets};
use eframe::egui::{self, Align, Layout as Flow, Margin, Mesh, RichText, Ui, Vec2};
use garden::Layout;
use mochi_core::proofs::{
    LoadedProof, Obligation, PROOF_REPORT_SUFFIX, ProofOrigin, ProofReport, ProofRunError,
    ProofRunner, ProofStatus, ProofTotals, ProofUnit, SubjectKind, is_kotodama_source,
    is_proof_report,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    task::Waker,
    time::Instant,
};

/// Reports kept open beside the bundled catalog.
const SHELF: usize = 6;
/// Below this width the panels stack.
const WIDE: f32 = 760.0;
/// Stack given to a verification thread; proof search and parsing recurse over the source.
const VERIFY_STACK: usize = 64 * 1024 * 1024;

/// One loaded report with what the view derives from it once.
struct Volume {
    proof: LoadedProof,
    source_state: SourceState,
    /// Distinguishes reports in caches; never reused.
    revision: u64,
    /// Obligation kinds in a stable order, with their outcomes.
    kinds: Vec<(String, ProofTotals)>,
    /// Instruction families, or the contract's functions.
    families: Vec<String>,
    /// Every tile in display order.
    tiles: Vec<(usize, usize)>,
    pledges: ProofTotals,
    safety: ProofTotals,
    distinct: usize,
    axioms: Vec<String>,
}

impl Volume {
    fn new(proof: LoadedProof, revision: u64) -> Self {
        let report = &proof.report;
        let (mut pledges, mut safety) = (ProofTotals::default(), ProofTotals::default());
        let mut axioms = BTreeSet::new();
        let mut kinds: BTreeMap<String, ProofTotals> = BTreeMap::new();
        for obligation in report.units.iter().flat_map(|unit| &unit.obligations) {
            kinds
                .entry(obligation.kind.clone())
                .or_default()
                .add(obligation.status);
            if words::is_safety(&obligation.kind) {
                safety.add(obligation.status);
            } else {
                pledges.add(obligation.status);
            }
            axioms.extend(obligation.axioms.iter().flatten().cloned());
        }
        let groups = report.groups();
        let tiles = groups
            .iter()
            .flat_map(|(_, units)| units)
            .flat_map(|unit| {
                (0..report.units[*unit].obligations.len()).map(move |index| (*unit, index))
            })
            .collect();
        Self {
            kinds: kinds.into_iter().collect(),
            families: if report.subject.kind == SubjectKind::IsiCatalog {
                groups.into_iter().map(|(name, _)| name).collect()
            } else {
                report.units.iter().map(|unit| unit.name.clone()).collect()
            },
            distinct: report.distinct_ids(),
            tiles,
            pledges,
            safety,
            axioms: axioms.into_iter().collect(),
            revision,
            source_state: if proof.source_matches() == Some(false) {
                SourceState::Changed
            } else {
                SourceState::Snapshot
            },
            proof,
        }
    }

    fn report(&self) -> &ProofReport {
        &self.proof.report
    }

    fn seal_blocker(&self) -> Option<&'static str> {
        self.source_state
            .warning()
            .or_else(|| self.report().seal_blocker())
    }

    fn catalog(&self) -> bool {
        self.report().subject.kind == SubjectKind::IsiCatalog
    }

    /// Whether this build or this session stands behind the report, rather than a file alone.
    fn vouched(&self) -> bool {
        !matches!(self.proof.origin, ProofOrigin::File(_))
    }

    /// The language obligations are stated in.
    fn language(&self) -> source::Language {
        if self.catalog() {
            source::Language::Lean
        } else {
            source::Language::Kotodama
        }
    }

    /// What one petal is called.
    fn noun(&self, count: usize) -> &'static str {
        match (self.catalog(), count == 1) {
            (true, true) => "theorem",
            (true, false) => "theorems",
            (false, true) => "obligation",
            (false, false) => "obligations",
        }
    }

    fn tile(&self, tile: usize) -> Option<(&ProofUnit, &Obligation)> {
        let (unit, obligation) = *self.tiles.get(tile)?;
        self.report().obligation(unit, obligation)
    }

    fn label(&self) -> String {
        match &self.proof.origin {
            ProofOrigin::Bundled => "Instructions".to_owned(),
            // Another catalog has the bundled one's name; its file tells them apart.
            ProofOrigin::File(path) if self.catalog() => {
                let name = file_name(path);
                let name = name.strip_suffix(PROOF_REPORT_SUFFIX).unwrap_or(&name);
                widgets::short_middle(name, 10)
            }
            _ => widgets::short_middle(&self.report().subject.name, 10),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Filter {
    status: Option<ProofStatus>,
    family: Option<String>,
    kind: Option<String>,
    search: String,
}

impl Filter {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn accepts(&self, catalog: bool, unit: &ProofUnit, obligation: &Obligation) -> bool {
        let family = if catalog { &unit.kind } else { &unit.name };
        self.status.is_none_or(|status| obligation.status == status)
            && self.family.as_ref().is_none_or(|wanted| wanted == family)
            && self
                .kind
                .as_ref()
                .is_none_or(|wanted| *wanted == obligation.kind)
            && (self.search.is_empty() || {
                let needle = self.search.to_lowercase();
                [
                    unit.name.as_str(),
                    obligation.id.as_str(),
                    obligation.title.as_str(),
                    obligation.kind.as_str(),
                    obligation.detail.as_deref().unwrap_or(""),
                ]
                .iter()
                .any(|text| text.to_lowercase().contains(&needle))
            })
    }
}

/// A verification in progress.
struct Run {
    request: u64,
    name: String,
    path: PathBuf,
    started: Instant,
}

struct Update {
    request: u64,
    result: Result<LoadedProof, ProofRunError>,
    source_state: SourceState,
}

/// The motion after a change: petals open in a wave, then a sealed report is stamped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wave {
    Still,
    /// Starts on the next painted frame.
    Pending,
    Running {
        started: f64,
    },
}

/// Layout, filter result and mesh of the garden, rebuilt only when something they show changes.
#[derive(Default)]
struct Canvas {
    /// The garden's widget, once it was drawn.
    id: Option<egui::Id>,
    planned: Option<(u64, i32, i32)>,
    layout: Layout,
    filtered: Option<(u64, Filter)>,
    lit: Vec<bool>,
    matches: Vec<usize>,
    painted: Option<(u64, i32, i32, bool, u64)>,
    /// Increments whenever `lit` changes.
    filter_revision: u64,
    origin: Vec2,
    mesh: Arc<Mesh>,
}

/// State of the Proofs view.
pub(crate) struct ProofsView {
    /// The bundled catalog first, then the reports opened or produced here.
    shelf: Vec<Volume>,
    /// Whether the bundled catalog was read; the desktop starts without parsing it.
    loaded: bool,
    current: usize,
    revisions: u64,
    input: String,
    filter: Filter,
    selected: Option<usize>,
    error: Option<String>,
    run: Option<Run>,
    failed_source: Option<(PathBuf, String)>,
    source_watch: Option<SourceWatch>,
    sample: Option<mochi_core::proofs::SampleContract>,
    use_source: Option<PathBuf>,
    requests: u64,
    sender: Sender<Update>,
    receiver: Receiver<Update>,
    canvas: Canvas,
    wave: Wave,
    /// Scroll the obligation list to the selection on its next frame.
    follow: bool,
    /// Scroll the page to the detail card on its next frame.
    reveal: bool,
    focus_search: bool,
}

impl Default for ProofsView {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            shelf: Vec::new(),
            loaded: false,
            current: 0,
            revisions: 0,
            input: String::new(),
            filter: Filter::default(),
            selected: None,
            error: None,
            run: None,
            failed_source: None,
            source_watch: None,
            sample: None,
            use_source: None,
            requests: 0,
            sender,
            receiver,
            canvas: Canvas::default(),
            wave: Wave::Pending,
            follow: false,
            reveal: false,
            focus_search: false,
        }
    }
}

impl ProofsView {
    fn volume(&mut self, proof: LoadedProof) -> Volume {
        self.revisions += 1;
        Volume::new(proof, self.revisions)
    }

    fn current(&self) -> Option<&Volume> {
        self.shelf.get(self.current)
    }

    /// Put the bundled catalog on the shelf when the view is first needed.
    fn prepare(&mut self) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        match LoadedProof::bundled() {
            Ok(proof) => {
                let volume = self.volume(proof);
                self.shelf.push(volume);
                self.selected = self.reading_start();
            }
            Err(error) => self.error = Some(format!("The bundled catalog is unreadable: {error}")),
        }
    }

    /// Show a report, replacing one that came from the same place.
    pub(super) fn install(&mut self, proof: LoadedProof) {
        self.prepare();
        let known = |volume: &Volume| volume.proof.origin == proof.origin;
        let position = self.shelf.iter().position(known);
        let volume = self.volume(proof);
        match position {
            Some(index) => {
                self.shelf[index] = volume;
                self.current = index;
            }
            None => {
                if self.shelf.len() > SHELF {
                    self.shelf.remove(1);
                }
                self.shelf.push(volume);
                self.current = self.shelf.len() - 1;
            }
        }
        self.error = None;
        self.filter = Filter::default();
        self.selected = self.reading_start();
        self.follow = true;
        self.wave = Wave::Pending;
    }

    /// Show the garden as it stands, for captures of a settled view.
    #[cfg(test)]
    pub(super) fn settle(&mut self) {
        self.wave = Wave::Still;
    }

    /// Open a report file, or start proving a Kotodama source.
    pub(super) fn submit(
        &mut self,
        path: &Path,
        runner: impl FnOnce() -> Result<Arc<dyn ProofRunner>, ProofRunError>,
        waker: &Waker,
    ) {
        if is_proof_report(path) {
            match LoadedProof::open(path) {
                Ok(proof) => self.install(proof),
                Err(error) => self.error = Some(error.to_string()),
            }
        } else if is_kotodama_source(path) {
            match runner() {
                Ok(runner) => self.verify(path, runner, waker.clone()),
                Err(error) => self.error = Some(error.to_string()),
            }
        } else {
            self.error = Some(format!(
                "Proofs reads .ko sources and *{PROOF_REPORT_SUFFIX} reports; {} is neither.",
                path.display()
            ));
        }
    }

    fn verify(&mut self, path: &Path, runner: Arc<dyn ProofRunner>, waker: Waker) {
        self.requests += 1;
        let request = self.requests;
        self.error = None;
        self.failed_source = None;
        self.run = Some(Run {
            request,
            name: file_name(path),
            path: path.to_owned(),
            started: Instant::now(),
        });
        let sender = self.sender.clone();
        let source = path.to_owned();
        let work = move || {
            let result = runner.verify(&source);
            let source_state = result
                .as_ref()
                .ok()
                .and_then(|proof| proof.graph_fingerprint.as_deref())
                .map_or(SourceState::Snapshot, |fingerprint| {
                    SourceState::check(&source, fingerprint)
                });
            let _ = sender.send(Update {
                request,
                result,
                source_state,
            });
            waker.wake();
        };
        let spawned = std::thread::Builder::new()
            .name("mochi-prove".into())
            .stack_size(VERIFY_STACK)
            .spawn(work);
        if let Err(error) = spawned {
            self.run = None;
            let message = format!("Cannot start proving: {error}");
            self.failed_source = Some((path.to_owned(), message.clone()));
            self.error = Some(message);
        }
    }

    /// Forget the running verification; its result is dropped when it arrives.
    fn cancel(&mut self) {
        self.run = None;
    }

    /// Take finished verifications. Returns whether a source was just proved completely.
    pub(super) fn poll(&mut self) -> bool {
        let mut sealed = false;
        while let Ok(update) = self.receiver.try_recv() {
            if self
                .run
                .as_ref()
                .is_none_or(|run| run.request != update.request)
            {
                continue;
            }
            let Some(run) = self.run.take() else { continue };
            match update.result {
                Ok(proof) => {
                    self.install(proof);
                    let volume = &mut self.shelf[self.current];
                    if update.source_state != SourceState::Snapshot {
                        volume.source_state = update.source_state;
                    }
                    sealed = volume.seal_blocker().is_none();
                }
                Err(error) => {
                    self.failed_source = Some((run.path, error.to_string()));
                    self.error = Some(error.to_string());
                }
            }
        }
        sealed
    }

    /// Where reading starts: the first obligation that is not proved, or the first of all.
    fn reading_start(&self) -> Option<usize> {
        let volume = self.current()?;
        let open = (0..volume.tiles.len()).find(|tile| {
            volume
                .tile(*tile)
                .is_some_and(|(_, obligation)| obligation.status.is_open())
        });
        open.or((!volume.tiles.is_empty()).then_some(0))
    }

    /// The next tile that is not proved, wrapping around.
    fn step_open(&mut self, forward: bool) {
        let Some(volume) = self.current() else {
            return;
        };
        let open = (0..volume.tiles.len())
            .filter(|tile| {
                volume.tile(*tile).is_some_and(|(unit, obligation)| {
                    obligation.status.is_open()
                        && self.filter.accepts(volume.catalog(), unit, obligation)
                })
            })
            .collect::<Vec<_>>();
        self.step_among(&open, forward);
    }

    fn step_among(&mut self, tiles: &[usize], forward: bool) {
        let next = match (self.selected, forward) {
            (None, true) => tiles.first(),
            (None, false) => tiles.last(),
            (Some(at), true) => tiles
                .iter()
                .find(|tile| **tile > at)
                .or_else(|| tiles.first()),
            (Some(at), false) => tiles
                .iter()
                .rev()
                .find(|tile| **tile < at)
                .or_else(|| tiles.last()),
        };
        if let Some(next) = next {
            self.selected = Some(*next);
            self.follow = true;
        }
    }

    /// Move to the first visible obligation of the neighboring visible unit.
    fn step_unit(&mut self, forward: bool) {
        let Some(volume) = self.current() else { return };
        let Some(at) = self.selected else {
            self.step_among(&self.canvas.matches.clone(), forward);
            return;
        };
        let unit = volume.tiles[at].0;
        let visible = &self.canvas.matches;
        let target = if forward {
            visible
                .iter()
                .copied()
                .find(|&tile| tile > at && volume.tiles[tile].0 != unit)
        } else {
            visible
                .iter()
                .copied()
                .rev()
                .find(|&tile| tile < at && volume.tiles[tile].0 != unit)
                .and_then(|other| {
                    visible
                        .iter()
                        .copied()
                        .find(|&tile| volume.tiles[tile].0 == volume.tiles[other].0)
                })
        };
        if let Some(target) = target {
            self.selected = Some(target);
            self.follow = true;
        }
    }

    fn keyboard(&mut self, ui: &Ui) {
        // Another focused widget owns the keys; the garden shares them with the page.
        let focused = ui.memory(egui::Memory::focused);
        if ui.ctx().egui_wants_keyboard_input()
            || focused.is_some_and(|id| Some(id) != self.canvas.id)
        {
            return;
        }
        let pressed = |key| ui.input(|input| input.key_pressed(key) && input.modifiers.is_none());
        if pressed(egui::Key::N) {
            self.step_open(true);
        } else if pressed(egui::Key::P) {
            self.step_open(false);
        } else if pressed(egui::Key::ArrowRight) {
            self.step_among(&self.canvas.matches.clone(), true);
        } else if pressed(egui::Key::ArrowLeft) {
            self.step_among(&self.canvas.matches.clone(), false);
        } else if pressed(egui::Key::ArrowDown) {
            self.step_unit(true);
        } else if pressed(egui::Key::ArrowUp) {
            self.step_unit(false);
        } else if pressed(egui::Key::Slash) {
            self.focus_search = true;
        } else if pressed(egui::Key::Enter) && self.selected.is_some() {
            self.reveal = true;
        } else if pressed(egui::Key::Escape) {
            self.filter = Filter::default();
        }
    }

    /// Seconds into the running wave; `None` while everything is still.
    fn wave(&mut self, ui: &Ui) -> Option<f32> {
        // egui turns animation off by a zero animation time; nothing moves then.
        if ui.style().animation_time <= 0.0 {
            self.wave = Wave::Still;
            return None;
        }
        let now = ui.input(|input| input.time);
        let started = match self.wave {
            Wave::Still => return None,
            Wave::Pending => {
                self.wave = Wave::Running { started: now };
                now
            }
            Wave::Running { started } => started,
        };
        #[allow(clippy::cast_possible_truncation)]
        let elapsed = (now - started) as f32;
        let sealed = self
            .current()
            .is_some_and(|volume| volume.seal_blocker().is_none());
        let end = garden::BLOOM_SECONDS + if sealed { brush::STAMP_SECONDS } else { 0.0 };
        // A clock that restarts, as with a new UI context, shows the garden settled.
        if elapsed < 0.0 || elapsed > end {
            self.wave = Wave::Still;
            return None;
        }
        ui.ctx().request_repaint();
        Some(elapsed)
    }

    /// Draw the view. `submitted` receives a path the developer asked to prove or open.
    pub(super) fn show(&mut self, ui: &mut Ui, brand: Option<&Brand>) -> Option<PathBuf> {
        self.prepare();
        if self.canvas.filtered.as_ref().map(|(revision, _)| *revision)
            != self.current().map(|volume| volume.revision)
        {
            self.refresh_filter();
        }
        let wave = self.wave(ui);
        self.keyboard(ui);
        let mut submitted = self.header(ui);
        self.watch_source(self.current, ui);
        if let Some(path) = self.source_actions(ui) {
            submitted = Some(path);
        }
        if let Some(error) = self.error.clone()
            && widgets::banner(ui, widgets::Tone::Error, &error, true)
        {
            self.error = None;
        }
        self.refresh_filter();
        self.noren(ui, wave);
        ui.add_space(6.0);
        self.hero(ui, brand, wave);
        ui.add_space(6.0);
        self.deed(ui);
        ui.add_space(6.0);
        self.meaning(ui);
        submitted
    }

    fn header(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let wide = ui.available_width() >= WIDE;
        let mut submitted = None;
        if wide {
            ui.horizontal(|ui| {
                self.title(ui);
                ui.with_layout(Flow::right_to_left(Align::Center), |ui| {
                    submitted = self.run_controls(ui);
                });
            });
        } else {
            ui.horizontal_wrapped(|ui| self.title(ui));
            // Laid out from the right as well, so the field stays before its button.
            let row = Vec2::new(ui.available_width(), 34.0);
            ui.allocate_ui_with_layout(row, Flow::right_to_left(Align::Center), |ui| {
                submitted = self.run_controls(ui);
            });
        }
        ui.add_space(4.0);
        submitted
    }

    fn title(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        ui.label(
            RichText::new("Proofs")
                .size(26.0)
                .strong()
                .color(palette.text),
        );
        if self.shelf.len() > 1 {
            ui.add_space(6.0);
            self.shelf_switch(ui);
        }
    }

    fn shelf_switch(&mut self, ui: &mut Ui) {
        let labels = self.shelf.iter().map(Volume::label).collect::<Vec<_>>();
        let options = labels
            .iter()
            .enumerate()
            .map(|(index, label)| (index, label.as_str()))
            .collect::<Vec<_>>();
        let mut chosen = self.current;
        if widgets::segmented(ui, &mut chosen, &options) {
            self.current = chosen;
            self.filter = Filter::default();
            self.selected = self.reading_start();
            self.follow = true;
            self.wave = Wave::Still;
        }
    }

    /// The path field with its action, or the running verification. Works in both directions.
    fn run_controls(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let palette = widgets::palette(ui);
        if let Some(run) = &self.run {
            let label = format!(
                "Proving {}  {}",
                run.name,
                widgets::elapsed(run.started.elapsed())
            );
            let cancel = ui
                .add(widgets::tonal_button(
                    "Ignore result",
                    palette.muted,
                    palette.inset,
                ))
                .on_hover_text(
                    "The worker will finish in the background. Its result will be discarded.",
                )
                .clicked();
            ui.label(RichText::new(label).color(palette.muted));
            ui.add(egui::Spinner::new().color(palette.sakura));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
            if cancel {
                self.cancel();
            }
            return None;
        }
        let path = PathBuf::from(self.input.trim());
        let report = is_proof_report(&path);
        let ready = report || is_kotodama_source(&path);
        let label = if report { "Open report" } else { "Prove" };
        let mut go = ui
            .add_enabled(ready, widgets::primary_button(palette, label))
            .on_hover_text("Prove a .ko source, or open a *.proof.json report")
            .clicked();
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.input)
                .hint_text("savings.ko or savings.proof.json")
                .desired_width(230.0)
                .margin(Margin::symmetric(10, 7)),
        );
        go |= ready && field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        go.then_some(path)
    }

    /// Recompute which tiles pass the filter.
    fn refresh_filter(&mut self) {
        let Some(volume) = self.shelf.get(self.current) else {
            return;
        };
        let key = (volume.revision, self.filter.clone());
        if self.canvas.filtered.as_ref() == Some(&key) {
            return;
        }
        let catalog = volume.catalog();
        self.canvas.lit =
            volume
                .tiles
                .iter()
                .map(|(unit, obligation)| {
                    volume.report().obligation(*unit, *obligation).is_some_and(
                        |(unit, obligation)| self.filter.accepts(catalog, unit, obligation),
                    )
                })
                .collect();
        self.canvas.matches = self
            .canvas
            .lit
            .iter()
            .enumerate()
            .filter_map(|(tile, lit)| lit.then_some(tile))
            .collect();
        if let Some(tile) = self.selected
            && !self.canvas.lit.get(tile).copied().unwrap_or(false)
        {
            self.selected = self.canvas.matches.first().copied();
            self.follow = true;
        } else if self.selected.is_none() {
            self.selected = self.canvas.matches.first().copied();
        }
        self.canvas.filter_revision += 1;
        self.canvas.filtered = Some(key);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Text for the window-wide drop overlay while this view is open.
pub(super) const DROP_HINT: &str = "Drop a .ko for Contracts or a .proof.json for Proofs";
