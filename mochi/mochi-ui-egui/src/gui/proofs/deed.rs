//! The deed (証文): every obligation as a list, and the chosen one in full with its evidence.

use super::{
    ProofsView, Volume, WIDE,
    garden::{self, Petals},
    source::{self, Language},
    words::{self, grouped},
};
use crate::gui::{
    theme::{CARD_RADIUS, CONTROL_RADIUS, Palette},
    widgets::{self, icon},
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout as Flow, Margin, Mesh, Pos2, Rect,
    RichText, Role, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, text::LayoutJob,
};
use mochi_core::proofs::{CheckerStatus, Obligation, ProofStatus, ProofUnit};
use std::path::Path;

impl ProofsView {
    /// The obligations on the left, the selected one in full on the right.
    pub(super) fn deed(&mut self, ui: &mut Ui) {
        let Some(volume) = self.current() else {
            return;
        };
        if volume.tiles.is_empty() {
            return;
        }
        let wide = ui.available_width() >= WIDE;
        let reveal = std::mem::take(&mut self.reveal);
        let shown = widgets::card(ui, |ui| {
            if wide {
                ui.horizontal_top(|ui| {
                    let list = (ui.available_width() * 0.34).clamp(230.0, 380.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(list, 0.0),
                        Flow::top_down(Align::Min),
                        |ui| {
                            ui.set_width(list);
                            self.ledger(ui, 520.0);
                        },
                    );
                    ui.add_space(10.0);
                    ui.vertical(|ui| self.detail(ui));
                });
            } else {
                self.ledger(ui, 210.0);
                ui.add_space(8.0);
                self.detail(ui);
            }
        });
        if reveal {
            shown.response.scroll_to_me(Some(Align::Min));
        }
    }

    /// Every obligation that passes the filter, as one virtual list.
    fn ledger(&mut self, ui: &mut Ui, height: f32) {
        let palette = widgets::palette(ui);
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let colors = Petals::new(palette, dark);
        let matches = self.canvas.matches.clone();
        let Some(volume) = self.shelf.get(self.current) else {
            return;
        };
        let heading = if self.filter.is_empty() {
            format!("{} {}", grouped(matches.len()), volume.noun(matches.len()))
        } else {
            format!(
                "{} of {} {}",
                grouped(matches.len()),
                grouped(volume.tiles.len()),
                volume.noun(volume.tiles.len())
            )
        };
        ui.label(widgets::eyebrow(palette, &heading));
        if matches.is_empty() {
            widgets::hint(ui, "Nothing matches this filter.");
            return;
        }
        let row = 40.0;
        let spacing = 2.0;
        ui.spacing_mut().item_spacing.y = spacing;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("proof-ledger")
            .auto_shrink([false, true])
            .min_scrolled_height(height)
            .max_height(height);
        if std::mem::take(&mut self.follow)
            && let Some(position) = self
                .selected
                .and_then(|tile| matches.iter().position(|other| *other == tile))
        {
            #[allow(clippy::cast_precision_loss)]
            let top = position as f32 * (row + spacing);
            area = area.vertical_scroll_offset((top - height / 2.0 + row / 2.0).max(0.0));
        }
        let mut chosen = None;
        area.show_rows(ui, row, matches.len(), |ui, range| {
            for tile in &matches[range] {
                let Some(entry) = volume.tile(*tile) else {
                    continue;
                };
                let selected = self.selected == Some(*tile);
                if ledger_row(ui, palette, &colors, volume, entry, selected, row).clicked() {
                    chosen = Some(*tile);
                }
            }
        });
        if chosen.is_some() {
            self.selected = chosen;
        }
    }

    fn detail(&self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let Some(volume) = self.current() else {
            return;
        };
        let Some((unit, obligation)) = self.selected.and_then(|tile| volume.tile(tile)) else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                let dark = ui.ctx().theme() == egui::Theme::Dark;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                let mut mesh = Mesh::default();
                garden::sprig(
                    &mut mesh,
                    rect.center(),
                    25.0,
                    ProofStatus::Proved,
                    &Petals::new(palette, dark),
                    1.0,
                );
                ui.painter().add(Shape::mesh(mesh));
                ui.label(
                    RichText::new("Choose a petal")
                        .size(16.0)
                        .strong()
                        .color(palette.text),
                );
                widgets::hint(
                    ui,
                    "Its full statement, evidence and source appear here. Arrow keys move between petals.",
                );
            });
            return;
        };
        detail_heading(ui, palette, unit, obligation);
        ui.add_space(2.0);
        statement(ui, palette, volume.language(), &obligation.title);
        if obligation.status == ProofStatus::Refuted {
            counterexample(ui, palette, obligation);
        }
        if let Some(reason) = &obligation.detail {
            let tone = match obligation.status {
                ProofStatus::Refuted => widgets::Tone::Error,
                ProofStatus::Proved => widgets::Tone::Info,
                ProofStatus::Unknown | ProofStatus::Unsupported => widgets::Tone::Warning,
            };
            widgets::banner(ui, tone, reason, false);
        }
        evidence(ui, palette, volume, unit, obligation);
        source_panel(ui, palette, volume, obligation);
        transcript(ui, palette, volume, unit, obligation);
    }

    /// The honest reading of this report.
    pub(super) fn meaning(&self, ui: &mut Ui) {
        let palette = widgets::palette(ui);
        let Some(volume) = self.current() else {
            return;
        };
        egui::Frame::new()
            .fill(palette.fuji_soft)
            .stroke(Stroke::new(1.0, palette.fuji.gamma_multiply(0.30)))
            .corner_radius(CornerRadius::same(CARD_RADIUS))
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("What this means")
                            .size(15.0)
                            .strong()
                            .color(palette.text),
                    );
                    for (label, checked) in words::levels(volume) {
                        let (fg, bg) = if checked {
                            (palette.matcha, palette.matcha_soft)
                        } else {
                            (palette.kinako, palette.kinako_soft)
                        };
                        // A pill is a frame, which a wrapping row cannot break by itself.
                        let font = FontId::proportional(12.0);
                        let text = ui.painter().layout_no_wrap(label.clone(), font, fg);
                        if text.size().x + 18.0 > ui.available_size_before_wrap().x {
                            ui.end_row();
                        }
                        widgets::pill(ui, label, fg, bg);
                    }
                });
                for line in words::meaning(volume) {
                    ui.add(
                        egui::Label::new(RichText::new(line).size(13.0).color(palette.text)).wrap(),
                    );
                }
                for assumption in &volume.report().assumptions {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Assumes: {assumption}."))
                                .size(12.5)
                                .color(palette.muted),
                        )
                        .wrap(),
                    );
                }
            });
    }
}

/// What names an obligation in a list: a theorem's own name, or a contract's statement.
fn headline(volume: &Volume, obligation: &Obligation) -> String {
    if volume.catalog() {
        let id = obligation.id.as_str();
        return id.strip_prefix("Iroha.Isi.").unwrap_or(id).to_owned();
    }
    obligation
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn ledger_row(
    ui: &mut Ui,
    palette: &Palette,
    colors: &Petals,
    volume: &Volume,
    (unit, obligation): (&ProofUnit, &Obligation),
    selected: bool,
    height: f32,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(
            rect,
            CornerRadius::same(CONTROL_RADIUS),
            palette.sakura_soft,
        );
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, CornerRadius::same(CONTROL_RADIUS), palette.inset);
    }
    let mut mesh = Mesh::default();
    let petal =
        Rect::from_center_size(rect.left_center() + Vec2::new(16.0, 0.0), Vec2::splat(18.0));
    garden::emblem(&mut mesh, petal, obligation.status, colors);
    painter.add(Shape::mesh(mesh));
    let room = rect.width() - 42.0;
    let line = |text: String, font: FontId, color: Color32| {
        let mut job = LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let title = line(
        headline(volume, obligation),
        FontId::monospace(12.0),
        palette.text,
    );
    let under = line(
        format!("{} · {}", unit.name, obligation.kind),
        FontId::proportional(11.5),
        palette.muted,
    );
    let left = rect.left() + 34.0;
    let top = rect.center().y - (title.size().y + under.size().y) / 2.0;
    let gap = title.size().y;
    painter.galley(Pos2::new(left, top), title, palette.text);
    painter.galley(Pos2::new(left, top + gap), under, palette.muted);
    let label = format!(
        "{} {} {}: {}",
        words::status_word(obligation.status),
        unit.name,
        obligation.kind,
        obligation.title
    );
    response
        .widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, selected, label.clone()));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn detail_heading(ui: &mut Ui, palette: &Palette, unit: &ProofUnit, obligation: &Obligation) {
    let (fg, bg) = Petals::legend(palette, obligation.status);
    ui.horizontal_wrapped(|ui| {
        widgets::pill(ui, words::status_word(obligation.status), fg, bg);
        widgets::pill(ui, &obligation.kind, palette.fuji, palette.fuji_soft)
            .on_hover_text(words::kind_meaning(&obligation.kind));
        ui.label(
            RichText::new(&unit.name)
                .size(15.0)
                .strong()
                .color(palette.text),
        );
        ui.label(
            RichText::new(words::kind_meaning(&obligation.kind))
                .size(12.5)
                .color(palette.muted),
        );
    });
}

/// The statement itself, in its own language.
fn statement(ui: &mut Ui, palette: &Palette, language: Language, text: &str) {
    egui::Frame::new()
        .fill(palette.inset)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let width = (ui.available_width() - 30.0).max(40.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(width, 0.0),
                    Flow::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for line in text.lines() {
                            let mut job = source::line_job(palette, language, line, None, 14.0);
                            job.wrap.max_width = width;
                            ui.label(job);
                        }
                    },
                );
                widgets::copy_button(ui, text, "statement");
            });
        });
}

fn counterexample(ui: &mut Ui, palette: &Palette, obligation: &Obligation) {
    egui::Frame::new()
        .fill(palette.aka_soft)
        .stroke(Stroke::new(1.0, palette.aka.gamma_multiply(0.4)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(if obligation.counterexample.is_empty() {
                    "Refuted, with no source values to show"
                } else {
                    "These values break it"
                })
                .strong()
                .color(palette.text),
            );
            // Exact values can be very long; they wrap beside a column of names.
            let names = ui.available_width() * 0.34;
            ui.spacing_mut().item_spacing.y = 4.0;
            for (name, value) in &obligation.counterexample {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(names, 0.0),
                        Flow::top_down(Align::Min),
                        |ui| {
                            ui.set_width(names);
                            let name = RichText::new(name).monospace().color(palette.muted);
                            ui.add(egui::Label::new(name).wrap());
                        },
                    );
                    ui.vertical(|ui| {
                        let value = RichText::new(value)
                            .monospace()
                            .strong()
                            .color(palette.text);
                        ui.add(egui::Label::new(value).wrap());
                    });
                });
            }
        });
}

/// A caption and its value, which wraps beside it.
fn field(ui: &mut Ui, captions: f32, label: &str, add: impl FnOnce(&mut Ui)) {
    let palette = widgets::palette(ui);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(captions, 20.0),
            Flow::left_to_right(Align::Center),
            |ui| {
                ui.set_width(captions);
                ui.add(egui::Label::new(widgets::eyebrow(palette, label)).wrap());
            },
        );
        let room = ui.available_width().max(60.0);
        ui.allocate_ui_with_layout(
            Vec2::new(room, 20.0),
            Flow::left_to_right(Align::Center).with_main_wrap(true),
            add,
        );
    });
}

/// Identity, location, certificate, axioms and the model's reviewed handlers.
fn evidence(
    ui: &mut Ui,
    palette: &Palette,
    volume: &Volume,
    unit: &ProofUnit,
    obligation: &Obligation,
) {
    ui.add_space(2.0);
    ui.spacing_mut().item_spacing.y = 5.0;
    let captions = (ui.available_width() * 0.24).clamp(72.0, 118.0);
    let mono = |ui: &mut Ui, text: &str| {
        ui.add(
            egui::Label::new(
                RichText::new(text)
                    .monospace()
                    .size(12.5)
                    .color(palette.text),
            )
            .wrap(),
        );
    };
    let kind = if volume.catalog() {
        "Theorem"
    } else {
        "Obligation"
    };
    field(ui, captions, kind, |ui| {
        mono(ui, &obligation.id);
        widgets::copy_button(ui, &obligation.id, "identity");
    });
    if let Some(location) = &obligation.location {
        let text = location.to_string();
        field(ui, captions, "Source", |ui| {
            mono(ui, &text);
            widgets::copy_button(ui, &text, "location");
        });
    }
    if let Some(certificate) = &obligation.certificate {
        field(ui, captions, "Certificate", |ui| {
            ui.label(RichText::new(words::nodes(certificate.nodes)).color(palette.text));
            widgets::short_mono(ui, &certificate.digest, 8);
            widgets::copy_button(ui, &certificate.digest, "certificate digest");
        });
    }
    if let Some(axioms) = &obligation.axioms {
        field(ui, captions, "Axioms", |ui| {
            if axioms.is_empty() {
                ui.label(RichText::new("none").color(palette.text));
            }
            for axiom in axioms {
                widgets::pill(ui, axiom, palette.sky, palette.sky_soft);
            }
        });
    }
    if let Some(model) = &unit.model {
        field(ui, captions, "Lean model", |ui| mono(ui, model));
    }
    for (index, anchor) in unit.rust.iter().enumerate() {
        let label = if index == 0 { "Reviewed against" } else { "" };
        field(ui, captions, label, |ui| mono(ui, anchor));
    }
}

/// The clause in its source, when the source is at hand.
fn source_panel(ui: &mut Ui, palette: &Palette, volume: &Volume, obligation: &Obligation) {
    let Some(location) = &obligation.location else {
        return;
    };
    ui.add_space(4.0);
    let Some(text) = volume.proof.sources.get(&location.file) else {
        widgets::hint(
            ui,
            &format!(
                "{} is not beside this report, so its text cannot be shown.",
                location.file
            ),
        );
        return;
    };
    let lines = source::excerpt(text, location);
    if lines.is_empty() {
        widgets::hint(
            ui,
            &format!(
                "{} no longer has line {}; it changed after this report.",
                location.file, location.line
            ),
        );
        return;
    }
    let root = volume
        .report()
        .subject
        .source
        .as_deref()
        .is_some_and(|source| {
            Path::new(source).file_name() == Path::new(&location.file).file_name()
        });
    if root && volume.proof.source_matches() == Some(false) {
        let changed = format!(
            "{} changed after this report. Prove it again before relying on the lines shown.",
            location.file
        );
        widgets::banner(ui, widgets::Tone::Warning, &changed, false);
    }
    egui::Frame::new()
        .fill(palette.inset)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(0, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(
                    RichText::new(&location.file)
                        .strong()
                        .size(12.5)
                        .color(palette.text),
                );
                ui.label(
                    RichText::new(format!("line {}", location.line))
                        .size(12.5)
                        .color(palette.muted),
                );
            });
            ui.spacing_mut().item_spacing.y = 0.0;
            for line in &lines {
                let band = ui.painter().add(Shape::Noop);
                let row = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(12.0);
                    let (gutter, _) = ui.allocate_exact_size(Vec2::new(34.0, 17.0), Sense::hover());
                    ui.painter().text(
                        gutter.right_center() - Vec2::new(10.0, 0.0),
                        Align2::RIGHT_CENTER,
                        line.number,
                        FontId::monospace(11.5),
                        if line.marked.is_some() {
                            palette.sakura
                        } else {
                            palette.muted
                        },
                    );
                    let mut job = source::line_job(
                        palette,
                        Language::Kotodama,
                        &line.text,
                        line.marked.clone(),
                        12.5,
                    );
                    // Long clauses wrap inside the panel instead of widening the page.
                    let room = (ui.available_width() - 12.0).max(40.0);
                    job.wrap.max_width = room;
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(room, galley.size().y), Sense::hover());
                    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &line.text));
                    ui.painter().galley(rect.min, galley, palette.text);
                });
                if line.marked.is_some() {
                    let full =
                        Rect::from_x_y_ranges(ui.max_rect().x_range(), row.response.rect.y_range());
                    ui.painter().set(
                        band,
                        Shape::rect_filled(
                            Rect::from_min_size(full.min, Vec2::new(3.0, full.height())),
                            CornerRadius::ZERO,
                            palette.sakura,
                        ),
                    );
                }
            }
        });
}

/// How this unit was checked, as the report tells it. It is not a captured terminal log.
fn transcript(
    ui: &mut Ui,
    palette: &Palette,
    volume: &Volume,
    unit: &ProofUnit,
    selected: &Obligation,
) {
    ui.add_space(4.0);
    ui.label(widgets::eyebrow(palette, "How it was checked"));
    egui::Frame::new()
        .fill(palette.inset)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 1.0;
            let mono = |ui: &mut Ui, text: String, color: Color32| {
                ui.add(
                    egui::Label::new(RichText::new(text).monospace().size(12.0).color(color))
                        .wrap(),
                );
            };
            mono(ui, words::origin_line(volume), palette.muted);
            let totals = unit.totals();
            mono(ui, format!("{} ({})", unit.name, unit.kind), palette.text);
            let most = 14;
            let at = unit
                .obligations
                .iter()
                .position(|obligation| std::ptr::eq(obligation, selected))
                .unwrap_or(0);
            let from = at
                .saturating_sub(most / 2)
                .min(unit.obligations.len().saturating_sub(most));
            for (index, obligation) in unit.obligations.iter().enumerate().skip(from).take(most) {
                let (glyph, color) = match obligation.status {
                    ProofStatus::Proved => (icon::OK, palette.matcha),
                    ProofStatus::Refuted => (icon::ERROR, palette.aka),
                    ProofStatus::Unknown => ("?", palette.kinako),
                    ProofStatus::Unsupported => ("-", palette.muted),
                };
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 19.0), Sense::hover());
                let label = format!(
                    "{} {}: {}",
                    obligation.status, obligation.kind, obligation.title
                );
                response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
                let painter = ui.painter_at(rect);
                painter.text(
                    rect.left_center() + Vec2::new(6.0, 0.0),
                    Align2::CENTER_CENTER,
                    glyph,
                    FontId::monospace(12.0),
                    color,
                );
                let size = obligation.certificate.as_ref().map_or_else(
                    || obligation.status.name().to_owned(),
                    |certificate| words::nodes(certificate.nodes),
                );
                let size = painter.text(
                    rect.right_center(),
                    Align2::RIGHT_CENTER,
                    size,
                    FontId::monospace(11.5),
                    palette.muted,
                );
                let mut job = LayoutJob::default();
                let format = |color: Color32| egui::TextFormat {
                    font_id: FontId::monospace(12.0),
                    color,
                    ..Default::default()
                };
                job.append(
                    &format!("{:<17}", obligation.kind),
                    0.0,
                    format(palette.muted),
                );
                job.append(
                    &headline(volume, obligation),
                    0.0,
                    format(if index == at {
                        palette.text
                    } else {
                        palette.muted
                    }),
                );
                let left = rect.left() + 20.0;
                job.wrap = egui::text::TextWrapping::truncate_at_width(
                    (size.left() - left - 14.0).max(40.0),
                );
                let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                let top = rect.center().y - galley.size().y / 2.0;
                painter.galley(Pos2::new(left, top), galley, palette.muted);
            }
            if unit.obligations.len() > most {
                mono(
                    ui,
                    format!("… {} more", unit.obligations.len() - most),
                    palette.muted,
                );
            }
            for checker in &volume.report().checkers {
                let color = match checker.status {
                    CheckerStatus::Checked => palette.matcha,
                    CheckerStatus::Partial => palette.kinako,
                    CheckerStatus::NotRun => palette.muted,
                    CheckerStatus::Failed => palette.aka,
                };
                mono(
                    ui,
                    format!(
                        "{} {}  {}",
                        checker.name,
                        checker.version,
                        checker.status.label()
                    ),
                    color,
                );
            }
            mono(
                ui,
                format!("{} of {} proved", totals.proved, totals.all()),
                if totals.open() == 0 {
                    palette.matcha
                } else {
                    palette.kinako
                },
            );
        });
}
