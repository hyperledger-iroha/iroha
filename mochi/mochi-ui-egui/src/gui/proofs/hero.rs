//! The hero: ensō, mascot, counter and seal beside the garden and its legend.

use super::{
    Canvas, Filter, ProofsView, Volume, WIDE, brush,
    garden::{self, Layout, Petals},
    source,
    words::{self, grouped},
};
use crate::gui::{
    brand::{self, Brand, Mood},
    theme::{CARD_RADIUS, Palette},
    widgets,
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout as Flow, Margin, Mesh, Pos2, Rect,
    RichText, Role, Sense, Shape, Stroke, Ui, UiBuilder, Vec2, WidgetInfo, text::LayoutJob,
};
use mochi_core::proofs::{ProofReport, ProofStatus, ProofTotals};
use std::sync::Arc;

/// Width of the column with the circle and the counts.
const TALLY: f32 = 228.0;
/// Ground of the garden in the dark theme.
const NIGHT: Color32 = Color32::from_rgb(24, 19, 33);
/// Height of the legend and filter rows below the garden.
const LEGEND: f32 = 78.0;

impl ProofsView {
    pub(super) fn hero(&mut self, ui: &mut Ui, brand: Option<&Brand>, wave: Option<f32>) {
        let wide = ui.available_width() >= WIDE;
        widgets::card(ui, |ui| {
            if wide {
                ui.horizontal_top(|ui| {
                    let tally = ui.allocate_ui_with_layout(
                        Vec2::new(TALLY, 0.0),
                        Flow::top_down(Align::Center),
                        |ui| {
                            ui.set_width(TALLY);
                            self.tally(ui, brand, wave);
                        },
                    );
                    // The garden and its two rows of controls end where the counts do.
                    let height = (tally.response.rect.height() - LEGEND).clamp(340.0, 470.0);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        self.garden(ui, height, true, wave);
                        self.legend(ui, false);
                    });
                });
            } else {
                ui.horizontal_top(|ui| {
                    self.ring(ui, brand, wave, 138.0);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_space(14.0);
                        self.counter(ui, 36.0);
                        ui.add_space(4.0);
                        let (_, words) = self.mood();
                        widgets::hint(ui, &words);
                    });
                });
                self.garden(ui, 360.0, false, wave);
                self.legend(ui, true);
            }
        });
    }

    fn mood(&self) -> (Mood, String) {
        if self.run.is_some() {
            return (Mood::Excited, "Proving… one petal at a time.".to_owned());
        }
        let Some(volume) = self.current() else {
            return (Mood::Curious, "Nothing to prove yet.".to_owned());
        };
        let totals = volume.report().totals;
        if totals.all() == 0 {
            return (
                Mood::Curious,
                "Pledge something, and I'll prove it.".to_owned(),
            );
        }
        if let Some(warning) = volume.source_state.warning() {
            return (Mood::Curious, warning.to_owned());
        }
        if totals.refuted > 0 {
            let broken = if volume.catalog() {
                "theorem"
            } else {
                "pledge"
            };
            let many = if totals.refuted == 1 {
                format!("One {broken} breaks.")
            } else {
                format!("{} {broken}s break.", grouped(totals.refuted))
            };
            let shown = volume
                .report()
                .units
                .iter()
                .flat_map(|unit| &unit.obligations)
                .any(|obligation| !obligation.counterexample.is_empty());
            return if shown {
                (Mood::Dizzy, format!("{many} I found the values."))
            } else {
                (Mood::Dizzy, many)
            };
        }
        if totals.open() > 0 {
            let many = if totals.open() == 1 {
                "One petal has".to_owned()
            } else {
                format!("{} petals have", grouped(totals.open()))
            };
            return (Mood::Curious, format!("{many} not opened yet."));
        }
        if volume.seal_blocker().is_none() && volume.vouched() {
            (Mood::Happy, "All obligations proved. Sealed!".to_owned())
        } else if volume.seal_blocker().is_none() {
            (Mood::Happy, "Every petal is reported proved.".to_owned())
        } else {
            (
                Mood::Curious,
                volume.seal_blocker().unwrap_or_default().to_owned(),
            )
        }
    }

    /// Ensō, mascot, counter, what the count means, and the obligations by kind.
    fn tally(&mut self, ui: &mut Ui, brand: Option<&Brand>, wave: Option<f32>) {
        let palette = widgets::palette(ui);
        self.ring(ui, brand, wave, 196.0);
        ui.add_space(4.0);
        self.counter(ui, 42.0);
        ui.add_space(6.0);
        let (_, words) = self.mood();
        brand::speech_bubble(ui, &words, palette.inset, palette.muted);
        ui.add_space(10.0);
        self.kinds(ui);
    }

    /// Obligations by kind, each row a filter with its proved share.
    fn kinds(&mut self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let Some(volume) = self.shelf.get(self.current) else {
            return;
        };
        ui.spacing_mut().item_spacing.y = 1.0;
        for (kind, totals) in &volume.kinds {
            let selected = self.filter.kind.as_ref() == Some(kind);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
            if selected || response.hovered() || response.has_focus() {
                let fill = if selected {
                    palette.sakura_soft
                } else {
                    palette.inset
                };
                ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
            }
            let inner = rect.shrink2(Vec2::new(8.0, 0.0));
            let painter = ui.painter();
            painter.text(
                inner.left_center() - Vec2::new(0.0, 2.0),
                Align2::LEFT_CENTER,
                kind,
                FontId::proportional(12.5),
                palette.text,
            );
            painter.text(
                inner.right_center() - Vec2::new(0.0, 2.0),
                Align2::RIGHT_CENTER,
                if totals.open() == 0 {
                    grouped(totals.all())
                } else {
                    format!("{}/{}", grouped(totals.proved), grouped(totals.all()))
                },
                FontId::proportional(12.0),
                if totals.refuted > 0 {
                    palette.aka
                } else if totals.open() > 0 {
                    palette.kinako
                } else {
                    palette.muted
                },
            );
            let track = Rect::from_min_max(
                Pos2::new(inner.left(), rect.bottom() - 4.0),
                Pos2::new(inner.right(), rect.bottom() - 2.0),
            );
            painter.rect_filled(track, CornerRadius::same(1), palette.border);
            let mut proved = track;
            proved.set_width(track.width() * share(*totals));
            painter.rect_filled(proved, CornerRadius::same(1), palette.sakura);
            response.widget_info(|| {
                let label = format!("{kind}: {} of {} proved", totals.proved, totals.all());
                WidgetInfo::selected(Role::Button, true, selected, label)
            });
            let response = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(words::kind_meaning(kind));
            if response.clicked() {
                self.filter.kind = (!selected).then(|| kind.clone());
            }
        }
    }

    fn ring(&mut self, ui: &mut Ui, brand: Option<&Brand>, wave: Option<f32>, size: f32) {
        let palette = widgets::palette(ui);
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let (mood, words) = self.mood();
        let totals = self
            .current()
            .map(|volume| volume.report().totals)
            .unwrap_or_default();
        let sealed = self.run.is_none()
            && self
                .current()
                .is_some_and(|volume| volume.seal_blocker().is_none());
        let share = share(totals);
        let shown = wave.map_or(share, |elapsed| {
            let t = (elapsed / garden::BLOOM_SECONDS).clamp(0.0, 1.0);
            share * (1.0 - (1.0 - t).powi(3))
        });
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let mut mesh = Mesh::default();
        let ink = if dark {
            [
                Color32::from_rgb(255, 128, 172),
                Color32::from_rgb(214, 92, 148),
            ]
        } else {
            [
                Color32::from_rgb(190, 42, 98),
                Color32::from_rgb(228, 110, 154),
            ]
        };
        brush::enso(
            &mut mesh,
            rect.center(),
            size * 0.43,
            shown,
            ink,
            palette.faint.gamma_multiply(0.55),
        );
        ui.painter().add(Shape::mesh(mesh));
        let inside = Rect::from_center_size(
            rect.center() - Vec2::new(0.0, size * 0.015),
            Vec2::splat(size * 0.58),
        );
        // A child of its own, so the circle keeps the room it allocated.
        let mut middle = ui.new_child(UiBuilder::new().max_rect(inside));
        brand::mascot_saying(&mut middle, brand, inside.width(), mood, &words);
        // The seal presses onto the open end of the circle once everything is proved.
        let stamped = match wave {
            _ if !sealed => None,
            Some(elapsed) if elapsed < garden::BLOOM_SECONDS => None,
            Some(elapsed) => Some(brush::stamp(elapsed - garden::BLOOM_SECONDS)),
            None => Some(brush::stamp(-1.0)),
        };
        if totals.all() > 0 {
            let mut mesh = Mesh::default();
            let seal = size * 0.27;
            let center = rect.right_bottom() - Vec2::new(seal * 0.66, seal * 0.66);
            if stamped.is_some() {
                // Paper under the seal keeps the brush circle from showing through it.
                brush::disc(&mut mesh, center, seal * 0.80, palette.surface);
            } else {
                brush::disc(
                    &mut mesh,
                    center,
                    seal * 0.80,
                    palette.surface.gamma_multiply(0.9),
                );
            }
            let vouched = self.current().is_some_and(Volume::vouched);
            brush::seal(
                &mut mesh,
                center,
                seal,
                if vouched {
                    brush::SealFace::White
                } else {
                    brush::SealFace::Red
                },
                stamped,
                Color32::from_rgb(255, 246, 240),
                palette.faint,
            );
            ui.painter().add(Shape::mesh(mesh));
            let place = Rect::from_center_size(center, Vec2::splat(seal));
            let response = ui.interact(place, ui.scope_id().with("proof-seal"), Sense::hover());
            let meaning = if sealed && vouched {
                "Sealed: every obligation in this report is proved"
            } else if sealed {
                "Sealed by the report: it says every obligation is proved, and Mochi did not re-check it"
            } else {
                self.current()
                    .and_then(Volume::seal_blocker)
                    .unwrap_or("Waiting for the proof")
            };
            response.widget_info(|| WidgetInfo::labeled(Role::Label, true, meaning));
            response.on_hover_text(meaning);
        }
    }

    fn counter(&self, ui: &mut Ui, size: f32) {
        let palette = widgets::palette(ui);
        let Some(volume) = self.current() else {
            return;
        };
        let totals = volume.report().totals;
        let moving = ui.style().animation_time > 0.0;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let proved = if moving {
            ui.ctx()
                .animate_value_with_time(
                    egui::Id::unique("proof-counter"),
                    totals.proved as f32,
                    0.9,
                )
                .round()
                .max(0.0) as usize
        } else {
            totals.proved
        };
        // Both numbers stand on one baseline whatever their fonts' line heights are.
        let layout = |text: String, size: f32, color: Color32| {
            ui.painter()
                .layout_no_wrap(text, FontId::proportional(size), color)
        };
        let count = layout(grouped(proved), size, palette.text);
        let all = layout(
            format!("/ {}", grouped(totals.all())),
            size * 0.46,
            palette.muted,
        );
        let baseline = |galley: &egui::Galley| {
            galley.rows.first().map_or(0.0, |row| {
                row.pos.y + row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y)
            })
        };
        let gap = size * 0.16;
        let wide = Vec2::new(count.size().x + gap + all.size().x, count.size().y);
        let (rect, response) = ui.allocate_exact_size(wide, Sense::hover());
        let drop = baseline(&count) - baseline(&all);
        let after = rect.min + Vec2::new(count.size().x + gap, drop);
        let label = format!("{} of {} proved", totals.proved, totals.all());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label.clone()));
        ui.painter().galley(rect.min, count, palette.text);
        ui.painter().galley(after, all, palette.muted);
        let (line, detail) = words::provenance(volume);
        ui.add(
            egui::Label::new(RichText::new(line).size(12.5).color(palette.muted))
                .wrap()
                .halign(ui.layout().horizontal_align()),
        )
        .on_hover_text(detail);
    }

    // ---- the garden ---------------------------------------------------------------------

    /// Plan, paint and read the garden. `fill` keeps the panel at least `height` tall.
    fn garden(&mut self, ui: &mut Ui, height: f32, fill: bool, wave: Option<f32>) {
        let palette = widgets::palette(ui);
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let width = ui.available_width();
        let running = self.run.is_some();
        let Some(volume) = self.shelf.get(self.current) else {
            return;
        };
        let report = volume.report();
        #[allow(clippy::cast_possible_truncation)]
        let (w, h) = (width.round() as i32, height.round() as i32);
        let plan = (volume.revision, w, h);
        let canvas = &mut self.canvas;
        if canvas.planned != Some(plan) {
            canvas.layout = Layout::plan(report, width, height);
            canvas.planned = Some(plan);
            canvas.painted = None;
        }
        let empty = report.totals.all() == 0;
        let tall = if empty || fill {
            canvas.layout.size.y.max(height)
        } else {
            canvas.layout.size.y
        };
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, tall), Sense::click());
        canvas.id = Some(response.id);
        if !ui.is_rect_visible(rect) {
            return;
        }
        let painter = ui.painter_at(rect);
        let ground = if dark {
            NIGHT
        } else {
            Color32::from_rgb(254, 249, 248)
        };
        painter.rect_filled(rect, CornerRadius::same(CARD_RADIUS), ground);
        let origin = rect.min.to_vec2() + Vec2::new(0.0, (tall - canvas.layout.size.y) / 2.0);
        let colors = Petals::new(palette, dark);
        let key = (volume.revision, w, h, dark, canvas.filter_revision);
        if wave.is_some() || canvas.painted != Some(key) {
            let mut mesh = Mesh::default();
            paint_ground(&mut mesh, rect, palette, dark);
            let bloom = wave.filter(|elapsed| *elapsed < garden::BLOOM_SECONDS);
            let lit = &canvas.lit;
            canvas.layout.paint(
                &mut mesh,
                origin,
                report,
                &colors,
                &|tile| lit.get(tile).copied().unwrap_or(false),
                bloom,
            );
            canvas.mesh = Arc::new(mesh);
            canvas.origin = origin;
            canvas.painted = Some(key);
        } else if canvas.origin != origin {
            Arc::make_mut(&mut canvas.mesh).translate(origin - canvas.origin);
            canvas.origin = origin;
        }
        painter.add(Shape::Mesh(Arc::clone(&canvas.mesh)));
        painter.rect_stroke(
            rect,
            CornerRadius::same(CARD_RADIUS),
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );
        if empty {
            let mut mesh = Mesh::default();
            let bough = Rect::from_min_max(
                Pos2::new(rect.left(), rect.center().y - 74.0),
                Pos2::new(rect.right() - rect.width() * 0.16, rect.center().y + 46.0),
            );
            garden::winter(&mut mesh, bough, &colors);
            painter.add(Shape::mesh(mesh));
            let (title, hint) = if running {
                (
                    "Proving…",
                    "The buds open as soon as every obligation is decided",
                )
            } else {
                (
                    "Waiting for the flowers",
                    "Open a .ko in Contracts to prove it, or drop a .proof.json",
                )
            };
            for (below, text, size, color) in [
                (52.0, title, 18.0, palette.text),
                (78.0, hint, 13.0, palette.muted),
            ] {
                painter.text(
                    rect.center() + Vec2::new(0.0, below),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(size),
                    color,
                );
            }
            response.widget_info(|| WidgetInfo::labeled(Role::Image, true, title));
            return;
        }
        paint_names(&painter, ui, palette, canvas, report, origin);
        let hovered = response
            .hover_pos()
            .and_then(|pointer| canvas.layout.tile_at(pointer - origin))
            .filter(|&tile| canvas.lit.get(tile).copied().unwrap_or(false));
        let outline = |tile: usize, color: Color32, width: f32| {
            let points = canvas
                .layout
                .outline(tile)
                .into_iter()
                .map(|point| point + origin)
                .collect::<Vec<_>>();
            painter.add(Shape::closed_line(points, Stroke::new(width, color)));
        };
        if let Some(tile) = self.selected {
            if let Some(blossom) = canvas
                .layout
                .blossom_of(tile)
                .filter(|_| !canvas.layout.named)
            {
                painter.circle_stroke(
                    blossom.center + origin,
                    blossom.radius * 1.12,
                    Stroke::new(1.2, palette.text.gamma_multiply(0.55)),
                );
            }
            let width = canvas
                .layout
                .blossom_of(tile)
                .map_or(2.0, |blossom| (blossom.radius * 0.07).clamp(1.2, 2.0));
            outline(tile, ground, width * 2.0);
            outline(tile, palette.text, width);
        }
        if let Some(tile) = hovered.filter(|tile| Some(*tile) != self.selected) {
            outline(tile, palette.text.gamma_multiply(0.8), 1.5);
        }
        if response.clicked() {
            response.request_focus();
            if let Some(tile) = hovered {
                self.selected = Some(tile);
                self.follow = true;
            }
        }
        if response.double_clicked() && hovered.is_some() {
            self.reveal = true;
        }
        if response.has_focus() {
            // Arrow keys move between petals instead of leaving the garden.
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            painter.rect_stroke(
                rect.shrink(2.0),
                CornerRadius::same(CARD_RADIUS - 2),
                Stroke::new(2.0, palette.sakura),
                egui::StrokeKind::Inside,
            );
        }
        let summary = words::garden_summary(volume, self.selected);
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, summary.clone()));
        let response = if hovered.is_some() {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        if let Some(place) = hovered.and_then(|tile| volume.tiles.get(tile).copied()) {
            response.on_hover_ui_at_pointer(|ui| tooltip(ui, volume, place));
        }
    }

    /// Status legend that also filters, then search, kind and failure navigation.
    fn legend(&mut self, ui: &mut Ui, kinds: bool) {
        let palette = widgets::palette(ui);
        let Some(volume) = self.shelf.get(self.current) else {
            return;
        };
        let totals = volume.report().totals;
        let catalog = volume.catalog();
        let families = volume.families.clone();
        let offered = volume
            .kinds
            .iter()
            .map(|(kind, _)| kind.clone())
            .collect::<Vec<_>>();
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
            for status in ProofStatus::ALL {
                let selected = self.filter.status == Some(status);
                if status_chip(ui, status, totals.of(status), selected).clicked() {
                    self.filter.status = (!selected).then_some(status);
                }
            }
        });
        if totals.all() == 0 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("Search statements  /")
                    .desired_width(172.0)
                    .margin(Margin::symmetric(10, 5)),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            choice(
                ui,
                "proof-family",
                if catalog {
                    "All families"
                } else {
                    "All functions"
                },
                &families,
                &mut self.filter.family,
            );
            if kinds {
                choice(
                    ui,
                    "proof-kind",
                    "All kinds",
                    &offered,
                    &mut self.filter.kind,
                );
            }
            if !self.filter.is_empty() {
                let label = format!("Clear · {} shown", grouped(self.canvas.matches.len()));
                if ui
                    .add(egui::Button::new(RichText::new(label).color(palette.muted)))
                    .clicked()
                {
                    self.filter = Filter::default();
                }
            }
            if totals.open() > 0 {
                let (fg, bg) = if totals.refuted > 0 {
                    (palette.aka, palette.aka_soft)
                } else {
                    (palette.kinako, palette.kinako_soft)
                };
                let mut step = None;
                for (label, tip, forward) in [
                    (
                        "Previous open",
                        "Previous obligation that is not proved (P)",
                        false,
                    ),
                    ("Next open", "Next obligation that is not proved (N)", true),
                ] {
                    let button =
                        widgets::tonal_button(label, fg, bg).min_size(Vec2::new(0.0, 28.0));
                    if ui.add(button).on_hover_text(tip).clicked() {
                        step = Some(forward);
                    }
                }
                if let Some(forward) = step {
                    self.step_open(forward);
                }
            }
        });
    }
}

/// Ground of the garden: rice paper by day, a moonlit night in the dark theme, with asanoha.
fn paint_ground(mesh: &mut Mesh, rect: Rect, palette: &Palette, dark: bool) {
    let inside = rect.shrink(8.0);
    let reach = rect.size().length() * 0.62;
    if dark {
        let moon = rect.right_top() + Vec2::new(-92.0, 82.0);
        let halo = Color32::from_rgba_unmultiplied(255, 190, 222, 22);
        brush::glow(
            mesh,
            moon,
            (rect.height() * 0.5).min(230.0),
            halo,
            Color32::TRANSPARENT,
        );
        let cream = Color32::from_rgb(255, 226, 214);
        let face = brush::mix(NIGHT, cream, 0.13);
        brush::glow(mesh, moon, 46.0, face, brush::mix(NIGHT, cream, 0.18));
        brush::asanoha(
            mesh,
            inside,
            46.0,
            inside.left_bottom(),
            reach,
            palette.fuji.gamma_multiply(0.22),
        );
    } else {
        let sun = rect.right_top() + Vec2::new(-rect.width() * 0.16, rect.height() * 0.22);
        brush::glow(
            mesh,
            sun,
            rect.height() * 0.5,
            Color32::from_rgba_unmultiplied(255, 198, 216, 70),
            Color32::TRANSPARENT,
        );
        brush::asanoha(
            mesh,
            inside,
            46.0,
            inside.right_top(),
            reach,
            palette.sakura.gamma_multiply(0.26),
        );
    }
}

/// Family names above their beds, or function names below their blossoms.
fn paint_names(
    painter: &egui::Painter,
    ui: &Ui,
    palette: &Palette,
    canvas: &Canvas,
    report: &ProofReport,
    origin: Vec2,
) {
    let line = |text: String, size: f32, color: Color32, room: f32| {
        let mut job = LayoutJob::simple_singleline(text, FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    if canvas.layout.named {
        for blossom in &canvas.layout.blossoms {
            let unit = &report.units[blossom.unit];
            let totals = unit.totals();
            let room = blossom.radius * 2.5;
            let name = line(unit.name.clone(), 13.0, palette.text, room);
            let color = if totals.refuted > 0 {
                palette.aka
            } else if totals.open() > 0 {
                palette.kinako
            } else {
                palette.muted
            };
            let count = line(
                if unit.kind == unit.name {
                    format!("{}/{}", totals.proved, totals.all())
                } else {
                    format!("{} · {}/{}", unit.kind, totals.proved, totals.all())
                },
                11.5,
                color,
                room,
            );
            let top = blossom.center + origin + Vec2::new(0.0, blossom.radius * 1.16 + 2.0);
            let (name_height, half) = (name.size().y, name.size().x / 2.0);
            painter.galley(top - Vec2::new(half, 0.0), name, palette.text);
            let half = count.size().x / 2.0;
            painter.galley(top + Vec2::new(-half, name_height), count, color);
        }
        return;
    }
    for bed in &canvas.layout.beds {
        let at = bed.area.min + origin;
        let count = format!(
            "{}/{}",
            grouped(bed.totals.proved),
            grouped(bed.totals.all())
        );
        let color = if bed.totals.refuted > 0 {
            palette.aka
        } else if bed.totals.open() > 0 {
            palette.kinako
        } else {
            palette.muted
        };
        let count = line(count, 11.5, color, 120.0);
        let room = bed.area.width() - count.size().x - 12.0;
        let name = line(bed.label.clone(), 13.0, palette.text, room);
        let baseline = at.y + 2.0;
        let width = name.size().x;
        let lift = name.size().y - count.size().y;
        painter.galley(Pos2::new(at.x, baseline), name, palette.text);
        painter.galley(
            Pos2::new(at.x + width + 7.0, baseline + lift - 0.5),
            count,
            color,
        );
    }
}

/// The hovered petal within its blossom, with its full statement, checker and axioms.
fn tooltip(ui: &mut Ui, volume: &Volume, (unit, index): (usize, usize)) {
    let palette = widgets::palette(ui);
    let dark = ui.ctx().theme() == egui::Theme::Dark;
    let report = volume.report();
    let Some((entry, obligation)) = report.obligation(unit, index) else {
        return;
    };
    ui.set_max_width(480.0);
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(74.0), Sense::hover());
        let mut mesh = Mesh::default();
        garden::portrait(
            &mut mesh,
            rect,
            report,
            unit,
            index,
            &Petals::new(palette, dark),
        );
        ui.painter().add(Shape::mesh(mesh));
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.set_max_width(390.0);
            let (fg, _) = Petals::legend(palette, obligation.status);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(words::status_word(obligation.status))
                        .strong()
                        .color(fg),
                );
                ui.label(RichText::new(&obligation.kind).color(palette.muted));
                ui.label(RichText::new(&entry.name).monospace().color(palette.text));
            });
            for line in obligation.title.lines().take(40) {
                let mut job = source::line_job(palette, volume.language(), line, None, 12.5);
                job.wrap.max_width = 380.0;
                ui.label(job);
            }
            if let Some((name, value)) = obligation.counterexample.first() {
                ui.label(
                    RichText::new(format!(
                        "breaks at {name} = {}",
                        widgets::short_middle(value, 14)
                    ))
                    .size(12.0)
                    .color(palette.aka),
                );
            }
            ui.label(
                RichText::new(words::evidence_line(volume, obligation))
                    .size(12.0)
                    .color(palette.muted),
            );
        });
    });
}

/// A legend entry that filters: the petal's shape, its count and its name.
fn status_chip(ui: &mut Ui, status: ProofStatus, count: usize, selected: bool) -> egui::Response {
    let palette = widgets::palette(ui);
    let dark = ui.ctx().theme() == egui::Theme::Dark;
    let (fg, bg) = Petals::legend(palette, status);
    let label = if count == 0 {
        format!("{}: none", words::status_word(status))
    } else {
        format!("{} {}", grouped(count), status.name())
    };
    let color = if count == 0 {
        palette.muted
    } else {
        palette.text
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.clone(), FontId::proportional(13.0), color);
    let size = Vec2::new(galley.size().x + 40.0, 28.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if selected || (response.hovered() && count > 0) {
        bg
    } else {
        palette.inset
    };
    let edge = if selected {
        Stroke::new(1.5, fg)
    } else if response.has_focus() {
        Stroke::new(1.5, palette.sakura)
    } else {
        Stroke::NONE
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(14),
        fill,
        edge,
        egui::StrokeKind::Inside,
    );
    let mut mesh = Mesh::default();
    let petal =
        Rect::from_center_size(rect.left_center() + Vec2::new(17.0, 0.0), Vec2::splat(17.0));
    garden::emblem(&mut mesh, petal, status, &Petals::new(palette, dark));
    ui.painter().add(Shape::mesh(mesh));
    let at = Pos2::new(rect.left() + 29.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label.clone()));
    response
        .on_hover_text(match status {
            ProofStatus::Proved => "Open petals: a proof was accepted. Click to show only these",
            ProofStatus::Refuted => {
                "Torn petals: concrete values break the statement. Click to show only these"
            }
            ProofStatus::Unknown => {
                "Closed buds: neither a proof nor a counterexample was found. Click to show only these"
            }
            ProofStatus::Unsupported => {
                "Outlined petals: the verifier does not model this construct. Click to show only these"
            }
        })
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn choice(ui: &mut Ui, id: &str, all: &str, options: &[String], value: &mut Option<String>) {
    if options.len() < 2 {
        return;
    }
    egui::ComboBox::from_id_salt(id)
        .width(118.0)
        .selected_text(widgets::short_middle(value.as_deref().unwrap_or(all), 9))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, all);
            for option in options {
                ui.selectable_value(value, Some(option.clone()), option);
            }
        });
}

fn share(totals: ProofTotals) -> f32 {
    if totals.all() == 0 {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let share = totals.proved as f32 / totals.all() as f32;
    share
}
