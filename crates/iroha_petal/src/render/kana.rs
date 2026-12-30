//! Integrate narrow katakana strokes on a reusable eighth-pixel grid.
use super::{FrameCells, Palette, tile_row};
use crate::{
    glyphs::{GLYPH_COUNT, GLYPH_GRID, STROKE_WIDTH},
    layout::{
        CANVAS, KANA_GLYPH_BOX, KANA_PITCH, KANA_ROWS, KANA_TILE, SQUARE_TOP, kana_inked,
        kana_inside, kana_tiles,
    },
};

const SUB: usize = 8;
const LEVELS: usize = SUB * SUB + 1;

// round(4096 * (covered / 64)^(5/8)). Compensate for light lost at
// partially covered pixels without changing the opaque palette endpoints.
const WEIGHT: [u32; LEVELS] = [
    0, 304, 470, 605, 724, 832, 933, 1027, 1117, 1202, 1284, 1363, 1439, 1513, 1584, 1654, 1722,
    1789, 1854, 1917, 1980, 2041, 2101, 2161, 2219, 2276, 2333, 2388, 2443, 2497, 2551, 2604, 2656,
    2708, 2758, 2809, 2859, 2908, 2957, 3005, 3053, 3101, 3148, 3195, 3241, 3287, 3332, 3377, 3422,
    3466, 3510, 3554, 3597, 3641, 3683, 3726, 3768, 3810, 3852, 3893, 3934, 3975, 4016, 4056, 4096,
];

pub(super) struct KanaRaster {
    stride: usize,
    masks: Vec<Vec<u8>>,
    light: Vec<[u8; 3]>,
    dark: [[[u8; 3]; LEVELS]; KANA_ROWS],
}

impl KanaRaster {
    pub(super) fn new(width: usize, palette: Palette) -> Option<Self> {
        let scale = width as f64 / f64::from(CANVAS);
        // A one-pixel gap permits independent integration. Wider strokes
        // already have at least two whole pixels of support.
        if scale * f64::from(KANA_PITCH - KANA_TILE) < 1.0
            || scale * f64::from(KANA_GLYPH_BOX * STROKE_WIDTH / GLYPH_GRID) >= 2.0
        {
            return None;
        }
        let scale = scale * SUB as f64;
        let stride = (f64::from(KANA_TILE) * scale).ceil() as usize + SUB;
        let mut sum = vec![0u32; stride * stride];
        let mut masks = Vec::with_capacity(GLYPH_COUNT + 1);
        for g in 0..=GLYPH_COUNT {
            let mut mask = vec![0u8; stride * stride];
            // Summed-area table. Each entry counts the covered subpixels
            // of an 8×8 window ending here, including partial border pixels.
            for y in 1..stride {
                let v = (y as f64 - 0.5) / scale;
                let mut row = 0;
                let above = y.saturating_sub(SUB) * stride;
                for x in 1..stride {
                    let u = (x as f64 - 0.5) / scale;
                    let covered = if g == GLYPH_COUNT {
                        kana_inside(u, v)
                    } else {
                        kana_inked(g as u8, u, v)
                    };
                    row += u32::from(covered);
                    let j = y * stride + x;
                    sum[j] = sum[j - stride] + row;
                    let left = x.saturating_sub(SUB);
                    mask[j] = (sum[j]
                        - sum[y * stride + left]
                        - (sum[above + x] - sum[above + left])) as u8;
                }
            }
            masks.push(mask);
        }
        let colour = |bright: [u8; 3], dim: [u8; 3], total: u32, lit: u32| {
            core::array::from_fn(|k| {
                let value = u32::from(bright[k]) * lit
                    + u32::from(dim[k]) * (total - lit)
                    + u32::from(palette.background[k]) * (4096 - total);
                ((value + 2048) >> 12) as u8
            })
        };
        let mut light = vec![[0; 3]; LEVELS * LEVELS];
        for (inside, &total) in WEIGHT.iter().enumerate() {
            for ink in 0..=inside {
                light[inside * LEVELS + ink] =
                    colour(palette.light, palette.ink, total, WEIGHT[inside - ink]);
            }
        }
        let dark = palette
            .accents()
            .map(|c| WEIGHT.map(|w| colour(c, palette.background, w, w)));
        Some(Self {
            stride,
            masks,
            light,
            dark,
        })
    }

    pub(super) fn paint(&self, cells: &FrameCells, width: usize, data: &mut [u8]) {
        let scale = (width * SUB) as f64 / f64::from(CANVAS);
        let inside = &self.masks[GLYPH_COUNT];
        for (index, tile) in kana_tiles().iter().enumerate() {
            let symbol = cells.kana[index];
            let glyph = &self.masks[usize::from(symbol.glyph)];
            let row = &self.dark[tile_row(index)];
            let x = (tile.x * scale).round() as usize;
            let y = ((tile.y + f64::from(SQUARE_TOP)) * scale).round() as usize;
            let mut start = (y / SUB * width + x / SUB) * 3;
            for v in (SUB - y % SUB..self.stride).step_by(SUB) {
                let mut at = start;
                for u in (SUB - x % SUB..self.stride).step_by(SUB) {
                    let j = v * self.stride + u;
                    let ink = usize::from(glyph[j]);
                    let colour = if symbol.light {
                        self.light[usize::from(inside[j]) * LEVELS + ink]
                    } else {
                        row[ink]
                    };
                    data[at..at + 3].copy_from_slice(&colour);
                    at += 3;
                }
                start += width * 3;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_strokes_use_exact_coverage_and_preserve_palette_endpoints() {
        let palette = Palette {
            background: [9, 21, 31],
            ..Palette::default()
        };
        for width in [255, 439] {
            assert!(KanaRaster::new(width, palette).is_none());
        }
        for (samples, weight) in WEIGHT.iter().enumerate() {
            let expected = 4096.0 * (samples as f64 / 64.0).powf(5.0 / 8.0);
            assert_eq!(f64::from(*weight), expected.round());
        }
        for width in [256, 295, 320, 438] {
            let raster = KanaRaster::new(width, palette).unwrap();
            assert_eq!(raster.light[0], palette.background);
            assert_eq!(raster.light[64 * LEVELS], palette.light);
            assert_eq!(raster.light[64 * LEVELS + 64], palette.ink);
            assert_eq!(raster.dark[0][64], palette.pink);
            assert_eq!(raster.dark[KANA_ROWS - 1][64], palette.ice);
            let scale = (width * SUB) as f64 / f64::from(CANVAS);
            // Check every glyph at all 64 pixel phases, including the border.
            for (glyph, mask) in raster.masks.iter().enumerate() {
                for phase in 0..SUB * SUB {
                    let x = phase % SUB + 1 + 2 * SUB;
                    let y = phase / SUB + 1;
                    let mut count = 0;
                    for dx in 0..SUB {
                        for dy in 0..SUB {
                            let u = (x as f64 - dx as f64 - 0.5) / scale;
                            let v = (y as f64 - dy as f64 - 0.5) / scale;
                            count += u8::from(if glyph == GLYPH_COUNT {
                                kana_inside(u, v)
                            } else {
                                kana_inked(glyph as u8, u, v)
                            });
                        }
                    }
                    assert_eq!(mask[y * raster.stride + x], count);
                }
            }
        }
    }
}
