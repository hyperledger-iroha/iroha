//! Sparse evaluation of the canonical width-three partial rounds.
//!
//! The lower-right block of the MDS acts only on the two coordinates outside
//! the S-box. Its powers can be moved out of the round loop, as in Grassi et
//! al., Supplementary Material B (<https://eprint.iacr.org/2019/458>). Each
//! partial round uses five field multiplications for mixing. A final two-by-two
//! change of coordinates returns all three outputs to the canonical basis.

use super::{FULL_ROUNDS_HALF, Fr, WIDTH3_PARTIAL_ROUNDS, poseidon3_params, sbox};
use halo2curves::ff::Field;
use std::sync::OnceLock;

type Pair = [Fr; 2];
type Matrix = [Pair; 2];

#[inline(always)]
fn dot(row: Pair, column: Pair) -> Fr {
    row[0] * column[0] + row[1] * column[1]
}

fn transform(matrix: Matrix, column: Pair) -> Pair {
    matrix.map(|row| dot(row, column))
}

struct SparseRound {
    constant: Fr,
    top: Pair,
    left: Pair,
}

struct PartialRounds {
    diagonal: Fr,
    rounds: [SparseRound; WIDTH3_PARTIAL_ROUNDS],
    tail_matrix: Matrix,
    final_offset: [Fr; 3],
}

impl PartialRounds {
    fn from_dense() -> Self {
        let (constants, mds) = poseidon3_params();
        let tail = [[mds[1][1], mds[1][2]], [mds[2][1], mds[2][2]]];
        let [[a, b], [c, d]] = tail;
        let inverse_det = (a * d - b * c)
            .invert()
            .expect("the selected MDS has an invertible two-by-two minor");
        let inverse = [
            [d * inverse_det, -b * inverse_det],
            [-c * inverse_det, a * inverse_det],
        ];
        let mut power = [[Fr::ONE, Fr::ZERO], [Fr::ZERO, Fr::ONE]];
        let mut left = [mds[1][0], mds[2][0]];
        let mut offset = [Fr::ZERO; 3];
        let top = [mds[0][1], mds[0][2]];

        // Write the dense state before round i as (x + offset[0],
        // B^i y + offset[1..]), with B the tail matrix. Only x enters
        // the S-box. The sparse round therefore needs top = v B^i and
        // left = B^(-i-1) w, where v and w are the off-diagonal MDS blocks.
        let rounds = std::array::from_fn(|i| {
            let rc = constants[FULL_ROUNDS_HALF + i];
            left = transform(inverse, left);
            let round = SparseRound {
                constant: rc[0] + offset[0],
                top: [
                    power[0][0] * top[0] + power[1][0] * top[1],
                    power[0][1] * top[0] + power[1][1] * top[1],
                ],
                left,
            };
            let shifted = [rc[1] + offset[1], rc[2] + offset[2]];
            let next = transform(tail, shifted);
            offset = [dot(top, shifted), next[0], next[1]];
            power = power.map(|[u, v]| [u * a + v * c, u * b + v * d]);
            round
        });
        Self {
            diagonal: mds[0][0],
            rounds,
            tail_matrix: power,
            final_offset: offset,
        }
    }

    #[inline]
    fn permute(&self, state: &mut [Fr; 3]) {
        let [mut x, mut y, mut z] = *state;
        for round in &self.rounds {
            let nonlinear = sbox(x + round.constant);
            x = self.diagonal * nonlinear + dot(round.top, [y, z]);
            y += round.left[0] * nonlinear;
            z += round.left[1] * nonlinear;
        }
        let tail = transform(self.tail_matrix, [y, z]);
        *state = [
            x + self.final_offset[0],
            tail[0] + self.final_offset[1],
            tail[1] + self.final_offset[2],
        ];
    }
}

pub(super) fn permute_partial_rounds(state: &mut [Fr; 3]) {
    static PARTIAL: OnceLock<PartialRounds> = OnceLock::new();
    PARTIAL
        .get_or_init(PartialRounds::from_dense)
        .permute(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_partial_rounds_match_all_three_dense_outputs() {
        use super::super::apply_mds3;
        let (constants, mds) = poseidon3_params();
        let partial = &constants[FULL_ROUNDS_HALF..FULL_ROUNDS_HALF + WIDTH3_PARTIAL_ROUNDS];
        let mut seed = 0x9424_ec35_21a1_f386_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for index in 0..69 {
            let mut dense = match index {
                0 => [Fr::ZERO; 3],
                1 => [-Fr::ONE; 3],
                2..=4 => {
                    let mut state = [Fr::ZERO; 3];
                    state[index - 2] = Fr::ONE;
                    state
                }
                _ => std::array::from_fn(|_| Fr::from_raw(std::array::from_fn(|_| next()))),
            };
            let mut sparse = dense;
            permute_partial_rounds(&mut sparse);
            for rc in partial {
                dense = [sbox(dense[0] + rc[0]), dense[1] + rc[1], dense[2] + rc[2]];
                apply_mds3(&mut dense, mds);
            }
            assert_eq!(sparse, dense, "partial-round state {index}");
        }
    }
}
