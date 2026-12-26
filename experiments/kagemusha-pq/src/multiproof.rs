//! Lossless query projection for the pinned FRI backend.
//!
//! Compress in Fiat-Shamir order so the first query for each coset determines
//! which evaluation is inferred. Only then visit the resulting maps in ascending
//! key order. The signed prefix carries the ordered positions. Tree zero (constants and sigmas)
//! is supplied entirely by local setup, including its authentication paths.
//! Late folds already opened at enough distinct points are interpolated from
//! prior fold outputs and a canonical subset of the same openings. No extra
//! witness evaluations are disclosed.
//! The caller authenticates the expanded proof with the original cyclic verifier.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::{
        extension::Extendable,
        types::{Field, Field64, PrimeField64},
    },
    fri::{oracle::SALT_SIZE, verifier::fri_verify_proof_of_work},
    hash::hash_types::HashOut,
    plonk::{circuit_data::CommonCircuitData, proof::CompressedProofWithPublicInputs},
};

use crate::{F, recursive::Proof, suite::Config};

mod initial;
mod leaf;
mod replay;
mod roots;
mod tail;

pub(crate) use tail::rebuild_final;

type Compressed = CompressedProofWithPublicInputs<F, Config, 2>;
type Common = CommonCircuitData<F, 2>;
type E = <F as Extendable<2>>::Extension;

enum Direction<'a> {
    Encode(&'a Proof, &'a [E]),
    Decode {
        known: &'a BTreeMap<usize, E>,
        polynomial: &'a mut Option<Box<[E; 128]>>,
    },
}

/// The backend expects complete, consistently sized rows and paths. Validate
/// even the placeholders that will be overwritten by the decoder.
fn compress(p: &Proof, indices: &[usize], common: &Common, encoding: bool) -> Result<Compressed> {
    common.check_valid().map_err(anyhow::Error::msg)?;
    let rounds = &p.proof.opening_proof.query_round_proofs;
    let params = &common.fri_params;
    let arities = &params.reduction_arity_bits;
    let c = &common.config;
    ensure!(
        !indices.is_empty()
            && indices.len() == params.config.num_query_rounds
            && rounds.len() == indices.len()
            && p.proof.opening_proof.commit_phase_merkle_caps.len() == arities.len(),
        "wrong FRI query count"
    );
    ensure!(
        params.config == c.fri_config
            && params.degree_bits == common.public_initial_degree_bits()
            && params.lde_bits() < usize::BITS as usize - 1
            && indices.iter().all(|&i| i < params.lde_size()),
        "wrong FRI domain or query index"
    );
    let salt = if params.leaf_hiding { SALT_SIZE } else { 0 };
    let widths = [
        common.num_constants + c.num_routed_wires,
        c.num_wires + salt,
        c.num_challenges * (1 + common.num_partial_products + common.num_lookup_polys) + salt,
        c.num_challenges * common.quotient_degree_factor + salt,
    ];
    let mut depth = params
        .lde_bits()
        .checked_sub(params.config.cap_height)
        .context("invalid FRI cap height")?;
    let mut initial_rows = BTreeMap::new();
    for (&index, round) in indices.iter().zip(rounds) {
        let initial = &round.initial_trees_proof.evals_proofs;
        ensure!(
            initial.len() == widths.len() && round.steps.len() == arities.len(),
            "wrong FRI tree count"
        );
        for ((row, path), width) in initial.iter().zip(widths) {
            ensure!(
                row.len() == width && path.siblings.len() == depth,
                "wrong initial FRI opening shape"
            );
        }
        // Only the local fixed row is meaningful in the decoder's template.
        let supplied = if encoding {
            initial.as_slice()
        } else {
            &initial[..1]
        };
        if let Some(prior) = initial_rows.insert(index, supplied) {
            ensure!(prior == supplied, "inconsistent repeated FRI opening");
        }
    }
    let mut folded = indices.to_vec();
    for (level, &bits) in arities.iter().enumerate() {
        depth = depth
            .checked_sub(bits)
            .context("invalid FRI reduction depth")?;
        let arity = 1usize
            .checked_shl(bits.try_into()?)
            .context("invalid FRI arity")?;
        let mut cosets = BTreeMap::new();
        for (index, round) in folded.iter_mut().zip(rounds) {
            *index >>= bits;
            let step = &round.steps[level];
            ensure!(
                step.evals.len() == arity && step.merkle_proof.siblings.len() == depth,
                "wrong FRI step shape"
            );
            if encoding && let Some(prior) = cosets.insert(*index, step) {
                ensure!(prior == step, "inconsistent repeated FRI coset");
            }
        }
    }
    Ok(Compressed {
        public_inputs: p.public_inputs.clone(),
        proof: p.proof.clone().compress(indices, params),
    })
}

// At a given position the three private oracles are always opened together.
// A one-bit predicate covers *all* opened rows. The dense stock prover uses
// independent salts. It shares this codec and never guesses missing values.
fn paired_salts(proof: &Compressed, common: &Common) -> Result<bool> {
    if !common.fri_params.leaf_hiding {
        return Ok(false);
    }
    for (&index, opening) in &proof
        .proof
        .opening_proof
        .query_round_proofs
        .initial_trees_proofs
    {
        let rows = &opening.evals_proofs;
        let seed = *rows[1]
            .0
            .last_chunk::<SALT_SIZE>()
            .context("missing wire salt")?;
        for phase in [2u8, 3] {
            let salt = rows[usize::from(phase)]
                .0
                .last_chunk::<SALT_SIZE>()
                .context("missing private salt")?;
            if leaf::derive(seed, index, phase).as_ref() != Some(salt) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

// Only called on a shape checked by compress(). Process the wire opening
// first so the derived words never depend on decoder placeholders.
fn visit_initial(
    proof: &mut Compressed,
    paired: bool,
    mut words: impl FnMut(&mut [F]) -> Result<()>,
) -> Result<()> {
    let queries = &mut proof.proof.opening_proof.query_round_proofs;
    let mut initial: Vec<_> = queries.initial_trees_proofs.iter_mut().collect();
    initial.sort_unstable_by_key(|item| *item.0);
    for (&index, opening) in initial {
        let mut seed = None;
        for (phase, (row, path)) in opening.evals_proofs.iter_mut().enumerate().skip(1) {
            if paired && phase > 1 {
                let (values, salt) = row
                    .split_last_chunk_mut::<SALT_SIZE>()
                    .context("short private row")?;
                words(values)?;
                *salt = leaf::derive(
                    seed.context("missing opening seed")?,
                    index,
                    phase.try_into()?,
                )
                .context("invalid leaf salt expansion")?;
            } else {
                words(row)?;
                if paired {
                    seed = row.last_chunk::<SALT_SIZE>().copied();
                }
            }
            for sibling in &mut path.siblings {
                words(&mut sibling.elements)?;
            }
        }
    }
    Ok(())
}

// For sparse commitments the first query into a leaf determines the
// omitted slot. The remaining values and siblings use ascending leaf order.
fn visit_sparse(
    proof: &mut Compressed,
    level_index: usize,
    words: &mut impl FnMut(&mut [F]) -> Result<()>,
) -> Result<()> {
    let level = &mut proof.proof.opening_proof.query_round_proofs.steps[level_index];
    let mut cosets: Vec<_> = level.iter_mut().collect();
    cosets.sort_unstable_by_key(|item| *item.0);
    for (_, step) in cosets {
        for eval in &mut step.evals {
            words(&mut eval.0)?;
        }
        for sibling in &mut step.merkle_proof.siblings {
            words(&mut sibling.elements)?;
        }
    }
    Ok(())
}

/// Pack the query section of a locally produced and verified proof.
pub(crate) fn encode(
    p: &Proof,
    indices: &[usize],
    common: &Common,
    betas: &[E],
) -> Result<(bool, Vec<u8>)> {
    let mut compressed = compress(p, indices, common, true)?;
    let mut bytes = Vec::new();
    let paired = paired_salts(&compressed, common)?;
    let mut write = |words: &mut [F]| {
        for word in words {
            bytes.extend_from_slice(&word.to_canonical_u64().to_le_bytes());
        }
        Ok(())
    };
    visit_initial(&mut compressed, paired, &mut write)?;
    for level in 0..common.fri_params.reduction_arity_bits.len() {
        if !tail::project(
            &mut compressed,
            common,
            level,
            Direction::Encode(p, betas),
            &mut write,
        )? {
            visit_sparse(&mut compressed, level, &mut write)?;
        }
    }
    Ok((paired, bytes))
}

fn read_words(input: &mut &[u8], words: &mut [F]) -> Result<()> {
    for word in words {
        let (encoded, tail) = input
            .split_first_chunk::<8>()
            .context("truncated FRI multiproof")?;
        let value = u64::from_le_bytes(*encoded);
        ensure!(value < F::ORDER, "noncanonical FRI word");
        *word = F::from_canonical_u64(value);
        *input = tail;
    }
    Ok(())
}

/// Restore initial roots before computing zeta. Never use query hints as
/// verification challenges. The caller recomputes the public openings, then
/// reconstructs fold commitments and checks every hint before decompression.
pub(crate) fn restore_roots(
    p: &mut Proof,
    indices: &[usize],
    common: &Common,
    paired: bool,
    input: &mut &[u8],
) -> Result<Compressed> {
    ensure!(
        common.fri_params.leaf_hiding,
        "expected hidden private leaves"
    );
    let mut compressed = compress(p, indices, common, false)?;
    visit_initial(&mut compressed, paired, |words| read_words(input, words))?;
    ensure!(
        paired_salts(&compressed, common)? == paired,
        "noncanonical private salts"
    );
    let [wires, products, quotients] = roots::recover(&compressed, common)?;
    p.proof.wires_cap.0 = vec![wires];
    p.proof.plonk_zs_partial_products_cap.0 = vec![products];
    p.proof.quotient_polys_cap.0 = vec![quotients];
    Ok(compressed)
}

/// Replay the transcript one commitment at a time. The template contains
/// dummy values for every omitted cap. Only use challenges whose entire
/// prefix is already known. The hints direct bounded reconstruction and
/// must agree with the final transcript before backend decompression.
pub(crate) fn finish(
    p: &mut Proof,
    mut compressed: Compressed,
    common: &Common,
    circuit_digest: HashOut<F>,
    mut input: &[u8],
) -> Result<()> {
    compressed.proof.wires_cap.clone_from(&p.proof.wires_cap);
    compressed
        .proof
        .plonk_zs_partial_products_cap
        .clone_from(&p.proof.plonk_zs_partial_products_cap);
    compressed
        .proof
        .quotient_polys_cap
        .clone_from(&p.proof.quotient_polys_cap);
    compressed.proof.openings.clone_from(&p.proof.openings);
    let public_hash = p.get_public_inputs_hash();
    let challenges = p.get_challenges(public_hash, &circuit_digest, common)?;
    let mut known = initial::combined(
        &compressed,
        common,
        challenges.plonk_zeta,
        challenges.fri_challenges.fri_alpha,
    )?;
    let mut read = |words: &mut [F]| read_words(&mut input, words);
    let levels = common.fri_params.reduction_arity_bits.len();
    for level in 0..levels {
        let mut polynomial = None;
        let projected = tail::project(
            &mut compressed,
            common,
            level,
            Direction::Decode {
                known: &known,
                polynomial: &mut polynomial,
            },
            &mut read,
        )?;
        if !projected {
            visit_sparse(&mut compressed, level, &mut read)?;
        }
        let step = replay::step(&mut compressed, common, level, &known, projected)?;
        p.proof.opening_proof.commit_phase_merkle_caps[level]
            .clone_from(&compressed.proof.opening_proof.commit_phase_merkle_caps[level]);
        let beta = p
            .get_challenges(public_hash, &circuit_digest, common)?
            .fri_challenges
            .fri_betas[level];
        if let Some(coeffs) = polynomial {
            ensure!(level + 1 == levels, "unexpected final FRI polynomial");
            let final_coeffs = tail::fold(&coeffs, beta);
            let fri = &mut compressed.proof.opening_proof;
            ensure!(
                fri.final_poly.coeffs.len() == final_coeffs.len(),
                "invalid final FRI length"
            );
            fri.final_poly.coeffs.copy_from_slice(&final_coeffs);
            p.proof.opening_proof.final_poly.clone_from(&fri.final_poly);
        }
        if level + 1 < levels {
            known = step.reduce(beta);
        }
    }
    ensure!(input.is_empty(), "trailing FRI multiproof bytes");
    let fri = p
        .get_challenges(public_hash, &circuit_digest, common)?
        .fri_challenges;
    fri_verify_proof_of_work::<F, 2>(fri.fri_pow_response, &common.config.fri_config)?;
    // Upstream indexes the maps directly with its replayed positions.
    ensure!(
        compressed.proof.opening_proof.query_round_proofs.indices == fri.fri_query_indices,
        "FRI queries do not match transcript"
    );
    *p = compressed.decompress(&circuit_digest, common)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use plonky2::{
        fri::FriReductionStrategy, gates::noop::NoopGate, iop::witness::PartialWitness,
        plonk::circuit_data::CircuitConfig,
    };

    use super::*;
    use crate::{B, suite};

    // Generic fold tests also cover public, nonzero-cap and small domains.
    fn encode(p: &Proof, indices: &[usize], common: &Common, betas: &[E]) -> Result<Vec<u8>> {
        Ok(super::encode(p, indices, common, betas)?.1)
    }

    fn decode(
        p: &mut Proof,
        indices: &[usize],
        common: &Common,
        digest: HashOut<F>,
        mut bytes: &[u8],
    ) -> Result<()> {
        let mut compressed = compress(p, indices, common, false)?;
        ensure!(!common.fri_params.leaf_hiding, "public test circuit only");
        visit_initial(&mut compressed, false, |words| {
            read_words(&mut bytes, words)
        })?;
        finish(p, compressed, common, digest, bytes)
    }

    // Count the unknown siblings directly in a sparse tree, independently
    // of the backend's assignment of those siblings to particular queries.
    fn sibling_count(leaves: &BTreeSet<usize>, depth: usize) -> usize {
        let mut layer = leaves.clone();
        let mut count = 0;
        for _ in 0..depth {
            count += layer.iter().filter(|&&i| !layer.contains(&(i ^ 1))).count();
            layer = layer.into_iter().map(|i| i >> 1).collect();
        }
        count
    }

    fn projected_bytes(p: &Proof, indices: &[usize], common: &Common) -> usize {
        let first = &p.proof.opening_proof.query_round_proofs[0];
        let params = &common.fri_params;
        let mut depth = params.lde_bits() - params.config.cap_height;
        let mut leaves: BTreeSet<_> = indices.iter().copied().collect();
        let mut words = 0;
        for (row, _) in &first.initial_trees_proof.evals_proofs[1..] {
            words += row.len() * leaves.len() + 4 * sibling_count(&leaves, depth);
        }
        for (level, &bits) in params.reduction_arity_bits.iter().enumerate() {
            let domain = 1usize << (depth + params.config.cap_height);
            let degree = domain >> params.config.rate_bits;
            let inferred = if level == 0 { 0 } else { leaves.len() };
            depth -= bits;
            leaves = leaves.into_iter().map(|i| i >> bits).collect();
            let transmitted = ((1 << bits) - 1) * leaves.len();
            let final_commitment =
                level + 1 == params.reduction_arity_bits.len() && rebuild_final(common, indices);
            if final_commitment || (degree <= 256 && domain <= 8192 && transmitted > degree) {
                words += 2 * degree.saturating_sub(inferred);
            } else {
                words += 2 * transmitted + 4 * sibling_count(&leaves, depth);
            }
        }
        words * 8
    }

    fn exercise(config: CircuitConfig, force_repeated: bool) -> Result<()> {
        let mut builder = B::new(config);
        for _ in 0..8 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<Config>();
        let common = &circuit.common;
        let digest = circuit.verifier_only.circuit_digest;
        let original = circuit.prove(PartialWitness::new())?;
        let challenges = original
            .get_challenges(original.get_public_inputs_hash(), &digest, common)?
            .fri_challenges;
        let indices = challenges.fri_query_indices;
        let betas = challenges.fri_betas;
        let (paired, bytes) = super::encode(&original, &indices, common, &betas)?;
        let decode = |p: &mut Proof,
                      indices: &[usize],
                      common: &Common,
                      digest: HashOut<F>,
                      mut input: &[u8]| {
            let compressed = if common.fri_params.leaf_hiding {
                restore_roots(p, indices, common, paired, &mut input)?
            } else {
                let mut map = compress(p, indices, common, false)?;
                visit_initial(&mut map, false, |words| read_words(&mut input, words))?;
                map
            };
            finish(p, compressed, common, digest, input)
        };
        assert_eq!(bytes, encode(&original, &indices, common, &betas)?);
        let savings = if paired {
            64 * indices.iter().collect::<BTreeSet<_>>().len()
        } else {
            0
        };
        assert_eq!(
            bytes.len() + savings,
            projected_bytes(&original, &indices, common)
        );

        let mut template = original.clone();
        for round in &mut template.proof.opening_proof.query_round_proofs {
            for (row, path) in &mut round.initial_trees_proof.evals_proofs[1..] {
                row.fill(F::ZERO);
                path.siblings.fill(HashOut::ZERO);
            }
            for step in &mut round.steps {
                step.evals.fill(Default::default());
                step.merkle_proof.siblings.fill(HashOut::ZERO);
            }
        }
        if common.fri_params.config.cap_height == 0 {
            for cap in &mut template.proof.opening_proof.commit_phase_merkle_caps {
                cap.0.fill(HashOut::ZERO);
            }
        }
        let mut restored = template.clone();
        decode(&mut restored, &indices, common, digest, &bytes)?;
        assert_eq!(restored.to_bytes(), original.to_bytes());
        circuit.verify(restored)?;

        if force_repeated {
            let params = &common.fri_params;
            assert!(indices.len() > params.lde_size());
            assert_eq!(
                params.lde_bits() - params.total_arities(),
                params.config.cap_height
            );
            let mut seen = BTreeSet::new();
            let repeat = indices.iter().position(|&i| !seen.insert(i)).unwrap();
            let mut inconsistent = original.clone();
            let round = &mut inconsistent.proof.opening_proof.query_round_proofs[repeat];
            round.initial_trees_proof.evals_proofs[1].0[0] += F::ONE;
            assert!(encode(&inconsistent, &indices, common, &betas).is_err());
            let mut inconsistent = original.clone();
            let round = &mut inconsistent.proof.opening_proof.query_round_proofs[repeat];
            round.steps[0].evals[0].0[0] += F::ONE;
            assert!(encode(&inconsistent, &indices, common, &betas).is_err());

            // Each mixed-arity tree is projected in this fixture. Altering
            // even one cap or one canonical sample must fail before opening
            // the recovered tree. Check an inferred slot too, changing every
            // copy of its coset so the duplicate check alone cannot catch it.
            let mut offset = 0;
            for (level, &bits) in params.reduction_arity_bits.iter().enumerate() {
                let arity = 1 << bits;
                let leaves: BTreeSet<_> = indices.iter().map(|&i| i >> (offset + bits)).collect();
                assert!(leaves.len() * (arity - 1) > (1 << (params.degree_bits - offset)));
                let mut altered = original.clone();
                altered.proof.opening_proof.commit_phase_merkle_caps[level].0[0].elements[0] +=
                    F::ONE;
                assert!(encode(&altered, &indices, common, &betas).is_err());
                let mut altered = original.clone();
                let first = indices[0] >> offset;
                for (round, &index) in altered
                    .proof
                    .opening_proof
                    .query_round_proofs
                    .iter_mut()
                    .zip(&indices)
                {
                    if index >> (offset + bits) == first >> bits {
                        round.steps[level].evals[first % arity].0[0] += F::ONE;
                    }
                }
                assert!(encode(&altered, &indices, common, &betas).is_err());
                offset += bits;
            }
            let mut damaged = bytes.clone();
            let word = damaged.last_chunk_mut::<8>().unwrap();
            *word = ((u64::from_le_bytes(*word) + 1) % F::ORDER).to_le_bytes();
            let error =
                decode(&mut template.clone(), &indices, common, digest, &damaged).unwrap_err();
            assert_eq!(error.to_string(), "reconstructed FRI tail cap mismatch");
        } else {
            assert!(common.fri_params.leaf_hiding);
            let oracles = &original.proof.opening_proof.query_round_proofs[0]
                .initial_trees_proof
                .evals_proofs;
            assert_eq!(oracles[1].0.len(), common.config.num_wires + SALT_SIZE);
            assert!(!oracles[1].0.len().is_power_of_two());
        }

        let reject = |bad: &[u8]| {
            assert!(decode(&mut template.clone(), &indices, common, digest, bad).is_err());
        };
        for end in [0, 7, bytes.len() / 2, bytes.len() - 8, bytes.len() - 1] {
            reject(&bytes[..end]);
        }
        for offset in [0, (bytes.len() / 16) * 8, bytes.len() - 8] {
            let mut bad = bytes.clone();
            bad[offset..offset + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            reject(&bad);
        }
        let mut extra = bytes.clone();
        extra.push(0);
        reject(&extra);

        let mut invalid = template.clone();
        invalid.proof.opening_proof.query_round_proofs[0].steps[0]
            .evals
            .pop();
        assert!(decode(&mut invalid, &indices, common, digest, &bytes).is_err());
        let mut invalid = template.clone();
        invalid.proof.opening_proof.commit_phase_merkle_caps.pop();
        assert!(decode(&mut invalid, &indices, common, digest, &bytes).is_err());
        let mut invalid = template.clone();
        invalid.proof.opening_proof.query_round_proofs[0]
            .initial_trees_proof
            .evals_proofs[0]
            .1
            .siblings
            .pop();
        assert!(decode(&mut invalid, &indices, common, digest, &bytes).is_err());
        let mut wrong = indices.clone();
        wrong[0] = common.fri_params.lde_size();
        assert!(encode(&original, &wrong, common, &betas).is_err());
        assert!(encode(&original, &indices[1..], common, &betas).is_err());
        assert!(decode(&mut template.clone(), &wrong, common, digest, &bytes).is_err());
        assert!(decode(&mut template.clone(), &indices[1..], common, digest, &bytes).is_err());
        assert!(
            decode(
                &mut template.clone(),
                &indices,
                common,
                HashOut::ZERO,
                &bytes
            )
            .is_err()
        );

        // An altered initial row can now fail during reconstruction. If
        // it survives the projection, the backend must still reject it.
        let mut damaged = bytes;
        let original_word = u64::from_le_bytes(damaged[..8].try_into()?);
        damaged[..8].copy_from_slice(&((original_word + 1) % F::ORDER).to_le_bytes());
        if decode(&mut template, &indices, common, digest, &damaged).is_ok() {
            assert!(circuit.verify(template).is_err());
        }
        Ok(())
    }

    #[test]
    fn prior_fold_outputs_save_one_value_per_distinct_point_on_8192_domain() -> Result<()> {
        let mut config = suite::config();
        config.zero_knowledge = false;
        config.fri_config.rate_bits = 5;
        config.fri_config.cap_height = 1;
        config.fri_config.num_query_rounds = 26;
        config.fri_config.reduction_strategy = FriReductionStrategy::Fixed(vec![1, 4]);
        let mut builder = B::new(config);
        for _ in 0..300 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<Config>();
        let common = &circuit.common;
        let params = &common.fri_params;
        assert_eq!((params.degree_bits, params.lde_size()), (9, 16384));
        let digest = circuit.verifier_only.circuit_digest;
        let proof = circuit.prove(PartialWitness::new())?;
        let challenges = proof
            .get_challenges(proof.get_public_inputs_hash(), &digest, common)?
            .fri_challenges;
        let indices = challenges.fri_query_indices;
        let betas = challenges.fri_betas;
        let initial: BTreeSet<_> = indices.iter().copied().collect();
        let previous: BTreeSet<_> = initial.iter().map(|i| i >> 1).collect();
        let leaves: BTreeSet<_> = previous.iter().map(|i| i >> 4).collect();
        assert!(leaves.len() * 15 > 256);
        let bytes = encode(&proof, &indices, common, &betas)?;
        let depth = params.lde_bits() - params.config.cap_height;
        let rows = &proof.proof.opening_proof.query_round_proofs[0]
            .initial_trees_proof
            .evals_proofs;
        let start = rows[1..]
            .iter()
            .map(|(row, _)| 8 * row.len() * initial.len() + 32 * sibling_count(&initial, depth))
            .sum::<usize>();
        let prefix = start + 16 * previous.len() + 32 * sibling_count(&previous, depth - 1);
        assert_eq!(bytes.len() - prefix, 16 * (256 - previous.len()));

        // Leave no usable values in either step of the decoder's template.
        let mut blank = proof.clone();
        for round in &mut blank.proof.opening_proof.query_round_proofs {
            for step in &mut round.steps {
                step.evals.fill(E::ZERO);
                step.merkle_proof.siblings.fill(HashOut::ZERO);
            }
        }
        let mut restored = blank.clone();
        decode(&mut restored, &indices, common, digest, &bytes)?;
        assert_eq!(restored.to_bytes(), proof.to_bytes());
        circuit.verify(restored)?;
        // Changing either a previous input or an explicit sample must
        // change the interpolated commitment before cyclic verification.
        for offset in [start, prefix] {
            let mut bad = bytes.clone();
            let word = bad[offset..].first_chunk_mut::<8>().unwrap();
            *word = ((u64::from_le_bytes(*word) + 1) % F::ORDER).to_le_bytes();
            let error = decode(&mut blank.clone(), &indices, common, digest, &bad).unwrap_err();
            assert_eq!(error.to_string(), "reconstructed FRI tail cap mismatch");
        }
        Ok(())
    }

    #[test]
    fn degree_64_tail_projects_at_ten_distinct_cosets_and_checks_original_paths() -> Result<()> {
        let mut config = suite::config();
        config.zero_knowledge = false;
        config.fri_config.rate_bits = 4;
        config.fri_config.cap_height = 4;
        config.fri_config.num_query_rounds = 32;
        config.fri_config.reduction_strategy = FriReductionStrategy::Fixed(vec![3]);
        let mut builder = B::new(config);
        for _ in 0..40 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<Config>();
        let params = &circuit.common.fri_params;
        assert_eq!((params.degree_bits, params.lde_size()), (6, 1024));
        assert_eq!(params.reduction_arity_bits, [3]);
        let proof = circuit.prove(PartialWitness::new())?;
        circuit.verify(proof.clone())?;
        let digest = circuit.verifier_only.circuit_digest;
        let challenges = proof
            .get_challenges(proof.get_public_inputs_hash(), &digest, &circuit.common)?
            .fri_challenges;
        let indices = challenges.fri_query_indices;
        let decode = Direction::Decode {
            known: &BTreeMap::new(),
            polynomial: &mut None,
        };

        // Exercise the projection alone on two prefixes of genuine openings.
        // Preserve transcript ordering and any repeated cosets in each prefix.
        let mut seen = BTreeSet::new();
        let tenth = indices
            .iter()
            .position(|&i| seen.insert(i >> 3) && seen.len() == 10)
            .expect("fixture opens ten distinct cosets");
        let prefix = |n| {
            let mut subset = proof.proof.clone();
            subset.opening_proof.query_round_proofs.truncate(n);
            Compressed {
                public_inputs: proof.public_inputs.clone(),
                proof: subset.compress(&indices[..n], params),
            }
        };

        // Nine leaves disclose only 63 independent extension values. The
        // ordinary compressed rows and paths must remain completely intact.
        let mut nine = prefix(tenth);
        assert_eq!(
            nine.proof.opening_proof.query_round_proofs.steps[0].len(),
            9
        );
        let unchanged = nine.proof.opening_proof.clone();
        assert!(!tail::project(
            &mut nine,
            &circuit.common,
            0,
            Direction::Encode(&proof, &challenges.fri_betas),
            &mut |_| { panic!("insufficient points for interpolation") }
        )?);
        assert_eq!(nine.proof.opening_proof, unchanged);

        // Ten leaves disclose 70 values. Send exactly 64 and recover every
        // omitted value and all three levels of the authentication paths.
        let mut ten = prefix(tenth + 1);
        assert_eq!(
            ten.proof.opening_proof.query_round_proofs.steps[0].len(),
            10
        );
        let mut samples = Vec::new();
        assert!(tail::project(
            &mut ten,
            &circuit.common,
            0,
            Direction::Encode(&proof, &challenges.fri_betas),
            &mut |w| {
                samples.extend_from_slice(w);
                Ok(())
            }
        )?);
        assert_eq!(samples.len(), 64 * 2);
        let mut restored = prefix(tenth + 1);
        for step in restored.proof.opening_proof.query_round_proofs.steps[0].values_mut() {
            step.evals.fill(Default::default());
            step.merkle_proof.siblings.fill(HashOut::ZERO);
        }
        let (pairs, remaining) = samples.as_chunks::<2>();
        assert!(remaining.is_empty());
        let mut input = pairs.iter();
        assert!(tail::project(
            &mut restored,
            &circuit.common,
            0,
            decode,
            &mut |w| {
                w.copy_from_slice(input.next().unwrap());
                Ok(())
            }
        )?);
        assert!(input.next().is_none());
        assert_eq!(restored.proof.opening_proof, ten.proof.opening_proof);

        let mut altered = proof;
        let path = &mut altered.proof.opening_proof.query_round_proofs[tenth].steps[0]
            .merkle_proof
            .siblings;
        assert_eq!(path.len(), 3);
        path[2].elements[0] += F::ONE;
        let error = tail::project(
            &mut ten,
            &circuit.common,
            0,
            Direction::Encode(&altered, &challenges.fri_betas),
            &mut |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "inconsistent FRI tail opening");
        Ok(())
    }

    #[test]
    fn genuine_mixed_arities_repeated_queries_and_zero_depth_final_tree() -> Result<()> {
        let mut config = suite::config();
        config.zero_knowledge = false;
        config.fri_config.cap_height = 5;
        config.fri_config.rate_bits = 4;
        // The 16-row circuit has only 256 LDE points, so exact repeats
        // do not depend on a lucky random Fiat-Shamir transcript.
        config.fri_config.num_query_rounds = 257;
        config.fri_config.reduction_strategy = FriReductionStrategy::Fixed(vec![2, 1]);
        exercise(config, true)
    }

    #[test]
    fn genuine_salted_non_power_of_two_rows_round_trip_exactly() -> Result<()> {
        let mut config = suite::config();
        config.fri_config.reduction_strategy = FriReductionStrategy::ConstantArityBits(2, 1);
        exercise(config, false)
    }

    #[test]
    fn recovers_missing_roots_then_folds_final_polynomial_after_challenge() -> Result<()> {
        // A small genuine proof ending on the same 8,192-point
        // commitment as the wallet. Exercise a nontrivial prior shift.
        let mut config = suite::config();
        config.zero_knowledge = false;
        config.fri_config.reduction_strategy = FriReductionStrategy::Fixed(vec![1, 4]);
        let mut builder = B::new(config);
        for _ in 0..150 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<Config>();
        let digest = circuit.verifier_only.circuit_digest;
        let common = &circuit.common;
        assert_eq!(common.fri_params.degree_bits, 8);
        let proof = circuit.prove(PartialWitness::new())?;
        let challenges = proof
            .get_challenges(proof.get_public_inputs_hash(), &digest, common)?
            .fri_challenges;
        let indices = challenges.fri_query_indices;
        let betas = challenges.fri_betas;
        let bytes = encode(&proof, &indices, common, &betas)?;
        assert!(rebuild_final(common, &indices));
        assert_eq!(bytes.len(), projected_bytes(&proof, &indices, common));
        let mut blank = proof.clone();
        let fri = &mut blank.proof.opening_proof;
        for cap in &mut fri.commit_phase_merkle_caps {
            cap.0.fill(HashOut::ZERO);
        }
        fri.final_poly.coeffs.fill(E::ZERO);
        for round in &mut blank.proof.opening_proof.query_round_proofs {
            for step in &mut round.steps {
                step.evals.fill(E::ZERO);
                step.merkle_proof.siblings.fill(HashOut::ZERO);
            }
        }
        let mut restored = blank.clone();
        decode(&mut restored, &indices, common, digest, &bytes)?;
        assert_eq!(restored.to_bytes(), proof.to_bytes());
        circuit.verify(restored)?;
        let mut forged = proof.clone();
        forged.proof.opening_proof.final_poly.coeffs[0] += E::ONE;
        assert!(encode(&forged, &indices, common, &betas).is_err());
        assert!(encode(&proof, &indices, common, &betas[..1]).is_err());
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(decode(&mut blank.clone(), &indices, common, digest, &changed).is_err());
        assert!(
            decode(
                &mut blank.clone(),
                &indices,
                common,
                digest,
                &bytes[..bytes.len() - 16]
            )
            .is_err()
        );
        let mut extra = bytes;
        extra.extend_from_slice(&[0; 128]);
        assert!(decode(&mut blank, &indices, common, digest, &extra).is_err());
        Ok(())
    }
}
