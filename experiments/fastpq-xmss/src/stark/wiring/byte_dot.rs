//! Project one Keccak row across votes using binary field addition.

use super::{F, State, circuit::BITS};

/// Add the dot product of the 1,600 bit weights with each corresponding
/// state to its accumulator. Bit zero is the low bit of the first lane.
pub(super) fn compress(weights: &[F], states: &[State], sums: &mut [F]) {
    assert_eq!(weights.len(), BITS);
    assert_eq!(states.len(), sums.len());
    if states.is_empty() || weights.iter().all(|w| *w == F::ZERO) {
        return;
    }

    // For short columns, looking up the set bits directly takes fewer
    // additions than building all 256 subsets for each byte.
    if states.len() < 64 {
        for (lane, bits) in weights.as_chunks::<64>().0.iter().enumerate() {
            let mut active = 0u64;
            for (bit, &weight) in bits.iter().enumerate() {
                active |= u64::from(weight != F::ZERO) << bit;
            }
            if active == 0 {
                continue;
            }
            for (state, sum) in states.iter().zip(&mut *sums) {
                let mut word = state[lane] & active;
                while word != 0 {
                    *sum += bits[word.trailing_zeros() as usize];
                    word &= word - 1;
                }
            }
        }
        return;
    }

    // Reuse 48 KiB of tables for one lane at a time. Track only the live
    // bytes so sparse projections never read a table from an earlier lane.
    let mut tables = [[F::ZERO; 256]; 8];
    for (lane, bits) in weights.as_chunks::<64>().0.iter().enumerate() {
        let mut active = [0; 8];
        let mut count = 0;
        for (byte, group) in bits.as_chunks::<8>().0.iter().enumerate() {
            if group.iter().all(|w| *w == F::ZERO) {
                continue;
            }
            active[count] = byte;
            count += 1;
            // Subsets with this bit set extend the already computed lower
            // half by one field addition. Entry zero always remains zero.
            for (bit, &weight) in group.iter().enumerate() {
                let width = 1 << bit;
                let (lower, upper) = tables[byte][..2 * width].split_at_mut(width);
                for (dst, &src) in upper.iter_mut().zip(lower.iter()) {
                    *dst = src + weight;
                }
            }
        }
        if count == 8 {
            // The common dense case has fixed offsets for all eight loads.
            for (state, sum) in states.iter().zip(&mut *sums) {
                let bytes = state[lane].to_le_bytes();
                for i in 0..8 {
                    *sum += tables[i][usize::from(bytes[i])];
                }
            }
        } else if count != 0 {
            for (state, sum) in states.iter().zip(&mut *sums) {
                let bytes = state[lane].to_le_bytes();
                for &i in &active[..count] {
                    *sum += tables[i][usize::from(bytes[i])];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_and_dense_columns_match_individual_bits() {
        let states: Vec<State> = (0..8192u64)
            .map(|i| {
                std::array::from_fn(|lane| {
                    (i * 25 + lane as u64)
                        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                        .rotate_left(lane as u32)
                })
            })
            .collect();
        let dense: Vec<_> = (1..=BITS as u64)
            .map(|i| F::new(i, i.rotate_right(5), i * i))
            .collect();
        let mut sparse = vec![F::ZERO; BITS];
        // One full lane, two isolated bytes in the next, and empty lanes.
        sparse[..64].copy_from_slice(&dense[..64]);
        for i in [64, 71, 111, 1040, BITS - 1] {
            sparse[i] = dense[i];
        }
        for weights in [vec![F::ZERO; BITS], sparse, dense] {
            for len in [0, 2, 63, 64, 129, 8192] {
                let states = &states[..len];
                let mut sums: Vec<_> = (0..len).map(|i| F::new(1, 2, i as u64)).collect();
                let mut expected = sums.clone();
                for (state, sum) in states.iter().zip(&mut expected) {
                    for (i, &weight) in weights.iter().enumerate() {
                        if state[i / 64] >> (i % 64) & 1 != 0 {
                            *sum += weight;
                        }
                    }
                }
                compress(&weights, states, &mut sums);
                assert_eq!(sums, expected, "column length {len}");
            }
        }
    }

    #[test]
    fn high_bits_follow_little_endian_lane_order_and_accumulate() {
        let mut weights = vec![F::ZERO; BITS];
        for (i, bit) in [7, 8, 63, 64, 1599].into_iter().enumerate() {
            weights[bit] = F::new(1 << i, 0, 0);
        }
        let mut state = [0; 25];
        state[0] = 0x8000_0000_0000_0080;
        state[1] = 1;
        state[24] = 1 << 63;
        for len in [2, 64] {
            let states = vec![state; len];
            let mut sums = vec![F::Y; len];
            compress(&weights, &states, &mut sums);
            assert_eq!(sums, vec![F::new(0b11101, 1, 0); len]);
            compress(&weights, &states, &mut sums);
            assert_eq!(sums, vec![F::Y; len]);
        }
    }
}
