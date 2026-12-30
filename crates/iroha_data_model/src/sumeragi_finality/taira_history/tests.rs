//! Public Taira decisions from the offline adoption exporter.
use super::*;
use crate::sumeragi_finality::pq::{SumeragiPqVerifierV1, TAIRA_CHAIN_ID_V1};

pub(super) fn proof(height: u64) -> SumeragiFinalityProof {
    let bytes = crate::archive_fixture::proof(height);
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn pinned_original_verifies_signer_configuration_and_rejects_gaps() {
    let first = proof(1);
    let origin = TairaOriginV1::authenticate(&first).unwrap();
    assert_eq!(
        origin.authority(),
        &TairaOriginV1::pinned_authority().unwrap()
    );
    assert_eq!(origin.proposal().len(), 89625);
    assert_eq!(origin.initial_epoch().mode, ConsensusMode::Npos);
    assert_eq!(
        origin.signing_policy().unwrap().allowed_algorithms(),
        &[
            Algorithm::Ed25519,
            Algorithm::Secp256k1,
            Algorithm::BlsNormal
        ]
    );
    let fee = origin.fee_policy().unwrap();
    assert_eq!(
        fee.fee_sink_account_id,
        fee.sponsor_vault_custody_account_id
    );
    assert_eq!(fee.per_gas_unit_fee.to_string(), "0.00005");
    let lanes = origin.lane_policy().unwrap();
    assert_eq!(
        lanes
            .fixed
            .iter()
            .map(|fixed| (fixed.lane.as_u32(), fixed.committee.len()))
            .collect::<Vec<_>>(),
        (1..=7).map(|lane| (lane, 4)).collect::<Vec<_>>()
    );
    assert!(lanes.autoscale.is_none());
    origin.config_fingerprint().unwrap();
    let mut history = origin.into_history();
    let initial = history.tip();
    assert!(history.advance(&proof(3)).is_err());
    assert!(history.advance(&first).is_err());
    let mut changed = proof(2);
    same_archived_execution(&changed, &changed.block_wire).unwrap();
    assert!(same_archived_execution(&changed, &proof(3).block_wire).is_err());
    changed.committee.swap(0, 1);
    assert!(history.advance(&changed).is_err());
    let mut corrupt = proof(2);
    *corrupt.block_wire.last_mut().unwrap() ^= 1;
    assert!(history.advance(&corrupt).is_err());
    assert_eq!(history.tip(), initial);
    assert_eq!(
        history.advance_with_commitment(&proof(2)).unwrap().height,
        2
    );
    history.advance(&proof(3)).unwrap();
    assert_eq!(history.tip().0, 3);
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn source_anchor_binds_verified_archive_edge_and_finalizing_committee() {
    let genesis = proof(1);
    let origin = TairaOriginV1::authenticate(&genesis).unwrap();
    let mut history = origin.clone().into_history();
    let mut reference = origin.into_history();
    for height in [2, 3] {
        let edge = proof(height);
        // The proof, rather than a deserializable assertion of the result,
        // is what a receiver must transport and authenticate again.
        let bytes = norito::encode_canonical(&edge).unwrap();
        let decoded: SumeragiFinalityProof = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .unwrap();
        assert_eq!(edge, decoded);
        let anchor = history.advance_with_source_anchor(&decoded).unwrap();
        let commitment = reference.advance_with_commitment(&edge).unwrap();
        assert_eq!(anchor.commitment(), &commitment);
        assert_eq!(
            anchor.network_id(),
            NetworkId::from_genesis_hash(genesis.block_header.hash())
        );
        assert_eq!(anchor.genesis_hash(), genesis.block_header.hash());
        assert_eq!(anchor.header(), edge.block_header);
        assert_eq!(
            anchor.header().prev_block_hash(),
            Some(proof(height - 1).block_header.hash())
        );
        assert_eq!(anchor.block_hash(), edge.block_header.hash());
        assert_eq!(
            (anchor.height(), anchor.core_hash(), anchor.result()),
            reference.tip()
        );
        assert_eq!(history.tip(), reference.tip());
        assert_eq!(anchor.committee().len(), edge.committee.len());
        for (member, signer) in anchor.committee().iter().zip(&edge.committee) {
            assert_eq!(member.validator.public_key(), &signer.public_key);
            assert_eq!(member.proof_of_possession, signer.proof_of_possession);
            assert_eq!(
                signer.public_key.try_algorithm().unwrap(),
                Algorithm::BlsNormal
            );
        }
        let execution = &commitment.execution;
        assert_eq!(
            anchor.parent_world_state_root(),
            execution.parent_world_state_root
        );
        assert_eq!(anchor.world_state_root(), execution.world_state_root);
        assert_eq!(anchor.parent_state_root(), execution.parent_state_root);
        assert_eq!(anchor.post_state_root(), execution.post_state_root);
    }
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn a_test_committee_changes_only_whom_the_tip_authorizes() {
    let mut walk = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    let certified = walk.advance_with_commitment(&proof(2)).unwrap().schedule;
    let mut other = certified.clone();
    let crate::sumeragi_finality::ScheduledSlot::Ready(next) = &mut other.next else {
        panic!("height 3 is scheduled");
    };
    next.epoch.leader_seed[0] ^= 1;
    let mut replaced = walk.clone().with_test_committee_for_tests(other);
    assert_eq!(replaced.tip(), walk.tip());
    assert!(replaced.advance(&proof(3)).is_err());
    assert_eq!(replaced.tip(), walk.tip());
    let mut restored = replaced.with_test_committee_for_tests(certified);
    restored.advance(&proof(3)).unwrap();
}

/// `schedule` with another leader seed in its epoch. It is valid in itself.
pub(super) fn reseeded(mut schedule: ScheduleOutcome) -> ScheduleOutcome {
    schedule.current.leader_seed[0] ^= 1;
    for slot in [&mut schedule.next, &mut schedule.after_next] {
        let ScheduledSlot::Ready(slot) = slot else {
            panic!("the epoch goes on");
        };
        slot.epoch.leader_seed[0] ^= 1;
    }
    schedule.validate().unwrap();
    schedule
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_test_schedule_changes_only_the_schedule_of_the_source_anchor_before_the_named_block() {
    let mut walk = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    let original = walk.advance_with_source_anchor(&proof(2)).unwrap();
    let certified = &original.commitment().schedule;
    let other = reseeded(certified.clone());
    // No block has this result, so no other test of this process sees the entry.
    let named = *b"a result of this test alone.....";
    TairaHistoryV1::use_test_committee_before_archived(named, other.clone());
    let changed = original.clone().with_test_schedule_for_tests(&named);
    assert_eq!(changed.commitment().schedule, other);
    // Another result, and a block that is not the one before.
    let unnamed = original
        .clone()
        .with_test_schedule_for_tests(b"no test names this result.......");
    assert_eq!(&unnamed.commitment().schedule, certified);
    let mut later = walk.clone();
    let later = later.advance_with_source_anchor(&proof(3)).unwrap();
    assert_eq!(
        later
            .clone()
            .with_test_schedule_for_tests(&named)
            .commitment(),
        later.commitment()
    );
    assert_ne!(
        changed.commitment().schedule,
        original.commitment().schedule
    );
    assert_eq!(
        changed.commitment().execution,
        original.commitment().execution
    );
    assert_eq!(changed.header(), original.header());
    assert_eq!(changed.core_header(), original.core_header());
    assert_eq!(
        (changed.height(), changed.core_hash(), changed.result()),
        walk.tip()
    );
    assert_eq!(
        changed.archive_certificate().commit_qc(),
        original.archive_certificate().commit_qc()
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn source_anchor_rejects_genesis_gaps_wrong_roster_and_replayed_edge_without_advancing() {
    let mut history = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    let initial = history.tip();
    let mut swapped = proof(2);
    swapped.committee.swap(0, 1);
    let mut missing_pop = proof(2);
    missing_pop.committee[0].proof_of_possession.clear();
    let mut corrupt = proof(2);
    *corrupt.block_wire.last_mut().unwrap() ^= 1;
    for refused in [proof(1), proof(3), swapped, missing_pop, corrupt] {
        assert!(history.advance_with_source_anchor(&refused).is_err());
        assert_eq!(history.tip(), initial);
    }
    history.advance_with_source_anchor(&proof(2)).unwrap();
    let accepted = history.tip();
    assert!(history.advance_with_source_anchor(&proof(2)).is_err());
    assert_eq!(history.tip(), accepted);
    history.advance(&proof(3)).unwrap();
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn archive_never_yields_a_stock_authorization() {
    let first = proof(1);
    let mut roster = first.committee.clone();
    let keys: Vec<_> = (1_u8..=4)
        .map(|seed| {
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa)
                .unwrap()
                .public_key()
                .clone()
        })
        .collect();
    let network = NetworkId::from_genesis_hash(first.block_header.hash());
    let second = proof(2);
    let third = proof(3);
    let mut history = TairaOriginV1::authenticate(&first).unwrap().into_history();
    history.advance(&second).unwrap();
    history.advance(&third).unwrap();
    let encoding = TairaEncodingBoundaryV1 {
        network,
        foundation_height: 2,
        foundation_block: second.block_header.hash(),
        last_archived: 3,
        archived_block: third.block_header.hash(),
        archived_result: history.tip().2,
        // Stand-in pin for the next (full-body) block, absent from this archive.
        current_block: proof(31).block_header.hash(),
        current_result: [4; 32],
    };
    let create = |members, pins| {
        SumeragiPqVerifierV1::new_taira_archive(
            &first,
            network,
            TAIRA_CHAIN_ID_V1,
            members,
            pins,
            (28800, [1; 32]),
            keys.clone(),
        )
    };
    roster.swap(1, 2);
    assert!(create(roster, encoding).is_err());
    for last_archived in [28799, 28800, 28801] {
        assert!(
            create(
                first.committee.clone(),
                TairaEncodingBoundaryV1 {
                    last_archived,
                    ..encoding
                }
            )
            .is_err()
        );
    }
    let mut wrong = encoding;
    wrong.foundation_block = first.block_header.hash();
    let mut other = create(first.committee.clone(), wrong).unwrap();
    other.verify_genesis(&first).unwrap();
    assert!(other.verify_taira_archive_step(&second).is_err());
    assert_eq!(other.authenticated_height(), Some(1));
    for alter in [true, false] {
        let mut wrong = encoding;
        if alter {
            wrong.archived_result[0] ^= 1;
        } else {
            wrong.archived_block = first.block_header.hash();
        }
        let mut other = create(first.committee.clone(), wrong).unwrap();
        other.verify_genesis(&first).unwrap();
        other.verify_taira_archive_step(&second).unwrap();
        assert!(other.verify_taira_archive_step(&third).is_err());
        assert_eq!(other.authenticated_height(), Some(2));
    }
    let mut verifier = create(first.committee.clone(), encoding).unwrap();
    assert!(verifier.verify_taira_archive_step(&second).is_err());
    verifier.verify_genesis(&first).unwrap();
    assert!(verifier.verify_genesis(&first).is_err());
    assert!(verifier.verify(&second, None, &[]).is_err());
    assert!(verifier.verify(&second, Some(&keys), &[]).is_err());
    assert!(verifier.challenge(&second, None).is_err());
    verifier.verify_taira_archive_step(&second).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(2));
    assert!(verifier.taira_archive_decision().is_some());
    assert!(verifier.tip_digest().is_none());
    assert!(verifier.verify_retained_tip(&second).is_err());
    assert!(verifier.require_taira_mldsa_execution().is_err());
    assert!(verifier.require_native_mldsa_without_bls_beacon().is_err());
    assert_eq!(verifier.taira_encoding_boundary(), Some(&encoding));
    assert!(verifier.uses_taira_archive(3));
    verifier.verify_taira_archive_step(&third).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(3));
    assert_eq!(
        verifier.taira_archive_decision().unwrap().1,
        encoding.archived_result
    );
    assert!(!verifier.uses_taira_archive(4));
    assert!(verifier.verify_taira_archive_step(&proof(31)).is_err());
    assert!(!verifier.uses_taira_archive(28799));
    assert!(!verifier.uses_taira_archive(28800));
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn restored_lane_proposal_matches_its_actual_commit_only() {
    let merged = proof(31);
    let mut image = Image::read(&merged).unwrap();
    let projection = image.merged.take().expect("original merged payload");
    assert!(image.check(&merged).is_err());
    image.merged = Some(projection);
    let (decision, _, _) = image.check(&merged).unwrap();
    assert_eq!(decision.block_hash, merged.block_header.hash());
    let mut history = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    assert!(history.advance(&merged).is_err());
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn startup_header_cursor_descends_both_original_chains_only_after_success() {
    let genesis = proof(1);
    let origin = TairaOriginV1::authenticate(&genesis).unwrap();
    let instance = origin.instance();
    let mut history = origin.into_history();
    let parent = history.advance_with_source_anchor(&proof(2)).unwrap();
    let tip = history.advance_with_source_anchor(&proof(3)).unwrap();
    let mut cursor = tip.header_cursor();
    assert!(cursor.read_previous(&proof(2)).is_err());
    let mut corrupt = proof(3);
    *corrupt.block_wire.last_mut().unwrap() ^= 1;
    assert!(cursor.read_previous(&corrupt).is_err());
    let third = cursor.read_previous(&proof(3)).unwrap();
    assert_eq!(third.instance, instance);
    assert_eq!(third.height, 3);
    assert_eq!(third.parent_hash.0, parent.core_hash());
    assert_eq!(third.parent_result.0, parent.result());
    assert!(cursor.read_previous(&proof(3)).is_err());
    let mut wrong = proof(2);
    wrong.committee.swap(0, 1);
    assert!(cursor.read_previous(&wrong).is_err());
    let second = cursor.read_previous(&proof(2)).unwrap();
    assert_eq!((second.instance, second.height), (instance, 2));
    assert!(cursor.read_previous(&genesis).is_err());
}

/// A wallet or service that reads a transaction out of an old proof's `block_wire` cannot use this
/// data model for it. The archive reader authenticates the same bytes without decoding them.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_ordinary_block_decoder_refuses_every_original_block() {
    for height in [1, 2, 3, 31] {
        let original = proof(height);
        assert!(!original.block_wire.is_empty());
        assert!(
            crate::block::decode_framed_signed_block(&original.block_wire).is_err(),
            "original block {height} decoded as a current block"
        );
    }
}

/// What a client needs from the original block 1 to build its trust root: signer, validators and
/// signed parameters. It has to take them from this reader, because the ordinary block decoder
/// refuses the same bytes.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_client_builds_its_root_from_block_one_without_decoding_it() {
    let first = proof(1);
    assert!(crate::block::decode_framed_signed_block(&first.block_wire).is_err());
    let origin = TairaOriginV1::authenticate(&first).unwrap();
    assert_eq!(
        origin.authority(),
        &GENESIS_KEY.parse::<PublicKey>().unwrap()
    );
    assert_eq!(origin.validators().len(), 4);
    assert_eq!(origin.validators(), first.committee.as_slice());
    assert_eq!(origin.header().hash(), first.block_header.hash());
    origin.handshake().unwrap();
    origin.config_fingerprint().unwrap();
}

#[test]
fn original_signer_pin_has_the_canonical_public_key_bytes() {
    let key = TairaOriginV1::pinned_authority().unwrap();
    assert_eq!(key.algorithm(), Algorithm::Ed25519);
    assert_eq!(key.to_string(), GENESIS_KEY);
}
