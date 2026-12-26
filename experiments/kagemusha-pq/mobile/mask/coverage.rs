//! Public-data certificate for the independent wire mask model of the rotated fold.
//! This checks a finite-field linear map at fixed challenges. It does not certify
//! the distribution of dependent PLONK oracles or of a Fiat–Shamir transcript.

use std::collections::BTreeSet;

use anyhow::{Result, bail, ensure};
use plonky2::{
    field::{extension::quadratic::QuadraticExtension, types::Field},
    fri::structure::{FriCoefficient, FriInstanceInfo},
    plonk::circuit_builder::{MASK_ROWS as BLIND, MASK_START as FIRST},
    util::reverse_bits,
};
use rayon::prelude::*;

use super::{F, Proof, Verifier};

type E = QuadraticExtension<F>;
const LOG_N: usize = 15;
const N: usize = 1 << LOG_N;
const RATE: usize = 6;
const STEP: usize = 4;
const ARITY: usize = 1 << STEP;
const TAIL: usize = N / ARITY / ARITY;
const QUERIES: usize = 22;
const MAX_ROWS: usize = 2 + TAIL + 2 * (ARITY - 1) * QUERIES;
const _: () = assert!(MAX_ROWS <= BLIND && FIRST + BLIND < N);

fn conjugate(QuadraticExtension([a, b]): E) -> E {
    QuadraticExtension([a, -b])
}

/// Lagrange row node and bit-reversed FRI query node, respectively.
fn blind_node(column: usize) -> E {
    F::primitive_root_of_unity(LOG_N)
        .exp_u64((FIRST + column) as u64)
        .into()
}

fn node(level: usize, index: usize) -> E {
    let bits = LOG_N + RATE - STEP * level;
    let shift = F::MULTIPLICATIVE_GROUP_GENERATOR.exp_power_of_2(STEP * level);
    let root = F::primitive_root_of_unity(bits);
    (shift * root.exp_u64(reverse_bits(index, bits) as u64)).into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sample {
    Wire(E),
    Fold(usize, E),
}

/// Interpolate the entire polynomial after two reductions. Each occupied
/// coset already determines one point in the next layer. Avoid counting it twice.
fn samples(z: E, indices: &[usize]) -> Result<(usize, Vec<Sample>)> {
    ensure!(z != conjugate(z), "expected a non-base opening");
    ensure!(indices.len() == QUERIES && indices.iter().all(|&i| i < N << RATE));
    let mut seen: BTreeSet<_> = indices.iter().copied().collect();
    let mut rows = vec![Sample::Wire(z), Sample::Wire(conjugate(z))];
    rows.extend(seen.iter().map(|&i| Sample::Wire(node(0, i))));
    let wire_rows = rows.len();
    for level in 0..2 {
        let parents: BTreeSet<_> = seen.iter().map(|i| i >> STEP).collect();
        for &parent in &parents {
            let start = parent << STEP;
            for i in start..start + ARITY {
                if !seen.contains(&i) {
                    rows.push(Sample::Fold(level, node(level, i)));
                }
            }
        }
        seen = parents;
    }
    rows.extend(
        (0..TAIL << RATE)
            .filter(|i| !seen.contains(i))
            .take(TAIL - seen.len())
            .map(|i| Sample::Fold(2, node(2, i))),
    );
    ensure!(rows.len() <= MAX_ROWS);
    Ok((wire_rows, rows))
}

/// T(n,a,x) = sum a^(n-1-i) x^i, including the removable diagonal.
fn series(bits: usize, a: E, x: E) -> E {
    if x == a {
        let n = 1 << bits;
        E::from_canonical_usize(n) * x.exp_u64((n - 1) as u64)
    } else {
        (x.exp_power_of_2(bits) - a.exp_power_of_2(bits)) / (x - a)
    }
}

struct Folded {
    point: [E; 3],
    factor: [E; 3],
}

impl Folded {
    fn new(a: E, betas: [E; 2]) -> Self {
        let a1 = a.exp_power_of_2(STEP);
        let first = series(STEP, a, betas[0]);
        Self {
            point: [a, a1, a1.exp_power_of_2(STEP)],
            factor: [E::ONE, first, first * series(STEP, a1, betas[1])],
        }
    }

    fn eval(&self, level: usize, x: E) -> E {
        self.factor[level] * series(LOG_N - STEP * level, self.point[level], x)
    }
}

/// One Lagrange polynomial and its divided difference at z, before
/// and after radix-16 coefficient folds.
struct Column {
    h: Folded,
    scale: E,
    divided: E,
}

impl Column {
    fn new(i: usize, z: E, betas: [E; 2]) -> Self {
        let h = blind_node(i);
        let scale = h / E::from_canonical_usize(N);
        Self {
            h: Folded::new(h, betas),
            scale,
            divided: scale / (z - h),
        }
    }

    fn entry(&self, row: Sample, z: &Folded) -> E {
        match row {
            Sample::Wire(x) => self.scale * self.h.eval(0, x),
            Sample::Fold(level, x) => self.divided * (z.eval(level, x) - self.h.eval(level, x)),
        }
    }
}

/// Deterministic elimination over E. Only the disjoint row updates are parallel.
/// No witness, sampled mask values, or opened polynomial values enter this matrix.
fn nonsingular(mut matrix: Vec<Vec<E>>) -> bool {
    let n = matrix.len();
    if n == 0 || matrix.iter().any(|row| row.len() != n) {
        return false;
    }
    for j in 0..n {
        let Some(p) = (j..n).find(|&i| matrix[i][j] != E::ZERO) else {
            return false;
        };
        matrix.swap(j, p);
        let (head, rest) = matrix.split_at_mut(j + 1);
        let pivot = &head[j];
        let inv = pivot[j].inverse();
        let update = |row: &mut Vec<E>| {
            let factor = row[j] * inv;
            for (r, &v) in row[j + 1..].iter_mut().zip(&pivot[j + 1..]) {
                *r -= factor * v;
            }
        };
        if rest.len() >= 128 {
            rest.par_iter_mut().with_min_len(16).for_each(update);
        } else {
            rest.iter_mut().for_each(update);
        }
    }
    true
}

fn certify(z: E, betas: [E; 2], indices: &[usize]) -> Result<(usize, usize)> {
    let (wires, rows) = samples(z, indices)?;
    let columns: Vec<_> = (0..rows.len()).map(|i| Column::new(i, z, betas)).collect();
    let at_z = Folded::new(z, betas);
    let matrix: Vec<Vec<_>> = rows
        .par_iter()
        .map(|&r| columns.iter().map(|h| h.entry(r, &at_z)).collect())
        .collect();
    // All remaining wire columns can use this same minor independently.
    let ordinary = matrix[..wires]
        .iter()
        .map(|r| r[..wires].to_vec())
        .collect();
    ensure!(nonsingular(ordinary), "ordinary wire minor uncertified");
    ensure!(nonsingular(matrix), "joint wire minor uncertified");
    Ok((wires, rows.len()))
}

/// Reuse the authenticated linear expressions, including the projected
/// terminals. The second batch shifts the first by alpha^3.
fn check_weights(
    instance: &FriInstanceInfo<F, 2>,
    z: E,
    alpha: E,
    proof: &Proof,
    indices: &[usize],
) -> Result<()> {
    let [local, shifted] = instance.batches.as_slice() else {
        bail!("expected two denominators");
    };
    ensure!(local.openings.len() == 127 && shifted.openings.len() == 3);
    ensure!(local.point == z && shifted.point == z * E::from(F::primitive_root_of_unity(LOG_N)));
    let mut weights = [E::ZERO; 128];
    for (i, batch) in instance.batches.iter().enumerate() {
        let skip = if i == 0 { shifted.openings.len() } else { 0 };
        for (expr, power) in batch.openings.iter().zip(alpha.powers().skip(skip)) {
            for term in &expr.terms {
                let poly = &term.polynomial;
                let c = match term.coefficient {
                    FriCoefficient::One => E::ONE,
                    FriCoefficient::Constant(w) => w,
                    FriCoefficient::PointPower(_) => bail!("unexpected opening coefficient"),
                };
                let j = poly.polynomial_index;
                let slot = match (i, poly.oracle_index) {
                    (0, 0) if j < 47 => j,
                    (0, 1) if j < 53 => 47 + j,
                    (0, 2) if j < 10 => 100 + j,
                    (0, 3) if j < 16 => 110 + j,
                    (1, 2) if j < 2 => 126 + j,
                    _ => bail!("unexpected polynomial in projected opening"),
                };
                weights[slot] += power * c;
            }
        }
    }
    independent(weights[47 + 51], weights[47 + 52])?;

    // Also check the entire expansion against each authenticated FRI coset.
    // The 128 slots include the two virtual rotated Z columns at the end.
    let o = &proof.proof.openings;
    let claims = [
        &o.constants[..],
        &o.plonk_sigmas,
        &o.wires,
        &o.plonk_zs,
        &o.partial_products,
        &o.quotient_polys,
        &o.plonk_zs_next,
    ]
    .concat();
    let rounds = &proof.proof.opening_proof.query_round_proofs;
    ensure!(claims.len() == 128 && indices.len() == QUERIES && rounds.len() == QUERIES);
    for (&index, round) in indices.iter().zip(rounds) {
        let initial = &round.initial_trees_proof;
        let products = initial.unsalted_evals(2, true);
        let values = [
            initial.unsalted_evals(0, false),
            initial.unsalted_evals(1, true),
            products,
            initial.unsalted_evals(3, true),
            &products[..2],
        ]
        .concat();
        ensure!(values.len() == 128);
        let x = node(0, index);
        let mut sum = [E::ZERO; 2];
        for j in 0..128 {
            sum[usize::from(j >= 126)] += weights[j] * (E::from(values[j]) - claims[j]);
        }
        let at_x = sum[0] / (x - z) + sum[1] / (x - shifted.point);
        ensure!(
            at_x == round.steps[0].evals[index % ARITY],
            "FRI expansion mismatch"
        );
    }
    Ok(())
}

fn independent(QuadraticExtension([a, b]): E, QuadraticExtension([c, d]): E) -> Result<()> {
    ensure!(a * d != b * c, "wire coefficients must span the extension");
    Ok(())
}

impl Verifier {
    pub(super) fn check_linear_layer(&self, proof: &Proof) -> Result<()> {
        let common = &self.data.common;
        let params = &common.fri_params;
        ensure!(
            common.degree() == N
                && common.config.num_wires == 53
                && common.config.num_routed_wires == 40
        );
        ensure!(params.config.rate_bits == RATE && params.reduction_arity_bits == [STEP; 3]);
        let challenges = proof.get_challenges(
            proof.get_public_inputs_hash(),
            &self.data.verifier_only.circuit_digest,
            common,
        )?;
        let z = challenges.plonk_zeta;
        let fri = &challenges.fri_challenges;
        let instance = proof.projected_instance(&challenges, common)?;
        check_weights(&instance, z, fri.fri_alpha, proof, &fri.fri_query_indices)?;
        let &[b0, b1, _] = fri.fri_betas.as_slice() else {
            bail!("expected three folds");
        };
        let (wire, joint) = certify(z, [b0, b1], &fri.fri_query_indices)?;
        println!(
            "fixed_linear_model=verified wire_minor={wire} joint_minor={joint} blind_rows={BLIND}"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{field::ops::Square, fri::verifier::compute_evaluation};

    fn eval(coefficients: &[E], x: E) -> E {
        coefficients.iter().rev().fold(E::ZERO, |v, &c| v * x + c)
    }

    #[test]
    fn direct_division_and_backend_interpolation_agree_with_kernel() {
        let z = QuadraticExtension([F::TWO, F::ONE]);
        let betas = [z + E::ONE, z.square()];
        let at_z = Folded::new(z, betas);
        for i in [0, MAX_ROWS - 1, BLIND - 1] {
            let h = blind_node(i);
            let column = Column::new(i, z, betas);
            let inv = E::from_canonical_usize(N).inverse();
            // Inverse DFT of the unit vector at the corresponding subgroup row.
            let mut coeffs: Vec<_> = h.inverse().powers().take(N).map(|v| v * inv).collect();
            for x in [z, conjugate(z), h, node(0, 15)] {
                assert_eq!(eval(&coeffs, x), column.entry(Sample::Wire(x), &at_z));
            }
            let mut carry = E::ZERO;
            for c in coeffs.iter_mut().rev() {
                let next = carry * z + *c;
                *c = carry;
                carry = next;
            }
            assert_eq!(carry, column.entry(Sample::Wire(z), &at_z));
            for (level, beta) in betas.into_iter().enumerate() {
                let start = ((N << RATE >> (level * STEP)) / 2) + 32;
                let ys = std::array::from_fn::<_, ARITY, _>(|j| {
                    let x = node(level, start + j);
                    let y = eval(&coeffs, x);
                    assert_eq!(column.entry(Sample::Fold(level, x), &at_z), y);
                    assert_eq!(x.exp_power_of_2(STEP), node(level + 1, start >> STEP));
                    y
                });
                coeffs = coeffs
                    .chunks_exact(ARITY)
                    .map(|chunk| eval(chunk, beta))
                    .collect();
                let y = eval(&coeffs, node(level + 1, start >> STEP));
                for j in [0, 1, 9, 15] {
                    let QuadraticExtension([x, high]) = node(level, start + j);
                    assert_eq!(high, F::ZERO);
                    assert_eq!(y, compute_evaluation::<F, 2>(x, j, STEP, &ys, beta));
                }
                assert_eq!(
                    y,
                    column.entry(
                        Sample::Fold(level + 1, node(level + 1, start >> STEP)),
                        &at_z
                    )
                );
            }
        }
    }

    #[test]
    fn repeated_queries_and_shared_cosets_are_counted_once() -> Result<()> {
        let z = QuadraticExtension([F::ONE, F::ONE]);
        let mut indices = [0; QUERIES];
        assert_eq!(certify(z, [z, z.square()], &indices)?, (3, 160));
        indices[..4].copy_from_slice(&[1, 16, 17, 256]);
        let (n, rows) = samples(z, &indices)?;
        assert_eq!(n, 7);
        assert_eq!(rows.len(), 130 + 15 * (3 + 2));
        assert_eq!(certify(z, [z, z.square()], &indices)?, (n, rows.len()));
        let all = std::array::from_fn::<_, QUERIES, _>(|i| i << 8);
        assert_eq!(samples(z, &all)?.1.len(), MAX_ROWS);
        assert!(samples(z, &all[..21]).is_err());
        indices[0] = N << RATE;
        assert!(samples(z, &indices).is_err());
        assert!(samples(E::ONE, &all).is_err());
        Ok(())
    }

    #[test]
    fn exact_minors_and_basis() {
        let u = QuadraticExtension([F::ZERO, F::ONE]);
        assert!(independent(E::ONE, u).is_ok());
        assert!(independent(u, u + u).is_err());
        assert!(nonsingular(vec![vec![E::ZERO, u], vec![E::ONE, E::ZERO]]));
        assert!(!nonsingular(vec![vec![E::ONE, u], vec![u, u.square()]]));
        assert!(!nonsingular(vec![vec![u], vec![u]]));
        assert!(!nonsingular(Vec::new()));
        assert_eq!(series(STEP, E::ZERO, E::ZERO), E::ZERO);
        assert_eq!(
            series(STEP, u, u),
            E::from_canonical_usize(16) * u.exp_u64(15)
        );
    }
}
