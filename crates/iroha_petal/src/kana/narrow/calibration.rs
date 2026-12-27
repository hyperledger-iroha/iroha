//! Reproduce the narrow-band discriminants offline. The receiver estimates
//! local residuals in integers and uses fixed discriminant weights.

use super::optical::INPUTS;
use super::*;
use crate::{
    decode::{DecodeOptions, decode},
    kana::polarity_word,
    render::{RenderOptions, StreamRenderer},
    sim::{CaptureConfig, capture, fit_to_frame},
    stream::StreamEncoder,
};
use weights::{EXPECTED, OPTICAL, PROFILES, RECALIBRATED};

const FEATURES: usize = GLYPH_COUNT + 4;
const REFINED_FEATURES: usize = FEATURES + 4 * GLYPH_COUNT;
type Matrix<const N: usize, const M: usize> = [[f64; M]; N];
type Weights = [f64; GLYPH_COUNT];

/// Solve A X = B with partial pivoting, with one right hand side per sample.
fn solve<const N: usize, const M: usize>(mut a: Matrix<N, N>, mut b: Matrix<N, M>) -> Matrix<N, M> {
    for i in 0..N {
        let pivot = (i..N)
            .max_by(|&j, &k| a[j][i].abs().total_cmp(&a[k][i].abs()))
            .unwrap();
        a.swap(i, pivot);
        b.swap(i, pivot);
        let d = a[i][i];
        assert!(d.abs() > 1e-9);
        for v in a[i].iter_mut().chain(&mut b[i]) {
            *v /= d;
        }
        for j in 0..N {
            if j == i {
                continue;
            }
            let v = a[j][i];
            let ai = a[i];
            let bi = b[i];
            for (x, y) in a[j].iter_mut().zip(ai) {
                *x -= v * y;
            }
            for (x, y) in b[j].iter_mut().zip(bi) {
                *x -= v * y;
            }
        }
    }
    b
}

/// Normal equations for N symbol and neighbour features predicting M measurements.
struct Moments<const N: usize, const M: usize> {
    count: f64,
    xx: Matrix<N, N>,
    xy: Matrix<N, M>,
    yy: Matrix<M, M>,
}

fn features<const N: usize>(glyph: u8, mask: u8) -> [f64; N] {
    let mut x = [0.; N];
    x[usize::from(glyph)] = 1.;
    for (j, v) in x[GLYPH_COUNT..FEATURES].iter_mut().enumerate() {
        *v = f64::from((mask >> j) & 1);
    }
    x
}

fn context(glyph: u8, mask: u8, adjacent: [Option<u8>; 4]) -> [f64; REFINED_FEATURES] {
    let mut x = features::<REFINED_FEATURES>(glyph, mask);
    for (j, n) in adjacent.into_iter().enumerate() {
        if let Some(g) = n {
            x[FEATURES + j * GLYPH_COUNT + usize::from(g)] =
                if mask & (1 << j) == 0 { -1. } else { 1. };
        }
    }
    x
}

fn quantize(row: Weights) -> Row {
    let avg = row.iter().sum::<f64>() / GLYPH_COUNT as f64;
    row.map(|v| i16::try_from(((v - avg) * 256.).round() as i32).unwrap())
}

impl<const N: usize, const M: usize> Moments<N, M> {
    fn new() -> Self {
        Self {
            count: 0.,
            xx: [[0.; N]; N],
            xy: [[0.; M]; N],
            yy: [[0.; M]; M],
        }
    }

    fn add(&mut self, x: [f64; N], y: [f64; M]) {
        self.count += 1.;
        for (i, &a) in x.iter().enumerate() {
            if a == 0. {
                continue;
            }
            for (c, b) in self.xx[i].iter_mut().zip(x) {
                *c += a * b;
            }
            for (c, b) in self.xy[i].iter_mut().zip(y) {
                *c += a * b;
            }
        }
        for (row, v) in self.yy.iter_mut().zip(y) {
            for (x, w) in row.iter_mut().zip(y) {
                *x += v * w;
            }
        }
    }

    /// Fit symbol means and spill profiles jointly, then whiten the means
    /// with pooled within-class covariance and a mean-variance ridge.
    fn fit(self, ridge_divisor: f64) -> ([Weights; M], [Weights; N], Weights) {
        let beta = solve(self.xx, self.xy);
        let mut covariance = self.yy;
        for (i, row) in covariance.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                for (b, m) in beta.iter().zip(&self.xy) {
                    *c -= b[i] * m[j];
                }
                *c /= self.count;
            }
        }
        let ridge = covariance
            .iter()
            .enumerate()
            .map(|(i, row)| row[i])
            .sum::<f64>()
            / (ridge_divisor * M as f64);
        let mut eye = [[0.; M]; M];
        for (i, row) in covariance.iter_mut().enumerate() {
            row[i] += ridge;
            eye[i][i] = 1.;
        }
        let inverse = solve(covariance, eye);
        let dot = |a: &[f64; M], b: &[f64; M]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let mut rows = [[0.; GLYPH_COUNT]; M];
        let mut spill = [[0.; GLYPH_COUNT]; N];
        let mut bias = [0.; GLYPH_COUNT];
        for (g, mean) in beta[..GLYPH_COUNT].iter().enumerate() {
            let w = inverse.map(|row| dot(&row, mean));
            for (row, v) in rows.iter_mut().zip(w) {
                row[g] = v;
            }
            for (row, profile) in spill[GLYPH_COUNT..].iter_mut().zip(&beta[GLYPH_COUNT..]) {
                row[g] = -dot(profile, &w);
            }
            bias[g] = -0.5 * dot(&w, mean);
        }
        (rows, spill, bias)
    }
}

type Base = Moments<FEATURES, COARSE_POINTS>;
type Refined = Moments<REFINED_FEATURES, { 2 * COARSE_POINTS }>;
type Optical = Moments<REFINED_FEATURES, INPUTS>;
type Calibration = Moments<GLYPH_COUNT, GLYPH_COUNT>;
type Profiles = Matrix<FEATURES, COARSE_POINTS>;

/// Deliberately separate payload, counters, poses and noise from qualification.
fn calibrate() -> [Base; 2] {
    let mut random = Xorshift32::new(0x5354_4f4e);
    let payload: Vec<_> = (0..8192).map(|_| random.next_byte()).collect();
    let encoder = StreamEncoder::new(&payload, 2).unwrap();
    let mut stats = [Moments::new(), Moments::new()];
    for size in [295, 320, 384] {
        let renderer = StreamRenderer::new(&RenderOptions {
            size,
            supersample: 2,
            ..RenderOptions::default()
        });
        for _ in 0..64 {
            let cells = encoder.cells(random.next_u32() as u16);
            let card = renderer.render(&cells);
            let mut draw =
                |lo: f64, hi: f64| lo + (hi - lo) * f64::from(random.next_u32()) / 4294967296.;
            let rotation = if draw(0., 1.) < 0.5 { 90. } else { 270. };
            let config = CaptureConfig {
                width: 640,
                height: 480,
                blur_sigma: draw(1.45, 1.75),
                noise: draw(4., 6.),
                fill: draw(0.58, 0.66),
                rotation_deg: rotation + draw(-15., 15.),
                tilt_x_deg: draw(-13., 13.),
                tilt_y_deg: draw(-13., 13.),
                shift: (draw(-0.04, 0.04), draw(-0.04, 0.04)),
                gradient_deg: draw(0., 360.),
                exposure: draw(0.90, 1.08),
                seed: u64::from(random.next_u32()),
                ..CaptureConfig::modern()
            };
            let image = capture(&card, &fit_to_frame(&config, 4.));
            let Ok(frame) = decode(&image, &DecodeOptions::default()) else {
                continue;
            };
            for band in [0, 1] {
                let tiles = sample(&image, &frame, band);
                let signs = polarity_word(&cells.kana, band);
                let masks = neighbour_masks(band, &signs);
                let Some(means) = levels(&tiles, &signs) else {
                    continue;
                };
                for (i, &index) in kana_data_tiles(band).iter().enumerate() {
                    let Some(tile) = &tiles[i] else {
                        continue;
                    };
                    let symbol = cells.kana[index];
                    let side = usize::from(symbol.light);
                    stats[side].add(
                        features(symbol.glyph, masks[i]),
                        tile.taps.map(|v| f64::from(i32::from(v) - means[side])),
                    );
                }
            }
        }
    }
    stats
}

/// Calibration labels are only used in the normal equations. Every residual
/// and neighbour predictor uses the reader's own decisions.
struct Observation {
    side: usize,
    strip: usize,
    glyph: u8,
    mask: u8,
    guess: u8,
    adjacent: [Option<u8>; 4],
    taps: [i16; COARSE_POINTS],
}

struct TrainingScore {
    side: usize,
    glyph: usize,
    row: Scores,
}

fn training_bands(
    optics: &mut [Optical; 2],
    selected: &mut Vec<TrainingScore>,
) -> Vec<Vec<Observation>> {
    use crate::qualify::Rng;
    let mut random = Xorshift32::new(0x5354_4f4e);
    let payload: Vec<_> = (0..8192).map(|_| random.next_byte()).collect();
    let encoder = StreamEncoder::new(&payload, 2).unwrap();
    let renderers = [295, 320, 384].map(|size| {
        StreamRenderer::new(&RenderOptions {
            size,
            supersample: 2,
            ..RenderOptions::default()
        })
    });
    let mut bands = Vec::new();
    for trial in 1..=360_u64 {
        let mut rng = Rng(0xa510 ^ trial.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let cells = encoder.cells((rng.next() * 65536.) as u16);
        let card = renderers[trial as usize % renderers.len()].render(&cells);
        let rotation = if rng.next() < 0.5 { 90. } else { 270. };
        let mut config = CaptureConfig {
            width: 640,
            height: 480,
            blur_sigma: rng.range(1.48, 1.78),
            noise: rng.range(4.5, 6.5),
            fill: rng.range(0.55, 0.64),
            rotation_deg: rotation + rng.range(-15., 15.),
            tilt_x_deg: rng.range(-14., 14.),
            tilt_y_deg: rng.range(-14., 14.),
            shift: (rng.range(-0.04, 0.04), rng.range(-0.04, 0.04)),
            gradient_deg: rng.range(0., 360.),
            seed: (rng.next() * 4294967296.) as u64,
            ..if rng.next() < 0.55 {
                CaptureConfig::legacy()
            } else {
                CaptureConfig::modern()
            }
        };
        config.exposure *= rng.range(0.90, 1.08);
        let image = capture(&card, &fit_to_frame(&config, 4.));
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        for band in [0, 1] {
            let tiles = sample(&image, &frame, band);
            let signs = polarity_word(&cells.kana, band);
            let masks = neighbour_masks(band, &signs);
            let means = levels(&tiles, &signs).unwrap();
            let data = kana_data_tiles(band);
            let mut grid = [None; GRID_LEN];
            for (i, &index) in data.iter().enumerate() {
                if let Some(tile) = &tiles[i] {
                    let s = usize::from(cells.kana[index].light);
                    grid[cell(index)] =
                        Some(classify(score(tile, means[s], masks[i], &WEIGHTS[s])).0);
                }
            }
            // Include all visible tiles, even those whose word would end an
            // actual read early. The targets below never enter the predictor.
            let predict = refined_tiles(band, &tiles, &signs, means, &masks, |i| {
                grid[cell(data[i])].unwrap()
            });
            let model = optical::Model::new(band, &tiles, &signs, means, &masks, |i| {
                predict(i).unwrap().0
            });
            let mut scores = [[0; GLYPH_COUNT]; KANA_DATA_TILES];
            let observations = data
                .iter()
                .enumerate()
                .filter_map(|(i, &index)| {
                    let tile = tiles[i].as_ref()?;
                    let side = usize::from(cells.kana[index].light);
                    let (values, adjacent) = model.inputs(index, tile, side);
                    let x = context(cells.kana[index].glyph, masks[i], adjacent);
                    let y = std::array::from_fn(|p| f64::from(values[p]) / optical_scale(p));
                    optics[side].add(x, y);
                    scores[i] = optical::project(side, masks[i], values, adjacent);
                    Some(Observation {
                        side,
                        strip: strip(index),
                        glyph: cells.kana[index].glyph,
                        mask: masks[i],
                        guess: grid[cell(index)].unwrap(),
                        adjacent: neighbours(cell(index)).map(|j| grid[j]),
                        taps: tile.taps.map(|v| i16::from(v) - means[side] as i16),
                    })
                })
                .collect();
            // Concentrate the second fit on blurred words. Select them
            // from the same mixed predictions as the receiver, without
            // inspecting any labels or parity checks for this decision.
            if predict_word(28., |i| {
                let refined = predict(i)?;
                Some(if refined.1 >= 0.9 {
                    refined
                } else {
                    classify(scores[i])
                })
            })
            .is_none()
            {
                for (i, &index) in data.iter().enumerate() {
                    if tiles[i].is_none() {
                        continue;
                    }
                    let symbol = cells.kana[index];
                    selected.push(TrainingScore {
                        side: usize::from(symbol.light),
                        glyph: usize::from(symbol.glyph),
                        row: scores[i],
                    });
                }
            }
            bands.push(observations);
        }
    }
    bands
}

/// Augment a tile with twice the average residual in its strip and with
/// the neighbours' signed one-hot predictions (positive for light tiles).
fn augmented(bands: &[Vec<Observation>], profiles: &[Profiles; 2]) -> [Refined; 2] {
    let mut stats = [Refined::new(), Refined::new()];
    for band in bands {
        let mut residual = [[[0.; COARSE_POINTS]; STRIPS]; 2];
        let mut count = [[0.; STRIPS]; 2];
        for t in band {
            let means = &profiles[t.side];
            count[t.side][t.strip] += 1.;
            let sum = &mut residual[t.side][t.strip];
            for (p, v) in sum.iter_mut().enumerate() {
                *v += f64::from(t.taps[p]) - means[usize::from(t.guess)][p];
                for j in 0..4 {
                    if t.mask & (1 << j) != 0 {
                        *v -= means[GLYPH_COUNT + j][p];
                    }
                }
            }
        }
        for t in band {
            let x = context(t.glyph, t.mask, t.adjacent);
            let mut y = [0.; 2 * COARSE_POINTS];
            y[..COARSE_POINTS].copy_from_slice(&t.taps.map(f64::from));
            y[COARSE_POINTS..].copy_from_slice(
                &residual[t.side][t.strip].map(|v| 2. * v / count[t.side][t.strip]),
            );
            stats[t.side].add(x, y);
        }
    }
    stats
}

/// Equalize the feature magnitudes for the ridge penalty, undoing the
/// scale when emitting integer coefficients. Pool sums cover four taps.
fn optical_scale(p: usize) -> f64 {
    match p {
        36..45 => 8.,
        45..81 => 4.,
        _ => 1.,
    }
}

fn optical_rows(m: Optical) -> [Row; INPUTS + 4 + 4 * GLYPH_COUNT + 1] {
    let (w, b, bias) = m.fit(32.);
    let mut rows = [[0; GLYPH_COUNT]; INPUTS + 4 + 4 * GLYPH_COUNT + 1];
    for (p, v) in w.into_iter().enumerate() {
        rows[p] = quantize(v.map(|c| c / optical_scale(p)));
    }
    for (dst, src) in rows[INPUTS..].iter_mut().zip(&b[GLYPH_COUNT..]) {
        *dst = quantize(*src);
    }
    *rows.last_mut().unwrap() = quantize(bias);
    rows
}

/// Freeze each expected 2 × 2 mean in units of 1/32 luma.
fn patch_profiles(means: Profiles) -> [[i16; 9]; FEATURES] {
    means.map(|values| {
        std::array::from_fn(|k| {
            let j = 12 * (k / 3) + 2 * (k % 3);
            ((values[j] + values[j + 1] + values[j + 6] + values[j + 7]) * 8.).round() as i16
        })
    })
}

/// Fold the profile subtraction into the final projection. Runtime needs
/// only sums of integer taps, 16-way additions and one division per score.
fn calibrate_refined(bands: &[Vec<Observation>], profiles: &[Profiles; 2]) -> [[Row; MASK + 4]; 2] {
    let stats = augmented(bands, profiles);
    let mut result = [[[0; GLYPH_COUNT]; MASK + 4]; 2];
    for ((m, means), table) in stats.into_iter().zip(profiles).zip(&mut result) {
        let (w, b, bias) = m.fit(32.);
        let mut rows = [[0.; GLYPH_COUNT]; MASK + 4];
        rows[..COARSE_POINTS].copy_from_slice(&w[..COARSE_POINTS]);
        rows[COARSE_POINTS..SPILL - 1].copy_from_slice(&b[GLYPH_COUNT..FEATURES]);
        rows[SPILL - 1] = bias;
        rows[SPILL..RESIDUAL].copy_from_slice(&b[FEATURES..]);
        for (row, v) in rows[RESIDUAL..SYMBOL].iter_mut().zip(&w[COARSE_POINTS..]) {
            *row = v.map(|c| 2. * c);
        }
        for (j, mean) in means.iter().enumerate() {
            for (p, &v) in mean.iter().enumerate() {
                for g in 0..GLYPH_COUNT {
                    rows[SYMBOL + j][g] -= v * rows[RESIDUAL + p][g];
                }
            }
        }
        *table = rows.map(quantize);
    }
    result
}

/// Reproduce all tables before checking their embedded copies, so the log
/// can also be used as input to scripts/petal_weights.py.
#[test]
#[ignore = "552 simulated camera captures, run in release mode"]
fn narrow_discriminants_match_calibration() {
    // The offline covariance matrices and pivoting workspaces exceed
    // the default test-thread stack on some platforms.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(reproduce)
        .unwrap()
        .join()
        .unwrap();
}

fn reproduce() {
    let fitted = calibrate().map(|m| {
        let (w, b, bias) = m.fit(32.);
        let mut rows = [[0.; GLYPH_COUNT]; SPILL];
        rows[..COARSE_POINTS].copy_from_slice(&w);
        rows[COARSE_POINTS..SPILL - 1].copy_from_slice(&b[GLYPH_COUNT..]);
        rows[SPILL - 1] = bias;
        rows.map(quantize)
    });
    let mut optics = [Optical::new(), Optical::new()];
    let mut selected = Vec::new();
    let bands = training_bands(&mut optics, &mut selected);
    let mut calibration = [Calibration::new(), Calibration::new()];
    for t in &selected {
        let mut label = [0.; GLYPH_COUNT];
        label[t.glyph] = 1.;
        calibration[t.side].add(label, t.row.map(|v| f64::from(v) / 256.));
    }
    let recalibrated = calibration.map(|m| {
        let (w, _, bias) = m.fit(128.);
        let mut rows = [[0.; GLYPH_COUNT]; GLYPH_COUNT + 1];
        rows[..GLYPH_COUNT].copy_from_slice(&w);
        rows[GLYPH_COUNT] = bias;
        rows.map(quantize)
    });
    // Group by the true glyph only offline. Use the quantized projection
    // here so the receiver subtracts a mean in exactly the same units.
    let mut sums = [[[0_i64; GLYPH_COUNT]; GLYPH_COUNT]; 2];
    let mut counts = [[0_i64; GLYPH_COUNT]; 2];
    for t in selected {
        counts[t.side][t.glyph] += 1;
        let projected = binary::recalibrate(t.row, &recalibrated[t.side]);
        for (sum, v) in sums[t.side][t.glyph].iter_mut().zip(projected) {
            *sum += i64::from(v);
        }
    }
    let expected = std::array::from_fn(|side| {
        std::array::from_fn(|glyph| {
            let n = counts[side][glyph];
            sums[side][glyph].map(|s| i16::try_from((s + n / 2).div_euclid(n)).unwrap())
        })
    });
    let mut base = [Base::new(), Base::new()];
    for t in bands.iter().flatten() {
        base[t.side].add(features(t.glyph, t.mask), t.taps.map(f64::from));
    }
    let profiles = base.map(|m| solve(m.xx, m.xy));
    let refined = calibrate_refined(&bands, &profiles);
    let optical = optics.map(optical_rows);
    let patches = profiles.map(patch_profiles);
    for row in fitted
        .iter()
        .flatten()
        .chain(refined.iter().flatten())
        .chain(optical.iter().flatten())
    {
        println!("KANA {row:?}");
    }
    for row in patches.iter().flatten() {
        println!("KANA {row:?}");
    }
    for row in recalibrated
        .iter()
        .flatten()
        .chain(expected.iter().flatten())
    {
        println!("KANA {row:?}");
    }
    assert_eq!(recalibrated, RECALIBRATED);
    assert_eq!(expected, EXPECTED);
    assert_eq!(fitted, WEIGHTS);
    assert_eq!(refined, REFINED);
    assert_eq!(patches, PROFILES);
    assert_eq!(optical, OPTICAL);
}
