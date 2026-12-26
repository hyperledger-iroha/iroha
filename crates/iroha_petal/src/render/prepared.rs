//! Cache subpixel coverage, preserving full precision until the final average.
use super::*;
use crate::{
    glyphs::GLYPH_COUNT,
    kana::KANA_TILE_COUNT,
    layout::{FIELD_CELLS, TOTAL_SLOTS, petal_lit_at},
    turns::TURN_POSITIONS,
};
use std::collections::HashMap;

type Colour = [u8; 3];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Fixed,
    Dot(usize),
    Petal(usize),
    Tile(usize),
    Mixed,
}

impl Owner {
    fn add(&mut self, owner: Self) {
        if *self == Self::Fixed {
            *self = owner;
        } else if *self != owner {
            *self = Self::Mixed;
        }
    }
}

#[derive(Default)]
struct TilePixel {
    offset: usize,
    inside: u8,
    ink: [u8; GLYPH_COUNT],
}

struct Prepared {
    base: Rgb,
    dots: Vec<Vec<(usize, Colour)>>,
    petals: Vec<Vec<(usize, [Colour; TURN_POSITIONS])>>,
    tiles: Vec<Vec<TilePixel>>,
    mixed: Vec<usize>,
    // Light tiles use (inside samples, ink samples), dark tiles (row, ink samples).
    light: Vec<Vec<Colour>>,
    dark: [Vec<Colour>; KANA_ROWS],
}

/// Reusable renderer for animation and consecutive PNG or GIF exports.
/// Preparation stores only geometry and colours, independent of the payload.
pub struct StreamRenderer {
    options: RenderOptions,
    prepared: Option<Prepared>,
    raster: Option<KanaRaster>,
}

impl StreamRenderer {
    /// Prepare a repeated draw at one size and palette. Large or irregular
    /// rasters use direct sampling to bound the working set.
    ///
    /// # Panics
    /// Panics for zero width or a sample count outside 1–4.
    #[must_use]
    pub fn new(options: &RenderOptions) -> Self {
        assert!(options.size > 0 && (1..=4).contains(&options.supersample));
        let raster = KanaRaster::new(options.size, options.palette);
        let prepared = (options.size <= 1024 && options.size.is_multiple_of(64))
            .then(|| Prepared::new(options, raster.is_some()));
        Self {
            options: *options,
            prepared,
            raster,
        }
    }

    /// Draw one card, byte-for-byte equivalent to [`render`].
    #[must_use]
    pub fn render(&self, cells: &FrameCells) -> Rgb {
        let Some(plan) = &self.prepared else {
            return render_rows(
                cells,
                &self.options,
                card_height_px(self.options.size),
                f64::from(SQUARE_TOP),
                self.raster.as_ref(),
            );
        };
        let mut image = plan.base.clone();
        let mut put = |offset: usize, colour: Colour| {
            image.data[offset..offset + 3].copy_from_slice(&colour);
        };
        for (&lit, pixels) in cells.dots.iter().zip(&plan.dots) {
            if lit {
                for &(at, colour) in pixels {
                    put(at, colour);
                }
            }
        }
        for (i, pixels) in plan.petals.iter().enumerate() {
            if cells.petals[i] {
                let turn = usize::from(cells.turns[i]);
                if turn >= TURN_POSITIONS {
                    // A manually constructed frame can use a noncanonical
                    // angle. Preserve the direct renderer’s angle semantics.
                    return render(cells, &self.options);
                }
                for (at, colours) in pixels {
                    put(*at, colours[turn]);
                }
            }
        }
        for (i, pixels) in plan.tiles.iter().enumerate() {
            let symbol = cells.kana[i];
            let glyph = usize::from(symbol.glyph);
            let dark = &plan.dark[tile_row(i)];
            for px in pixels {
                let ink = usize::from(px.ink[glyph]);
                put(
                    px.offset,
                    if symbol.light {
                        plan.light[usize::from(px.inside)][ink]
                    } else {
                        dark[ink]
                    },
                );
            }
        }
        // Multiple contributors must respect z-order for each sample.
        let shader = Shader::new(&self.options);
        let size = self.options.size;
        let s = self.options.supersample;
        let unit = f64::from(CANVAS) / size as f64;
        for &at in &plan.mixed {
            let sum = pixel_sum(
                at / 3 % size,
                at / 3 / size,
                s,
                unit,
                f64::from(SQUARE_TOP),
                |x, y| shader.sample(cells, x, y),
            );
            put(at, average(sum, s));
        }
        if let Some(raster) = &self.raster {
            raster.paint(cells, size, &mut image.data);
        }
        image
    }
}

impl Prepared {
    fn new(options: &RenderOptions, compact: bool) -> Self {
        let size = options.size;
        let height = card_height_px(size);
        let s = options.supersample;
        let n = s * s;
        let p = options.palette;
        let shader = Shader::new(options);
        let mix = |inside: usize, ink: usize, colour: Colour| {
            average(
                core::array::from_fn(|k| {
                    ((n - inside) * usize::from(p.background[k])
                        + (inside - ink) * usize::from(p.light[k])
                        + ink * usize::from(colour[k])) as i16
                }),
                s,
            )
        };
        let mut plan = Self {
            base: Rgb {
                width: size,
                height,
                data: vec![0; size * height * 3],
            },
            dots: vec![Vec::new(); TOTAL_SLOTS],
            petals: vec![Vec::new(); FIELD_CELLS],
            tiles: (0..KANA_TILE_COUNT).map(|_| Vec::new()).collect(),
            mixed: Vec::new(),
            light: (0..=n)
                .map(|inside| (0..=inside).map(|ink| mix(inside, ink, p.ink)).collect())
                .collect(),
            dark: shader
                .rows
                .map(|row| (0..=n).map(|ink| mix(ink, ink, row)).collect()),
        };
        let poses: Vec<_> = (0..FIELD_CELLS)
            .map(|i| {
                let turns: [_; TURN_POSITIONS] =
                    core::array::from_fn(|k| (cell_angle(i) + turn_angle(k as u8)).sin_cos());
                (cell_center(i), turns, shader.petal_colour(i))
            })
            .collect();
        // Many tiles have identical local sample coordinates. Cache exact
        // float bits only, so stroke boundaries need no quantization.
        let mut masks = HashMap::new();
        let unit = f64::from(CANVAS) / size as f64;
        for (index, dest) in plan.base.data.chunks_exact_mut(3).enumerate() {
            if compact && band_row(index / size, size) {
                dest.copy_from_slice(&p.background);
                continue;
            }
            let at = index * 3;
            let mut owner = Owner::Fixed;
            let mut tile = TilePixel {
                offset: at,
                ..TilePixel::default()
            };
            let mut delta = [[0i16; 3]; TURN_POSITIONS];
            let sum = pixel_sum(
                index % size,
                index / size,
                s,
                unit,
                f64::from(SQUARE_TOP),
                |x, y| {
                    if !(0.0..f64::from(CANVAS)).contains(&y) {
                        if let Some((i, u, v)) =
                            kana_tile_at(x, y).filter(|&(_, u, v)| kana_inside(u, v))
                        {
                            owner.add(Owner::Tile(i));
                            tile.inside += 1;
                            // Fractional scales can generate many distinct float
                            // pairs. Bound this temporary cache independently of
                            // the number of samples in the bands.
                            if masks.len() >= 256 * 1024 {
                                masks.clear();
                            }
                            let mask =
                                *masks.entry((u.to_bits(), v.to_bits())).or_insert_with(|| {
                                    (0..GLYPH_COUNT).fold(0u16, |bits, g| {
                                        bits | (u16::from(kana_inked(g as u8, u, v)) << g)
                                    })
                                });
                            for (g, ink) in tile.ink.iter_mut().enumerate() {
                                *ink += ((mask >> g) & 1) as u8;
                            }
                        }
                        return p.background;
                    }
                    let mut hits = [None; TURN_POSITIONS];
                    let base = shader.shade(x, y, |mark| {
                        match mark {
                            Mark::Dot(i, ring) => {
                                owner.add(Owner::Dot(i));
                                hits[0] = Some(shader.rings[ring]);
                            }
                            Mark::Petal(i, x, y) => {
                                let ((cx, cy), turns, colour) = poses[i];
                                for (hit, pose) in hits.iter_mut().zip(turns) {
                                    if petal_lit_at(x - cx, y - cy, pose) {
                                        owner.add(Owner::Petal(i));
                                        *hit = Some(colour);
                                    }
                                }
                            }
                        }
                        false
                    });
                    for (d, hit) in delta.iter_mut().zip(hits) {
                        if let Some(c) = hit {
                            for k in 0..3 {
                                d[k] += i16::from(c[k]) - i16::from(base[k]);
                            }
                        }
                    }
                    base
                },
            );
            dest.copy_from_slice(&average(sum, s));
            let colours = |d: [i16; 3]| average(core::array::from_fn(|k| sum[k] + d[k]), s);
            match owner {
                Owner::Fixed => {}
                Owner::Mixed => plan.mixed.push(at),
                Owner::Dot(i) => plan.dots[i].push((at, colours(delta[0]))),
                Owner::Petal(i) => plan.petals[i].push((at, delta.map(colours))),
                Owner::Tile(i) => plan.tiles[i].push(tile),
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::StreamEncoder;

    #[test]
    fn prepared_cards_match_reference_pixels_across_turns_and_palettes() {
        let encoder = StreamEncoder::new(&[0x47; 567], 3).unwrap();
        for (size, supersample) in [(256, 1), (384, 2), (256, 3), (192, 4), (257, 2)] {
            let options = RenderOptions {
                size,
                supersample,
                palette: Palette {
                    background: [24, 17, 9],
                    backdrop: [2, 42, 3],
                    ..Palette::default()
                },
            };
            let renderer = StreamRenderer::new(&options);
            assert_eq!(renderer.prepared.is_some(), size != 257);
            for frame in [0, 17, u16::MAX] {
                let mut cells = encoder.cells(frame);
                if frame == 17 {
                    cells.petals.fill(true);
                    cells.dots.fill(true);
                }
                if frame == u16::MAX && size == 192 {
                    cells.petals[0] = true;
                    cells.turns[0] = 5;
                }
                let direct = render(&cells, &options);
                let cached = renderer.render(&cells);
                assert_eq!(
                    cached
                        .data
                        .iter()
                        .zip(&direct.data)
                        .position(|(a, b)| a != b),
                    None,
                    "{size} px, {supersample} samples per side, frame {frame}"
                );
                assert_eq!(direct.data.len(), cached.data.len());
            }
        }
    }
}
