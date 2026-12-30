//! One missing incumbent and a restart during public reconstruction.
use super::*;
use iroha_data_model::sumeragi_finality::{
    pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};

#[path = "tests/live.rs"]
mod live;

#[path = "tests/rotation.rs"]
mod rotation;

#[test]
fn encrypted_custody_to_signed_freeze_and_two_recovery_panels() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("sumeragi-pq-beacon");
    let round = chain.pq_beacon_round();
    let keys = fixture::validators();
    // Three independent recipients respond. Seat three is offline throughout.
    let recipients = (0..3)
        .map(|_| ceremony::generate_keypair().unwrap())
        .collect::<Vec<_>>();
    let registrations = recipients
        .iter()
        .zip(&keys)
        .map(|(key, signer)| ceremony::register(&round, signer, key).unwrap())
        .collect::<Vec<_>>();
    let mut deals = Vec::new();
    let mut retained = Vec::new();
    for signer in keys.iter().take(3) {
        let deliveries = ceremony::deal(&round, signer, &registrations).unwrap();
        let mut receipts = Vec::new();
        for (index, delivery) in deliveries.iter().enumerate() {
            let (_, receipt) = ceremony::receive(
                &round,
                &keys[index],
                &recipients[index],
                delivery,
                |record| {
                    retained.push(norito::encode_canonical(record).unwrap());
                    Ok(())
                },
            )
            .unwrap();
            receipts.push(receipt);
        }
        deals.push(DealV1 {
            commitment: deliveries[0].commitment.clone(),
            signature: deliveries[0].signature.clone(),
            receipts,
        });
    }
    let proposal = ProposalV1::new(&round, deals).unwrap();
    assert_eq!(proposal.control().as_slice().len(), 48);
    let mut reader = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_beacon_freeze(block, proposal.control().as_slice());
    let parent = reader.verify(&proof).unwrap();
    let mut different = proposal.evidence().to_vec();
    *different.last_mut().unwrap() ^= 1;
    assert!(ProducerV1::from_parent(&round, &parent, &different).is_err());
    let root = tempfile::tempdir().unwrap();
    let archive = iroha_fs::OwnerDirectory::open(root.path())
        .unwrap()
        .create_private_child("archive")
        .unwrap();
    assert!(ProposalV1::check(&round, &ControlWitness::empty(), proposal.evidence()).is_err());
    let reviewed = ProposalV1::check(&round, proposal.control(), proposal.evidence()).unwrap();
    let mut signed = None;
    let mut expected = None;
    for panel in [[0, 1], [2, 1]] {
        // Re-open only the original encrypted delivery and key, then release
        // a subset. The second run starts with a new public reducer.
        let mut producer = reviewed.commit(&parent, &archive).unwrap();
        for dealer in [2, 0, 1] {
            for seat in panel {
                assert!(producer.outcome().unwrap().is_none());
                let restore = || {
                    let delivery =
                        ceremony::DeliveryV1::decode(&retained[dealer * 3 + seat]).unwrap();
                    ceremony::restore(&round, &keys[seat], &recipients[seat], &delivery).unwrap()
                };
                let mut bad = restore().release(producer.frozen()).unwrap();
                bad.coefficients[0][0] ^= 1;
                assert!(producer.accept(dealer as u8, bad).is_err());
                for first in [true, false] {
                    let public = restore().release(producer.frozen()).unwrap();
                    assert_eq!(producer.accept(dealer as u8, public).unwrap(), first);
                }
            }
        }
        let (result, wire) = producer.outcome().unwrap().unwrap();
        let independent = round.freeze(&parent, proposal.evidence()).unwrap();
        assert_eq!(independent.verify_opening(&wire).unwrap(), result);
        assert_eq!(*expected.get_or_insert(result), result);
        let proposal = producer.proposal().unwrap().unwrap();
        assert_eq!(proposal.evidence(), wire);
        assert!(PulseProposalV1::check(&independent, &ControlWitness::empty(), &wire).is_err());
        let checked = PulseProposalV1::check(&independent, proposal.control(), &wire).unwrap();
        let pulse = signed.get_or_insert_with(|| {
            let proof = chain.certify_pq_draw(checked.control().as_slice());
            reader.verify(&proof).unwrap()
        });
        assert!(checked.commit(&independent, &parent, &archive).is_err());
        assert_eq!(
            checked.commit(&independent, pulse, &archive).unwrap(),
            result
        );
        assert_eq!(
            pulse.pq_beacon_seeds(),
            Some([result.leader_seed(), result.election_seed()])
        );
    }
}
