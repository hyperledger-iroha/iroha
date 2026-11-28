//! Expand two FIPS 204 matrix rows with parallel `Keccak-f[1600]` permutations on Arm SHA3.
use super::{N, PolyVec, montgomery_reduce, read_uniform_coefficients};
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
                let words = state[..RATE_WORDS].as_chunks::<3>().0.iter().copied();
                *used += read_uniform_coefficients(words, &mut out[*used..]);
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
