//! Signed native history and public sideframes supplied by an untrusted archive.
use super::*;
use crate::stock::{
    StockFinalityPolicyV1, StockHistoryV1, StockStatePolicyV1, StockSuccessorV1,
    tests::{EXECUTION_SEED, finality_keys, key, pq_verifier},
};
use iroha_crypto::Signature;
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof, pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};

fn wallet(chain: &NativeFinalityFixture) -> Result<StockBeaconVerifierV1> {
    StockBeaconVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        chain.chain_id(),
        chain.genesis_proof().committee.clone(),
        finality_keys(chain),
    )
}

fn sign(
    voter: &mut SumeragiPqVerifierV1,
    proof: SumeragiFinalityProof,
    next_keys: Option<Vec<PublicKey>>,
    beacon: Option<Vec<u8>>,
) -> StockSuccessorV1 {
    let challenge = voter
        .challenge_with_beacon(&proof, next_keys.as_deref(), beacon.as_deref())
        .unwrap();
    if beacon.is_some() {
        assert!(voter.challenge(&proof, next_keys.as_deref()).is_err());
    }
    let votes = (0..challenge.quorum() as u8)
        .map(|i| {
            (
                i,
                Signature::new(key(EXECUTION_SEED + i).private_key(), challenge.message()),
            )
        })
        .collect::<Vec<_>>();
    voter
        .verify_with_beacon(&proof, next_keys.as_deref(), &votes, beacon.as_deref())
        .unwrap();
    StockSuccessorV1 {
        proof,
        next_keys,
        votes,
        beacon,
    }
}

fn history(chain: &NativeFinalityFixture) -> StockHistoryV1 {
    let initial = chain.genesis_proof().committee.clone();
    let witnesses = initial
        .iter()
        .enumerate()
        .map(|(i, member)| (member.public_key.clone(), key(i as u8).public_key().clone()))
        .collect();
    let pins = StockFinalityPolicyV1 {
        genesis: chain.genesis().encode_wire().unwrap(),
        network: chain.network_id(),
        chain: chain.chain_id().to_owned(),
        initial,
        initial_keys: finality_keys(chain),
        schema: StockStatePolicyV1::Keyed([4; 32]),
        first: 2,
        last: 8,
        witnesses,
    };
    StockHistoryV1::new(
        &norito::encode_canonical(&pins).unwrap(),
        pins.network,
        None,
    )
    .unwrap()
}

#[test]
fn stock_beacon_authenticates_freeze_pulse_and_rotation_from_genesis() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("wallet-pq-beacon");
    let mut voter = pq_verifier(&chain, &[]);
    voter.require_native_mldsa_without_bls_beacon().unwrap();
    let mut reader = wallet(&chain).unwrap();
    let mut spending = history(&chain);
    let first = StockHistoryPageV1 {
        genesis: Some(chain.genesis_proof().clone()),
        successors: vec![],
    }
    .encode_frame()
    .unwrap();
    assert_eq!(reader.advance(&first).unwrap(), 1);
    assert_eq!(spending.advance(&first, 8).unwrap(), 1);
    let mut all = StockHistoryPageV1 {
        genesis: Some(chain.genesis_proof().clone()),
        successors: vec![],
    };
    let frame = |step: &StockSuccessorV1| {
        StockHistoryPageV1 {
            genesis: None,
            successors: vec![step.clone()],
        }
        .encode_frame()
        .unwrap()
    };

    // E0 prepares a replacement under a certified election seed. E1 repeats
    // the ceremony and activates that exact roster. H9 is signed by new seats.
    for b in [4u64, 8] {
        let round = chain.pq_beacon_round();
        let bytes = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
        let marker = round.freeze_marker(&bytes).unwrap();
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_beacon_freeze(block, &marker);
        let step = sign(&mut voter, proof, None, Some(bytes));
        let mut wrong = step.clone();
        wrong.beacon = None;
        assert!(reader.advance(&frame(&wrong)).is_err());
        wrong = step.clone();
        *wrong.beacon.as_mut().unwrap().last_mut().unwrap() ^= 1;
        assert!(reader.advance(&frame(&wrong)).is_err());
        assert!(spending.advance(&frame(&wrong), 8).is_err());
        wrong = step.clone();
        wrong.votes.pop();
        assert!(reader.advance(&frame(&wrong)).is_err());
        assert_eq!(reader.height(), b - 3);
        assert_eq!(spending.height(), b - 3);
        assert_eq!(reader.advance(&frame(&step)).unwrap(), b - 2);
        assert_eq!(spending.advance(&frame(&step), 8).unwrap(), b - 2);
        assert!(reader.advance(&frame(&step)).is_err());
        all.successors.push(step);

        let parent = *voter.frozen_beacon().unwrap().parent();
        let encode = |panel: &[u8]| {
            norito::encode_canonical(&fixture::opening(&round, parent, panel)).unwrap()
        };
        let opening = encode(&[0, 1]);
        let expected = reader.reconstruct(&opening).unwrap();
        let pulse = expected.pulse();
        let leader = expected.leader_seed();
        let election = expected.election_seed();
        assert!(
            reader
                .verify(&opening, &[0; 48], &leader, &election)
                .is_err()
        );
        assert!(reader.verify(&opening, &pulse, &election, &leader).is_err());
        assert!(reader.reconstruct(&encode(&[1, 3])).is_err());
        assert_eq!(
            reader
                .verify(&encode(&[1, 2]), &pulse, &leader, &election)
                .unwrap(),
            expected
        );
        // Even a genuine native QC over a substituted draw cannot get an
        // independent execution challenge.
        for offset in [0, 48, 80] {
            let mut control = expected.control();
            control[offset] ^= 1;
            let forged = chain.clone().certify_pq_draw(&control);
            assert!(
                voter
                    .challenge_with_beacon(&forged, None, Some(&opening))
                    .is_err()
            );
        }
        let proof = chain.certify_pq_draw(&expected.control());
        let mut step = sign(&mut voter, proof, None, Some(opening));
        step.beacon = None;
        assert!(reader.advance(&frame(&step)).is_err());
        step.beacon = Some(encode(&[1, 3]));
        assert!(spending.advance(&frame(&step), 8).is_err());
        // The signed decision stays identical when a different valid panel arrives.
        step.beacon = Some(encode(&[1, 2]));
        assert_eq!(reader.advance(&frame(&step)).unwrap(), b - 1);
        assert_eq!(spending.advance(&frame(&step), 8).unwrap(), b - 1);
        assert_eq!(reader.last_draw(), Some(expected));
        assert!(reader.reconstruct(&encode(&[0, 1])).is_err());
        all.successors.push(step);
        let [boundary, successor] = chain.certify_pq_boundary(&expected, (b == 4).then_some(4));
        let step = sign(&mut voter, boundary, Some(finality_keys(&chain)), None);
        let mut surplus = step.clone();
        surplus.beacon = Some(vec![1]);
        assert!(reader.advance(&frame(&surplus)).is_err());
        assert_eq!(reader.advance(&frame(&step)).unwrap(), b);
        assert_eq!(spending.advance(&frame(&step), 8).unwrap(), b);
        all.successors.push(step);
        let step = sign(&mut voter, successor, None, None);
        if b == 4 {
            assert_eq!(spending.advance(&frame(&step), 8).unwrap(), 5);
        } else {
            assert_ne!(step.proof.committee, chain.genesis_proof().committee);
        }
        assert_eq!(reader.advance(&frame(&step)).unwrap(), b + 1);
        all.successors.push(step);
    }
    let mut fresh = wallet(&chain).unwrap();
    let mut incomplete = all.clone();
    incomplete.successors[5].beacon = None;
    assert!(fresh.advance(&incomplete.encode_frame().unwrap()).is_err());
    assert_eq!(fresh.height(), 0);
    assert_eq!(fresh.last_draw(), None);
    assert_eq!(fresh.advance(&all.encode_frame().unwrap()).unwrap(), 9);
    assert_eq!(fresh.last_draw(), reader.last_draw());
}

#[test]
fn stock_beacon_refuses_permissioned_classical_or_bls_beacon_roots() {
    assert!(wallet(&NativeFinalityFixture::start_pq("fixed")).is_err());
    assert!(wallet(&NativeFinalityFixture::start("classical")).is_err());
    assert!(wallet(&NativeFinalityFixture::start_mldsa_npos("mixed")).is_err());
}
