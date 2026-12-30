//! Transport round trips and pair invariants independent of State authorization.

use super::super::{
    AxtProofEnvelope, AxtSpendNonceV1,
    tests::{sample_anchored_spend_draft, sample_asset_handle, sample_finalized_spend_anchor},
};
use super::*;
use iroha_crypto::{Algorithm, KeyPair};

fn signed_pair() -> [AxtAnchoredSpendV1; 2] {
    let issuer = KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519);
    let handle = sample_asset_handle();
    let context = handle.issuer_context;
    let anchor =
        sample_finalized_spend_anchor(context.network_id, context.asset_dsid, handle.target_lane);
    let mut next = handle.draft();
    next.sub_nonce += 1;
    let next = next
        .sign_by_issuer_v1(context, issuer.private_key())
        .unwrap();
    let mut drafts = [handle, next].map(|handle| sample_anchored_spend_draft(handle, &anchor));
    drafts[1].source_occurrence.delta_index = 1;
    drafts[1].source_occurrence.pair_ordinal = 1;
    let mut claims = drafts
        .each_ref()
        .map(|draft| draft.source_occurrence.remote_spend_claim_commitment);
    claims.sort_unstable();
    assert_ne!(claims[0], claims[1]);
    let mut envelope: AxtProofEnvelope =
        norito::decode_canonical(&drafts[0].proof.as_ref().unwrap().payload).unwrap();
    envelope
        .fastpq_binding
        .as_mut()
        .unwrap()
        .remote_spend_intent_commitments = claims.to_vec();
    let payload = norito::encode_canonical(&envelope).unwrap();
    drafts.map(|mut draft| {
        draft.proof.as_mut().unwrap().payload.clone_from(&payload);
        let nonce =
            AxtSpendNonceV1::try_new([draft.source_occurrence.delta_index as u8 + 1; 32]).unwrap();
        let mut spend = draft
            .sign_by_issuer_v1(anchor, 100, nonce, issuer.private_key())
            .unwrap();
        // Opaque bytes here. Certified evidence and proof verification belong to Core.
        spend.source_evidence = vec![0x8B; 256];
        spend
    })
}

#[test]
fn pair_roundtrip_preserves_both_signed_uses_in_caller_order() {
    let issuer = KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519);
    let mut spends = signed_pair();
    spends.reverse();
    let pair = AxtAnchoredSpendPairV1::from_spends(&spends).unwrap();
    let bytes = norito::encode_canonical(&pair).unwrap();
    let decoded: AxtAnchoredSpendPairV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(decoded, pair);
    let expanded = decoded.into_spends().unwrap();
    assert_eq!(expanded, spends);
    for spend in &expanded {
        spend
            .verify_issuer_signatures_v1(
                spend.draft.handle.issuer_context,
                spend.authorization.anchor,
                issuer.public_key(),
            )
            .unwrap();
    }
    assert!(norito::decode_canonical::<AxtAnchoredSpendV1>(&bytes).is_err());
    let alternate =
        norito::encode_canonical_with_layout(&pair, norito::core::WireLayout::Fixed).unwrap();
    assert!(norito::decode_canonical::<AxtAnchoredSpendPairV1>(&alternate).is_err());
}

#[test]
fn pair_rejects_nonidentical_shared_inputs() {
    let original = signed_pair();
    let pack = |spends: &[AxtAnchoredSpendV1; 2]| AxtAnchoredSpendPairV1::from_spends(spends);
    let mut pair = original.clone();
    pair[1].draft.proof.as_mut().unwrap().payload[0] ^= 1;
    assert_eq!(pack(&pair), Err(PairError::Proof));
    pair[1].draft.proof = None;
    assert_eq!(pack(&pair), Err(PairError::Proof));
    let mut pair = original.clone();
    pair[1].source_evidence[0] ^= 1;
    assert_eq!(pack(&pair), Err(PairError::Source));
    let mut pair = original;
    pair[1].draft.source_receipt.source_tx_index += 1;
    assert_eq!(pack(&pair), Err(PairError::Source));
}

#[test]
fn same_delta_in_different_transcripts_identifies_distinct_transfers() {
    let mut pair = AxtAnchoredSpendPairV1::from_spends(&signed_pair()).unwrap();
    let [first, second] = &mut pair.members;
    second.source_occurrence.delta_index = first.source_occurrence.delta_index;
    second.source_occurrence.transcript_index = first.source_occurrence.transcript_index + 1;
    assert_eq!(pair.check(), Ok(()));
}

#[test]
fn pair_rechecks_untrusted_members_before_expansion() {
    let pair = AxtAnchoredSpendPairV1::from_spends(&signed_pair()).unwrap();
    let reject = |change: fn(&mut AxtAnchoredSpendPairV1), expected| {
        let mut changed = pair.clone();
        change(&mut changed);
        let encoded = norito::encode_canonical(&changed).unwrap();
        let decoded: AxtAnchoredSpendPairV1 = norito::decode_canonical(&encoded).unwrap();
        assert_eq!(decoded.into_spends().unwrap_err(), expected);
    };
    reject(|p| p.proof.payload.clear(), PairError::Proof);
    reject(|p| p.proof.expiry_slot = None, PairError::Proof);
    reject(
        |p| p.members[0].authorization.expiry_slot += 1,
        PairError::Proof,
    );
    reject(|p| p.source_evidence.clear(), PairError::Source);
    reject(
        |p| p.members[1].authorization.anchor.finalized_height += 1,
        PairError::Source,
    );
    reject(
        |p| p.members[1].source_occurrence.source_tx_index += 1,
        PairError::Source,
    );
    reject(
        |p| p.members[1].authorization.nonce = p.members[0].authorization.nonce,
        PairError::Nonce,
    );
    reject(
        |p| p.members[1].source_occurrence.delta_index = 0,
        PairError::Occurrence,
    );
    reject(
        |p| p.members[1].source_occurrence.pair_ordinal = 0,
        PairError::Occurrence,
    );
}

#[test]
fn pair_bounds_the_complete_frame_and_carries_each_large_buffer_once() {
    // Exercise transport size independently of proof and opening content.
    let mut spends = signed_pair();
    for spend in &mut spends {
        spend
            .draft
            .proof
            .as_mut()
            .unwrap()
            .payload
            .resize(975_095, 0x8A);
        spend.source_evidence.resize(36_000, 0x8B);
    }
    let pair = AxtAnchoredSpendPairV1::from_spends(&spends).unwrap();
    let bytes = norito::encode_canonical(&pair).unwrap();
    assert!(bytes.len() <= MAX_CONTRACT_ARGUMENT_RECORD_BYTES);
    assert!(norito::canonical_frame_len(&spends).unwrap() > MAX_CONTRACT_ARGUMENT_RECORD_BYTES);
    let mut decoded: AxtAnchoredSpendPairV1 = norito::decode_canonical(&bytes).unwrap();
    decoded
        .source_evidence
        .resize(MAX_CONTRACT_ARGUMENT_RECORD_BYTES, 0);
    assert_eq!(decoded.into_spends().unwrap_err(), PairError::TooLarge);
    spends[0]
        .source_evidence
        .resize(MAX_CONTRACT_ARGUMENT_RECORD_BYTES, 0);
    assert_eq!(
        AxtAnchoredSpendPairV1::from_spends(&spends).unwrap_err(),
        PairError::TooLarge
    );
}
