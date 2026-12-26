//! A tile's mean still distinguishes strokes whose outlines have blurred together.
//! Keep that information by centring each polarity over the whole band.
use super::*;
use crate::layout::{CENTER, KANA_GLYPH_BOX};
use weights::{REFINED, WEIGHTS};

mod binary;
mod optical;
mod spatial;
mod spill;

// A weak intermediate word can still predict the blur in nearby tiles.
// Only words within the original uncertainty limit enter byte decoding.
const PREDICTION_LIMIT: f64 = 68.0;

/// Root-mean-square projected glyph side between 5 and 7.5 camera pixels.
pub(super) fn in_range(frame: &DecodedFrame) -> bool {
    let c = f64::from(CENTER);
    let half = f64::from(KANA_GLYPH_BOX) / 2.0;
    let span = |x, y| {
        let a = frame.pose.apply(c - x, c - y);
        let b = frame.pose.apply(c + x, c + y);
        (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
    };
    (50.0..=112.5).contains(&(span(half, 0.) + span(0., half)))
}

struct Tile {
    taps: [u8; COARSE_POINTS],
    sum: u32,
}

fn sample(image: &Luma, frame: &DecodedFrame, band: u8) -> Vec<Option<Tile>> {
    let mut raw = [0.; COARSE_POINTS];
    kana_data_tiles(band)
        .iter()
        .map(|&i| {
            let t = kana_tiles()[i];
            if !tile_in_image(image, frame, t.x, t.y) {
                return None;
            }
            sample_raw::<0>(image, frame, t.x, t.y, (0., 0.), KANA_COARSE_GRID, &mut raw);
            let taps = raw.map(|v| (v + 0.5) as u8);
            Some(Tile {
                taps,
                sum: taps.into_iter().map(u32::from).sum(),
            })
        })
        .collect()
}

fn levels(tiles: &[Option<Tile>], signs: &[u8]) -> Option<[i32; 2]> {
    let mut sums = [0_u32; 2];
    let mut counts = [0; 2];
    for (i, tile) in tiles.iter().enumerate() {
        if let Some(t) = tile {
            let side = usize::from(verified_light(signs, i));
            sums[side] += t.sum;
            counts[side] += COARSE_POINTS as u32;
        }
    }
    if counts.contains(&0) {
        return None;
    }
    Some(std::array::from_fn(|s| {
        ((sums[s] + counts[s] / 2) / counts[s]) as i32
    }))
}

type Scores = [i32; GLYPH_COUNT];
type Row = [i16; GLYPH_COUNT];

/// Point-major rows keep the 16 glyph accumulators independent for vectorization.
fn accumulate(scores: &mut Scores, value: i32, weights: &Row) {
    for (score, &w) in scores.iter_mut().zip(weights) {
        *score += value * i32::from(w);
    }
}

fn masked(scores: &mut Scores, mask: u8, rows: &[Row]) {
    for (bit, row) in rows[..4].iter().enumerate() {
        if mask & (1 << bit) != 0 {
            accumulate(scores, 1, row);
        }
    }
}

fn score(tile: &Tile, level: i32, mask: u8, weights: &[Row]) -> Scores {
    let mut scores = weights[COARSE_POINTS + 4].map(i32::from);
    masked(&mut scores, mask, &weights[COARSE_POINTS..]);
    for (&tap, row) in tile.taps.iter().zip(weights) {
        accumulate(&mut scores, i32::from(tap) - level, row);
    }
    scores
}

fn peak(scores: &Scores) -> (usize, i32) {
    let mut best = 0;
    let mut next = i32::MIN;
    for i in 1..GLYPH_COUNT {
        if scores[i] > scores[best] {
            next = scores[best];
            best = i;
        } else {
            next = next.max(scores[i]);
        }
    }
    (best, scores[best] - next)
}

fn classify(scores: Scores) -> (u8, f64) {
    let (best, gap) = peak(&scores);
    let gap = f64::from(gap);
    let power = gap * gap;
    (best as u8, power / (power + 65536.0))
}

const STRIP_WIDTH: usize = 12;
const STRIPS: usize = KANA_COLUMNS.div_ceil(STRIP_WIDTH);
const SPILL: usize = COARSE_POINTS + 5;
const RESIDUAL: usize = SPILL + 4 * GLYPH_COUNT;
const SYMBOL: usize = RESIDUAL + COARSE_POINTS;
const MASK: usize = SYMBOL + GLYPH_COUNT;

/// Pool one polarity at a time: the same lighting change affects ink and
/// reversed strokes differently. Project the tap sum just once per strip.
/// The generator checks the i32 bound for all 120 possible contributions.
struct Strip {
    count: i32,
    taps: [i32; COARSE_POINTS],
    adjustment: Scores,
}

impl Strip {
    const EMPTY: Self = Self {
        count: 0,
        taps: [0; COARSE_POINTS],
        adjustment: [0; GLYPH_COUNT],
    };

    fn add(&mut self, tile: &Tile, level: i32, glyph: u8, mask: u8, rows: &[Row]) {
        self.count += 1;
        for (sum, &tap) in self.taps.iter_mut().zip(&tile.taps) {
            *sum += i32::from(tap) - level;
        }
        accumulate(&mut self.adjustment, 1, &rows[SYMBOL + usize::from(glyph)]);
        masked(&mut self.adjustment, mask, &rows[MASK..]);
    }

    fn correction(mut self, rows: &[Row]) -> Scores {
        if self.count == 0 {
            return self.adjustment;
        }
        for (sum, weights) in self.taps.into_iter().zip(&rows[RESIDUAL..]) {
            accumulate(&mut self.adjustment, sum, weights);
        }
        self.adjustment.map(|v| v / self.count)
    }
}

fn strip(tile: usize) -> usize {
    usize::from(kana_tiles()[tile].column) / STRIP_WIDTH
}

/// A first guess is only a predictor of optical spill. Freeze the guesses so
/// that all four directions use the same evidence regardless of scan order.
/// A hole, pilot or clipped tile contributes no predicted strokes.
fn refined_tiles(
    band: u8,
    tiles: &[Option<Tile>],
    signs: &[u8],
    means: [i32; 2],
    masks: &[u8],
    guess_at: impl Fn(usize) -> u8,
) -> impl Fn(usize) -> Option<(u8, f64)> {
    let data = kana_data_tiles(band);
    let mut grid = [None; GRID_LEN];
    let mut strips = [const { [const { Strip::EMPTY }; STRIPS] }; 2];
    for (i, &index) in data.iter().enumerate() {
        let Some(tile) = &tiles[i] else { continue };
        let s = usize::from(verified_light(signs, i));
        let guess = guess_at(i);
        grid[cell(index)] = Some(guess);
        strips[s][strip(index)].add(tile, means[s], guess, masks[i], &REFINED[s]);
    }
    let [dark, light] = strips;
    let corrections = [
        dark.map(|v| v.correction(&REFINED[0])),
        light.map(|v| v.correction(&REFINED[1])),
    ];
    move |i| {
        let tile = tiles[i].as_ref()?;
        let s = usize::from(verified_light(signs, i));
        let rows = &REFINED[s];
        let mut scores = score(tile, means[s], masks[i], rows);
        for (value, offset) in scores.iter_mut().zip(corrections[s][strip(data[i])]) {
            *value += offset;
        }
        for (j, n) in neighbours(cell(data[i])).into_iter().enumerate() {
            if let Some(glyph) = grid[n] {
                let sign = if masks[i] & (1 << j) == 0 { -1 } else { 1 };
                accumulate(
                    &mut scores,
                    sign,
                    &rows[SPILL + GLYPH_COUNT * j + usize::from(glyph)],
                );
            }
        }
        Some(classify(scores))
    }
}

fn glyph_at(word: &WeightedWord, i: usize) -> u8 {
    (word.word[i / 2] >> (4 - 4 * (i % 2))) & 15
}

/// Return a complete checked pair or leave the full pilot fit untouched.
pub(super) fn read(
    image: &Luma,
    frame: &DecodedFrame,
    band: u8,
    header: LaneHeader,
) -> Option<[KanaResult; 2]> {
    let tiles = sample(image, frame, band);
    if tiles
        .chunks_exact(2)
        .filter(|p| p.iter().any(Option::is_none))
        .count()
        > KANA_GLYPH_PARITY
    {
        return None;
    }
    let p = KanaLane::ALL[2 * usize::from(band)];
    let k = KanaLane::ALL[2 * usize::from(band) + 1];
    let polarity = clustered_polarity(
        p,
        header,
        tiles
            .iter()
            .map(|tile| tile.as_ref().map(|t| f64::from(t.sum))),
    )?;
    let signs = encode_kana_lane(p, &polarity.result.data);
    let means = levels(&tiles, &signs)?;
    let masks = neighbour_masks(band, &signs);
    let first = predict_word(PREDICTION_LIMIT, |i| {
        let tile = tiles[i].as_ref()?;
        let s = usize::from(verified_light(&signs, i));
        Some(classify(score(tile, means[s], masks[i], &WEIGHTS[s])))
    })?;
    let glyphs = first.decode(k, polarity.header).or_else(|| {
        let decide = refined_tiles(band, &tiles, &signs, means, &masks, |i| glyph_at(&first, i));
        let mut probabilities = [0.; KANA_DATA_TILES];
        let refined = predict_word(PREDICTION_LIMIT, |i| {
            let decision = decide(i)?;
            probabilities[i] = decision.1;
            Some(decision)
        })?;
        refined.decode(k, polarity.header).or_else(|| {
            optical::retry(
                band,
                &tiles,
                &signs,
                means,
                &masks,
                (&refined, &probabilities),
                (k, polarity.header),
            )
        })
    })?;
    Some([polarity, glyphs])
}

#[cfg(test)]
mod calibration;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode::{DecodeOptions, decode},
        stream::StreamEncoder,
    };

    #[test]
    fn failed_word_reuses_its_own_taps_and_requires_a_matching_frame() {
        let raw = include_bytes!("../../../../fixtures/petal/narrow_320_legacy.y");
        let image = Luma::from_raw(640, 480, raw.to_vec()).unwrap();
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        let mut random = Xorshift32::new(20_261_215);
        let payload: Vec<_> = (0..15_411).map(|_| random.next_byte()).collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 36937,
        };
        let expected = encoder.lane_data(header.frame);
        for band in [0, 1] {
            let j = usize::from(band);
            let data = &expected.kana[j];
            let signs = encode_kana_lane(KanaLane::ALL[2 * j], &data[0]);
            let masks = neighbour_masks(band, &signs);
            let tiles = sample(&image, &frame, band);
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
            let lane = KanaLane::ALL[2 * j + 1];
            assert!(first.decode(lane, header).is_none());
            let refined = weighted_word(refined_tiles(band, &tiles, &signs, means, &masks, |i| {
                glyph_at(&first, i)
            }))
            .unwrap();
            let checked = refined.decode(lane, header).unwrap();
            assert_eq!(checked.result.data, data[1]);
            assert_eq!(
                (checked.result.corrected, checked.result.erasures),
                (19 - j, 7)
            );
            let adjacent = LaneHeader {
                frame: header.frame + 1,
                ..header
            };
            assert!(refined.decode(lane, adjacent).is_none());
            let pair = read(&image, &frame, band, adjacent).unwrap();
            assert_eq!(pair[0].result.data, data[0]);
            assert_eq!(pair[1].result.data, data[1]);
            assert!(pair.iter().all(|r| r.header == header));
        }
    }

    #[test]
    fn weak_predictions_are_available_without_relaxing_the_byte_decode_limit() {
        let lane = KanaLane::ALL[1];
        let header = LaneHeader { tag: 9, frame: 93 };
        let data = kana_data(header, lane, &[12; KANA_GLYPH_ATOMS * ATOM_LEN]);
        let encoded = encode_kana_lane(lane, &data);
        let predict = |weak: usize| {
            predict_word(PREDICTION_LIMIT, |i| {
                let glyph = (encoded[i / 2] >> (4 - (i % 2) * 4)) & 15;
                Some((glyph, if i / 2 < weak { 0.0 } else { 1.0 }))
            })
        };
        let good = predict(48).unwrap();
        assert_eq!(good.decode(lane, header).unwrap().result.data, data);
        for n in [49, 52, 60, 68] {
            let weak = predict(n).unwrap();
            assert_eq!(weak.word.as_slice(), encoded);
            assert!(weak.decode(lane, header).is_none());
        }
        assert!(predict(69).is_none());
    }

    #[test]
    fn strip_average_truncates_signed_sums_and_empty_strips_are_neutral() {
        let mut rows = [[0; GLYPH_COUNT]; MASK + 4];
        rows[SYMBOL + 2][0] = -7;
        rows[MASK + 1][0] = 2;
        rows[RESIDUAL][1] = 5;
        let mut group = Strip::EMPTY;
        let tile = Tile {
            taps: [3; COARSE_POINTS],
            sum: 108,
        };
        group.add(&tile, 3, 2, 2, &rows);
        group.add(&tile, 2, 1, 0, &rows);
        assert_eq!(&group.correction(&rows)[..2], &[-2, 2]);
        assert_eq!(Strip::EMPTY.correction(&rows), [0; GLYPH_COUNT]);
        assert!(weighted_word(|_| Some(classify([0; GLYPH_COUNT]))).is_none());
    }

    #[test]
    fn paired_read_binds_to_one_frame_and_respects_skipped_bands() {
        let raw = include_bytes!("../../../../fixtures/petal/narrow_320_480p.y");
        let image = Luma::from_raw(640, 480, raw.to_vec()).unwrap();
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        assert!(in_range(&frame));
        let payload: Vec<_> = (0..900u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8)
            .collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 41881,
        };
        let expected = encoder.lane_data(header.frame);
        for band in [0, 1] {
            let adjacent = LaneHeader {
                frame: header.frame + 1,
                ..header
            };
            let pair = read(&image, &frame, band, adjacent).unwrap();
            for (lane, result) in pair.iter().enumerate() {
                assert_eq!(result.header, header);
                assert_eq!(result.result.data, expected.kana[usize::from(band)][lane]);
            }
            assert!(
                read(
                    &image,
                    &frame,
                    band,
                    LaneHeader {
                        tag: header.tag ^ 1,
                        ..header
                    }
                )
                .is_none()
            );
            assert!(
                read(
                    &image,
                    &frame,
                    band,
                    LaneHeader {
                        frame: header.frame + 2,
                        ..header
                    }
                )
                .is_none()
            );
        }
        let cropped = Luma::from_raw(16, 16, vec![0; 256]).unwrap();
        assert!(read(&cropped, &frame, 0, header).is_none());
        let skipped = read_kana(&image, &frame, header, [true, false]);
        assert!(skipped[0].iter().all(Option::is_none));
        assert!(skipped[1].iter().all(Option::is_some));
    }

    #[test]
    fn centring_uses_only_visible_tiles_of_the_verified_polarity() {
        let tile = |v: u8| {
            Some(Tile {
                taps: [v; COARSE_POINTS],
                sum: u32::from(v) * COARSE_POINTS as u32,
            })
        };
        let tiles = [tile(60), None, tile(175), tile(61)];
        assert_eq!(levels(&tiles, &[0b0110_0000]), Some([61, 175]));
        assert_eq!(levels(&tiles, &[0b0100_0000]), None);
    }
}
