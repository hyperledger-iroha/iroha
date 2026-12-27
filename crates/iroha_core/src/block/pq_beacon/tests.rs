//! Recheck the original proposal controls independently of the fixture's commit votes.

use super::*;
use iroha_data_model::sumeragi_finality::{
    VerifiedSumeragiBlock, pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};
use iroha_sumeragi::types::ControlWitness;

fn headers(receipt: &VerifiedSumeragiBlock) -> (BlockHeader, NativeHeader) {
    let block = receipt.block();
    let certificate = block.commit_certificate().unwrap();
    (
        block.canonical_resultless_header().unwrap(),
        norito::decode_canonical(certificate.consensus_header()).unwrap(),
    )
}

#[test]
fn pq_beacon_pre_vote_requires_both_frames_and_binds_every_draw_field() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("pre-vote");
    let round = chain.pq_beacon_round();
    let table = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
    let block = chain.block_with_submitted_work(chain.next_header());
    let mut verifier = chain.verifier();
    let parent = verifier
        .verify(&chain.certify_beacon_freeze(block, &round.freeze_marker(&table).unwrap()))
        .unwrap();
    let scope = parent.root_scope();
    let current = &parent.commitment().schedule.current;
    let (proposal, freeze_header) = headers(&parent);
    let freeze = Some(PqEvidence::Freeze(&table));
    assert_eq!(
        validate_control(scope, current, &proposal, &freeze_header, freeze),
        Ok(None)
    );
    assert!(validate_control(scope, current, &proposal, &freeze_header, None).is_err());
    for control in [
        ControlWitness::empty(),
        ControlWitness::try_from_slice(&[9; 48]).unwrap(),
    ] {
        let mut changed = freeze_header.clone();
        changed.control_witness = control;
        assert!(validate_control(scope, current, &proposal, &changed, freeze).is_err());
        assert!(validate_control(scope, current, &proposal, &changed, None).is_err());
    }
    let mut foreign = freeze_header.clone();
    foreign.instance.0[0] ^= 1;
    assert!(validate_control(scope, current, &proposal, &foreign, freeze).is_err());
    let private = SumeragiRootScope::Dataspace {
        parent_network_id: chain.network_id(),
        dataspace_id: iroha_model_base::topology::DataSpaceId::new(2),
    };
    assert!(validate_control(private, current, &proposal, &freeze_header, freeze).is_err());
    let frozen = round.freeze(&parent, &table).unwrap();
    let opening = |seats: &[u8]| {
        norito::encode_canonical(&fixture::opening(&round, *frozen.parent(), seats)).unwrap()
    };
    let frame = opening(&[0, 1]);
    let draw = frozen.verify_opening(&frame).unwrap();
    let pulse = verifier
        .verify(&chain.certify_pq_draw(&draw.control()))
        .unwrap();
    let (proposal, pulse_header) = headers(&pulse);
    let evidence = Some(PqEvidence::Opening {
        frozen: &frozen,
        frame: &frame,
    });
    assert_eq!(
        validate_control(scope, current, &proposal, &pulse_header, evidence),
        Ok(Some(draw))
    );
    let other = opening(&[1, 2]);
    let alternate = Some(PqEvidence::Opening {
        frozen: &frozen,
        frame: &other,
    });
    assert_eq!(
        validate_control(scope, current, &proposal, &pulse_header, alternate),
        Ok(Some(draw))
    );
    let mut corrupted = frame.clone();
    *corrupted.last_mut().unwrap() ^= 1;
    let broken = Some(PqEvidence::Opening {
        frozen: &frozen,
        frame: &corrupted,
    });
    for omitted in [None, freeze, broken] {
        assert!(validate_control(scope, current, &proposal, &pulse_header, omitted).is_err());
    }
    for offset in [0, 48, 80] {
        let mut control = draw.control();
        control[offset] ^= 1;
        let mut changed = pulse_header.clone();
        changed.control_witness = ControlWitness::try_from_slice(&control).unwrap();
        assert_eq!(
            validate_control(scope, current, &proposal, &changed, evidence),
            Err(BeaconError::Output)
        );
    }
    let mut wrong_parent = pulse_header;
    wrong_parent.parent_result.0[0] ^= 1;
    assert_eq!(
        validate_control(scope, current, &proposal, &wrong_parent, evidence),
        Err(BeaconError::Parent)
    );
    for proof in chain.certify_pq_boundary(&draw, Some(4)) {
        let receipt = verifier.verify(&proof).unwrap();
        let current = &receipt.commitment().schedule.current;
        let (proposal, mut plain) = headers(&receipt);
        assert_eq!(
            validate_control(scope, current, &proposal, &plain, None),
            Ok(None)
        );
        assert!(validate_control(scope, current, &proposal, &plain, evidence).is_err());
        plain.control_witness = freeze_header.control_witness;
        assert!(validate_control(scope, current, &proposal, &plain, None).is_err());
    }
}
