//! Sparse evaluation of the canonical width-three partial rounds.
//!
//! The lower-right block of the MDS acts only on the two coordinates outside
//! the S-box. Its powers can be moved out of the round loop, as in Grassi et
//! al., Supplementary Material B (<https://eprint.iacr.org/2019/458>). Each
//! partial round uses five field multiplications for mixing. A final two-by-two
//! change of coordinates returns all three outputs to the canonical basis.
//! The sparse constants are derived once in the field crate's arithmetic and
//! evaluated in the limb representation of [`super::bn254_limbs`].

use super::{FULL_ROUNDS_HALF, Fe, Fr, WIDTH3_PARTIAL_ROUNDS, poseidon3_params};
use halo2curves::ff::Field;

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
    constant: Fe,
    top: [Fe; 2],
    left: [Fe; 2],
}

pub(super) struct PartialRounds {
    diagonal: Fe,
    rounds: [SparseRound; WIDTH3_PARTIAL_ROUNDS],
    tail_matrix: [[Fe; 2]; 2],
    final_offset: [Fe; 3],
}

impl PartialRounds {
    pub(super) fn from_dense() -> Self {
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
                constant: Fe::from_fr(rc[0] + offset[0]),
                top: [
                    power[0][0] * top[0] + power[1][0] * top[1],
                    power[0][1] * top[0] + power[1][1] * top[1],
                ]
                .map(Fe::from_fr),
                left: left.map(Fe::from_fr),
            };
            let shifted = [rc[1] + offset[1], rc[2] + offset[2]];
            let next = transform(tail, shifted);
            offset = [dot(top, shifted), next[0], next[1]];
            power = power.map(|[u, v]| [u * a + v * c, u * b + v * d]);
            round
        });
        Self {
            diagonal: Fe::from_fr(mds[0][0]),
            rounds,
            tail_matrix: power.map(|row| row.map(Fe::from_fr)),
            final_offset: offset.map(Fe::from_fr),
        }
    }

    /// Apply all partial rounds. Each mixing sum is reduced once.
    #[inline(always)]
    pub(super) fn permute(&self, state: &mut [Fe; 3]) {
        let [mut x, mut y, mut z] = *state;
        for round in &self.rounds {
            let nonlinear = x.add(round.constant).pow5();
            x = Fe::dot3(
                [self.diagonal, round.top[0], round.top[1]],
                [nonlinear, y, z],
            );
            y = y.add(round.left[0].mul(nonlinear));
            z = z.add(round.left[1].mul(nonlinear));
        }
        let pair = [y, z];
        *state = [
            x.add(self.final_offset[0]),
            Fe::dot2(self.tail_matrix[0], pair).add(self.final_offset[1]),
            Fe::dot2(self.tail_matrix[1], pair).add(self.final_offset[2]),
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::super::{apply_mds3, sbox};
    use super::*;

    #[test]
    fn sparse_partial_rounds_match_all_three_dense_outputs() {
        let (constants, mds) = poseidon3_params();
        let partial = &constants[FULL_ROUNDS_HALF..FULL_ROUNDS_HALF + WIDTH3_PARTIAL_ROUNDS];
        let sparse_rounds = PartialRounds::from_dense();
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
            let mut sparse = dense.map(Fe::from_fr);
            sparse_rounds.permute(&mut sparse);
            for rc in partial {
                dense = [sbox(dense[0] + rc[0]), dense[1] + rc[1], dense[2] + rc[2]];
                apply_mds3(&mut dense, mds);
            }
            assert_eq!(sparse.map(Fe::to_fr), dense, "partial-round state {index}");
        }
    }
}
