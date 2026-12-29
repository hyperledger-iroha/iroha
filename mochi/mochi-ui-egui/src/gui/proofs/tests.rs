//! The Proofs view's behavior: what it loads, runs, filters, selects, animates and says.

use super::*;
use crate::gui::{
    tests::{render_frame, run_headless_frame, text_position},
    theme,
};
use mochi_core::proofs::ProofReportError;
use std::time::Duration;

struct Scripted(Result<ProofReport, ProofRunError>);

impl ProofRunner for Scripted {
    fn verify(&self, source: &Path) -> Result<LoadedProof, ProofRunError> {
        self.0
            .clone()
            .map(|report| LoadedProof::verified(report, source))
    }
}

/// A view that shows one report, at rest.
fn showing(proof: LoadedProof) -> ProofsView {
    let mut view = ProofsView::default();
    view.install(proof);
    view.wave = Wave::Still;
    view
}

/// A view whose bundled catalog is on the shelf.
fn opened() -> ProofsView {
    let mut view = ProofsView::default();
    view.prepare();
    view
}

fn bundled(report: ProofReport) -> LoadedProof {
    LoadedProof {
        report,
        origin: ProofOrigin::Bundled,
        sources: BTreeMap::new(),
        graph_fingerprint: None,
    }
}

fn draw(view: &mut ProofsView) -> impl FnMut(&mut Ui) + '_ {
    |ui: &mut Ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| view.show(ui, None));
        });
    }
}

/// Let a frame settle and return the next one.
fn settled(context: &egui::Context, view: &mut ProofsView) -> egui::FullOutput {
    let _ = render_frame(context, Vec::new(), &mut draw(view));
    render_frame(context, Vec::new(), &mut draw(view))
}

fn texts(output: &egui::FullOutput) -> String {
    fn collect(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut out);
    }
    out
}

fn press(context: &egui::Context, view: &mut ProofsView, key: egui::Key) {
    let event = egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = render_frame(context, vec![event], &mut draw(view));
}

#[test]
fn every_report_draws_in_both_themes_and_at_every_width() {
    let catalog = samples::garden_with(
        30,
        |unit| unit % 7,
        |unit, fact| match (unit + fact) % 11 {
            3 => "refuted",
            5 => "unknown",
            7 => "unsupported",
            _ => "proved",
        },
    );
    for proof in [
        samples::open("savings.proof.json"),
        samples::open("auction.proof.json"),
        bundled(catalog),
        bundled(samples::garden(0, 0)),
    ] {
        for (theme, width) in [
            (egui::Theme::Light, 1280.0),
            (egui::Theme::Dark, 900.0),
            (egui::Theme::Light, 560.0),
            (egui::Theme::Dark, 380.0),
        ] {
            let context = egui::Context::default();
            theme::install(&context);
            context.set_theme(theme);
            let mut view = showing(proof.clone());
            let overflow = std::cell::Cell::new(0.0_f32);
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 2_400.0),
                    )),
                    ..Default::default()
                };
                let output = run_headless_frame(&context, input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let area = egui::ScrollArea::vertical().show(ui, |ui| view.show(ui, None));
                        overflow.set(area.content_size.x - area.inner_rect.width());
                    });
                });
                assert!(!output.shapes.is_empty());
            }
            assert!(
                overflow.get() <= 0.5,
                "{} at {width}: {} points too wide",
                proof.report.subject.name,
                overflow.get()
            );
            assert!(view.error.is_none());
        }
    }
}

#[test]
fn the_view_opens_on_the_bundled_catalog() {
    let mut view = ProofsView::default();
    assert!(view.shelf.is_empty(), "the desktop starts without it");
    view.prepare();
    assert_eq!(view.shelf.len(), 1);
    assert_eq!(view.current().unwrap().label(), "Instructions");
    assert!(view.error.is_none());
    assert_eq!(view.wave, Wave::Pending, "the garden opens once");
}

#[test]
fn reports_replace_their_own_earlier_version_and_the_shelf_is_bounded() {
    let mut view = showing(samples::open("auction.proof.json"));
    assert_eq!((view.shelf.len(), view.current), (2, 1));
    let revision = view.current().unwrap().revision;
    view.install(samples::open("auction.proof.json"));
    assert_eq!((view.shelf.len(), view.current), (2, 1));
    assert_ne!(view.current().unwrap().revision, revision);
    for index in 0..20 {
        let mut proof = samples::open("savings.proof.json");
        proof.origin = ProofOrigin::File(format!("{index}.proof.json").into());
        view.install(proof);
    }
    assert_eq!(view.shelf.len(), SHELF + 1);
    assert_eq!(view.shelf[0].proof.origin, ProofOrigin::Bundled, "kept");
    assert_eq!(view.current, SHELF);
}

#[test]
fn reading_starts_at_the_first_open_obligation() {
    let view = showing(samples::open("auction.proof.json"));
    let (unit, obligation) = view
        .current()
        .unwrap()
        .tile(view.selected.unwrap())
        .unwrap();
    assert_eq!(unit.name, "bid");
    assert_eq!(obligation.status, ProofStatus::Refuted);
    let proved = showing(samples::open("savings.proof.json"));
    assert_eq!(proved.selected, Some(0));
    assert_eq!(showing(bundled(samples::garden(0, 0))).selected, None);
}

#[test]
fn open_obligations_are_visited_in_order_and_wrap_around() {
    let mut view = showing(samples::open("auction.proof.json"));
    let status = |view: &ProofsView| {
        view.current()
            .unwrap()
            .tile(view.selected.unwrap())
            .unwrap()
            .1
            .status
    };
    let mut seen = vec![status(&view)];
    for _ in 0..4 {
        view.step_open(true);
        seen.push(status(&view));
    }
    assert_eq!(
        seen,
        [
            ProofStatus::Refuted,
            ProofStatus::Refuted,
            ProofStatus::Unknown,
            ProofStatus::Unsupported,
            ProofStatus::Refuted
        ]
    );
    view.step_open(false);
    assert_eq!(status(&view), ProofStatus::Unsupported);
    let mut proved = showing(samples::open("savings.proof.json"));
    proved.step_open(true);
    assert_eq!(proved.selected, Some(0), "nothing open, nothing moves");
}

#[test]
fn arrow_keys_move_between_petals_and_blossoms() {
    let context = egui::Context::default();
    let mut view = showing(samples::open("auction.proof.json"));
    view.selected = Some(0);
    let _ = settled(&context, &mut view);
    press(&context, &mut view, egui::Key::ArrowRight);
    assert_eq!(view.selected, Some(1));
    press(&context, &mut view, egui::Key::ArrowDown);
    let unit = |view: &ProofsView| view.current().unwrap().tiles[view.selected.unwrap()];
    assert_eq!(unit(&view), (1, 0));
    press(&context, &mut view, egui::Key::ArrowDown);
    assert_eq!(unit(&view), (2, 0));
    press(&context, &mut view, egui::Key::ArrowUp);
    assert_eq!(unit(&view), (1, 0));
    press(&context, &mut view, egui::Key::ArrowLeft);
    assert_eq!(unit(&view), (0, 1));
    press(&context, &mut view, egui::Key::N);
    assert_eq!(unit(&view), (1, 2));
    press(&context, &mut view, egui::Key::P);
    assert_eq!(unit(&view), (6, 0), "wraps to the last open obligation");
    view.filter.status = Some(ProofStatus::Proved);
    press(&context, &mut view, egui::Key::Escape);
    assert!(view.filter.is_empty());
    press(&context, &mut view, egui::Key::Slash);
    let _ = render_frame(&context, Vec::new(), &mut draw(&mut view));
    assert!(context.egui_wants_keyboard_input(), "search has the focus");
    press(&context, &mut view, egui::Key::N);
    assert_eq!(unit(&view), (6, 0), "typing in a field never navigates");
}

#[test]
fn filters_combine_status_family_kind_and_search() {
    let mut view = showing(samples::open("auction.proof.json"));
    let matches = |view: &mut ProofsView| {
        view.refresh_filter();
        view.canvas.matches.len()
    };
    assert_eq!(matches(&mut view), 21);
    view.filter.status = Some(ProofStatus::Proved);
    assert_eq!(matches(&mut view), 17);
    view.filter.kind = Some("invariant".into());
    assert_eq!(matches(&mut view), 10);
    view.filter.family = Some("refund".into());
    assert_eq!(matches(&mut view), 2);
    view.filter.search = "HIGHEST".into();
    assert_eq!(matches(&mut view), 2, "search ignores case");
    view.filter.search = "nowhere".into();
    assert_eq!(matches(&mut view), 0);
    let context = egui::Context::default();
    let output = settled(&context, &mut view);
    assert!(texts(&output).contains("Nothing matches this filter."));

    let mut catalog = showing(bundled(samples::garden(40, 5)));
    let family = catalog.current().unwrap().families[1].clone();
    catalog.filter.family = Some(family.clone());
    catalog.refresh_filter();
    assert!(!catalog.canvas.matches.is_empty());
    for tile in &catalog.canvas.matches {
        assert_eq!(
            catalog.current().unwrap().tile(*tile).unwrap().0.kind,
            family
        );
    }
}

#[test]
fn legend_chips_filter_and_clicked_petals_are_selected() {
    let context = egui::Context::default();
    let mut view = showing(samples::open("auction.proof.json"));
    let output = settled(&context, &mut view);
    let click = |view: &mut ProofsView, pos: egui::Pos2| {
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            let _ = render_frame(&context, events, &mut draw(view));
        }
    };
    let chip = text_position(&output, "2 refuted").unwrap();
    click(&mut view, chip);
    assert_eq!(view.filter.status, Some(ProofStatus::Refuted));
    let _ = settled(&context, &mut view);
    assert_eq!(view.canvas.matches.len(), 2);
    click(&mut view, chip);
    assert_eq!(view.filter.status, None, "a second click clears it");

    let output = settled(&context, &mut view);
    let name = text_position(&output, "refund").expect("named blossom");
    let above = view
        .canvas
        .layout
        .blossoms
        .iter()
        .find(|blossom| blossom.unit == 2)
        .unwrap();
    let petal = above.center + view.canvas.origin - Vec2::new(0.0, above.radius * 0.6);
    assert!(petal.y < name.y);
    click(&mut view, petal);
    let (unit, _) = view.current().unwrap().tiles[view.selected.unwrap()];
    assert_eq!(unit, 2);
}

#[test]
fn verification_runs_off_the_window_thread_and_wakes_it() {
    let mut view = opened();
    let woken = Arc::new(Woken::default());
    let runner: Arc<dyn ProofRunner> = Arc::new(Scripted(Ok(samples::savings())));
    let waker = Waker::from(Arc::clone(&woken));
    view.submit(&samples::fixture("savings.ko"), || Ok(runner), &waker);
    assert!(view.run.is_some());
    let context = egui::Context::default();
    assert!(texts(&settled(&context, &mut view)).contains("Proving savings.ko"));
    assert!(wait(|| view.poll()), "the source is proved completely");
    assert!(woken.0.load(std::sync::atomic::Ordering::SeqCst));
    assert!(view.run.is_none());
    let volume = view.current().unwrap();
    assert!(matches!(volume.proof.origin, ProofOrigin::Verified(_)));
    assert!(volume.proof.sources.contains_key("savings.ko"));
    assert_eq!(view.wave, Wave::Pending, "the garden blooms");
    let output = settled(&context, &mut view);
    assert!(texts(&output).contains("proved here by kotodama-kernel 1"));
}

#[test]
fn cancelled_and_superseded_runs_are_ignored() {
    let mut view = opened();
    let start = |view: &mut ProofsView, report| {
        let runner: Arc<dyn ProofRunner> = Arc::new(Scripted(Ok(report)));
        view.verify(
            &samples::fixture("savings.ko"),
            runner,
            Waker::noop().clone(),
        );
        view.requests
    };
    start(&mut view, samples::auction());
    view.cancel();
    std::thread::sleep(Duration::from_millis(50));
    assert!(!view.poll());
    assert_eq!(view.shelf.len(), 1, "a cancelled result is dropped");
    let first = start(&mut view, samples::auction());
    let second = start(&mut view, samples::savings());
    assert!(first < second);
    assert!(wait(|| view.poll()));
    assert_eq!(view.current().unwrap().report().subject.name, "Savings");
    assert_eq!(view.shelf.len(), 2);
    // An open obligation is part of the report, not a failure, and is never celebrated.
    start(&mut view, samples::auction());
    assert!(wait(|| {
        assert!(!view.poll());
        view.run.is_none()
    }));
    assert!(view.error.is_none());
    assert_eq!(view.current().unwrap().report().totals.refuted, 2);
}

#[test]
fn failures_are_shown_and_change_nothing() {
    let mut view = opened();
    let none = || -> Result<Arc<dyn ProofRunner>, ProofRunError> {
        Err(ProofRunError::Unavailable("no toolchain here".into()))
    };
    view.submit(Path::new("notes.txt"), none, Waker::noop());
    assert!(view.error.as_deref().unwrap().contains("notes.txt"));
    view.submit(Path::new("contract.ko"), none, Waker::noop());
    assert_eq!(view.error.as_deref(), Some("no toolchain here"));
    view.submit(Path::new("missing.proof.json"), none, Waker::noop());
    assert!(
        view.error
            .as_deref()
            .unwrap()
            .contains("missing.proof.json")
    );
    let broken: Arc<dyn ProofRunner> = Arc::new(Scripted(Err(ProofReportError::TooLarge.into())));
    view.submit(Path::new("contract.ko"), || Ok(broken), Waker::noop());
    assert!(wait(|| {
        let _ = view.poll();
        view.run.is_none()
    }));
    assert!(view.error.as_deref().unwrap().contains("cannot read"));
    assert_eq!(view.shelf.len(), 1);
    let context = egui::Context::default();
    assert!(texts(&settled(&context, &mut view)).contains("cannot read"));
    view.submit(&samples::fixture("auction.proof.json"), none, Waker::noop());
    assert!(view.error.is_none());
    assert_eq!(view.shelf.len(), 2);
}

#[test]
fn the_garden_repaints_only_while_it_moves() {
    let context = egui::Context::default();
    let mut view = showing(samples::open("savings.proof.json"));
    view.wave = Wave::Pending;
    let frame = |view: &mut ProofsView, time: f64| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1280.0, 900.0),
            )),
            time: Some(time),
            ..Default::default()
        };
        run_headless_frame(&context, input, draw(view))
    };
    let delay =
        |output: &egui::FullOutput| output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let _ = frame(&mut view, 10.0);
    assert!(delay(&frame(&mut view, 10.4)).is_zero(), "blooming");
    assert!(matches!(view.wave, Wave::Running { .. }));
    let end = f64::from(garden::BLOOM_SECONDS + brush::STAMP_SECONDS);
    assert!(
        delay(&frame(&mut view, 10.0 + end - 0.1)).is_zero(),
        "stamping"
    );
    for step in 0..4 {
        let _ = frame(&mut view, 12.0 + end + f64::from(step));
    }
    assert_eq!(view.wave, Wave::Still);
    let mesh = Arc::clone(&view.canvas.mesh);
    let idle = frame(&mut view, 30.0 + end);
    assert!(delay(&idle) > Duration::from_secs(1), "{:?}", delay(&idle));
    assert!(
        Arc::ptr_eq(&mesh, &view.canvas.mesh),
        "an unchanged garden is painted from the same mesh"
    );
}

#[test]
fn turned_off_animation_shows_the_settled_seal_at_once() {
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let mut view = showing(samples::open("savings.proof.json"));
    view.wave = Wave::Pending;
    let _ = settled(&context, &mut view);
    assert_eq!(view.wave, Wave::Still);
}

#[test]
fn a_restarted_clock_settles_the_garden() {
    let context = egui::Context::default();
    let mut view = showing(samples::open("savings.proof.json"));
    view.wave = Wave::Running { started: 5_000.0 };
    let _ = settled(&context, &mut view);
    assert_eq!(view.wave, Wave::Still);
}

#[test]
fn detail_names_the_clause_its_evidence_and_the_breaking_values() {
    let context = egui::Context::default();
    let mut view = showing(samples::open("auction.proof.json"));
    let shown = {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1280.0, 2_600.0),
            )),
            ..Default::default()
        };
        let _ = run_headless_frame(&context, input.clone(), draw(&mut view));
        texts(&run_headless_frame(&context, input, draw(&mut view)))
    };
    for expected in [
        "These values break it",
        "escrowed[value #1]",
        "SakuraAuction::bid/ensures/2",
        "auction.ko:35:17",
        "ensures(sum(escrowed) == old(sum(escrowed)) + amount)",
        "opened; not re-checked here",
        "kotodama-kernel 1  checked",
        "ivm-bytecode 1  not run",
        "Pledges 16/20",
        "Level 1 safety 1/1",
        "Level 3 bytecode not run",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
}

#[test]
fn the_words_never_claim_more_than_the_report() {
    let volume = |proof| Volume::new(proof, 1);
    let catalog = volume(bundled(samples::garden(5, 5)));
    let said = words::meaning(&catalog).join(" ");
    assert!(said.contains("The Rust code itself is not verified"));
    assert!(said.contains("about a Lean model"));
    assert!(said.contains("checked by Lean's kernel"));
    assert!(said.contains("propext"));
    assert!(words::levels(&catalog).is_empty());
    let mut unchecked = samples::garden(5, 5);
    unchecked.checkers.clear();
    let unchecked = volume(bundled(unchecked));
    let said = words::meaning(&unchecked).join(" ");
    assert!(!said.contains("checked by Lean"));
    assert!(!words::provenance(&unchecked).0.contains("Lean"));
    assert!(!unchecked.report().is_sealed());
    let empty = volume(bundled(samples::garden(0, 0)));
    assert_eq!(
        words::meaning(&empty),
        ["This build carries no instruction theorems."]
    );

    let mut foreign = bundled(samples::garden(5, 5));
    foreign.origin = ProofOrigin::File("other.proof.json".into());
    let said = words::meaning(&volume(foreign)).join(" ");
    assert!(said.contains("did not re-check"));
    assert!(said.contains("reported as checked by Lean's kernel"));
    assert!(said.contains("The Rust code itself is not verified"));

    let opened = volume(samples::open("savings.proof.json"));
    assert!(!opened.vouched() && catalog.vouched());
    assert!(words::meaning(&opened)[0].contains("did not re-check"));
    assert!(words::provenance(&opened).0.contains("reported"));
    assert!(
        words::levels(&opened).contains(&("Level 3 bytecode not run".to_owned(), false)),
        "a listed checker that did not run says so"
    );
    let mut proof = samples::open("savings.proof.json");
    proof
        .report
        .checkers
        .retain(|checker| !checker.covers_bytecode());
    assert!(
        words::levels(&volume(proof))
            .iter()
            .all(|(label, _)| !label.contains("Level 3")),
        "bytecode is mentioned only for a listed checker"
    );
}

#[test]
fn only_vouched_reports_are_called_sealed_without_qualification() {
    let context = egui::Context::default();
    let mut opened = showing(samples::open("savings.proof.json"));
    let shown = texts(&settled(&context, &mut opened));
    assert!(shown.contains("Sealed by the report"));
    assert!(shown.contains("Every petal is reported proved."));
    let here = LoadedProof::verified(samples::savings(), &samples::fixture("savings.ko"));
    let mut proved = showing(here);
    let shown = texts(&settled(&context, &mut proved));
    assert!(shown.contains("All obligations proved. Sealed!"));
    assert!(!shown.contains("Sealed by the report"));
}

#[test]
fn numbers_and_names_read_well() {
    assert_eq!(words::grouped(0), "0");
    assert_eq!(words::grouped(999), "999");
    assert_eq!(words::grouped(1_000), "1,000");
    assert_eq!(words::grouped_u64(12_345_678), "12,345,678");
    assert_eq!(words::nodes(1), "1 node");
    assert_eq!(words::nodes(1_200), "1,200 nodes");
    for kind in [
        "ensures",
        "invariant",
        "precondition",
        "loop-entry",
        "loop-step",
        "prove",
        "arithmetic",
        "division",
        "bounds",
        "presence",
        "characterization",
        "refusal",
        "effects",
        "authority",
        "conservation",
        "property",
        "witness",
    ] {
        assert_ne!(
            words::kind_meaning(kind),
            words::kind_meaning("later"),
            "{kind}"
        );
    }
    assert!(words::is_safety("bounds") && !words::is_safety("ensures"));
    assert_eq!(file_name(Path::new("a/b.ko")), "b.ko");
}

#[test]
fn a_stale_source_or_failed_checker_cannot_display_a_seal() {
    let context = egui::Context::default();
    let mut changed = samples::open("savings.proof.json");
    changed
        .sources
        .insert("savings.ko".into(), "seiyaku Changed {}".into());
    let mut view = showing(changed);
    let shown = texts(&settled(&context, &mut view));
    assert!(shown.contains("Source changed"), "{shown}");
    assert!(!shown.contains("Sealed by the report"));
    let mut unconfirmed = samples::open("savings.proof.json");
    unconfirmed.report.contract_proved = false;
    let mut view = showing(unconfirmed);
    let shown = texts(&settled(&context, &mut view));
    assert!(shown.contains("No positive contract verdict"), "{shown}");
    assert!(!shown.contains("No checker listed"));
    for status in ProofStatus::ALL {
        assert!(!words::guidance(status).is_empty());
    }
}

#[test]
fn filtered_navigation_keeps_the_selected_issue_visible() {
    let mut view = showing(samples::open("auction.proof.json"));
    view.filter.status = Some(ProofStatus::Unsupported);
    view.refresh_filter();
    assert_eq!(view.canvas.matches.len(), 1);
    let selected = view.canvas.matches[0];
    assert_eq!(view.selected, Some(selected));
    view.step_open(true);
    view.step_unit(false);
    assert_eq!(view.selected, Some(selected));
    view.step_unit(true);
    assert_eq!(view.selected, Some(selected));
    view.filter.search = "absent".into();
    view.refresh_filter();
    assert_eq!(view.selected, None);
}

#[test]
fn sample_guides_without_dispatch_and_retains_its_report_by_path() {
    use crate::gui::{Desktop, View};

    let project = tempfile::tempdir().unwrap();
    let original = project.path().join("MochiShop.ko");
    std::fs::write(&original, "project file").unwrap();
    let mut desktop = Desktop::model(project.path().to_owned());
    desktop.auto_approve = true;
    desktop.open_sample_contract();
    assert_eq!(desktop.view, View::Contracts);
    assert!(!desktop.auto_approve && !desktop.busy);
    assert!(desktop.review.is_none() && desktop.receipt.is_none());
    assert_eq!(std::fs::read_to_string(&original).unwrap(), "project file");
    let path = PathBuf::from(&desktop.contract_path);
    assert_ne!(path, original);
    assert!(wait(|| {
        desktop.poll();
        desktop.proofs.run.is_none()
    }));
    let index = desktop.proofs.verified_index(&path).expect("sample report");
    assert!(desktop.proofs.verified_index(&original).is_none());
    assert_eq!(
        desktop.proofs.shelf[index].source_state,
        SourceState::Matched
    );
    let fingerprint = desktop.proofs.shelf[index]
        .proof
        .graph_fingerprint
        .clone()
        .unwrap();
    std::fs::write(&path, "seiyaku Changed {}").unwrap();
    assert_eq!(
        SourceState::check(&path, &fingerprint),
        SourceState::Changed
    );
    let context = egui::Context::default();
    let frame = |desktop: &mut Desktop, events| {
        render_frame(&context, events, &mut |ui| {
            egui::CentralPanel::default().show(ui, |ui| match desktop.view {
                View::Contracts => desktop.contract_proof_controls(ui),
                View::Proofs => desktop.proofs(ui),
                _ => panic!("unexpected navigation"),
            });
        })
    };
    assert!(wait(
        || texts(&frame(&mut desktop, vec![])).contains("Source changed")
    ));
    assert!(desktop.proofs.shelf[index].seal_blocker().is_some());
    click_desktop(&mut desktop, &frame, "Open proof garden");
    assert_eq!(desktop.view, View::Proofs);
    desktop.contract_path.clear();
    click_desktop(&mut desktop, &frame, "Open in Contracts");
    assert_eq!(desktop.view, View::Contracts);
    assert_eq!(Path::new(&desktop.contract_path), path);
    assert!(desktop.proofs.take_source().is_none());
    assert!(!desktop.busy);
}

/// Click a visible control using the same frame loop as the rest of the desktop.
fn click_desktop(
    desktop: &mut crate::gui::Desktop,
    frame: impl Fn(&mut crate::gui::Desktop, Vec<egui::Event>) -> egui::FullOutput,
    label: &str,
) {
    let _ = frame(desktop, vec![]);
    let output = frame(desktop, vec![]);
    let pos = text_position(&output, label).unwrap_or_else(|| panic!("missing button {label}"));
    for pressed in [true, false] {
        let _ = frame(
            desktop,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

#[test]
fn sample_presets_require_the_matching_instance_and_only_fill_the_form() {
    use crate::gui::{Desktop, develop::tests_shop};
    let mut desktop = Desktop::model(PathBuf::from("unused"));
    let context = egui::Context::default();
    let frame = |desktop: &mut Desktop, events| {
        render_frame(&context, events, &mut |ui| {
            egui::CentralPanel::default().show(ui, |ui| desktop.sample_call_controls(ui));
        })
    };
    assert!(!texts(&frame(&mut desktop, vec![])).contains("Load order"));
    let instance = tests_shop();
    desktop.call.instance = Some(instance.clone());
    desktop.call.alias = "different".into();
    assert!(!texts(&frame(&mut desktop, vec![])).contains("Load order"));
    desktop.call.alias = instance.alias.clone();
    for (label, entrypoint, arguments) in [
        ("1. Load order for 3 cups", "hajimari", r#"{"cups":"3"}"#),
        ("2. Load quote", "quote", "{}"),
    ] {
        click_desktop(&mut desktop, &frame, label);
        assert_eq!(desktop.call.entrypoint, entrypoint);
        assert_eq!(desktop.call.arguments, arguments);
        assert!(!desktop.busy && !desktop.call.reviewing);
        assert!(desktop.call.output.is_none());
    }
}

#[derive(Default)]
struct Woken(std::sync::atomic::AtomicBool);

impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn wait(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}
