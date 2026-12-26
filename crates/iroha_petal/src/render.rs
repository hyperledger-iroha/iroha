//! Reference software renderer.
//!
//! The picture is black, with four sakura-blossom finders in the canvas corners,
//! three dotted rings, and inside them a field of petals on concentric bands, each
//! lit petal turned about its centre by its turn. A lit petal whose centre lies
//! inside the `天` is drawn in the light colour, the others in sakura pink, over a
//! faint backdrop of the `天` itself, so the character shows through the storm of
//! petals. Above and below that square, the card's two bands show rows of
//! katakana tiles (see [`crate::kana`]): a light tile filled light with its glyph
//! in ink, a dark tile black with its glyph shaded from pink to ice like the
//! three rings. When strokes span less than two pixels and the gap spans at
//! least one, the bands integrate coverage at eighth-pixel resolution.
//! Platform SDKs may draw with their own 2D APIs as long as geometry, turns, glyphs and polarity match this
//! renderer.

use crate::image::Rgb;
use crate::lanes::FrameCells;
use crate::layout::{
    BACKDROP_RADIUS, BAND_COUNT, BAND_INNER, BAND_OFFSETS, BAND_SLOTS, BAND_SPACING, CANVAS,
    CARD_HEIGHT, CENTER, DOT_RADIUS, FINDER_CENTERS, FINDER_CORE, FINDER_OUTER, FINDER_PETALS,
    FINDER_STAMEN_DISTANCE, FINDER_STAMEN_RADIUS, KANA_ROWS, PETAL_HALF_LENGTH, RING_COUNT,
    RING_RADII, RING_SLOTS, SQUARE_TOP, band_phase, band_radius, cell_angle, cell_center,
    cell_light, finder_lit, in_mask, kana_inked, kana_inside, kana_tile_at, kana_tiles, petal_lit,
    ring_offset,
};
use crate::turns::turn_angle;

/// Colours of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Background.
    pub background: [u8; 3],
    /// Finder petals, petals inside the `天` and light katakana tiles.
    pub light: [u8; 3],
    /// Finder centres and stamens, petals outside the `天` and the inner accent colour.
    pub pink: [u8; 3],
    /// Outer accent colour for the ring dots and glyphs on dark tiles.
    pub ice: [u8; 3],
    /// The faint `天` drawn under the petals.
    pub backdrop: [u8; 3],
    /// Glyphs on light katakana tiles.
    pub ink: [u8; 3],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: [0, 0, 0],
            light: [255, 238, 255],
            pink: [255, 168, 216],
            ice: [136, 222, 255],
            backdrop: [38, 10, 78],
            ink: [17, 3, 32],
        }
    }
}

impl Palette {
    /// Interpolate once per ring or row, rounding each sRGB channel half up.
    fn accents<const N: usize>(&self) -> [[u8; 3]; N] {
        let n = N - 1;
        std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                let sum = usize::from(self.pink[k]) * (n - i) + usize::from(self.ice[k]) * i;
                ((sum + n / 2) / n) as u8
            })
        })
    }
}

/// Rendering options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    /// Output width in pixels; the card is [`card_height_px`] pixels tall.
    pub size: usize,
    /// Samples per pixel side (1–4). Narrow katakana use their own coverage grid.
    pub supersample: usize,
    /// Colours.
    pub palette: Palette,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            size: 1024,
            supersample: 3,
            palette: Palette::default(),
        }
    }
}

mod kana;
use kana::KanaRaster;
mod prepared;
pub use prepared::StreamRenderer;

enum Mark {
    Dot(usize, usize),
    Petal(usize, f64, f64),
}

struct Shader {
    palette: Palette,
    rings: [[u8; 3]; RING_COUNT],
    rows: [[u8; 3]; KANA_ROWS],
    stamens: [(f64, f64); FINDER_PETALS],
}

impl Shader {
    fn new(options: &RenderOptions) -> Self {
        Self {
            palette: options.palette,
            rings: options.palette.accents(),
            rows: options.palette.accents(),
            stamens: std::array::from_fn(|k| {
                use core::f64::consts::{FRAC_PI_2, TAU};
                let angle = -FRAC_PI_2 + TAU * k as f64 / FINDER_PETALS as f64;
                let d = f64::from(FINDER_STAMEN_DISTANCE);
                (d * angle.cos(), d * angle.sin())
            }),
        }
    }
    fn petal_colour(&self, cell: usize) -> [u8; 3] {
        if cell_light(cell) {
            self.palette.light
        } else {
            self.palette.pink
        }
    }

    fn finder(&self, dx: f64, dy: f64) -> [u8; 3] {
        if !finder_lit(dx, dy) {
            return self.palette.background;
        }
        if dx * dx + dy * dy <= f64::from(FINDER_CORE).powi(2)
            || self.stamens.iter().any(|&(x, y)| {
                (dx - x).powi(2) + (dy - y).powi(2) <= f64::from(FINDER_STAMEN_RADIUS).powi(2)
            })
        {
            return self.palette.pink;
        }
        self.palette.light
    }

    fn petal(
        &self,
        x: f64,
        y: f64,
        radius: f64,
        theta: f64,
        mut visible: impl FnMut(Mark) -> bool,
    ) -> Option<[u8; 3]> {
        let reach = f64::from(PETAL_HALF_LENGTH);
        let nearest = ((radius - f64::from(BAND_INNER)) / f64::from(BAND_SPACING)).round();
        for band in [nearest - 1.0, nearest, nearest + 1.0] {
            if band < 0.0 || band >= BAND_COUNT as f64 {
                continue;
            }
            let band = band as usize;
            if (radius - f64::from(band_radius(band))).abs() > reach {
                continue;
            }
            let slots = f64::from(BAND_SLOTS[band]);
            let around = (theta / core::f64::consts::TAU * slots - band_phase(band)).round() as i64;
            for slot in [around - 1, around, around + 1] {
                let cell = BAND_OFFSETS[band] + slot.rem_euclid(slots as i64) as usize;
                if visible(Mark::Petal(cell, x, y)) {
                    return Some(self.petal_colour(cell));
                }
            }
        }
        None
    }

    fn sample(&self, cells: &FrameCells, x: f64, y: f64) -> [u8; 3] {
        if !(0.0..f64::from(CANVAS)).contains(&y) {
            return self.kana(cells, x, y);
        }
        self.shade(x, y, |mark| match mark {
            Mark::Dot(slot, _) => cells.dots[slot],
            Mark::Petal(cell, x, y) => {
                cells.petals[cell] && {
                    let (cx, cy) = cell_center(cell);
                    petal_lit(
                        x - cx,
                        y - cy,
                        cell_angle(cell) + turn_angle(cells.turns[cell]),
                    )
                }
            }
        })
    }

    fn shade(&self, x: f64, y: f64, mut visible: impl FnMut(Mark) -> bool) -> [u8; 3] {
        let p = &self.palette;
        for &(fx, fy) in &FINDER_CENTERS {
            let (dx, dy) = (x - f64::from(fx), y - f64::from(fy));
            if (dx * dx + dy * dy).sqrt() <= f64::from(FINDER_OUTER) {
                return self.finder(dx, dy);
            }
        }
        let (dx, dy) = (x - f64::from(CENTER), y - f64::from(CENTER));
        let radius = (dx * dx + dy * dy).sqrt();
        let mut theta = dy.atan2(dx);
        if theta < 0.0 {
            theta += core::f64::consts::TAU;
        }
        // ring dots
        for ring in 0..RING_COUNT {
            let ring_radius = f64::from(RING_RADII[ring]);
            if (radius - ring_radius).abs() > f64::from(DOT_RADIUS) {
                continue;
            }
            let slots = RING_SLOTS[ring];
            let slot = ((theta / core::f64::consts::TAU * slots as f64).round() as usize) % slots;
            let angle = core::f64::consts::TAU * slot as f64 / slots as f64;
            let (px, py) = (ring_radius * angle.cos(), ring_radius * angle.sin());
            if ((dx - px).powi(2) + (dy - py).powi(2)).sqrt() <= f64::from(DOT_RADIUS)
                && visible(Mark::Dot(ring_offset(ring) + slot, ring))
            {
                return self.rings[ring];
            }
        }
        // petals, then the faint 天 under them
        if radius <= f64::from(BACKDROP_RADIUS) {
            if let Some(colour) = self.petal(x, y, radius, theta, visible) {
                return colour;
            }
            if in_mask(x, y) {
                return p.backdrop;
            }
        }
        p.background
    }

    /// The colour of a katakana tile at the square-coordinate point `(x, y)` outside the square,
    /// or the background between tiles.
    fn kana(&self, cells: &FrameCells, x: f64, y: f64) -> [u8; 3] {
        let p = &self.palette;
        let Some((tile, u, v)) = kana_tile_at(x, y) else {
            return p.background;
        };
        if !kana_inside(u, v) {
            return p.background;
        }
        let symbol = cells.kana[tile];
        match (kana_inked(symbol.glyph, u, v), symbol.light) {
            (true, true) => p.ink,
            (false, true) => p.light,
            (true, false) => self.rows[tile_row(tile)],
            (false, false) => p.background,
        }
    }
}

fn tile_row(index: usize) -> usize {
    let tile = &kana_tiles()[index];
    let row = usize::from(tile.row);
    if tile.band == 0 {
        KANA_ROWS - 1 - row
    } else {
        row
    }
}

/// Height in pixels of a card rendered `size` pixels wide: `size · 1668 / 1024`, rounded.
#[must_use]
pub fn card_height_px(size: usize) -> usize {
    let height = size as f64 * f64::from(CARD_HEIGHT) / f64::from(CANVAS);
    (height + 0.5).floor() as usize
}

/// Renders one frame: the card, `options.size` pixels wide and [`card_height_px`] tall, whose
/// square starts [`SQUARE_TOP`] units below the top edge.
///
/// # Panics
/// Panics when `options.size` is zero or `options.supersample` is outside 1–4.
#[must_use]
pub fn render(cells: &FrameCells, options: &RenderOptions) -> Rgb {
    render_rows(
        cells,
        options,
        card_height_px(options.size),
        f64::from(SQUARE_TOP),
        KanaRaster::new(options.size, options.palette).as_ref(),
    )
}

/// Renders only the square of the card, `options.size` pixels on a side: the decoder's own unit
/// tests work on bare squares.
#[cfg(test)]
pub(crate) fn render_square(cells: &FrameCells, options: &RenderOptions) -> Rgb {
    render_rows(cells, options, options.size, 0.0, None)
}

fn pixel_sum(
    px: usize,
    py: usize,
    s: usize,
    unit: f64,
    top: f64,
    mut sample: impl FnMut(f64, f64) -> [u8; 3],
) -> [i16; 3] {
    let mut acc = [0i16; 3];
    for sy in 0..s {
        for sx in 0..s {
            let x = (px as f64 + (sx as f64 + 0.5) / s as f64) * unit;
            let y = (py as f64 + (sy as f64 + 0.5) / s as f64) * unit - top;
            let c = sample(x, y);
            for k in 0..3 {
                acc[k] += i16::from(c[k]);
            }
        }
    }
    acc
}

fn average(acc: [i16; 3], s: usize) -> [u8; 3] {
    let n = (s * s) as i16;
    acc.map(|v| ((v + n / 2) / n) as u8)
}

/// Rows fully outside the square can be filled before placing the two bands.
/// Boundary pixels retain the requested supersampling of the square.
fn band_row(y: usize, width: usize) -> bool {
    let edge = f64::from(SQUARE_TOP) * width as f64 / f64::from(CANVAS);
    y + 1 <= edge.floor() as usize || y >= width + edge.ceil() as usize
}

/// Renders `height` pixel rows of the card, the first `top` canvas units above the square's top
/// edge.
fn render_rows(
    cells: &FrameCells,
    options: &RenderOptions,
    height: usize,
    top: f64,
    raster: Option<&KanaRaster>,
) -> Rgb {
    assert!(options.size > 0 && (1..=4).contains(&options.supersample));
    let shader = Shader::new(options);
    let size = options.size;
    let s = options.supersample;
    let unit = f64::from(CANVAS) / size as f64;
    let mut data = vec![0u8; size * height * 3];
    for py in 0..height {
        if raster.is_some() && band_row(py, size) {
            data[py * size * 3..(py + 1) * size * 3]
                .as_chunks_mut::<3>()
                .0
                .fill(options.palette.background);
            continue;
        }
        for px in 0..size {
            let at = (py * size + px) * 3;
            data[at..at + 3].copy_from_slice(&average(
                pixel_sum(px, py, s, unit, top, |x, y| shader.sample(cells, x, y)),
                s,
            ));
        }
    }
    if let Some(raster) = raster {
        raster.paint(cells, size, &mut data);
    }
    Rgb {
        width: size,
        height,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes::{D_DATA, FIELD_DATA, Lane, encode_lane};
    use crate::layout::{FIELD_CELLS, TOTAL_SLOTS};

    fn cells(seed: u8) -> FrameCells {
        let d: Vec<u8> = (0..D_DATA as u8)
            .map(|b| b.wrapping_mul(13) ^ seed)
            .collect();
        let fields: Vec<Vec<u8>> = (0..4u8)
            .map(|s| {
                let data: Vec<u8> = (0..FIELD_DATA as u8)
                    .map(|b| b.wrapping_mul(17).wrapping_add(s) ^ seed)
                    .collect();
                encode_lane(Lane::Field(s), &data)
            })
            .collect();
        FrameCells::from_words(
            &encode_lane(Lane::D, &d),
            [&fields[0], &fields[1], &fields[2], &fields[3]],
        )
    }

    #[test]
    fn accents_keep_a_uniform_luma_across_the_rings_and_bands() {
        let palette = Palette::default();
        let rings = palette.accents::<RING_COUNT>();
        assert_eq!(rings, [palette.pink, [196, 195, 236], palette.ice]);
        let rows = palette.accents::<KANA_ROWS>();
        assert_eq!(rows[0], palette.pink);
        assert_eq!(rows[9], palette.ice);
        let strip = Rgb {
            width: rings.len() + rows.len(),
            height: 1,
            data: rings.into_iter().chain(rows).flatten().collect(),
        };
        assert!(strip.to_luma().data.iter().all(|y| (199..=200).contains(y)));
    }

    #[test]
    fn finders_are_solid_blossoms_and_corners_are_otherwise_black() {
        let image = render(
            &cells(1),
            &RenderOptions {
                size: 256,
                supersample: 2,
                palette: Palette::default(),
            },
        );
        let scale = 256.0 / 1024.0;
        let top = (f64::from(SQUARE_TOP) * scale) as usize;
        let at = |x: usize, y: usize| image.data[((y + top) * 256 + x) * 3];
        let (fx, fy) = (
            f64::from(FINDER_CENTERS[0].0) * scale,
            f64::from(FINDER_CENTERS[0].1) * scale,
        );
        assert!(at(fx as usize, fy as usize) > 200, "core must be lit");
        assert!(
            at(fx as usize, (fy - 34.0 * scale) as usize) > 200,
            "upper petal must be lit"
        );
        assert!(
            at((fx + 20.0 * scale) as usize, (fy + 20.0 * scale) as usize) > 200,
            "blossom body must be lit"
        );
        assert_eq!(at(2, 255), 0);
    }

    #[test]
    fn each_finder_has_a_pink_heart_and_five_stamens_within_the_light_petals() {
        let palette = Palette::default();
        let image = render_square(
            &cells(1),
            &RenderOptions {
                supersample: 1,
                ..RenderOptions::default()
            },
        );
        for (x, y) in FINDER_CENTERS {
            let at = |angle: f64, distance: f64| {
                let px = (f64::from(x) + distance * angle.cos()) as usize;
                let py = (f64::from(y) + distance * angle.sin()) as usize;
                let offset = (py * image.width + px) * 3;
                &image.data[offset..offset + 3]
            };
            assert_eq!(at(0.0, 0.0), palette.pink);
            for k in 0..FINDER_PETALS {
                let angle = (-90.0 + 72.0 * k as f64).to_radians();
                assert_eq!(at(angle, 26.0), palette.pink);
                for distance in [16.0, 36.0, 50.0] {
                    assert_eq!(at(angle, distance), palette.light);
                }
                assert_eq!(at(angle, 58.0), palette.background);
            }
        }
    }

    #[test]
    fn lit_petals_are_drawn_in_their_colour_and_dark_cells_show_the_backdrop() {
        let frame = cells(2);
        let image = render(
            &frame,
            &RenderOptions {
                size: 1024,
                supersample: 1,
                palette: Palette::default(),
            },
        );
        let palette = Palette::default();
        for cell in 0..FIELD_CELLS {
            let (x, y) = cell_center(cell);
            let at = ((y as usize + SQUARE_TOP as usize) * 1024 + x as usize) * 3;
            let pixel = [image.data[at], image.data[at + 1], image.data[at + 2]];
            let expected = match (frame.petals[cell], cell_light(cell)) {
                (true, true) => palette.light,
                (true, false) => palette.pink,
                (false, _) if in_mask(x.floor() + 0.5, y.floor() + 0.5) => palette.backdrop,
                (false, _) => palette.background,
            };
            assert_eq!(pixel, expected, "cell {cell}");
        }
    }

    #[test]
    fn lit_dots_are_drawn_and_unlit_slots_are_black() {
        let frame = cells(3);
        let image = render(
            &frame,
            &RenderOptions {
                size: 1024,
                supersample: 1,
                palette: Palette::default(),
            },
        );
        let palette = Palette::default();
        let colors = [palette.pink, [196, 195, 236], palette.ice];
        let mut checked = 0;
        for (ring, &slots) in RING_SLOTS.iter().enumerate() {
            for slot in 0..slots {
                let (x, y) = crate::layout::slot_center(ring, slot);
                let at = ((y as usize + SQUARE_TOP as usize) * 1024 + x as usize) * 3;
                let expected = if frame.dots[ring_offset(ring) + slot] {
                    colors[ring]
                } else {
                    palette.background
                };
                assert_eq!(&image.data[at..at + 3], expected, "ring {ring} slot {slot}");
                checked += 1;
            }
        }
        assert_eq!(checked, TOTAL_SLOTS);
    }

    #[test]
    fn compact_card_checksums_and_square_pixels_match_across_renderers() {
        use crate::{crc::crc32c, prng::Xorshift32, stream::StreamEncoder};
        let mut rng = Xorshift32::new(2);
        let payload: Vec<u8> = (0..700).map(|_| rng.next_byte()).collect();
        let cells = StreamEncoder::new(&payload, 2).unwrap().cells(1);
        for (size, supersample, crc) in [(300, 3, 0xA222_ACF2), (320, 2, 0x9842_C877)] {
            let options = RenderOptions {
                size,
                supersample,
                ..RenderOptions::default()
            };
            let card = render(&cells, &options);
            assert_eq!(crc32c(&card.data), crc);
            assert_eq!(StreamRenderer::new(&options).render(&cells).data, card.data);
            let uniform = render_rows(&cells, &options, card.height, f64::from(SQUARE_TOP), None);
            let first = (f64::from(SQUARE_TOP) * size as f64 / f64::from(CANVAS)).floor() as usize;
            let square = first * size * 3..(first + size + 1) * size * 3;
            assert_eq!(card.data[square.clone()], uniform.data[square]);
        }
    }

    #[test]
    fn katakana_tiles_show_their_polarity_and_glyph() {
        let mut frame = cells(4);
        for (i, symbol) in frame.kana.iter_mut().enumerate() {
            symbol.glyph = (i % 16) as u8;
            symbol.light = i % 3 != 0;
        }
        let image = render(
            &frame,
            &RenderOptions {
                size: 1024,
                supersample: 1,
                palette: Palette::default(),
            },
        );
        assert_eq!(image.height, 1668);
        let palette = Palette::default();
        let rows = palette.accents::<KANA_ROWS>();
        for (i, tile) in crate::layout::kana_tiles().iter().enumerate() {
            let symbol = frame.kana[i];
            // the pixel centres of the tile's square, against the definition
            let (x0, y0) = (
                tile.x.ceil() as usize,
                (tile.y + f64::from(SQUARE_TOP)).ceil() as usize,
            );
            for (dx, dy) in [(3, 3), (12, 12), (8, 17), (20, 6)] {
                let (px, py) = (x0 + dx, y0 + dy);
                let (u, v) = (
                    px as f64 + 0.5 - tile.x,
                    py as f64 + 0.5 - f64::from(SQUARE_TOP) - tile.y,
                );
                let expected = match (kana_inked(symbol.glyph, u, v), symbol.light) {
                    (true, true) => palette.ink,
                    (false, true) => palette.light,
                    (true, false) => {
                        let distance = (tile.centre().1 - f64::from(CENTER)).abs();
                        rows[((distance - 512.0 - 24.0) / 29.0) as usize]
                    }
                    (false, false) => palette.background,
                };
                let at = (py * 1024 + px) * 3;
                assert_eq!(
                    [image.data[at], image.data[at + 1], image.data[at + 2]],
                    expected,
                    "tile {i} at ({dx}, {dy})"
                );
            }
        }
    }
}
