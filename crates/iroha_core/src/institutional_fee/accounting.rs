//! Selected-service-only complete receipt capture from the original block change journal.
use crate::{
    execution_attempt::{
        ExecutionAttemptError, canonical_decode_attempt_error, norito_decode_attempt_error,
    },
    state::{StateBlock, WorldReadOnly},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    block::consensus::{ExecKv, ExecWitness},
    institutional_fee::{InstitutionalFeeReceiptV1, institutional_execution_expectation_hash_v1},
    institutional_fee_evidence::*,
    runtime::lifecycle::RootScopeV1,
};
use mv::storage::StorageReadOnly as _;

pub(crate) fn capture_accounting(
    block: &StateBlock<'_>,
    network: NetworkId,
    height: u64,
    now: u64,
    witness: &mut ExecWitness,
) -> Result<(), ExecutionAttemptError<String>> {
    capture_from_touches(
        &block.world,
        block.world.institutional_fee_receipts_v1.touched_entries(),
        network,
        height,
        now,
        witness,
    )
}
fn capture_from_touches<'a>(
    world: &impl WorldReadOnly,
    touches: impl Iterator<
        Item = mv::storage::TouchedEntry<
            'a,
            super::InstitutionalReceiptKeyV1,
            InstitutionalFeeReceiptV1,
        >,
    >,
    network: NetworkId,
    height: u64,
    now: u64,
    witness: &mut ExecWitness,
) -> Result<(), ExecutionAttemptError<String>> {
    // Baseline never acquires this reservation, an extra history scan or a new empty write.
    let Some(protocol) = super::selected_protocol(world)? else {
        return Ok(());
    };
    if witness.writes.iter().any(|entry| matches!(entry.key.first(), Some(tag)
        if *tag == INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1 || *tag == INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1[0])) {
        return Err("ordinary recorder cannot supply institutional accounting authority".into());
    }
    let mut records = Vec::new();
    let mut bytes = 0usize;
    for change in touches {
        if change.before == change.after {
            continue;
        }
        if change.before.is_some() {
            return Err("immutable institutional receipt was changed or removed".into());
        }
        let receipt = change
            .after
            .ok_or("institutional changed receipt is absent")?;
        if change.key.as_tuple() != &(receipt.account_id.clone(), receipt.sequence) {
            return Err("institutional receipt table key differs from original".into());
        }
        if records.len() == MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1 {
            return Err(
                "institutional accounting exceeds the admitted native record ceiling".into(),
            );
        }
        let original = world
            .institutional_fee_proposals_v1()
            .get(&(receipt.account_id.clone(), receipt.proposal_id.into()))
            .ok_or("institutional receipt lost its retained original proposal")?;
        if original.original_multisig_spec.len()
            > iroha_data_model::institutional_fee_projection::MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1 {
            return Err("institutional original exceeds its admitted spec bound".into());
        }
        let spec = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<iroha_executor_data_model::isi::multisig::MultisigSpec>(
                &original.original_multisig_spec,
            )
        })
        .map_err(|e| canonical_decode_attempt_error(e, |e| e.to_string()))?;
        super::validate_retained_spec(original, &spec)?;
        let record = InstitutionalFeeEvidenceRecordV1 {
            receipt: receipt.clone(),
            proposal: original.clone(),
        };
        bytes = bytes
            .checked_add(
                norito::canonical_frame_len(&record)
                    .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?,
            )
            .ok_or("institutional accounting frame size overflow")?;
        if bytes > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1 {
            return Err("institutional accounting exceeds the native byte ceiling".into());
        }
        records.push(record);
    }
    let mut heads = Vec::new();
    for account in &protocol.selector.institutional_multisig_accounts {
        match world.institutional_fee_heads_v1().get(account) {
            Some(head) => {
                if &head.account_id != account {
                    return Err("institutional head table key differs from original".into());
                }
                let receipt = world
                    .institutional_fee_receipts_v1()
                    .get(&(account.clone(), head.sequence))
                    .ok_or("institutional head lost its exact retained receipt")?;
                if receipt
                    .receipt_hash()
                    .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?
                    != head.receipt_hash
                {
                    return Err("institutional head differs from its exact retained receipt".into());
                }
                heads.push(head.clone());
            }
            None => {
                if world
                    .institutional_fee_receipts_v1()
                    .get(&(account.clone(), 1))
                    .is_some()
                {
                    return Err(
                        "institutional receipt history lost its mandatory native head".into(),
                    );
                }
            }
        }
    }
    let selection = world.runtime_selection();
    let mut snapshot = InstitutionalFeeEvidenceSnapshotV1 {
        version: 1,
        network_id: network,
        root_scope: RootScopeV1::Universal,
        evaluated_height: height,
        evaluated_timestamp_ms: now,
        selection_id: selection.id().map_err(|e| e.to_string())?,
        services_profile_id: selection.services_profile,
        protocol_definition_id: protocol.protocol_definition_id,
        implementation_definition_id: protocol.implementation,
        bindings: selection
            .bindings
            .iter()
            .filter(|binding| {
                [
                    "iroha.institutional_fee.approve_payment.v1",
                    "iroha.institutional_fee.cancel_payment.v1",
                    "iroha.institutional_fee.propose_payment.v1",
                ]
                .contains(&binding.wire_id.as_str())
            })
            .cloned()
            .collect(),
        selector_definition_id: protocol.selector_definition_id,
        selector: protocol.selector.clone(),
        execution_expectation_hash: institutional_execution_expectation_hash_v1(
            &super::exact_expectation(world),
        )
        .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?,
        account_heads: heads,
        records_root: Hash::new(b"iroha.institutional_fee.accounting.empty.v1"),
        records_count: 0,
    };
    snapshot.bind_records(&records)?;
    let value = norito::encode_canonical(&snapshot)
        .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?;
    // Fixed-width siblings have the same canonical size for every actual sparse proof.
    let size_probe = InstitutionalFeeEvidenceBlockProofV1 {
        snapshot_witness: InstitutionalFeeEvidenceWitnessProofV1 {
            key: INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1.to_vec(),
            value: value.clone(),
            siblings: vec![Hash::new([]); 256],
        },
        records,
    };
    if norito::canonical_frame_len(&size_probe)
        .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?
        > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1
    {
        return Err("institutional complete proof exceeds the native capture byte ceiling".into());
    }
    // Encode all originals before modifying the witness; refusals preserve its original bytes.
    let mut writes = Vec::with_capacity(size_probe.records.len() + 1);
    for record in size_probe.records {
        writes.push(ExecKv {
            key: record
                .witness_key()
                .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?,
            value: norito::encode_canonical(&record)
                .map_err(|e| norito_decode_attempt_error(e, |e| e.to_string()))?,
        });
    }
    writes.push(ExecKv {
        key: INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1.to_vec(),
        value,
    });
    witness.writes.extend(writes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StateReadOnly as _;
    use iroha_data_model::institutional_fee_projection::InstitutionalProtocolStateV1;

    fn captured(stx: &crate::state::StateTransaction<'_, '_>) -> ExecWitness {
        let mut witness = ExecWitness::default();
        super::super::capture_runtime_selection(
            &stx.world,
            *stx.network_id(),
            stx.block_height(),
            stx.block_unix_timestamp_ms(),
            &mut witness,
        )
        .unwrap();
        capture_from_touches(
            &stx.world,
            stx.world.institutional_fee_receipts_v1.touched_entries(),
            *stx.network_id(),
            stx.block_height(),
            stx.block_unix_timestamp_ms(),
            &mut witness,
        )
        .unwrap();
        witness
    }

    #[test]
    fn accounting_baseline_preserves_reserved_looking_bytes_without_scanning_or_publication() {
        let world = crate::state::World::new();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"baseline"),
        ));
        let mut witness = ExecWitness::default();
        witness.writes.push(ExecKv {
            key: vec![INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1],
            value: vec![9],
        });
        let before = witness.clone();
        capture_from_touches(
            &world.view(),
            std::iter::empty(),
            network,
            2,
            1000,
            &mut witness,
        )
        .unwrap();
        assert_eq!(witness, before);
        assert!(
            crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(&witness).is_err()
        );
    }

    #[test]
    fn accounting_selected_empty_is_authenticated_and_missing_is_not_zero() {
        crate::institutional_fee::with_pending_original(|stx, _| {
            let witness = captured(stx);
            let (proof, root) =
                crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(&witness)
                    .unwrap();
            let snapshot = proof.verify(root).unwrap();
            assert_eq!(snapshot.records_count, 0);
            assert!(proof.records.is_empty());
            let mut absent = witness.clone();
            absent
                .writes
                .retain(|entry| entry.key != INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1);
            assert!(
                crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(&absent)
                    .is_err()
            );
            let mut counterfeit = ExecWitness::default();
            counterfeit.writes.push(ExecKv {
                key: INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1.to_vec(),
                value: vec![0],
            });
            let original = counterfeit.clone();
            assert!(
                capture_from_touches(
                    &stx.world,
                    std::iter::empty(),
                    *stx.network_id(),
                    stx.block_height(),
                    stx.block_unix_timestamp_ms(),
                    &mut counterfeit
                )
                .is_err()
            );
            assert_eq!(counterfeit, original);
        });
    }

    #[test]
    fn accounting_actual_component_collection_retains_exact_original_under_containment() {
        // This executes the actual native quorum/payment handlers, but is a component fixture;
        // its computed ordinary root is not a claim of governed activation or certified settlement.
        crate::institutional_fee::with_executed_original(|stx, original| {
            let catalog = crate::runtime::release_catalog().unwrap();
            let definition = catalog.institutional_payment.interfaces["iroha.institutional_fee.propose_payment.v1"];
            let height = stx.block_height();
            stx.world.runtime_selection.get_mut().restrictions.push(
                iroha_data_model::runtime::definition::RestrictionEntryV1 {
                    definition,
                    restriction:
                        iroha_data_model::runtime::definition::RestrictionV1::AdmissionClosed(
                            height,
                        ),
                },
            );
            let witness = captured(stx);
            let (proof, root) =
                crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(&witness)
                    .unwrap();
            let (runtime, runtime_root) =
                crate::receiver_snapshot::institutional_runtime_selection_witness_proof_v1(
                    &witness,
                )
                .unwrap();
            assert_eq!(root, runtime_root);
            assert!(matches!(
                runtime.commitment().unwrap().institutional_protocol,
                InstitutionalProtocolStateV1::Inactive
            ));
            assert_eq!(proof.records.len(), 1);
            assert_eq!(&proof.records[0].proposal, original);
            assert_eq!(proof.records[0].receipt.collected_minor_units, 10);
            assert_eq!(proof.verify(root).unwrap().account_heads.len(), 1);
            iroha_torii_shared::institutional_fee_evidence::validate_original_quorum(
                &proof.records[0],
            )
            .unwrap();
            let encoded = norito::encode_canonical(&proof).unwrap();
            assert_eq!(
                norito::decode_canonical::<InstitutionalFeeEvidenceBlockProofV1>(&encoded).unwrap(),
                proof
            );
            let json = norito::json::to_vec(&proof).unwrap();
            assert_eq!(
                norito::json::from_slice::<InstitutionalFeeEvidenceBlockProofV1>(&json).unwrap(),
                proof
            );
            let mut omitted = witness.clone();
            omitted
                .writes
                .retain(|entry| entry.key.first() != Some(&INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1));
            assert!(
                crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(&omitted)
                    .is_err()
            );
            let mut changed = proof.clone();
            changed.records[0].receipt.terms.principal_minor_units += 1;
            assert!(changed.verify(root).is_err());
            let mut unilateral = proof.records[0].clone();
            let proposer = unilateral.proposal.proposer.clone();
            unilateral
                .proposal
                .approvals
                .retain(|actor| actor == &proposer);
            assert!(
                iroha_torii_shared::institutional_fee_evidence::validate_original_quorum(
                    &unilateral
                )
                .is_err()
            );
            let mut missing_checker = proof.records[0].clone();
            missing_checker
                .proposal
                .approvals
                .insert(iroha_data_model::account::AccountId::new(
                    iroha_crypto::KeyPair::from_seed(
                        vec![99; 32],
                        iroha_crypto::Algorithm::Ed25519,
                    )
                    .public_key()
                    .clone(),
                ));
            assert!(
                iroha_torii_shared::institutional_fee_evidence::validate_original_quorum(
                    &missing_checker
                )
                .is_err()
            );
            let mut expired = proof.clone();
            expired.records[0].receipt.recorded_at_ms =
                expired.records[0].receipt.terms.expires_at_ms;
            assert!(expired.verify(root).is_err());
            let mut no_head = proof.snapshot_witness.commitment().unwrap();
            no_head.account_heads.clear();
            assert!(no_head.bind_records(&proof.records).is_err());
        });
    }

    #[test]
    fn accounting_local_original_decode_refusal_does_not_publish_zero_or_partial_writes() {
        crate::institutional_fee::with_executed_original(|stx, _| {
            let mut witness = ExecWitness::default();
            witness.writes.push(ExecKv {
                key: b"unrelated".to_vec(),
                value: vec![3],
            });
            let before = witness.clone();
            let error = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || {
                    capture_from_touches(
                        &stx.world,
                        stx.world.institutional_fee_receipts_v1.touched_entries(),
                        *stx.network_id(),
                        stx.block_height(),
                        stx.block_unix_timestamp_ms(),
                        &mut witness,
                    )
                },
            )
            .unwrap_err();
            assert!(matches!(error, ExecutionAttemptError::Deferred(_)));
            assert_eq!(witness, before);
        });
    }
}
