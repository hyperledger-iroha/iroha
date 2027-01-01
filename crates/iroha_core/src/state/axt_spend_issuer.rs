//! Apply-time deployment permissions, issuer authority and ordered AXT spending limits.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    asset::id::AssetId,
    nexus::{
        AxtAnchoredSpendReplayKeyV1, AxtAnchoredSpendV1, AxtAnchoredSpendValidationErrorV1,
        AxtBinding, AxtHandleBudgetConsumeError, AxtHandleBudgetKey, AxtHandleBudgetRecord,
        AxtHandleCounterRecord, AxtHandleIssuerContextV1, AxtHandleReplayKey, AxtProofEnvelope,
        AxtReplayRecord, AxtSourceTransferReplayKeyV1, MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1,
    },
    smart_contract::{ContractArtifactId, manifest::EntryPointKind},
};
use iroha_model_base::topology::DataSpaceId;
use mv::storage::StorageReadOnly;
use thiserror::Error;

use super::{
    StateReadOnly, StateTransaction, WorldReadOnly, axt_source_transfer::VerifiedAxtSourceV1,
};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    executor::ContractEntrypointAuthorizationSnapshot,
    nexus::space_directory::{AxtIssuerResolutionError, resolve_axt_issuer_binding},
    smartcontracts::{
        code::registered_manifest::RegisteredManifest,
        ivm::{host_profile, profile},
    },
};

/// Failure to confirm the issuer claims against the current transaction view.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AxtCurrentIssuerErrorV1 {
    /// A positive consensus ledger slot is required for spend application.
    #[error("AXT issuer verification requires a positive consensus ledger slot")]
    ZeroLedgerSlot,
    /// No active policy authorizes this dataspace.
    #[error("AXT issuer verification has no active dataspace policy")]
    MissingPolicy,
    /// The current manifest or lane differs from the signed handle.
    #[error("AXT spend differs from the current manifest or lane policy")]
    PolicyMismatch,
    /// Authority changed in this transaction or an accepted earlier block transaction.
    #[error("AXT issuer authority has a pending generation transition")]
    PendingAuthorizationTransition,
    /// The permanent handle counter/generation is absent, stale, or exhausted.
    #[error("AXT spend does not match the permanent handle counter and generation")]
    HandleCounter,
    /// The asset is absent or lacks its exact registration incarnation.
    #[error("AXT spend has no current registered asset incarnation")]
    AssetIncarnation,
    /// Current committed issuer identity or key resolution failed.
    #[error("AXT current issuer resolution failed: {0}")]
    Issuer(AxtIssuerResolutionError),
    /// The exact executing envelope differs from the signed handle binding.
    #[error("AXT spend differs from the executing envelope binding")]
    InvocationBinding,
    /// The signed handle requests more clock skew than the active timing policy permits.
    #[error("AXT handle clock skew exceeds the configured maximum")]
    ExcessiveClockSkew,
    /// The authorization has expired relative to consensus ledger time.
    #[error("AXT spend issuer authorization has expired")]
    Expired,
    /// This issuer nonce was consumed by an earlier transaction.
    #[error("AXT spend issuer nonce has already been consumed")]
    NonceConsumed,
    /// The same transfer was previously spent, possibly under another nonce.
    #[error("AXT spend source transfer has already been consumed")]
    SourceTransferConsumed,
    /// This use of the handle is already in the replay ledger.
    #[error("AXT spend handle has already been consumed")]
    HandleConsumed,
    /// The signed transfer is malformed or lacks a clear, positive amount.
    #[error("AXT spend requires a valid handle and an exact public transfer")]
    InvalidTransfer,
    /// The signed data space does not own the registered asset's balance partition.
    #[error("AXT spend differs from the registered asset balance scope")]
    BalanceScope,
    /// One use or the cumulative spent quantity exceeds the signed family budget.
    #[error("AXT spend budget rejected: {0}")]
    Budget(AxtHandleBudgetConsumeError),
    /// A public binding or either issuer signature failed verification.
    #[error("AXT spend issuer authentication failed: {0}")]
    Authentication(AxtAnchoredSpendValidationErrorV1),
}

/// Scratch state for preflighting the ordered completions of one transaction.
///
/// Each data space has a strictly increasing sub-nonce, so the projected counter
/// also precludes duplicate handle uses. Issuer nonces and source coordinates
/// are independent replay identities. An unsuccessful check changes no entry.
/// This is neither a durable reservation nor authority to mutate balances.
#[derive(Default, PartialEq, Eq)]
pub(crate) struct AxtSpendProjectionV1<'a> {
    counters: BTreeMap<DataSpaceId, AxtHandleCounterRecord>,
    budgets: BTreeMap<AxtHandleBudgetKey, AxtHandleBudgetRecord>,
    nonces: BTreeSet<AxtAnchoredSpendReplayKeyV1>,
    transfers: BTreeSet<AxtSourceTransferReplayKeyV1>,
    claims: BTreeSet<[u8; 32]>,
    ordered: Vec<AuthorizedUse<'a>>,
}

/// Retain the pairing and the signed family in call order, independently of
/// the indexes used for duplicate detection and cumulative charging.
#[derive(Debug, PartialEq, Eq)]
struct ProjectedUse {
    nonce: AxtAnchoredSpendReplayKeyV1,
    transfer: AxtSourceTransferReplayKeyV1,
    handle: AxtHandleReplayKey,
    record: AxtReplayRecord,
}

#[derive(PartialEq, Eq)]
struct AuthorizedUse<'a> {
    leaf: &'a ContractEntrypointAuthorizationSnapshot,
    signed: HashOf<AxtAnchoredSpendV1>,
    execution: Hash,
    call: Option<Hash>,
    usage: ProjectedUse,
}

fn checked_spend_count(total: usize, additional: usize) -> Result<usize, ValidationFail> {
    total
        .checked_add(additional)
        .filter(|&count| count <= MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1)
        .ok_or_else(|| {
            ValidationFail::NotPermitted("AXT signed spend count exceeds the block limit".into())
        })
}

impl StateTransaction<'_, '_> {
    /// Check the actual deployed invocation and the issuer's authorization for one staged spend.
    ///
    /// The host supplies the original leaf snapshot and its caller. A detached
    /// bytecode hash or the root of a different nested call cannot stand in for it.
    /// Recheck permissions, lifecycle and host restrictions after earlier effects.
    /// Use one fresh projection for the complete ordered batch on this fixed view.
    /// This check neither authenticates the source receipt nor consumes a spend.
    ///
    /// # Errors
    /// Rejects stale or missing deployment authority, invalid issuer claims and
    /// exhausted replay or budget capacity. Local refusal remains a deferred attempt.
    pub(crate) fn verify_current_axt_spend_authority_v1<'a>(
        &self,
        spend: &AxtAnchoredSpendV1,
        binding: AxtBinding,
        authority: &AccountId,
        authorization: &'a ContractEntrypointAuthorizationSnapshot,
        projected: &mut AxtSpendProjectionV1<'a>,
    ) -> Result<(), ExecutionAttemptError<ValidationFail>> {
        checked_spend_count(projected.ordered.len(), 1)?;
        let world = &self.world;
        authorization.validate_for_authority_at_height(world, authority, self.block_height())?;
        let invalid = || {
            ValidationFail::NotPermitted(
                "AXT requires the current transaction entrypoint and its selected ABI".into(),
            )
        };
        let artifact = ContractArtifactId::for_address(
            &authorization.contract_address,
            authorization.code_hash,
        )
        .map_err(|_| invalid())?;
        // The issuer's code root is not a deployment identity. The same code
        // may run in multiple data spaces, but only a named target can use it.
        let proof = spend
            .draft
            .proof
            .as_ref()
            .filter(|proof| !crate::fastpq::axt_proof_payload_exceeds_decode_limit(&proof.payload))
            .ok_or_else(invalid)?;
        let envelope = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<AxtProofEnvelope>(&proof.payload)
        })
        .map_err(|error| canonical_decode_attempt_error(error, |_| invalid()))?;
        if ivm_abi::axt::preflight_fastpq_v1_proof_envelope_for_manifest(
            &envelope,
            spend.draft.intent.asset_dsid,
            spend.draft.handle.manifest_view_root,
        )
        .is_err()
            || !envelope.fastpq_binding.as_ref().is_some_and(|binding| {
                binding
                    .target_dsids
                    .binary_search(&artifact.dataspace_id.as_u64())
                    .is_ok()
            })
        {
            return Err(ValidationFail::NotPermitted(
                "AXT proof does not authorize the deployed contract's data space".into(),
            )
            .into());
        }
        drop(envelope);
        let manifest = RegisteredManifest::get(world, &artifact).ok_or_else(invalid)?;
        let (code_hash, abi_hash) = manifest.hashes();
        if code_hash != Some(authorization.code_hash)
            || !matches!(
                manifest.authorization(&authorization.entrypoint),
                Some((EntryPointKind::Kotoage, _))
            )
        {
            return Err(invalid().into());
        }
        let profile = abi_hash
            .and_then(|hash| profile::resolve_abi_hash(world, hash.as_ref()))
            .ok_or_else(invalid)?;
        host_profile::ensure_at_height(world, profile.id(), self.block_height())?;
        let signed = norito::core::classify_decode_attempt(|| HashOf::try_new(spend))
            .map_err(|error| canonical_decode_attempt_error(error, |_| invalid()))?;
        projected.ordered.try_reserve(1).map_err(|_| {
            ExecutionAttemptError::Deferred(
                ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
            )
        })?;
        let usage = self
            .verify_current_axt_spend_issuer_claims_v1(
                spend,
                authorization.code_hash,
                profile.id(),
                binding,
                projected,
            )
            .map_err(|error| match error {
                AxtCurrentIssuerErrorV1::Authentication(
                    AxtAnchoredSpendValidationErrorV1::LocalProofDecode(original),
                ) => ExecutionAttemptError::Deferred(original.into()),
                error => ValidationFail::NotPermitted(error.to_string()).into(),
            })?;
        projected.ordered.push(AuthorizedUse {
            leaf: authorization,
            signed,
            execution: self.direct_execution_identity(),
            call: self.tx_call_hash,
            usage,
        });
        Ok(())
    }

    /// Publish one complete ordered batch in the caller's disposable overlay.
    ///
    /// Only the finalized-source owner can issue the input tokens. The caller
    /// must finish this step before appending the batch to pending envelopes.
    /// Applying the transaction publishes the local contract effects and all
    /// five ledgers together. The source transfer already ran at its origin.
    ///
    /// # Errors
    /// Rejects missing, reordered or substituted sources and any stale
    /// deployment, invocation, time, policy, counter, budget or replay state.
    /// A local refusal retains its original execution deferral.
    pub(crate) fn publish_verified_axt_spends_v1(
        &mut self,
        projected: AxtSpendProjectionV1<'_>,
        sources: &[VerifiedAxtSourceV1<'_>],
    ) -> Result<(), ExecutionAttemptError<ValidationFail>> {
        let changed = || {
            ValidationFail::NotPermitted(
                "AXT authenticated source batch differs from its authorized projection".into(),
            )
        };
        if sources.len() != projected.ordered.len() {
            return Err(changed().into());
        }
        self.block_axt_envelopes
            .iter()
            .chain(&self.pending_axt_envelopes)
            .try_fold(sources.len(), |count, envelope| {
                if envelope.spends.iter().any(|spend| {
                    projected
                        .claims
                        .contains(&spend.draft.source_occurrence.remote_spend_claim_commitment)
                }) {
                    return Err(ValidationFail::NotPermitted(
                        "AXT claim already consumed by another invocation".into(),
                    ));
                }
                checked_spend_count(count, envelope.spends.len())
            })?;
        // Fresh verification binds the exact signed wire, execution slot and
        // original leaf, including its parent chain. All predicates run before
        // any mutation, even when the last source has changed.
        let mut fresh = AxtSpendProjectionV1::default();
        for (entry, source) in projected.ordered.iter().zip(sources) {
            self.verify_current_axt_spend_authority_v1(
                source.spend(),
                entry.usage.handle.binding,
                &entry.leaf.authority,
                entry.leaf,
                &mut fresh,
            )?;
        }
        if fresh != projected {
            return Err(changed().into());
        }
        drop(fresh);

        // The paired reservation owner independently checks its own storage
        // invariants. Undo any earlier pairs on refusal before exposing the
        // overlay again. No budget or counter has been touched at this point.
        for (index, entry) in projected.ordered.iter().enumerate() {
            let usage = &entry.usage;
            if let Err(error) = self.world.reserve_verified_axt_spend_replay(
                usage.nonce,
                usage.transfer,
                usage.record.used_slot,
            ) {
                for prior in &projected.ordered[..index] {
                    self.world.axt_spend_nonce_ledger.remove(prior.usage.nonce);
                    self.world
                        .axt_source_transfer_replay_ledger
                        .remove(prior.usage.transfer);
                }
                return Err(ValidationFail::NotPermitted(error.to_string()).into());
            }
        }
        for entry in projected.ordered {
            self.world
                .axt_replay_ledger
                .insert(entry.usage.handle, entry.usage.record);
        }
        for (family, budget) in projected.budgets {
            self.world.axt_handle_budget_ledger.insert(family, budget);
        }
        for (dataspace, counter) in projected.counters {
            self.world.axt_handle_counters.insert(dataspace, counter);
        }
        Ok(())
    }

    /// Check both issuer signatures and current authority from this transaction view.
    ///
    /// All policy, key, incarnation, counter, and nonce reads borrow this one
    /// immutable transaction overlay. Expiry uses its executing block's consensus
    /// timestamp and configured slot length; local wall-clock time is never read.
    /// The permanent counter owns the generation and next nonce. Sticky local
    /// and block transition markers reject revoked/reactivated authority before
    /// the permanent generation advances at block finalization, so restoring
    /// equal policy/key bytes cannot revive the old generation.
    ///
    /// The caller resolves code and profile from the current authorized deployment.
    /// The source anchor is an issuer-signed claim only. This method neither
    /// authenticates finalized source State/receipt/occurrence nor verifies FASTPQ,
    /// and its scratch projection grants no spend authority or replay reservation.
    ///
    /// # Errors
    /// Rejects absent or changed current authority, stale counters/nonces,
    /// expired authorization, inconsistent bindings, and invalid signatures.
    fn verify_current_axt_spend_issuer_claims_v1(
        &self,
        spend: &AxtAnchoredSpendV1,
        code_hash: Hash,
        profile: ivm::IvmProfileId,
        envelope_binding: AxtBinding,
        projected: &mut AxtSpendProjectionV1<'_>,
    ) -> Result<ProjectedUse, AxtCurrentIssuerErrorV1> {
        let slot = self.axt_current_slot();
        if slot == 0 {
            return Err(AxtCurrentIssuerErrorV1::ZeroLedgerSlot);
        }
        let world = &self.world;
        let handle = &spend.draft.handle;
        let dataspace = spend.draft.intent.asset_dsid;
        if ivm_abi::axt::validate_model_asset_handle(handle).is_err()
            || ivm_abi::axt::validate_model_remote_spend_intent(&spend.draft.intent).is_err()
        {
            return Err(AxtCurrentIssuerErrorV1::InvalidTransfer);
        }
        if world.axt_authorization_transitioned.contains(&dataspace)
            || self
                .block_axt_authorization_transitioned
                .contains(&dataspace)
        {
            return Err(AxtCurrentIssuerErrorV1::PendingAuthorizationTransition);
        }
        let policies = world.axt_policies();
        let policy = policies
            .get(&dataspace)
            .filter(|policy| policy.manifest_root != [0; 32])
            .ok_or(AxtCurrentIssuerErrorV1::MissingPolicy)?;
        let expected_manifest_root = policy.manifest_root;
        if handle.manifest_view_root != expected_manifest_root
            || handle.target_lane != policy.target_lane
            || super::consensus_lane_dataspace_at_height(
                policy.target_lane,
                self.nexus(),
                self.block_height(),
            ) != Some(dataspace)
        {
            return Err(AxtCurrentIssuerErrorV1::PolicyMismatch);
        }
        let mut counter = projected
            .counters
            .get(&dataspace)
            .copied()
            .or_else(|| world.axt_handle_counters().get(&dataspace).copied())
            .ok_or(AxtCurrentIssuerErrorV1::HandleCounter)?;
        counter
            .try_advance(handle.handle_era, handle.sub_nonce)
            .map_err(|_| AxtCurrentIssuerErrorV1::HandleCounter)?;
        if handle.axt_binding != envelope_binding {
            return Err(AxtCurrentIssuerErrorV1::InvocationBinding);
        }
        if world
            .asset_definitions()
            .get(&handle.asset_definition_id)
            .is_none()
        {
            return Err(AxtCurrentIssuerErrorV1::AssetIncarnation);
        }
        let incarnation = world
            .axt_asset_incarnations()
            .get(&handle.asset_definition_id)
            .copied()
            .filter(|incarnation| incarnation.validate().is_ok())
            .ok_or(AxtCurrentIssuerErrorV1::AssetIncarnation)?;
        let issuer = resolve_axt_issuer_binding(world, dataspace, policy.manifest_root)
            .map_err(AxtCurrentIssuerErrorV1::Issuer)?;
        let context = AxtHandleIssuerContextV1 {
            network_id: *self.network_id(),
            asset_dsid: dataspace,
            asset_definition_incarnation: incarnation,
            issuer: issuer.issuer,
            issuer_manifest_root: policy.manifest_root,
            code_root: code_hash.into(),
            abi_version: 1,
            abi_hash: profile.abi_hash(),
        };
        spend
            .verify_issuer_signatures_v1(context, spend.authorization.anchor, &issuer.public_key)
            .map_err(AxtCurrentIssuerErrorV1::Authentication)?;
        if world
            .axt_asset_incarnations
            .get_before_block(&handle.asset_definition_id)
            != Some(&incarnation)
        {
            return Err(AxtCurrentIssuerErrorV1::AssetIncarnation);
        }
        if self.axt_block_start_snapshot.issuer_binding(dataspace).ok() != Some(&issuer) {
            return Err(AxtCurrentIssuerErrorV1::PendingAuthorizationTransition);
        }
        let source = AccountId::parse_encoded(&spend.draft.intent.op.from)
            .map_err(|_| AxtCurrentIssuerErrorV1::InvalidTransfer)?;
        let asset = AssetId::new(handle.asset_definition_id.clone(), source);
        let scope = world
            .resolve_asset_scope_for_hint(&asset, Some(dataspace))
            .map_err(|_| AxtCurrentIssuerErrorV1::BalanceScope)?;
        ivm_abi::axt::validate_remote_spend_asset_scope(dataspace, scope)
            .map_err(|_| AxtCurrentIssuerErrorV1::BalanceScope)?;
        let timing = self.nexus().axt;
        // The shared slot calculation clamps its input. Reject an over-limit
        // signed allowance in milliseconds even when both round to one slot.
        if handle
            .max_clock_skew_ms
            .is_some_and(|requested| u64::from(requested) > timing.max_clock_skew_ms)
        {
            return Err(AxtCurrentIssuerErrorV1::ExcessiveClockSkew);
        }
        let expiry = ivm_abi::axt::expiry_slot_with_skew(
            spend.authorization.expiry_slot,
            timing.slot_length_ms,
            timing.max_clock_skew_ms,
            handle.max_clock_skew_ms,
        );
        if slot > expiry {
            return Err(AxtCurrentIssuerErrorV1::Expired);
        }
        let nonce = spend.replay_key_v1();
        if projected.nonces.contains(&nonce) || world.axt_spend_nonce_ledger().get(&nonce).is_some()
        {
            return Err(AxtCurrentIssuerErrorV1::NonceConsumed);
        }
        let transfer = AxtSourceTransferReplayKeyV1::from_spend_v1(spend)
            .map_err(AxtCurrentIssuerErrorV1::Authentication)?;
        if projected.transfers.contains(&transfer)
            || world
                .axt_source_transfer_replay_ledger()
                .get(&transfer)
                .is_some()
        {
            return Err(AxtCurrentIssuerErrorV1::SourceTransferConsumed);
        }
        let replay = AxtHandleReplayKey::from_handle(dataspace, handle);
        if world.axt_replay_ledger().get(&replay).is_some() {
            return Err(AxtCurrentIssuerErrorV1::HandleConsumed);
        }
        let amount = spend
            .draft
            .intent
            .op
            .amount
            .as_ref()
            .ok_or(AxtCurrentIssuerErrorV1::InvalidTransfer)?;
        let family = AxtHandleBudgetKey::from_handle(handle);
        let mut budget = projected
            .budgets
            .get(&family)
            .cloned()
            .or_else(|| world.axt_handle_budget_ledger().get(&family).cloned())
            .unwrap_or_else(AxtHandleBudgetRecord::empty);
        budget
            .try_consume(&family, amount, expiry)
            .map_err(AxtCurrentIssuerErrorV1::Budget)?;
        let record = AxtReplayRecord {
            dataspace,
            budget_key: family.clone(),
            used_slot: slot,
            retain_until_slot: expiry,
        };
        record
            .validate_for_key(&replay)
            .map_err(|_| AxtCurrentIssuerErrorV1::InvalidTransfer)?;
        if !projected
            .claims
            .insert(spend.draft.source_occurrence.remote_spend_claim_commitment)
        {
            return Err(AxtCurrentIssuerErrorV1::InvalidTransfer);
        }
        projected.counters.insert(dataspace, counter);
        projected.budgets.insert(family, budget);
        projected.nonces.insert(nonce);
        projected.transfers.insert(transfer);
        Ok(ProjectedUse {
            nonce,
            transfer,
            handle: replay,
            record,
        })
    }
}

#[cfg(test)]
pub(super) mod tests;
