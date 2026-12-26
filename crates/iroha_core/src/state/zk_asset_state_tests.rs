//! Shielded asset integrity and world-snapshot serialization tests.
use super::*;
fn push_dummy_root(state: &mut ZkAssetState, seed: u8) {
    state
        .push_commitment(
            [seed; 32],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect("canonical test commitment");
}
#[test]
fn record_frontier_checkpoint_reports_evictions() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    let first = state
        .record_frontier_checkpoint(1, 1, 5)
        .expect("canonical empty root");
    assert!(first.recorded);
    assert_eq!(first.evicted, 0);
    push_dummy_root(&mut state, 2);
    let second = state
        .record_frontier_checkpoint(2, 1, 5)
        .expect("canonical empty root");
    assert!(second.recorded);
    assert_eq!(second.evicted, 0);
    // Exceed depth bound so the oldest checkpoint is dropped.
    push_dummy_root(&mut state, 10);
    let third = state
        .record_frontier_checkpoint(10, 1, 1)
        .expect("canonical empty root");
    assert!(third.recorded);
    assert!(
        third.evicted >= 1,
        "expected an eviction once the depth bound is exceeded"
    );
    // When depth bound is zero, keep only the latest checkpoint.
    push_dummy_root(&mut state, 20);
    let before_cp = state.frontier_checkpoints.len();
    let fourth = state
        .record_frontier_checkpoint(20, 1, 0)
        .expect("canonical empty root");
    assert!(fourth.recorded);
    assert!(
        fourth.evicted >= before_cp.saturating_sub(1) as u64,
        "expected at least one eviction when depth bound is zero"
    );
    assert!(
        !state.frontier_checkpoints.is_empty(),
        "frontier checkpoints should retain the newest entry"
    );
    assert_eq!(
        state
            .frontier_checkpoints
            .last()
            .expect("checkpoint present")
            .height,
        20
    );
}
#[test]
fn empty_checkpoint_uses_profile_root() {
    let mut state = ZkAssetState::default();
    let update = state
        .record_frontier_checkpoint(1, 1, 4)
        .expect("canonical empty tree");
    assert!(update.recorded);
    assert_eq!(state.frontier_checkpoints.len(), 1);
    assert_eq!(
        state.frontier_checkpoints[0].root,
        ConfidentialTreeProfile::PoseidonPastaV1.empty_root()
    );
    state
        .validate_tree_integrity()
        .expect("empty checkpoint follows the profile");
}
#[test]
fn hot_append_rejects_tampered_current_root_history_tail() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    push_dummy_root(&mut state, 2);
    state
        .root_history
        .last_mut()
        .expect("retained current root")[0] ^= 0x80;
    let before = state.commitments.clone();
    let error = state
        .push_commitment(
            [3; 32],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect_err("tampered retained roots must fail closed");
    assert!(error.contains("root history"));
    assert_eq!(state.commitments, before);
}
#[test]
fn full_integrity_rejects_tampered_older_retained_root() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    push_dummy_root(&mut state, 2);
    state.root_history[0][0] ^= 0x01;
    let error = state
        .validate_tree_integrity()
        .expect_err("recovery audit must reject an older retained-root mismatch");
    assert!(error.contains("root history"));
}
#[test]
fn hot_append_rejects_tampered_incremental_frontier() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    state.tree_frontier[0]
        .as_mut()
        .expect("one-leaf frontier slot")[0] ^= 0x01;
    let before = state.commitments.clone();
    let error = state
        .push_commitment(
            [2; 32],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect_err("tampered incremental frontier must fail closed");
    assert!(error.contains("frontier") || error.contains("current root"));
    assert_eq!(state.commitments, before);
}
#[test]
fn tree_integrity_rejects_tampered_checkpoint() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    state
        .record_frontier_checkpoint(1, 1, 4)
        .expect("canonical checkpoint");
    state.frontier_checkpoints[0].root[0] ^= 0x80;
    let error = state
        .validate_tree_integrity()
        .expect_err("tampered checkpoint must fail closed");
    assert!(error.contains("checkpoint root"));
}
#[test]
fn invalid_commitment_is_rolled_back() {
    let mut state = ZkAssetState::default();
    let error = state
        .push_commitment(
            [0; 32],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect_err("zero is not a canonical confidential commitment");
    assert!(error.contains("non-zero and canonical"));
    assert!(state.commitments.is_empty());
    assert!(state.root_history.is_empty());
}
#[test]
fn commitment_preview_matches_append_without_mutating_state() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    let before = norito::json::to_vec(&state).expect("encode state before preview");
    let previewed = state
        .preview_commitment_root([2; 32])
        .expect("preview canonical commitment");
    assert_eq!(
        norito::json::to_vec(&state).expect("encode state after preview"),
        before,
        "preview must not mutate retained tree state"
    );
    let appended = state
        .push_commitment(
            [2; 32],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect("append previewed commitment");
    assert_eq!(previewed, appended);
}
#[test]
fn commitment_preview_rejects_tampered_frontier_without_mutation() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    state.tree_frontier[0]
        .as_mut()
        .expect("one-leaf frontier slot")[0] ^= 0x01;
    let before = norito::json::to_vec(&state).expect("encode tampered state before preview");
    let error = state
        .preview_commitment_root([2; 32])
        .expect_err("preview must reject a tampered frontier");
    assert!(error.contains("frontier") || error.contains("current root"));
    assert_eq!(
        norito::json::to_vec(&state).expect("encode tampered state after preview"),
        before,
        "failed preview must not mutate retained tree state"
    );
}
#[test]
fn commitment_preview_rejects_tampered_root_history() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    state
        .root_history
        .last_mut()
        .expect("retained current root")[0] ^= 0x01;
    let error = state
        .preview_commitment_root([2; 32])
        .expect_err("preview must reject tampered root history");
    assert!(error.contains("root history"));
    assert_eq!(state.commitments, vec![[1; 32]]);
}
#[test]
fn commitment_preview_rejects_a_full_tree() {
    let mut state = ZkAssetState::default();
    state.commitments = vec![[1; 32]; state.tree_profile.capacity()];
    state.root_history.push(state.persisted_root);
    let error = state
        .preview_commitment_root([2; 32])
        .expect_err("preview must reject an append beyond tree capacity");
    assert!(error.contains("tree capacity"));
    assert_eq!(state.commitments.len(), state.tree_profile.capacity());
}
#[test]
fn commitment_batch_is_atomic() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    let before_commitments = state.commitments.clone();
    let before_roots = state.root_history.clone();
    let before_frontier = state.tree_frontier;
    let before_current_root = state.persisted_root;
    let error = state
        .push_commitments(
            &[[2; 32], [0; 32], [3; 32]],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect_err("one malformed commitment rejects the complete batch");
    assert!(error.contains("non-zero and canonical"));
    assert_eq!(state.commitments, before_commitments);
    assert_eq!(state.root_history, before_roots);
    assert_eq!(state.tree_frontier, before_frontier);
    assert_eq!(state.persisted_root, before_current_root);
}
#[test]
fn capacity_overflow_rejects_the_complete_batch_without_residue() {
    let mut state = ZkAssetState::default();
    state.commitments = vec![[1; 32]; state.tree_profile.capacity() - 1];
    let before_commitments = state.commitments.clone();
    let before_roots = state.root_history.clone();
    let error = state
        .push_commitments(
            &[[2; 32], [3; 32]],
            NonZeroUsize::new(64).expect("non-zero root history cap"),
        )
        .expect_err("two outputs cannot partially consume the final tree slot");
    assert!(error.contains("tree capacity"));
    assert_eq!(state.commitments, before_commitments);
    assert_eq!(state.root_history, before_roots);
}
#[test]
fn tree_frontier_json_roundtrips_and_rejects_wrong_cardinality() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    let encoded = norito::json::to_json(&state).expect("encode ZK asset JSON state");
    let decoded: ZkAssetState =
        norito::json::from_str(&encoded).expect("decode ZK asset JSON state");
    assert_eq!(decoded.tree_frontier, state.tree_frontier);
    let value = norito::json::to_value(&state).expect("encode ZK asset JSON value");
    let frontier = value
        .as_object()
        .and_then(|object| object.get("tree_frontier"))
        .and_then(norito::json::Value::as_array)
        .expect("tree frontier JSON array");
    assert_eq!(
        frontier.len(),
        crate::zk::confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2
    );
    assert!(
        frontier[0].as_str().is_some(),
        "present frontier nodes use canonical hex strings"
    );
    assert!(
        frontier.iter().any(norito::json::Value::is_null),
        "unused frontier slots remain explicit null values"
    );
    let mut short = value.clone();
    short
        .as_object_mut()
        .and_then(|object| object.get_mut("tree_frontier"))
        .and_then(norito::json::Value::as_array_mut)
        .expect("mutable tree frontier JSON array")
        .pop();
    let error = norito::json::from_value::<ZkAssetState>(short)
        .expect_err("a 15-entry tree frontier must be rejected");
    assert!(error.to_string().contains("expected exactly 16"));
    let mut malformed = value.clone();
    malformed
        .as_object_mut()
        .and_then(|object| object.get_mut("tree_frontier"))
        .and_then(norito::json::Value::as_array_mut)
        .expect("mutable tree frontier JSON array")[0] =
        norito::json::Value::String("GG".repeat(32));
    let error = norito::json::from_value::<ZkAssetState>(malformed)
        .expect_err("a malformed frontier digest must be rejected");
    assert!(error.to_string().contains("invalid hex digit"));
    let mut long = value;
    long.as_object_mut()
        .and_then(|object| object.get_mut("tree_frontier"))
        .and_then(norito::json::Value::as_array_mut)
        .expect("mutable tree frontier JSON array")
        .push(norito::json::Value::Null);
    let error = norito::json::from_value::<ZkAssetState>(long)
        .expect_err("a 17-entry tree frontier must be rejected");
    assert!(error.to_string().contains("expected exactly 16"));
}
#[test]
fn persisted_tree_profile_roundtrips_and_is_required() {
    for circuit_id in [
        crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        crate::zk::confidential_v2::CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
        crate::zk::confidential_v2::CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
    ] {
        assert_eq!(
            ConfidentialTreeProfile::for_circuit_id(circuit_id),
            Some(ConfidentialTreeProfile::PoseidonPastaV1)
        );
    }
    assert_eq!(
        ConfidentialTreeProfile::for_circuit_id("unsupported/confidential-tree"),
        None
    );
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    // The state is a payload within World snapshots, with no independent frame API.
    let _layout = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let encoded = norito::codec::Encode::encode(&state);
    let decoded: ZkAssetState = norito::codec::DecodeAll::decode_all(&mut encoded.as_slice())
        .expect("decode ZK asset payload");
    assert_eq!(
        decoded.tree_profile,
        ConfidentialTreeProfile::PoseidonPastaV1
    );
    assert_eq!(decoded.tree_frontier, state.tree_frontier);
    assert_eq!(decoded.persisted_root, state.persisted_root);
    decoded
        .validate_tree_integrity()
        .expect("decoded profile state remains canonical");
    let current_json = norito::json::to_value(&state).expect("encode ZK asset JSON state");
    for (field, value) in [
        ("mode", norito::json::Value::String("Hybrid".to_owned())),
        ("allow_shield", norito::json::Value::Bool(true)),
        ("allow_unshield", norito::json::Value::Bool(true)),
        ("vk_shield", norito::json::Value::Null),
        ("vk_shield_commitment", norito::json::Value::Null),
    ] {
        assert!(
            !current_json
                .as_object()
                .expect("ZK asset state object")
                .contains_key(field),
            "retired field {field} must not be serialized"
        );
        let mut retired_shape = current_json.clone();
        retired_shape
            .as_object_mut()
            .expect("ZK asset state object")
            .insert(field.to_owned(), value);
        assert!(
            norito::json::from_value::<ZkAssetState>(retired_shape).is_err(),
            "first-release snapshots must reject retired field {field}"
        );
    }
    let mut missing_profile = norito::json::to_value(&state).expect("encode ZK asset JSON state");
    missing_profile
        .as_object_mut()
        .expect("ZK asset state object")
        .remove("tree_profile");
    assert!(
        norito::json::from_value::<ZkAssetState>(missing_profile).is_err(),
        "first-release snapshots must explicitly persist the tree profile"
    );
    let mut missing_frontier = norito::json::to_value(&state).expect("encode ZK asset JSON state");
    missing_frontier
        .as_object_mut()
        .expect("ZK asset state object")
        .remove("tree_frontier");
    assert!(
        norito::json::from_value::<ZkAssetState>(missing_frontier).is_err(),
        "first-release snapshots must explicitly persist the incremental frontier"
    );
    let mut missing_current_root =
        norito::json::to_value(&state).expect("encode ZK asset JSON state");
    missing_current_root
        .as_object_mut()
        .expect("ZK asset state object")
        .remove("persisted_root");
    assert!(
        norito::json::from_value::<ZkAssetState>(missing_current_root).is_err(),
        "first-release snapshots must explicitly persist the current root"
    );
    let mut unknown_profile_field =
        norito::json::to_value(&state).expect("encode ZK asset JSON state");
    unknown_profile_field
        .as_object_mut()
        .expect("ZK asset state object")
        .insert("legacy_tree".to_owned(), norito::json::Value::Null);
    assert!(
        norito::json::from_value::<ZkAssetState>(unknown_profile_field).is_err(),
        "unknown tree encodings must not be ignored"
    );
}
#[cfg(feature = "telemetry")]
#[test]
fn telemetry_stats_reflect_tree_state() {
    let mut state = ZkAssetState::default();
    state
        .push_commitment(
            [1; 32],
            NonZeroUsize::new(4).expect("non-zero root history cap"),
        )
        .expect("canonical commitment");
    push_dummy_root(&mut state, 2);
    state
        .record_frontier_checkpoint(10, 1, 4)
        .expect("canonical checkpoint");
    let telemetry_snapshot = state.telemetry_stats(3, 1);
    assert_eq!(telemetry_snapshot.commitments, 2);
    assert!(
        telemetry_snapshot.tree_depth >= 1,
        "tree depth should reflect inserted commitment"
    );
    assert_eq!(telemetry_snapshot.root_history, 2);
    assert_eq!(telemetry_snapshot.frontier_checkpoints, 1);
    assert_eq!(telemetry_snapshot.last_checkpoint_height, 10);
    assert_eq!(telemetry_snapshot.last_checkpoint_commitments, 2);
    assert_eq!(telemetry_snapshot.root_evictions, 3);
    assert_eq!(telemetry_snapshot.frontier_evictions, 1);
}
#[test]
fn tree_integrity_rejects_tampered_retained_root() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    push_dummy_root(&mut state, 2);
    let canonical = norito::json::to_vec(&state).expect("encode authenticated tree");
    norito::json::from_slice::<ZkAssetState>(&canonical).expect("restore authenticated tree");
    for index in 0..state.root_history.len() {
        let mut corrupted = state.clone();
        corrupted.root_history[index][0] ^= 0x80;
        let before = corrupted.commitments.clone();
        let error = corrupted
            .validate_tree_integrity()
            .expect_err("tampered retained roots must fail the recovery audit");
        assert!(error.contains("root history"));
        assert_eq!(corrupted.commitments, before);
        let encoded = norito::json::to_vec(&corrupted).expect("encode corrupted tree fixture");
        let error = norito::json::from_slice::<ZkAssetState>(&encoded)
            .expect_err("snapshot restore must audit every retained root");
        assert!(error.to_string().contains("root history"));
    }
}

#[test]
fn shielded_asset_json_roundtrip_preserves_authenticated_tree_and_spend_state() {
    let mut state = ZkAssetState::default();
    push_dummy_root(&mut state, 1);
    push_dummy_root(&mut state, 2);
    state.nullifiers.insert([0x31; 32]);
    state
        .record_frontier_checkpoint(5, 1, 4)
        .expect("checkpoint");
    state.validate_tree_integrity().expect("valid fixture tree");
    let value = norito::json::to_value(&state).expect("World JSON state payload");
    let decoded: ZkAssetState =
        norito::json::from_value(value.clone()).expect("JSON state roundtrip");
    decoded
        .validate_tree_integrity()
        .expect("decoded authenticated tree");
    assert_eq!(decoded.commitments, state.commitments);
    assert_eq!(decoded.nullifiers, state.nullifiers);
    assert_eq!(decoded.persisted_root, state.persisted_root);
    assert_eq!(
        norito::json::to_value(&decoded).expect("all fields re-encode"),
        value
    );
    let mut corrupted = decoded;
    corrupted.persisted_root[0] ^= 1;
    assert!(corrupted.validate_tree_integrity().is_err());
}
/// `validate_tree_integrity` as it was before it computed only the compared prefix
/// roots: every prefix root through the tree profile, then the same comparisons.
fn validate_tree_integrity_reference(state: &ZkAssetState) -> Result<(), String> {
    state.validate_tree_metadata()?;
    let projection =
        crate::zk::confidential_v2::ConfidentialTreeProjectionV2::build(&state.commitments)?;
    if projection.root() != state.persisted_root {
        return Err(
            "persisted confidential current root does not match the commitment projection"
                .to_owned(),
        );
    }
    if projection.frontier()? != state.tree_frontier {
        return Err(
            "persisted confidential frontier does not match the commitment projection".to_owned(),
        );
    }
    let prefix_roots = state
        .tree_profile
        .compute_prefix_roots(&state.commitments)?;
    if !state.commitments.is_empty() {
        let retained_start = state.commitments.len() - state.root_history.len();
        let expected_history = prefix_roots
            .get(retained_start..)
            .ok_or_else(|| "confidential prefix-root computation truncated state".to_owned())?;
        if state.root_history.as_slice() != expected_history {
            return Err(
                "confidential root history does not match the persisted tree profile".to_owned(),
            );
        }
    }
    let mut previous_height = None;
    let mut previous_commitment_count = None;
    for checkpoint in &state.frontier_checkpoints {
        if previous_height.is_some_and(|height| checkpoint.height <= height) {
            return Err("frontier checkpoint heights must be strictly increasing".to_owned());
        }
        previous_height = Some(checkpoint.height);
        if previous_commitment_count.is_some_and(|count| checkpoint.commitment_count < count) {
            return Err("frontier checkpoint commitment counts must be non-decreasing".to_owned());
        }
        previous_commitment_count = Some(checkpoint.commitment_count);
        let commitment_count = usize::try_from(checkpoint.commitment_count)
            .map_err(|_| "frontier checkpoint commitment count does not fit usize".to_owned())?;
        if commitment_count > state.commitments.len() {
            return Err("frontier checkpoint exceeds the persisted commitment count".to_owned());
        }
        let expected = if commitment_count == 0 {
            state.tree_profile.empty_root()
        } else {
            *prefix_roots.get(commitment_count - 1).ok_or_else(|| {
                "confidential prefix-root computation truncated checkpoint state".to_owned()
            })?
        };
        if checkpoint.root != expected {
            return Err(
                "frontier checkpoint root does not match the persisted tree profile".to_owned(),
            );
        }
    }
    Ok(())
}
/// A canonical nonzero commitment: a small integer in little-endian scalar form.
fn integrity_commitment(index: usize) -> [u8; 32] {
    let mut commitment = [0; 32];
    let value = u64::try_from(index).expect("test index fits u64") + 1;
    commitment[..8].copy_from_slice(&value.to_le_bytes());
    commitment
}
/// A valid tree of `count` commitments retaining at most `history_cap` roots, with a
/// checkpoint before the first commitment and after every `checkpoint_every` of them.
fn integrity_fixture(count: usize, history_cap: usize, checkpoint_every: usize) -> ZkAssetState {
    let mut state = ZkAssetState::default();
    let cap = NonZeroUsize::new(history_cap).expect("non-zero root history cap");
    let mut height = 1_u64;
    state
        .record_frontier_checkpoint(height, 1, u64::MAX)
        .expect("empty-tree checkpoint");
    for index in 0..count {
        state
            .push_commitment(integrity_commitment(index), cap)
            .expect("canonical commitment");
        if (index + 1) % checkpoint_every == 0 {
            height += 1;
            state
                .record_frontier_checkpoint(height, 1, u64::MAX)
                .expect("canonical checkpoint");
        }
    }
    state
}
#[test]
fn tree_integrity_matches_the_every_prefix_reference_on_valid_trees() {
    for count in [0_usize, 1, 2, 3, 7, 17] {
        for history_cap in [1_usize, 3, 64] {
            for checkpoint_every in [1_usize, 4] {
                let state = integrity_fixture(count, history_cap, checkpoint_every);
                let shape =
                    format!("{count} commitments, cap {history_cap}, every {checkpoint_every}");
                assert_eq!(validate_tree_integrity_reference(&state), Ok(()), "{shape}");
                assert_eq!(state.validate_tree_integrity(), Ok(()), "{shape}");
            }
        }
    }
}
#[test]
fn tree_integrity_matches_the_every_prefix_reference_on_corrupted_trees() {
    type Corruption = (&'static str, bool, fn(&mut ZkAssetState));
    // (what changes, whether the tree stays valid, the change)
    let corruptions: [Corruption; 27] = [
        ("first retained root", false, |state: &mut ZkAssetState| {
            state.root_history[0][0] ^= 0x80;
        }),
        ("middle retained root", false, |state: &mut ZkAssetState| {
            let middle = state.root_history.len() / 2;
            state.root_history[middle][0] ^= 0x80;
        }),
        ("last retained root", false, |state: &mut ZkAssetState| {
            let last = state.root_history.len() - 1;
            state.root_history[last][0] ^= 0x80;
        }),
        (
            "duplicated retained root",
            false,
            |state: &mut ZkAssetState| {
                state.root_history[0] = state.root_history[1];
            },
        ),
        (
            "history without its oldest root",
            true,
            |state: &mut ZkAssetState| {
                state.root_history.remove(0);
            },
        ),
        (
            "history with a repeated older root",
            false,
            |state: &mut ZkAssetState| {
                let oldest = state.root_history[0];
                state.root_history.insert(0, oldest);
            },
        ),
        (
            "history longer than the tree",
            false,
            |state: &mut ZkAssetState| {
                while state.root_history.len() <= state.commitments.len() {
                    state.root_history.insert(0, state.persisted_root);
                }
            },
        ),
        ("empty history", false, |state: &mut ZkAssetState| {
            state.root_history.clear();
        }),
        ("current root", false, |state: &mut ZkAssetState| {
            state.persisted_root[0] ^= 1;
        }),
        ("frontier slot", false, |state: &mut ZkAssetState| {
            let slot = state
                .tree_frontier
                .iter_mut()
                .flatten()
                .next()
                .expect("non-empty tree frontier");
            slot[0] ^= 1;
        }),
        (
            "zero first commitment",
            false,
            |state: &mut ZkAssetState| {
                state.commitments[0] = [0; 32];
            },
        ),
        (
            "noncanonical last commitment",
            false,
            |state: &mut ZkAssetState| {
                let last = state.commitments.len() - 1;
                state.commitments[last] = [0xFF; 32];
            },
        ),
        (
            "replaced middle commitment",
            false,
            |state: &mut ZkAssetState| {
                let middle = state.commitments.len() / 2;
                state.commitments[middle] = [7; 32];
            },
        ),
        ("extra commitment", false, |state: &mut ZkAssetState| {
            state.commitments.push([7; 32]);
        }),
        (
            "first checkpoint root",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[0].root[0] ^= 0x80;
            },
        ),
        (
            "middle checkpoint root",
            false,
            |state: &mut ZkAssetState| {
                let middle = state.frontier_checkpoints.len() / 2;
                state.frontier_checkpoints[middle].root[0] ^= 0x80;
            },
        ),
        ("last checkpoint root", false, |state: &mut ZkAssetState| {
            let last = state.frontier_checkpoints.len() - 1;
            state.frontier_checkpoints[last].root[0] ^= 0x80;
        }),
        (
            "checkpoint root of the next checkpoint",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[1].root = state.frontier_checkpoints[2].root;
            },
        ),
        (
            "checkpoint moved to the next checkpoint",
            true,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[1].commitment_count =
                    state.frontier_checkpoints[2].commitment_count;
                state.frontier_checkpoints[1].root = state.frontier_checkpoints[2].root;
            },
        ),
        (
            "checkpoint count off by one",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[1].commitment_count += 1;
            },
        ),
        (
            "zero-count checkpoint with a non-empty root",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[0].root = state.persisted_root;
            },
        ),
        (
            "repeated checkpoint height",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[2].height = state.frontier_checkpoints[1].height;
            },
        ),
        (
            "decreasing checkpoint count",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[2].commitment_count =
                    state.frontier_checkpoints[1].commitment_count - 1;
            },
        ),
        (
            "checkpoint count past the tree",
            false,
            |state: &mut ZkAssetState| {
                state.frontier_checkpoints[1].commitment_count = state.commitments.len() as u64 + 1;
            },
        ),
        (
            "last checkpoint count past the tree",
            false,
            |state: &mut ZkAssetState| {
                let last = state.frontier_checkpoints.len() - 1;
                state.frontier_checkpoints[last].commitment_count = u64::MAX;
            },
        ),
        ("dropped checkpoints", true, |state: &mut ZkAssetState| {
            state.frontier_checkpoints.drain(..2);
        }),
        ("no checkpoints", true, |state: &mut ZkAssetState| {
            state.frontier_checkpoints.clear();
        }),
    ];
    // Full history; history inside the last checkpoint interval; one checkpoint per commitment.
    for (count, history_cap, checkpoint_every) in [(9, 64, 3), (12, 3, 4), (9, 2, 1)] {
        let base = integrity_fixture(count, history_cap, checkpoint_every);
        for (name, stays_valid, corrupt) in corruptions {
            let mut state = base.clone();
            corrupt(&mut state);
            let shape =
                format!("{name}: {count} commitments, cap {history_cap}, every {checkpoint_every}");
            let reference = validate_tree_integrity_reference(&state);
            assert_eq!(reference.is_ok(), stays_valid, "{shape}: {reference:?}");
            assert_eq!(state.validate_tree_integrity(), reference, "{shape}");
        }
    }
}
#[test]
fn tree_integrity_computes_only_the_compared_prefix_roots() {
    // Checkpoints at 0, 25, 50, 75 and 100 commitments; the last four roots retained.
    let state = integrity_fixture(100, 4, 25);
    assert_eq!(
        state.compared_prefix_lengths(),
        vec![25, 50, 75, 97, 98, 99, 100]
    );
    assert_eq!(state.validate_tree_integrity(), Ok(()));
    assert_eq!(
        state.validate_tree_integrity(),
        validate_tree_integrity_reference(&state)
    );
    // A checkpoint count past the tree is rejected before any root is compared.
    let mut outside = state.clone();
    outside.frontier_checkpoints[1].commitment_count = u64::MAX;
    assert_eq!(
        outside.compared_prefix_lengths(),
        vec![50, 75, 97, 98, 99, 100]
    );
    assert_eq!(
        outside.validate_tree_integrity(),
        validate_tree_integrity_reference(&outside)
    );
    // A fully retained history needs every prefix root; an empty tree needs none.
    assert_eq!(
        integrity_fixture(10, 64, 3).compared_prefix_lengths(),
        (1..=10).collect::<Vec<_>>()
    );
    assert!(
        integrity_fixture(0, 1, 1)
            .compared_prefix_lengths()
            .is_empty()
    );
}
