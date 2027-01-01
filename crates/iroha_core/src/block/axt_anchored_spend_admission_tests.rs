// First-release AXT carrier admission controls for signed source-anchored spends.

use super::*;
use crate::{
    block::valid::{
        axt_fastpq_proof_verification_count, check_axt_spend_claims, map_axt_fastpq_error,
        map_axt_proof_envelope_error, reset_axt_fastpq_proof_verification_count,
        validate_axt_envelopes,
    },
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    NetworkId,
    nexus::{
        AssetHandleDraft, AxtAnchoredSpendDraftV1, AxtAnchoredSpendV1, AxtBinding, AxtDescriptor,
        AxtEnvelopeRecord, AxtFastpqBinding, AxtFinalizedSpendAnchorV1, AxtHandleIssuerContextV1,
        AxtHandleReplayKey, AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot, AxtProofEnvelope,
        AxtSourceSuccessReceiptV1, AxtSourceTransferOccurrenceV1, AxtSpendNonceV1, GroupBinding,
        HandleBudget, HandleSubject, ProofBlob, RemoteSpendIntent, SpendOp, UniversalAccountId,
        compute_remote_spend_intent_commitment_v1,
    },
};
use iroha_primitives::{numeric::Quantity, time::TimeSource};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub(in crate::block) fn signed_spend(binding: AxtBinding) -> AxtAnchoredSpendV1 {
    let issuer = KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519);
    let dsid = DataSpaceId::new(7);
    let lane = LaneId::new(0);
    let genesis = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"axt-v1-genesis"));
    let network_id = NetworkId::from_genesis_hash(genesis);
    let asset =
        AssetDefinitionId::from_uuid_bytes([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1])
            .expect("canonical asset id");
    let context = AxtHandleIssuerContextV1 {
        network_id,
        asset_dsid: dsid,
        asset_definition_incarnation: iroha_data_model::nexus::AxtAssetIncarnationV1::derive(
            &network_id,
            &asset,
            &HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"asset registration")),
            &Hash::new(b"asset execution"),
            0,
        ),
        issuer: UniversalAccountId::from_hash(Hash::new(b"axt-v1-issuer")),
        issuer_manifest_root: [0x5A; 32],
        code_root: [0xC0; 32],
        abi_version: 1,
        abi_hash: [0xAB; 32],
    };
    let handle = AssetHandleDraft {
        asset_definition_id: asset.clone(),
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: iroha_test_samples::ALICE_ID.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: Quantity::from(10_u64),
            per_use: Some(Quantity::from(5_u64)),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: b"settlement".to_vec(),
            epoch_id: 1,
        },
        target_lane: lane,
        axt_binding: binding,
        manifest_view_root: [0x5A; 32],
        expiry_slot: 100,
        max_clock_skew_ms: Some(0),
    }
    .sign_by_issuer_v1(context, issuer.private_key())
    .expect("issuer signs reusable handle");
    let intent = RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            asset_definition_id: asset,
            kind: "transfer".into(),
            from: handle.subject.account.clone(),
            to: iroha_test_samples::BOB_ID.to_string(),
            amount: Some(Quantity::from(5_u64)),
        },
    };
    let claim = compute_remote_spend_intent_commitment_v1(
        AxtHandleReplayKey::from_handle(dsid, &handle),
        &intent.op.asset_definition_id,
        &intent.op.kind,
        &intent.op.from,
        &intent.op.to,
        intent.op.amount.as_ref().expect("clear amount"),
    );
    let anchor = AxtFinalizedSpendAnchorV1 {
        network_id,
        genesis_hash: *network_id.as_bytes(),
        dataspace_id: dsid,
        lane_id: lane,
        lane_incarnation: Hash::new(b"lane incarnation"),
        finalized_height: 2,
        block_header_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"source block",
        )),
        quorum_certificate_digest: Hash::new(b"source QC"),
        committee_digest: Hash::new(b"source committee"),
        pre_state_root: Hash::new(b"source prestate").into(),
        post_state_root: Hash::new(b"source poststate").into(),
        transaction_set_digest: Hash::new(b"source transaction set"),
        da_manifest_digest: Hash::new(b"source DA"),
    };
    let receipt = AxtSourceSuccessReceiptV1 {
        finalized_anchor_digest: anchor.digest_v1(),
        source_tx_commitment: [0xAA; 32],
        source_tx_index: 0,
        post_transaction_state_root: [0xBB; 32],
        effect_set_digest: [0xCC; 32],
    };
    let occurrence = AxtSourceTransferOccurrenceV1 {
        source_tx_commitment: receipt.source_tx_commitment,
        source_success_receipt_digest: receipt.digest_v1(),
        source_tx_index: receipt.source_tx_index,
        transcript_index: 0,
        delta_index: 0,
        pair_ordinal: 0,
        transfer_digest: [0xDD; 32],
        remote_spend_claim_commitment: claim,
    };
    let proof = AxtProofEnvelope {
        dsid,
        manifest_root: handle.manifest_view_root,
        da_commitment: Some(anchor.da_manifest_digest.into()),
        proof: vec![0xA5, 0x5A],
        fastpq_binding: Some(AxtFastpqBinding {
            parameter: "fastpq-state-transition-stark-v1".into(),
            source_dsid: dsid.as_u64(),
            source_dataspace: "source".into(),
            source_receipt_id: "receipt".into(),
            source_tx_commitment: hex::encode(receipt.source_tx_commitment),
            claim_type: "tx_predicate".into(),
            claim_digest: "bb".repeat(32),
            witness_commitment: "cc".repeat(32),
            policy_commitment: "dd".repeat(32),
            verified_effect_type: "transfer".into(),
            corridor: "test".into(),
            verifier_id: "fastpq".into(),
            verifier_version: "v1".into(),
            target_dsids: vec![dsid.as_u64()],
            effect_binding: None,
            remote_spend_intent_commitments: vec![claim],
        }),
        committed_amount: Some(5),
        amount_commitment: None,
    };
    AxtAnchoredSpendDraftV1 {
        handle,
        intent,
        proof: Some(ProofBlob {
            payload: norito::to_bytes(&proof).expect("proof envelope"),
            expiry_slot: Some(100),
        }),
        amount: Some(Quantity::from(5_u64)),
        amount_commitment: None,
        source_receipt: receipt,
        source_occurrence: occurrence,
    }
    .sign_by_issuer_v1(
        anchor,
        100,
        AxtSpendNonceV1::try_new([0x77; 32]).expect("nonce"),
        issuer.private_key(),
    )
    .expect("issuer signs exact spend")
}

pub(in crate::block) fn test_block(
    envelopes: Vec<AxtEnvelopeRecord>,
    snapshot: AxtPolicySnapshot,
) -> SignedBlock {
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let signer = crate::block::checked_keypair();
    let mut block: SignedBlock = BlockBuilder::new_with_time_source(Vec::new(), time_source)
        .chain(0, None)
        .sign(signer.private_key())
        .unpack(|_| {})
        .into();
    block
        .set_execution_outputs(
            crate::execution_output_test_support::structural_network_outputs(
                &block,
                &Vec::<HashOf<TransactionEntrypoint>>::new(),
                Vec::<TransactionResultInner>::new(),
            ),
            u64::try_from(block.network_entrypoint_count()).expect("fixture input count"),
            BTreeMap::new(),
            envelopes,
            snapshot,
            BTreeSet::new(),
            &crate::execution_output_test_support::structural_output_limits(),
        )
        .expect("test block carries canonical outputs");
    block
}

pub(in crate::block) fn test_state() -> State {
    State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn signed_envelope(spend: AxtAnchoredSpendV1) -> AxtEnvelopeRecord {
    let descriptor = AxtDescriptor {
        dsids: vec![DataSpaceId::new(7)],
        touches: Vec::new(),
    };
    AxtEnvelopeRecord {
        binding: descriptor.binding().expect("descriptor binding"),
        lane: LaneId::new(0),
        descriptor,
        touches: Vec::new(),
        proofs: Vec::new(),
        spends: vec![spend],
        commit_height: 1,
    }
}

#[test]
fn local_fastpq_allocation_refusal_defers_without_axt_reject_reason() {
    let deferred = map_axt_fastpq_error(
        &(fastpq_prover::Error::LocalAllocationUnavailable {
            context: "axt test allocation",
        }),
        "FASTPQ verification failed",
        1,
        DataSpaceId::new(7),
        LaneId::new(0),
    );
    assert!(matches!(
        deferred,
        BlockValidationError::ExecutionDeferred(reason)
            if reason.reason() == ivm::error::ExecutionDeferral::AllocationUnavailable
    ));
    let deferred = map_axt_fastpq_error(
        &crate::execution_attempt::tests::refused_fastpq_decode(),
        "FASTPQ verification failed",
        1,
        DataSpaceId::new(7),
        LaneId::new(0),
    );
    assert!(matches!(
        deferred,
        BlockValidationError::ExecutionDeferred(reason) if reason.decode_refusal().is_some()
    ));
    let invalid = map_axt_fastpq_error(
        &(fastpq_prover::Error::CommitmentMismatch),
        "FASTPQ verification failed",
        1,
        DataSpaceId::new(7),
        LaneId::new(0),
    );
    assert!(matches!(
        invalid,
        BlockValidationError::AxtEnvelopeValidationFailed(details)
            if details.reason == AxtRejectReason::Proof
    ));
}

#[test]
fn local_axt_envelope_decode_refusal_defers_and_malformed_envelope_rejects() {
    let envelope = AxtProofEnvelope {
        dsid: DataSpaceId::new(7),
        manifest_root: [7; 32],
        da_commitment: None,
        proof: vec![7; 64],
        fastpq_binding: None,
        committed_amount: None,
        amount_commitment: None,
    };
    let bytes = norito::to_bytes(&envelope).expect("encode fixture envelope");
    let refused = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
        || {
            ivm::codec::decode_canonical_norito::<AxtProofEnvelope>(&bytes)
                .err()
                .expect("a zero-allocation scope refuses the decode")
        },
    );
    assert!(matches!(refused, ivm::VMError::Deferred(_)));
    assert!(matches!(
        map_axt_proof_envelope_error(refused, 1, DataSpaceId::new(7), LaneId::new(0)),
        BlockValidationError::ExecutionDeferred(_)
    ));
    let malformed = ivm::codec::decode_canonical_norito::<AxtProofEnvelope>(b"not a norito frame")
        .err()
        .expect("malformed envelope bytes");
    assert!(matches!(
        map_axt_proof_envelope_error(malformed, 1, DataSpaceId::new(7), LaneId::new(0)),
        BlockValidationError::AxtEnvelopeValidationFailed(details)
            if details.reason == AxtRejectReason::Proof
                && details.snapshot_version == Some(1)
    ));
}

/// A validator whose decoder capacity is exhausted defers block validation; it
/// never rejects a block as carrying a malformed AXT proof envelope.
#[test]
fn proof_envelope_decode_refusal_defers_instead_of_rejecting_block() {
    let dsid = DataSpaceId::UNIVERSAL;
    let lane = LaneId::SINGLE;
    let manifest_root = [0x5A; 32];
    let descriptor = AxtDescriptor {
        dsids: vec![dsid],
        touches: Vec::new(),
    };
    let proof = AxtProofEnvelope {
        dsid,
        manifest_root,
        da_commitment: None,
        proof: vec![0xA5, 0x5A],
        fastpq_binding: None,
        committed_amount: None,
        amount_commitment: None,
    };
    let envelope = AxtEnvelopeRecord {
        binding: descriptor.binding().expect("descriptor binding"),
        lane,
        descriptor,
        touches: Vec::new(),
        proofs: vec![iroha_data_model::nexus::AxtProofFragment {
            dsid,
            proof: ProofBlob {
                payload: norito::to_bytes(&proof).expect("proof envelope"),
                expiry_slot: None,
            },
        }],
        spends: Vec::new(),
        commit_height: 1,
    };
    // Install the policy before block start so validation sees it even when
    // this fresh State has no authenticated ledger time for a query snapshot.
    let mut state = test_state();
    state.set_axt_policy(
        dsid,
        AxtPolicyEntry {
            manifest_root,
            target_lane: lane,
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 1,
        },
    );
    let mut block = test_block(vec![envelope], AxtPolicySnapshot::default());
    let state_block = state.block(block.header());
    let snapshot = state_block.axt_block_start_snapshot().policy_snapshot();
    assert_eq!(snapshot.entries.len(), 1, "the fixture policy is installed");
    assert_eq!(snapshot.entries[0].dsid, dsid);
    block
        .replace_axt_policy_snapshot_for_testing(snapshot.clone())
        .expect("test block has outputs");
    let exhausted =
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let refused = norito::core::with_decode_limits_scope(exhausted, || {
        validate_axt_envelopes(&block, &state_block)
    });
    assert!(
        matches!(
            &refused,
            Err(BlockValidationError::ExecutionDeferred(owner)) if owner.decode_refusal().is_some()
        ),
        "local decoder capacity cannot reject a block: {refused:?}"
    );
    let decoded = validate_axt_envelopes(&block, &state_block);
    assert!(
        matches!(
            &decoded,
            Err(BlockValidationError::AxtEnvelopeValidationFailed(details))
                if details.reason == AxtRejectReason::Proof
                    && details.message == "FASTPQ proof envelope is missing fastpq_binding"
        ),
        "with capacity the same envelope decodes: {decoded:?}"
    );
}

fn empty_envelope(commit_height: u64) -> AxtEnvelopeRecord {
    let descriptor = AxtDescriptor {
        dsids: vec![DataSpaceId::new(7)],
        touches: Vec::new(),
    };
    AxtEnvelopeRecord {
        binding: descriptor.binding().expect("descriptor binding"),
        lane: LaneId::new(0),
        descriptor,
        touches: Vec::new(),
        proofs: Vec::new(),
        spends: Vec::new(),
        commit_height,
    }
}

#[test]
fn envelope_commit_height_must_match_block_height() {
    for height in [0, 2] {
        let state = test_state();
        let block = test_block(vec![empty_envelope(height)], AxtPolicySnapshot::default());
        let state_block = state.block(block.header());
        assert!(matches!(
            validate_axt_envelopes(&block, &state_block),
            Err(BlockValidationError::AxtEnvelopeValidationFailed(details))
                if details.reason == AxtRejectReason::Descriptor
                    && details.message.contains("commit height")
        ));
    }
}

#[test]
fn resultless_carrier_cannot_borrow_live_policy_snapshot() {
    let state = test_state();
    let block = test_block(vec![empty_envelope(1)], AxtPolicySnapshot::default())
        .canonical_resultless_proposal()
        .expect("valid fixture proposal projection");
    let state_block = state.block(block.header());
    assert!(matches!(
        validate_axt_envelopes(&block, &state_block),
        Err(BlockValidationError::AxtEnvelopeValidationFailed(details))
            if details.reason == AxtRejectReason::MissingPolicy
                && details.snapshot_version.is_none()
    ));
}

#[test]
fn embedded_policy_snapshot_must_be_canonical() {
    let state = test_state();
    let base = test_block(vec![empty_envelope(1)], AxtPolicySnapshot::default());
    let policy = AxtPolicyEntry {
        manifest_root: [0x42; 32],
        target_lane: LaneId::new(0),
        active_handle_era: 1,
        next_handle_counter: 1,
        current_slot: 1,
    };
    let first = AxtPolicyBinding {
        dsid: DataSpaceId::new(1),
        policy,
    };
    let second = AxtPolicyBinding {
        dsid: DataSpaceId::new(2),
        policy,
    };
    let invalid_rows = [vec![first, first], vec![second, first]];
    for entries in invalid_rows {
        let mut block = base.clone();
        block
            .replace_axt_policy_snapshot_for_testing(AxtPolicySnapshot {
                version: AxtPolicySnapshot::compute_version(&entries),
                entries,
            })
            .expect("test block has outputs");
        let state_block = state.block(block.header());
        assert!(matches!(
            validate_axt_envelopes(&block, &state_block),
            Err(BlockValidationError::AxtEnvelopeValidationFailed(details))
                if details.reason == AxtRejectReason::PolicyDenied
                    && details.message.contains("invalid AXT policy snapshot")
        ));
    }
}

#[test]
fn signed_spend_without_original_execution_rejects_before_fastpq_verification() {
    let descriptor = AxtDescriptor {
        dsids: vec![DataSpaceId::new(7)],
        touches: Vec::new(),
    };
    let binding = descriptor.binding().expect("descriptor binding");
    let signed = signed_spend(binding);
    assert!(signed.issuer_payload_v1().is_ok());
    reset_axt_fastpq_proof_verification_count();
    let state = test_state();
    let block = test_block(vec![signed_envelope(signed)], AxtPolicySnapshot::default());
    let state_block = state.block(block.header());
    let err =
        validate_axt_envelopes(&block, &state_block).expect_err("signed wire is not execution");
    let BlockValidationError::AxtEnvelopeValidationFailed(details) = err else {
        panic!("expected typed AXT rejection: {err:?}")
    };
    assert_eq!(details.reason, AxtRejectReason::Proof);
    assert_eq!(
        details.message,
        "AXT spends require the exact sealed execution output"
    );
    assert_eq!(axt_fastpq_proof_verification_count(), 0);
}

#[test]
fn inline_spend_claims_match_exact_public_amount_and_defer_local_refusal() {
    let signed = signed_spend(AxtBinding::new([7; 32]));
    let one = std::slice::from_ref(&signed);
    check_axt_spend_claims(one).expect("one signed use consumes the inline proof's only claim");
    let exhausted =
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    assert!(matches!(
        norito::core::with_decode_limits_scope(exhausted, || check_axt_spend_claims(one)),
        Err(ivm::VMError::Deferred(_))
    ));
    let mut missing = signed.clone();
    missing.draft.proof = None;
    let mut changed = signed.clone();
    changed
        .draft
        .source_occurrence
        .remote_spend_claim_commitment[0] ^= 1;
    let mut wrong_amount = signed.clone();
    wrong_amount.draft.intent.op.amount = Some(Quantity::from(4_u64));
    let mut wrong_mirror = signed.clone();
    wrong_mirror.draft.amount = Some(Quantity::from(4_u64));
    let mut wrong_expiry = signed.clone();
    wrong_expiry.draft.proof.as_mut().unwrap().expiry_slot = Some(101);
    for bad in [missing, changed, wrong_amount, wrong_mirror, wrong_expiry] {
        assert!(matches!(
            check_axt_spend_claims(&[bad]),
            Err(ivm::VMError::Trap(_))
        ));
    }
    assert!(check_axt_spend_claims(&[signed.clone(), signed]).is_err());
}

#[test]
fn inline_shared_proofs_require_exact_consumption_in_one_envelope() {
    // Exercise only the claim comparison. These modified test statements
    // cannot pass the independent issuer, source or execution seal checks.
    let mut first = signed_spend(AxtBinding::new([7; 32]));
    let mut second = first.clone();
    second.draft.handle.sub_nonce += 1;
    let claim = ivm_abi::axt::expected_model_remote_spend_intent_commitment_v1(
        &second.draft.handle,
        &second.draft.intent,
        second.draft.intent.op.amount.as_ref().unwrap(),
    );
    second.draft.source_occurrence.remote_spend_claim_commitment = claim;
    let proof = first.draft.proof.as_mut().unwrap();
    let mut envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof.payload).unwrap();
    let claims = &mut envelope
        .fastpq_binding
        .as_mut()
        .unwrap()
        .remote_spend_intent_commitments;
    claims.push(claim);
    claims.sort_unstable();
    proof.payload = norito::to_bytes(&envelope).unwrap();
    second.draft.proof.clone_from(&first.draft.proof);
    check_axt_spend_claims(&[first.clone(), second.clone()]).expect("all shared claims consumed");
    assert!(check_axt_spend_claims(std::slice::from_ref(&first)).is_err());
    assert!(check_axt_spend_claims(std::slice::from_ref(&second)).is_err());
    envelope.proof.push(7);
    second.draft.proof.as_mut().unwrap().payload = norito::to_bytes(&envelope).unwrap();
    assert!(check_axt_spend_claims(&[first, second]).is_err());
}

#[test]
fn malformed_signed_spends_are_all_rejected_before_verifier_dispatch() {
    let descriptor = AxtDescriptor {
        dsids: vec![DataSpaceId::new(7)],
        touches: Vec::new(),
    };
    let signed = signed_spend(descriptor.binding().expect("descriptor binding"));
    let mut wrong_signature = signed.clone();
    wrong_signature.authorization.issuer_signature = Signature::from_bytes(&[0x11; 64]);
    let mut wrong_receipt = signed.clone();
    wrong_receipt.draft.source_receipt.effect_set_digest = [0x22; 32];
    let mut wrong_occurrence = signed.clone();
    wrong_occurrence.draft.source_occurrence.pair_ordinal += 1;
    for spend in [wrong_signature, wrong_receipt, wrong_occurrence] {
        reset_axt_fastpq_proof_verification_count();
        let state = test_state();
        let block = test_block(vec![signed_envelope(spend)], AxtPolicySnapshot::default());
        let state_block = state.block(block.header());
        assert!(matches!(
            validate_axt_envelopes(&block, &state_block),
            Err(BlockValidationError::AxtEnvelopeValidationFailed(details))
                if details.reason == AxtRejectReason::Proof
        ));
        assert_eq!(axt_fastpq_proof_verification_count(), 0);
    }
}

#[test]
fn retired_fragment_envelope_cannot_decode_as_signed_spend_wire() {
    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(
        name = "test::RetiredFragmentEnvelope",
        frame = "iroha_data_model::nexus::axt::AxtEnvelopeRecord"
    )]
    struct RetiredFragmentEnvelope {
        binding: AxtBinding,
        lane: LaneId,
        descriptor: AxtDescriptor,
        touches: Vec<iroha_data_model::nexus::AxtTouchFragment>,
        proofs: Vec<iroha_data_model::nexus::AxtProofFragment>,
        handles: Vec<u8>,
        commit_height: u64,
    }
    let descriptor = AxtDescriptor {
        dsids: vec![DataSpaceId::new(7)],
        touches: Vec::new(),
    };
    let retired = RetiredFragmentEnvelope {
        binding: descriptor.binding().expect("descriptor binding"),
        lane: LaneId::new(0),
        descriptor,
        touches: Vec::new(),
        proofs: Vec::new(),
        handles: vec![1],
        commit_height: 1,
    };
    let wire = norito::to_bytes(&retired).expect("retired frame");
    assert!(norito::decode_from_bytes::<AxtEnvelopeRecord>(&wire).is_err());
}
