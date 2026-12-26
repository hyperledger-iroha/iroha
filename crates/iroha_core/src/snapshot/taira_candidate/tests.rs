use super::*;
use crate::snapshot::checkpoint_capture::tests::chain;
use iroha_crypto::Hash;
use iroha_data_model::NetworkId;
use iroha_fs::{OwnerDirectory, PublishMode};

fn block(raw: [u8; 32]) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::from_marked_bytes(raw).unwrap())
}

fn pins() -> TairaEncodingBoundaryV1 {
    TairaEncodingBoundaryV1 {
        network: NetworkId::from_genesis_hash(block(TAIRA_NETWORK_ID_V1)),
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: block(FOUNDATION_BLOCK),
        last_archived: 22_397,
        archived_block: block(
            hex::decode("748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239")
                .unwrap()
                .try_into()
                .unwrap(),
        ),
        archived_result: [9; 32],
        current_block: block([3; 32]),
        current_result: [4; 32],
    }
}

#[test]
fn taira_candidate_binds_origin_foundation_and_original_manifest() {
    let mut boundary = pins();
    check_pins(&boundary).unwrap();
    // Recorded public four-seat Taira manifest from the independent source checker.
    let raw = original_manifest(&boundary, 196_813_393).unwrap();
    assert_eq!(raw.len(), 160);
    assert_eq!(
        hex::encode(Sha256::digest(&raw)),
        "f1fe78ad1e7ddd4b89f37fe768a4cdfcccd7329f784e7790769218e98e1f3157"
    );
    boundary.foundation_height += 1;
    assert_eq!(check_pins(&boundary), Err(Error::Inputs));
    boundary = pins();
    boundary.foundation_block = block([7; 32]);
    assert_eq!(check_pins(&boundary), Err(Error::Inputs));
    boundary = pins();
    boundary.last_archived = u64::MAX;
    assert_eq!(check_pins(&boundary), Err(Error::Inputs));
}

#[test]
fn taira_candidate_requires_distinct_complete_private_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let home = OwnerDirectory::open(temp.path()).unwrap();
    let old = home.create_private_child("old").unwrap();
    let new = home.create_private_child("new").unwrap();
    assert_eq!(check_directories(&old, &old), Err(Error::Inputs));
    check_directories(&old, &new).unwrap();
    assert_eq!(read(&old, 1, Error::Source).err(), Some(Error::Source));
    assert_eq!(
        read(&new, 2, Error::Successors).err(),
        Some(Error::Successors)
    );
    new.write_atomic("INCOMPLETE", b"1", PublishMode::CreateNew)
        .unwrap();
    assert_eq!(check_directories(&old, &new), Err(Error::Inputs));
}

#[test]
fn taira_candidate_bounded_encoder_matches_original_and_refuses_changed_bytes() {
    let mut chain = chain();
    chain.commit(Vec::new());
    let state = chain.state();
    let original = CapturedStateSnapshot::capture(state).unwrap();
    let mut candidate = encoding::bounded(state, MAX_PAYLOAD_BYTES.get()).unwrap();
    assert!(
        candidate.json == original.json,
        "bounded candidate encoding differs"
    );
    checked_geometry(&candidate, SnapshotResourcePolicy::default()).unwrap();
    assert!(encoding::bounded(state, 16).is_err());
    candidate.json.push(' ');
    assert_eq!(
        checked_geometry(&candidate, SnapshotResourcePolicy::default()).err(),
        Some(Error::Capture)
    );
    let mut policy = SnapshotResourcePolicy::default();
    policy.max_decode_items = NonZeroUsize::MIN;
    assert_eq!(
        checked_geometry(&original, policy).err(),
        Some(Error::Capture)
    );
}

#[test]
fn taira_candidate_requires_exact_native_execution_and_cold_publication() {
    let mut chain = chain();
    chain.commit(Vec::new());
    let executed = chain.committed(2);
    let header = executed.block().header();
    let state = chain.state();
    let snapshot = encoding::bounded(state, MAX_PAYLOAD_BYTES.get()).unwrap();
    let tip = snapshot.identity.native_tip.unwrap();
    let previous = snapshot.identity.native_tip_undo.unwrap().unwrap();
    check_tip(tip, header, executed.core_hash().0, executed.result().0).unwrap();
    assert_eq!(
        check_tip(
            previous,
            header,
            executed.core_hash().0,
            executed.result().0
        ),
        Err(Error::Successors)
    );
    assert_eq!(
        check_tip(tip, header, [0; 32], executed.result().0),
        Err(Error::Successors)
    );
    let roots = &executed.commitment().execution;
    let parent = roots.parent_world_state_root;
    let execution = roots.world_state_root;
    let verify =
        |before, after| state.verify_taira_candidate_roots(previous, tip, header, before, after);
    let published = verify(parent, execution).unwrap();
    assert!(verify(KeyedStateRoot([0; 32]), execution).is_err());
    assert!(verify(parent, KeyedStateRoot([0; 32])).is_err());
    drop(executed);
    chain.commit(Vec::new());
    assert_eq!(
        published,
        chain
            .committed(3)
            .commitment()
            .execution
            .parent_world_state_root
    );
    assert!(
        chain
            .state()
            .verify_taira_candidate_roots(previous, tip, header, parent, execution)
            .is_err()
    );
}
