//! The noren: four cloths numbered い ろ は に, one per stage from writing to sealing.

use super::{
    ProofsView, brush,
    brush::Kana,
    file_name,
    words::{grouped, grouped_u64},
};
use crate::gui::{theme::Palette, widgets};
use eframe::egui::{
    self, Color32, FontId, Mesh, Pos2, Rect, Role, Sense, Shape, Ui, Vec2, WidgetInfo,
    text::LayoutJob,
};
use std::path::Path;

/// State of one stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    Waiting,
    Active,
    Done,
    Broken,
}

struct Stage {
    index: usize,
    title: &'static str,
    verb: &'static str,
    meaning: &'static str,
    progress: Progress,
    detail: String,
}

impl Stage {
    fn new(index: usize, progress: Progress, detail: String) -> Self {
        let (title, verb, meaning) = match index {
            0 => (
                "Write",
                "書く",
                "Write the contract in Kotodama, or the instruction's model in Lean",
            ),
            1 => (
                "Pledge",
                "誓う",
                "A seiyaku is a solemn pledge: clauses, invariants and theorems say what must hold",
            ),
            2 => (
                "Prove",
                "証す",
                "Each pledge becomes obligations, and a kernel accepts a proof of every one",
            ),
            _ => (
                "Seal",
                "封ず",
                "Nothing unproved is sealed: a specified contract with an open obligation does not build",
            ),
        };
        Self {
            index,
            title,
            verb,
            meaning,
            progress,
            detail,
        }
    }

    fn empty() -> [Self; 4] {
        [
            "Kotodama, nothing else",
            "requires, ensures, invariant",
            "No outside tools",
            "Only what is proved",
        ]
        .map(str::to_owned)
        .into_iter()
        .enumerate()
        .map(|(index, detail)| Self::new(index, Progress::Waiting, detail))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|_| unreachable!("four stages"))
    }
}

/// Top and bottom of a cloth's dye, and the ink that reads on it.
fn cloth(progress: Progress, palette: &Palette, dark: bool) -> (Color32, Color32, Color32) {
    let rgb = Color32::from_rgb;
    match (progress, dark) {
        (Progress::Done, false) => (rgb(180, 38, 92), rgb(204, 56, 110), Color32::WHITE),
        (Progress::Done, true) => (rgb(116, 34, 72), rgb(150, 50, 96), rgb(255, 236, 243)),
        (Progress::Active, false) => (rgb(128, 82, 6), rgb(150, 100, 14), Color32::WHITE),
        (Progress::Active, true) => (rgb(94, 68, 20), rgb(118, 86, 28), rgb(255, 244, 220)),
        (Progress::Broken, false) => (rgb(176, 20, 32), rgb(204, 34, 44), Color32::WHITE),
        (Progress::Broken, true) => (rgb(122, 24, 34), rgb(154, 36, 46), rgb(255, 234, 234)),
        (Progress::Waiting, _) => (
            palette.surface,
            brush::mix(palette.surface, palette.inset, 0.8),
            palette.muted,
        ),
    }
}

/// One hanging cloth with its kana; returns the ink for its text.
fn paint_cloth(
    mesh: &mut Mesh,
    place: Rect,
    stage: &Stage,
    palette: &Palette,
    dark: bool,
    wave: Option<f32>,
) -> Color32 {
    let (top, bottom, ink) = cloth(stage.progress, palette, dark);
    #[allow(clippy::cast_precision_loss)]
    let phase = stage.index as f32 * 0.9;
    // The cloths swing once when something changed, and hang still afterwards.
    let swing = wave.map_or(0.0, |elapsed| {
        7.0 * (-2.2 * elapsed).exp() * (7.0 * elapsed - phase).sin()
    });
    let columns = 24_u8;
    let hem = |t: f32| place.bottom() - 3.0 + 1.8 * (t * 9.0 + phase * 2.0).sin();
    let base = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
    for step in 0..=columns {
        let t = f32::from(step) / f32::from(columns);
        let x = place.left() + place.width() * t;
        // Soft vertical folds.
        let fold = 0.5 + 0.5 * (t * 15.0 + phase).sin();
        let shade = |color: Color32, depth: f32| {
            let dim = if stage.progress == Progress::Waiting {
                0.025
            } else {
                0.10
            };
            brush::mix(color, Color32::BLACK, fold * dim * depth)
        };
        let foot = Pos2::new(x + swing, hem(t));
        mesh.colored_vertex(Pos2::new(x, place.top()), shade(top, 0.4));
        mesh.colored_vertex(foot, shade(bottom, 1.0));
        // A feathered hem.
        mesh.colored_vertex(foot + Vec2::new(0.0, 1.0), Color32::TRANSPARENT);
    }
    for step in 0..u32::from(columns) {
        let row = base + step * 3;
        for lane in 0..2 {
            let (a, b) = (row + lane, row + lane + 1);
            mesh.add_triangle(a, b, a + 3);
            mesh.add_triangle(b, b + 3, a + 3);
        }
    }
    if stage.progress == Progress::Waiting {
        let mut outline = vec![place.right_top(), place.left_top()];
        outline.extend((0..=columns).map(|step| {
            let t = f32::from(step) / f32::from(columns);
            Pos2::new(place.left() + place.width() * t + swing, hem(t))
        }));
        outline.push(place.right_top());
        let ink = outline
            .into_iter()
            .map(|at| brush::Ink {
                at,
                half: 0.35,
                color: palette.border,
            })
            .collect::<Vec<_>>();
        brush::stroke(mesh, &ink, false);
    }
    // Loops over the pole.
    for t in [0.10_f32, 0.5, 0.90] {
        let x = place.left() + place.width() * t;
        let strap = Rect::from_center_size(Pos2::new(x, place.top() - 3.5), Vec2::new(9.0, 9.0));
        mesh.add_colored_rect(
            strap,
            if stage.progress == Progress::Waiting {
                brush::mix(palette.border, palette.faint, 0.25)
            } else {
                top
            },
        );
    }
    let crest = Rect::from_center_size(
        Pos2::new(place.left() + 34.0 + swing * 0.5, place.center().y),
        Vec2::splat(44.0),
    );
    let kana_ink = if stage.progress == Progress::Waiting {
        palette.faint
    } else {
        ink
    };
    brush::kana(mesh, crest, Kana::ALL[stage.index.min(3)], kana_ink);
    ink
}

impl ProofsView {
    fn stages(&self) -> [Stage; 4] {
        let Some(volume) = self.current() else {
            return Stage::empty();
        };
        let report = volume.report();
        let totals = report.totals;
        if totals.all() == 0 && self.run.is_none() {
            return Stage::empty();
        }
        let write = if volume.catalog() {
            match (report.subject.covered, report.subject.registered) {
                (Some(covered), Some(registered)) if covered == registered => {
                    format!("{} instructions modelled", grouped_u64(registered))
                }
                (Some(covered), Some(registered)) => format!(
                    "{} of {} modelled",
                    grouped_u64(covered),
                    grouped_u64(registered)
                ),
                _ => format!("{} models", grouped(report.units.len())),
            }
        } else {
            report.subject.source.as_deref().map_or_else(
                || report.subject.name.clone(),
                |source| file_name(Path::new(source)),
            )
        };
        let pledge = if volume.catalog() {
            format!("{} theorems stated", grouped(volume.distinct))
        } else if volume.safety.all() > 0 {
            format!(
                "{} pledges, {} safety",
                grouped(volume.pledges.all()),
                grouped(volume.safety.all())
            )
        } else {
            format!("{} pledges", grouped(volume.pledges.all()))
        };
        let (proved, prove) = if let Some(run) = &self.run {
            (Progress::Active, format!("Proving {}", run.name))
        } else {
            let state = if totals.refuted > 0 {
                Progress::Broken
            } else if totals.open() > 0 {
                Progress::Active
            } else {
                Progress::Done
            };
            (
                state,
                format!("{} of {}", grouped(totals.proved), grouped(totals.all())),
            )
        };
        let (sealed, seal) = if self.run.is_some() {
            (Progress::Waiting, "Waiting for the proof".to_owned())
        } else if let Some(warning) = volume.source_state.warning() {
            (Progress::Broken, warning.to_owned())
        } else if report.is_sealed() {
            let label = if volume.vouched() {
                "Sealed"
            } else {
                "Sealed by the report"
            };
            (Progress::Done, label.to_owned())
        } else if totals.open() > 0 {
            (
                Progress::Waiting,
                format!("{} still open", grouped(totals.open())),
            )
        } else {
            (
                Progress::Broken,
                report.seal_blocker().unwrap_or_default().to_owned(),
            )
        };
        [
            Stage::new(0, Progress::Done, write),
            Stage::new(1, Progress::Done, pledge),
            Stage::new(2, proved, prove),
            Stage::new(3, sealed, seal),
        ]
    }

    /// A noren of four cloths, the way into the page: each names one stage and its state.
    pub(super) fn noren(&self, ui: &mut Ui, wave: Option<f32>) {
        let palette = widgets::palette(ui);
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let width = ui.available_width();
        let columns: usize = if width < 620.0 { 2 } else { 4 };
        let stages = self.stages();
        let japanese =
            ui.fonts_mut(|fonts| fonts.has_glyphs(&FontId::proportional(14.0), "書誓証封くうすず"));
        for row in stages.chunks(columns) {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 92.0), Sense::hover());
            let painter = ui.painter_at(rect.expand2(Vec2::new(8.0, 8.0)));
            let mut mesh = Mesh::default();
            // The pole, with its two end caps.
            let pole = rect.top() + 7.0;
            let wood = if dark {
                Color32::from_rgb(122, 92, 84)
            } else {
                Color32::from_rgb(168, 126, 92)
            };
            brush::stroke(
                &mut mesh,
                &[(rect.left() + 3.0, pole), (rect.right() - 3.0, pole)].map(|(x, y)| brush::Ink {
                    at: Pos2::new(x, y),
                    half: 2.4,
                    color: wood,
                }),
                true,
            );
            for x in [rect.left() + 3.0, rect.right() - 3.0] {
                brush::disc(&mut mesh, Pos2::new(x, pole), 4.4, wood);
            }
            let gap = 5.0;
            #[allow(clippy::cast_precision_loss)]
            let cloth = (width - 24.0 - gap * (columns - 1) as f32) / columns as f32;
            let mut texts = Vec::new();
            for (index, stage) in row.iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let left = rect.left() + 12.0 + index as f32 * (cloth + gap);
                let place = Rect::from_min_max(
                    Pos2::new(left, pole + 4.0),
                    Pos2::new(left + cloth, rect.bottom() - 2.0),
                );
                let ink = paint_cloth(&mut mesh, place, stage, palette, dark, wave);
                texts.push((place, ink));
            }
            painter.add(Shape::mesh(mesh));
            for (stage, (place, ink)) in row.iter().zip(texts) {
                let left = place.left() + 62.0;
                let room = (place.right() - 10.0 - left).max(10.0);
                let line = |text: String, size: f32, color: Color32| {
                    let mut job =
                        LayoutJob::simple_singleline(text, FontId::proportional(size), color);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                    ui.fonts_mut(|fonts| fonts.layout_job(job))
                };
                let title = line(stage.title.to_owned(), 16.0, ink);
                let detail = line(stage.detail.clone(), 12.0, ink);
                let middle = place.center().y + 1.0;
                let top = middle - title.size().y;
                let after = left + title.size().x + 9.0;
                painter.galley(Pos2::new(left, top), title, ink);
                painter.galley(Pos2::new(left, middle + 2.0), detail, ink);
                if japanese {
                    let verb = line(stage.verb.to_owned(), 13.0, ink.gamma_multiply(0.72));
                    // Kanji are drawn high in the fallback font; stand them on the same line.
                    painter.galley(Pos2::new(after, top + 5.5), verb, ink);
                }
                let response = ui.interact(
                    place,
                    ui.scope_id().with(("proof-stage", stage.index)),
                    Sense::hover(),
                );
                response.widget_info(|| {
                    WidgetInfo::labeled(
                        Role::Label,
                        true,
                        format!("{}: {}", stage.title, stage.detail),
                    )
                });
                response.on_hover_text(stage.meaning);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::{DARK, LIGHT};

    fn luminance(color: Color32) -> f32 {
        let channel = |value: u8| {
            let value = f32::from(value) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_cloth_is_readable_in_both_themes() {
        for (palette, dark) in [(&LIGHT, false), (&DARK, true)] {
            for progress in [
                Progress::Waiting,
                Progress::Active,
                Progress::Done,
                Progress::Broken,
            ] {
                let (top, bottom, ink) = cloth(progress, palette, dark);
                for dye in [top, bottom] {
                    assert!(contrast(dye, ink) >= 4.5, "{progress:?} dark={dark}");
                }
            }
        }
    }

    #[test]
    fn stages_follow_the_report() {
        use crate::gui::proofs::{ProofsView, samples};
        let progress = |proof| {
            let mut view = ProofsView::default();
            view.install(proof);
            view.stages().map(|stage| stage.progress)
        };
        assert_eq!(
            progress(samples::open("savings.proof.json")),
            [Progress::Done; 4]
        );
        assert_eq!(
            progress(samples::open("auction.proof.json")),
            [
                Progress::Done,
                Progress::Done,
                Progress::Broken,
                Progress::Waiting
            ]
        );
        assert_eq!(
            Stage::empty().map(|stage| stage.progress),
            [Progress::Waiting; 4]
        );
        assert!(Stage::empty().iter().all(|stage| !stage.meaning.is_empty()));
    }

    #[test]
    fn petals_stand_out_from_their_ground() {
        use crate::gui::proofs::garden::Petals;
        use mochi_core::proofs::ProofStatus;
        for (palette, ground) in [
            (&LIGHT, Color32::from_rgb(254, 249, 248)),
            (&DARK, Color32::from_rgb(24, 19, 33)),
        ] {
            for status in ProofStatus::ALL {
                let (color, _) = Petals::legend(palette, status);
                assert!(contrast(color, ground) >= 3.0, "{status}");
            }
        }
    }
}
