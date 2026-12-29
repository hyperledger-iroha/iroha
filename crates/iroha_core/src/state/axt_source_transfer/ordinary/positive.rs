//! Prove all ordered uses from the finalized transfer tape with one compact AXT artifact.

use std::collections::BTreeMap;

use fastpq_prover::{
    AXT_DEFAULT_PARAMETER, axt_proof_blob_from_bound_batch, bind_axt_batch_with_proof_metadata,
    gadgets::public_transfer_statement::{PublicTransferLimits, TransferSmtBuildLimits},
    offline_compact::{VerificationLimits, quantity_profile_id},
    set_axt_remote_spend_claims, set_axt_source_transfer_occurrences, transition_batch_from_model,
};
use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::{
    fastpq::{
        FastpqAxtCompactArtifactV1, FastpqOrdinarySourceStatementOpeningV1, FastpqPublicInputs,
        FastpqPublicTransferDeltaV1, FastpqTransitionBatch, TRANSFER_TRANSCRIPTS_METADATA_KEY,
        TransferTranscript,
    },
    nexus::{
        AxtAnchoredSpendV1, AxtEffectBinding, AxtFastpqBinding, AxtHandleReplayKey,
        AxtRemoteSpendClaimV1, AxtSourceTransferOccurrenceV1, AxtSpendNonceV1,
        axt_source_transfer_digest_v1, compute_remote_spend_claim_commitment_v1,
    },
};
use iroha_primitives::numeric::Quantity;

/// The supplied signed template names the last leg and carries both
/// authenticated openings. Only the issuer's test key re-signs the new uses.
#[allow(clippy::too_many_lines)]
pub(super) fn prove_spends(
    spend: &AxtAnchoredSpendV1,
    issuer: &KeyPair,
    transcripts: &[TransferTranscript],
    opening: &FastpqOrdinarySourceStatementOpeningV1,
    source_dataspace: &str,
) -> Vec<AxtAnchoredSpendV1> {
    let anchor = spend.authorization.anchor;
    let receipt = &spend.draft.source_receipt;
    let leaf = &opening.leaf;
    assert!(!spend.source_evidence.is_empty());
    let pairs = transcripts.iter().map(|t| t.deltas.len()).sum::<usize>();
    assert!((1..=2).contains(&pairs));
    let updates = 2 * pairs;
    assert_eq!(
        spend.draft.source_occurrence.pair_ordinal,
        u32::try_from(pairs - 1).unwrap()
    );
    assert_eq!(receipt.finalized_anchor_digest, anchor.digest_v1());
    assert_eq!(
        receipt.source_tx_commitment,
        <[u8; 32]>::from(leaf.entry_hash)
    );
    assert_eq!(receipt.source_tx_index, leaf.entry_index);
    assert_eq!(anchor.dataspace_id, leaf.dataspace_id);
    assert_eq!(
        leaf.tx_set_hash,
        <[u8; 32]>::from(anchor.transaction_set_digest)
    );
    // Materialize the same complete chronological statement that the State
    // verifier reconstructs. The balance roots are distinct from the complete
    // World roots in the certified source header.
    let limits = TransferSmtBuildLimits::for_update_limit(updates).unwrap();
    let (expected, witnesses) =
        crate::fastpq::quantity_statement_from_finalized_transcripts_for_testing(
            FastpqPublicInputs {
                dsid: crate::fastpq::dataspace_id_bytes(leaf.dataspace_id),
                slot: leaf.slot,
                perm_root: leaf.perm_root,
                tx_set_hash: leaf.tx_set_hash,
                old_root: [0; 32],
                new_root: [0; 32],
            },
            transcripts,
            PublicTransferLimits::default(),
            limits,
        )
        .expect("derive the original source statement and private transfer paths")
        .into_parts();
    assert_eq!(witnesses.pairs().len(), pairs);
    let mut private = transcripts.to_vec();
    let mut drafts = Vec::new();
    let mut bound = Vec::new();
    let context = spend.draft.handle.issuer_context;
    for (ti, transcript) in private.iter_mut().enumerate() {
        assert_eq!(transcript.batch_hash, leaf.entry_hash);
        for (di, delta) in transcript.deltas.iter_mut().enumerate() {
            let ordinal = drafts.len();
            let [from, to] = &witnesses.pairs()[ordinal];
            delta.from_smt_witness.clone_from(from);
            delta.to_smt_witness.clone_from(to);
            assert_eq!(delta.amount, Quantity::from(2_u64));
            assert_eq!(
                delta.asset_definition,
                spend.draft.intent.op.asset_definition_id
            );
            assert_eq!(delta.from_account.to_string(), spend.draft.intent.op.from);
            assert_eq!(delta.to_account.to_string(), spend.draft.intent.op.to);
            let mut draft = spend.draft.clone();
            let mut handle = draft.handle.draft();
            handle.sub_nonce = u64::try_from(ordinal).unwrap() + 1;
            assert_eq!(handle.budget.remaining, Quantity::from(10_u64));
            draft.handle = handle
                .sign_by_issuer_v1(context, issuer.private_key())
                .unwrap();
            draft.intent.op.amount = Some(delta.amount.clone());
            draft.amount.clone_from(&draft.intent.op.amount);
            let claim = AxtRemoteSpendClaimV1::new(
                AxtHandleReplayKey::from_handle(leaf.dataspace_id, &draft.handle),
                delta.asset_definition.clone(),
                "transfer",
                delta.from_account.to_string(),
                delta.to_account.to_string(),
                delta.amount.clone(),
            );
            draft.source_occurrence = AxtSourceTransferOccurrenceV1 {
                source_tx_commitment: receipt.source_tx_commitment,
                source_success_receipt_digest: receipt.digest_v1(),
                source_tx_index: receipt.source_tx_index,
                transcript_index: u32::try_from(ti).unwrap(),
                delta_index: u32::try_from(di).unwrap(),
                pair_ordinal: u32::try_from(ordinal).unwrap(),
                transfer_digest: axt_source_transfer_digest_v1(&FastpqPublicTransferDeltaV1::from(
                    &*delta,
                )),
                remote_spend_claim_commitment: compute_remote_spend_claim_commitment_v1(&claim),
            };
            if ordinal == pairs - 1 {
                assert_eq!(
                    draft.source_occurrence.transfer_digest,
                    spend.draft.source_occurrence.transfer_digest
                );
            }
            bound.push((claim, draft.source_occurrence));
            drafts.push(draft);
        }
    }
    drop(witnesses);
    // Claim metadata and the corresponding occurrence vector share the
    // canonical commitment order. The transaction retains VM call order.
    bound.sort_unstable_by_key(|(_, occurrence)| occurrence.remote_spend_claim_commitment);
    let (claims, occurrences): (Vec<_>, Vec<_>) = bound.into_iter().unzip();
    let manifest = spend.draft.handle.manifest_view_root;
    let binding = AxtFastpqBinding {
        parameter: AXT_DEFAULT_PARAMETER.to_owned(),
        source_dsid: leaf.dataspace_id.as_u64(),
        source_dataspace: source_dataspace.into(),
        source_receipt_id: hex::encode(receipt.digest_v1()),
        source_tx_commitment: hex::encode(receipt.source_tx_commitment),
        claim_type: "tx_predicate".into(),
        claim_digest: hex::encode(Hash::new(norito::encode_canonical(&claims).unwrap()).as_ref()),
        witness_commitment: hex::encode(
            Hash::new(norito::encode_canonical(&expected).unwrap()).as_ref(),
        ),
        policy_commitment: hex::encode(manifest),
        verified_effect_type: "transfer".into(),
        corridor: "ordinary".into(),
        verifier_id: "fastpq".into(),
        verifier_version: "v1".into(),
        target_dsids: vec![leaf.dataspace_id.as_u64()],
        effect_binding: Some(AxtEffectBinding {
            destination_domain: None,
            destination_account_id: None,
            vault_account_id: None,
            issuance_account_id: None,
            source_asset_definition_id: Some(spend.draft.handle.asset_definition_id.to_string()),
            destination_asset_definition_id: None,
            source_amount_i64: None,
            destination_amount_i64: None,
        }),
        remote_spend_intent_commitments: claims
            .iter()
            .map(compute_remote_spend_claim_commitment_v1)
            .collect(),
    };
    let mut batch = transition_batch_from_model(&FastpqTransitionBatch {
        parameter: binding.parameter.clone(),
        public_inputs: expected.public_inputs,
        transitions: expected.transitions.clone(),
        metadata: BTreeMap::from([
            ("entry_hash".into(), receipt.source_tx_commitment.to_vec()),
            (
                TRANSFER_TRANSCRIPTS_METADATA_KEY.into(),
                norito::to_bytes(&private).unwrap(),
            ),
        ]),
    });
    batch.sort();
    set_axt_remote_spend_claims(&mut batch, &binding, &claims).unwrap();
    set_axt_source_transfer_occurrences(&mut batch, &binding, &occurrences).unwrap();
    let da = Some(anchor.da_manifest_digest.into());
    let expiry = spend.authorization.expiry_slot;
    bind_axt_batch_with_proof_metadata(&mut batch, &binding, manifest, da, Some(2), Some(expiry))
        .expect("seal all transfer occurrences under the original public metadata");
    assert_eq!(batch.transitions.len(), updates);
    let bytes = limits.allocation_bytes(updates, updates).unwrap();
    let proof =
        crate::unit_test_support::prove_axt_bound_batch_with_tree_bytes(&batch, &binding, bytes);
    let artifact = FastpqAxtCompactArtifactV1::decode_canonical_with_limits(
        &proof,
        quantity_profile_id(),
        VerificationLimits::default().transport,
    )
    .unwrap();
    assert_eq!(artifact.statement, expected);
    assert_eq!(artifact.metadata.source_transfer_occurrences, occurrences);
    assert_eq!(artifact.remote_spend_claims.as_ref(), Some(&claims));
    let blob = axt_proof_blob_from_bound_batch(&batch, proof, manifest, da, Some(expiry)).unwrap();
    let spends: Vec<_> = drafts
        .into_iter()
        .map(|mut draft| {
            draft.proof = Some(blob.clone());
            let nonce = AxtSpendNonceV1::try_new(
                Hash::new(norito::encode_canonical(&draft.source_occurrence).unwrap()).into(),
            )
            .unwrap();
            let mut signed = draft
                .sign_by_issuer_v1(anchor, expiry, nonce, issuer.private_key())
                .unwrap();
            signed.source_evidence.clone_from(&spend.source_evidence);
            signed
                .verify_issuer_signatures_v1(context, anchor, issuer.public_key())
                .unwrap();
            signed
        })
        .collect();
    assert_eq!(spends.len(), pairs);
    crate::block::valid::check_axt_spend_claims(&spends).unwrap();
    if pairs == 2 {
        assert_ne!(spends[0].replay_key_v1(), spends[1].replay_key_v1());
        assert!(crate::block::valid::check_axt_spend_claims(&spends[..1]).is_err());
    }
    spends
}
