//! The 1980s terminal look shared by every page: neon fades, key caps and scan lines.
use super::MONITOR_THEME as T;
use ratatui::{
    buffer::Buffer,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

/// Mix two RGB colors. `step` runs from 0 (all `from`) to `steps` (all `to`).
pub fn blend(from: Color, to: Color, step: usize, steps: usize) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(to_r, to_g, to_b)) = (from, to) else {
        return from;
    };
    let steps = steps.max(1);
    let step = step.min(steps);
    let mix = |from: u8, to: u8| {
        let sum = usize::from(from) * (steps - step) + usize::from(to) * step;
        u8::try_from(sum / steps).unwrap_or(u8::MAX)
    };
    Color::Rgb(mix(r, to_r), mix(g, to_g), mix(b, to_b))
}

/// Letters fade from the first accent to the second, like a chrome logo.
pub fn logo(text: &str) -> Vec<Span<'static>> {
    let last = text.chars().count().saturating_sub(1);
    text.chars()
        .enumerate()
        .map(|(i, letter)| {
            let style = Style::default()
                .fg(blend(T.accent, T.accent_alt, i, last))
                .add_modifier(Modifier::BOLD);
            Span::styled(letter.to_string(), style)
        })
        .collect()
}

/// Light up the key at the start of each hint. Two spaces separate hints.
pub fn key_hints(text: &str) -> Line<'static> {
    let mut line = Line::default();
    for (i, hint) in text.split("  ").enumerate() {
        if i > 0 {
            line.push_span("  ");
        }
        let start = hint.len() - hint.trim_start().len();
        let end = hint[start..]
            .find([' ', ':'])
            .map_or(hint.len(), |len| start + len);
        line.push_span(Span::styled(
            hint[..end].to_owned(),
            Style::default().fg(T.accent).add_modifier(Modifier::BOLD),
        ));
        line.push_span(Span::styled(
            hint[end..].to_owned(),
            Style::default().fg(T.muted),
        ));
    }
    line
}

/// Finish a drawn frame: fade plain borders across the screen and darken every
/// other panel row. Health colors, selections and text stay as drawn.
pub fn finish(buffer: &mut Buffer) {
    let area = buffer.area;
    let last = usize::from(area.width.saturating_sub(1));
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buffer[(x, y)];
            if cell.fg == T.border {
                cell.fg = blend(T.border, T.border_end, usize::from(x - area.x), last);
            }
            if cell.bg == T.panel && (y - area.y) % 2 == 1 {
                cell.bg = T.scan_line;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn blend_reaches_both_ends_and_leaves_named_colors_alone() {
        let (from, to) = (Color::Rgb(0, 200, 10), Color::Rgb(100, 0, 10));
        assert_eq!(blend(from, to, 0, 4), from);
        assert_eq!(blend(from, to, 2, 4), Color::Rgb(50, 100, 10));
        assert_eq!(blend(from, to, 9, 4), to);
        assert_eq!(blend(from, to, 0, 0), from);
        assert_eq!(blend(Color::Black, to, 1, 2), Color::Black);
    }

    #[test]
    fn logo_fades_without_changing_its_text() {
        let spans = logo("IROHA");
        let text: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, "IROHA");
        assert_eq!(spans[0].style.fg, Some(T.accent));
        assert_eq!(spans[4].style.fg, Some(T.accent_alt));
        assert!(logo("").is_empty());
    }

    #[test]
    fn key_hints_highlight_keys_and_preserve_the_text() {
        for text in [
            " q quit  m music on  f:all  PgUp/Dn",
            "x",
            "",
            "   Enter apply",
        ] {
            assert_eq!(key_hints(text).to_string(), text);
        }
        let line = key_hints(" q quit  f:all");
        let keys: Vec<_> = line
            .spans
            .iter()
            .filter(|span| span.style.fg == Some(T.accent))
            .map(|span| span.content.trim())
            .collect();
        assert_eq!(keys, ["q", "f"]);
    }

    #[test]
    fn finish_only_recolors_plain_borders_and_panel_rows() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, 2));
        buffer.set_style(buffer.area, Style::default().fg(T.border).bg(T.panel));
        buffer[(1, 1)].set_fg(T.danger).set_bg(T.selected_bg);
        finish(&mut buffer);
        assert_eq!(buffer[(0, 0)].fg, T.border);
        assert_eq!(buffer[(2, 0)].fg, T.border_end);
        assert_eq!(buffer[(0, 0)].bg, T.panel);
        assert_eq!(buffer[(0, 1)].bg, T.scan_line);
        assert_eq!(buffer[(1, 1)].fg, T.danger);
        assert_eq!(buffer[(1, 1)].bg, T.selected_bg);
    }
}
