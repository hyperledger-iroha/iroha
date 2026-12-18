//! Lossless projection for late, low-degree FRI commitments.
//!
//! Just before this reduction the codeword evaluates a polynomial of degree
//! less than d on a shifted subgroup. Each distinct output of the preceding
//! fold supplies a point for free. Complete the interpolant with ordinary
//! query openings and, where independent, the final polynomial coefficients.
//! Rebuild the bit-reversed codeword, its Merkle tree and all its paths.

use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::{extension::flatten, polynomial::PolynomialCoeffs, types::Field},
    fri::verifier::compute_evaluation,
    hash::{merkle_tree::MerkleTree, path_compression::compress_merkle_proofs},
    plonk::proof::CompressedProof,
    util::{reverse_bits, reverse_index_bits_in_place},
};

use super::{Common, Compressed, Direction, E, F};
use crate::suite::H;

// Bound quadratic interpolation and the temporary full commitment. These
// limits are part of the fixed projection. No wire field selects the mode.
const MAX_POINTS: usize = 256;
const MAX_DOMAIN: usize = 8192;

// Interpolate directly in the extension field. Construct Z(X) = ∏(X - x_i)
// and Z'(x_i) = ∏_{j != i}(x_i - x_j) using each pair of roots once.
// One batch inversion and linear scratch space suffice for the whole fold.
fn interpolate(samples: &[(E, E)]) -> Result<(PolynomialCoeffs<E>, Vec<E>)> {
    let n = samples.len();
    ensure!((1..=MAX_POINTS).contains(&n), "invalid FRI sample count");
    let mut product = vec![E::ZERO; n + 1];
    product[0] = E::ONE;
    let mut denominators = vec![E::ONE; n];
    for (i, &(x, _)) in samples.iter().enumerate() {
        product[i + 1] = product[i];
        for j in (1..=i).rev() {
            product[j] = product[j - 1] - x * product[j];
        }
        product[0] *= -x;

        let mut denominator = E::ONE;
        for (j, &(prior, _)) in samples[..i].iter().enumerate() {
            let difference = x - prior;
            denominator *= difference;
            denominators[j] *= -difference;
        }
        denominators[i] = denominator;
    }
    // The backend batch inverter requires a nonzero product.
    ensure!(
        denominators.iter().all(Field::is_nonzero),
        "repeated FRI sample point"
    );
    let weights = E::batch_multiplicative_inverse(&denominators);
    let mut coefficients = vec![E::ZERO; n];
    for (&(x, y), weight) in samples.iter().zip(weights) {
        // Accumulate y_i / Z'(x_i) times the coefficients of Z(X)/(X - x_i)
        // by synthetic division, from the leading term down.
        let scale = y * weight;
        let mut quotient = E::ZERO;
        for (coefficient, &z) in coefficients.iter_mut().zip(&product[1..]).rev() {
            quotient = z + x * quotient;
            *coefficient += scale * quotient;
        }
    }
    let mut polynomial = PolynomialCoeffs::new(coefficients);
    polynomial.trim();
    Ok((polynomial, product))
}

// The final committed polynomial has 128 coefficients. Folding each block
// of 16 at beta gives the eight coefficients already in the transcript.
// Use the actual shifted points for this level so beta needs no rescaling.
const LAST: usize = 8;
const BLOCK: usize = 16;
const BOUND: usize = LAST * BLOCK;

fn fold(coeffs: &[E; BOUND], beta: E) -> [E; LAST] {
    let mut output = [E::ZERO; LAST];
    for (value, chunk) in output.iter_mut().zip(coeffs.as_chunks::<BLOCK>().0) {
        *value = chunk.iter().rev().fold(E::ZERO, |acc, &c| acc * beta + c);
    }
    output
}

// After 120 ordinary samples all compatible polynomials have the form
// I + Z * A, where I interpolates the samples, Z vanishes at their points,
// and deg A < 8. The columns of the system are fold(X^j Z). Only public
// points and beta determine the pivots. A singular matrix requires the
// remaining eight ordinary samples, regardless of the right-hand side.
fn complete(
    samples: &[(E, E)],
    beta: E,
    final_coeffs: &[E; LAST],
) -> Result<Option<PolynomialCoeffs<E>>> {
    ensure!(
        samples.len() == BOUND - LAST,
        "invalid final FRI sample count"
    );
    let (interpolant, product) = interpolate(samples)?;
    let mut base = [E::ZERO; BOUND];
    base[..interpolant.len()].copy_from_slice(&interpolant.coeffs);
    let mut matrix = [[E::ZERO; LAST]; LAST];
    for j in 0..LAST {
        let mut column = [E::ZERO; BOUND];
        column[j..j + product.len()].copy_from_slice(&product);
        for (row, entry) in matrix.iter_mut().zip(fold(&column, beta)) {
            row[j] = entry;
        }
    }
    let known = fold(&base, beta);
    let mut rhs: [E; LAST] = core::array::from_fn(|i| final_coeffs[i] - known[i]);
    for j in 0..LAST {
        let Some(pivot) = (j..LAST).find(|&k| matrix[k][j].is_nonzero()) else {
            return Ok(None);
        };
        matrix.swap(j, pivot);
        rhs.swap(j, pivot);
        let inverse = matrix[j][j].inverse();
        for entry in &mut matrix[j] {
            *entry *= inverse;
        }
        rhs[j] *= inverse;
        let row = matrix[j];
        let value = rhs[j];
        for k in 0..LAST {
            if k != j {
                let factor = matrix[k][j];
                for (entry, a) in matrix[k].iter_mut().zip(row) {
                    *entry -= factor * a;
                }
                rhs[k] -= factor * value;
            }
        }
    }
    for (j, a) in rhs.into_iter().enumerate() {
        for (c, &z) in base[j..].iter_mut().zip(&product) {
            *c += z * a;
        }
    }
    ensure!(
        fold(&base, beta) == *final_coeffs,
        "inconsistent final FRI fold"
    );
    Ok(Some(PolynomialCoeffs::new(base.to_vec())))
}

// Query indices, caps and all fold challenges are already fixed. Only
// completed, earlier rows may supply an inferred point. In particular, a
// second query into the same leaf can identify a *different* usable slot.
fn prior_values(
    proof: &Compressed,
    common: &Common,
    level: usize,
    prior: usize,
    direction: Direction<'_>,
) -> Result<BTreeMap<usize, E>> {
    let mut values = BTreeMap::new();
    if level == 0 {
        return Ok(values);
    }
    let params = &common.fri_params;
    let bits = params.reduction_arity_bits[level - 1];
    let offset = prior.checked_sub(bits).context("invalid prior FRI fold")?;
    let arity = 1 << params.reduction_arity_bits[level];
    let indices = &proof.proof.opening_proof.query_round_proofs.indices;
    let expanded;
    let source = match direction {
        Direction::Encode(p, _) => p,
        Direction::Decode { digest, .. } => {
            // The backend restores the missing input in each prior leaf
            // from the initial oracles and exact transcript. Its API takes
            // ownership. Keep our partially filled maps for continued input.
            // Never use the unfilled suffix of this temporary expansion.
            let p = &proof.proof;
            let prefix = Compressed {
                public_inputs: proof.public_inputs.clone(),
                proof: CompressedProof {
                    wires_cap: p.wires_cap.clone(),
                    plonk_zs_partial_products_cap: p.plonk_zs_partial_products_cap.clone(),
                    quotient_polys_cap: p.quotient_polys_cap.clone(),
                    openings: p.openings.clone(),
                    opening_proof: p.opening_proof.clone(),
                },
            };
            expanded = prefix.decompress(&digest, common)?;
            &expanded
        }
    };
    let log_n = params.lde_bits();
    let root = F::primitive_root_of_unity(log_n);
    for (&query, round) in indices
        .iter()
        .zip(&source.proof.opening_proof.query_round_proofs)
    {
        let index = query >> prior;
        let Entry::Vacant(entry) = values.entry(index) else {
            continue;
        };
        let value = match direction {
            // This proof has already been produced and verified locally.
            // The reconstructed codeword must match every copy below.
            Direction::Encode(_, _) => round.steps[level].evals[index % arity],
            Direction::Decode { betas, .. } => {
                let beta = *betas.get(level - 1).context("missing FRI fold challenge")?;
                let x = F::coset_shift() * root.exp_u64(reverse_bits(query, log_n) as u64);
                let slot = (query >> offset) % (1 << bits);
                let inputs = &round.steps[level - 1].evals;
                ensure!(inputs.len() == 1 << bits, "invalid prior FRI leaf");
                compute_evaluation::<F, 2>(x.exp_power_of_2(offset), slot, bits, inputs, beta)
            }
        };
        entry.insert(value);
    }
    Ok(values)
}

/// Return false exactly when this level uses ordinary compressed openings.
/// The caller validated the geometry and derived the indices locally.
pub(super) fn project(
    proof: &mut Compressed,
    common: &Common,
    level: usize,
    direction: Direction<'_>,
    words: &mut impl FnMut(&mut [F]) -> Result<()>,
) -> Result<bool> {
    let params = &common.fri_params;
    let prior: usize = params.reduction_arity_bits[..level].iter().sum();
    let bits = params.reduction_arity_bits[level];
    let degree_bits = params
        .degree_bits
        .checked_sub(prior)
        .context("invalid FRI reduction")?;
    let domain_bits = params.lde_bits() - prior;
    let degree = 1 << degree_bits;
    let domain = 1 << domain_bits;
    let arity = 1 << bits;
    let count = proof.proof.opening_proof.query_round_proofs.steps[level].len();
    if degree > MAX_POINTS || domain > MAX_DOMAIN || count * (arity - 1) <= degree {
        return Ok(false);
    }

    let known = prior_values(proof, common, level, prior, direction)?;
    let fri = &mut proof.proof.opening_proof;
    let queries = &mut fri.query_round_proofs;
    let cosets = &mut queries.steps[level];
    // The first query for a coset determines both its inferred evaluation
    // and the order in which the backend assigns shared authentication nodes.
    let mut omitted = BTreeMap::new();
    let mut order = Vec::with_capacity(cosets.len());
    for &query in &queries.indices {
        let index = query >> prior;
        let leaf = index >> bits;
        if let Entry::Vacant(slot) = omitted.entry(leaf) {
            slot.insert(index % arity);
            order.push(leaf);
        }
    }
    ensure!(order.len() == cosets.len(), "inconsistent FRI tail cosets");

    // Only the final commitment of the selected geometry can use the
    // eight transmitted coefficients. Earlier levels retain the ordinary
    // interpolation rule. Neither case consumes a mode byte.
    let last = level + 1 == params.reduction_arity_bits.len()
        && degree == BOUND
        && domain == 8192
        && arity == BLOCK;
    let shift: E = if last {
        F::coset_shift().exp_power_of_2(prior).into()
    } else {
        E::ONE
    };
    let root = E::primitive_root_of_unity(domain_bits);
    let x = |index| shift * root.exp_u64(reverse_bits(index, domain_bits) as u64);
    let mut samples = Vec::with_capacity(degree);
    for (&index, &value) in known.iter().take(degree) {
        samples.push((x(index), value));
    }
    let mut slots = Vec::with_capacity(degree);
    for (&leaf, &skip) in &omitted {
        for (pos, slot) in (0..arity).filter(|&j| j != skip).enumerate() {
            let index = leaf * arity + slot;
            if !known.contains_key(&index) {
                slots.push((leaf, pos, index));
            }
        }
    }
    if last {
        // Opening all 16 points of a coset already determines one
        // equation on the final polynomial. Spread the samples across
        // cosets first to avoid those linear dependencies.
        slots.sort_unstable_by_key(|&(leaf, pos, _)| (pos, leaf));
    }
    let mut slots = slots.into_iter();
    let mut read = |samples: &mut Vec<(E, E)>, target: usize| -> Result<()> {
        while samples.len() < target {
            let (leaf, pos, index) = slots.next().context("short FRI tail samples")?;
            let y = cosets
                .get_mut(&leaf)
                .and_then(|s| s.evals.get_mut(pos))
                .context("missing FRI tail sample")?;
            words(&mut y.0)?;
            samples.push((x(index), *y));
        }
        Ok(())
    };
    let mut recovered = None;
    let mut check = None;
    if last {
        let betas = match direction {
            Direction::Encode(_, betas) | Direction::Decode { betas, .. } => betas,
        };
        let beta = *betas.get(level).context("missing last FRI challenge")?;
        let coefficients: &[E; LAST] = fri.final_poly.coeffs.as_slice().try_into()?;
        check = Some((beta, coefficients));
        if samples.len() <= BOUND - LAST {
            read(&mut samples, BOUND - LAST)?;
            recovered = complete(&samples, beta, coefficients)?;
        }
    }
    let mut poly = match recovered {
        Some(poly) => poly,
        None => {
            read(&mut samples, degree)?;
            let mut poly = interpolate(&samples)?.0;
            if let Some((beta, coefficients)) = check {
                poly.coeffs.resize(BOUND, E::ZERO);
                ensure!(
                    fold(poly.coeffs.as_slice().try_into()?, beta) == *coefficients,
                    "inconsistent final FRI fold"
                );
            }
            poly
        }
    };
    poly.coeffs.resize(domain, E::ZERO);
    let mut codeword = if last {
        poly.coset_fft(shift)
    } else {
        poly.fft()
    }
    .values;
    reverse_index_bits_in_place(&mut codeword);
    ensure!(
        known
            .iter()
            .all(|(&index, y)| codeword.get(index) == Some(y)),
        "inconsistent prior FRI evaluation"
    );
    let leaves = codeword.chunks_exact(arity).map(flatten::<F, 2>).collect();
    let height = params.config.cap_height;
    let tree = MerkleTree::<F, H>::new(leaves, height);
    ensure!(
        Some(&tree.cap) == fri.commit_phase_merkle_caps.get(level),
        "reconstructed FRI tail cap mismatch"
    );

    if let Direction::Encode(p, _) = direction {
        // Do not canonicalize inconsistent original data, even the element
        // the backend would otherwise infer from the preceding level.
        for (round, &query) in p
            .proof
            .opening_proof
            .query_round_proofs
            .iter()
            .zip(&queries.indices)
        {
            let leaf = query >> (prior + bits);
            let step = &round.steps[level];
            ensure!(
                step.evals == codeword[leaf * arity..(leaf + 1) * arity]
                    && step.merkle_proof == tree.prove(leaf),
                "inconsistent FRI tail opening"
            );
        }
    } else {
        let paths = order
            .iter()
            .map(|&leaf| tree.prove(leaf))
            .collect::<Vec<_>>();
        let compressed = compress_merkle_proofs(height, &order, &paths);
        for (leaf, path) in order.into_iter().zip(compressed) {
            let step = cosets.get_mut(&leaf).context("missing FRI tail coset")?;
            step.evals = codeword[leaf * arity..(leaf + 1) * arity].to_vec();
            step.evals.remove(omitted[&leaf]);
            step.merkle_proof = path;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use plonky2::field::interpolation::interpolant;

    use super::*;

    #[test]
    fn batch_interpolation_matches_backend_on_subgroups_shifted_samples_and_zero() -> Result<()> {
        let uniform = E::two_adic_subgroup(6);
        let root = E::primitive_root_of_unity(11);
        let shift = E::MULTIPLICATIVE_GROUP_GENERATOR;
        // i * (2i + 1) is a permutation modulo 2048. Take an irregular
        // subset, including exponents on both sides of the wraparound.
        let irregular = (0..128)
            .map(|i| shift * root.exp_u64(i * (2 * i + 1)))
            .collect::<Vec<_>>();
        for points in [uniform, irregular] {
            let samples = points
                .into_iter()
                .enumerate()
                .map(|(i, x)| {
                    let t = E::from_canonical_usize(i + 1);
                    (x, t + E::POWER_OF_TWO_GENERATOR * t * t)
                })
                .collect::<Vec<_>>();
            let (recovered, _) = interpolate(&samples)?;
            assert_eq!(recovered.coeffs, interpolant(&samples).coeffs);
            for &(x, y) in &samples {
                assert_eq!(recovered.eval(x), y);
            }
        }
        let zeros = (0..MAX_POINTS)
            .map(|i| (E::from_canonical_usize(i), E::ZERO))
            .collect::<Vec<_>>();
        assert_eq!(interpolate(&zeros)?.0.coeffs, interpolant(&zeros).coeffs);
        assert_eq!(interpolate(&[(E::ZERO, E::ONE)])?.0.coeffs, [E::ONE]);
        Ok(())
    }

    #[test]
    fn batch_interpolation_rejects_repeated_points_and_invalid_counts() {
        for value in [E::ZERO, E::ONE] {
            let samples = [(E::ONE, E::ZERO), (E::ZERO, E::ONE), (E::ONE, value)];
            assert_eq!(
                interpolate(&samples).unwrap_err().to_string(),
                "repeated FRI sample point"
            );
        }
        assert!(interpolate(&[]).is_err());
        assert!(interpolate(&[(E::ONE, E::ONE); MAX_POINTS + 1]).is_err());
    }

    #[test]
    fn last_fold_recovers_all_coefficients_and_detects_dependent_equations() -> Result<()> {
        let coefficients: [E; BOUND] =
            core::array::from_fn(|i| E::from_canonical_usize(i + 1) + E::POWER_OF_TWO_GENERATOR);
        let polynomial = PolynomialCoeffs::new(coefficients.to_vec());
        let shift: E = F::coset_shift().exp_power_of_2(8).into();
        let root = E::primitive_root_of_unity(13);
        let sample = |i: usize| {
            let point = shift * root.exp_u64(i as u64);
            (point, polynomial.eval(point))
        };
        let beta = E::POWER_OF_TWO_GENERATOR + E::TWO;
        let final_coeffs = fold(&coefficients, beta);
        let mut points: Vec<_> = (0..BOUND - LAST).map(sample).collect();
        let exact = complete(&points, beta, &final_coeffs)?.context("unexpected rank loss")?;
        assert_eq!(exact.coeffs, coefficients);
        assert!(complete(&points[1..], beta, &final_coeffs).is_err());
        // One whole coset determines a final evaluation on its own.
        // Even a forged right-hand side cannot change this rank choice.
        for (j, point) in points[..BLOCK].iter_mut().enumerate() {
            *point = sample(j * 512);
        }
        for values in [final_coeffs, [E::ZERO; LAST]] {
            assert!(complete(&points, beta, &values)?.is_none());
        }
        Ok(())
    }
}
