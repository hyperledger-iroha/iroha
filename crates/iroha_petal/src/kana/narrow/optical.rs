//! Estimate the change in stroke brightness and spreading across one band.
//! Rescore uncertain glyphs first. Finish the other scores only for a binary solve.

use super::*;
use weights::{OPTICAL, PROFILES};

pub(super) const INPUTS: usize = 135;
// Complete a moderately uncertain optical word for the bit solver.
// WeightedWord::decode still skips byte trials above 48.
const OPTICAL_LIMIT: f64 = 52.0;
type Patch = [i32; 9];

pub(super) fn position(index: usize) -> (i32, i32) {
    let tile = kana_tiles()[index];
    (i32::from(tile.column) - 17, 2 * i32::from(tile.row) - 9)
}

/// The nine disjoint 2 × 2 sums retain low spatial frequencies without
/// another sample of the camera plane.
fn pool(tile: &Tile, level: i32) -> Patch {
    std::array::from_fn(|i| {
        let j = (i / 3) * 12 + (i % 3) * 2;
        [j, j + 1, j + 6, j + 7]
            .into_iter()
            .map(|p| i32::from(tile.taps[p]) - level)
            .sum()
    })
}

#[derive(Default)]
struct Plane {
    count: i32,
    x: i32,
    xx: i32,
    y: i32,
    yy: i32,
    total: Patch,
    horizontal: Patch,
    vertical: Patch,
}

impl Plane {
    fn add(&mut self, index: usize, z: Patch, profile: &[[i16; 9]], guess: u8, mask: u8) {
        let (x, y) = position(index);
        self.count += 1;
        self.x += x;
        self.xx += x * x;
        self.y += y;
        self.yy += y * y;
        for (i, value) in z.into_iter().enumerate() {
            let mut residual = 8 * value - i32::from(profile[usize::from(guess)][i]);
            for j in 0..4 {
                if mask & (1 << j) != 0 {
                    residual -= i32::from(profile[GLYPH_COUNT + j][i]);
                }
            }
            self.total[i] += residual;
            self.horizontal[i] += x * residual;
            self.vertical[i] += y * residual;
        }
    }

    /// Estimate each axis independently using centred coordinates. Keep
    /// four fractional bits in the fitted slopes. A degenerate axis is flat.
    fn fit(&self) -> [Patch; 3] {
        let n = i64::from(self.count);
        let slope = |v: i32, vv: i32, dots: Patch| {
            let v = i64::from(v);
            let denom = n * i64::from(vv) - v * v;
            if denom == 0 {
                return [0; 9];
            }
            std::array::from_fn(|i| {
                (16 * (n * i64::from(dots[i]) - v * i64::from(self.total[i])) / denom) as i32
            })
        };
        let dx = slope(self.x, self.xx, self.horizontal);
        let dy = slope(self.y, self.yy, self.vertical);
        let base = std::array::from_fn(|i| {
            ((16 * i64::from(self.total[i])
                - i64::from(dx[i]) * i64::from(self.x)
                - i64::from(dy[i]) * i64::from(self.y))
                / n.max(1)) as i32
        });
        [base, dx, dy]
    }
}

#[derive(Clone, Copy)]
struct Prediction {
    glyph: u8,
    sums: Patch,
}

pub(super) struct Model {
    grid: [Option<Prediction>; GRID_LEN],
    fit: [[Patch; 3]; 2],
    means: [i32; 2],
}

impl Model {
    pub(super) fn new(
        band: u8,
        tiles: &[Option<Tile>],
        signs: &[u8],
        means: [i32; 2],
        masks: &[u8],
        predict: impl Fn(usize) -> u8,
    ) -> Self {
        let mut grid = [None; GRID_LEN];
        let mut planes = [Plane::default(), Plane::default()];
        for (i, &index) in kana_data_tiles(band).iter().enumerate() {
            let Some(tile) = &tiles[i] else { continue };
            let s = usize::from(verified_light(signs, i));
            let glyph = predict(i);
            let sums = pool(tile, means[s]);
            grid[cell(index)] = Some(Prediction { glyph, sums });
            planes[s].add(index, sums, &PROFILES[s], glyph, masks[i]);
        }
        Self {
            grid,
            fit: planes.map(|p| p.fit()),
            means,
        }
    }

    /// Combine the local residual with the tile's stroke distribution.
    /// The six factors encode overall level, two gradients, centre contrast,
    /// band contrast and the absolute level of this polarity.
    pub(super) fn inputs(
        &self,
        index: usize,
        tile: &Tile,
        s: usize,
    ) -> ([i32; INPUTS], [Option<u8>; 4]) {
        let mut features = [0; INPUTS];
        let (x, y) = position(index);
        let [base, dx, dy] = &self.fit[s];
        let r: Patch =
            std::array::from_fn(|i| ((base[i] + dx[i] * x + dy[i] * y + 8) >> 4).clamp(-512, 512));
        let total = r.iter().sum::<i32>();
        let round = |v: i32, d: i32| (v + d / 2).div_euclid(d);
        let factors = [
            round(total, 72),
            round(r[6] + r[7] + r[8] - r[0] - r[1] - r[2], 36),
            round(r[2] + r[5] + r[8] - r[0] - r[3] - r[6], 24),
            round(9 * r[4] - total, 72),
            2 * (self.means[1] - self.means[0] - 50),
            round(self.means[s] - [133, 182][s], 2),
        ]
        .map(|v| v.clamp(-32, 32));
        let j = cell(index);
        features[..36].copy_from_slice(&tile.taps.map(|v| i32::from(v) - self.means[s]));
        features[36..45].copy_from_slice(&r);
        let mut adjacent = [None; 4];
        for (k, n) in neighbours(j).into_iter().enumerate() {
            if let Some(p) = self.grid[n] {
                adjacent[k] = Some(p.glyph);
                features[45 + 9 * k..54 + 9 * k].copy_from_slice(&p.sums);
            }
        }
        let sums = self.grid[j].expect("visible data tile").sums;
        for (chunk, sum) in features[81..].chunks_exact_mut(6).zip(sums) {
            chunk.copy_from_slice(&factors.map(|v| (sum * v + 16) >> 5));
        }
        (features, adjacent)
    }
}

/// Use exactly the same rounded optical projection for offline calibration.
pub(super) fn project(
    s: usize,
    mask: u8,
    features: [i32; INPUTS],
    adjacent: [Option<u8>; 4],
) -> Scores {
    let rows = &OPTICAL[s];
    let mut scores = rows[INPUTS + 4 + 4 * GLYPH_COUNT].map(i32::from);
    masked(&mut scores, mask, &rows[INPUTS..]);
    for (j, guess) in adjacent.into_iter().enumerate() {
        if let Some(g) = guess {
            let sign = if mask & (1 << j) == 0 { -1 } else { 1 };
            accumulate(
                &mut scores,
                sign,
                &rows[INPUTS + 4 + GLYPH_COUNT * j + usize::from(g)],
            );
        }
    }
    for (v, w) in features.into_iter().zip(rows) {
        accumulate(&mut scores, v, w);
    }
    scores
}

pub(super) fn retry(
    band: u8,
    tiles: &[Option<Tile>],
    signs: &[u8],
    means: [i32; 2],
    masks: &[u8],
    (refined, probabilities): (&WeightedWord, &[f64]),
    (lane, header): (KanaLane, LaneHeader),
) -> Option<KanaResult> {
    let data = kana_data_tiles(band);
    let model = Model::new(band, tiles, signs, means, masks, |i| glyph_at(refined, i));
    let rescore = |i: usize, tile: &Tile| {
        let s = usize::from(verified_light(signs, i));
        let (features, adjacent) = model.inputs(data[i], tile, s);
        project(s, masks[i], features, adjacent)
    };
    let mut rows = vec![[0; GLYPH_COUNT]; KANA_DATA_TILES];
    let word = predict_word(OPTICAL_LIMIT, |i| {
        let tile = tiles[i].as_ref()?;
        if probabilities[i] >= 0.9 {
            return Some((glyph_at(refined, i), probabilities[i]));
        }
        rows[i] = rescore(i, tile);
        Some(classify(rows[i]))
    })?;
    word.decode(lane, header).or_else(|| {
        for (i, tile) in tiles.iter().enumerate() {
            if probabilities[i] >= 0.9
                && let Some(tile) = tile
            {
                rows[i] = rescore(i, tile);
            }
        }
        binary::recover(&mut rows, lane, header, |i| {
            tiles[i]
                .as_ref()
                .map(|_| (verified_light(signs, i), masks[i]))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode::{DecodeOptions, decode},
        stream::StreamEncoder,
    };

    #[test]
    fn pooled_taps_and_slopes_preserve_sign_and_flat_axes() {
        let tile = Tile {
            taps: std::array::from_fn(|i| i as u8),
            sum: 630,
        };
        assert_eq!(pool(&tile, 18), [-58, -50, -42, -10, -2, 6, 38, 46, 54]);
        let mut plane = Plane::default();
        let profile = [[0; 9]; 20];
        let data = kana_data_tiles(0);
        for &index in &data[..3] {
            let (x, _) = position(index);
            plane.add(index, [3 - 2 * x; 9], &profile, 0, 0);
        }
        let [base, dx, dy] = plane.fit();
        assert_eq!(dx, [-256; 9]);
        assert_eq!(dy, [0; 9]);
        assert_eq!(base, [384; 9]);
    }

    #[test]
    fn dimmed_upper_band_needs_local_correction_and_stays_bound_to_the_frame() {
        let raw = include_bytes!("../../../../../fixtures/petal/narrow_320_legacy.y");
        let pixels = raw.iter().map(|&v| (9 * u16::from(v) / 10) as u8).collect();
        let image = Luma::from_raw(640, 480, pixels).unwrap();
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        let mut rng = Xorshift32::new(20_261_215);
        let payload: Vec<_> = (0..15_411).map(|_| rng.next_byte()).collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 36937,
        };
        let expected = encoder.lane_data(header.frame);
        let signs = encode_kana_lane(KanaLane::ALL[0], &expected.kana[0][0]);
        let masks = neighbour_masks(0, &signs);
        let tiles = sample(&image, &frame, 0);
        let means = levels(&tiles, &signs).unwrap();
        let first = weighted_word(|i| {
            let s = usize::from(verified_light(&signs, i));
            Some(classify(score(
                tiles[i].as_ref()?,
                means[s],
                masks[i],
                &WEIGHTS[s],
            )))
        })
        .unwrap();
        let lane = KanaLane::ALL[1];
        assert!(first.decode(lane, header).is_none());
        let decide = refined_tiles(0, &tiles, &signs, means, &masks, |i| glyph_at(&first, i));
        let refined = weighted_word(decide).unwrap();
        assert!(refined.decode(lane, header).is_none());
        let pair = read(&image, &frame, 0, header).unwrap();
        assert_eq!(pair[0].result.data, expected.kana[0][0]);
        assert_eq!(pair[1].result.data, expected.kana[0][1]);
        assert_eq!(
            (pair[1].result.corrected, pair[1].result.erasures),
            (24, 15)
        );
        assert!(
            read(
                &image,
                &frame,
                0,
                LaneHeader {
                    tag: header.tag ^ 1,
                    ..header
                }
            )
            .is_none()
        );
    }
}
