//! Prover-only path sharing experiment for the 22-query, 64x wallet.
//!
//! The choice of nonce deliberately biases the honest query distribution.
//! This code is absent from ordinary builds. The search takes only the public
//! challenger before PoW. In particular it cannot inspect any opened values,
//! blinding material, witness rows or Merkle trees. Open only the winner.

use crate::{
    field::extension::Extendable,
    fri::{FriParams, verifier::fri_verify_proof_of_work},
    hash::hash_types::RichField,
    iop::challenger::Challenger,
    plonk::config::Hasher,
};
use plonky2_maybe_rayon::*;

const QUERIES: usize = 22;
const LOG_DOMAIN: usize = 21;
const FOLDED: usize = 12;
const CANDIDATES: u32 = 1 << 15;

// Distinct through the last fold. All eight top subtrees must occur, with
// at most five queries each. These are experiment filters, not verifier rules.
// For the sorted leaves in a binary tree of height h, the first path costs
// h hashes. If the next leaf shares p top bits with the previous one, it
// replaces one sibling with a subtree requiring h-p-1 hashes. The same p
// applies in all five transmitted trees, since we only drop low bits.
/// Exact transmitted sibling count for eligible indices, in any order.
pub fn sibling_count(mut indices: [usize; QUERIES]) -> Option<usize> {
    let mut regions = [0; 8];
    for &index in &indices {
        let count = regions.get_mut(index >> (LOG_DOMAIN - 3))?;
        *count += 1;
        if *count > 5 {
            return None;
        }
    }
    if regions.contains(&0) {
        return None;
    }
    indices.sort_unstable();
    let mut shared = 0;
    for &[a, b] in indices.array_windows::<2>() {
        let diff = a ^ b;
        if diff < 1 << FOLDED {
            return None;
        }
        shared += LOG_DOMAIN - 1 - diff.ilog2() as usize;
    }
    let count = |h: usize| h + (QUERIES - 1) * (h - 2) - shared;
    Some(3 * count(LOG_DOMAIN) + count(LOG_DOMAIN - 4) + count(LOG_DOMAIN - 8))
}

// A lexicographic minimum gives a deterministic result across worker counts.
// A failed search has no proof. No other nonce source is tried on exhaustion.
/// Return the least (number of hashes, nonce) within the fixed study budget.
pub fn search<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    before: &Challenger<F, H>,
    params: &FriParams,
    attempts: u32,
) -> Option<(usize, u32)> {
    let cfg = &params.config;
    if D != 2
        || params.degree_bits != 15
        || !params.leaf_hiding
        || cfg.rate_bits != 6
        || cfg.num_query_rounds != QUERIES
        || cfg.proof_of_work_bits != 1
        || cfg.cap_height != 0
        || params.reduction_arity_bits != [4, 4, 4]
        || attempts > CANDIDATES
    {
        return None;
    }
    (0..attempts)
        .into_par_iter()
        .filter_map(|nonce| {
            let mut transcript = before.clone();
            transcript.observe_element(F::from_canonical_u32(nonce));
            fri_verify_proof_of_work::<F, D>(transcript.get_challenge(), cfg).ok()?;
            let indices = core::array::from_fn(|_| {
                transcript.get_challenge().to_canonical_u64() as usize % (1 << LOG_DOMAIN)
            });
            Some((sibling_count(indices)?, nonce))
        })
        .min()
}

/// Advance the real challenger through the ordinary PoW check exactly once.
/// The original FRI prover draws and opens the queries in transcript order.
pub fn choose<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    challenger: &mut Challenger<F, H>,
    params: &FriParams,
) -> Option<F> {
    let (_, nonce) = search::<F, H, D>(challenger, params, CANDIDATES)?;
    let witness = F::from_canonical_u32(nonce);
    challenger.observe_element(witness);
    fri_verify_proof_of_work::<F, D>(challenger.get_challenge(), &params.config).ok()?;
    Some(witness)
}
