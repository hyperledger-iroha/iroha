use super::*;
use crate::{
    snapshot::{
        checkpoint_capture::tests::chain, taira_offline_resources, taira_snapshot_needs,
        validate_taira_snapshot_resources,
    },
    state::native_execution_tip::taira_fixture::AdoptedTairaStore,
};
use iroha_config::parameters::defaults::snapshot::MAX_PAYLOAD_BYTES;
use iroha_crypto::Hash;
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
    let raw = original_manifest(
        boundary.network,
        boundary.last_archived,
        boundary.archived_block,
        196_813_393,
    )
    .unwrap();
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
fn taira_snapshot_length_follows_the_reader_up_to_four_gib() {
    let gib = 1_usize << 30;
    assert_eq!(MAX_PAYLOAD_BYTES.get(), gib);
    for (reader, allowed) in [
        (1, 1),
        (gib, gib),
        (gib + 1, gib + 1),
        (4 * gib, 4 * gib),
        (4 * gib + 1, 4 * gib),
        (usize::MAX, 4 * gib),
    ] {
        let reader = NonZeroUsize::new(reader).unwrap();
        assert_eq!(taira_snapshot_maximum(reader), allowed);
    }
    assert_eq!(
        [0, 1, gib, gib + 1, 4 * gib, 4 * gib + 1].map(source_length),
        [false, true, true, true, true, false]
    );
}

#[test]
fn taira_snapshot_needs_are_the_exact_limits_of_a_reader() {
    let mut chain = chain();
    chain.commit(Vec::new());
    let captured = CapturedStateSnapshot::capture(chain.state()).unwrap();
    let bytes = captured.json.as_bytes();
    let limit = |value| NonZeroUsize::new(value).unwrap();
    let needs = taira_snapshot_needs(bytes, NonZeroUsize::MAX, taira_offline_resources()).unwrap();
    assert_eq!(needs.payload_bytes, bytes.len());
    let exact = SnapshotResourcePolicy {
        max_decode_items: limit(needs.decode_items),
        max_transient_bytes: limit(needs.transient_bytes),
        ..SnapshotResourcePolicy::default()
    };
    let takes = |maximum, policy| validate_taira_snapshot_resources(bytes, limit(maximum), policy);
    assert!(takes(bytes.len(), exact));
    // One less in any of the three is a refusal, and the node at its start decides the same.
    assert!(!takes(bytes.len() - 1, exact));
    for short in [
        SnapshotResourcePolicy {
            max_decode_items: limit(needs.decode_items - 1),
            ..exact
        },
        SnapshotResourcePolicy {
            max_transient_bytes: limit(needs.transient_bytes - 1),
            ..exact
        },
    ] {
        assert!(!takes(bytes.len(), short));
        assert_eq!(
            checked_geometry(&captured, short).err(),
            Some(Error::Capture)
        );
    }
    checked_geometry(&captured, exact).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn taira_rehearsal_counts_the_text_that_capture_writes() {
    let store = AdoptedTairaStore::new(2, 1);
    let state = store.state();
    let captured = CapturedStateSnapshot::capture(state).unwrap();
    let bytes = captured.json.as_bytes();
    let counted = taira_snapshot_needs(bytes, NonZeroUsize::MAX, taira_offline_resources());
    let needs = rehearse(state, NonZeroUsize::MAX, taira_offline_resources()).unwrap();
    assert_eq!(Some(needs), counted);
    assert_eq!(needs.payload_bytes, bytes.len());

    // The seat's own limits decide as in `capture`, because both call `write`.
    let limit = |value| NonZeroUsize::new(value).unwrap();
    let exact = SnapshotResourcePolicy {
        max_decode_items: limit(needs.decode_items),
        max_transient_bytes: limit(needs.transient_bytes),
        ..SnapshotResourcePolicy::default()
    };
    assert_eq!(rehearse(state, NonZeroUsize::MAX, exact), Ok(needs));
    let written = write(state, NonZeroUsize::MAX, exact).unwrap();
    assert!(written.snapshot.json == captured.json);
    let short = SnapshotResourcePolicy {
        max_transient_bytes: limit(needs.transient_bytes - 1),
        ..exact
    };
    for (maximum, policy) in [
        (NonZeroUsize::MAX, short),
        (limit(needs.payload_bytes - 1), exact),
    ] {
        assert_eq!(rehearse(state, maximum, policy), Err(Error::Capture));
    }

    // The State of another network is no State at A, however good its text is.
    let other = chain();
    write(
        other.state(),
        NonZeroUsize::MAX,
        SnapshotResourcePolicy::default(),
    )
    .unwrap();
    assert_eq!(
        rehearse(
            other.state(),
            NonZeroUsize::MAX,
            SnapshotResourcePolicy::default()
        ),
        Err(Error::Inputs)
    );
}

#[cfg(feature = "taira-cut")]
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn taira_source_signatures_name_the_first_wrong_seat() {
    use crate::{
        kura::taira_fixture::ArchiveFixture,
        sumeragi::certified_chain::taira_suffix_fixture::SuffixAuthor,
    };
    use iroha_crypto::{Algorithm, KeyPair};

    // The keys of the original committee are not here. So keys of this test sign A again.
    let archive = ArchiveFixture::new();
    let real = archive.anchor();
    let key = |seed: u8| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
    let keys: Vec<_> = (0x9D..=0xA0).map(key).collect();
    let (resigned, before) =
        SuffixAuthor::resign_archived(archive.proof(real.height()), real, keys.clone(), 1_000);
    let mut walk = archive.origin().clone().into_history();
    for height in 2..real.height() {
        walk.advance(archive.proof(height)).unwrap();
    }
    let anchor = walk
        .with_test_committee_for_tests(before)
        .advance_with_source_anchor(&resigned)
        .unwrap();

    let (length, sha256) = (196_813_393_usize, [7; 32]);
    let manifest = original_manifest(
        anchor.network_id(),
        anchor.height(),
        anchor.block_hash(),
        length.try_into().unwrap(),
    )
    .unwrap();
    let digest = snapshot_bundle_auth_digest(&sha256, &manifest);
    let sign = |key: &KeyPair| -> [u8; 96] {
        let signature = Signature::new(key.private_key(), &digest);
        signature.payload().try_into().unwrap()
    };
    let mut good = [[0; 96]; 4];
    for (signature, member) in good.iter_mut().zip(anchor.committee()) {
        let own = member.validator.public_key();
        *signature = sign(keys.iter().find(|key| key.public_key() == own).unwrap());
    }
    let verify = |signatures| verify_source_signatures(&anchor, length, sha256, &signatures);
    let wrong = |seat| Err(Error::SourceSignature { seat });
    assert_eq!(verify(good), Ok(()));

    let foreign = sign(&key(0xA1));
    for index in 0..4 {
        let mut damaged = good;
        damaged[index][95] ^= 1;
        assert_eq!(verify(damaged), wrong(index + 1));
        let mut replaced = good;
        replaced[index] = foreign;
        assert_eq!(verify(replaced), wrong(index + 1));
    }
    let mut swapped = good;
    swapped.swap(1, 3);
    assert_eq!(verify(swapped), wrong(2));

    // Good signatures of another snapshot, and those of another committee for the same block.
    for (length, sha256) in [(length + 1, sha256), (length, [8; 32])] {
        assert_eq!(
            verify_source_signatures(&anchor, length, sha256, &good),
            wrong(1)
        );
    }
    assert_eq!(anchor.block_hash(), real.block_hash());
    assert_ne!(anchor.committee(), real.committee());
    assert!(verify_source_signatures(real, length, sha256, &good).is_err());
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
