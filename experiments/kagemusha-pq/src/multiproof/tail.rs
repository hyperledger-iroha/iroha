//! Lossless projection for late, low-degree FRI commitments.
//!
//! Just before this reduction the codeword evaluates a polynomial of degree
//! less than d on a shifted subgroup. Each distinct output of the preceding
//! fold supplies a point for free. Complete the interpolant with ordinary
//! query openings. The last commitment must be reconstructed before drawing
//! its folding challenge, so the final coefficients are never inputs here.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::{extension::flatten, polynomial::PolynomialCoeffs, types::Field},
    fri::FriParams,
    hash::{merkle_tree::MerkleTree, path_compression::compress_merkle_proofs},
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
fn interpolate(samples: &[(E, E)]) -> Result<PolynomialCoeffs<E>> {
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
    Ok(polynomial)
}

// In the selected profile each block of 16 coefficients folds to one
// final coefficient. Use shifted points so beta needs no rescaling.
const LAST: usize = 8;
const BLOCK: usize = 16;
const BOUND: usize = LAST * BLOCK;

pub(super) fn fold(coeffs: &[E; BOUND], beta: E) -> [E; LAST] {
    let mut output = [E::ZERO; LAST];
    for (value, chunk) in output.iter_mut().zip(coeffs.as_chunks::<BLOCK>().0) {
        *value = chunk.iter().rev().fold(E::ZERO, |acc, &c| acc * beta + c);
    }
    output
}

/// The transcript and query sections must agree on whether to omit the
/// final coefficients. Only local parameters and the ordered indices decide.
pub(crate) fn rebuild_final(common: &Common, indices: &[usize]) -> bool {
    can_interpolate_final(&common.fri_params, indices)
}

fn can_interpolate_final(params: &FriParams, indices: &[usize]) -> bool {
    let Some((&bits, earlier)) = params.reduction_arity_bits.split_last() else {
        return false;
    };
    let prior: usize = earlier.iter().sum();
    if earlier.is_empty()
        || params.config.cap_height != 0
        || bits != BLOCK.ilog2() as usize
        || params.degree_bits.checked_sub(prior) != Some(BOUND.ilog2() as usize)
        || params.lde_bits().checked_sub(prior) != Some(MAX_DOMAIN.ilog2() as usize)
    {
        return false;
    }
    // A complete coset supplies all 16 samples, including the one inferred
    // by the preceding fold. Eight distinct leaves suffice even at equality.
    indices
        .iter()
        .map(|i| i >> (prior + bits))
        .collect::<BTreeSet<_>>()
        .len()
        >= LAST
}

// Only completed, earlier rows may supply an inferred point. A second
// query into the same leaf can identify a different usable slot.
fn prior_values(
    proof: &Compressed,
    level: usize,
    prior: usize,
    arity: usize,
    direction: &Direction<'_>,
) -> Result<BTreeMap<usize, E>> {
    let mut values = BTreeMap::new();
    if level == 0 {
        return Ok(values);
    }
    let indices = &proof.proof.opening_proof.query_round_proofs.indices;
    for (round, &query) in indices.iter().enumerate() {
        let index = query >> prior;
        let Entry::Vacant(entry) = values.entry(index) else {
            continue;
        };
        let value = match direction {
            // Encode checks every copy against the reconstructed codeword.
            Direction::Encode(p, _) => {
                p.proof.opening_proof.query_round_proofs[round].steps[level].evals[index % arity]
            }
            Direction::Decode { known, .. } => {
                *known.get(&index).context("missing prior FRI evaluation")?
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
    mut direction: Direction<'_>,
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
    let rounds = &proof.proof.opening_proof.query_round_proofs;
    let count = rounds.steps[level].len();
    let last =
        level + 1 == params.reduction_arity_bits.len() && rebuild_final(common, &rounds.indices);
    if degree > MAX_POINTS || domain > MAX_DOMAIN || (!last && count * (arity - 1) <= degree) {
        return Ok(false);
    }

    let known = prior_values(proof, level, prior, arity, &direction)?;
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
    // Keep canonical leaf and slot order, excluding values supplied by the
    // preceding fold. Every additional sample is an existing query opening.
    'leaves: for (&leaf, &skip) in &omitted {
        for (pos, slot) in (0..arity).filter(|&j| j != skip).enumerate() {
            if samples.len() == degree {
                break 'leaves;
            }
            let index = leaf * arity + slot;
            if known.contains_key(&index) {
                continue;
            }
            let y = cosets
                .get_mut(&leaf)
                .and_then(|s| s.evals.get_mut(pos))
                .context("missing FRI tail sample")?;
            words(&mut y.0)?;
            samples.push((x(index), *y));
        }
    }
    ensure!(samples.len() == degree, "short FRI tail samples");
    let mut poly = interpolate(&samples)?;
    if last {
        poly.coeffs.resize(BOUND, E::ZERO);
        let coeffs: &[E; BOUND] = poly.coeffs.as_slice().try_into()?;
        match direction {
            Direction::Encode(_, betas) => {
                let beta = *betas.get(level).context("missing last FRI challenge")?;
                ensure!(
                    fold(coeffs, beta).as_slice() == fri.final_poly.coeffs,
                    "inconsistent final FRI fold"
                );
            }
            Direction::Decode {
                ref mut polynomial, ..
            } => {
                **polynomial = Some(Box::new(*coeffs));
            }
        }
    }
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
    let cap = fri
        .commit_phase_merkle_caps
        .get_mut(level)
        .context("missing FRI tail cap")?;
    if height == 0 && matches!(direction, Direction::Decode { .. }) {
        cap.clone_from(&tree.cap);
    } else {
        ensure!(*cap == tree.cap, "reconstructed FRI tail cap mismatch");
    }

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
            let recovered = interpolate(&samples)?;
            assert_eq!(recovered.coeffs, interpolant(&samples).coeffs);
            for &(x, y) in &samples {
                assert_eq!(recovered.eval(x), y);
            }
        }
        let zeros = (0..MAX_POINTS)
            .map(|i| (E::from_canonical_usize(i), E::ZERO))
            .collect::<Vec<_>>();
        assert_eq!(interpolate(&zeros)?.coeffs, interpolant(&zeros).coeffs);
        assert_eq!(interpolate(&[(E::ZERO, E::ONE)])?.coeffs, [E::ONE]);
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
    fn final_projection_requires_exact_geometry_and_eight_distinct_leaves() {
        let params = crate::suite::config().fri_config.fri_params(15, true);
        let indices: Vec<_> = (0..8).map(|i| i << 12).collect();
        assert!(can_interpolate_final(&params, &indices));
        let mut repeated = indices[..7].to_vec();
        repeated.extend([0, 1, 255, 256, 4095]);
        assert!(!can_interpolate_final(&params, &repeated));
        repeated.push(7 << 12);
        assert!(can_interpolate_final(&params, &repeated));
        for bits in [vec![], vec![4], vec![4, 4, 3], vec![4, 3, 4]] {
            let mut other = params.clone();
            other.reduction_arity_bits = bits;
            if other.reduction_arity_bits.len() == 1 {
                other.degree_bits = 7;
            }
            assert!(!can_interpolate_final(&other, &indices));
        }
        let mut other = params.clone();
        other.config.cap_height = 1;
        assert!(!can_interpolate_final(&other, &indices));
        other = params;
        other.config.rate_bits -= 1;
        assert!(!can_interpolate_final(&other, &indices));
    }

    #[test]
    fn shifted_interpolation_precedes_and_matches_backend_fold() -> Result<()> {
        use plonky2::fri::verifier::compute_evaluation;
        let shift = F::coset_shift().exp_power_of_2(8);
        let root = F::primitive_root_of_unity(13);
        let point = |i| shift * root.exp_u64(reverse_bits(i, 13) as u64);
        for length in [0, 37, BOUND] {
            let coefficients: [E; BOUND] = core::array::from_fn(|i| {
                if i < length {
                    E::from_canonical_usize(i + 1) + E::POWER_OF_TWO_GENERATOR
                } else {
                    E::ZERO
                }
            });
            let polynomial = PolynomialCoeffs::new(coefficients.to_vec());
            let samples: Vec<_> = (0..BOUND)
                .map(|i| {
                    let x = point(i).into();
                    (x, polynomial.eval(x))
                })
                .collect();
            let mut recovered = interpolate(&samples)?;
            recovered.coeffs.resize(BOUND, E::ZERO);
            assert_eq!(recovered.coeffs, coefficients);
            for beta in [E::ZERO, E::POWER_OF_TWO_GENERATOR + E::TWO] {
                let folded = PolynomialCoeffs::new(fold(&coefficients, beta).to_vec());
                for (leaf, chunk) in samples.chunks_exact(BLOCK).enumerate() {
                    let slot = leaf + 1;
                    let x = point(leaf * BLOCK + slot);
                    let inputs: Vec<_> = chunk.iter().map(|&(_, y)| y).collect();
                    let y = compute_evaluation::<F, 2>(x, slot, 4, &inputs, beta);
                    assert_eq!(folded.eval(x.exp_power_of_2(4).into()), y);
                }
            }
        }
        Ok(())
    }
}
