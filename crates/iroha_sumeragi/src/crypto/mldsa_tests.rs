//! Exercise the real detached signature path through the native core and DA code.
use super::*;
use crate::{
    availability::{PayloadAuthoring, PayloadBytes, verify_availability},
    crypto::{Crypto, Signer, SigningError, Verifier, form_qc, form_tc},
    message::{BlockHeader, TimeoutVote, Vote, VoteKind, WireMessage},
    preimage,
    testing::TEST_EPOCH,
    types::{ChainParams, Committee, ControlWitness, Hash32, HeightConfig, SIGNATURE_LEN},
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Algorithm, Hash, KeyPair};

#[derive(Clone)]
pub(crate) struct Native;
impl Crypto for Native {
    fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
        Hash32(Hash::new_from_chunks(chunks).into())
    }
    fn verify(&self, key: &PublicKey, preimage: &[u8], signature: &Signature) -> bool {
        verify(key, preimage, signature)
    }
    fn aggregate(&self, signatures: &[Signature]) -> Result<AggregateSignature, AggregationError> {
        aggregate(signatures)
    }
    fn verify_aggregate(&self, keys: &[&PublicKey], msg: &[u8], agg: &AggregateSignature) -> bool {
        verify_aggregate(keys, msg, agg)
    }
    fn verify_aggregate_multi(
        &self,
        groups: &[(Vec<&PublicKey>, Vec<u8>)],
        agg: &AggregateSignature,
    ) -> bool {
        verify_aggregate_multi(groups, agg)
    }
}

#[derive(Clone)]
pub(crate) struct Validator(PublicKey, KeyPair);
impl Signer for Validator {
    fn public_key(&self) -> &PublicKey {
        &self.0
    }
    fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
        let sig = iroha_crypto::consensus_sign_mldsa(self.1.private_key(), preimage)
            .map_err(|_| SigningError::Refused)?;
        Signature::from_mldsa(sig.payload()).ok_or(SigningError::InvalidInput)
    }
}
pub(crate) fn roster() -> (Committee, Vec<Validator>) {
    let mut validators: Vec<_> = (1..=4)
        .map(|seed| {
            let pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa).unwrap();
            Validator(
                PublicKey::new(pair.public_key().to_bytes().1.to_vec()).unwrap(),
                pair,
            )
        })
        .collect();
    validators.sort_by(|a, b| a.0.cmp(&b.0));
    let committee = Committee::new(validators.iter().map(|v| v.0.clone()).collect()).unwrap();
    (committee, validators)
}
const INSTANCE: Hash32 = Hash32([0x41; 32]);

#[test]
fn detached_votes_commit_and_timeout_survive_wire_without_suite_fallback() {
    let (committee, validators) = roster();
    let epoch = TEST_EPOCH.id;
    let verifier = Verifier::new(&Native, &INSTANCE, &epoch, &committee);
    let bh = Hash32([0x52; 32]);
    let result = Hash32([0x74; 32]);
    let make_qc = |kind| {
        let message = preimage::vote_preimage(kind, &INSTANCE, &epoch, 7, 1, &bh, &result);
        let votes: Vec<_> = [3, 0, 2]
            .into_iter()
            .map(|signer| {
                let key = &validators[signer as usize];
                let sig = key.sign(&message).unwrap();
                assert_eq!(
                    sig,
                    key.sign(&message).unwrap(),
                    "restart must reproduce exact votes"
                );
                let vote = Vote {
                    kind,
                    instance: INSTANCE,
                    epoch,
                    height: 7,
                    view: 1,
                    block_hash: bh,
                    result,
                    signer,
                    sig,
                };
                verifier.verify_vote(&vote).unwrap();
                vote
            })
            .collect();
        let qc = form_qc(&Native, 4, &votes.iter().collect::<Vec<_>>()).unwrap();
        verifier.verify_qc(&qc).unwrap();
        qc
    };
    let qc = make_qc(VoteKind::Commit);
    assert_eq!(qc.agg_sig.as_bytes().len(), 3 * ML_DSA_SIGNATURE_LEN);
    let msg = WireMessage::Qc(qc.clone());
    let encoded = msg.encode().unwrap();
    assert_eq!(WireMessage::decode(&encoded, encoded.len()).unwrap(), msg);
    let mut bad = qc.clone();
    bad.agg_sig.0[ML_DSA_SIGNATURE_LEN] ^= 1;
    assert!(verifier.verify_qc(&bad).is_err());
    verifier.verify_qc(&qc).unwrap();
    bad.agg_sig = AggregateSignature([0; SIGNATURE_LEN]);
    assert!(verifier.verify_qc(&bad).is_err());
    bad.agg_sig =
        AggregateSignature::from_mldsa(&qc.agg_sig.as_bytes()[ML_DSA_SIGNATURE_LEN..]).unwrap();
    assert!(verifier.verify_qc(&bad).is_err());
    let mut reversed = qc.agg_sig.as_bytes().to_vec();
    reversed.rotate_left(ML_DSA_SIGNATURE_LEN);
    bad.agg_sig = AggregateSignature::from_mldsa(&reversed).unwrap();
    assert!(verifier.verify_qc(&bad).is_err());
    let prepare = make_qc(VoteKind::Prepare);
    let timeouts: Vec<_> = [2, 0, 1]
        .into_iter()
        .map(|signer| {
            let high_pqc = (signer != 1).then(|| prepare.clone());
            let msg = preimage::tmo_preimage(
                &INSTANCE,
                &epoch,
                7,
                3,
                high_pqc.as_ref().map(|qc| qc.view),
            );
            TimeoutVote {
                instance: INSTANCE,
                epoch,
                height: 7,
                view: 3,
                high_pqc,
                signer,
                sig: validators[signer as usize].sign(&msg).unwrap(),
            }
        })
        .collect();
    let mut tc = form_tc(&Native, 4, &timeouts.iter().collect::<Vec<_>>()).unwrap();
    verifier.verify_tc(&tc).unwrap();
    // Resuming admission after a partial refusal must keep the first bundle
    // charged and reject migration to a different pool.
    let mut frame = WireMessage::Tc(Box::new(tc.clone()));
    let encoded = frame.encode().unwrap();
    let pool = iroha_allocation::AllocationBudget::new(32_000);
    let foreign = iroha_allocation::AllocationBudget::new(32_000);
    let hold = iroha_allocation::ChargedBuffer::<u8>::new(16_000, &pool).unwrap();
    assert!(!frame.owned_bytes_admitted_to(&pool));
    assert!(
        frame
            .admit_owned_bytes(&pool)
            .unwrap_err()
            .is_local_refusal()
    );
    assert!(!frame.owned_bytes_admitted_to(&pool));
    assert!(frame.admit_owned_bytes(&foreign).is_err());
    drop(hold);
    frame.admit_owned_bytes(&pool).unwrap();
    assert!(frame.owned_bytes_admitted_to(&pool));
    assert!(frame.clone().owned_bytes_admitted_to(&pool));
    assert!(!frame.owned_bytes_admitted_to(&foreign));
    assert_eq!(frame.encode().unwrap(), encoded);
    tc.entries[1].hq = Some(1);
    assert!(verifier.verify_tc(&tc).is_err());
    assert!(
        Committee::new(vec![
            validators[0].0.clone(),
            PublicKey::new(vec![3; 48]).unwrap()
        ])
        .is_err()
    );
}

#[test]
fn detached_availability_authenticates_original_manifest_and_every_row() {
    let (committee, validators) = roster();
    let mut epoch = TEST_EPOCH;
    epoch.da_layout.chunk_size_bytes = 8;
    epoch.da_layout.data_shards = 2;
    epoch.da_layout.parity_shards = 1;
    epoch.da_layout.max_payload_size_bytes = 64;
    let config = HeightConfig {
        committee,
        params: ChainParams::default(),
        epoch: Box::new(epoch),
    };
    let budget = AllocationBudget::new(1 << 20);
    let mut payload = PayloadBytes::from_untrusted(vec![3; 19]).unwrap();
    payload.admit(&budget).unwrap();
    let header = BlockHeader {
        instance: INSTANCE,
        epoch: config.epoch.id,
        height: 7,
        origin_view: 1,
        parent_hash: Hash32([2; 32]),
        parent_result: Hash32([3; 32]),
        payload_hash: preimage::payload_hash(&Native, payload.as_slice()),
        availability_digest: Hash32::ZERO,
        payload_len: 19,
        proposer: 2,
        skipped_leaders: vec![validators[0].0.clone()],
        control_witness: ControlWitness::empty(),
    };
    let output = PayloadAuthoring::new(header, payload)
        .complete(INSTANCE, &config, &budget, &Native, &validators[2])
        .unwrap_or_else(|(_, error)| panic!("author: {error:?}"));
    let header = output.body.header();
    let mut frame = output.body.availability().as_slice().to_vec();
    let check =
        |bytes: &[u8]| verify_availability(INSTANCE, &config, header, bytes, &Native).is_ok();
    assert!(check(&frame));
    let count = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
    assert_eq!(
        frame.len(),
        4 + count * 32 + (count + 1) * ML_DSA_SIGNATURE_LEN
    );
    for i in 0..=count {
        let at = 4 + count * 32 + i * ML_DSA_SIGNATURE_LEN;
        frame[at] ^= 1;
        assert!(!check(&frame));
        frame[at] ^= 1;
    }
    assert!(!check(
        &frame[..4 + count * 32 + (count + 1) * SIGNATURE_LEN]
    ));
}
