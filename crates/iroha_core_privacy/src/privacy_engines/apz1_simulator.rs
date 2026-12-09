//! Single-proof APZ1 simulation experiment for a funded, public test statement.
//! Compiled only by the standalone model replay. No witness or node configuration is an input.
use super::*;
use crate::privacy_engines::transparent_stark::{
    PrivacyOuterDigestV1 as Digest, TransparentStarkDigestContextV1, privacy_outer_merkle_node_v1,
    random_goldilocks_fp4_v1, random_goldilocks_v1,
};
use aggregate::AggregateOpenedRowEvaluatorV1 as _;
use rand::{SeedableRng, TryRng};
use rand_chacha::ChaCha12Rng;
use std::collections::{BTreeMap, BTreeSet};

fn ext(rng: &mut ChaCha12Rng) -> E {
    random_goldilocks_fp4_v1(rng).unwrap()
}
fn base(rng: &mut ChaCha12Rng) -> F {
    random_goldilocks_v1(rng).unwrap()
}
fn words(x: E) -> [u64; 4] {
    x.coefficients().map(F::value)
}
fn digest(rng: &mut ChaCha12Rng) -> Digest {
    let mut bytes = [0; 48];
    rng.try_fill_bytes(&mut bytes).unwrap();
    Digest::from_bytes(bytes)
}

// Reduction modulo the two minimal polynomials is onto from degree <8. This also
// works for subfield challenges and coincident Frobenius orbits.
fn deep_rows(width: usize, z: E, hz: E, rng: &mut ChaCha12Rng) -> (Vec<E>, Vec<E>) {
    (0..width)
        .map(|_| {
            let coefficients: [F; 8] = std::array::from_fn(|_| base(rng));
            let eval = |x| {
                coefficients
                    .iter()
                    .rev()
                    .fold(E::ZERO, |y, c| y.mul(x).add(E::from_base(*c)))
            };
            (eval(z), eval(hz))
        })
        .unzip()
}

fn chunk_row(quotient: E, x: E, stride: usize, rng: &mut ChaCha12Rng) -> Vec<E> {
    let step = x.pow(stride as u128);
    let tail: [E; 3] = std::array::from_fn(|_| ext(rng));
    let other = tail
        .iter()
        .rev()
        .fold(E::ZERO, |v, c| v.mul(step).add(*c))
        .mul(step);
    vec![quotient.sub(other), tail[0], tail[1], tail[2]]
}

// Produce a canonical minimal frontier bottom-up. Outside the opened paths the
// subtree labels suffice. Only the final fresh framed input is programmed.
fn private_frontier(
    ctx: TransparentStarkDigestContextV1,
    role: &[u8],
    mut nodes: BTreeMap<usize, Digest>,
    desired: Digest,
    depth: u8,
    rng: &mut ChaCha12Rng,
) -> (Vec<Digest>, super::super::apz1_rom_model::Entry) {
    let mut frontier = Vec::new();
    for level in 1..=depth {
        let mut complete = nodes.clone();
        for &i in nodes.keys() {
            if !nodes.contains_key(&(i ^ 1)) {
                let v = digest(rng);
                complete.insert(i ^ 1, v);
                frontier.push(v);
            }
        }
        if level == depth {
            assert_eq!(complete.len(), 2);
            return (
                frontier,
                super::super::apz1_rom_model::Entry {
                    context: ctx,
                    role: role.to_vec(),
                    level: u64::from(level),
                    left: complete[&0],
                    right: complete[&1],
                    value: desired,
                },
            );
        }
        nodes = complete
            .keys()
            .filter(|&&i| i % 2 == 0)
            .map(|&i| {
                let parent = privacy_outer_merkle_node_v1(
                    ctx,
                    role,
                    u64::from(level),
                    (i / 2) as u64,
                    complete[&i],
                    complete[&(i + 1)],
                )
                .unwrap();
                (i / 2, parent)
            })
            .collect();
    }
    unreachable!()
}

pub(in crate::privacy_engines) fn simulate<A: ProofManagedNoteStarkAdapterV1>(
    adapter: &A,
    seed: [u8; 32],
) -> (Vec<u8>, Vec<super::super::apz1_rom_model::Entry>) {
    let mut rng = ChaCha12Rng::from_seed(seed);
    let prepared = prepare_note_profile_with_fixed_v1(adapter, false).unwrap();
    let p = prepared.protocol.parameters;
    let domains = &prepared.protocol.domains;
    let layout = &prepared.layout;
    let n = layout.common_lde_size();
    let lg = layout.common_lde_log2();
    let stride = layout.composition_stride_v1(p).unwrap();
    assert_eq!(
        (n, stride, p.security_lanes, p.query_count),
        (131072, 18294, 1, 136)
    );
    let mut transcript =
        new_note_transcript_v1(&prepared, &adapter.public_input_digest_v1().unwrap()).unwrap();
    let ctx = domains.digest_context;
    let mut groups = vec![aggregate::AggregateTraceGroupProofV1 {
        base_root: digest(&mut rng),
        aux_root: digest(&mut rng),
        base_frontier: vec![],
        aux_frontier: vec![],
    }];
    aggregate::absorb_base_roots_v1(&mut transcript, domains, &groups).unwrap();
    let copy = derive_note_copy_challenges_v1(&mut transcript).unwrap();
    let challenges = adapter
        .derive_profile_challenges_v1(&mut transcript, copy)
        .unwrap();
    aggregate::absorb_aux_roots_v1(&mut transcript, domains, &groups).unwrap();
    let alpha = derive_constraint_alphas_v1(&mut transcript, prepared.constraint_count).unwrap();
    let composition_roots = vec![digest(&mut rng)];
    let fri_mask_roots = vec![digest(&mut rng)];
    aggregate::absorb_composition_roots_v1(&mut transcript, p, domains, &composition_roots)
        .unwrap();
    aggregate::absorb_fri_mask_roots_v1(&mut transcript, p, domains, &fri_mask_roots).unwrap();
    let z = aggregate::derive_deep_point_v1(&mut transcript, p, layout).unwrap();
    let h = goldilocks_primitive_root_v1(prepared.trace_log2).unwrap();
    let (bc, bn) = deep_rows(prepared.base_width, z, z.mul_base(h), &mut rng);
    let (ac, an) = deep_rows(prepared.aux_width, z, z.mul_base(h), &mut rng);
    let fixed =
        || prepare_fixed_columns_v1(adapter, prepared.trace_size, prepared.fixed_width).unwrap();
    let (_, fz) =
        fixed_queries::query_rows_and_deep_point_v1(fixed(), prepared.trace_log2, lg, &[0], z)
            .unwrap();
    let weights = deep_point_curve_weights_v1(
        usize::from(prepared.protocol.maximum_constraint_degree) * 3 + 1,
    )
    .unwrap();
    let mut sum = E::ZERO;
    for (i, weight) in weights.into_iter().enumerate() {
        let row = |v: &[E]| deep_point_curve_row_v1(v, F(i as u64)).unwrap();
        let residues = all_constraint_residues_v1(
            adapter,
            &prepared,
            (&row(&bc), &row(&bn)),
            (&row(&ac), &row(&an)),
            &row(&fz),
            copy,
            &challenges,
        )
        .unwrap();
        let v = residues
            .iter()
            .zip(&alpha[0])
            .fold(E::ZERO, |s, (r, a)| s.add(a.mul_base(*r)));
        sum = sum.add(weight.mul(v));
    }
    let cz = chunk_row(
        sum.mul(
            z.pow(prepared.trace_size as u128)
                .sub(E::ONE)
                .inv()
                .unwrap(),
        ),
        z,
        stride,
        &mut rng,
    );
    let wire = |v: &[E]| v.iter().copied().map(words).collect::<Vec<_>>();
    let deep = aggregate::AggregateDeepProofV1 {
        trace_groups: vec![aggregate::AggregateDeepTraceGroupOpeningV1 {
            base_current: wire(&bc),
            base_next: wire(&bn),
            aux_current: wire(&ac),
            aux_next: wire(&an),
        }],
        composition_values: vec![wire(&cz)],
    };
    let opened_deep = aggregate::canonical_deep_trace_groups_v1(&deep, p, layout).unwrap();
    aggregate::absorb_deep_openings_v1(&mut transcript, &deep, p, layout).unwrap();
    let mixes = derive_deep_mixes_v1(
        &mut transcript,
        prepared.base_width,
        prepared.aux_width,
        4,
        p,
        layout,
    )
    .unwrap();
    let coefficients = (0..layout.fri_mask_coefficient_count(p).unwrap())
        .map(|_| ext(&mut rng))
        .collect::<Vec<_>>();
    let lde_root = goldilocks_primitive_root_v1(lg).unwrap();
    let code =
        goldilocks_fp4_evaluate_coset_v1(&coefficients, n, lde_root, F(GOLDILOCKS_GENERATOR_V1))
            .unwrap();
    let lane = aggregate::build_fri_lane_v1(p, domains, layout, 0, code, &mut transcript).unwrap();
    let nonce = grind_nonce_v1(
        ctx,
        &transcript.state(),
        PROOF_MANAGED_NOTE_GRINDING_BITS_V1,
    )
    .unwrap();
    absorb_grinding_nonce_v1(&mut transcript, nonce).unwrap();
    let indices = aggregate::query_indices_v1(&transcript, p, domains, layout).unwrap();
    let fixed_rows =
        fixed_queries::query_rows_v1(fixed(), prepared.trace_log2, lg, &indices).unwrap();
    let mut evaluator = NoteOpenedRowEvaluatorV1 {
        adapter,
        prepared: &prepared,
        fixed_openings: &fixed_rows,
        copy_challenges: copy,
        profile_challenges: &challenges,
        alphas: &alpha,
        lde_root,
    };
    let row_stride = n / prepared.trace_size;
    let exposed: BTreeSet<_> = indices
        .iter()
        .flat_map(|&i| [i, (i + row_stride) % n])
        .collect();
    let mut trace_rows = BTreeMap::new();
    let mut leaves: [BTreeMap<usize, Digest>; 4] = Default::default();
    for i in exposed {
        let b = (0..prepared.base_width)
            .map(|_| base(&mut rng))
            .collect::<Vec<_>>();
        let a = (0..prepared.aux_width)
            .map(|_| base(&mut rng))
            .collect::<Vec<_>>();
        for (target, role, row) in [(0, domains.base_leaf, &b), (1, domains.aux_leaf, &a)] {
            leaves[target].insert(
                i,
                aggregate::row_leaf_hash_v1(ctx, role, 0, i, row).unwrap(),
            );
        }
        trace_rows.insert(i, (b, a));
    }
    let mut queries = Vec::new();
    let scalar = |row: &[F]| row.iter().copied().map(F::value).collect::<Vec<_>>();
    let rounds = layout.fri_rounds(p).unwrap();
    for &i in &indices {
        let (b, a) = &trace_rows[&i];
        let (bn, an) = &trace_rows[&((i + row_stride) % n)];
        let trace = vec![aggregate::AggregateOpenedTraceGroupV1 {
            base_current: b.clone(),
            base_next: bn.clone(),
            aux_current: a.clone(),
            aux_next: an.clone(),
        }];
        let x = E::from_base(F(GOLDILOCKS_GENERATOR_V1).mul(lde_root.pow(i as u128)));
        let quotient = evaluator
            .evaluate_opened_row_v1(i, 0, &trace, &[])
            .unwrap()
            .composition;
        let c = chunk_row(quotient, x, stride, &mut rng);
        let d = aggregate::deep_ali_mixed_opening_v1(
            (x, z),
            layout,
            &trace,
            &opened_deep,
            &c,
            &cz,
            &mixes[0],
        )
        .unwrap();
        let offset = lane.layers[0][i].sub(d);
        leaves[2].insert(i, aggregate::model_composition_leaf(domains, i, &c));
        leaves[3].insert(i, aggregate::model_offset_leaf(domains, i, offset));
        let round_values = (0..rounds)
            .map(|r| {
                let vals = &lane.layers[r];
                let half = vals.len() / 2;
                let low = i % half;
                aggregate::AggregateFriRoundOpeningV1 {
                    low: words(vals[low]),
                    high: words(vals[low + half]),
                }
            })
            .collect();
        queries.push(aggregate::AggregateQueryProofV1 {
            index: i as u32,
            trace_groups: vec![aggregate::AggregateTraceGroupQueryV1 {
                base_current: scalar(b),
                base_next: scalar(bn),
                aux_current: scalar(a),
                aux_next: scalar(an),
            }],
            composition_values: vec![wire(&c)],
            fri_mask_values: vec![words(offset)],
            fri_lanes: vec![aggregate::AggregateFriLaneQueryV1 {
                rounds: round_values,
            }],
        });
    }
    let round_frontiers = (0..rounds)
        .map(|r| {
            let selected = aggregate::fri_opening_indices_v1(&queries, p, layout, r).unwrap();
            aggregate::canonical_multiproof_frontier_v1(&lane.trees[r], n >> r, &selected).unwrap()
        })
        .collect();
    let mut frontier = Vec::new();
    let mut programs = Vec::new();
    for (leaves, (role, root)) in leaves.into_iter().zip([
        (domains.base_node, groups[0].base_root),
        (domains.aux_node, groups[0].aux_root),
        (domains.composition_node, composition_roots[0]),
        (aggregate::model_offset_node(), fri_mask_roots[0]),
    ]) {
        let (f, entry) = private_frontier(ctx, role, leaves, root, lg, &mut rng);
        frontier.push(f);
        programs.push(entry);
    }
    let mut frontiers = frontier.into_iter();
    groups[0].base_frontier = frontiers.next().unwrap();
    groups[0].aux_frontier = frontiers.next().unwrap();
    let proof = aggregate::AggregateStarkProofV1 {
        version: p.proof_version,
        trace_groups: groups,
        composition_roots,
        composition_frontiers: vec![frontiers.next().unwrap()],
        fri_mask_roots,
        fri_mask_frontiers: vec![frontiers.next().unwrap()],
        grinding_nonce: nonce,
        queries,
        fri_lanes: vec![aggregate::AggregateFriLaneProofV1 {
            roots: lane.roots,
            terminal_values: wire(&lane.terminal_values),
            round_frontiers,
        }],
    };
    (
        aggregate::encode_proof_with_deep_v1(&proof, &deep, p, layout).unwrap(),
        programs,
    )
}
