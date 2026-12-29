//! Animated festival scene for `iroha_monitor`, drawn like a 1980s arcade title.
//!
//! A torii stands before a striped sun, with Mt. Fuji and a neon sign on either
//! side. A perspective grid scrolls towards the viewer and a koi swims along the
//! horizon. The bottom row plots the breath of the Etenraku percussion cycle, which
//! swells into its strong taiko stroke. The scene fills any area it is given.
use crate::{etenraku, neon::blend};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::Span,
    widgets::Widget,
};

/// Lintel, inscribed tablet, tie beam and pillars.
const TORII: [&str; 7] = [
    "▀██▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄██▀",
    "  ▀▀██▀▀▀▀▀▀▀▀▀▀▀▀██▀▀  ",
    "    ██     祭     ██    ",
    " ▀▀▀██▀▀▀▀▀▀▀▀▀▀▀▀██▀▀▀ ",
    "    ██            ██    ",
    "    ██            ██    ",
    "    ██            ██    ",
];
/// The name of the tune, one character to a row.
const SIGN: [&str; 5] = ["╭──╮", "│越│", "│天│", "│楽│", "╰──╯"];
const FUJI_ROWS: i32 = 4;
/// Koi sprite frames skimming the horizon.
const KOI_FRAMES: [&str; 4] = ["<><", "≋><", "<>≋", "<><≋"];
const BREATH_BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
/// Animation steps between two grid lines.
const GRID_STEPS: usize = 4;
const GRID_LINES: usize = 5;
/// Every phase returns to its start after this many steps.
const PHASES: usize = 960;

struct Palette {
    stars: [char; 4],
    star: Color,
    sun_top: Color,
    sun_base: Color,
    gate: Color,
    fuji: Color,
    sign: Color,
    grid_far: Color,
    grid_near: Color,
}
const NIGHT: Palette = Palette {
    stars: ['·', '✧', '✦', '·'],
    star: Color::Rgb(142, 160, 255),
    sun_top: Color::Rgb(255, 224, 92),
    sun_base: Color::Rgb(255, 40, 150),
    gate: Color::Rgb(92, 246, 255),
    fuji: Color::Rgb(150, 96, 255),
    sign: Color::Rgb(255, 72, 196),
    grid_far: Color::Rgb(88, 34, 150),
    grid_near: Color::Rgb(0, 214, 255),
};
const DAWN: Palette = Palette {
    stars: ['·', '✶', '✧', '·'],
    star: Color::Rgb(255, 196, 150),
    sun_top: Color::Rgb(255, 246, 178),
    sun_base: Color::Rgb(255, 92, 52),
    gate: Color::Rgb(255, 82, 120),
    fuji: Color::Rgb(255, 142, 92),
    sign: Color::Rgb(255, 214, 96),
    grid_far: Color::Rgb(116, 40, 78),
    grid_near: Color::Rgb(255, 172, 72),
};
const SAKURA: Palette = Palette {
    stars: ['·', '❀', '✿', '❁'],
    star: Color::Rgb(255, 176, 214),
    sun_top: Color::Rgb(255, 226, 240),
    sun_base: Color::Rgb(255, 84, 172),
    gate: Color::Rgb(178, 124, 255),
    fuji: Color::Rgb(214, 128, 232),
    sign: Color::Rgb(120, 244, 214),
    grid_far: Color::Rgb(96, 42, 112),
    grid_near: Color::Rgb(255, 138, 210),
};

#[derive(Debug, Clone, Copy, Default)]
pub enum AsciiTheme {
    #[default]
    Night,
    Dawn,
    Sakura,
}
impl AsciiTheme {
    fn palette(self) -> &'static Palette {
        match self {
            Self::Night => &NIGHT,
            Self::Dawn => &DAWN,
            Self::Sakura => &SAKURA,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct AsciiConfig {
    pub speed: u16,
    pub theme: AsciiTheme,
}
impl Default for AsciiConfig {
    fn default() -> Self {
        Self {
            speed: 1,
            theme: AsciiTheme::Night,
        }
    }
}

/// Advances and draws the scene.
#[derive(Debug, Clone, Copy, Default)]
pub struct AsciiAnimator {
    phase: usize,
    config: AsciiConfig,
}
impl AsciiAnimator {
    pub fn with_config(config: AsciiConfig) -> Self {
        Self { phase: 0, config }
    }
    /// Advance the internal animation state.
    pub fn advance(&mut self) {
        self.phase = (self.phase + usize::from(self.config.speed.max(1))) % PHASES;
    }
}
impl Widget for &AsciiAnimator {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        let floor = i32::from(area.height * 2 / 5).max(1);
        let horizon = i32::from(area.height) - floor - 1;
        let mut scene = Scene {
            buf,
            area,
            palette: self.config.theme.palette(),
            phase: self.phase,
            center: i32::from(area.width) / 2,
            horizon,
        };
        scene.stars();
        scene.grid(floor - 1);
        scene.fuji();
        scene.sun();
        scene.horizon();
        scene.torii();
        scene.sign();
        scene.breath();
    }
}

/// One frame. Coordinates are relative to the area and may lie outside it.
struct Scene<'a> {
    buf: &'a mut Buffer,
    area: Rect,
    palette: &'static Palette,
    phase: usize,
    center: i32,
    horizon: i32,
}
impl Scene<'_> {
    fn width(&self) -> i32 {
        i32::from(self.area.width)
    }
    fn put(&mut self, x: i32, y: i32, glyph: char, color: Color) {
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            return;
        };
        if x < self.area.width && y < self.area.height {
            self.buf[(self.area.x + x, self.area.y + y)]
                .set_char(glyph)
                .set_fg(color);
        }
    }
    /// Draw the visible glyphs of a sprite row. A wide glyph needs both columns.
    fn sprite(&mut self, x: i32, y: i32, row: &str, color: Color) {
        let mut x = x;
        for glyph in row.chars() {
            let text = glyph.to_string();
            let width = i32::try_from(Span::raw(text.as_str()).width()).unwrap_or(1);
            if width == 1 && glyph != ' ' {
                self.put(x, y, glyph, color);
            } else if width == 2
                && (0..i32::from(self.area.height)).contains(&y)
                && x >= 0
                && x + 1 < self.width()
                && let (Ok(dx), Ok(dy)) = (u16::try_from(x), u16::try_from(y))
            {
                let style = Style::default().fg(color);
                self.buf
                    .set_string(self.area.x + dx, self.area.y + dy, text, style);
            }
            x += width;
        }
    }
    fn stars(&mut self) {
        for y in 0..self.horizon {
            for x in 0..self.width() {
                // A fixed scatter keeps every star in place while it twinkles.
                let seed = (x * 73 + y * 179 + x * y * 31).rem_euclid(211);
                if seed % 47 == 5 {
                    let twinkle = self.phase / 2 + usize::try_from(seed).unwrap_or(0);
                    let glyph = self.palette.stars[twinkle % self.palette.stars.len()];
                    self.put(x, y, glyph, self.palette.star);
                }
            }
        }
    }
    /// A disc at two pixels per row. Widening slits cut its lower half.
    fn sun(&mut self) {
        let radius = self.sun_radius();
        let middle = 2 * self.horizon - radius * 2 / 5;
        let lit = |x: i32, pixel: i32| {
            let (dx, dy) = (2 * x + 1, 2 * (pixel - middle) + 1);
            let slit = pixel >= middle - 1 && {
                let below = pixel - middle + 1;
                below % 4 < 1 + below * 2 / radius.max(1)
            };
            dx * dx + dy * dy <= 4 * radius * radius && !slit
        };
        let rows = usize::try_from(radius).unwrap_or(0);
        for y in 0..self.horizon {
            let below_top = usize::try_from(y - (middle - radius) / 2).unwrap_or(0);
            let color = blend(
                self.palette.sun_top,
                self.palette.sun_base,
                below_top,
                rows * 7 / 10,
            );
            for x in -radius..radius {
                let glyph = match (lit(x, 2 * y), lit(x, 2 * y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => continue,
                };
                self.put(self.center + x, y, glyph, color);
            }
        }
    }
    fn sun_radius(&self) -> i32 {
        (self.width() / 4).min(self.horizon * 4 / 3)
    }
    fn fuji(&mut self) {
        let color = self.palette.fuji;
        let peak = self.center - self.sun_radius() - 9;
        let top = self.horizon - FUJI_ROWS;
        self.sprite(peak - 1, top - 1, "▁▁▁", color);
        for row in 0..FUJI_ROWS {
            // The mountain hides the stars behind it.
            for x in peak - 1 - 2 * row..peak + 2 + 2 * row {
                self.put(x, top + row, ' ', color);
            }
            self.sprite(peak - 3 - 2 * row, top + row, "▁╱", color);
            self.sprite(peak + 2 + 2 * row, top + row, "╲▁", color);
        }
        self.sprite(peak - 1, top + 2, "富士", color);
    }
    fn torii(&mut self) {
        let top = self.horizon - 7;
        for (y, row) in (top..).zip(TORII) {
            self.sprite(self.center - 12, y, row, self.palette.gate);
        }
    }
    fn sign(&mut self) {
        let left = self.center + self.sun_radius() + 5;
        // Keep the whole sign on screen, or leave it out.
        if self.horizon < 5 || left + 4 > self.width() {
            return;
        }
        // A tired tube dims for one step in every seven.
        let color = if self.phase % 7 == 3 {
            blend(self.palette.sign, self.palette.grid_far, 2, 3)
        } else {
            self.palette.sign
        };
        for (y, row) in (self.horizon - 5..).zip(SIGN) {
            self.sprite(left, y, row, color);
        }
    }
    fn horizon(&mut self) {
        for x in 0..self.width() {
            self.put(x, self.horizon, '━', self.palette.sun_base);
        }
        let koi = KOI_FRAMES[self.phase % KOI_FRAMES.len()];
        let swim = i32::try_from(self.phase).unwrap_or(0) % (self.width() + 8);
        self.sprite(swim - 4, self.horizon, koi, self.palette.sun_top);
    }
    /// Lines fan out from the horizon and cross rows that quicken as they near.
    fn grid(&mut self, rows: i32) {
        let near = usize::try_from(rows).unwrap_or(0);
        let phase = self.phase % GRID_STEPS;
        let crossings: Vec<_> = (0..GRID_LINES)
            .map(|line| {
                let depth = line * GRID_STEPS + phase;
                let full = GRID_LINES * GRID_STEPS;
                near * depth * depth / (full * full) + 1
            })
            .collect();
        for row in 1..=near {
            let color = blend(self.palette.grid_far, self.palette.grid_near, row, near);
            let y = self.horizon + i32::try_from(row).unwrap_or(0);
            if crossings.contains(&row) {
                for x in 0..self.width() {
                    self.put(x, y, '─', color);
                }
            }
            let spacing = 3 + 11 * i32::try_from(row).unwrap_or(0) / rows.max(1);
            for line in 0..=self.center / spacing + 1 {
                let glyphs = if line == 0 {
                    ['│'; 2]
                } else {
                    ['╱', '╲']
                };
                self.put(self.center - line * spacing, y, glyphs[0], color);
                self.put(self.center + line * spacing, y, glyphs[1], color);
            }
        }
    }
    /// Two percussion cycles across the bottom row, scrolling a beat per step.
    fn breath(&mut self) {
        let y = i32::from(self.area.height) - 1;
        for x in 0..self.area.width {
            let level = breath_level(self.phase, x, self.area.width);
            let color = blend(
                self.palette.grid_near,
                self.palette.sun_base,
                level,
                BREATH_BARS.len() - 1,
            );
            self.put(i32::from(x), y, BREATH_BARS[level], color);
        }
    }
}

/// Bar height for one column of the breath plot.
fn breath_level(phase: usize, column: u16, width: u16) -> usize {
    let cycle = etenraku::HYOSHI_BEATS;
    let scroll = f32::from(u16::try_from(phase).unwrap_or(0));
    let beat = 2.0 * cycle * f32::from(column) / f32::from(width.max(1)) + scroll;
    let breath = etenraku::hyoshi_breath_scalar(beat);
    (1..8_u8)
        .filter(|&bar| breath >= 0.45 + 0.55 * f32::from(bar) / 8.0)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEMES: [AsciiTheme; 3] = [AsciiTheme::Night, AsciiTheme::Dawn, AsciiTheme::Sakura];

    fn draw(animator: &AsciiAnimator, width: u16, height: u16) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
        animator.render(buffer.area, &mut buffer);
        buffer
    }
    fn text(buffer: &Buffer) -> String {
        buffer
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }

    #[test]
    fn scene_shows_the_sun_gate_mountain_sign_and_koi() {
        let mut animator = AsciiAnimator::default();
        for _ in 0..8 {
            animator.advance();
        }
        let scene = text(&draw(&animator, 72, 24));
        for part in ["█", "祭", "富 士", "╱", "越", "天", "楽", "<><", "━", "─"] {
            assert!(scene.contains(part), "missing {part} in {scene}");
        }
    }

    #[test]
    fn every_theme_and_size_stays_inside_its_area() {
        for theme in THEMES {
            let mut animator = AsciiAnimator::with_config(AsciiConfig { speed: 7, theme });
            for (width, height) in (0..90).step_by(3).zip((0..30).cycle()) {
                let mut buffer = Buffer::empty(Rect::new(0, 0, width + 2, height + 2));
                animator.render(Rect::new(1, 1, width, height), &mut buffer);
                for (index, cell) in buffer.content().iter().enumerate() {
                    let (x, y) = buffer.pos_of(index);
                    let inside = (1..=width).contains(&x) && (1..=height).contains(&y);
                    assert!(
                        inside || cell.symbol() == " ",
                        "{width}x{height} at {x},{y}"
                    );
                }
                animator.advance();
            }
        }
    }

    #[test]
    fn oversized_areas_are_clipped_to_the_buffer() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 20, 8));
        AsciiAnimator::default().render(Rect::new(10, 2, 80, 40), &mut buffer);
        assert_ne!(text(&buffer).trim(), "");
    }

    #[test]
    fn animation_moves_and_speed_skips_steps() {
        let mut slow = AsciiAnimator::default();
        let first = draw(&slow, 60, 20);
        slow.advance();
        assert_ne!(first, draw(&slow, 60, 20));
        slow.advance();
        slow.advance();
        let mut fast = AsciiAnimator::with_config(AsciiConfig {
            speed: 3,
            ..AsciiConfig::default()
        });
        fast.advance();
        assert_eq!(draw(&slow, 60, 20), draw(&fast, 60, 20));
        fast.phase = PHASES - 1;
        fast.advance();
        assert_eq!(fast.phase, 2);
    }

    #[test]
    fn themes_change_colors_and_sakura_scatters_petals() {
        let frames = THEMES.map(|theme| {
            draw(
                &AsciiAnimator::with_config(AsciiConfig { speed: 1, theme }),
                72,
                24,
            )
        });
        assert_ne!(frames[0], frames[1]);
        assert_ne!(frames[1], frames[2]);
        assert!(text(&frames[2]).contains(['❀', '✿', '❁']));
    }

    #[test]
    fn breath_swells_into_the_strong_stroke() {
        // Column 16 of 64 is beat 8, the taiko stroke in the middle of a cycle.
        let levels: Vec<_> = (0..64).map(|x| breath_level(0, x, 64)).collect();
        assert_eq!(levels[0], 0);
        assert_eq!(levels[16], BREATH_BARS.len() - 1);
        assert!(levels[..=16].is_sorted());
        assert_eq!(levels[..32], levels[32..]);
        assert_eq!(breath_level(8, 0, 64), levels[16]);
    }
}
