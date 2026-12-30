//! Restore the first FRI oracle from the exact local circuit.
//!
//! Constants and permutation sigmas are public and never salted. The prover
//! already holds these columns. A standalone verifier rebuilds them once
//! or installs a separately pinned public cache from an approved build.
//! Every restored row and path still goes through ordinary cyclic verification.

use std::sync::Arc;

use anyhow::{Result, ensure};
use plonky2::{
    field::types::Field,
    fri::oracle::PolynomialBatch,
    hash::{hash_types::HashOut, merkle_proofs::MerkleProof},
    plonk::config::Hasher,
    util::reverse_bits,
};
use rayon::prelude::*;

use super::{Config, Data, F, Proof, Verifier, build_step};
use crate::suite::H;

mod cache;

type Oracle = PolynomialBatch<F, Config, 2>;
type Opening = (Vec<F>, MerkleProof<F, H>);

pub(super) enum Source {
    // Share the existing prover allocation without duplicating the Merkle tree.
    Shared(Arc<Data>),
    // Discard the builder, generators, dense leaves and all unrelated tables.
    Public(Box<Oracle>),
}

impl Source {
    fn oracle(&self) -> &Oracle {
        match self {
            Self::Shared(data) => &data.prover_only.constants_sigmas_commitment,
            Self::Public(oracle) => oracle,
        }
    }
}

// The V1 cache and striped prover combine four leaves whenever each cap
// subtree can still retain a pair of nodes and each column has four lanes.
// Only the approved circuit determines this value.
fn cache_leaves(degree: usize, size: usize, cap_len: usize) -> usize {
    if degree >= 4 && size / cap_len >= 8 {
        size / 4
    } else {
        size
    }
}

fn check_shape(
    oracle: &Oracle,
    width: usize,
    degree: usize,
    size: usize,
    cap: &[HashOut<F>],
) -> Result<()> {
    ensure!(
        !oracle.blinding
            && width != 0
            && cap.len().is_power_of_two()
            && degree.is_power_of_two()
            && size.is_power_of_two()
            && degree <= size
            && size.ilog2() as usize <= F::TWO_ADICITY
            && cap.len() <= size
            && oracle.merkle_tree.cap.0 == cap
            && oracle.polynomials.len() == width
            && oracle.polynomials.iter().all(|poly| poly.len() == degree)
            && oracle.degree_log == degree.ilog2() as usize
            && oracle.degree_log.checked_add(oracle.rate_bits) == Some(size.ilog2() as usize),
        "unexpected public oracle"
    );
    // A shared dense prover keeps every node. The installed file has just
    // one permitted geometry, enforced separately by cache::Layout.
    let retained = cache_leaves(degree, size, cap.len());
    let count = oracle.merkle_tree.digests.len();
    ensure!(
        count == 2 * (size - cap.len()) || count == 2 * (retained - cap.len()),
        "unexpected public tree length"
    );
    Ok(())
}

// Run four independent Horner chains in x^4.
// Goldilocks multiply_accumulate reduces the product and addend together.
// This works on scalar targets too and uses no point-dependent power table.
#[inline]
fn residues(coefficients: &[F], x4: F) -> [F; 4] {
    let (groups, tail) = coefficients.as_chunks::<4>();
    let mut lanes = [F::ZERO; 4];
    lanes[..tail.len()].copy_from_slice(tail);
    for group in groups.iter().rev() {
        for (lane, &c) in lanes.iter_mut().zip(group) {
            *lane = c.multiply_accumulate(*lane, x4);
        }
    }
    lanes
}

#[inline]
fn evaluate(coefficients: &[F], x: F) -> F {
    let x2 = x * x;
    residues(coefficients, x2 * x2)
        .into_iter()
        .rev()
        .fold(F::ZERO, |acc, c| c.multiply_accumulate(acc, x))
}

// In bit-reversed leaf order the four abscissas are x, -x, i*x and -i*x.
// Their fourth powers coincide, so one pass over each column supplies the
// requested row, its sibling, and both leaves of the adjacent pair.
fn open_quartet(oracle: &Oracle, x: F, slot: usize, siblings: &mut Vec<HashOut<F>>) -> Vec<F> {
    let mut rows: [Vec<F>; 4] =
        std::array::from_fn(|_| Vec::with_capacity(oracle.polynomials.len()));
    let ix = F::primitive_root_of_unity(2) * x;
    let x2 = x * x;
    let x4 = x2 * x2;
    for p in &oracle.polynomials {
        let [a, b, c, d] = residues(&p.coeffs, x4);
        let even = c * x2;
        let odd = d * x2;
        let u = x * (b + odd);
        let v = ix * (b - odd);
        rows[0].push(a + even + u);
        rows[1].push(a + even - u);
        rows[2].push(a - even + v);
        rows[3].push(a - even - v);
    }
    siblings.push(H::hash_leaf(&rows[slot ^ 1]));
    let other = (slot & 2) ^ 2;
    siblings.push(H::two_to_one(
        H::hash_leaf(&rows[other]),
        H::hash_leaf(&rows[other + 1]),
    ));
    std::mem::take(&mut rows[slot])
}

// Each cap subtree is stored in order. At depth d above the leaves, a pair
// lies between its child subtrees, each containing 2 * (2^d - 1) digests.
// Use the backend's bit-reversed leaf index for the path, natural index for x.
fn opening(oracle: &Oracle, index: usize, size: usize) -> Result<Opening> {
    ensure!(index < size, "public query outside domain");
    // check_shape has validated this local buffer against the pinned circuit.
    let tree = &oracle.merkle_tree;
    let leaves = tree.digests.len() / 2 + tree.cap.len();
    let mut siblings = Vec::with_capacity((size / tree.cap.len()).ilog2() as usize);
    let bits = size.ilog2() as usize;
    let first = if leaves == size { index } else { index & !3 };
    let x = F::coset_shift()
        * F::primitive_root_of_unity(bits).exp_u64(reverse_bits(first, bits) as u64);
    let (row, index) = if leaves == size {
        let row = oracle
            .polynomials
            .iter()
            .map(|p| evaluate(&p.coeffs, x))
            .collect();
        (row, index)
    } else {
        (open_quartet(oracle, x, index & 3, &mut siblings), index / 4)
    };
    let span = leaves / tree.cap.len();
    let start = index / span * (2 * (span - 1));
    let leaf = index % span;
    for d in 0..span.ilog2() {
        let offset = (leaf >> (d + 1)) << (d + 2);
        let pair = start + offset + 2 * ((1 << d) - 1);
        let other = 1 - ((leaf >> d) & 1);
        siblings.push(tree.digests[pair + other]);
    }
    Ok((row, MerkleProof { siblings }))
}

impl Verifier {
    pub(super) fn public_oracle(&self) -> Result<&Oracle> {
        let fixed = self.fixed.get_or_init(|| {
            let (builder, _) = build_step(&self.data.common, Some(&self.base_key));
            let data = builder.build::<Config>();
            if data.common != self.data.common || data.verifier_only != self.data.verifier_only {
                return Err("public columns differ from approved circuit");
            }
            let mut oracle = data.prover_only.constants_sigmas_commitment;
            oracle.merkle_tree.leaves = Vec::new();
            Ok(Source::Public(Box::new(oracle)))
        });
        let oracle = fixed.as_ref().map_err(|e| anyhow::anyhow!(*e))?.oracle();
        let common = &self.data.common;
        check_shape(
            oracle,
            common.num_constants + common.config.num_routed_wires,
            common.degree(),
            common.fri_params.lde_size(),
            &self.data.verifier_only.constants_sigmas_cap.0,
        )?;
        Ok(oracle)
    }

    /// Prepare public columns ahead of the first verification. The cache is
    /// local to this approved context. Engines share their existing commitment.
    pub fn prepare_public_columns(&self) -> Result<()> {
        self.public_oracle().map(|_| ())
    }

    pub(super) fn restore_fixed(&self, proof: &mut Proof, indices: &[usize]) -> Result<()> {
        let common = &self.data.common;
        let rounds = &mut proof.proof.opening_proof.query_round_proofs;
        ensure!(
            rounds.len() == indices.len()
                && rounds.len() == common.config.fri_config.num_query_rounds,
            "wrong fixed opening count"
        );
        let oracle = self.public_oracle()?;
        let size = common.fri_params.lde_size();
        rounds
            .par_iter_mut()
            .zip(indices)
            .try_for_each(|(round, &index)| {
                let slot = round
                    .initial_trees_proof
                    .evals_proofs
                    .first_mut()
                    .ok_or_else(|| anyhow::anyhow!("missing constant oracle"))?;
                *slot = opening(oracle, index, size)?;
                Ok(())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{field::polynomial::PolynomialCoeffs, hash::merkle_tree::MerkleTree};

    #[test]
    fn fused_residues_match_scalar_horner_including_partial_groups() {
        for length in 0..=19 {
            let p = PolynomialCoeffs::new(
                (0..length)
                    .map(|i| F::from_canonical_usize(i + 9) * F::NEG_ONE)
                    .collect(),
            );
            for x in [
                F::ZERO,
                F::ONE,
                F::NEG_ONE,
                F::coset_shift(),
                F::primitive_root_of_unity(19),
            ] {
                assert_eq!(evaluate(&p.coeffs, x), p.eval(x));
            }
        }
    }

    #[test]
    fn sampled_rows_and_paths_match_the_dense_tree_at_every_leaf() -> Result<()> {
        for cap_bits in [0, 2, 5, 6] {
            let mut oracle = Oracle::default();
            oracle.polynomials.extend((1..=3).map(|k| {
                PolynomialCoeffs::new(
                    (0..16)
                        .map(|i| F::from_canonical_usize(k * 17 + i))
                        .collect(),
                )
            }));
            oracle.degree_log = 4;
            oracle.rate_bits = 2;
            let columns: Vec<_> = oracle
                .polynomials
                .iter()
                .map(|p| p.clone().lde(2).coset_fft(F::coset_shift()).values)
                .collect();
            let leaves = (0..64)
                .map(|i| columns.iter().map(|c| c[reverse_bits(i, 6)]).collect())
                .collect();
            oracle.merkle_tree = MerkleTree::new(leaves, cap_bits);
            let cap = oracle.merkle_tree.cap.0.clone();
            check_shape(&oracle, 3, 16, 64, &cap)?;
            for i in 0..64 {
                let (row, path) = opening(&oracle, i, 64)?;
                assert_eq!(row, oracle.merkle_tree.get(i));
                assert_eq!(path.siblings, oracle.merkle_tree.prove(i).siblings);
            }
            assert!(opening(&oracle, 64, 64).is_err());
            let mut other = cap.clone();
            other[0].elements[0] += F::ONE;
            assert!(check_shape(&oracle, 3, 16, 64, &other).is_err());
            oracle.blinding = true;
            assert!(check_shape(&oracle, 3, 16, 64, &cap).is_err());
            oracle.blinding = false;
            assert!(check_shape(&oracle, 4, 16, 64, &cap).is_err());
            if cap_bits < 6 {
                oracle.merkle_tree.digests.pop();
                assert!(check_shape(&oracle, 3, 16, 64, &cap).is_err());
            }
        }
        Ok(())
    }
}
