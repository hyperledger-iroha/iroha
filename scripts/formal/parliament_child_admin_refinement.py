#!/usr/bin/env python3
"""Extract the permissioned data space administrator certificate and authenticated root gates."""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess
import sys

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
DATA = "crates/iroha_data_model/src/runtime/child_admin.rs"
CORE = "crates/iroha_core/src/runtime/child_admin.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/ChildAdminRustSource.lean"

# rustc matches the entire functions and extracts the comparisons actually executed.
# Equality on fixed identities and public-key ordering use their canonical projections.
RULES = {
    "identity": (CORE, None, "pub(crate) fn authenticated_identity(", """pub(crate) fn authenticated_identity(
    state: &mut StateTransaction<'_, '_>,
) -> Result<ChildRootIdentityV1, Error> {
    let scope = crate::executor::root_scope::execution_root_scope(state).map_err(rejected)?;
    let SumeragiRootScope::Dataspace {
        parent_network_id,
        dataspace_id,
    } = scope
    else {
        return Err(rejected("the Universal root uses SORA Parliament"));
    };
    let network = *state.network_id();
    let instance = scope
        .instance_id(
            &crate::sumeragi::crypto::BlsCrypto::new(),
            network,
            state.chain_id().as_str(),
        )
        .map_err(rejected)?;
    Ok(ChildRootIdentityV1 {
        network,
        parent_network: parent_network_id,
        dataspace: dataspace_id,
        instance: instance.0,
    })
}"""),
    "authority": (CORE, None, "fn committed_authority(", """fn committed_authority(
    state: &mut StateTransaction<'_, '_>,
) -> Result<ChildRuntimeAdminStateV1, Error> {
    if !ordinary_context(state) {
        return Err(rejected(
            "requires ordinary direct execution outside genesis, callbacks and retained contexts",
        ));
    }
    if !enabled(state.world.runtime_selection.canonical()).map_err(rejected)? {
        return Err(rejected(
            "the authenticated child administrator service is not selected",
        ));
    }
    let root = authenticated_identity(state)?;
    super::lifecycle_activation::validate_child_foundation(&*state.world, root.network)
        .map_err(|error| state.attempt_error_to_instruction_error(error.map_rejection(rejected)))?;
    let committed = state
        .world
        .runtime_child_admin_state
        .get()
        .clone()
        .ok_or_else(|| {
            rejected(
                "selected empty storage does not establish a genesis-founded administrator policy",
            )
        })?;
    committed
        .validate()
        .map_err(|error| model_error(error, state))?;
    if committed.root $authority_root:tt root {
        return Err(rejected(
            "committed policy does not belong to this authenticated child instance",
        ));
    }
    Ok(committed)
}"""),
    "root": (DATA, 'ChildRootIdentityV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ChildAdminErrorV1> {
        if self.dataspace $space:tt DataSpaceId::UNIVERSAL || self.instance $instance:tt [0; 32] {
            return Err(ChildAdminErrorV1::Shape("invalid child root identity"));
        }
        Ok(())
    }"""),
    "policy": (DATA, 'ChildRuntimeAdminPolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ChildAdminErrorV1> {
        if self.revision $revision:tt 0
            || self.admins.is_empty()
            || self.admins.len() > MAX_CHILD_ADMIN_SIGNERS_V1
            || !self.admins.windows(2).all(|pair| pair[0] $order:tt pair[1])
        {
            return Err(ChildAdminErrorV1::Shape("invalid admin roster or revision"));
        }
        if self.threshold == 0 || usize::from(self.threshold) $quorum_bound:tt self.admins.len() {
            return Err(ChildAdminErrorV1::Shape("invalid admin threshold"));
        }
        if self.notice.activation.blocks == 0 || self.notice.validate().is_err() {
            return Err(ChildAdminErrorV1::Shape("invalid committed upgrade notice"));
        }
        if let Some(provenance) = &self.provenance
            && (provenance.signers.len() > MAX_CHILD_ADMIN_SIGNERS_V1
                || provenance.validate().is_err())
        {
            return Err(ChildAdminErrorV1::Shape(
                "invalid release provenance policy",
            ));
        }
        check_size(self, MAX_CHILD_ADMIN_POLICY_BYTES_V1)
    }"""),
    "state": (DATA, 'ChildRuntimeAdminStateV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ChildAdminErrorV1> {
        self.root.validate()?;
        self.policy.validate()
    }"""),
    "plan": (DATA, 'ChildRuntimeAdminPlanV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), ChildAdminErrorV1> {
        self.root.validate()?;
        if self.policy_revision == 0
            || self.policy_id == [0; 32]
            || self.valid_from == 0
            || self.valid_from $range:tt self.valid_until
        {
            return Err(ChildAdminErrorV1::Shape(
                "invalid policy or validity interval",
            ));
        }
        match &self.action {
            ChildRuntimeAdminActionV1::Schedule {
                change_set,
                provenance,
            } => {
                if change_set.network != self.root.network
                    || change_set.root $schedule_root:tt RootScopeV1::DataSpace(self.root.dataspace)
                    || change_set.effective_height $earliest:tt 2
                    || provenance.len() > MAX_CHILD_ADMIN_SIGNERS_V1
                {
                    return Err(ChildAdminErrorV1::Shape(
                        "foreign or malformed scheduled change",
                    ));
                }
            }
            ChildRuntimeAdminActionV1::RotatePolicy(next) => {
                next.validate()?;
                if self.policy_revision.checked_add(1) != Some(next.revision) {
                    return Err(ChildAdminErrorV1::Shape(
                        "rotation must advance policy revision once",
                    ));
                }
            }
            ChildRuntimeAdminActionV1::Cancel(_) => {}
        }
        check_size(self, MAX_CHILD_ADMIN_CERTIFICATE_BYTES_V1)
    }"""),
    "plan_bytes": (DATA, 'ChildRuntimeAdminPlanV1', "pub fn to_bytes(", """pub fn to_bytes(&self) -> Result<Vec<u8>, ChildAdminErrorV1> {
        self.validate()?;
        norito::core::classify_decode_attempt(|| norito::encode_canonical(self))
            .map_err(ChildAdminErrorV1::Resource)
    }"""),
    "signing": (DATA, 'ChildRuntimeAdminPlanV1', "pub fn signing_bytes(", """pub fn signing_bytes(&self) -> Result<Vec<u8>, ChildAdminErrorV1> {
        let bytes = self.to_bytes()?;
        norito::core::classify_decode_attempt(|| {
            let length = CHILD_ADMIN_SIGNATURE_DOMAIN_V1
                .len()
                .checked_add(bytes.len())
                .ok_or(norito::Error::LengthMismatch)?;
            norito::core::reserve_decode_allocation(length)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(length)
                .map_err(|_| norito::Error::AllocationFailed {
                    bytes: u64::try_from(length).unwrap_or(u64::MAX),
                })?;
            payload.extend_from_slice(CHILD_ADMIN_SIGNATURE_DOMAIN_V1);
            payload.extend_from_slice(&bytes);
            Ok(payload)
        })
        .map_err(ChildAdminErrorV1::Resource)
    }"""),
    "sig": (DATA, 'ChildRuntimeAdminCertificateV1', "pub fn verify_signatures(", """pub fn verify_signatures(&self) -> Result<(), ChildAdminErrorV1> {
        if self.signatures.is_empty()
            || self.signatures.len() $sig_limit:tt MAX_CHILD_ADMIN_SIGNERS_V1
            || !self
                .signatures
                .windows(2)
                .all(|pair| pair[0].signer $signer_order:tt pair[1].signer)
        {
            return Err(ChildAdminErrorV1::Shape(
                "invalid certificate signer order or count",
            ));
        }
        check_size(self, MAX_CHILD_ADMIN_CERTIFICATE_BYTES_V1)?;
        let bytes = self.plan.signing_bytes()?;
        for (index, signed) in self.signatures.iter().enumerate() {
            signed
                .signature
                .verify(&signed.signer, &bytes)
                .map_err(|error| match error {
                    iroha_crypto::Error::UnsupportedImplementation(original) => {
                        ChildAdminErrorV1::CryptoUnavailable(original)
                    }
                    _ => ChildAdminErrorV1::BadSignature(index),
                })?;
        }
        Ok(())
    }"""),
    "verify": (DATA, 'ChildRuntimeAdminCertificateV1', "pub fn verify_against(", """pub fn verify_against(
        &self,
        state: &ChildRuntimeAdminStateV1,
        height: u64,
    ) -> Result<(), ChildAdminErrorV1> {
        state.validate()?;
        if self.plan.root $root_match:tt state.root {
            return Err(ChildAdminErrorV1::RootMismatch);
        }
        if self.plan.policy_revision $revision_match:tt state.policy.revision
            || self.plan.policy_id $policy_match:tt state.policy.id()?
        {
            return Err(ChildAdminErrorV1::PolicyMismatch);
        }
        if self.plan.nonce $nonce_match:tt state.next_nonce || state.next_nonce $exhausted:tt u64::MAX {
            return Err(ChildAdminErrorV1::Nonce);
        }
        if height $starts:tt self.plan.valid_from || height $expires:tt self.plan.valid_until {
            return Err(ChildAdminErrorV1::Validity);
        }
        self.verify_signatures()?;
        if self.signatures.len() $threshold:tt usize::from(state.policy.threshold) {
            return Err(ChildAdminErrorV1::Threshold);
        }
        if self
            .signatures
            .iter()
            .any(|signed| state.policy.admins.binary_search(&signed.signer).is_err())
        {
            return Err(ChildAdminErrorV1::UnauthorizedSigner);
        }
        Ok(())
    }"""),
    "notice_check": ("crates/iroha_data_model/src/parameter/runtime_upgrade_policy.rs", 'RuntimeUpgradePolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), RuntimeUpgradePolicyErrorV1> {
        if self.disable.blocks < self.activation.blocks
            || self.disable.ms < self.activation.ms
            || self.disable.approval_cushion_ms < self.activation.approval_cushion_ms
        {
            return Err(RuntimeUpgradePolicyErrorV1::DisableShorterThanActivation);
        }
        Ok(())
    }"""),
    "provenance_check": ("crates/iroha_data_model/src/parameter/runtime_provenance_policy.rs", 'RuntimeProvenancePolicyV1', "pub fn validate(", """pub fn validate(&self) -> Result<(), RuntimeProvenancePolicyErrorV1> {
        if self.signers.is_empty() || !self.signers.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(RuntimeProvenancePolicyErrorV1::Signers);
        }
        let threshold = usize::try_from(self.threshold)
            .map_err(|_| RuntimeProvenancePolicyErrorV1::Threshold)?;
        if threshold == 0 || threshold > self.signers.len() {
            return Err(RuntimeProvenancePolicyErrorV1::Threshold);
        }
        Ok(())
    }"""),
    "consume": ("crates/iroha_core/src/runtime/child_admin/direct.rs", None, "pub(super) fn consume(", """pub(super) fn consume(
    state: &mut StateTransaction<'_, '_>,
    wire: &'static str,
    instruction: &impl norito::NoritoSerialize,
) -> Result<(), InstructionExecutionError> {
    let source = state
        .child_runtime_admin_entrypoint
        .take()
        .ok_or_else(|| super::rejected("requires its sole original signed native instruction"))?;
    if !super::ordinary_context(state) || source.wire $wire:tt wire {
        return Err(super::rejected(
            "direct child instruction source does not match execution",
        ));
    }
    let digest = fingerprint(instruction).map_err(|error| {
        state.attempt_error_to_instruction_error(canonical_decode_attempt_error(
            error,
            super::rejected,
        ))
    })?;
    if source.digest $digest:tt digest {
        return Err(super::rejected(
            "child instruction was substituted after source capture",
        ));
    }
    Ok(())
}"""),
    "prepare": ("crates/iroha_core/src/runtime/child_admin.rs", None, "fn prepare_action(", """fn prepare_action(
    certificate: &ChildRuntimeAdminCertificateV1,
    committed: &mut ChildRuntimeAdminStateV1,
    state: &mut StateTransaction<'_, '_>,
) -> Result<PreparedAction, Error> {
    let height = state._curr_block.height().get();
    certificate
        .verify_against(committed, height)
        .map_err(|error| model_error(error, state))?;
    committed.next_nonce = committed
        .next_nonce
        .checked_add($advance:literal)
        .ok_or_else(|| rejected("administrator nonce exhausted"))?;
    match &certificate.plan.action {
        ChildRuntimeAdminActionV1::Schedule {
            change_set,
            provenance,
        } => {
            let notice = change_set::notice_for(&committed.policy.notice, change_set);
            if change_set
                .effective_height
                .checked_sub(height)
                .is_none_or(|distance| distance $notice:tt notice.blocks)
            {
                return Err(rejected(
                    "scheduled child change does not satisfy its committed notice",
                ));
            }
            let bytes =
                norito::core::classify_decode_attempt(|| norito::encode_canonical(change_set))
                    .map_err(|error| {
                        state.attempt_error_to_instruction_error(canonical_decode_attempt_error(
                            error, rejected,
                        ))
                    })?;
            let id = ChangeSetId(
                Hash::new_from_chunks(&[
                    iroha_data_model::runtime::lifecycle::CHANGE_SET_ID_DOMAIN,
                    &bytes,
                ])
                .into(),
            );
            if state.world.runtime_change_sets.get(&id).is_some() {
                return Err(rejected("change set has already been recorded"));
            }
            match &committed.policy.provenance {
                Some(policy) => check_change_set_provenance(
                    id,
                    &policy.signers,
                    policy.threshold as usize,
                    provenance,
                )
                .map_err(rejected)?,
                None if !provenance.is_empty() => {
                    return Err(rejected(
                        "the explicit policy does not select provenance endorsements",
                    ));
                }
                None => {}
            }
            let due = |record: &ChangeSetRecordV1| {
                record.status == ChangeSetStatusV1::Scheduled
                    && record.change_set.effective_height $due_before:tt change_set.effective_height
            };
            let count = state
                .world
                .runtime_change_sets
                .iter()
                .filter(|(_, record)| due(record))
                .count();
            let mut scheduled = norito::core::classify_decode_attempt(|| {
                let bytes = count
                    .checked_mul(core::mem::size_of::<(&ChangeSetId, &ChangeSetRecordV1)>())
                    .ok_or(norito::Error::LengthMismatch)?;
                norito::core::reserve_decode_allocation(bytes)?;
                let mut records = Vec::new();
                records
                    .try_reserve_exact(count)
                    .map_err(|_| norito::Error::AllocationFailed {
                        bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                    })?;
                Ok(records)
            })
            .map_err(|error| {
                state.attempt_error_to_instruction_error(canonical_decode_attempt_error(
                    error, rejected,
                ))
            })?;
            for (id, record) in state.world.runtime_change_sets.iter() {
                if record.status != ChangeSetStatusV1::Scheduled {
                    continue;
                }
                if record.change_set.network != committed.root.network
                    || record.change_set.root != RootScopeV1::DataSpace(committed.root.dataspace)
                {
                    return Err(rejected(
                        "the child's scheduled timeline contains a foreign root",
                    ));
                }
                if due(record) {
                    scheduled.push((id, record));
                }
            }
            scheduled
                .sort_unstable_by_key(|(id, record)| (record.change_set.effective_height, **id));
            let projection = change_set::successor_from_ordered_records(
                change_set,
                id,
                state.world.runtime_selection.canonical(),
                &scheduled,
                &PublishedDefinitions(&state.world.runtime_definitions),
            )?;
            let support_window_blocks = change_set::checked_support_window(
                change_set,
                if projection.spartan_cutover {
                    NonZeroU64::MIN
                } else {
                    committed.policy.notice.support_window_blocks
                },
            )?;
            let now = change_set::block_ms(state);
            Ok(PreparedAction::Schedule(
                id,
                ChangeSetRecordV1 {
                    change_set: change_set.clone(),
                    status: ChangeSetStatusV1::Scheduled,
                    proposed_ms: now,
                    approved_height: height,
                    approved_ms: now,
                    notice,
                    support_window_blocks,
                    attestations: Vec::new(),
                },
            ))
        }
        ChildRuntimeAdminActionV1::Cancel(id) => {
            let mut record = state
                .world
                .runtime_change_sets
                .get(id)
                .cloned()
                .ok_or_else(|| rejected("change set is not recorded"))?;
            if record.status $cancel_state:tt ChangeSetStatusV1::Scheduled
                || record.change_set.network != committed.root.network
                || record.change_set.root $cancel_root:tt RootScopeV1::DataSpace(committed.root.dataspace)
            {
                return Err(rejected(
                    "cancellation requires a scheduled change belonging to this child",
                ));
            }
            record.status = ChangeSetStatusV1::Cancelled(height);
            Ok(PreparedAction::Cancel(*id, record))
        }
        ChildRuntimeAdminActionV1::RotatePolicy(policy) => {
            committed.policy = policy.clone();
            Ok(PreparedAction::Rotate)
        }
    }
}"""),
    "dispatch": ("crates/iroha_core/src/runtime/child_admin.rs", 'impl Execute for AuthorizeChildRuntimeActionV1', "fn execute(", """fn execute(
        self,
        _authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        direct::consume(state, Self::WIRE_ID, &self)?;
        let mut committed = committed_authority(state)?;
        let prepared = prepare_action(&self.certificate, &mut committed, state)?;
        let event = match prepared {
            PreparedAction::Schedule(id, record) => {
                let event = RuntimeUpgradeEvent::Scheduled(RuntimeUpgradeScheduled {
                    id,
                    effective_height: record.change_set.effective_height,
                });
                super::containment::record_review(
                    &mut state.world,
                    id,
                    &record.change_set,
                    state._curr_block.height().get(),
                );
                state.world.runtime_change_sets.insert(id, record);
                Some(event)
            }
            PreparedAction::Cancel(id, record) => {
                state.world.runtime_change_sets.insert(id, record);
                Some(RuntimeUpgradeEvent::Canceled(RuntimeUpgradeCanceled {
                    id,
                    height: state._curr_block.height().get(),
                }))
            }
            PreparedAction::Rotate => None,
        };
        *state.world.runtime_child_admin_state.get_mut() = Some(committed);
        state.world.emit_events(event);
        Ok(())
    }"""),

    "policy_id": ("crates/iroha_data_model/src/runtime/child_admin.rs", 'ChildRuntimeAdminPolicyV1', "pub fn id(", """pub fn id(&self) -> Result<[u8; 32], ChildAdminErrorV1> {
        self.validate()?;
        digest(CHILD_ADMIN_POLICY_DOMAIN_V1, self)
    }"""),
    "ordinary": ("crates/iroha_core/src/runtime/child_admin.rs", None, "fn ordinary_context(", """fn ordinary_context(state: &StateTransaction<'_, '_>) -> bool {
    !crate::executor::is_initial_genesis_context(state)
        && state.genesis_execution_scope.is_none()
        && !state.execution_callback_active()
        && state.completing_obligation.is_none()
        && state.native_execution.is_none()
        && state.deferred_expectations.is_empty()
        && state.world.runtime_selection.get() == state.world.runtime_selection.canonical()
}"""),
    "enabled": ("crates/iroha_core/src/runtime/child_admin.rs", None, "pub(crate) fn enabled(", """pub(crate) fn enabled(selection: &RootSelectionV1) -> Result<bool, String> {
    let catalog = super::release_catalog().map_err(|error| error.to_string())?;
    let service = catalog
        .service_enabled(
            selection.services_profile,
            CHILD_ADMIN_SERVICE_V1,
            Hash::new(CHILD_ADMIN_SERVICE_CLOSURE_V1).into(),
        )
        .map_err(|error| error.to_string())?;
    Ok(service
        && selection
            .installed_storage
            .contains(&catalog.world_storage["world.runtime_child_admin_state"])
        && super::migration::lifecycle_installed(selection))
}"""),
    "capture_token": ("crates/iroha_core/src/runtime/child_admin/direct.rs", None, "pub(crate) fn capture_direct(", """pub(crate) fn capture_direct(
    state: &mut StateTransaction<'_, '_>,
    signed: &SignedTransaction,
    authority: &AccountId,
    instruction: &InstructionBox,
    index: usize,
    direct: bool,
) -> Result<Option<DirectInstruction>, ValidationFail> {
    let any = instruction.as_any();
    let wire = if any.is::<AuthorizeChildRuntimeActionV1>() {
        AuthorizeChildRuntimeActionV1::WIRE_ID
    } else if any.is::<AttestChildRuntimeSupportV1>() {
        AttestChildRuntimeSupportV1::WIRE_ID
    } else {
        return Ok(None);
    };
    let Executable::Instructions(items) = signed.instructions() else {
        return Ok(None);
    };
    if !direct
        || !super::ordinary_context(state)
        || index $first:tt 0
        || items.len() $single:tt 1
        || items.first() != Some(instruction)
        || signed.authority() $signer:tt authority
        || signed.network_id() != Some(state.network_id())
        || state.current_network_entrypoint_hash != Some(signed.hash_as_entrypoint())
        || state.tx_call_hash != Some(Hash::from(signed.hash_as_entrypoint()))
        || state.current_tx_hash != Some(signed.hash())
        || state.current_entrypoint_index.is_none()
    {
        return Ok(None);
    }
    match native_signed_transaction_frame_within_attempt_v1(
        signed,
        MAX_CHILD_ADMIN_CARRIER_BYTES_V1,
    ) {
        Ok(_) => {}
        Err(ExecutionAttemptError::Rejected(_)) => return Ok(None),
        Err(ExecutionAttemptError::Deferred(reason)) => return Err(state.defer_execution(reason)),
    }
    let digest = if let Some(value) = any.downcast_ref::<AuthorizeChildRuntimeActionV1>() {
        fingerprint(value)
    } else {
        fingerprint(
            any.downcast_ref::<AttestChildRuntimeSupportV1>()
                .expect("reviewed typed child instruction"),
        )
    }
    .map_err(|error| {
        state.attempt_error_to_validation_fail(canonical_decode_attempt_error(error, |error| {
            ValidationFail::NotPermitted(error.to_string())
        }))
    })?;
    Ok(Some(DirectInstruction { wire, digest }))
}"""),
    "notice_for": ("crates/iroha_core/src/runtime/change_set.rs", None, "#[must_use] pub fn notice_for(", """#[must_use]
pub fn notice_for(policy: &RuntimeUpgradePolicyV1, change_set: &ChangeSetV1) -> RuntimeNoticeV1 {
    if needs_disable_notice(change_set) {
        policy.$disable_notice:ident
    } else {
        policy.$activation_notice:ident
    }
}"""),
    "endorsements": ("crates/iroha_data_model/src/runtime/lifecycle.rs", None, "pub fn check_change_set_provenance(", """pub fn check_change_set_provenance(
    change_set: ChangeSetId,
    signers: &[PublicKey],
    threshold: usize,
    endorsements: &[ChangeSetEndorsementV1],
) -> Result<(), ProvenanceShortfall> {
    let endorsed: BTreeSet<&PublicKey> = endorsements
        .iter()
        .filter(|endorsement| {
            endorsement.change_set $endorsement_subject:tt change_set
                && signers.contains(&endorsement.signer)
                && endorsement.verify().is_ok()
        })
        .map(|endorsement| &endorsement.signer)
        .collect();
    if endorsed.len() $endorsement_threshold:tt threshold {
        Ok(())
    } else {
        Err(ProvenanceShortfall {
            have: endorsed.len(),
            need: threshold,
        })
    }
}"""),
}


def source_items():
    sources = {path: (ROOT / path).read_text() for path in {rule[0] for rule in RULES.values()}}
    _declaration(_source_code(sources[DATA]), "pub const MAX_CHILD_ADMIN_SIGNERS_V1: usize = 64;", None, DATA)
    for path, decl in (("crates/iroha_data_model/src/runtime/mod.rs", "pub mod child_admin;"),
                       ("crates/iroha_core/src/runtime.rs", "pub(crate) mod child_admin;"),
                       (CORE, "mod direct;")):
        _declaration(_source_code((ROOT / path).read_text()), decl, None, path)
    methods = {}
    for name, (path, owner, decl, _) in RULES.items():
        source = sources[path]
        if owner:
            source = read_body(source, _source_code(source), (owner if owner.startswith("impl ") else f"impl {owner}"), None, path)
        methods[name] = read_body(source, _source_code(source), decl, owner, path)
    return methods


PROGRAM = """
namespace ParliamentUpgrade.ChildAdminRefinement

open Iroha.Isi.Runtime (u64Max put)
open Iroha.Isi.Runtime.ChangeSets

inductive SignedScope where
  | universal
  | dataSpace (network parent dataSpace instanceId : Nat)

/-- The data space identity carries the signed parent, its own network and the native
instance derived for the signed scope and chain. A failed scope/instance read refuses. -/
def identityFor : SignedScope → Option ChildRoot
  | .universal => none
  | .dataSpace n parent ds instanceId => some ⟨n, parent, ds, instanceId⟩

def rootValid (root : ChildRoot) : Bool :=
  decide (root.dataspace @space@ 0) && decide (root.instanceId @instance@ 0)

def windows (lt : Nat → Nat → Bool) : List Nat → Bool
  | [] | [_] => true
  | a :: b :: xs => lt a b && windows lt (b :: xs)

def rustPolicy (p : AdminPolicy) : Bool :=
  decide (p.revision @revision@ 0) && !p.admins.isEmpty && decide (p.admins.length ≤ 64) &&
    windows (fun a b => decide (a @order@ b)) p.admins && p.threshold != 0 &&
    decide (p.threshold @quorum_bound@ p.admins.length) &&
    p.activation.blocks != 0 && noticeOk p && provenanceOk p.provenance && p.sized

def rustAction (root : ChildRoot) (rev : Nat) : Action → Bool
  | .schedule cs prov => cs.network == root.network && decide (cs.root @schedule_root@ .dataspace root.dataspace) &&
    decide (cs.effective @earliest@ 2) && decide (prov.length ≤ 64)
  | .cancel _ => true
  | .rotate next => rustPolicy next && decide (rev + 1 ≤ u64Max) && next.revision == rev + 1

def rustPlan (p : Plan) : Bool :=
  rootValid p.root && p.revision != 0 && p.policyId != 0 && p.validFrom != 0 &&
    decide (p.validFrom @range@ p.validUntil) && rustAction p.root p.revision p.action && p.sized

/-- Binary search uses the committed strictly ordered roster. Keys.signed verifies the
domain-separated canonical encoding of this plan with the key in each signature. -/
def rustVerify (k : Keys) (cert : Cert) (m : Admin) (height : Nat) : Bool :=
  rootValid m.root && rustPolicy m.policy && decide (cert.plan.root @root_match@ m.root) &&
    decide (cert.plan.revision @revision_match@ m.policy.revision) &&
    decide (cert.plan.policyId @policy_match@ k.policyId m.policy) &&
    decide (cert.plan.nonce @nonce_match@ m.nextNonce) && decide (m.nextNonce @exhausted@ u64Max) &&
    decide (height @starts@ cert.plan.validFrom) && decide (height @expires@ cert.plan.validUntil) &&
    !cert.sigs.isEmpty && decide (cert.sigs.length @sig_limit@ 64) &&
    windows (fun a b => decide (a @signer_order@ b)) (cert.sigs.map Sig.signer) && cert.sized &&
    rustPlan cert.plan && cert.sigs.all (k.signed cert.plan) &&
    decide (cert.sigs.length @threshold@ m.policy.threshold) &&
    cert.sigs.all (fun sig => m.policy.admins.contains sig.signer)

/-- Ordinary direct context, service selection and validation of the committed foundation are host inputs. -/
def rustAuthority (s : State) : Option Admin := do
  guard s.ordinary
  guard s.childService
  let root ← s.identity
  guard s.foundation
  let committed ← s.admin
  guard (rootValid committed.root && rustPolicy committed.policy)
  guard (committed.root @authority_root@ root)
  pure committed

structure ExecutionContext where
  initialGenesis : Bool
  genesisScope : Bool
  callback : Bool
  completingObligation : Bool
  nativeExecution : Bool
  pendingExpectations : Bool
  canonicalSelection : Bool
  adminService : Bool
  adminStorage : Bool
  lifecycleInstalled : Bool

def ordinary (x : ExecutionContext) : Bool :=
  !x.initialGenesis && !x.genesisScope && !x.callback && !x.completingObligation &&
    !x.nativeExecution && !x.pendingExpectations && x.canonicalSelection

def enabled (x : ExecutionContext) : Bool := x.adminService && x.adminStorage && x.lifecycleInstalled

/-- Observations of the immutable signed envelope, typed instruction and selected State. -/
structure Source where
  direct : Bool
  ordinary : Bool
  nativeVector : Bool
  index : Nat
  count : Nat
  sameInstruction : Bool
  signedBy : Nat
  authority : Nat
  sameNetwork : Bool
  sameNetworkEntry : Bool
  sameCall : Bool
  sameTransaction : Bool
  indexed : Bool
  signedFrameAccepted : Bool
  /-- Authorized/attest tags only. Unsupported instruction types and local hash refusal give none. -/
  typedFingerprint : Option (Nat × Nat)

def rustCapture (s : Source) : Option (Nat × Nat) := do
  let token ← s.typedFingerprint
  guard (s.direct && s.ordinary && s.nativeVector && decide (s.index @first@ 0) &&
    decide (s.count @single@ 1) && s.sameInstruction && decide (s.signedBy @signer@ s.authority) &&
    s.sameNetwork && s.sameNetworkEntry && s.sameCall && s.sameTransaction && s.indexed && s.signedFrameAccepted)
  pure token

def rustDirect (k : Keys) (cert : Cert) (s : State) : Bool :=
  match s.childEntry with
  | none => false
  | some (wire, digest) => s.ordinary && decide (wire @wire@ authorizeTag) &&
    decide (digest @digest@ k.fingerprint cert)

def rustNotice (p : AdminPolicy) (cs : ChangeSet) : Notice :=
  if cs.disables then p.@disable_notice@ else p.@activation_notice@

def rustProvenance (k : Keys) (p : AdminPolicy) (cs : ChangeSet) (es : List Endorsement) : Bool :=
  match p.provenance with
  | none => es.isEmpty
  | some (signers, need) =>
    let keys := (es.filter (fun e => decide (e.changeSet @endorsement_subject@ cs.id) &&
      signers.contains e.signer && k.endorsed e)).map Endorsement.signer
    decide (keys.eraseDups.length @endorsement_threshold@ need)

def byHeightId (a b : Nat × Record) : Bool :=
  decide (a.2.changeSet.effective < b.2.changeSet.effective ∨
    (a.2.changeSet.effective = b.2.changeSet.effective ∧ a.1 ≤ b.1))

def rustDue (s : State) (index : List Nat) (effective : Nat) : List (Nat × Record) :=
  (index.filterMap fun id => match s.records id with
    | some r => if r.status = .scheduled ∧ r.changeSet.effective @due_before@ effective
      then some (id, r) else none
    | none => none).mergeSort byHeightId

/-- The input index enumerates the World change-set map. Canonical hashing, provenance,
successor validation and chronology use the comparisons and oracles in the source. -/
def rustChildAction (c : Crypto) (k : Keys) (index : List Nat) (m : Admin) (s : State)
    (a : Action) : Option State := do
  let nonce := m.nextNonce + @advance@
  guard (nonce ≤ u64Max)
  let spent := { m with nextNonce := nonce }
  let s := { s with childEntry := none }
  match a with
  | .schedule cs es =>
    let notice := rustNotice m.policy cs
    guard (s.height ≤ cs.effective && decide (cs.effective - s.height @notice@ notice.blocks))
    guard (s.records cs.id).isNone
    guard (rustProvenance k m.policy cs es)
    guard (index.all (fun i => (s.records i).all (fun r => r.status != .scheduled || ownRoot m r.changeSet)))
    guard (c.projects .committed s.selection (rustDue s index cs.effective) cs)
    let width := if cs.spartan then 1 else m.policy.window
    guard (validWindow cs.effective width)
    let record : Record := ⟨cs, .scheduled, s.nowMs, s.height, s.nowMs, notice, width, []⟩
    return { s with admin := some spent, records := put s.records cs.id (some record), containments := reviewed s cs }
  | .cancel id =>
    let record ← s.records id
    guard (record.status @cancel_state@ .scheduled && record.changeSet.network == m.root.network &&
      decide (record.changeSet.root @cancel_root@ .dataspace m.root.dataspace))
    return { s with admin := some spent, records := put s.records id (some { record with status := .cancelled s.height }) }
  | .rotate policy =>
    return { s with admin := some { spent with policy := policy } }

/-- World projection of AuthorizeChildRuntimeActionV1::execute after successful local resources.
A refused instruction can still consume its disposable direct-entry token. -/
def rustAuthorize (c : Crypto) (k : Keys) (index : List Nat) (cert : Cert) (s : State) : Option State := do
  guard (rustDirect k cert s)
  let committed ← rustAuthority s
  guard (rustVerify k cert committed s.height)
  rustChildAction c k index committed s cert.plan.action

/-- Project the original signed instruction and State read by the Core dispatch. The service
query authenticates the selected closure. Scope and instance-ID derivation are native inputs. -/
def sourceWorld (s : State) (ctx : ExecutionContext) (scope : SignedScope) (source : Source) : State :=
  { s with
    ordinary := ordinary ctx
    childService := enabled ctx
    identity := identityFor scope
    childEntry := rustCapture source }

end ParliamentUpgrade.ChildAdminRefinement
"""


def generate(items=None):
    items = source_items() if items is None else items
    values = capture({name: (rule[3], items[name]) for name, rule in RULES.items()})
    # Source conditions in failure branches are complemented. windows().all(lt)
    # is a positive guard in Rust, as it is in the list semantics in Lean.
    keep = {"==": "=", "!=": "≠", "<": "<", ">": ">", "<=": "≤", ">=": "≥"}
    negate = {"==": "≠", "!=": "=", "<": "≥", ">": "≤", "<=": ">", ">=": "<"}
    program = PROGRAM
    if not values["advance"].isdecimal():
        raise ValueError("unsupported checked nonce increment")
    program = program.replace("@advance@", values["advance"])
    for field in ("disable_notice", "activation_notice"):
        if values[field] not in {"disable", "activation"}:
            raise ValueError(f"unexpected notice field {values[field]!r}")
        program = program.replace(f"@{field}@", values[field])
    for name in re.findall(r"@(\w+)@", program):
        operators = keep if name in {"order", "signer_order", "due_before", "endorsement_subject", "endorsement_threshold"} else negate
        if values[name] not in operators:
            raise ValueError(f"unsupported Rust comparison {values[name]!r} in {name}")
        program = program.replace(f"@{name}@", operators[values[name]])
    anchors = dict.fromkeys(f"-- Rust: {p}::{(owner + ' {' if owner.startswith('impl ') else f'impl {owner} {{') if owner else decl.removeprefix('#[must_use] ')}"
                            for p, owner, decl, _ in RULES.values())
    return ("import Iroha.Isi.Runtime.ChildAdmin\n\n"
            "/-! Generated from the authenticated data space administrator Rust gates. -/\n\n"
            + "\n".join(anchors) + "\n" + program)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    mode = cli.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="verify generated source (default)")
    mode.add_argument("--write", action="store_true", help="write generated source")
    args = cli.parse_args()
    try:
        result = generate()
        if args.write:
            OUTPUT.write_text(result)
        elif result != OUTPUT.read_text():
            raise ValueError("data space administrator Rust lowering changed; regenerate and check its proof")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Checked {len(RULES)} data space administrator source items.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
