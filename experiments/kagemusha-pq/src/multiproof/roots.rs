//! Reconstruct height-zero PLONK and FRI caps from sparse query paths.
//! Positions only direct reconstruction. The caller must derive the challenges
//! from the recovered transcript and compare the entire ordered query sequence.

use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, bail, ensure};
use plonky2::{fri::oracle::SALT_SIZE, hash::hash_types::HashOut, plonk::config::Hasher};

use super::{Common, Compressed, F};
use crate::suite::H;

/// The three trees have identical path geometry. Fold them together in
/// transcript order, using the backend's salted leaf hash and ordered parent
/// hash. Unlike full path decompression, missing and unused siblings are errors.
pub(super) fn recover(proof: &Compressed, common: &Common) -> Result<[HashOut<F>; 3]> {
    let params = &common.fri_params;
    let c = &common.config;
    let depth = params.lde_bits();
    let queries = &proof.proof.opening_proof.query_round_proofs;
    ensure!(
        params.config == c.fri_config
            && params.config.cap_height == 0
            && depth < usize::BITS as usize
            && !queries.indices.is_empty()
            && queries.indices.len() == params.config.num_query_rounds,
        "invalid private root geometry"
    );
    let salt = if params.leaf_hiding { SALT_SIZE } else { 0 };
    let widths = [
        common.num_constants + c.num_routed_wires,
        c.num_wires + salt,
        c.num_challenges * (1 + common.num_partial_products + common.num_lookup_polys) + salt,
        c.num_challenges * common.quotient_degree_factor + salt,
    ];

    // The compressed map has one row per distinct index. The first query
    // for each subtree owns its unknown siblings, even for unsorted queries.
    let mut nodes = BTreeMap::new();
    let mut paths = Vec::with_capacity(queries.indices.len());
    for &index in &queries.indices {
        ensure!(index < params.lde_size(), "private opening outside domain");
        let Entry::Vacant(leaf) = nodes.entry(index) else {
            continue;
        };
        let row = queries
            .initial_trees_proofs
            .get(&index)
            .context("missing private opening")?;
        let [_, wires, products, quotients] = row.evals_proofs.as_slice() else {
            bail!("wrong private tree count");
        };
        let n = wires.1.siblings.len();
        ensure!(
            n <= depth
                && row
                    .evals_proofs
                    .iter()
                    .zip(widths)
                    .all(|((values, path), width)| {
                        values.len() == width && path.siblings.len() == n
                    }),
            "wrong private opening shape"
        );
        let private = [wires, products, quotients];
        leaf.insert(private.map(|(values, _)| H::hash_leaf(values)));
        paths.push((index, private.map(|(_, path)| path.siblings.as_slice())));
    }
    ensure!(
        nodes.len() == queries.initial_trees_proofs.len(),
        "unrequested private opening"
    );
    ascend(depth, nodes, &mut paths)
}

type Path<'a, const N: usize> = (usize, [&'a [HashOut<F>]; N]);

/// Fold N trees sharing the same sparse geometry. The caller supplies one
/// path per distinct leaf in first-query order, including empty paths.
pub(super) fn ascend<const N: usize>(
    depth: usize,
    mut nodes: BTreeMap<usize, [HashOut<F>; N]>,
    paths: &mut [Path<'_, N>],
) -> Result<[HashOut<F>; N]> {
    ensure!(
        depth < usize::BITS as usize
            && nodes.len() == paths.len()
            && paths.iter().all(|(i, _)| *i < 1 << depth),
        "invalid sparse Merkle geometry"
    );
    // Retain only the current and next levels. A supplied sibling is consumed
    // exactly when its subtree contains no query and this parent is new.
    for _ in 0..depth {
        let mut parents = BTreeMap::new();
        for (index, path) in paths.iter_mut() {
            let i = *index;
            *index >>= 1;
            let Entry::Vacant(parent) = parents.entry(*index) else {
                continue;
            };
            let node = nodes.get(&i).context("missing Merkle subtree")?;
            let sibling = if let Some(known) = nodes.get(&(i ^ 1)) {
                *known
            } else {
                let mut branch = [HashOut::ZERO; N];
                for (hash, words) in branch.iter_mut().zip(path) {
                    let (value, rest) = words.split_first().context("missing Merkle sibling")?;
                    *hash = *value;
                    *words = rest;
                }
                branch
            };
            let (left, right) = if i & 1 == 0 {
                (node, &sibling)
            } else {
                (&sibling, node)
            };
            parent.insert(std::array::from_fn(|j| H::two_to_one(left[j], right[j])));
        }
        nodes = parents;
    }
    ensure!(
        paths
            .iter()
            .all(|(_, path)| path.iter().all(|p| p.is_empty())),
        "unused Merkle sibling"
    );
    nodes.remove(&0).context("missing Merkle root")
}

#[cfg(test)]
mod tests {
    use plonky2::{
        field::types::Field, fri::FriReductionStrategy, gates::noop::NoopGate,
        hash::merkle_proofs::verify_merkle_proof, iop::witness::PartialWitness,
    };

    use super::*;
    use crate::{B, multiproof::compress, suite};

    #[test]
    fn private_roots_match_salted_commitments_and_reject_invalid_paths() -> Result<()> {
        // A genuine blinded proof, with a smaller LDE for this unit test.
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
        assert!(common.fri_params.leaf_hiding);
        let mut p = circuit.prove(PartialWitness::new())?;
        let indices = p
            .get_challenges(
                p.get_public_inputs_hash(),
                &circuit.verifier_only.circuit_digest,
                common,
            )?
            .fri_challenges
            .fri_query_indices;
        let expected = [
            p.proof.wires_cap.0[0],
            p.proof.plonk_zs_partial_products_cap.0[0],
            p.proof.quotient_polys_cap.0[0],
        ];
        let mut projected = compress(&p, &indices, common, true)?;
        projected.proof.wires_cap.0[0] = HashOut::ZERO;
        projected.proof.plonk_zs_partial_products_cap.0[0] = HashOut::ZERO;
        projected.proof.quotient_polys_cap.0[0] = HashOut::ZERO;
        assert_eq!(recover(&projected, common)?, expected);

        // Make every query refer to the same genuine path. Compression
        // must keep the first copy and consume its siblings only once.
        let rounds = &mut p.proof.opening_proof.query_round_proofs;
        let first = rounds[0].clone();
        rounds.fill(first);
        let repeated = vec![indices[0]; indices.len()];
        let mut projected = compress(&p, &repeated, common, true)?;
        assert_eq!(recover(&projected, common)?, expected);
        let original = &projected.proof.opening_proof.query_round_proofs;
        assert_eq!(original.initial_trees_proofs.len(), 1);
        let row = original.initial_trees_proofs[&indices[0]].clone();
        let size = common.fri_params.lde_size();
        for edge in [size - 1, 0] {
            let q = &mut projected.proof.opening_proof.query_round_proofs;
            q.indices.fill(edge);
            q.initial_trees_proofs.clear();
            q.initial_trees_proofs.insert(edge, row.clone());
            let roots = recover(&projected, common)?;
            for (&root, (leaf, path)) in roots.iter().zip(&row.evals_proofs[1..]) {
                verify_merkle_proof::<F, H>(leaf.clone(), edge, root, path)?;
            }
        }

        // The path now sits at position zero. Check shape failures before
        // any value-dependent authentication in the enclosing verifier.
        let valid = projected.proof.opening_proof.query_round_proofs.clone();
        for fault in 0..9 {
            let q = &mut projected.proof.opening_proof.query_round_proofs;
            q.clone_from(&valid);
            let mut altered = row.clone();
            match fault {
                0 => {
                    q.indices.pop();
                }
                1 => q.indices[0] = size,
                2 => q.indices[0] = 1,
                3 => {
                    q.initial_trees_proofs.insert(1, row.clone());
                }
                4 => {
                    altered.evals_proofs.pop();
                }
                5 => {
                    altered.evals_proofs[1].0.pop();
                }
                6 => {
                    altered.evals_proofs[2].1.siblings.pop();
                }
                7 => {
                    for (_, path) in &mut altered.evals_proofs {
                        path.siblings.pop();
                    }
                }
                _ => {
                    for (_, path) in &mut altered.evals_proofs {
                        path.siblings.push(HashOut::ZERO);
                    }
                }
            }
            q.initial_trees_proofs.insert(0, altered);
            assert!(recover(&projected, common).is_err(), "fault {fault}");
        }
        // Give the adjacent leaf the same row. Its hash is already known
        // from the openings, so supplying either original path is redundant.
        let q = &mut projected.proof.opening_proof.query_round_proofs;
        q.clone_from(&valid);
        q.indices[1] = 1;
        q.initial_trees_proofs.insert(1, row);
        assert!(recover(&projected, common).is_err());

        let q = &mut projected.proof.opening_proof.query_round_proofs;
        q.clone_from(&valid);
        let before = recover(&projected, common)?;
        let q = &mut projected.proof.opening_proof.query_round_proofs;
        let changed = &mut q.initial_trees_proofs.get_mut(&0).unwrap().evals_proofs;
        *changed[1].0.last_mut().unwrap() += F::ONE;
        changed[2].1.siblings[0].elements[0] += F::ONE;
        let after = recover(&projected, common)?;
        assert_ne!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        assert_eq!(before[2], after[2]);
        Ok(())
    }
}
