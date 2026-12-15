//! Resolve a short list of ambiguous glyph differences with the binary image
//! of the existing K code. Whitening is an XOR offset. Each possible change
//! therefore has a fixed syndrome independent of the other glyphs.
use super::*;
use crate::rs::{gf_exp, gf_mul};

const BASIS: usize = 224;
const LIMIT: usize = BASIS + 160;
const MAX_GAP: i32 = 3072;

#[derive(Clone, Copy)]
struct Change {
    byte: usize,
    delta: u8,
}

type Word = [u8; KANA_GLYPH_WORD];

/// A nibble has at most four independent differences. Include cheaper
/// differences first, even when several belong to the same tile.
fn alternatives(scores: &[Scores]) -> (Word, Vec<Change>) {
    let mut word = [0; KANA_GLYPH_WORD];
    let mut order = Vec::with_capacity(4 * KANA_DATA_TILES);
    for (i, row) in scores.iter().enumerate() {
        // A missing tile has all-zero scores, so all four bits are free.
        let best = usize::from(classify(*row).0);
        word[i / 2] |= (best as u8) << (4 - 4 * (i % 2));
        for (glyph, &value) in row.iter().enumerate() {
            let gap = row[best] - value;
            if gap < MAX_GAP && glyph != best {
                order.push((gap, i as u16, glyph as u8, (best ^ glyph) as u8));
            }
        }
    }
    order.sort_unstable();
    let mut span = [1u16; KANA_DATA_TILES];
    let mut changes = Vec::with_capacity(LIMIT);
    for (_, tile, _, d) in order {
        let i = usize::from(tile);
        let mut bits = span[i];
        if bits & (1 << d) != 0 {
            continue;
        }
        while bits != 0 {
            span[i] |= 1 << (bits.trailing_zeros() ^ u32::from(d));
            bits &= bits - 1;
        }
        changes.push(Change {
            byte: i / 2,
            delta: d << (4 - 4 * (i % 2)),
        });
        if changes.len() == LIMIT {
            break;
        }
    }
    (word, changes)
}

// Two halves keep both the syndrome and its witness in vector-sized chunks.
type Bits = [u128; 2];

/// Columns for roots 0..31. The last root is reserved for verification.
fn syndrome(byte: usize, mut value: u8) -> Bits {
    static COLUMNS: OnceLock<Vec<Bits>> = OnceLock::new();
    let columns = COLUMNS.get_or_init(|| {
        (0..KANA_GLYPH_WORD * 8)
            .map(|i| {
                let power = KANA_GLYPH_WORD - 1 - i / 8;
                std::array::from_fn(|half| {
                    u128::from_le_bytes(std::array::from_fn(|j| {
                        gf_mul(1 << (i % 8), gf_exp(power * (16 * half + j)))
                    }))
                })
            })
            .collect()
    });
    let mut s = [0; 2];
    while value != 0 {
        let col = columns[byte * 8 + value.trailing_zeros() as usize];
        s[0] ^= col[0];
        s[1] ^= col[1];
        value &= value - 1;
    }
    s
}

#[derive(Clone, Copy, Default)]
struct Column {
    residual: Bits,
    selected: Bits,
}

impl Column {
    fn xor(&mut self, other: &Self) {
        for i in 0..2 {
            self.residual[i] ^= other.residual[i];
            self.selected[i] ^= other.selected[i];
        }
    }
}

/// Project onto the non-pivot bits. Including the witness in each XOR
/// lets us reconstruct the word once, after an exact residual match.
fn reduce(mut column: Column, pivots: &[Column], used: Bits) -> Column {
    for (half, mask) in used.into_iter().enumerate() {
        loop {
            let bits = column.residual[half] & mask;
            if bits == 0 {
                break;
            }
            column.xor(&pivots[128 * half + bits.trailing_zeros() as usize]);
        }
    }
    column
}

fn solve(target: Bits, changes: &[Change], word: &mut Word) -> Option<()> {
    let (basis, extra) = changes.split_at(BASIS.min(changes.len()));
    let mut pivots = vec![Column::default(); 256];
    let mut used = [0; 2];
    for (i, c) in basis.iter().enumerate() {
        let mut col = Column {
            residual: syndrome(c.byte, c.delta),
            selected: [0; 2],
        };
        col.selected[i / 128] = 1 << (i % 128);
        let col = reduce(col, &pivots, used);
        let half = col.residual.iter().position(|&bits| bits != 0)?;
        let bit = col.residual[half].trailing_zeros() as usize;
        used[half] |= 1 << bit;
        pivots[128 * half + bit] = col;
    }
    let mut rhs = reduce(
        Column {
            residual: target,
            selected: [0; 2],
        },
        &pivots,
        used,
    );
    if rhs.residual != [0; 2] {
        // Meet in the middle. A pair costs a comparison, not another solve.
        let mut previous: Vec<Column> = Vec::with_capacity(extra.len());
        for c in extra {
            let col = reduce(
                Column {
                    residual: syndrome(c.byte, c.delta),
                    selected: [0; 2],
                },
                &pivots,
                used,
            );
            let mut need = rhs;
            need.xor(&col);
            if need.residual != [0; 2] {
                let Some(i) = previous.iter().position(|x| x.residual == need.residual) else {
                    previous.push(col);
                    continue;
                };
                need.xor(&previous[i]);
                word[extra[i].byte] ^= extra[i].delta;
            }
            word[c.byte] ^= c.delta;
            rhs = need;
            break;
        }
        if rhs.residual != [0; 2] {
            return None;
        }
    }
    for (i, c) in basis.iter().enumerate() {
        if rhs.selected[i / 128] & (1 << (i % 128)) != 0 {
            word[c.byte] ^= c.delta;
        }
    }
    Some(())
}

pub(super) fn recover(scores: &[Scores], lane: KanaLane, header: LaneHeader) -> Option<KanaResult> {
    let (hard, changes) = alternatives(scores);
    let mut target = [0; 2];
    for (i, (&byte, mask)) in hard.iter().zip(lane.whitening()).enumerate() {
        let s = syndrome(i, byte ^ mask);
        target[0] ^= s[0];
        target[1] ^= s[1];
    }
    let mut word = hard;
    solve(target, &changes, &mut word)?;
    // The search has no access to the CRC. Require an exact RS word
    // (all 33 roots) and the verified polarity lane's exact frame.
    let mut result = checked_kana(lane, header.tag, &[header.frame], &word, &[])?;
    if result.result.corrected != 0 {
        return None;
    }
    result.result.corrected = hard.iter().zip(&word).filter(|(a, b)| a != b).count();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode::{DecodeOptions, decode},
        stream::StreamEncoder,
    };

    #[test]
    fn solve_rejects_dependent_columns_and_inconsistent_residuals() {
        let c = Change {
            byte: 148,
            delta: 0x91,
        };
        assert_eq!(
            syndrome(c.byte, c.delta),
            [u128::from_le_bytes([0x91; 16]); 2]
        );
        let mut word = [0; KANA_GLYPH_WORD];
        assert!(solve([0; 2], &[c, c], &mut word).is_none());
        assert!(solve(syndrome(0, 1), &[c], &mut word).is_none());
        assert_eq!(word, [0; KANA_GLYPH_WORD]);
    }

    #[test]
    fn tied_scores_include_only_independent_differences_in_tile_order() {
        let rows = [[0; GLYPH_COUNT]; KANA_DATA_TILES];
        let (word, changes) = alternatives(&rows);
        assert_eq!(word, [0; KANA_GLYPH_WORD]);
        assert_eq!(changes.len(), LIMIT);
        for (i, c) in changes.iter().enumerate() {
            assert_eq!(c.byte, i / 8);
            assert_eq!(c.delta, 1 << ((i % 8) ^ 4));
        }
        let mut row = [-MAX_GAP; GLYPH_COUNT];
        row[15] = 0;
        row[2] = -MAX_GAP + 1;
        let (word, changes) = alternatives(&[row]);
        assert_eq!(word[0], 0xf0);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].delta, 0xd0);
    }

    #[test]
    fn missing_nibbles_are_free_but_full_parity_and_exact_crc_are_required() {
        let header = LaneHeader {
            tag: 42,
            frame: 900,
        };
        let lane = KanaLane::ALL[3];
        let data = kana_data(header, lane, &[0xa3; KANA_GLYPH_ATOMS * ATOM_LEN]);
        let word = encode_kana_lane(lane, &data);
        let hard_scores = |bytes: &[u8]| {
            let mut rows = vec![[-MAX_GAP; GLYPH_COUNT]; KANA_DATA_TILES];
            for (i, row) in rows.iter_mut().enumerate() {
                let nibble = (bytes[i / 2] >> (4 - 4 * (i % 2))) & 15;
                row[usize::from(nibble)] = 0;
            }
            rows
        };
        let mut rows = hard_scores(&word);
        for row in rows.iter_mut().take(50).step_by(2) {
            *row = [0; GLYPH_COUNT];
        }
        let result = recover(&rows, lane, header).unwrap();
        assert_eq!(result.result.data, data);
        assert_eq!(result.result.erasures, 0);
        assert_eq!(
            result.result.corrected,
            word[..25].iter().filter(|&&v| v >= 16).count()
        );
        assert!(
            recover(
                &rows,
                lane,
                LaneHeader {
                    frame: 901,
                    ..header
                }
            )
            .is_none()
        );
        assert!(recover(&rows, lane, LaneHeader { tag: 43, ..header }).is_none());
        assert!(recover(&rows, KanaLane::ALL[1], header).is_none());

        // Add a nonzero codeword with just 32 roots in the parity tail.
        // The candidate still has the right payload and CRC and zero
        // search residual. The independent 33rd root must reject it.
        let mut bad = word;
        for (v, delta) in bad[lane.data_len()..]
            .iter_mut()
            .zip(ReedSolomon::new(32).encode(&[1]))
        {
            *v ^= delta;
        }
        assert!(recover(&hard_scores(&bad), lane, header).is_none());
    }

    #[test]
    fn older_optics_recover_with_zero_one_and_two_extra_differences() {
        let raw = include_bytes!("../../../../../fixtures/petal/narrow_320_legacy.y");
        let mut rng = Xorshift32::new(20_261_215);
        let payload: Vec<_> = (0..15_411).map(|_| rng.next_byte()).collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 36937,
        };
        let expected = encoder.lane_data(header.frame);
        for (dim, corrected) in [(true, [23, 19]), (false, [19, 23])] {
            let pixels = raw
                .iter()
                .map(|&v| {
                    if dim {
                        (4 * u16::from(v) / 5) as u8
                    } else {
                        v / 14 * 14
                    }
                })
                .collect();
            let image = Luma::from_raw(640, 480, pixels).unwrap();
            let frame = decode(&image, &DecodeOptions::default()).unwrap();
            for band in [0, 1] {
                let j = usize::from(band);
                let pair = read(
                    &image,
                    &frame,
                    band,
                    LaneHeader {
                        frame: header.frame + 1,
                        ..header
                    },
                )
                .unwrap();
                for (k, r) in pair.iter().enumerate() {
                    assert_eq!(r.header, header);
                    assert_eq!(r.result.data, expected.kana[j][k]);
                }
                assert_eq!(
                    (pair[1].result.corrected, pair[1].result.erasures),
                    (corrected[j], 0)
                );
            }
        }
    }
}
