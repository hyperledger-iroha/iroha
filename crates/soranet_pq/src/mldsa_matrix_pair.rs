//! Expand two FIPS 204 matrix rows with parallel `Keccak-f[1600]` permutations on Arm SHA3.
#[cfg(all(target_feature = "neon", target_endian = "little"))]
use super::Q;
use super::{N, PolyVec, montgomery_reduce};
use keccak::{Backend, BackendClosure, Keccak, ParState1600, State1600};

// SHAKE128 emits 21 little-endian words per permutation, i.e. 56 three-byte candidates.
const RATE_WORDS: usize = 168 / 8;

/// One padded absorption block for SHAKE128(rho || column || row).
fn matrix_prefix(rho: &[u8; 32]) -> State1600 {
    let mut state = [0; 25];
    for (word, bytes) in state.iter_mut().zip(rho.as_chunks::<8>().0) {
        *word = u64::from_le_bytes(*bytes);
    }
    state[4] = 0x1f << 16; // SHAKE suffix after the two nonce bytes.
    state[RATE_WORDS - 1] = 1 << 63;
    state
}

/// One table lookup expands four little-endian three-byte codes into four words.
/// Only the low 23 bits enter RejNTTPoly. A whole rate block almost always
/// fits the modulus, so check its maximum once, then compact only on rejection.
#[cfg(all(target_feature = "neon", target_endian = "little"))]
#[inline]
fn read_rate(state: &State1600, out: &mut [i32]) -> usize {
    use core::arch::aarch64::{
        vandq_u32, vdupq_n_u32, vld1q_u8, vmaxq_u32, vmaxvq_u32, vqtbl1q_u8, vreinterpretq_u32_u8,
        vst1q_u32,
    };
    const SHUFFLE: [u8; 16] = [0, 1, 2, 16, 3, 4, 5, 16, 6, 7, 8, 16, 9, 10, 11, 16];
    // SAFETY: the state contains 25 initialized contiguous u64 words. Only
    // little-endian targets use these bytes directly.
    let bytes =
        unsafe { core::slice::from_raw_parts(state.as_ptr().cast::<u8>(), size_of_val(state)) };
    let count = out.len().min(56) & !3;
    // SAFETY: each lookup loads 16 bytes from an offset at most 156 of the
    // 200-byte state. The shuffle consumes only the first 12 (inside the
    // SHAKE rate) and zeroes each fourth byte. Each destination has four i32s.
    let largest = unsafe {
        let shuffle = vld1q_u8(SHUFFLE.as_ptr());
        let mask = vdupq_n_u32(0x7f_ffff);
        let mut largest = vdupq_n_u32(0);
        for (i, dst) in out[..count].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let encoded = vld1q_u8(bytes.as_ptr().add(12 * i));
            let expanded = vandq_u32(vreinterpretq_u32_u8(vqtbl1q_u8(encoded, shuffle)), mask);
            vst1q_u32(dst.as_mut_ptr().cast(), expanded);
            largest = vmaxq_u32(largest, expanded);
        }
        vmaxvq_u32(largest)
    };
    let mut used = count;
    if largest >= Q as u32 {
        used = 0;
        for i in 0..count {
            let candidate = out[i];
            if candidate < Q {
                out[used] = candidate;
                used += 1;
            }
        }
    }
    // The last squeeze can exhaust the destination halfway through a block.
    for &[a, b, c] in bytes[3 * count..8 * RATE_WORDS].as_chunks::<3>().0 {
        if used == out.len() {
            break;
        }
        let candidate = i32::from_le_bytes([a, b, c & 0x7f, 0]);
        if candidate < Q {
            out[used] = candidate;
            used += 1;
        }
    }
    used
}

#[cfg(not(all(target_feature = "neon", target_endian = "little")))]
#[inline]
fn read_rate(state: &State1600, out: &mut [i32]) -> usize {
    let words = state[..RATE_WORDS].as_chunks::<3>().0.iter().copied();
    super::read_uniform_coefficients(words, out)
}

struct RowPair<'a> {
    states: [State1600; 2],
    coefficients: &'a mut [[i32; N]; 2],
}

impl BackendClosure for RowPair<'_> {
    #[inline]
    fn call_once<B: Backend>(mut self) {
        let mut filled = [0; 2];
        let permute_pair = B::get_par_f1600();
        let permute_one = B::get_f1600();
        while filled != [N; 2] {
            let (groups, tail) = ParState1600::<B>::slice_as_chunks_mut(&mut self.states);
            groups.iter_mut().for_each(permute_pair);
            tail.iter_mut().for_each(permute_one);
            for ((state, out), used) in self
                .states
                .iter()
                .zip(self.coefficients.iter_mut())
                .zip(&mut filled)
            {
                *used += read_rate(state, &mut out[*used..]);
            }
        }
    }
}

fn sample_pair(prefix: &State1600, first_row: usize, column: usize, out: &mut [[i32; N]; 2]) {
    let states = core::array::from_fn(|lane| {
        let mut state = *prefix;
        state[4] |= ((first_row + lane) as u64) << 8 | column as u64;
        state
    });
    Keccak::new().with_backend(RowPair {
        states,
        coefficients: out,
    });
}

pub(super) fn multiply<const K: usize, const L: usize>(
    rho: &[u8; 32],
    response: &PolyVec<L>,
) -> PolyVec<K> {
    const {
        assert!(K.is_multiple_of(2) && K <= 8 && L <= 7);
    }
    let prefix = matrix_prefix(rho);
    let mut result = PolyVec::default();
    let mut coefficients = [[0; N]; 2];
    for (pair, rows) in result.polys.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let mut sums = [[0_i64; N]; 2];
        for (column, z) in response.polys.iter().enumerate() {
            sample_pair(&prefix, 2 * pair, column, &mut coefficients);
            for (sum, matrix_poly) in sums.iter_mut().zip(&coefficients) {
                for ((acc, &a), &z) in sum.iter_mut().zip(matrix_poly).zip(&z.coeffs) {
                    *acc += i64::from(a) * i64::from(z);
                }
            }
        }
        // Each row has the same seven-term bound as the portable matrix product.
        for (row, sum) in rows.iter_mut().zip(&sums) {
            for (out, &product) in row.coeffs.iter_mut().zip(sum) {
                *out = montgomery_reduce(product);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_rate_matches_scalar_for_every_tail_length_and_rejection_position() {
        for rejected in 0..=56 {
            let mut bytes = [0xff; 200];
            for (i, dst) in bytes[..168].chunks_exact_mut(3).enumerate() {
                let v = if i == rejected || i % 11 == 10 {
                    super::super::Q as u32
                } else {
                    (i as u32 * 113 + 36) | 0x80_0000
                };
                dst.copy_from_slice(&v.to_le_bytes()[..3]);
            }
            let state = core::array::from_fn(|i| u64::from_le_bytes(bytes.as_chunks::<8>().0[i]));
            for len in 0..=57 {
                let mut expected = [-1; 57];
                let mut actual = [-1; 57];
                let words = state[..RATE_WORDS].as_chunks::<3>().0.iter().copied();
                let n = super::super::read_uniform_coefficients(words, &mut expected[..len]);
                assert_eq!(read_rate(&state, &mut actual[..len]), n);
                assert_eq!(actual[..n], expected[..n]);
                assert_eq!(actual[len..], expected[len..]);
            }
        }
    }

    #[test]
    fn paired_rows_match_independent_shake_readers_including_rejections() {
        for key in [0, 1, 127, 255] {
            let rho = core::array::from_fn(|i| (i as u8).wrapping_mul(37) ^ key);
            for (row, column) in [(0, 0), (2, 4), (6, 5), (6, 6)] {
                let mut actual = [[0; N]; 2];
                sample_pair(&matrix_prefix(&rho), row, column, &mut actual);
                for (lane, poly) in actual.iter().enumerate() {
                    assert_eq!(
                        *poly,
                        super::super::matrix_entry(&rho, row + lane, column).coeffs
                    );
                }
            }
        }
    }
}
