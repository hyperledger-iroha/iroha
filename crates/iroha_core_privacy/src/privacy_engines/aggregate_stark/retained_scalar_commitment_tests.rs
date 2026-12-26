//! Original-coordinate parity, complete cut authentication, and clearing custody.

use super::*;
use std::{
    cell::RefCell,
    sync::atomic::{AtomicUsize, Ordering},
};

thread_local! {
    static CLEARS: RefCell<Option<Vec<usize>>> = const { RefCell::new(None) };
}
pub(super) fn observe_clear_v1(roots: &[PrivacyOuterDigestV1], root: PrivacyOuterDigestV1) {
    CLEARS.with(|slot| {
        if let Some(clears) = slot.borrow_mut().as_mut() {
            assert_eq!(root, PrivacyOuterDigestV1::default());
            assert!(
                roots
                    .iter()
                    .all(|node| *node == PrivacyOuterDigestV1::default())
            );
            clears.push(roots.len());
        }
    });
}
struct Census;
impl Census {
    fn begin() -> Self {
        CLEARS.with(|slot| {
            assert!(slot.borrow().is_none());
            *slot.borrow_mut() = Some(Vec::new());
        });
        Self
    }
    fn finish(self) -> Vec<usize> {
        CLEARS.with(|slot| slot.borrow_mut().take().unwrap())
    }
}
impl Drop for Census {
    fn drop(&mut self) {
        CLEARS.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}
fn context() -> TransparentStarkDigestContextV1 {
    TransparentStarkDigestContextV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1,
        b"retained-scalar-reference",
    )
}
const NODE: &[u8] = b"retained-scalar-node";
fn digest(index: usize) -> PrivacyOuterDigestV1 {
    let mut bytes = [17; 48];
    bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
    PrivacyOuterDigestV1::from_bytes(bytes)
}
fn mutate(value: PrivacyOuterDigestV1) -> PrivacyOuterDigestV1 {
    let mut bytes = *value.as_bytes();
    bytes[0] ^= 1;
    PrivacyOuterDigestV1::from_bytes(bytes)
}

#[test]
fn retained_scalar_cuts_preserve_all_frontier_coordinates_and_skip_unselected_leaves() {
    for rows in [1, 32, 128, 2048, 4096, 4 * 4096] {
        let tree =
            PrivacyOuterMerkleTreeV1::from_leaves((0..rows).map(digest).collect(), context(), NODE)
                .unwrap();
        let (original, cut) =
            commit_v1(context(), NODE, rows, &[], true, |index| Ok(digest(index))).unwrap();
        assert_eq!(original.root, tree.root());
        assert_eq!(cut.is_some(), rows >= 4096);
        let mut boundary = vec![0, rows - 1];
        for edge in [128, 4096] {
            if rows > edge {
                boundary.extend([edge - 1, edge, edge + 1]);
            }
        }
        boundary.sort_unstable();
        boundary.dedup();
        let (direct, direct_cut) = commit_v1(context(), NODE, rows, &boundary, true, |index| {
            Ok(digest(index))
        })
        .unwrap();
        assert_eq!(direct.root, tree.root());
        assert_eq!(
            direct.frontier,
            canonical_multiproof_frontier_v1(&tree, rows, &boundary).unwrap()
        );
        assert_eq!(
            direct_cut.as_ref().map(|cut| &cut.roots),
            cut.as_ref().map(|cut| &cut.roots)
        );
        for indices in [Vec::new(), vec![0], boundary, (0..rows).collect()] {
            let calls = AtomicUsize::new(0);
            let opened = open_v1(
                context(),
                NODE,
                rows,
                &indices,
                original.root,
                cut.as_ref(),
                |index| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(digest(index))
                },
            )
            .unwrap();
            assert_eq!(opened.root, original.root);
            let expected_frontier = if indices.is_empty() {
                Vec::new()
            } else {
                canonical_multiproof_frontier_v1(&tree, rows, &indices).unwrap()
            };
            assert_eq!(opened.frontier, expected_frontier);
            let expected = if cut.is_some() {
                indices
                    .iter()
                    .map(|index| index / 128)
                    .collect::<BTreeSet<_>>()
                    .len()
                    * 128
            } else {
                rows
            };
            assert_eq!(calls.load(Ordering::Relaxed), expected);
        }
    }
}

#[test]
fn retained_scalar_replay_rejects_every_cut_mutation_and_selected_source_substitution() {
    let rows = 4 * TILE_ROWS_V1;
    let (original, mut cut) =
        commit_v1(context(), NODE, rows, &[], true, |index| Ok(digest(index))).unwrap();
    let cut = cut.as_mut().unwrap();
    for position in 0..cut.roots.len() {
        let saved = cut.roots[position];
        cut.roots[position] = mutate(saved);
        assert!(
            open_v1(
                context(),
                NODE,
                rows,
                &[0],
                original.root,
                Some(cut),
                |index| Ok(digest(index))
            )
            .is_err()
        );
        // Root-only validation also authenticates every retained subtree.
        assert!(
            open_v1(
                context(),
                NODE,
                rows,
                &[],
                original.root,
                Some(cut),
                |index| Ok(digest(index))
            )
            .is_err()
        );
        cut.roots[position] = saved;
    }
    assert!(
        open_v1(
            context(),
            NODE,
            rows,
            &[0],
            original.root,
            Some(cut),
            |index| Ok(if index == 1 {
                digest(19)
            } else {
                digest(index)
            })
        )
        .is_err()
    );
    assert!(
        open_v1(
            context(),
            b"different-node",
            rows,
            &[0],
            original.root,
            Some(cut),
            |index| Ok(digest(index))
        )
        .is_err()
    );
    assert!(
        open_v1(
            context(),
            NODE,
            rows,
            &[0],
            mutate(original.root),
            Some(cut),
            |index| Ok(digest(index))
        )
        .is_err()
    );
    for indices in [vec![1, 0], vec![1, 1], vec![rows]] {
        assert!(
            open_v1(
                context(),
                NODE,
                rows,
                &indices,
                original.root,
                Some(cut),
                |index| Ok(digest(index))
            )
            .is_err()
        );
    }
    assert!(
        open_v1(
            context(),
            NODE,
            rows,
            &[0],
            original.root,
            None,
            |index| Ok(digest(index))
        )
        .is_err()
    );
    let (small, _) = commit_v1(context(), NODE, 32, &[], true, |index| Ok(digest(index))).unwrap();
    assert!(
        open_v1(
            context(),
            NODE,
            32,
            &[0],
            mutate(small.root),
            None,
            |index| Ok(digest(index))
        )
        .is_err()
    );
}

#[test]
fn retained_scalar_owners_clear_on_success_failure_and_unwind() {
    let census = Census::begin();
    let (_, cut) = commit_v1(context(), NODE, 2 * TILE_ROWS_V1, &[], true, |index| {
        Ok(digest(index))
    })
    .unwrap();
    assert_eq!(
        cut.as_ref().unwrap().allocated_payload_bytes_v1().unwrap(),
        64 * core::mem::size_of::<PrivacyOuterDigestV1>()
    );
    drop(cut);
    let calls = AtomicUsize::new(0);
    let result = commit_v1(context(), NODE, 4 * TILE_ROWS_V1, &[], true, |index| {
        calls.fetch_add(1, Ordering::Relaxed);
        match index {
            4096 => Err(AggregateStarkErrorV1::NonCanonicalField),
            4224 | 8191 => Err(AggregateStarkErrorV1::InvalidLayout),
            _ => Ok(digest(index)),
        }
    });
    assert_eq!(result.err(), Some(AggregateStarkErrorV1::NonCanonicalField));
    assert_eq!(calls.load(Ordering::Relaxed), 8192);
    let panic = std::panic::catch_unwind(|| {
        let (_, _cut) = commit_v1(context(), NODE, 2 * TILE_ROWS_V1, &[], true, |index| {
            Ok(digest(index))
        })
        .unwrap();
        panic!("test retained custody unwind");
    });
    assert!(panic.is_err());
    assert_eq!(census.finish(), vec![64, 32, 64]);
    assert!(RetainedScalarCutV1::new_v1(TILE_ROWS_V1 - 1).is_err());
    assert!(RetainedScalarCutV1::allocation_bound_v1(0).is_err());
    assert!(RetainedScalarCutV1::allocation_bound_v1(3).is_err());
}

#[test]
fn retained_scalar_cut_capture_requires_complete_ordered_tiles_and_exact_capacity() {
    for rows in [1, 32, 128, 2048] {
        assert!(RetainedScalarCutV1::new_v1(rows).is_err());
        assert_eq!(RetainedScalarCutV1::allocation_bound_v1(rows).unwrap(), 0);
    }
    let mut cut = RetainedScalarCutV1::new_v1(8192).unwrap();
    let nodes = [digest(7); 32];
    let original = cut.roots.as_ptr();
    assert_eq!(cut.roots.capacity(), 64);
    for (start, len) in [(0, 0), (0, 31), (1, 32), (usize::MAX, 32)] {
        assert!(cut.capture_v1(start, &nodes[..len]).is_err());
        assert!(cut.roots.is_empty());
    }
    cut.capture_v1(0, &nodes).unwrap();
    assert!(cut.allocated_payload_bytes_v1().is_err());
    assert!(cut.capture_v1(0, &nodes).is_err());
    assert!(cut.capture_v1(33, &nodes).is_err());
    cut.capture_v1(32, &nodes).unwrap();
    assert!(cut.capture_v1(64, &nodes).is_err());
    assert_eq!(cut.roots.as_ptr(), original);
    assert_eq!(cut.allocated_payload_bytes_v1().unwrap(), 64 * 48);
    assert_eq!(
        RetainedScalarCutV1::allocation_bound_v1(8192).unwrap(),
        64 * 48
    );
    cut.roots.reserve_exact(1);
    assert!(cut.allocated_payload_bytes_v1().is_err());
    assert!(cut.capture_v1(64, &nodes).is_err());
}

fn parameters(commitment_layout: AggregateFriCommitmentLayoutV1) -> AggregateStarkParametersV1 {
    AggregateStarkParametersV1 {
        security_lanes: 1,
        minimum_trace_log2: 11,
        maximum_trace_log2: 11,
        fri_commitment_layout: commitment_layout,
        ..super::super::tests::PARAMETERS
    }
}
fn layout(parameters: AggregateStarkParametersV1) -> AggregateProofLayoutV1 {
    AggregateProofLayoutV1::new(
        parameters,
        vec![AggregateTraceGroupLayoutV1 {
            native_trace_log2: 11,
            segment_instances: 1,
            base_width: 1,
            aux_width: 1,
        }],
    )
    .unwrap()
}
fn evaluations(layout: &AggregateProofLayoutV1) -> Vec<E> {
    let root = goldilocks_primitive_root_v1(layout.common_lde_log2).unwrap();
    let mut point = F(GOLDILOCKS_GENERATOR_V1);
    (0..layout.common_lde_size())
        .map(|_| {
            let value = E::from_base(F(5).add(F(3).mul(point)).add(F(2).mul(point.mul(point))));
            point = point.mul(root);
            value
        })
        .collect()
}

#[test]
fn retained_composition_and_fri_match_original_roots_transcript_queries_and_frontiers() {
    let domains = &super::super::tests::DOMAINS;
    for mode in [
        AggregateFriCommitmentLayoutV1::Scalar,
        AggregateFriCommitmentLayoutV1::Paired,
    ] {
        let parameters = parameters(mode);
        let layout = layout(parameters);
        let values = evaluations(&layout);
        let indices = (0..parameters.query_count)
            .map(|index| index * 17)
            .collect::<Vec<_>>();
        let chunks = vec![
            values.clone(),
            values.iter().map(|value| value.add(E::ONE)).collect(),
        ];
        let (commitment, cut) = retain_composition_commitment_v1(domains, 0, &chunks).unwrap();
        let tree = composition_tree_v1(domains, 0, &chunks).unwrap();
        assert_eq!(commitment.root, tree.root());
        let opened = open_retained_composition_v1(
            domains,
            0,
            &chunks,
            &indices,
            commitment.root,
            cut.as_ref(),
        )
        .unwrap();
        assert_eq!(
            opened.frontier,
            canonical_multiproof_frontier_v1(&tree, values.len(), &indices).unwrap()
        );
        let mut original_transcript = super::super::tests::transcript();
        let original = build_streaming_fri_lane_v1(
            parameters,
            domains,
            &layout,
            0,
            values.clone(),
            &mut original_transcript,
        )
        .unwrap();
        let mut retained_transcript = super::super::tests::transcript();
        let retained = build_retained_streaming_fri_lane_v1(
            parameters,
            domains,
            &layout,
            0,
            values.clone(),
            &mut retained_transcript,
        )
        .unwrap();
        let mut materialized_transcript = super::super::tests::transcript();
        let materialized = build_fri_lane_v1(
            parameters,
            domains,
            &layout,
            0,
            values.clone(),
            &mut materialized_transcript,
        )
        .unwrap();
        assert_eq!(original.roots, materialized.roots);
        assert_eq!(original.terminal_values, materialized.terminal_values);
        assert_eq!(original_transcript.state(), materialized_transcript.state());
        assert_eq!(original, retained.material);
        assert_eq!(original_transcript.state(), retained_transcript.state());
        assert!(retained.cuts.iter().any(Option::is_some));
        assert!(retained.cuts.iter().any(Option::is_none));
        assert_eq!(
            open_streaming_fri_lane_v1(
                parameters,
                domains,
                &layout,
                0,
                values.clone(),
                &original,
                &indices
            )
            .unwrap(),
            open_retained_streaming_fri_lane_v1(
                parameters,
                domains,
                &layout,
                0,
                values.clone(),
                &retained,
                &indices
            )
            .unwrap()
        );
        let composition = vec![cut];
        let fri = vec![retained];
        assert_eq!(
            oracle_payload_bytes_v1(&composition, &fri).unwrap(),
            oracle_payload_bound_v1(parameters, &layout).unwrap()
        );
        let mut changed = chunks;
        changed[0][values.len() - 1] =
            E::from_raw_coefficients_for_testing([F(u64::MAX), F::ZERO, F::ZERO, F::ZERO]);
        assert_eq!(
            open_retained_composition_v1(
                domains,
                0,
                &changed,
                &indices,
                commitment.root,
                composition[0].as_ref()
            )
            .unwrap_err(),
            AggregateStarkErrorV1::NonCanonicalField
        );
    }
}

#[test]
fn retained_fri_replay_rejects_cut_beta_terminal_and_query_tampering() {
    let domains = &super::super::tests::DOMAINS;
    let parameters = parameters(AggregateFriCommitmentLayoutV1::Paired);
    let layout = layout(parameters);
    let values = evaluations(&layout);
    let indices = (0..parameters.query_count).collect::<Vec<_>>();
    let mut transcript = super::super::tests::transcript();
    let mut retained = build_retained_streaming_fri_lane_v1(
        parameters,
        domains,
        &layout,
        0,
        values.clone(),
        &mut transcript,
    )
    .unwrap();
    let open = |retained: &AggregateRetainedStreamingFriLaneV1| {
        open_retained_streaming_fri_lane_v1(
            parameters,
            domains,
            &layout,
            0,
            values.clone(),
            retained,
            &indices,
        )
    };
    for round in 0..retained.cuts.len() {
        let count = retained.cuts[round]
            .as_ref()
            .map_or(0, |cut| cut.roots.len());
        for index in 0..count {
            let saved = retained.cuts[round].as_ref().unwrap().roots[index];
            retained.cuts[round].as_mut().unwrap().roots[index] = mutate(saved);
            assert!(open(&retained).is_err());
            retained.cuts[round].as_mut().unwrap().roots[index] = saved;
        }
    }
    let beta = retained.material.betas[0];
    retained.material.betas[0] = beta.add(E::ONE);
    assert!(open(&retained).is_err());
    retained.material.betas[0] = beta;
    let terminal = retained.material.terminal_values[0];
    retained.material.terminal_values[0] = terminal.add(E::ONE);
    assert!(open(&retained).is_err());
    retained.material.terminal_values[0] = terminal;
    let removed = retained.cuts.pop().unwrap();
    assert!(open(&retained).is_err());
    retained.cuts.push(removed);
    let mut bad_indices = indices.clone();
    bad_indices[1] = bad_indices[0];
    assert!(
        open_retained_streaming_fri_lane_v1(
            parameters,
            domains,
            &layout,
            0,
            values.clone(),
            &retained,
            &bad_indices
        )
        .is_err()
    );
    let mut changed = values;
    changed[1] = changed[1].add(E::ONE);
    assert!(
        open_retained_streaming_fri_lane_v1(
            parameters, domains, &layout, 0, changed, &retained, &indices
        )
        .is_err()
    );
}

/// Reference only for the paired timing control. Retain the last in-place
/// digest of each 4096-leaf tile, then rehash those tiles at their old width.
fn tile_root_reference_v1(
    rows: usize,
    indices: &[usize],
    leaf: &(impl Fn(usize) -> Result<PrivacyOuterDigestV1, AggregateStarkErrorV1> + Sync),
) -> (
    StreamingMerkleCommitmentV1,
    std::time::Duration,
    std::time::Duration,
) {
    use std::time::Instant;
    use streaming_commitment::{
        DigestTileV1, append_retained_subtrees_v1, reduce_tile_at_level_v1,
    };

    let start = Instant::now();
    let mut original = StreamingMerkleAccumulatorV1::new(context(), NODE, rows, &[]).unwrap();
    let mut roots = DigestTileV1::new(rows / 4096).unwrap();
    let mut tile = DigestTileV1::new(4096).unwrap();
    for root in &mut roots.0 {
        let first = original.next_leaf;
        fill_v1(&mut tile, first, leaf).unwrap();
        let level = reduce_tile_at_level_v1(&mut original, &mut tile.0, first, 0, None).unwrap();
        assert_eq!(level, 12);
        *root = tile.0[0];
        original.append_subtree_v1(level, *root).unwrap();
        tile.clear_v1();
    }
    drop(tile);
    let expected = original.finish().unwrap().root;
    let commit = start.elapsed();

    let start = Instant::now();
    let mut acc = StreamingMerkleAccumulatorV1::new(context(), NODE, rows, indices).unwrap();
    let mut tile = DigestTileV1::new(4096).unwrap();
    let mut previous = None;
    for &index in indices {
        let block = index / 4096;
        if previous == Some(block) {
            continue;
        }
        previous = Some(block);
        let first = block * 4096;
        fill_v1(&mut tile, first, leaf).unwrap();
        reduce_tile_at_level_v1(&mut acc, &mut tile.0, first, 0, None).unwrap();
        assert_eq!(tile.0[0], roots.0[block]);
        tile.clear_v1();
    }
    drop(tile);
    append_retained_subtrees_v1(&mut acc, &roots.0, 12).unwrap();
    let opened = acc.finish().unwrap();
    assert_eq!(opened.root, expected);
    drop(roots);
    (opened, commit, start.elapsed())
}

#[test]
#[ignore = "release timing of both cut widths at full MAIN composition and paired FRI geometry"]
fn retained_scalar_q136_replay_compares_original_tiles_and_level_seven() {
    use std::time::{Duration, Instant};

    assert!(!std::hint::black_box(cfg!(debug_assertions)));
    let mut times = [Duration::ZERO; 4];
    let mut leaves = [0_usize; 2];
    // Public synthetic field encodings with the registered leaf payload sizes.
    // This control times the cut algorithm alone, including the unchanged
    // first pass. The full proof measures source scans, actual data and folds.
    for log in (10..=22).rev() {
        let rows = 1usize << log;
        let indices = (0..136).map(|q| q * rows / 136).collect::<Vec<_>>();
        let catalog = TransparentStarkDigestContextV1::catalog_v1();
        let domain = context()
            .domain_v1(&catalog, NODE, b"scalar-cut-control", log, 0, 0)
            .unwrap();
        let prefix = PrivacyOuterDomainPrefixV1::new(domain).unwrap();
        let payload = if log == 22 { 6 * 32 } else { 2 * 32 };
        let leaf = |index: usize| {
            prefix
                .hash_at_with_counter(index as u64, 0, &[&[0; 2], &[0; 2], &[5; 192][..payload]])
                .ok_or(AggregateStarkErrorV1::InvalidLayout)
        };
        let current = || {
            let start = Instant::now();
            let (original, cut) = commit_v1(context(), NODE, rows, &[], true, leaf).unwrap();
            let commit = start.elapsed();
            let start = Instant::now();
            let opened = open_v1(
                context(),
                NODE,
                rows,
                &indices,
                original.root,
                cut.as_ref(),
                leaf,
            )
            .unwrap();
            drop(cut);
            (opened, commit, start.elapsed())
        };
        let reference = || {
            if rows < 4096 {
                current()
            } else {
                tile_root_reference_v1(rows, &indices, &leaf)
            }
        };
        let (before, after) = if log % 2 == 0 {
            (reference(), current())
        } else {
            let after = current();
            (reference(), after)
        };
        assert_eq!(before.0, after.0);
        times[0] += before.1;
        times[1] += before.2;
        times[2] += after.1;
        times[3] += after.2;
        for (count, width) in leaves.iter_mut().zip([4096, 128]) {
            *count += if rows < 4096 {
                rows
            } else {
                indices
                    .iter()
                    .map(|i| i / width)
                    .collect::<BTreeSet<_>>()
                    .len()
                    * width
            };
        }
        eprintln!(
            "scalar_cut log={log} q=136 tile_commit={:?} tile_open={:?} cut_commit={:?} cut_open={:?}",
            before.1, before.2, after.1, after.2
        );
    }
    assert_eq!(leaves, [2_718_720, 171_008]);
    eprintln!(
        "scalar_cut q=136 workers={} tile_commit={:?} tile_open={:?} cut_commit={:?} cut_open={:?} leaf_calls={leaves:?}",
        rayon::current_num_threads(),
        times[0],
        times[1],
        times[2],
        times[3]
    );
}
