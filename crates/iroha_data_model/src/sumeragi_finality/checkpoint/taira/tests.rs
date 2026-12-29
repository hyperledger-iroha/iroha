//! Ordinary networks keep their checkpoint bytes, and a claimed Taira network needs its root.

use super::*;
use crate::sumeragi_finality::test_fixtures::taira_cut::{
    LAST_ARCHIVED, OPENING, SETTLING, TairaCutFixture,
};
use sha2::{Digest as _, Sha256};

// Stored exporter output of an ordinary network, written before the Taira root existed.
const ORDINARY: [(&[u8], [u8; 32], u64); 3] = [
    (
        include_bytes!(
            "../../../../../../fixtures/sumeragi/native-finality/genesis-checkpoint.nrt"
        ),
        hex_literal::hex!("45ecfbae99a55914f11c1c05a603d5811d56366bb6060195d5199f8908c21278"),
        1,
    ),
    (
        include_bytes!(
            "../../../../../../fixtures/sumeragi/native-finality/height-2-checkpoint.nrt"
        ),
        hex_literal::hex!("77c8bfa2db99641d22fbb3ffcb0d4753addbd96f51c62257e1f1a42da0594983"),
        2,
    ),
    (
        include_bytes!(
            "../../../../../../fixtures/sumeragi/native-finality/advance/height-4-checkpoint.nrt"
        ),
        hex_literal::hex!("b9731c766fbdd4324e5ba09d492d14ed2a03713703ca287406d8437bdd6016bd"),
        4,
    ),
];

fn taira() -> NetworkId {
    let bytes = crate::archive_fixture::proof(1);
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap();
    let network = NetworkId::from_genesis_hash(proof.block_header.hash());
    assert_eq!(network.as_bytes(), &pq::TAIRA_NETWORK_ID_V1);
    network
}

#[test]
fn an_ordinary_checkpoint_keeps_its_exact_bytes_through_import_and_export() {
    for (bytes, digest, height) in ORDINARY {
        assert_eq!(<[u8; 32]>::from(Sha256::digest(bytes)), digest);
        let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(bytes).unwrap();
        assert!(!checkpoint.is_original_taira());
        assert_eq!(checkpoint.window_base().unwrap(), 1);
        assert_eq!(checkpoint.height(), height);
        assert_eq!(checkpoint.encode_canonical().unwrap(), bytes);
        let verifier = SumeragiFinalityVerifier::from_trusted_checkpoint(
            &checkpoint,
            &checkpoint.network_id(),
            checkpoint.chain_id(),
        )
        .unwrap();
        assert!(matches!(verifier.genesis, GenesisOrigin::Current { .. }));
        let exported = verifier.export_checkpoint(checkpoint.tip()).unwrap();
        assert_eq!(exported.encode_canonical().unwrap(), bytes);
    }
}

#[test]
fn a_checkpoint_that_only_claims_the_original_network_is_refused() {
    // The forged claim needs only the network identifier, never a real proof.
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::from_marked_bytes(pq::TAIRA_NETWORK_ID_V1).unwrap(),
    ));
    for (bytes, _, _) in ORDINARY {
        let ordinary = SumeragiFinalityCheckpoint::decode_canonical(bytes).unwrap();
        // The selected network alone changes nothing about an ordinary checkpoint.
        assert!(
            SumeragiFinalityVerifier::from_trusted_checkpoint(
                &ordinary,
                &network,
                ordinary.chain_id(),
            )
            .is_err()
        );
        let mut claimed = ordinary;
        claimed.network_id = network;
        for chain in [claimed.chain_id.clone(), pq::TAIRA_CHAIN_ID_V1.to_owned()] {
            claimed.chain_id = chain;
            assert!(claimed.window_base().is_err());
            assert!(claimed.encode_canonical().is_err());
            assert!(
                SumeragiFinalityVerifier::from_trusted_checkpoint(
                    &claimed,
                    &network,
                    claimed.chain_id(),
                )
                .is_err()
            );
            let bytes = norito::encode_canonical(&claimed).unwrap();
            assert!(SumeragiFinalityCheckpoint::decode_canonical(&bytes).is_err());
        }
    }
}

#[test]
fn a_window_starts_at_its_base() {
    for (height, base, length) in [
        (0, 1, 0),
        (1, 1, 1),
        (2, 1, 2),
        (3, 1, 3),
        (u64::MAX, 1, 3),
        (3, 3, 1),
        (4, 3, 2),
        (5, 3, 3),
        (6, 3, 3),
        (2, 3, 0),
    ] {
        assert_eq!(window_len(height, base), length, "{height} from {base}");
    }
}

type Loaded = Result<(SumeragiFinalityVerifier, VerifiedSumeragiBlock), FinalityReadError>;

/// What a client does with a shipped file. `boundary` is what its release pins.
fn load(
    checkpoint: &SumeragiFinalityCheckpoint,
    boundary: Option<&TairaEncodingBoundaryV1>,
) -> Loaded {
    let bytes = checkpoint.encode_canonical()?;
    let decoded = SumeragiFinalityCheckpoint::decode_canonical(&bytes)?;
    assert_eq!(&decoded, checkpoint);
    SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &decoded,
        &taira(),
        pq::TAIRA_CHAIN_ID_V1,
        boundary,
    )
}

fn refused(result: Loaded) -> String {
    match result {
        Ok((verifier, _)) => panic!("loaded at {:?}", verifier.authenticated_height()),
        Err(error) => error.to_string(),
    }
}

/// The attack of the review: an honest window, whose tip is so high that it does not repeat
/// the first current block, in front of the root of another cut.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_changed_root_behind_an_honest_window_is_refused_by_the_boundary_of_the_caller() {
    let tip = LAST_ARCHIVED + 4;
    let honest = TairaCutFixture::new("honest continuation", tip);
    let other = TairaCutFixture::new("another continuation", LAST_ARCHIVED + 1);
    load(&honest.checkpoint(tip), Some(honest.boundary())).unwrap();
    let mut changed = honest.checkpoint(tip);
    changed.genesis_wire = other.checkpoint(LAST_ARCHIVED + 1).genesis_wire;

    // The file agrees with itself. Whoever trusts its own boundary follows the other chain as
    // soon as a walk restarts.
    let (verifier, block) = load(&changed, Some(other.boundary())).unwrap();
    assert_eq!(block.height(), tip);
    let mut walk = verifier.into_start_verifier();
    assert!(walk.verify(honest.proof(LAST_ARCHIVED + 1)).is_err());
    walk.verify(other.proof(LAST_ARCHIVED + 1)).unwrap();

    let error = refused(load(&changed, Some(honest.boundary())));
    assert!(
        error.ends_with("than the caller expects: current_block, current_result"),
        "{error}"
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn no_entry_imports_a_taira_checkpoint_without_the_boundary_of_the_caller() {
    let fixture = TairaCutFixture::new("no boundary", LAST_ARCHIVED + 1);
    let checkpoint = fixture.checkpoint(LAST_ARCHIVED + 1);
    let (network, chain) = (taira(), pq::TAIRA_CHAIN_ID_V1);
    let never =
        |_: &SumeragiFinalityCheckpoint, _, _| -> bool { panic!("the consumer must not run") };
    for error in [
        refused(load(&checkpoint, None)),
        SumeragiFinalityVerifier::from_trusted_checkpoint(&checkpoint, &network, chain)
            .unwrap_err()
            .to_string(),
        refused(SumeragiFinalityVerifier::from_trusted_checkpoint_with_tip(
            &checkpoint,
            &network,
            chain,
        )),
        SumeragiFinalityVerifier::from_trusted_checkpoint_with_consumer(
            &checkpoint,
            &network,
            chain,
            never,
        )
        .unwrap_err()
        .to_string(),
        SumeragiFinalityVerifier::from_trusted_checkpoint_with_validation_consumer(
            &checkpoint,
            &network,
            chain,
            Some(&mut EpochValidationScope::new()),
            never,
        )
        .unwrap_err()
        .to_string(),
    ] {
        assert!(
            error.contains("requires the caller's encoding boundary"),
            "{error}"
        );
    }
    let (verifier, _) = load(&checkpoint, Some(fixture.boundary())).unwrap();
    assert_eq!(verifier.taira_encoding_boundary(), Some(fixture.boundary()));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_field_of_the_boundary_must_be_the_one_that_the_caller_expects() {
    type Change = fn(&mut TairaEncodingBoundaryV1);
    let fixture = TairaCutFixture::new("every field", LAST_ARCHIVED + 2);
    let checkpoint = fixture.checkpoint(LAST_ARCHIVED + 2);
    let changes: [(&str, Change); 8] = [
        ("network", |pins| {
            pins.network = NetworkId::from_genesis_hash(pins.archived_block);
        }),
        ("foundation_height", |pins| pins.foundation_height += 1),
        ("foundation_block", |pins| {
            pins.foundation_block = pins.archived_block;
        }),
        ("last_archived", |pins| pins.last_archived += 1),
        ("archived_block", |pins| {
            pins.archived_block = pins.current_block;
        }),
        ("archived_result", |pins| pins.archived_result[0] ^= 1),
        ("current_block", |pins| {
            pins.current_block = pins.archived_block;
        }),
        ("current_result", |pins| pins.current_result[0] ^= 1),
    ];
    for (name, change) in changes {
        let mut expected = *fixture.boundary();
        change(&mut expected);
        let error = refused(load(&checkpoint, Some(&expected)));
        assert!(error.ends_with(&format!("expects: {name}")), "{error}");
    }
}

#[test]
fn an_ordinary_network_loads_as_before_and_has_no_boundary() {
    for (bytes, _, _) in ORDINARY {
        let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(bytes).unwrap();
        let (verifier, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
            &checkpoint,
            &checkpoint.network_id(),
            checkpoint.chain_id(),
            None,
        )
        .unwrap();
        assert_eq!(tip.height(), checkpoint.height());
        assert!(verifier.taira_encoding_boundary().is_none());
        assert_eq!(
            verifier.export_checkpoint(checkpoint.tip()).unwrap(),
            checkpoint
        );
        for height in [0, 1, LAST_ARCHIVED] {
            verifier.check_readable_height(height).unwrap();
        }
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_ordinary_network_refuses_the_original_taira_boundary() {
    let fixture = TairaCutFixture::new("ordinary", LAST_ARCHIVED + 1);
    for (bytes, _, _) in ORDINARY {
        let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(bytes).unwrap();
        let error = refused(
            SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
                &checkpoint,
                &checkpoint.network_id(),
                checkpoint.chain_id(),
                Some(fixture.boundary()),
            ),
        );
        assert!(
            error.contains("only a checkpoint of the original"),
            "{error}"
        );
    }
}

/// The case of the real network: A lies in a later epoch, with an election still open.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_client_crosses_the_epoch_boundary_that_settles_an_archived_election() {
    let tip = SETTLING + 4;
    let fixture = TairaCutFixture::new("open election", tip);
    let boundary = Some(fixture.boundary());
    for height in LAST_ARCHIVED + 1..tip {
        let checkpoint = fixture.checkpoint(height);
        // The archived decision travels until the first full window behind the new committee.
        let first = checkpoint.decisions.first().unwrap().height;
        assert_eq!(first == OPENING, height <= SETTLING + 1, "{height}");
        let (mut client, _) = load(&checkpoint, boundary).unwrap();
        for next in height + 1..=tip {
            client.verify(fixture.proof(next)).unwrap();
            client.retain_recent_decisions(3);
            assert_eq!(
                client.export_checkpoint(fixture.proof(next)).unwrap(),
                fixture.checkpoint(next)
            );
        }
        // A new walk returns to A and settles the same election again.
        let mut walk = client.into_start_verifier();
        assert_eq!(walk.authenticated_height(), Some(LAST_ARCHIVED));
        for next in LAST_ARCHIVED + 1..=tip {
            walk.verify(fixture.proof(next)).unwrap();
        }
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_checkpoint_must_carry_the_archived_decision_of_an_open_election() {
    let fixture = TairaCutFixture::new("missing election", SETTLING + 1);
    for height in LAST_ARCHIVED + 1..=SETTLING + 1 {
        let mut checkpoint = fixture.checkpoint(height);
        assert_eq!(checkpoint.decisions.remove(0).height, OPENING);
        // An ordinary network allows this: there the client can still fetch the decision.
        checkpoint.encode_canonical().unwrap();
        let error = refused(load(&checkpoint, Some(fixture.boundary())));
        assert!(
            error.contains("omits the archived decision of an open Taira election"),
            "{error}"
        );
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_height_before_the_archive_boundary_has_its_own_refusal() {
    let fixture = TairaCutFixture::new("readable heights", LAST_ARCHIVED + 1);
    let client = fixture.walked(LAST_ARCHIVED + 1);
    for height in [0, 1, LAST_ARCHIVED] {
        let error = client.check_readable_height(height).unwrap_err();
        assert!(
            error.to_string().contains("before the archive boundary"),
            "{error}"
        );
    }
    for height in [LAST_ARCHIVED + 1, u64::MAX] {
        client.check_readable_height(height).unwrap();
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_publisher_reads_every_fact_from_the_file_itself() {
    let fixture = TairaCutFixture::new("publisher", SETTLING + 1);
    let read = |checkpoint: &SumeragiFinalityCheckpoint, expected: &TairaEncodingBoundaryV1| {
        TairaCheckpointSummaryV1::read(&checkpoint.encode_canonical().unwrap(), expected)
    };
    let second = LAST_ARCHIVED + 2;
    let (_, signed) = load(&fixture.checkpoint(second), Some(fixture.boundary())).unwrap();
    for height in LAST_ARCHIVED + 1..=SETTLING + 1 {
        let checkpoint = fixture.checkpoint(height);
        let (_, tip) = load(&checkpoint, Some(fixture.boundary())).unwrap();
        let summary = read(&checkpoint, fixture.boundary()).unwrap();
        let settled = height > SETTLING;
        assert_eq!(
            summary,
            TairaCheckpointSummaryV1 {
                boundary: *fixture.boundary(),
                height,
                block_hash: fixture.proof(height).block_header.hash(),
                result: tip.result().0,
                context_id: tip.context_id(),
                epoch: if settled { 2 } else { 1 },
                epoch_last_height: if settled { SETTLING + 3 } else { SETTLING },
                committee: fixture
                    .proof(height)
                    .committee
                    .iter()
                    .map(|validator| validator.public_key.clone())
                    .collect(),
                // The elected committee follows from a certified block, not from the boundary.
                committee_fixed_by_boundary: !settled,
                second_current: (height >= second)
                    .then(|| (signed.header().hash(), signed.result().0)),
            }
        );
    }
    let checkpoint = fixture.checkpoint(LAST_ARCHIVED + 1);
    let other = TairaCutFixture::new("another publisher", LAST_ARCHIVED + 1);
    assert!(read(&checkpoint, other.boundary()).is_err());
    let bytes = checkpoint.encode_canonical().unwrap();
    for bytes in [&bytes[..bytes.len() - 1], &[], ORDINARY[0].0] {
        assert!(TairaCheckpointSummaryV1::read(bytes, fixture.boundary()).is_err());
    }
}

/// The evidence of a handoff whose four validators hold this block A+2.
fn signed_second(second: &SumeragiFinalityProof, result: [u8; 32]) -> TairaMigrationEvidenceV1 {
    TairaMigrationEvidenceV1 {
        source_snapshot: [1; 32],
        published_source: [2; 32],
        monetary_rows: [3; 32],
        external_index: [4; 32],
        external_receipts: [5; 32],
        all_index: [6; 32],
        all_receipts: [7; 32],
        obligations: [8; 32],
        authorization: [9; 32],
        release: [10; 32],
        target_snapshot: [11; 32],
        published_target: [12; 32],
        target_context: [13; 32],
        successor_block: second.block_header.hash(),
        successor_result: result,
        reservations_count: 1,
        reservations_sha256: [14; 32],
    }
}

fn summary(
    checkpoint: &SumeragiFinalityCheckpoint,
    boundary: &TairaEncodingBoundaryV1,
) -> TairaCheckpointSummaryV1 {
    TairaCheckpointSummaryV1::read(&checkpoint.encode_canonical().unwrap(), boundary).unwrap()
}

/// Three of the four validators can certify a second A+2 over the same A+1. Every client loads
/// a checkpoint over it, so only the block that all four signed in the handoff can refuse it.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_certified_second_block_is_refused_by_the_signed_handoff() {
    let (second, tip) = (LAST_ARCHIVED + 2, LAST_ARCHIVED + 5);
    let honest = TairaCutFixture::new("signed second block", tip);
    let forked = TairaCutFixture::with_later_label("signed second block", "another one", tip);
    let boundary = honest.boundary();
    assert_eq!(boundary, forked.boundary());
    let (block, result) = summary(&honest.checkpoint(second), boundary)
        .second_current
        .unwrap();
    assert_eq!(block, honest.proof(second).block_header.hash());
    let evidence = signed_second(honest.proof(second), result);
    for height in LAST_ARCHIVED + 1..=tip {
        let own = summary(&honest.checkpoint(height), boundary);
        assert_eq!(
            own.tip_proven_by(&evidence),
            Ok(height <= LAST_ARCHIVED + 3),
            "{height}"
        );
        let other = forked.checkpoint(height);
        load(&other, Some(boundary)).unwrap();
        let expected = match height - LAST_ARCHIVED {
            // Both chains share this block.
            1 => Ok(true),
            2..=4 => Err(MigrationError::Successor),
            // The file no longer says anything about A+2, so nothing here is proven.
            _ => Ok(false),
        };
        assert_eq!(
            summary(&other, boundary).tip_proven_by(&evidence),
            expected,
            "{height}"
        );
    }
    // The same block with another execution result.
    let mut changed = evidence;
    changed.successor_result[0] ^= 1;
    for height in second..=LAST_ARCHIVED + 4 {
        assert_eq!(
            summary(&honest.checkpoint(height), boundary).tip_proven_by(&changed),
            Err(MigrationError::Successor),
            "{height}"
        );
    }
}

/// Why a tip above A+3 is never proven, although the file still holds the signed A+2 at A+4.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_saved_second_block_proves_nothing_unless_the_tip_names_it() {
    let (second, tip) = (LAST_ARCHIVED + 2, LAST_ARCHIVED + 4);
    let honest = TairaCutFixture::new("saved second block", tip);
    let forked = TairaCutFixture::with_later_label("saved second block", "another one", tip);
    let boundary = honest.boundary();
    let saved = |checkpoint: &SumeragiFinalityCheckpoint| {
        checkpoint
            .decisions
            .iter()
            .position(|decision| decision.height == second)
            .unwrap()
    };
    let honest_file = honest.checkpoint(tip);
    let signed = &honest_file.decisions[saved(&honest_file)];
    let evidence = signed_second(honest.proof(second), signed.result);
    let with_signed_second = |height| {
        let mut file = forked.checkpoint(height);
        let at = saved(&file);
        assert_ne!(file.decisions[at].block_hash, signed.block_hash);
        file.decisions[at] = signed.clone();
        file
    };
    // Nothing in this file contradicts the handoff, and yet its tip follows the other A+2.
    let file = with_signed_second(tip);
    load(&file, Some(boundary)).unwrap();
    let found = summary(&file, boundary);
    assert_eq!(found.block_hash, forked.proof(tip).block_header.hash());
    assert_ne!(found.block_hash, honest.proof(tip).block_header.hash());
    assert_eq!(
        found.second_current,
        Some((signed.block_hash, signed.result))
    );
    assert_eq!(found.tip_proven_by(&evidence), Ok(false));
    // One block lower the tip names its parent, so the same exchange does not load.
    refused(load(&with_signed_second(LAST_ARCHIVED + 3), Some(boundary)));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_local_decoder_refusal_of_the_root_stays_local() {
    const LIMIT: usize = 64 * 1024 * 1024;
    let fixture = TairaCutFixture::new("local refusal", LAST_ARCHIVED + 1);
    let checkpoint = fixture.checkpoint(LAST_ARCHIVED + 1);
    let error = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(LIMIT, LIMIT, LIMIT, 1, 64),
        || {
            checkpoint.with_independently_authenticated_decision_data(
                &[],
                CertifiedResultScope::TairaGlobal,
            )
        },
    )
    .unwrap_err();
    assert!(
        matches!(error, FinalityReadError::DecodeResource(_)),
        "{error:?}"
    );
}
