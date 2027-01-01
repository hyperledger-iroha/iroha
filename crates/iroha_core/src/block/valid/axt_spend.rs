//! Reconcile signed AXT spend uses with the original execution seal and its World journals.

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError,
    state::{StateReadOnly, consensus_lane_dataspace_at_height, current_axt_slot_from_block},
};
use iroha_data_model::nexus::{
    AxtAnchoredSpendReplayKeyV1, AxtAnchoredSpendV1, AxtAnchoredSpendValidationErrorV1,
    AxtHandleBudgetKey, AxtHandleBudgetRecord, AxtHandleCounterRecord, AxtHandleIssuerContextV1,
    AxtHandleReplayKey, AxtReplayRecord, AxtSourceTransferReplayKeyV1,
    AxtSourceTransferReplayRecordV1, MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1,
};
use ivm_abi::{axt, error::VmTrap};

/// Require each inline proof to be used exactly once per signed claim.
///
/// Called before the invocation publishes and again for the original sealed
/// result. This comparison grants no source authority. The
/// full proof, including the outer expiry, breaks ties within digest buckets.
///
/// # Errors
/// Rejects partial, repeated or substituted claims. Decoder refusals defer.
pub(crate) fn check_axt_spend_claims(spends: &[AxtAnchoredSpendV1]) -> Result<(), ivm::VMError> {
    let denied = || ivm::VMError::Trap(VmTrap::PermissionDenied);
    if spends.len() > MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1 {
        return Err(denied());
    }
    let mut groups = BTreeMap::<(Hash, &ProofBlob), Vec<&AxtAnchoredSpendV1>>::new();
    let mut claims = BTreeSet::new();
    for spend in spends {
        let proof = spend.draft.proof.as_ref().ok_or_else(denied)?;
        if crate::fastpq::axt_proof_payload_exceeds_decode_limit(&proof.payload)
            || proof.expiry_slot != Some(spend.authorization.expiry_slot)
            || spend.authorization.expiry_slot != spend.draft.handle.expiry_slot
            || spend.authorization.expiry_slot == 0
            || !claims.insert(spend.draft.source_occurrence.remote_spend_claim_commitment)
        {
            return Err(denied());
        }
        groups
            .entry((Hash::new(&proof.payload), proof))
            .or_default()
            .push(spend);
    }
    for ((_, proof), group) in groups {
        let envelope = ivm::codec::decode_canonical_norito::<AxtProofEnvelope>(&proof.payload)?;
        let manifest = group[0].draft.handle.manifest_view_root;
        axt::preflight_fastpq_v1_proof_envelope_for_manifest(
            &envelope,
            group[0].draft.intent.asset_dsid,
            manifest,
        )?;
        let binding = envelope.fastpq_binding.as_ref().ok_or_else(denied)?;
        if binding.remote_spend_intent_commitments.len() != group.len()
            || envelope.amount_commitment.is_some()
            || envelope.committed_amount.is_none_or(|value| value == 0)
        {
            return Err(denied());
        }
        let mut used = Vec::new();
        used.try_reserve_exact(group.len()).map_err(|_| {
            ivm::VMError::Deferred(ivm_abi::error::VmDeferral::ExecutionDeferred(
                ivm_abi::error::ExecutionDeferral::AllocationUnavailable,
            ))
        })?;
        for spend in group {
            let draft = &spend.draft;
            let amount = draft.intent.op.amount.as_ref().ok_or_else(denied)?;
            let claim = axt::expected_model_remote_spend_intent_commitment_v1(
                &draft.handle,
                &draft.intent,
                amount,
            );
            if draft.source_occurrence.remote_spend_claim_commitment != claim
                || draft.intent.asset_dsid != envelope.dsid
                || draft.handle.manifest_view_root != manifest
                || draft.amount.as_ref() != Some(amount)
                || draft.amount_commitment.is_some()
                || amount.scale() != 0
                || amount.as_numeric().try_mantissa_u128() != envelope.committed_amount
            {
                return Err(denied());
            }
            used.push(claim);
        }
        // Keep the original call order for counters. Only the proof's
        // commitment vector is a canonical set, already checked by preflight.
        used.sort_unstable();
        if used != binding.remote_spend_intent_commitments {
            return Err(denied());
        }
    }
    Ok(())
}

#[derive(Default)]
struct Journals {
    claims: BTreeSet<[u8; 32]>,
    nonces: BTreeSet<AxtAnchoredSpendReplayKeyV1>,
    transfers: BTreeSet<AxtSourceTransferReplayKeyV1>,
    handles: BTreeSet<AxtHandleReplayKey>,
    budgets: BTreeMap<AxtHandleBudgetKey, AxtHandleBudgetRecord>,
}

type Mismatch = (AxtRejectReason, &'static str);

/// Reject an invalid spend binding, but defer when this node could not decode its proof.
fn binding_error(
    error: AxtAnchoredSpendValidationErrorV1,
    mismatch: Mismatch,
) -> ExecutionAttemptError<Mismatch> {
    match error {
        AxtAnchoredSpendValidationErrorV1::LocalProofDecode(original) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        _ => mismatch.into(),
    }
}

impl Journals {
    /// Verify both permanent identities and the exact expiring family link.
    /// The budget starts at the first block preimage even on repeated uses.
    fn check_use(
        &mut self,
        state: &StateBlock<'_>,
        spend: &AxtAnchoredSpendV1,
        slot: u64,
        expiry: u64,
    ) -> Result<(), ExecutionAttemptError<Mismatch>> {
        let draft = &spend.draft;
        let dsid = draft.intent.asset_dsid;
        let nonce = spend.replay_key_v1();
        let transfer = AxtSourceTransferReplayKeyV1::from_spend_v1(spend).map_err(|error| {
            binding_error(
                error,
                (AxtRejectReason::Proof, "invalid AXT transfer identity"),
            )
        })?;
        let handle = AxtHandleReplayKey::from_handle(dsid, &draft.handle);
        if !self
            .claims
            .insert(draft.source_occurrence.remote_spend_claim_commitment)
            || !self.nonces.insert(nonce)
            || !self.transfers.insert(transfer)
            || !self.handles.insert(handle)
        {
            return Err((AxtRejectReason::Duplicate, "repeated AXT spend identity").into());
        }
        let world = &state.world;
        let family = AxtHandleBudgetKey::from_handle(&draft.handle);
        let record = AxtReplayRecord {
            dataspace: dsid,
            budget_key: family.clone(),
            used_slot: slot,
            retain_until_slot: expiry,
        };
        if world
            .axt_spend_nonce_ledger
            .get_before_block(&nonce)
            .is_some()
            || world
                .axt_source_transfer_replay_ledger
                .get_before_block(&transfer)
                .is_some()
            || world.axt_replay_ledger.get_before_block(&handle).is_some()
            || world.axt_spend_nonce_ledger.get(&nonce) != Some(&slot)
            || world.axt_source_transfer_replay_ledger.get(&transfer)
                != Some(&AxtSourceTransferReplayRecordV1 {
                    issuer_nonce: nonce,
                    consumed_slot: slot,
                })
            || world.axt_replay_ledger.get(&handle) != Some(&record)
        {
            return Err((
                AxtRejectReason::ReplayCache,
                "AXT replay records differ from execution",
            )
                .into());
        }
        let amount = draft.intent.op.amount.as_ref().ok_or((
            AxtRejectReason::Budget,
            "AXT requires the exact public amount",
        ))?;
        self.budgets
            .entry(family.clone())
            .or_insert_with(|| {
                world
                    .axt_handle_budget_ledger
                    .get_before_block(&family)
                    .cloned()
                    .unwrap_or_else(AxtHandleBudgetRecord::empty)
            })
            .try_consume(&family, amount, expiry)
            .map_err(|_| (AxtRejectReason::Budget, "AXT signed family budget exceeded"))?;
        Ok(())
    }

    /// No unadvertised debits or rewrites may share the authenticated output.
    /// The only permitted deletions are expired compact guards and an expired budget
    /// family whose last guard this block removed.
    fn check_final(&self, state: &StateBlock<'_>, slot: u64) -> Result<(), Mismatch> {
        let world = &state.world;
        let retention = state.nexus.axt.replay_retention_slots.get();
        if world
            .axt_spend_nonce_ledger
            .touched_entries()
            .any(|row| row.before != row.after && !self.nonces.contains(row.key))
            || world
                .axt_source_transfer_replay_ledger
                .touched_entries()
                .any(|row| row.before != row.after && !self.transfers.contains(row.key))
            || world.axt_replay_ledger.touched_entries().any(|row| {
                row.before != row.after
                    && !self.handles.contains(row.key)
                    && !(row.after.is_none()
                        && row
                            .before
                            .is_some_and(|record| record.is_expired(slot, retention)))
            })
        {
            return Err((AxtRejectReason::ReplayCache, "unmatched AXT replay update"));
        }
        // Families named by a guard this block removed and by no remaining guard.
        let mut released: BTreeSet<_> = world
            .axt_replay_ledger
            .touched_entries()
            .filter(|row| row.after.is_none())
            .filter_map(|row| row.before.map(|record| &record.budget_key))
            .collect();
        if !released.is_empty() {
            for (_, record) in world.axt_replay_ledger.iter() {
                released.remove(&record.budget_key);
            }
        }
        if self
            .budgets
            .iter()
            .any(|(key, expected)| world.axt_handle_budget_ledger.get(key) != Some(expected))
            || world.axt_handle_budget_ledger.touched_entries().any(|row| {
                row.before != row.after
                    && !self.budgets.contains_key(row.key)
                    && !(row.after.is_none()
                        && row.before.is_some_and(|record| record.is_expired(slot))
                        && released.contains(row.key))
            })
        {
            return Err((
                AxtRejectReason::Budget,
                "AXT family totals differ from execution",
            ));
        }
        Ok(())
    }
}

/// Reconstruct the ordered uses before the caller adds any policy transition
/// step and compares the permanent counters with both State and the snapshot.
#[expect(
    clippy::result_large_err,
    reason = "retain the original local deferral owner"
)]
pub(super) fn validate_executed_spends(
    block: &SignedBlock,
    state: &StateBlock<'_>,
    output: Option<&crate::state::VerifiedExecutionOutput<'_>>,
    policies: &BTreeMap<DataSpaceId, AxtPolicyEntry>,
    next: &mut BTreeMap<DataSpaceId, u64>,
    version: u64,
) -> Result<(), BlockValidationError> {
    let envelopes = block.axt_envelopes().unwrap_or_default();
    let timing = state.nexus.axt;
    let slot = current_axt_slot_from_block(&block.header(), timing.slot_length_ms);
    let mut journals = Journals::default();
    let Some(first) = envelopes.iter().find(|env| !env.spends.is_empty()) else {
        return journals
            .check_final(state, slot)
            .map_err(|(reason, message)| {
                BlockValidationError::AxtEnvelopeValidationFailed(AxtEnvelopeValidationDetails {
                    reason,
                    message: message.into(),
                    snapshot_version: Some(version),
                    dataspace: None,
                    lane: None,
                    active_handle_era: None,
                    next_handle_counter: None,
                })
            });
    };
    let reject = |dsid: DataSpaceId, lane, (reason, message): Mismatch| {
        BlockValidationError::AxtEnvelopeValidationFailed(AxtEnvelopeValidationDetails {
            reason,
            message: message.into(),
            snapshot_version: Some(version),
            dataspace: Some(dsid),
            lane: Some(lane),
            active_handle_era: policies.get(&dsid).map(|policy| policy.active_handle_era),
            next_handle_counter: policies.get(&dsid).map(|policy| policy.next_handle_counter),
        })
    };
    let batch_error = |mismatch| {
        reject(
            first.spends[0].draft.intent.asset_dsid,
            first.lane,
            mismatch,
        )
    };
    // This verifies the complete certificate-free attachment and World delta
    // against the execution owner's original seal. A raw record, even with a
    // valid signature and matching ledger values, has no authority here.
    let unsealed = || {
        batch_error((
            AxtRejectReason::Proof,
            "AXT spends require the exact sealed execution output",
        ))
    };
    if let Some(output) = output {
        if !std::ptr::eq(output.block(), block) || block.header() != state._curr_block {
            return Err(unsealed());
        }
    } else {
        state
            .verified_execution_output(block)
            .map_err(|_| unsealed())?;
    }
    if block.axt_transitioned_dataspaces() != Some(state.axt_authorization_transitioned()) {
        return Err(batch_error((
            AxtRejectReason::PolicyDenied,
            "AXT authorization transitions differ from execution",
        )));
    }
    for envelope in envelopes.iter().filter(|env| !env.spends.is_empty()) {
        if envelope.spends.len() > MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1 - journals.claims.len() {
            return Err(batch_error((
                AxtRejectReason::Budget,
                "too many AXT spends in block",
            )));
        }
        check_axt_spend_claims(&envelope.spends).map_err(|error| {
            map_axt_proof_envelope_error(
                error,
                version,
                envelope.spends[0].draft.intent.asset_dsid,
                envelope.lane,
            )
        })?;
        for spend in &envelope.spends {
            let dsid = spend.draft.intent.asset_dsid;
            let invalid = |mismatch| reject(dsid, envelope.lane, mismatch);
            let failed = |error| match error {
                ExecutionAttemptError::Rejected(mismatch) => invalid(mismatch),
                ExecutionAttemptError::Deferred(original) => {
                    BlockValidationError::ExecutionDeferred(original)
                }
            };
            if !envelope.descriptor.dsids.contains(&dsid)
                || spend.draft.handle.axt_binding != envelope.binding
                || envelope.proofs.iter().any(|fragment| fragment.dsid == dsid)
            {
                return Err(invalid((
                    AxtRejectReason::Descriptor,
                    "AXT spend is outside its descriptor or duplicates a standalone proof",
                )));
            }
            let policy = policies.get(&dsid).ok_or_else(|| {
                invalid((AxtRejectReason::MissingPolicy, "no block-start AXT policy"))
            })?;
            let counter = next.get_mut(&dsid).ok_or_else(|| {
                invalid((AxtRejectReason::SubNonce, "no block-start AXT counter"))
            })?;
            let expiry = check_authority(state, spend, policy, slot, counter).map_err(failed)?;
            journals
                .check_use(state, spend, slot, expiry)
                .map_err(failed)?;
        }
    }
    journals.check_final(state, slot).map_err(batch_error)
}

/// The exact deployed code and selected ABI were checked by the original
/// invocation. Reauthenticate both signatures under the frozen issuer and
/// check the source against the predecessor chain, never a local QC subset.
fn check_authority(
    state: &StateBlock<'_>,
    spend: &AxtAnchoredSpendV1,
    policy: &AxtPolicyEntry,
    slot: u64,
    next: &mut u64,
) -> Result<u64, ExecutionAttemptError<Mismatch>> {
    let handle = &spend.draft.handle;
    let dsid = spend.draft.intent.asset_dsid;
    let anchor = &spend.authorization.anchor;
    if axt::validate_model_asset_handle(handle).is_err()
        || axt::validate_model_remote_spend_intent(&spend.draft.intent).is_err()
    {
        return Err((
            AxtRejectReason::PolicyDenied,
            "malformed AXT handle or intent",
        )
            .into());
    }
    if spend.source_evidence.is_empty() || state.check_axt_source_selector_v1(anchor).is_err() {
        return Err((
            AxtRejectReason::Proof,
            "AXT source differs from prior committed execution",
        )
            .into());
    }
    if handle.target_lane != policy.target_lane
        || consensus_lane_dataspace_at_height(
            policy.target_lane,
            &state.nexus,
            state._curr_block.height().get(),
        ) != Some(dsid)
    {
        return Err((
            AxtRejectReason::Lane,
            "AXT spend differs from block-start route",
        )
            .into());
    }
    if policy.manifest_root == [0; 32] || handle.manifest_view_root != policy.manifest_root {
        return Err((
            AxtRejectReason::Manifest,
            "AXT handle differs from block-start policy",
        )
            .into());
    }
    if !state
        .axt_handle_counter_at_block_start(dsid)
        .is_some_and(|record| {
            record.next() == policy.next_handle_counter
                && record.authorization_generation() == policy.active_handle_era
        })
    {
        return Err((
            AxtRejectReason::SubNonce,
            "AXT counter differs from block-start policy",
        )
            .into());
    }
    let issuer = state
        .axt_block_start_snapshot()
        .issuer_binding(dsid)
        .map_err(|_| (AxtRejectReason::MissingPolicy, "no block-start AXT issuer"))?;
    let incarnation = state
        .axt_asset_incarnation_at_block_start(&handle.asset_definition_id)
        .filter(|value| {
            state
                .world
                .axt_asset_incarnations
                .get(&handle.asset_definition_id)
                == Some(*value)
        })
        .ok_or((
            AxtRejectReason::PolicyDenied,
            "AXT asset incarnation changed",
        ))?;
    let context = AxtHandleIssuerContextV1 {
        network_id: *state.network_id(),
        asset_dsid: dsid,
        asset_definition_incarnation: *incarnation,
        issuer: issuer.issuer,
        issuer_manifest_root: policy.manifest_root,
        abi_version: 1,
        ..handle.issuer_context
    };
    spend
        .verify_issuer_signatures_v1(context, *anchor, &issuer.public_key)
        .map_err(|error| {
            binding_error(
                error,
                (
                    AxtRejectReason::PolicyDenied,
                    "AXT issuer authentication failed",
                ),
            )
        })?;
    let timing = state.nexus.axt;
    let expiry = axt::expiry_slot_with_skew(
        handle.expiry_slot,
        timing.slot_length_ms,
        timing.max_clock_skew_ms,
        handle.max_clock_skew_ms,
    );
    if slot == 0
        || slot != policy.current_slot
        || slot > expiry
        || handle
            .max_clock_skew_ms
            .is_some_and(|requested| u64::from(requested) > timing.max_clock_skew_ms)
    {
        return Err((AxtRejectReason::Expiry, "invalid AXT slot or clock skew").into());
    }
    let mut counter = AxtHandleCounterRecord::try_from_parts(*next, policy.active_handle_era)
        .map_err(|_| {
            (
                AxtRejectReason::HandleEra,
                "invalid block-start AXT counter",
            )
        })?;
    counter
        .try_advance(handle.handle_era, handle.sub_nonce)
        .map_err(|_| {
            (
                AxtRejectReason::SubNonce,
                "AXT counter does not advance in call order",
            )
        })?;
    *next = counter.next();
    Ok(expiry)
}

#[cfg(all(test, feature = "app_api"))]
mod tests {
    use super::*;
    use crate::block::commit::axt_validation_tests::{signed_spend, test_block, test_state};
    use crate::execution_attempt::expect_completed_rejection;
    use iroha_data_model::nexus::{AxtBinding, AxtSpendNonceV1};

    #[test]
    fn journal_reconciliation_uses_block_preimages_and_never_charges_again() {
        let spend = signed_spend(AxtBinding::new([7; 32]));
        let dsid = spend.draft.intent.asset_dsid;
        let nonce = spend.replay_key_v1();
        let transfer = AxtSourceTransferReplayKeyV1::from_spend_v1(&spend).unwrap();
        let handle = AxtHandleReplayKey::from_handle(dsid, &spend.draft.handle);
        let family = AxtHandleBudgetKey::from_handle(&spend.draft.handle);
        let amount = spend.draft.intent.op.amount.as_ref().unwrap();
        let state = test_state();
        let mut total = AxtHandleBudgetRecord::empty();
        total.try_consume(&family, amount, 98).unwrap();
        let mut parent = state.world.block();
        parent
            .axt_handle_budget_ledger
            .insert(family.clone(), total.clone());
        parent.commit();
        let block = test_block(Vec::new(), AxtPolicySnapshot::default());
        let mut scope = state.block(block.header());
        scope.world.axt_spend_nonce_ledger.insert(nonce, 99);
        scope.world.axt_source_transfer_replay_ledger.insert(
            transfer,
            AxtSourceTransferReplayRecordV1 {
                issuer_nonce: nonce,
                consumed_slot: 99,
            },
        );
        scope.world.axt_replay_ledger.insert(
            handle,
            AxtReplayRecord {
                dataspace: dsid,
                budget_key: family.clone(),
                used_slot: 99,
                retain_until_slot: 100,
            },
        );
        for (slot, expiry) in [(98, 100), (99, 101)] {
            assert_eq!(
                Journals::default()
                    .check_use(&scope, &spend, slot, expiry)
                    .map_err(expect_completed_rejection)
                    .unwrap_err()
                    .0,
                AxtRejectReason::ReplayCache
            );
        }
        let mut journals = Journals::default();
        journals.check_use(&scope, &spend, 99, 100).unwrap();
        assert_eq!(
            journals.check_final(&scope, 99).unwrap_err().0,
            AxtRejectReason::Budget
        );
        total.try_consume(&family, amount, 100).unwrap();
        scope
            .world
            .axt_handle_budget_ledger
            .insert(family.clone(), total.clone());
        journals.check_final(&scope, 99).unwrap();
        journals.check_final(&scope, 99).unwrap();
        assert_eq!(
            scope.world.axt_handle_budget_ledger.get(&family),
            Some(&total)
        );
        assert_eq!(
            journals
                .check_use(&scope, &spend, 99, 100)
                .map_err(expect_completed_rejection)
                .unwrap_err()
                .0,
            AxtRejectReason::Duplicate
        );
        let mut extra = nonce;
        extra.nonce = AxtSpendNonceV1::try_new([0x61; 32]).unwrap();
        scope.world.axt_spend_nonce_ledger.insert(extra, 99);
        assert_eq!(
            journals.check_final(&scope, 99).unwrap_err().0,
            AxtRejectReason::ReplayCache
        );
        scope.world.axt_source_transfer_replay_ledger.insert(
            transfer,
            AxtSourceTransferReplayRecordV1 {
                issuer_nonce: extra,
                consumed_slot: 99,
            },
        );
        assert_eq!(
            Journals::default()
                .check_use(&scope, &spend, 99, 100)
                .map_err(expect_completed_rejection)
                .unwrap_err()
                .0,
            AxtRejectReason::ReplayCache
        );
    }

    #[test]
    fn budget_family_deletion_needs_expiry_and_its_last_guard() {
        let spend = signed_spend(AxtBinding::new([7; 32]));
        let dsid = spend.draft.intent.asset_dsid;
        let first = AxtHandleReplayKey::from_handle(dsid, &spend.draft.handle);
        let mut next = first;
        next.sub_nonce += 1;
        let family = AxtHandleBudgetKey::from_handle(&spend.draft.handle);
        let amount = spend.draft.intent.op.amount.as_ref().unwrap();
        let guard = AxtReplayRecord {
            dataspace: dsid,
            budget_key: family.clone(),
            used_slot: 1,
            retain_until_slot: 2,
        };
        let state = test_state();
        let mut total = AxtHandleBudgetRecord::empty();
        total.try_consume(&family, amount, 2).unwrap();
        let mut parent = state.world.block();
        parent.axt_replay_ledger.insert(first, guard.clone());
        parent.axt_replay_ledger.insert(next, guard);
        parent
            .axt_handle_budget_ledger
            .insert(family.clone(), total);
        parent.commit();
        let slot = 3 + state.view().nexus().axt.replay_retention_slots.get();
        let block = test_block(Vec::new(), AxtPolicySnapshot::default());
        let mut scope = state.block(block.header());
        let budget = |scope: &StateBlock<'_>, slot| {
            Journals::default()
                .check_final(scope, slot)
                .map_err(|(reason, _)| reason)
        };
        scope.world.axt_handle_budget_ledger.remove(family.clone());
        assert_eq!(budget(&scope, slot), Err(AxtRejectReason::Budget));
        scope.world.axt_replay_ledger.remove(first);
        assert_eq!(
            budget(&scope, slot),
            Err(AxtRejectReason::Budget),
            "another guard still names the family"
        );
        scope.world.axt_replay_ledger.remove(next);
        assert_eq!(budget(&scope, slot), Ok(()));
        assert_eq!(budget(&scope, 2), Err(AxtRejectReason::ReplayCache));
        // A family charged in this block can never leave with it.
        let mut charged = Journals::default();
        let mut record = AxtHandleBudgetRecord::empty();
        record.try_consume(&family, amount, 2).unwrap();
        charged.budgets.insert(family, record);
        assert_eq!(
            charged.check_final(&scope, slot).unwrap_err().0,
            AxtRejectReason::Budget
        );
    }

    #[test]
    fn local_proof_decode_refusal_defers_the_use_and_leaves_no_journal_entry() {
        let spend = signed_spend(AxtBinding::new([7; 32]));
        let state = test_state();
        let block = test_block(Vec::new(), AxtPolicySnapshot::default());
        let scope = state.block(block.header());
        let mut journals = Journals::default();
        let exhausted =
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refused = norito::core::with_decode_limits_scope(exhausted, || {
            journals.check_use(&scope, &spend, 99, 100)
        });
        assert!(matches!(
            refused,
            Err(ExecutionAttemptError::Deferred(original)) if original.decode_refusal().is_some()
        ));
        assert!(journals.claims.is_empty() && journals.nonces.is_empty());
        let mut malformed = spend;
        malformed.draft.proof.as_mut().unwrap().payload.truncate(8);
        assert_eq!(
            journals
                .check_use(&scope, &malformed, 99, 100)
                .map_err(expect_completed_rejection)
                .unwrap_err()
                .0,
            AxtRejectReason::Proof
        );
    }

    #[test]
    fn signed_anchor_alone_cannot_advance_a_counter() {
        let mut spend = signed_spend(AxtBinding::new([7; 32]));
        let state = test_state();
        let block = test_block(Vec::new(), AxtPolicySnapshot::default());
        let scope = state.block(block.header());
        let policy = AxtPolicyEntry {
            target_lane: spend.draft.handle.target_lane,
            manifest_root: spend.draft.handle.manifest_view_root,
            active_handle_era: 1,
            next_handle_counter: 1,
            current_slot: 99,
        };
        let mut next = 1;
        for evidence in [Vec::new(), vec![1]] {
            spend.source_evidence = evidence;
            assert_eq!(
                check_authority(&scope, &spend, &policy, 99, &mut next)
                    .map_err(expect_completed_rejection)
                    .unwrap_err()
                    .0,
                AxtRejectReason::Proof
            );
            assert_eq!(next, 1);
        }
    }
}
