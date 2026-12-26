//! Rebuild one FRI commitment before drawing its fold challenge.
//! Keep the original compressed maps intact for ordered transcript replay
//! and subsequent verification by the native cyclic verifier.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::{extension::flatten, types::Field},
    fri::verifier::compute_evaluation,
    plonk::config::Hasher,
    util::reverse_bits,
};

use super::{Common, Compressed, E, F, roots};
use crate::suite::H;

struct Coset {
    x: F,
    slot: usize,
    evals: Vec<E>,
}

/// Full leaves retained until the caller absorbs the reconstructed cap.
pub(super) struct Step {
    bits: usize,
    leaves: BTreeMap<usize, Coset>,
}

impl Step {
    /// Fold each distinct leaf once using the challenge for this commitment.
    pub(super) fn reduce(self, beta: E) -> BTreeMap<usize, E> {
        self.leaves
            .into_iter()
            .map(|(leaf, row)| {
                let y = compute_evaluation::<F, 2>(row.x, row.slot, self.bits, &row.evals, beta);
                (leaf, y)
            })
            .collect()
    }
}

/// Restore the omitted slot selected by the first query for each coset.
/// A projected level has already rebuilt its cap from a full codeword.
pub(super) fn step(
    proof: &mut Compressed,
    common: &Common,
    level: usize,
    known: &BTreeMap<usize, E>,
    projected: bool,
) -> Result<Step> {
    let params = &common.fri_params;
    let fri = &mut proof.proof.opening_proof;
    let queries = &fri.query_round_proofs;
    let rows = queries.steps.get(level).context("missing FRI step")?;
    let cap = fri
        .commit_phase_merkle_caps
        .get_mut(level)
        .context("missing FRI cap")?;
    let arities = &params.reduction_arity_bits;
    let bits = *arities.get(level).context("missing FRI arity")?;
    let prior = arities[..level]
        .iter()
        .try_fold(0usize, |sum, &n| sum.checked_add(n))
        .context("FRI reduction overflow")?;
    let log_n = params
        .degree_bits
        .checked_add(params.config.rate_bits)
        .context("FRI domain overflow")?;
    let domain = log_n.checked_sub(prior).context("invalid FRI domain")?;
    let height = params.config.cap_height;
    let depth = domain
        .checked_sub(bits)
        .and_then(|n| n.checked_sub(height))
        .context("invalid FRI step depth")?;
    ensure!(
        bits > 0
            && log_n <= F::TWO_ADICITY
            && log_n < usize::BITS as usize
            && params.config == common.config.fri_config
            && cap.0.len() == 1 << height
            && !queries.indices.is_empty()
            && queries.indices.len() == params.config.num_query_rounds,
        "invalid FRI step geometry"
    );

    // Raising the original LDE point to 2^prior drops the low prior
    // bits of its bit-reversed index and raises the shift as well.
    let shift = F::coset_shift().exp_power_of_2(prior);
    let root = F::primitive_root_of_unity(domain);
    let arity = 1 << bits;
    let recover = !projected && height == 0;
    let mut leaves = BTreeMap::<usize, Coset>::new();
    let mut positions = BTreeSet::new();
    let mut nodes = BTreeMap::new();
    let mut paths = Vec::new();
    for &hint in &queries.indices {
        ensure!(hint < params.lde_size(), "FRI hint outside domain");
        let position = hint >> prior;
        if !positions.insert(position) {
            continue;
        }
        let &value = known
            .get(&position)
            .context("missing previous FRI evaluation")?;
        let leaf = position >> bits;
        let slot = position % arity;
        match leaves.entry(leaf) {
            Entry::Occupied(entry) => {
                // A different query landed on the same leaf. Its inferred
                // value must match the slot already transmitted for it.
                ensure!(
                    entry.get().evals[slot] == value,
                    "inconsistent FRI coset collision"
                );
            }
            Entry::Vacant(entry) => {
                let row = rows.get(&leaf).context("missing FRI coset")?;
                let path = &row.merkle_proof.siblings;
                ensure!(
                    row.evals.len() == arity - 1 && path.len() <= depth,
                    "wrong compressed FRI step shape"
                );
                let mut evals = Vec::with_capacity(arity);
                evals.extend_from_slice(&row.evals[..slot]);
                evals.push(value);
                evals.extend_from_slice(&row.evals[slot..]);
                if recover {
                    nodes.insert(leaf, [H::hash_leaf(&flatten::<F, 2>(&evals))]);
                    paths.push((leaf, [path.as_slice()]));
                }
                let x = shift * root.exp_u64(reverse_bits(position, domain) as u64);
                entry.insert(Coset { x, slot, evals });
            }
        }
    }
    ensure!(
        leaves.len() == rows.len() && positions.len() == known.len(),
        "unrequested FRI coset or evaluation"
    );
    if recover {
        let [root] = roots::ascend(depth, nodes, &mut paths)?;
        cap.0[0] = root;
    }
    Ok(Step { bits, leaves })
}

#[cfg(test)]
mod tests {
    use plonky2::{
        fri::FriReductionStrategy, gates::noop::NoopGate, hash::hash_types::HashOut,
        iop::witness::PartialWitness,
    };

    use super::*;
    use crate::{
        B,
        multiproof::{compress, initial},
        suite,
    };

    #[test]
    fn replay_matches_caps_and_checks_colliding_queries() -> Result<()> {
        let mut config = suite::config();
        config.fri_config.rate_bits = 3;
        config.fri_config.num_query_rounds = 44;
        config.fri_config.reduction_strategy = FriReductionStrategy::ConstantArityBits(2, 1);
        let mut builder = B::new(config);
        for _ in 0..8 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<suite::Config>();
        let common = &circuit.common;
        let mut p = circuit.prove(PartialWitness::new())?;
        let challenges = p.get_challenges(
            p.get_public_inputs_hash(),
            &circuit.verifier_only.circuit_digest,
            common,
        )?;
        let fri = challenges.fri_challenges;
        let indices = &fri.fri_query_indices;
        let mut proof = compress(&p, indices, common, true)?;
        let mut known = initial::combined(&proof, common, challenges.plonk_zeta, fri.fri_alpha)?;
        for (level, beta) in fri.fri_betas.into_iter().enumerate() {
            let expected = &p.proof.opening_proof.commit_phase_merkle_caps[level];
            proof.proof.opening_proof.commit_phase_merkle_caps[level].0[0] = HashOut::ZERO;
            let folded = step(&mut proof, common, level, &known, false)?;
            assert_eq!(
                &proof.proof.opening_proof.commit_phase_merkle_caps[level],
                expected
            );
            known = folded.reduce(beta);
        }

        // Force two different positions into one genuine coset. The larger
        // slot is first, so sorting the positions before insertion would
        // change the root. Duplicate hints must consume no extra siblings.
        let rounds = &mut p.proof.opening_proof.query_round_proofs;
        let first = rounds[0].clone();
        let row = &first.steps[0].evals;
        let i = indices[0] & !(row.len() - 1);
        let j = i + row.len() - 1;
        let mut known = BTreeMap::from([(i, row[0]), (j, row[row.len() - 1])]);
        rounds.fill(first);
        let mut hints = vec![j; indices.len()];
        hints[1] = i;
        let mut proof = compress(&p, &hints, common, true)?;
        let cap = proof.proof.opening_proof.commit_phase_merkle_caps[0].clone();
        proof.proof.opening_proof.commit_phase_merkle_caps[0].0[0] = HashOut::ZERO;
        step(&mut proof, common, 0, &known, false)?;
        assert_eq!(proof.proof.opening_proof.commit_phase_merkle_caps[0], cap);
        *known.get_mut(&i).unwrap() += E::ONE;
        assert!(step(&mut proof, common, 0, &known, false).is_err());
        known.remove(&i);
        assert!(step(&mut proof, common, 0, &known, false).is_err());
        Ok(())
    }
}
