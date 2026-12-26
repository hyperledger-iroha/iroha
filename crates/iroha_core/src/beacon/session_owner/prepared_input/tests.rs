//! Real phase-frame decoding, retained refusal, exact graph moves and physical failure.

use super::*;
use crate::{
    beacon::{
        GlobalThresholdBeaconDkgSnapshotV1, PreparedLocalGlobalThresholdBeaconDkgSeatV1,
        fixtures::*, global_threshold_beacon_roster_hash_v1,
    },
    test_allocations::{allocations_during, refuse_one_layout_during},
};
use norito::core::{DecodeAttemptErrorKind, PreparedDecodeError};

fn fixture(
    seats: u16,
) -> (
    AdaptiveBeaconFixture,
    Vec<iroha_crypto::KeyPair>,
    Vec<PeerId>,
) {
    fixture_for(seats, Algorithm::BlsNormal)
}

fn fixture_for(
    seats: u16,
    algorithm: Algorithm,
) -> (
    AdaptiveBeaconFixture,
    Vec<iroha_crypto::KeyPair>,
    Vec<PeerId>,
) {
    let keys = adaptive_fixture_signing_keys_for(seats, algorithm);
    let roster = keys
        .iter()
        .map(|key| PeerId::new(key.public_key().clone()))
        .collect::<Vec<_>>();
    let mut session = adaptive_dkg_session_fixture();
    session.committee_size = seats;
    session.threshold = (seats - 1) / 3 + 1;
    session.roster_hash = global_threshold_beacon_roster_hash_v1(&roster);
    let fixture = adaptive_beacon_fixture_for_session_and_keys(session, &keys, &fixture_budget());
    (fixture, keys, roster)
}
fn phases(fixture: &AdaptiveBeaconFixture) -> [Vec<u8>; 3] {
    let transcript = &fixture.session.record().adaptive_dkg;
    let mut snapshot = GlobalThresholdBeaconDkgSnapshotV1 {
        session: transcript.session,
        generator_h: transcript.generator_h,
        generator_v: transcript.generator_v,
        recipient_keys: transcript.recipient_keys.clone(),
        dealer_commitments: transcript.dealer_commitments.clone(),
        encrypted_shares: Vec::new(),
        share_acceptances: Vec::new(),
        last_updated_height: transcript.session.start_height,
    };
    let commitments = norito::encode_canonical(&snapshot).unwrap();
    snapshot.encrypted_shares = transcript.encrypted_shares.clone();
    snapshot.last_updated_height = transcript.session.commitments_end_height;
    let deliveries = norito::encode_canonical(&snapshot).unwrap();
    [
        commitments,
        deliveries,
        norito::encode_canonical(fixture.session.record()).unwrap(),
    ]
}

#[test]
fn prepared_mldsa_banks_decode_all_original_frames_on_retry_without_late_allocation() {
    let (fixture, _, roster) = fixture_for(4, Algorithm::MlDsa);
    let session = fixture.session.adaptive_dkg.session;
    let frames = phases(&fixture);
    let pool = fixture_budget();
    for width in [
        1 + iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES,
        iroha_crypto::ML_DSA_65_SIGNATURE_BYTES,
    ] {
        let (result, refused) =
            refuse_one_layout_during(Layout::array::<u8>(width).unwrap(), || {
                PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool)
            });
        assert!(refused && result.is_err());
        assert_eq!(pool.reserved_bytes(), 0);
    }
    let mut inputs =
        PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool).unwrap();
    let before = pool.reserved_bytes();
    let error =
        norito::core::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
            inputs.decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len()))
        })
        .unwrap_err();
    assert!(matches!(
        error,
        GlobalThresholdBeaconInputErrorV1::Decode(PreparedDecodeError::Codec(ref original))
            if original.kind() == DecodeAttemptErrorKind::EnclosingLimit
    ));
    assert!(inputs.commitments().is_none());
    assert_eq!(pool.reserved_bytes(), before);
    let replaced = frames[0].clone();
    assert!(matches!(
        inputs.decode_commitments(&replaced, norito::canonical_decode_limits(replaced.len())),
        Err(GlobalThresholdBeaconInputErrorV1::SourceChanged)
    ));
    let blocker = pool.try_reserve_bytes(pool.limit_bytes() - before).unwrap();
    let mut graph = None;
    assert_eq!(
        allocations_during(|| {
            inputs
                .decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len()))
                .unwrap();
            inputs
                .decode_deliveries(&frames[1], norito::canonical_decode_limits(frames[1].len()))
                .unwrap();
            inputs
                .decode_final_session(&frames[2], norito::canonical_decode_limits(frames[2].len()))
                .unwrap();
            graph = Some(inputs.take_final_session().unwrap());
        }),
        0
    );
    assert_eq!(graph.as_ref().unwrap().get(), fixture.session.record());
    drop((graph, inputs, blocker, error));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn prepared_mldsa_destinations_reject_mixed_rosters_and_cross_suite_leaves() {
    let (fixture, _, mut roster) = fixture_for(4, Algorithm::MlDsa);
    let mut session = fixture.session.adaptive_dkg.session;
    let pool = fixture_budget();
    let bls = iroha_crypto::KeyPair::try_from_seed(vec![0x72; 32], Algorithm::BlsNormal).unwrap();
    let bls_peer = PeerId::new(bls.public_key().clone());
    for leaf in 0..5 {
        let mut record = fixture.session.record().clone();
        let transcript = &mut record.adaptive_dkg;
        let wrong = Signature::from_bytes(&[1; iroha_crypto::bls::consensus::SIGNATURE_LEN]);
        match leaf {
            0 => transcript.recipient_keys[0].validator = bls_peer.clone(),
            1 => transcript.recipient_keys[0].signature = wrong,
            2 => transcript.dealer_commitments[0].signature = wrong,
            3 => transcript.encrypted_shares[0].signature = wrong,
            4 => transcript.share_acceptances[0].signature = wrong,
            _ => unreachable!(),
        }
        let frame = norito::encode_canonical(&record).unwrap();
        let mut bank =
            PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool).unwrap();
        let before = pool.reserved_bytes();
        assert!(matches!(
            bank.decode_final_session(&frame, norito::canonical_decode_limits(frame.len())),
            Err(GlobalThresholdBeaconInputErrorV1::Decode(PreparedDecodeError::Codec(error)))
                if error.kind() == DecodeAttemptErrorKind::Invalid
        ));
        assert!(bank.final_session().is_none());
        assert!(bank.take_final_session().is_err());
        assert_eq!(pool.reserved_bytes(), before);
        drop(bank);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    roster.swap(0, 1);
    assert!(PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool).is_err());
    roster[0] = bls_peer;
    roster.sort();
    // Even a session hash exactly committing to a mixed roster cannot select a suite.
    session.roster_hash = global_threshold_beacon_roster_hash_v1(&roster);
    assert!(
        PreparedGlobalThresholdBeaconDkgPublicationV1::new(session, &roster, 1, &pool).is_err()
    );
    assert!(
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool).is_err()
    );
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn prepared_four_and_thirty_one_phase_banks_decode_and_seal_without_late_allocation() {
    for seats in [4, 31] {
        let (fixture, keys, roster) = fixture(seats);
        let frames = phases(&fixture);
        let session = fixture.session.adaptive_dkg.session;
        let pool = fixture_budget();
        let local =
            PreparedLocalGlobalThresholdBeaconDkgSeatV1::new(session, &roster, 1, &keys[0], &pool)
                .unwrap();
        assert_eq!(
            local.input_frame_bounds(),
            frames.each_ref().map(std::vec::Vec::len)
        );
        let verifier = local.prepare_final_session_verifier().unwrap();
        drop(local);
        let mut inputs =
            PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool).unwrap();
        assert!(inputs.belongs_to(&pool));
        assert!(!inputs.belongs_to(&fixture_budget()));
        let blocker = pool
            .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
            .unwrap();
        let mut result = None;
        assert_eq!(
            allocations_during(|| {
                result = Some((|| {
                    inputs.decode_commitments(
                        &frames[0],
                        norito::canonical_decode_limits(frames[0].len()),
                    )?;
                    inputs.decode_deliveries(
                        &frames[1],
                        norito::canonical_decode_limits(frames[1].len()),
                    )?;
                    inputs.decode_final_session(
                        &frames[2],
                        norito::canonical_decode_limits(frames[2].len()),
                    )?;
                    inputs.take_final_session()
                })());
            }),
            0,
            "every actual phase field uses its original prepared allocation"
        );
        let graph = result.unwrap().unwrap();
        assert_eq!(
            inputs.commitments().unwrap().recipient_keys,
            fixture.session.adaptive_dkg.recipient_keys
        );
        assert_eq!(
            inputs.deliveries().unwrap().encrypted_shares,
            fixture.session.adaptive_dkg.encrypted_shares
        );
        assert_eq!(graph.get(), fixture.session.record());
        let original_shares = graph.get().public_shares.as_ptr();
        let original_ciphertext = graph.get().adaptive_dkg.encrypted_shares[0]
            .encrypted_share
            .as_ptr();
        let mut result = None;
        assert_eq!(
            allocations_during(|| result = Some(verifier.seal(graph, &fixture.binding))),
            0
        );
        let sealed = result
            .unwrap()
            .unwrap_or_else(|(_, _, error)| panic!("original final graph: {error}"));
        assert_eq!(sealed.record().public_shares.as_ptr(), original_shares);
        assert_eq!(
            sealed.record().adaptive_dkg.encrypted_shares[0]
                .encrypted_share
                .as_ptr(),
            original_ciphertext
        );
        assert!(matches!(
            inputs.take_final_session(),
            Err(GlobalThresholdBeaconInputErrorV1::Phase)
        ));
        drop(inputs);
        drop(blocker);
        drop(sealed);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn prepared_input_keeps_original_complete_source_and_scope_on_real_enclosing_refusal() {
    let (fixture, _, roster) = fixture(4);
    let frames = phases(&fixture);
    let pool = fixture_budget();
    let mut inputs = PreparedGlobalThresholdBeaconDkgInputsV1::new(
        fixture.session.adaptive_dkg.session,
        &roster,
        &pool,
    )
    .unwrap();
    let before = pool.reserved_bytes();
    let limit = norito::DecodeLimits::new(0, 0, 0, 0, 0);
    let error = norito::core::with_decode_limits_scope(limit, || {
        inputs.decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len()))
    })
    .unwrap_err();
    let GlobalThresholdBeaconInputErrorV1::Decode(PreparedDecodeError::Codec(original)) = error
    else {
        panic!("original canonical scope cause");
    };
    assert_eq!(original.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    assert_eq!(pool.reserved_bytes(), before);
    assert!(inputs.commitments().is_none());
    let foreign = frames[0].clone();
    assert!(matches!(
        inputs.decode_commitments(&foreign, norito::canonical_decode_limits(foreign.len())),
        Err(GlobalThresholdBeaconInputErrorV1::SourceChanged)
    ));
    let occupied = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let mut result = None;
    assert_eq!(
        allocations_during(|| result = Some(
            inputs.decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len()))
        )),
        0
    );
    result.unwrap().unwrap();
    let first = inputs.commitments().unwrap().recipient_keys.as_ptr();
    inputs
        .decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len()))
        .unwrap();
    assert_eq!(inputs.commitments().unwrap().recipient_keys.as_ptr(), first);
    drop(occupied);
    drop(original);
    drop(inputs);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn prepared_input_rejects_out_of_order_and_rebound_attempt_without_consuming_destination() {
    let (fixture, _, roster) = fixture(4);
    let frames = phases(&fixture);
    let pool = fixture_budget();
    let mut inputs = PreparedGlobalThresholdBeaconDkgInputsV1::new(
        fixture.session.adaptive_dkg.session,
        &roster,
        &pool,
    )
    .unwrap();
    let before = pool.reserved_bytes();
    assert!(matches!(
        inputs.decode_deliveries(&frames[1], norito::canonical_decode_limits(frames[1].len())),
        Err(GlobalThresholdBeaconInputErrorV1::Phase)
    ));
    assert!(matches!(
        inputs.decode_final_session(&frames[2], norito::canonical_decode_limits(frames[2].len())),
        Err(GlobalThresholdBeaconInputErrorV1::Phase)
    ));
    assert_eq!(pool.reserved_bytes(), before);
    let mut changed: GlobalThresholdBeaconDkgSnapshotV1 = norito::decode_canonical_with_limits(
        &frames[0],
        norito::canonical_decode_limits(frames[0].len()),
    )
    .unwrap();
    changed.session.attempt_id[0] ^= 1;
    let changed = norito::encode_canonical(&changed).unwrap();
    assert!(matches!(
        inputs.decode_commitments(&changed, norito::canonical_decode_limits(changed.len())),
        Err(GlobalThresholdBeaconInputErrorV1::Binding)
    ));
    assert!(inputs.commitments().is_none());
    assert!(matches!(
        inputs.decode_commitments(&frames[0], norito::canonical_decode_limits(frames[0].len())),
        Err(GlobalThresholdBeaconInputErrorV1::SourceChanged)
    ));
    drop(inputs);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn prepared_bank_rejects_truncated_oversized_and_duplicate_geometry_without_late_backing() {
    let (fixture, _, roster) = fixture(4);
    let frames = phases(&fixture);
    let mut wrong: GlobalThresholdBeaconDkgSnapshotV1 = norito::decode_canonical_with_limits(
        &frames[0],
        norito::canonical_decode_limits(frames[0].len()),
    )
    .unwrap();
    wrong.recipient_keys.push(wrong.recipient_keys[0].clone());
    let oversized = norito::encode_canonical(&wrong).unwrap();
    wrong.recipient_keys.pop();
    wrong.dealer_commitments[0]
        .coefficient_commitments
        .push([0; 96]);
    let coefficients = norito::encode_canonical(&wrong).unwrap();
    for frame in [
        &frames[0][..frames[0].len() - 1],
        oversized.as_slice(),
        coefficients.as_slice(),
    ] {
        let pool = fixture_budget();
        let mut inputs = PreparedGlobalThresholdBeaconDkgInputsV1::new(
            fixture.session.adaptive_dkg.session,
            &roster,
            &pool,
        )
        .unwrap();
        let before = pool.reserved_bytes();
        let mut result = None;
        assert_eq!(
            allocations_during(|| result = Some(
                inputs.decode_commitments(frame, norito::canonical_decode_limits(frame.len()))
            )),
            0
        );
        assert!(matches!(
            result.unwrap(),
            Err(GlobalThresholdBeaconInputErrorV1::Decode(
                PreparedDecodeError::Codec(_)
            ))
        ));
        assert_eq!(pool.reserved_bytes(), before);
        assert!(inputs.commitments().is_none());
        drop(inputs);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn prepared_banks_refund_real_nested_allocator_failure_and_keep_original_capacity_refusal() {
    let (fixture, _, roster) = fixture(4);
    let session = fixture.session.adaptive_dkg.session;
    let pool = fixture_budget();
    for width in [
        soranet_pq::MlKemSuite::MlKem768.public_key_len(),
        soranet_pq::MlKemSuite::MlKem768.ciphertext_len(),
        iroha_crypto::Algorithm::BlsNormal.signature_payload_len(),
    ] {
        let (result, refused) =
            refuse_one_layout_during(Layout::array::<u8>(width).unwrap(), || {
                PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool)
            });
        assert!(refused, "a real nested initialized backing was attempted");
        assert!(result.is_err());
        assert_eq!(pool.reserved_bytes(), 0);
    }
    let probe = PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &pool).unwrap();
    let required = pool.reserved_bytes();
    drop(probe);
    assert_eq!(pool.reserved_bytes(), 0);
    let short = AllocationBudget::new(required - 1);
    assert!(matches!(
        PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &short),
        Err(GlobalThresholdBeaconInputErrorV1::Preparation(
            crate::beacon::GlobalThresholdBeaconSessionError::Admission(
                AllocationRefusal::Capacity { .. }
            )
        ))
    ));
    assert_eq!(short.reserved_bytes(), 0);
    let exact = AllocationBudget::new(required);
    let prepared = PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &exact).unwrap();
    assert_eq!(exact.reserved_bytes(), required);
    drop(prepared);
    assert_eq!(exact.reserved_bytes(), 0);
}

#[test]
fn final_only_bank_moves_exact_generated_graph_without_prior_phase_or_private_preparation() {
    for seats in [4, 31] {
        let (fixture, keys, roster) = fixture(seats);
        let session = fixture.session.adaptive_dkg.session;
        let frame = norito::encode_canonical(fixture.session.record()).unwrap();
        let pool = fixture_budget();
        let (bounds, verifier) =
            crate::beacon::PreparedGlobalBeaconAggregateRestoreV1::prepare_public_source(
                session, &roster, 1, &keys[0], &pool,
            )
            .unwrap();
        assert_eq!(bounds[2], frame.len());
        let verifier_scratch_bytes = verifier
            .retired_scratch_layouts()
            .iter()
            .map(std::alloc::Layout::size)
            .sum::<usize>();
        assert!(verifier_scratch_bytes > 0);
        let source_pointer = frame.as_ptr();
        let source_hash = iroha_crypto::Hash::new(&frame);
        let mut bank = None;
        let count = allocations_during(|| {
            bank = Some(
                PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool)
                    .unwrap(),
            )
        });
        let mut bank = bank.unwrap();
        let bank_scaffolding_bytes = bank.extraction_scaffolding_bytes();
        assert!(bank_scaffolding_bytes > 0);
        let full_pool = fixture_budget();
        let mut full = None;
        let full_count = allocations_during(|| {
            full = Some(
                PreparedGlobalThresholdBeaconDkgInputsV1::new(session, &roster, &full_pool)
                    .unwrap(),
            )
        });
        assert!(
            count < full_count,
            "final-only decoder physically omits two original phase graphs"
        );
        assert!(bank.belongs_to(&pool));
        assert!(!bank.belongs_to(&full_pool));
        drop(full);
        assert_eq!(full_pool.reserved_bytes(), 0);
        let before = pool.reserved_bytes();
        let blocker = pool.try_reserve_bytes(pool.limit_bytes() - before).unwrap();
        let mut graph = None;
        assert_eq!(
            allocations_during(|| {
                bank.decode_final_session(&frame, norito::canonical_decode_limits(frame.len()))
                    .unwrap();
                graph = Some(bank.take_final_session().unwrap());
            }),
            0
        );
        let after_decode = pool
            .limit_bytes()
            .checked_sub(bank_scaffolding_bytes)
            .unwrap();
        assert_eq!(pool.reserved_bytes(), after_decode);
        let graph = graph.unwrap();
        assert_eq!(graph.get(), fixture.session.record());
        let public_pointer = graph.get().public_shares.as_ptr();
        let ciphertext_pointer = graph.get().adaptive_dkg.encrypted_shares[0]
            .encrypted_share
            .as_ptr();
        let mut sealed = None;
        assert_eq!(
            allocations_during(|| sealed = Some(verifier.seal(graph, &fixture.binding))),
            0
        );
        let sealed = sealed
            .unwrap()
            .unwrap_or_else(|(_, _, error)| panic!("original final-only graph: {error}"));
        assert_eq!(sealed.record().public_shares.as_ptr(), public_pointer);
        assert_eq!(
            sealed.record().adaptive_dkg.encrypted_shares[0]
                .encrypted_share
                .as_ptr(),
            ciphertext_pointer
        );
        let after_seal = after_decode.checked_sub(verifier_scratch_bytes).unwrap();
        assert_eq!(pool.reserved_bytes(), after_seal);
        assert_eq!(
            allocations_during(|| assert!(matches!(
                bank.take_final_session(),
                Err(GlobalThresholdBeaconInputErrorV1::Phase)
            ))),
            0
        );
        assert_eq!(pool.reserved_bytes(), after_seal);
        assert_eq!(frame.as_ptr(), source_pointer);
        assert_eq!(iroha_crypto::Hash::new(&frame), source_hash);
        drop(bank);
        drop(sealed);
        drop(blocker);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn final_only_scope_refusal_pins_original_complete_source_and_retries_in_same_bank() {
    let (fixture, _, roster) = fixture(4);
    let session = fixture.session.adaptive_dkg.session;
    let frame = norito::encode_canonical(fixture.session.record()).unwrap();
    let pool = fixture_budget();
    let mut bank =
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool).unwrap();
    let before = pool.reserved_bytes();
    let error =
        norito::core::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
            bank.decode_final_session(&frame, norito::canonical_decode_limits(frame.len()))
        })
        .unwrap_err();
    let GlobalThresholdBeaconInputErrorV1::Decode(PreparedDecodeError::Codec(original)) = error
    else {
        panic!("exact original final scope refusal")
    };
    assert_eq!(original.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    assert!(bank.final_session().is_none());
    assert_eq!(pool.reserved_bytes(), before);
    let replaced = frame.clone();
    assert_ne!(frame.as_ptr(), replaced.as_ptr());
    assert!(matches!(
        bank.decode_final_session(&replaced, norito::canonical_decode_limits(replaced.len())),
        Err(GlobalThresholdBeaconInputErrorV1::SourceChanged)
    ));
    let blocker = pool.try_reserve_bytes(pool.limit_bytes() - before).unwrap();
    assert_eq!(
        allocations_during(|| bank
            .decode_final_session(&frame, norito::canonical_decode_limits(frame.len()))
            .unwrap()),
        0
    );
    assert_eq!(bank.final_session().unwrap(), fixture.session.record());
    let graph = bank.take_final_session().unwrap();
    // Keep the original classified cause through successful same-source retry,
    // then retire its real counter reader before asserting all credits return.
    drop(original);
    drop(graph);
    drop(bank);
    drop(blocker);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn final_only_graph_refuses_its_actual_share_layout_and_exact_occupied_capacity() {
    let (fixture, _, roster) = fixture(4);
    let session = fixture.session.adaptive_dkg.session;
    let pool = fixture_budget();
    let bank =
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool).unwrap();
    let exact = pool.reserved_bytes();
    drop(bank);
    assert_eq!(pool.reserved_bytes(), 0);
    let layout = std::alloc::Layout::array::<GlobalThresholdBeaconPublicShareV1>(4).unwrap();
    let (result, refused) = refuse_one_layout_during(layout, || {
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &pool)
    });
    assert!(refused);
    assert!(result.is_err());
    assert_eq!(pool.reserved_bytes(), 0);
    let bounded = iroha_allocation::AllocationBudget::new(exact);
    let occupied = bounded.try_reserve_bytes(1).unwrap();
    assert!(
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &bounded).is_err()
    );
    assert_eq!(bounded.reserved_bytes(), 1);
    drop(occupied);
    let bank =
        PreparedGlobalThresholdBeaconFinalSessionInputV1::new(session, &roster, &bounded).unwrap();
    assert_eq!(bounded.reserved_bytes(), exact);
    drop(bank);
    assert_eq!(bounded.reserved_bytes(), 0);
}
