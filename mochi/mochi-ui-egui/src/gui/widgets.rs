//! Reusable Mochi components: cards, pills, copyable values, banners and navigation rows.
//!
//! Components only present data. Every action they report is handled by the desktop owner.

use super::theme::{self, CARD_RADIUS, CONTROL_RADIUS, Palette};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Response, RichText,
    Role, Sense, Stroke, Ui, Vec2, WidgetInfo,
};
use mochi_core::developer::{ManagedPhase, ManagedValidatorState, ManagedValidatorStatus};
use std::borrow::Cow;

/// Glyphs used by navigation and actions; all must exist in egui's bundled fonts.
pub(crate) mod icon {
    pub(crate) const HOME: &str = "🏠";
    pub(crate) const ACCOUNTS: &str = "👤";
    pub(crate) const BLOCKS: &str = "⛓";
    pub(crate) const ACTIVITY: &str = "⚡";
    pub(crate) const STATE: &str = "🔍";
    pub(crate) const COMPOSE: &str = "✉";
    pub(crate) const CONTRACTS: &str = "📜";
    pub(crate) const PROOFS: &str = "🌸";
    pub(crate) const PACKAGES: &str = "📦";
    pub(crate) const ENDPOINTS: &str = "🔌";
    pub(crate) const LOGS: &str = "📄";
    pub(crate) const START: &str = "▶";
    pub(crate) const STOP: &str = "⏹";
    pub(crate) const REFRESH: &str = "🔄";
    pub(crate) const RESET: &str = "🗑";
    pub(crate) const NEW: &str = "➕";
    pub(crate) const PRIVATE: &str = "🔒";
    pub(crate) const FOLDER: &str = "📁";
    pub(crate) const QUICKSTART: &str = "🚀";
    pub(crate) const OK: &str = "✔";
    pub(crate) const WARNING: &str = "⚠";
    pub(crate) const ERROR: &str = "✖";
    pub(crate) const INFO: &str = "ℹ";
    pub(crate) const KEY: &str = "🔑";
    pub(crate) const MINT: &str = "✨";
    pub(crate) const SEND: &str = "📤";
    pub(crate) const BURN: &str = "🔥";
    pub(crate) const COINS: &str = "💰";
    pub(crate) const DROP: &str = "📥";
    pub(crate) const MENU: &str = "⏷";
    pub(crate) const SETTINGS: &str = "⚙";

    /// Every glyph, for the bundled-font coverage test.
    #[cfg(test)]
    pub(crate) const ALL: &[&str] = &[
        HOME, ACCOUNTS, BLOCKS, ACTIVITY, STATE, COMPOSE, CONTRACTS, PROOFS, PACKAGES, ENDPOINTS,
        LOGS, START, STOP, REFRESH, RESET, NEW, PRIVATE, FOLDER, QUICKSTART, OK, WARNING, ERROR,
        INFO, KEY, MINT, SEND, BURN, COINS, DROP, MENU, SETTINGS,
    ];
}

pub(crate) fn palette(ui: &Ui) -> &'static Palette {
    theme::palette(ui.ctx())
}

fn card_frame(palette: &Palette, accent: Option<Color32>) -> Frame {
    Frame::new()
        .fill(palette.surface)
        .stroke(match accent {
            Some(color) => Stroke::new(1.5, color),
            None => Stroke::new(1.0, palette.border),
        })
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(16))
        .shadow(theme::card_shadow(palette))
}

/// A rounded, softly elevated container that fills the available width.
pub(crate) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    accent_card(ui, None, add)
}

/// A card whose border is drawn in `accent`, used for the selected or highlighted item.
pub(crate) fn accent_card<R>(
    ui: &mut Ui,
    accent: Option<Color32>,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let palette = palette(ui);
    card_frame(palette, accent).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui)
    })
}

/// Lay `items` out in rows of `columns` equal-width cells.
pub(crate) fn card_grid<T>(
    ui: &mut Ui,
    items: &[T],
    columns: usize,
    mut cell: impl FnMut(&mut Ui, &T),
) {
    let columns = columns.max(1);
    for row in items.chunks(columns) {
        ui.columns(columns, |cells| {
            for (ui, item) in cells.iter_mut().zip(row) {
                cell(ui, item);
            }
        });
        ui.add_space(4.0);
    }
}

/// Page heading with a muted one-line explanation.
pub(crate) fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    page_header(ui, title, subtitle, |_| {});
}

/// Page heading with right-aligned controls on the title row and a wrapping explanation.
pub(crate) fn page_header(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    trailing: impl FnOnce(&mut Ui),
) {
    let palette = palette(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(26.0).strong().color(palette.text));
        ui.with_layout(Layout::right_to_left(Align::Center), trailing);
    });
    if !subtitle.is_empty() {
        ui.add(egui::Label::new(RichText::new(subtitle).color(palette.muted)).wrap());
    }
    ui.add_space(8.0);
}

/// Card heading with a tinted icon badge.
pub(crate) fn card_title(ui: &mut Ui, glyph: &str, title: &str) {
    let palette = palette(ui);
    ui.horizontal(|ui| {
        icon_badge(ui, glyph, palette.sakura, palette.sakura_soft);
        ui.label(RichText::new(title).size(16.0).strong().color(palette.text));
    });
}

/// Small rounded square holding one glyph.
pub(crate) fn icon_badge(ui: &mut Ui, glyph: &str, fg: Color32, bg: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(14.0),
        fg,
    );
    response
}

/// Uppercase caption above a value.
pub(crate) fn eyebrow(palette: &Palette, text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .size(10.5)
        .strong()
        .color(palette.faint)
}

/// A single-line field under a visible label. A placeholder alone vanishes once typing starts
/// and names nothing for assistive technology.
pub(crate) fn text_field(
    ui: &mut Ui,
    label: &str,
    placeholder: &str,
    value: &mut String,
) -> Response {
    let palette = palette(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let caption = ui.label(field_label(palette, label));
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(placeholder.to_owned())
                .desired_width(f32::INFINITY),
        )
        .labelled_by(caption.id)
    })
    .inner
}

/// The visible label above a field.
pub(crate) fn field_label(palette: &Palette, text: &str) -> RichText {
    RichText::new(text).size(12.5).strong().color(palette.muted)
}

/// Muted helper text.
pub(crate) fn hint(ui: &mut Ui, text: &str) -> Response {
    let palette = palette(ui);
    ui.add(egui::Label::new(RichText::new(text).color(palette.muted)).wrap())
}

/// A rounded label chip.
pub(crate) fn pill(ui: &mut Ui, text: impl Into<String>, fg: Color32, bg: Color32) -> Response {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text.into()).size(12.0).strong().color(fg));
        })
        .response
}

/// A filled circle sized for inline status.
pub(crate) fn dot(ui: &mut Ui, color: Color32, radius: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(radius * 2.0 + 2.0, radius * 2.0 + 2.0),
        Sense::hover(),
    );
    ui.painter().circle_filled(rect.center(), radius, color);
    response
}

/// Lifecycle phase chip; Starting shows a small spinner.
pub(crate) fn phase_pill(ui: &mut Ui, phase: ManagedPhase) -> Response {
    let palette = palette(ui);
    let (fg, bg) = theme::phase_colors(palette, phase);
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal(|ui| {
                if phase == ManagedPhase::Starting {
                    ui.add(egui::Spinner::new().size(11.0).color(fg));
                } else {
                    dot(ui, fg, 4.0);
                }
                ui.label(
                    RichText::new(theme::phase_label(phase))
                        .size(12.5)
                        .strong()
                        .color(fg),
                );
            });
        })
        .response
}

/// One dot per committee member from the supervisor's per-validator observations: matcha while
/// its owned process runs, aka for an exit that ended the session, muted when none is observed.
pub(crate) fn validator_dots(
    ui: &mut Ui,
    validators: &[ManagedValidatorStatus],
    total: usize,
) -> Response {
    let palette = palette(ui);
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for index in 0..total {
                let color = match observed_validator(validators, index) {
                    Some(ManagedValidatorState::Running) => palette.matcha,
                    Some(ManagedValidatorState::Exited { .. }) => palette.aka,
                    None => palette.border,
                };
                dot(ui, color, 4.5);
            }
        })
        .response;
    response.on_hover_text(validator_summary(validators, total))
}

/// One line per committee member, numbered like the observer picker. An exit names its log,
/// which is how the supervisor's failure text identifies the same validator.
pub(crate) fn validator_summary(validators: &[ManagedValidatorStatus], total: usize) -> String {
    (0..total)
        .map(|index| {
            let state = match observed_validator(validators, index) {
                Some(ManagedValidatorState::Running) => "running".to_owned(),
                Some(ManagedValidatorState::Exited {
                    code: Some(code), ..
                }) => format!("exited with code {code} · peer{index}.log"),
                Some(ManagedValidatorState::Exited {
                    signal: Some(signal),
                    ..
                }) => format!("exited by signal {signal} · peer{index}.log"),
                Some(ManagedValidatorState::Exited { .. }) => format!("exited · peer{index}.log"),
                None => "not running".to_owned(),
            };
            format!("Validator {}: {state}", index + 1)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn observed_validator(
    validators: &[ManagedValidatorStatus],
    index: usize,
) -> Option<ManagedValidatorState> {
    validators
        .iter()
        .find(|validator| usize::from(validator.index) == index)
        .map(|validator| validator.state)
}

/// Filled sakura button for the main action of a view.
pub(crate) fn primary_button(palette: &Palette, text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(palette.on_sakura).strong())
        .fill(palette.sakura)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(CONTROL_RADIUS))
        .min_size(Vec2::new(0.0, 32.0))
}

/// Tinted button for secondary or contextual actions.
pub(crate) fn tonal_button(text: &str, fg: Color32, bg: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(fg).strong())
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(CONTROL_RADIUS))
        .min_size(Vec2::new(0.0, 32.0))
}

/// Copy `value` to the clipboard and confirm with a toast.
pub(crate) fn copy_to_clipboard(context: &egui::Context, value: impl Into<String>, what: &str) {
    context.copy_text(value.into());
    notify(context, format!("Copied {what}"));
}

/// Painted two-sheet copy button.
pub(crate) fn copy_button(ui: &mut Ui, value: &str, what: &str) -> Response {
    let palette = palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let color = if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), palette.sakura_soft);
        palette.sakura
    } else {
        palette.faint
    };
    let stroke = Stroke::new(1.3, color);
    let back = egui::Rect::from_min_size(rect.min + Vec2::new(5.0, 4.0), Vec2::new(9.0, 11.0));
    let front = back.translate(Vec2::new(3.5, 3.5));
    // Only the part of the back sheet the front one leaves visible is drawn. Covering it with a
    // filled front sheet would need the color behind the button, which differs on a log.
    let sheet = back.shrink(stroke.width / 2.0);
    ui.painter().line(
        vec![
            egui::pos2(front.left(), sheet.bottom()),
            sheet.left_bottom(),
            sheet.left_top(),
            sheet.right_top(),
            egui::pos2(sheet.right(), front.top()),
        ],
        stroke,
    );
    ui.painter().rect_stroke(
        front,
        CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Copy {what}")));
    let response = response.on_hover_text(format!("Copy {what}"));
    if response.clicked() {
        copy_to_clipboard(ui.ctx(), value, what);
    }
    response
}

/// Painted close cross; returns the click response.
pub(crate) fn close_button(ui: &mut Ui, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    let color = if response.hovered() {
        color
    } else {
        color.gamma_multiply(0.7)
    };
    let inset = rect.shrink(6.0);
    let stroke = Stroke::new(1.6, color);
    ui.painter()
        .line_segment([inset.left_top(), inset.right_bottom()], stroke);
    ui.painter()
        .line_segment([inset.right_top(), inset.left_bottom()], stroke);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Dismiss"));
    response.on_hover_text("Dismiss")
}

/// Caption, monospace value and copy button on one wrapping row.
pub(crate) fn copy_field(ui: &mut Ui, label: &str, value: &str) {
    let palette = palette(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(eyebrow(palette, label));
        ui.add(egui::Label::new(RichText::new(value).monospace().color(palette.text)).wrap());
        copy_button(ui, value, label);
    });
}

/// Monospace value shortened in the middle, with the complete value on hover.
pub(crate) fn short_mono(ui: &mut Ui, value: &str, keep: usize) -> Response {
    let palette = palette(ui);
    ui.add(egui::Label::new(
        RichText::new(short_middle(value, keep))
            .monospace()
            .color(palette.text),
    ))
    .on_hover_text(value)
}

/// Keep the first and last `keep` characters of long identifiers.
pub(crate) fn short_middle(value: &str, keep: usize) -> String {
    let count = value.chars().count();
    if count <= keep * 2 + 1 {
        return value.to_owned();
    }
    let head = value.chars().take(keep).collect::<String>();
    let tail = value.chars().skip(count - keep).collect::<String>();
    format!("{head}…{tail}")
}

#[derive(Clone)]
struct Toast {
    message: String,
    shown_at: f64,
}

fn toast_id() -> egui::Id {
    egui::Id::unique("mochi-toast")
}

const TOAST_SECONDS: f64 = 1.8;

/// Show a short confirmation near the bottom of the window.
pub(crate) fn notify(context: &egui::Context, message: impl Into<String>) {
    let shown_at = context.input(|input| input.time);
    context.data_mut(|data| {
        data.insert_temp(
            toast_id(),
            Toast {
                message: message.into(),
                shown_at,
            },
        );
    });
}

/// The current toast text, if one is still visible.
#[cfg(test)]
pub(crate) fn current_toast(context: &egui::Context) -> Option<String> {
    let now = context.input(|input| input.time);
    context
        .data(|data| data.get_temp::<Toast>(toast_id()))
        .filter(|toast| now - toast.shown_at <= TOAST_SECONDS)
        .map(|toast| toast.message)
}

/// Paint the toast, fading it out; call once per frame after all panels.
pub(crate) fn show_toasts(context: &egui::Context) {
    let Some(toast) = context.data(|data| data.get_temp::<Toast>(toast_id())) else {
        return;
    };
    let age = context.input(|input| input.time) - toast.shown_at;
    if age > TOAST_SECONDS {
        context.data_mut(|data| data.remove::<Toast>(toast_id()));
        return;
    }
    let alpha = ((TOAST_SECONDS - age) / 0.3).clamp(0.0, 1.0) as f32;
    let palette = theme::palette(context);
    egui::Area::new(egui::Id::unique("mochi-toast-area"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -28.0))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .show(context, |ui| {
            Frame::new()
                .fill(palette.text.gamma_multiply(alpha))
                .corner_radius(CornerRadius::same(255))
                .inner_margin(Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{}  {}", icon::OK, toast.message))
                            .color(palette.background.gamma_multiply(alpha))
                            .strong(),
                    );
                });
        });
    context.request_repaint_after(std::time::Duration::from_millis(50));
}

/// Tone of an inline message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Error,
    Success,
    Info,
    Warning,
}

impl Tone {
    fn colors(self, palette: &Palette) -> (Color32, Color32, &'static str) {
        match self {
            Self::Error => (palette.aka, palette.aka_soft, icon::ERROR),
            Self::Success => (palette.matcha, palette.matcha_soft, icon::OK),
            Self::Info => (palette.sky, palette.sky_soft, icon::INFO),
            Self::Warning => (palette.kinako, palette.kinako_soft, icon::WARNING),
        }
    }
}

/// Characters and lines of a message shown before the rest moves behind a disclosure. A short
/// cause chain fits, because its last line is often the one that explains the failure.
const BANNER_SUMMARY_CHARS: usize = 280;
const BANNER_SUMMARY_LINES: usize = 4;

/// The part of a message a banner leads with, and whether anything was left out.
pub(crate) fn banner_summary(text: &str) -> (Cow<'_, str>, bool) {
    let text = text.trim_end();
    let end = text
        .match_indices('\n')
        .nth(BANNER_SUMMARY_LINES - 1)
        .map_or(text.len(), |(index, _)| index);
    let head = &text[..end];
    match head.char_indices().nth(BANNER_SUMMARY_CHARS) {
        Some((cut, _)) => (Cow::Owned(format!("{}…", head[..cut].trim_end())), true),
        None => (Cow::Borrowed(head), end < text.len()),
    }
}

/// A full-width message with an optional dismiss control; returns true when dismissed.
///
/// Long text leads with its first lines and keeps the rest one click away. Errors can be copied
/// whole, because they are what a developer pastes into a search or an issue.
pub(crate) fn banner(ui: &mut Ui, tone: Tone, text: &str, dismissible: bool) -> bool {
    let palette = palette(ui);
    let (fg, bg, glyph) = tone.colors(palette);
    let mut dismissed = false;
    let copyable = tone == Tone::Error;
    let (summary, clipped) = banner_summary(text);
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, fg.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(glyph).color(fg).strong());
                let controls = f32::from(u8::from(copyable) + u8::from(dismissible)) * 30.0;
                let width = ui.available_width() - controls;
                ui.allocate_ui_with_layout(
                    Vec2::new(width.max(40.0), 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(summary.as_ref()).color(palette.text))
                                .wrap(),
                        );
                        if clipped {
                            egui::CollapsingHeader::new("Full message")
                                .id_salt(text)
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .id_salt(text)
                                        .max_height(180.0)
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(text)
                                                        .monospace()
                                                        .color(palette.text),
                                                )
                                                .wrap(),
                                            );
                                        });
                                });
                        }
                    },
                );
                if copyable {
                    copy_button(ui, text, "error");
                }
                if dismissible && close_button(ui, fg).clicked() {
                    dismissed = true;
                }
            });
        });
    dismissed
}

/// Centered illustration-free empty state.
pub(crate) fn empty_state(ui: &mut Ui, glyph: &str, title: &str, body: &str) {
    let palette = palette(ui);
    ui.vertical_centered(|ui| {
        ui.add_space(18.0);
        ui.label(RichText::new(glyph).size(34.0).color(palette.faint));
        ui.add_space(4.0);
        ui.label(RichText::new(title).size(16.0).strong().color(palette.text));
        ui.add(egui::Label::new(RichText::new(body).color(palette.muted)).wrap());
        ui.add_space(18.0);
    });
}

/// Segmented control; returns true when the selection changed.
pub(crate) fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let palette = palette(ui);
    let mut changed = false;
    Frame::new()
        .fill(palette.inset)
        .corner_radius(CornerRadius::same(CONTROL_RADIUS + 2))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (option, label) in options {
                    let selected = *value == *option;
                    let button = egui::Button::new(RichText::new(*label).color(if selected {
                        palette.text
                    } else {
                        palette.muted
                    }))
                    .fill(if selected {
                        palette.surface
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if selected {
                        Stroke::new(1.0, palette.border)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(CONTROL_RADIUS))
                    .selected(selected);
                    if ui.add(button).clicked() && !selected {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Caption above arbitrary value content, for status strips and summaries.
pub(crate) fn stat(ui: &mut Ui, label: &str, add_value: impl FnOnce(&mut Ui)) -> Response {
    let palette = palette(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(eyebrow(palette, label));
        add_value(ui);
    })
    .response
}

/// Sidebar row with a glyph, label and optional count badge.
pub(crate) fn nav_item(
    ui: &mut Ui,
    selected: bool,
    glyph: &str,
    label: &str,
    badge: Option<usize>,
    compact: bool,
) -> Response {
    let palette = palette(ui);
    let height = if compact { 27.0 } else { 34.0 };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::same(10), palette.sakura_soft);
        let bar = egui::Rect::from_min_size(
            rect.left_top() + Vec2::new(0.0, 8.0),
            Vec2::new(3.0, rect.height() - 16.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), palette.sakura);
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, CornerRadius::same(10), palette.inset);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(1.0),
            CornerRadius::same(10),
            Stroke::new(1.5, palette.sky),
            egui::StrokeKind::Inside,
        );
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
    }
    let color = if selected {
        palette.sakura
    } else {
        palette.muted
    };
    painter.text(
        rect.left_center() + Vec2::new(16.0, 0.0),
        Align2::LEFT_CENTER,
        glyph,
        FontId::proportional(15.0),
        color,
    );
    painter.text(
        rect.left_center() + Vec2::new(42.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.5),
        if selected {
            palette.text
        } else {
            palette.muted
        },
    );
    if let Some(count) = badge.filter(|count| *count > 0) {
        let text = if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        };
        let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), palette.muted);
        let size = Vec2::new(galley.size().x + 12.0, 18.0);
        let badge = egui::Rect::from_min_size(
            rect.right_center() - Vec2::new(size.x + 10.0, size.y / 2.0),
            size,
        );
        painter.rect_filled(badge, CornerRadius::same(255), palette.inset);
        painter.galley(badge.center() - galley.size() / 2.0, galley, palette.muted);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Inset monospace block with its own copy control.
pub(crate) fn code_block(ui: &mut Ui, text: &str, what: &str) {
    let palette = palette(ui);
    Frame::new()
        .fill(palette.inset)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let width = ui.available_width() - 30.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(width.max(40.0), 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text).monospace().color(palette.text))
                                .wrap(),
                        );
                    },
                );
                copy_button(ui, text, what);
            });
        });
}

/// Compact relative time for feeds.
pub(crate) fn time_ago(then_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(then_ms) / 1000;
    match seconds {
        0..=4 => "just now".to_owned(),
        5..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86_399 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

/// Compact running time for work in progress: `7 s`, then `1:05`.
pub(crate) fn elapsed(duration: std::time::Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_takes_owned_text_without_copying_its_buffer() {
        let context = egui::Context::default();
        let text = "00010f107f80feff".to_owned();
        let pointer = text.as_ptr();
        copy_to_clipboard(&context, text, "Norito hex");
        let commands = context.output_mut(|output| std::mem::take(&mut output.commands));
        let [egui::OutputCommand::CopyText(copied)] = commands.as_slice() else {
            panic!("expected one text clipboard command");
        };
        assert_eq!(copied, "00010f107f80feff");
        assert_eq!(copied.as_ptr(), pointer);
        assert_eq!(
            current_toast(&context).as_deref(),
            Some("Copied Norito hex")
        );
    }

    #[test]
    fn clipboard_copies_borrowed_text_and_preserves_empty_and_unicode_values() {
        let context = egui::Context::default();
        for text in ["", "μ🔥\nquote\"\\"] {
            copy_to_clipboard(&context, text, "JSON");
            let owned = text.to_owned();
            copy_to_clipboard(&context, &owned, "receipt");
            let commands = context.output_mut(|output| std::mem::take(&mut output.commands));
            assert_eq!(
                commands,
                [
                    egui::OutputCommand::CopyText(text.to_owned()),
                    egui::OutputCommand::CopyText(text.to_owned()),
                ]
            );
            assert_eq!(owned, text);
            assert_eq!(current_toast(&context).as_deref(), Some("Copied receipt"));
        }
    }

    #[test]
    fn every_icon_glyph_exists_in_the_bundled_fonts() {
        let context = egui::Context::default();
        let _ =
            super::super::tests::run_headless_frame(&context, egui::RawInput::default(), |_| {});
        for glyph in icon::ALL {
            assert!(
                context.fonts_mut(|fonts| fonts.has_glyphs(&FontId::proportional(14.0), glyph)),
                "missing glyph {glyph:?}"
            );
        }
    }

    #[test]
    fn validator_dots_follow_each_observed_validator() {
        let exited = ManagedValidatorStatus {
            index: 2,
            state: ManagedValidatorState::Exited {
                code: Some(101),
                signal: None,
            },
        };
        assert_eq!(
            validator_summary(&[exited], 4),
            "Validator 1: not running\nValidator 2: not running\n\
             Validator 3: exited with code 101 · peer2.log\nValidator 4: not running"
        );
        let running = (0..4)
            .map(|index| ManagedValidatorStatus {
                index,
                state: ManagedValidatorState::Running,
            })
            .collect::<Vec<_>>();
        assert!(
            validator_summary(&running, 4)
                .lines()
                .all(|line| line.ends_with(": running"))
        );
        let signalled = ManagedValidatorStatus {
            index: 0,
            state: ManagedValidatorState::Exited {
                code: None,
                signal: Some(9),
            },
        };
        assert_eq!(
            validator_summary(&[signalled], 1),
            "Validator 1: exited by signal 9 · peer0.log"
        );
        let context = egui::Context::default();
        let output =
            super::super::tests::run_headless_frame(&context, egui::RawInput::default(), |ui| {
                validator_dots(ui, &[running[0], running[1], exited], 4);
            });
        let palette = theme::palette(&context);
        let fills = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Circle(circle) => Some(circle.fill),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            fills,
            [palette.matcha, palette.matcha, palette.aka, palette.border]
        );
    }

    #[test]
    fn identifiers_shorten_by_characters_not_bytes() {
        assert_eq!(short_middle("abcdef", 3), "abcdef");
        assert_eq!(short_middle("abcdefgh", 3), "abc…fgh");
        assert_eq!(short_middle("ｱｲｳｴｵｶｷｸ", 2), "ｱｲ…ｷｸ");
    }

    #[test]
    fn elapsed_times_count_seconds_then_minutes() {
        use std::time::Duration;
        assert_eq!(elapsed(Duration::from_millis(999)), "0 s");
        assert_eq!(elapsed(Duration::from_secs(59)), "59 s");
        assert_eq!(elapsed(Duration::from_secs(65)), "1:05");
        assert_eq!(elapsed(Duration::from_secs(3_600)), "60:00");
    }

    #[test]
    fn relative_times_are_compact_and_saturate() {
        assert_eq!(time_ago(10_000, 11_000), "just now");
        assert_eq!(time_ago(0, 42_000), "42s ago");
        assert_eq!(time_ago(0, 180_000), "3m ago");
        assert_eq!(time_ago(0, 7_200_000), "2h ago");
        assert_eq!(time_ago(0, 172_800_000), "2d ago");
        assert_eq!(time_ago(5_000, 0), "just now");
    }

    #[test]
    fn toasts_expire_and_segmented_controls_report_changes() {
        let context = egui::Context::default();
        let _ = super::super::tests::run_headless_frame(
            &context,
            egui::RawInput::default(),
            |context| {
                notify(context.ctx(), "Copied account");
            },
        );
        assert_eq!(current_toast(&context).as_deref(), Some("Copied account"));
        let _ = super::super::tests::run_headless_frame(
            &context,
            egui::RawInput {
                time: Some(10.0),
                ..Default::default()
            },
            |ui| show_toasts(ui.ctx()),
        );
        assert!(current_toast(&context).is_none());

        let mut value = 1;
        let mut changed = false;
        let mut draw = |context: &mut egui::Ui| {
            egui::CentralPanel::default().show(context, |ui| {
                changed |= segmented(ui, &mut value, &[(1, "One"), (2, "Two")]);
            });
        };
        super::super::tests::click_label(&context, "Two", &mut draw);
        assert!(changed);
        assert_eq!(value, 2);
    }

    #[test]
    fn long_messages_lead_with_their_first_lines_and_keep_the_rest() {
        assert_eq!(banner_summary("short"), ("short".into(), false));
        assert_eq!(
            banner_summary("failed\nexit status: 1\naddress in use\n"),
            ("failed\nexit status: 1\naddress in use".into(), false),
            "a short cause chain is never hidden"
        );
        assert_eq!(banner_summary("1\n2\n3\n4\n5"), ("1\n2\n3\n4".into(), true));
        assert_eq!(banner_summary("only line\n"), ("only line".into(), false));
        assert_eq!(banner_summary(""), ("".into(), false));
        let long = "ｱ".repeat(BANNER_SUMMARY_CHARS + 1);
        let (summary, clipped) = banner_summary(&long);
        assert!(clipped && summary.ends_with('…'));
        assert_eq!(summary.chars().count(), BANNER_SUMMARY_CHARS + 1);

        let context = egui::Context::default();
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                banner(ui, Tone::Error, "what\nwhy\nwhere\nwhen\ndetails", true);
            });
        };
        let _ = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
        let output = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
        for text in ["what\nwhy\nwhere\nwhen", "Full message"] {
            assert!(super::super::tests::text_position(&output, text).is_some());
        }
        let whole = "what\nwhy\nwhere\nwhen\ndetails";
        assert!(super::super::tests::text_position(&output, whole).is_none());
    }

    #[test]
    fn labelled_fields_keep_their_label_beside_typed_text() {
        let context = egui::Context::default();
        let mut value = "coffee.ko".to_owned();
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                text_field(ui, "Contract", "path/to/contract.ko", &mut value);
            });
        };
        let _ = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
        let output = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
        for text in ["Contract", "coffee.ko"] {
            assert!(super::super::tests::text_position(&output, text).is_some());
        }
        assert!(super::super::tests::text_position(&output, "path/to/contract.ko").is_none());
    }

    #[test]
    fn banners_report_dismissal_only_when_allowed() {
        for dismissible in [false, true] {
            let context = egui::Context::default();
            let mut dismissed = false;
            let mut draw = |context: &mut egui::Ui| {
                egui::CentralPanel::default().show(context, |ui| {
                    dismissed |= banner(ui, Tone::Error, "exact original failure", dismissible);
                });
            };
            let _ = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
            let output = super::super::tests::render_frame(&context, Vec::new(), &mut draw);
            assert!(
                super::super::tests::text_position(&output, "exact original failure").is_some()
            );
            assert!(!dismissed);
        }
    }
}
