//! Evaluate the width-three partial rounds by eliminating the two linear coordinates.
//!
//! Write the MDS as [[m, v], [w, B]]. After folding the round constants
//! into offsets, the first coordinate x and the two-coordinate column Y obey
//!
//! ```text
//! f_i = (x_i + c_i)^5
//! x_{i+1} = m f_i + v Y_i                 Y_{i+1} = w f_i + B Y_i.
//! ```
//!
//! Set T = tr(B), D = det(B), k = v w and h = v B w. Substituting the
//! Cayley–Hamilton identity B² = T B - D I eliminates Y after two rounds.
//!
//! ```text
//! x_{i+1} = m f_i + T x_i - D x_{i-1} + (k - T m) f_{i-1} + (h - T k + D m) f_{i-2}.
//! ```
//!
//! Scale x_i by e_i, where e_0 = 1 and e_{i+1} = e_i^5 / m. The scaled
//! S-box output g_i = e_i^5 f_i already equals e_{i+1} m f_i. The other
//! four terms now fit one independently reducible dot product per round.
//!
//! Store the translated coordinate u_i = e_i (x_i + c_i). If A and B
//! are the two scaled x coefficients, the constant in the affine row
//! becomes s_(i+1) − A s_i − B s_(i−1), with s_i = e_i c_i and s_n = 0.
//! The S-box now consumes u_i directly. All coefficients and offsets are
//! derived once from the canonical field parameters.

use super::{
    FULL_ROUNDS_HALF, Fe, Fr, WIDTH3_PARTIAL_ROUNDS, bn254_limbs::AffineStep, poseidon3_params,
    sbox,
};
use halo2curves::ff::Field;

type Pair = [Fr; 2];
type Matrix = [Pair; 2];

fn dot(row: Pair, column: Pair) -> Fr {
    row[0] * column[0] + row[1] * column[1]
}

fn transform(matrix: Matrix, column: Pair) -> Pair {
    matrix.map(|row| dot(row, column))
}

pub(super) struct PartialRounds {
    initial_shifts: [Fe; 3],
    first: [Fe; 2],
    second: [Fe; 3],
    steps: [AffineStep; WIDTH3_PARTIAL_ROUNDS - 2],
    unscale: Fe,
    tail_matrix: [[Fe; 4]; 2],
    final_offset: [Fe; 3],
}

impl PartialRounds {
    pub(super) fn from_dense() -> Self {
        let (constants, mds) = poseidon3_params();
        let [[m, v0, v1], [w0, a, b], [w1, c, d]] = *mds;
        let tail = [[a, b], [c, d]];
        let v = [v0, v1];
        let w = [w0, w1];
        let vb = [v0 * a + v1 * c, v0 * b + v1 * d];
        let trace = a + d;
        let det = a * d - b * c;
        let k = dot(v, w);
        let h = dot(vb, w);
        let inv_m = m.invert().expect("the selected MDS has nonzero m");

        // r_i = e_{i+1} / e_i, so r_0 = 1/m and r_{i+1} = r_i^5.
        let mut ratio = inv_m;
        let ratios: [Fr; WIDTH3_PARTIAL_ROUNDS] = std::array::from_fn(|_| {
            let current = ratio;
            ratio = sbox(current);
            current
        });
        let mut scale = Fr::ONE;
        let mut offset = [Fr::ZERO; 3];
        let shifts: [Fr; WIDTH3_PARTIAL_ROUNDS] = std::array::from_fn(|i| {
            let rc = constants[FULL_ROUNDS_HALF + i];
            let constant = scale * (rc[0] + offset[0]);
            scale *= ratios[i];
            // Keep the constant part of Y separate until the next S-box or exit.
            let shifted = [rc[1] + offset[1], rc[2] + offset[2]];
            let next = transform(tail, shifted);
            offset = [dot(v, shifted), next[0], next[1]];
            constant
        });

        // Seed the recurrence with v Y_0 and k f_0 + v B Y_0. Here g_0 = f_0.
        let first = v.map(|x| Fe::from_fr(x * ratios[0]));
        let e2 = ratios[0] * ratios[1];
        let second = [k, vb[0], vb[1]].map(|x| Fe::from_fr(x * e2));
        let steps = std::array::from_fn(|j| {
            let i = j + 2;
            let current = ratios[i];
            let previous = current * ratios[i - 1];
            let a = trace * current;
            let b = -det * previous;
            let bias =
                shifts.get(i + 1).copied().unwrap_or(Fr::ZERO) - a * shifts[i] - b * shifts[i - 1];
            AffineStep::new(
                [
                    a,
                    b,
                    (k * inv_m - trace) * current,
                    ((h - trace * k) * inv_m + det) * previous,
                ],
                bias,
            )
        });

        // With n rounds and R = [v; v B], recover both tail coordinates from
        // R Y_{n-2} = [x_{n-1} - m f_{n-2}, x_n - m f_{n-1} - k f_{n-2}].
        // Fold B² R^-1, the two forcing terms B w and w, and the inverse
        // scales into two rows acting directly on the last four registers.
        let inv_det = (v0 * vb[1] - v1 * vb[0])
            .invert()
            .expect("the selected MDS has independent rows v and v B");
        let inv_r = [
            [vb[1] * inv_det, -v1 * inv_det],
            [-vb[0] * inv_det, v0 * inv_det],
        ];
        let bw = transform(tail, w);
        let unscale = scale.invert().expect("all scales are nonzero");
        let prev_unscale = unscale * ratios[WIDTH3_PARTIAL_ROUNDS - 1];
        let tail_matrix = std::array::from_fn(|i| {
            let [u, t] = tail[i];
            let [r, s] = [u * a + t * c, u * b + t * d];
            let p = r * inv_r[0][0] + s * inv_r[1][0];
            let q = r * inv_r[0][1] + s * inv_r[1][1];
            // u_n has no shift, while u_(n−1) still includes s_(n−1).
            offset[i + 1] -= p * prev_unscale * shifts[WIDTH3_PARTIAL_ROUNDS - 1];
            [
                p * prev_unscale,
                q * unscale,
                (bw[i] - p * m - q * k) * inv_m * prev_unscale,
                (w[i] - q * m) * inv_m * unscale,
            ]
            .map(Fe::from_fr)
        });
        Self {
            initial_shifts: std::array::from_fn(|i| Fe::from_fr(shifts[i])),
            first,
            second,
            steps,
            unscale: Fe::from_fr(unscale),
            tail_matrix,
            final_offset: offset.map(Fe::from_fr),
        }
    }

    #[inline(always)]
    pub(super) fn permute(&self, state: &mut [Fe; 3]) {
        let [x0, y, z] = *state;
        let [s0, s1, s2] = self.initial_shifts;
        let g0 = x0.add(s0).pow5();
        let u1 = g0.add(Fe::dot(self.first, [y, z])).add(s1);
        let g1 = u1.pow5();
        let u2 = g1.add(Fe::dot(self.second, [g0, y, z])).add(s2);
        let last = AffineStep::apply_all(&self.steps, [u1, u2, g0, g1]);
        *state = [
            last[1].mul(self.unscale).add(self.final_offset[0]),
            Fe::dot(self.tail_matrix[0], last).add(self.final_offset[1]),
            Fe::dot(self.tail_matrix[1], last).add(self.final_offset[2]),
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::super::apply_mds3;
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
        for index in 0..262 {
            let mut dense = match index {
                0 => [Fr::ZERO; 3],
                1 => [-Fr::ONE; 3],
                2..=4 => {
                    let mut state = [Fr::ZERO; 3];
                    state[index - 2] = Fr::ONE;
                    state
                }
                5 => partial[0].map(|x| -x),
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
