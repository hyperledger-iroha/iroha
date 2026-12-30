use super::*;
use crate::sumeragi_finality::test_fixtures::NativeFinalityFixture;

fn certified() -> (RoundV1, Vec<u8>, VerifiedSumeragiBlock) {
    let mut chain = NativeFinalityFixture::start_pq_beacon("public-beacon");
    let round = chain.pq_beacon_round();
    let bytes = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
    let marker = round.freeze_marker(&bytes).unwrap();
    let mut reader = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_beacon_freeze(block, &marker);
    let parent = reader.verify(&proof).unwrap();
    (round, bytes, parent)
}

#[test]
fn maximum_committee_certifies_a_bounded_freeze_and_accepts_alternate_panels() {
    use crate::sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, MAX_RESULT_PREIMAGE_BYTES};
    use iroha_model_base::topology::MAX_VALIDATORS_PER_HEIGHT;
    use iroha_sumeragi::message::Qc;

    assert_eq!(MAX_VALIDATORS_PER_HEIGHT, 31);
    let mut chain = NativeFinalityFixture::start_pq_beacon_with_seats("public-beacon-max", 31);
    let round = chain.pq_beacon_round();
    assert_eq!(round.keys().len(), 31);
    assert_eq!(round.quorum(), 21);
    assert_eq!(round.threshold(), 11);
    let proposal = fixture::proposal(&round);
    let bytes = norito::encode_canonical(&proposal).unwrap();
    assert_eq!(bytes.len(), norito::canonical_frame_len(&proposal).unwrap());
    drop(proposal);
    // 21 dealer signatures, 441 receipts and 21 complete upper triangles.
    let raw = 462 * ML_DSA_65_SIGNATURE_BYTES + 21 * 496 * size_of::<Word>();
    assert!((raw..=MAX_FREEZE_BYTES).contains(&bytes.len()));
    let marker = round.freeze_marker(&bytes).unwrap();
    let mut reader = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_beacon_freeze(block, &marker);
    assert!(proof.block_wire.len() <= MAX_FINALITY_BLOCK_BYTES);
    let parent = reader.verify(&proof).unwrap();
    assert_eq!(parent.height(), 2);
    assert_eq!(
        parent.0.header.as_ref().unwrap().control_witness.as_slice(),
        marker
    );
    let certificate = parent.block().commit_certificate().unwrap();
    let qc: Qc = norito::decode_canonical_for_admission(
        certificate.commit_qc(),
        norito::canonical_decode_limits(certificate.commit_qc().len()),
    )
    .unwrap();
    assert_eq!(qc.signers.count_ones(), 21);
    assert_eq!(qc.block_hash, parent.core_hash());
    assert_eq!(qc.result, parent.result());
    assert!(certificate.result_preimage().len() <= MAX_RESULT_PREIMAGE_BYTES);
    let checked = RoundV1::from_parent(&parent).unwrap();
    let frozen = checked.freeze(&parent, &bytes).unwrap();
    assert_eq!(frozen.deals().len(), 21);
    for deal in frozen.deals() {
        assert_eq!(deal.commitment.tags.len(), 496);
        assert_eq!(deal.receipts.len(), 21);
    }
    // Each recovery omits a different ten signers from the 21 acknowledged
    // seats. The panels have the minimum possible overlap of one seat.
    let mut reference = None;
    for start in [0_u8, 10] {
        let seats: Vec<_> = (start..start + 11).collect();
        let opening = fixture::opening(&checked, *frozen.parent(), &seats);
        let wire = norito::encode_canonical(&opening).unwrap();
        assert_eq!(wire.len(), norito::canonical_frame_len(&opening).unwrap());
        let raw = 21 * 11 * 11 * size_of::<Word>();
        assert!((raw..=MAX_OPENING_BYTES).contains(&wire.len()));
        let outcome = frozen.verify_opening(&wire).unwrap();
        assert_eq!(*reference.get_or_insert(outcome), outcome);
        assert_ne!(outcome.leader_seed(), outcome.election_seed());
        println!(
            "31 seats, 21 voters, opening starts at {start}. Canonical bytes for freeze {}, opening {}, signed H2 {}, certified result {}, CommitQC {}",
            bytes.len(),
            wire.len(),
            proof.block_wire.len(),
            certificate.result_preimage().len(),
            certificate.commit_qc().len()
        );
    }
}

#[test]
fn freeze_is_ordered_only_by_the_exact_certified_native_parent() {
    let (round, bytes, parent) = certified();
    assert_eq!(round.boundary(), 4);
    assert_eq!(parent.height(), 2);
    let checked = RoundV1::from_parent(&parent).unwrap();
    let frozen = checked.freeze(&parent, &bytes).unwrap();
    assert_eq!(frozen.slot(), round.slot());
    let mut other = NativeFinalityFixture::start_pq_beacon("public-beacon");
    let mut verifier = other.verifier();
    let block = other.block_with_submitted_work(other.next_header());
    let other_parent = verifier
        .verify(&other.certify_beacon_freeze(block, &[8; 48]))
        .unwrap();
    assert!(matches!(
        round.freeze(&other_parent, &bytes),
        Err(BeaconError::Parent)
    ));
    let other_round = NativeFinalityFixture::start_pq_beacon("foreign-chain").pq_beacon_round();
    assert!(other_round.freeze(&parent, &bytes).is_err());
    assert!(other_round.freeze_marker(&bytes).is_err());
    let mut extended = bytes;
    extended.push(0);
    assert!(round.freeze_marker(&extended).is_err());
    assert!(matches!(
        round.freeze_marker(&vec![0; MAX_FREEZE_BYTES + 1]),
        Err(BeaconError::Frame)
    ));
}

#[test]
fn freeze_requires_exact_authorizations_for_every_distinct_dealer_and_receipt() {
    let round = NativeFinalityFixture::start_pq_beacon("qualified-dealers").pq_beacon_round();
    let good = fixture::proposal(&round);
    let check = |mutate: fn(&mut FreezeV1)| {
        let mut changed = good.clone();
        mutate(&mut changed);
        assert!(
            round
                .freeze_marker(&norito::encode_canonical(&changed).unwrap())
                .is_err()
        );
    };
    check(|f| {
        f.deals.pop();
    });
    check(|f| f.deals[1] = f.deals[0].clone());
    check(|f| f.deals.swap(1, 2));
    check(|f| {
        f.deals[1].receipts.pop();
    });
    check(|f| f.deals[0].receipts.swap(0, 1));
    check(|f| f.deals[2].receipts[1] = f.deals[2].receipts[0].clone());
    check(|f| f.deals[0].signature = f.deals[0].receipts[0].signature.clone());
    check(|f| f.deals[2].receipts[1] = f.deals[1].receipts[1].clone());
    check(|f| f.deals[1].commitment.tags[0][0] ^= 1);
    check(|f| f.deals[1].receipts[2].signature[0] ^= 1);
    check(|f| f.slot[1] ^= 1);
}

#[test]
fn each_delivery_subset_derives_the_same_draw_without_the_absent_seat() {
    let (round, bytes, parent) = certified();
    let frozen = round.freeze(&parent, &bytes).unwrap();
    let mut reference = None;
    for seats in [[0, 1], [0, 2], [1, 2]] {
        let proof = fixture::opening(&round, *frozen.parent(), &seats);
        let wire = norito::encode_canonical(&proof).unwrap();
        let outcome = frozen.verify_opening(&wire).unwrap();
        assert_ne!(outcome.leader_seed(), outcome.election_seed());
        assert_eq!(*reference.get_or_insert(outcome), outcome);
        assert_eq!(outcome.parent(), frozen.parent());
    }
    let check = |mutate: fn(&mut OpeningV1)| {
        let mut changed = fixture::opening(&round, *frozen.parent(), &[0, 1]);
        mutate(&mut changed);
        assert!(
            frozen
                .verify_opening(&norito::encode_canonical(&changed).unwrap())
                .is_err()
        );
    };
    check(|o| o.parent[0] ^= 1);
    check(|o| {
        o.reveals.pop();
    });
    check(|o| o.reveals.swap(0, 1));
    check(|o| o.reveals[0].rows.swap(0, 1));
    check(|o| o.reveals[1].rows[0].seat = 1);
    check(|o| {
        o.reveals[1].rows.pop();
    });
    check(|o| o.reveals[2].rows[0].coefficients[1][23] ^= 1);
    let unacknowledged = fixture::opening(&round, *frozen.parent(), &[0, 3]);
    assert!(
        frozen
            .verify_opening(&norito::encode_canonical(&unacknowledged).unwrap())
            .is_err()
    );
    assert!(
        frozen
            .verify_opening(&vec![0; MAX_OPENING_BYTES + 1])
            .is_err()
    );
}

#[test]
fn restart_at_the_pulse_preserves_both_seed_roles_and_the_boundary_barrier() {
    use super::super::{SumeragiFinalityCheckpoint, SumeragiFinalityVerifier};
    let mut chain = NativeFinalityFixture::start_pq_beacon("pq-checkpoint");
    let round = chain.pq_beacon_round();
    let freeze = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
    let marker = round.freeze_marker(&freeze).unwrap();
    let block = chain.block_with_submitted_work(chain.next_header());
    let mut reader = chain.verifier();
    let parent = reader
        .verify(&chain.certify_beacon_freeze(block, &marker))
        .unwrap();
    let frozen = round.freeze(&parent, &freeze).unwrap();
    let opening =
        norito::encode_canonical(&fixture::opening(&round, *frozen.parent(), &[0, 2])).unwrap();
    let draw = frozen.verify_opening(&opening).unwrap();
    let pulse = chain.certify_pq_draw(&draw.control());
    let receipt = reader.verify(&pulse).unwrap();
    let current = &receipt.commitment().schedule.current;
    let header = receipt.0.header.as_ref().unwrap();
    assert!(frozen.matches_successor(current, header, &receipt.header()));
    assert!(!frozen.matches_successor(current, header, &parent.header()));
    for field in 0..6 {
        let mut foreign = header.clone();
        match field {
            0 => foreign.height += 1,
            1 => foreign.parent_hash.0[0] ^= 1,
            2 => foreign.parent_result.0[0] ^= 1,
            3 => foreign.instance.0[0] ^= 1,
            4 => foreign.epoch.context.0[0] ^= 1,
            _ => foreign.epoch.epoch += 1,
        }
        assert!(!frozen.matches_successor(current, &foreign, &receipt.header()));
    }
    assert_eq!(frozen.verify_pulse(&receipt, &opening).unwrap(), draw);
    let bytes = chain.checkpoint().encode_canonical().unwrap();
    let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(&bytes).unwrap();
    let (mut restarted, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_with_tip(
        &checkpoint,
        &chain.network_id(),
        chain.chain_id(),
    )
    .unwrap();
    assert_eq!(
        tip.pq_beacon_seeds(),
        Some([draw.leader_seed(), draw.election_seed()])
    );
    let [boundary, successor] = chain.certify_pq_boundary(&draw, Some(4));
    for index in 0..2 {
        let mut changed = restarted.clone();
        let Some(super::super::DecisionBeacon::Pq(values)) =
            changed.decisions.get_mut(&3).unwrap().beacon.as_mut()
        else {
            panic!("signed PQ seeds absent at recovery");
        };
        values[index][0] ^= 1;
        assert!(changed.verify(&boundary).is_err());
    }
    restarted.verify(&boundary).unwrap();
    restarted.verify(&successor).unwrap();
    assert_eq!(restarted.authenticated_height(), Some(5));
}
