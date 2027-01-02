#!/usr/bin/env python3
"""Translate the production readiness predicates and the per-row activation dispatch to Lean.

rustc matches complete items in their owning Rust scopes and exports the operands and
constructors of the rules. Unknown syntax fails closed. The transition engine, native
checks, identity encoders, signatures and World callbacks are the named external operations.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import tempfile
from pathlib import Path

from sumeragi_rust_source import _scope, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
LIFECYCLE = "crates/iroha_data_model/src/runtime/lifecycle.rs"
CORE = "crates/iroha_core/src/runtime/change_set.rs"
ATTESTATION = "crates/iroha_core/src/runtime/attestation.rs"
NATIVE = "crates/iroha_core/src/runtime/native_amx_capture.rs"
OBLIGATIONS = "crates/iroha_core/src/runtime/obligations.rs"
SCHEDULE = "crates/iroha_core/src/sumeragi/schedule.rs"
EPOCH = "crates/iroha_data_model/src/sumeragi_finality/epoch_graph.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/ActivationRustSource.lean"

# Each fragment is matched by rustc's own token matcher. The names in braces below
# identify the ONLY holes; a different branch, caller operand or effect needs review.
RULES = {
    "covers": (LIFECYCLE, "SupportAttestationV1", "pub fn covers(", """
        pub fn covers(&self, change_set: ChangeSetId, start: u64, end: u64) -> bool {
            @covers@
        }"""),
    "window_end": (LIFECYCLE, "ChangeSetRecordV1", "pub fn support_window_end(", """
        pub fn support_window_end(&self) -> Option<u64> {
            self.change_set.effective_height.checked_add(self.support_window_blocks.get())
        }"""),
    "in_window": (LIFECYCLE, "ChangeSetRecordV1", "pub fn in_support_window(", """
        pub fn in_support_window(&self, height: u64) -> bool {
            self.change_set.effective_height <= height
                && self.support_window_end().is_some_and(|end| height < end)
        }"""),
    "has_later": (LIFECYCLE, "ChangeSetRecordV1", "pub fn has_later_height(", """
        pub fn has_later_height(&self, height: u64) -> bool {
            self.support_window_end().is_some_and(|end| height.saturating_add(1) < end)
        }"""),
    "counts": (LIFECYCLE, "SupportAttestationV1", "pub fn counts_for(", """
        pub fn counts_for(&self, change_set: ChangeSetId, height: u64) -> bool {
            @counts@
        }"""),
    "notice": (LIFECYCLE, "ChangeSetRecordV1", "pub fn notice_elapsed(", """
        pub fn notice_elapsed(&self, now_ms: u64) -> bool { @notice@ }"""),
    "payload": (LIFECYCLE, None, "fn signing_payload(", """
        fn signing_payload(domain: &[u8], value: &impl norito::core::NoritoSerialize,)
            -> Result<Vec<u8>, LifecycleSignatureError> {
            let bytes = norito::encode_canonical(value)
                .map_err(|error| LifecycleSignatureError::Encoding(error.to_string()))?;
            let mut payload = Vec::with_capacity(domain.len() + bytes.len());
            payload.extend_from_slice(domain);
            payload.extend_from_slice(&bytes);
            Ok(payload)
        }"""),
    "verify": (LIFECYCLE, None, "impl SignedSupportAttestationV1", """
        impl SignedSupportAttestationV1 {
            $(#[doc = $_doc:literal])*
            pub fn verify(&self) -> Result<(), LifecycleSignatureError> {
                let payload = signing_payload(SUPPORT_ATTESTATION_DOMAIN, &self.attestation)?;
                self.signature.verify(&self.attestation.validator, &payload)
                    .map_err(|_| LifecycleSignatureError::BadSignature)
            }
        }"""),
    "member": (LIFECYCLE, None, "fn member_supports(", """
        fn member_supports(member: &PublicKey, attestations: &[SignedSupportAttestationV1],
            change_set: ChangeSetId, height: u64,) -> bool {
            attestations.iter().$inner:ident(|signed| { @witness@ })
        }"""),
    "support": (LIFECYCLE, None, "pub fn committee_supports(", """
        pub fn committee_supports(committee: &[PublicKey], attestations: &[SignedSupportAttestationV1],
            change_set: ChangeSetId, height: u64,) -> bool {
            committee.iter().$outer:ident(|member| member_supports(member, attestations, change_set, height))
        }"""),
    "ready": (CORE, None, "pub fn ready(", """
        pub fn ready(record: &ChangeSetRecordV1, id: ChangeSetId, height: u64, now_ms: u64,
            committee: &[PublicKey],) -> bool { @ready@ }"""),
    "apply": (LIFECYCLE, "ChangeSetV1", "pub fn apply(", """
        pub fn apply(&self, predecessor: &RootSelectionV1, published: &impl DefinitionLookup,)
            -> Result<AppliedChangeSet, ChangeSetError> {
            self.apply_with_identities(predecessor, published,
                |selection| selection.id().map_err(ChangeSetError::from),
                |definition| definition.id().map_err(ChangeSetError::from),
                |change, kernel| Ok(super::keyed_state::imports_existing_storage(change, kernel)),)
        }"""),
    "engine": (LIFECYCLE, "ChangeSetV1", "fn apply_with_identities(", """
        fn apply_with_identities(&self, predecessor: &RootSelectionV1, published: &impl DefinitionLookup,
            selection_id: impl Fn(&RootSelectionV1) -> Result<SelectionId, ChangeSetError>,
            definition_id: impl Fn(&DefinitionDescriptorV1) -> Result<DefinitionId, ChangeSetError>,
            import_source: impl Fn(&ChangeSetV1, DefinitionId) -> Result<bool, ChangeSetError>,)
            -> Result<AppliedChangeSet, ChangeSetError> {
            if selection_id(predecessor)? $pred_op:tt self.predecessor {
                return Err(ChangeSetError::PredecessorMismatch); }
            let mut added = BTreeMap::new();
            let mut previous = None;
            for descriptor in &self.publish {
                let id = definition_id(descriptor)?;
                if previous.is_some_and(|previous| @order@) || published.definition(&id).$occupied:ident() {
                    return Err(ChangeSetError::NonCanonicalPublication); }
                previous = Some(id);
                added.insert(id, descriptor.clone());
            }
            let lookup = Overlay { base: published, added: &added, };
            let mut installed: BTreeSet<DefinitionId> = predecessor.installed_storage.iter().copied().collect();
            let mut active: BTreeSet<DefinitionId> = predecessor.active.iter().copied().collect();
            let mut bindings: BTreeMap<String, BindingV1> = predecessor.bindings.iter()
                .map(|binding| (binding.wire_id.clone(), binding.clone())).collect();
            let mut restrictions: BTreeMap<DefinitionId, RestrictionV1> = predecessor.restrictions.iter()
                .map(|entry| (entry.definition, entry.restriction)).collect();
            let mut closures: BTreeMap<[u8; 32], CompletionClosureV1> = predecessor.completion_closures.iter()
                .map(|closure| (closure.obligation, closure.clone())).collect();
            let mut kernel = predecessor.kernel;
            let mut commitment_profile = predecessor.commitment_profile;
            let mut services_profile = predecessor.services_profile;
            let import_existing = std::cell::OnceCell::new();
            for (index, transition) in self.transitions.iter().enumerate() { @transition_engine@ }
            let selection = RootSelectionV1 { kernel, commitment_profile, services_profile,
                installed_storage: installed.into_iter().collect(), active: active.into_iter().collect(),
                bindings: bindings.into_values().collect(),
                restrictions: restrictions.into_iter()
                    .map(|(definition, restriction)| RestrictionEntryV1 { definition, restriction, }).collect(),
                completion_closures: closures.into_values().collect(), };
            selection.check_closure(&lookup)?;
            if selection_id(&selection)? $succ_op:tt self.successor {
                return Err(ChangeSetError::SuccessorMismatch); }
            Ok(AppliedChangeSet { selection, published: added, })
        }"""),
    "scheduled": (CORE, None, "fn scheduled(", """
        fn scheduled(state_transaction: &crate::state::StateTransaction<'_, '_>,
            id: &ChangeSetId,) -> Result<ChangeSetRecordV1, Error> {
            match state_transaction.world.runtime_change_sets.get(id) {
                Some(record) if record.status == ChangeSetStatusV1::Scheduled => Ok(record.clone()),
                _ => Err(Error::InvariantViolation(format!($message:literal).into(),)),
            }
        }"""),
    "check_attestation": (CORE, None, "pub fn check_attestation(", """
        pub fn check_attestation(record: &ChangeSetRecordV1, id: ChangeSetId,
            signed: &SignedSupportAttestationV1, committee: &[PublicKey],) -> Result<(), Error> {
            let invalid = |reason: &str| Error::InvariantViolation(format!($prefix:literal).into());
            if record.status != ChangeSetStatusV1::Scheduled { return Err(invalid($schedule_error:literal)); }
            let attestation = &signed.attestation;
            let change_set = &record.change_set;
            if attestation.$f_id:ident != id
                || attestation.$f_pred:ident != change_set.$c_pred:ident
                || attestation.$f_succ:ident != change_set.$c_succ:ident
                || attestation.$f_network:ident != change_set.$c_network:ident
                || attestation.$f_root:ident != change_set.$c_root:ident { return Err(invalid($identity_error:literal)); }
            if !committee.contains(&attestation.validator) { return Err(invalid($member_error:literal)); }
            let end = record.support_window_end().ok_or_else(|| invalid($overflows:literal))?;
            if !attestation.covers(id, change_set.effective_height, end) {
                return Err(invalid($interval_error:literal)); }
            let incoming = (attestation.valid_until, attestation.tested_checkpoint);
            if record.attestations.iter().any(|existing| {
                let prior = &existing.attestation;
                let retained = (prior.valid_until, prior.tested_checkpoint);
                prior.validator == attestation.validator && incoming < retained
            }) {
                return Err(invalid($older_error:literal));
            }
            signed.verify().map_err(|_| invalid($sig_error:literal))
        }"""),
    "record": (CORE, None, "pub fn record_attestation(", """
        pub fn record_attestation(record: &mut ChangeSetRecordV1, signed: SignedSupportAttestationV1) {
            let validator = signed.attestation.validator.clone();
            match record.attestations.binary_search_by(|existing| existing.attestation.validator.cmp(&validator)) {
                Ok(index) => record.attestations[index] = signed,
                Err(index) => record.attestations.insert(index, signed),
            }
        }"""),
    "slot_height": (EPOCH, "ScheduledSlot", "pub const fn height(", """
        pub const fn height(&self) -> u64 {
            match self {
                Self::Ready(config) => config.height,
                Self::PendingBoundary { height, .. } => *height,
            }
        }"""),
    "slot_lookup": (EPOCH, "ConsensusSchedule", "pub fn get(", """
        pub fn get(&self, height: u64) -> Option<&ScheduledSlot> {
            self.entries.iter().find(|entry| entry.height() == height)
        }"""),
    "slot_ready": (EPOCH, "ConsensusSchedule", "pub fn ready(", """
        pub fn ready(&self, height: u64) -> Result<&ScheduledConfig, ScheduleError> {
            match self.get(height) {
                Some(ScheduledSlot::Ready(config)) => Ok(config),
                Some(ScheduledSlot::PendingBoundary { .. }) => Err(ScheduleError::Epoch(
                    $pending:literal.into(),
                )),
                None => Err(ScheduleError::Malformed),
            }
        }"""),
    "scheduled_committee": (SCHEDULE, None, "pub fn scheduled_committee(", """
        pub fn scheduled_committee(world: &impl crate::state::WorldReadOnly,
            height: u64,) -> Result<Vec<PeerId>, ScheduleError> {
            let schedule = world.consensus_schedule();
            if !schedule.is_well_formed() { return Err(ScheduleError::Malformed); }
            let config = schedule.ready(height)?;
            config.height_config()?;
            Ok(config.epoch.committee.iter().map(|member| member.validator.clone()).collect())
        }"""),
    "support_committee": (ATTESTATION, None, "pub fn support_committee(", """
        pub fn support_committee(world: &impl WorldReadOnly, height: u64,)
            -> Result<Vec<PublicKey>, ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError>> {
            let peers = crate::sumeragi::schedule::scheduled_committee(world, height)
                .map_err(schedule_attempt_error)?;
            Ok(peers.iter().map(|peer| peer.public_key().clone()).collect())
        }"""),
    "schedule_error": (ATTESTATION, None, "fn schedule_attempt_error(", """
        fn schedule_attempt_error(error: crate::sumeragi::schedule::ScheduleError,)
            -> ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError> {
            use crate::sumeragi::schedule::ScheduleError;
            match error {
                ScheduleError::Admission(original) => ExecutionAttemptError::Deferred(original.into()),
                ScheduleError::Allocator { requested_bytes } => {
                    let original = iroha_allocation::AllocatorRefusal::try_from(
                        iroha_allocation::ChargedBufferError::Allocator { requested_bytes },
                    ).expect($allocation:literal);
                    ExecutionAttemptError::Deferred(original.into())
                }
                ScheduleError::CommittedSource(_) => {
                    ExecutionAttemptError::Deferred(ivm::ExecutionDeferral::LocalInvariantViolation.into())
                }
                invalid => ExecutionAttemptError::Rejected(invalid),
            }
        }"""),
    "submit": (CORE, None, "pub fn attest(", """
        pub fn attest(state_transaction: &mut crate::state::StateTransaction<'_, '_>,
            signed: SignedSupportAttestationV1,) -> Result<(), Error> {
            use iroha_data_model::events::data::runtime_upgrade::{RuntimeUpgradeAttested, RuntimeUpgradeEvent,};
            let id = signed.attestation.change_set;
            let mut record = scheduled(state_transaction, &id)?;
            let committee = super::attestation::support_committee(
                &state_transaction.world, state_transaction.block_height(),
            ).map_err(|error| {
                state_transaction.attempt_error_to_instruction_error(
                    error.map_rejection(|reason| Error::InvariantViolation(reason.to_string().into())),)
            })?;
            check_attestation(&record, id, &signed, &committee)?;
            let validator = signed.attestation.validator.clone();
            record_attestation(&mut record, signed);
            state_transaction.world.runtime_change_sets.insert(id, record);
            state_transaction.world.emit_events(Some(RuntimeUpgradeEvent::Attested(
                RuntimeUpgradeAttested { id, validator },)));
            Ok(())
        }"""),
    "amx_protocol_error": (NATIVE, 'Error', 'fn protocol_failure(', """
        fn protocol_failure(self) -> Result<Self, crate::state::StateStorageAdmissionError> {
                match self {
                    Self::Graph(original) => Err(crate::state::StateStorageAdmissionError::NativeAmx(
                        original,
                    )),
                    Self::Amx(error) => match crate::sumeragi::amx::classified_decode_refusal(&error) {
                        Some(original) => Err(crate::state::StateStorageAdmissionError::AmxDecode(
                            original,
                        )),
                        None => Ok(Self::Amx(error)),
                    },
                    invalid => Ok(invalid),
                }
            }"""),
    "amx_activation": (NATIVE, None, 'pub(super) fn activation_lapse(', """
        pub(super) fn activation_lapse(
            world: &WorldTransaction<'_, '_>,
            before: &RootSelectionV1,
            after: &RootSelectionV1,
        ) -> Result<Option<String>, crate::state::StateStorageAdmissionError> {
            match enabled(before) {
                Ok(false) => return Ok(None),
                Err(reason) => return Ok(Some(reason)),
                Ok(true) => {}
            }
            let budget = world.sccp_committee_generations.allocation_budget();
            let published = PublishedDefinitions(&world.runtime_definitions);
            let checked = validate_owners(world, |capture| {
                let id = {
                    let previous = funding::context(before, &published, capture, budget)?;
                    iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&previous.selection)
                        .map_err(codec_error)?
                };
                let next = funding::context(after, &published, capture, budget)?;
                if let Some(reason) =
                    funding::broken_by(capture, before, &next.selection, &published, budget)?
                {
                    return Err(refused(reason));
                }
                Ok(id)
            });
            match checked {
                Ok(()) => Ok(None),
                Err(error) => Ok(Some(error.protocol_failure()?.to_string())),
            }
        }"""),
    "amx_preparation": (OBLIGATIONS, 'LiveObligations', 'pub(super) fn for_activation(', """
        pub(super) fn for_activation(world: &crate::state::WorldTransaction<'_, '_>) -> Self {
                let amx = if super::native_amx_capture::enabled(world.runtime_selection.canonical())
                    == Ok(true)
                {
                    Self::default()
                } else {
                    Self::amx(
                        world.sumeragi_amx.get(),
                        world.sumeragi_amx_participant.get().canonical(),
                    )
                };
                Self::census(world, amx)
            }"""),
    "amx_pairing": (NATIVE, None, "pub(crate) fn check_transition(", """
        pub(crate) fn check_transition(
            world: &impl WorldReadOnly,
            before: &RootSelectionV1,
            after: &RootSelectionV1,
        ) -> Result<(), String> {
            let was = enabled(before)?;
            let next = enabled(after)?;
            let catalog = super::release_catalog().map_err(|error| error.to_string())?;
            let storage = catalog
                .additions
                .iter()
                .find(|addition| addition.module == super::catalog::additions::NATIVE_AMX_CAPTURE.module)
                .and_then(|addition| addition.storage.get("world.runtime_amx_captures"));
            if let Some(storage) = storage {
                if next != after.installed_storage.binary_search(storage).is_ok() {
                    return Err("native AMX service and capture table must be selected together".into());
                }
            } else if was || next {
                return Err("native AMX service has no compiled capture table".into());
            }
            if was != next
                && (live(world).next().is_some()
                    || world.runtime_amx_captures().iter().next().is_some()
                    || world
                        .sumeragi_amx_participant()
                        .canonical()
                        .is_some_and(|source| source.escrows.iter().any(|row| row.settled.is_none())))
            {
                return Err(
                    "native AMX service transition requires prior decisions and Yes custody to drain"
                        .into(),
                );
            }
            Ok(())
        }"""),
    "activate": (CORE, None, "pub fn activate_due(", """
        pub fn activate_due(wtx: &mut crate::state::WorldTransaction<'_, '_>, height: u64,
            now_ms: u64, committee: &[PublicKey],) -> Result<(), crate::state::StateStorageAdmissionError> {
            use iroha_data_model::events::data::runtime_upgrade::{
                RuntimeUpgradeActivated, RuntimeUpgradeEvent, RuntimeUpgradeLapsed, };
            let mut due: Vec<(u64, ChangeSetId)> = wtx.runtime_change_sets.iter()
                .filter(|(_, record)| { @due@ })
                .map(|(id, record)| (record.change_set.effective_height, *id)).collect();
            due.sort_unstable();
            let catalog = crate::runtime::release_catalog().map_err(|error| {
                crate::state::StateStorageAdmissionError::UnsupportedRuntime { height, reason: error.to_string(), }
            })?;
            let holding = super::containment::holding(wtx);
            let mut live = None;
            let mut waiting = false;
            for (_, id) in due {
                let Some(mut record) = wtx.runtime_change_sets.get(&id).cloned() else { continue; };
                let current = wtx.runtime_selection.get().clone();
                let can_activate = !waiting && ready(@call_ready@);
                if !can_activate && record.has_later_height(height)
                    && (waiting || iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&current)
                        .map_err(|original| {
                            super::attestation::ReleaseSupportError::Codec(original).into_block_start(height)
                        })? == record.change_set.predecessor) {
                    waiting = true;
                    continue;
                }
                let mut support_refusal = None;
                let mut replication_index = std::collections::BTreeMap::new();
                let applied = if can_activate {
                    record.change_set.apply(&current, &PublishedDefinitions(&wtx.runtime_definitions))
                        .ok().filter(|applied| { @common@ }).filter(|applied| {
                            match super::attestation::release_support_with_definitions(
                                catalog, &applied.selection,
                                &Staged { published: &PublishedDefinitions(&wtx.runtime_definitions),
                                    added: &applied.published }, ) {
                                Ok(super::attestation::ReleaseSupport::Missing(definition)) => {
                                    let named = record.change_set.successor;
                                    support_refusal = Some(crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                                        height, reason: format!($intermediate_message:literal),
                                    });
                                    return false;
                                }
                                Ok(super::attestation::ReleaseSupport::Supported) => {},
                                Err(original) => { support_refusal = Some(original.into_block_start(height)); return false; }
                            }
                            @native@
                        })
                } else { None };
                if let Some(original) = support_refusal { return Err(original); }
                let event = if let Some(applied) = applied {
                    super::lifecycle_support::projected_output_support(&*wtx, &applied.selection)
                        .map_err(|reason| crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                            height, reason: format!($output_message:literal, record.change_set.successor),
                        },)?;
                    for (key, value) in replication_index {
                        wtx.smart_contract_state.insert(key, value);
                    }
                    for (definition, descriptor) in applied.published {
                        wtx.runtime_definitions.insert(definition, descriptor);
                    }
                    super::committed_policy::install(wtx, &applied.selection, catalog, height)?;
                    *wtx.runtime_selection.get_mut() = applied.selection;
                    install_cells(wtx, &record.change_set, catalog, height)?;
                    super::retirement::record_governed_exclusions(wtx, &current, &record.change_set,
                        height, now_ms,)?;
                    super::migration::activated(wtx, &record.change_set, height);
                    record.status = ChangeSetStatusV1::$passed_status:ident(height);
                    RuntimeUpgradeEvent::$passed_event:ident(RuntimeUpgradeActivated {
                        id, height, successor: record.change_set.successor, })
                } else {
                    record.status = ChangeSetStatusV1::$failed_status:ident(height);
                    RuntimeUpgradeEvent::$failed_event:ident(RuntimeUpgradeLapsed { id, height })
                };
                wtx.runtime_change_sets.insert(id, record);
                wtx.emit_events(Some(event));
            }
            super::containment::resolve_taken_over(wtx, height, &holding);
            let selection = wtx.runtime_selection.get();
            let support = super::attestation::release_support_with_definitions(catalog, selection,
                &PublishedDefinitions(&wtx.runtime_definitions),)
                .map_err(|original| original.into_block_start(height))?;
            if let super::attestation::ReleaseSupport::Missing(definition) = support {
                let named = selection.id().map_or_else(|error| format!($encoding_error:literal), |id| id.to_string(),);
                return Err(crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                    height, reason: format!($missing_message:literal), },);
            }
            let block = wtx.parameters.get().block();
            super::lifecycle_support::selected_output_support(&*wtx,
                block.execution_output(), block.fastpq_source(),)
                .map_err(|reason| crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                    height, reason },)?;
            super::retirement::record_block(wtx, height, now_ms)?;
            Ok(())
        }"""),
}

COMMON = """
    if let Err(reason) = super::retirement::check_publication_capacity(
        &*wtx, &applied.selection, &applied.published, &record.change_set.transitions,) {
        iroha_logger::warn!(change_set = %id, %reason, $capacity_log:literal); return false; }
    if let Err(reason) = check_transition_support(&record.change_set, &current, &current, applied,
        &PublishedDefinitions(&wtx.runtime_definitions),) {
        iroha_logger::warn!(change_set = %id, %reason, $transition_log:literal); return false; }
    if let Some(reason) = super::migration::blocked(wtx, &record.change_set, &current,
        &Staged {published: &PublishedDefinitions(&wtx.runtime_definitions), added: &applied.published,},) {
        iroha_logger::warn!(change_set = %id, %reason, $migration_log:literal); return false; }
    if !super::catalog::sccp::retains_profiles(&*wtx, &applied.selection) {
        iroha_logger::warn!(change_set = %id, $sccp_verifier_log:literal); return false; }
    let stranded = super::obligations::stranded(&current, &applied.selection,
        &PublishedDefinitions(&wtx.runtime_definitions), live.get_or_insert_with(|| {
            super::obligations::LiveObligations::for_activation(wtx).with_registered(wtx, now_ms)
        }),);
    if let Some(reason) = &stranded { iroha_logger::warn!(change_set = %id, %reason, $stranded_log:literal); }
    else {
        match super::native_amx_capture::activation_lapse(wtx, &current, &applied.selection) {
            Ok(None) => {}
            Ok(Some(amx_gap)) => {
                iroha_logger::warn!(change_set = %id, %amx_gap, $amx_gap_log:literal);
                return false;
            }
            Err(amx_refusal) => {
                support_refusal = Some(amx_refusal);
                return false;
            }
        }
    }
    stranded.$absence:ident()
"""



def native_checks():
    """Recognize each release-dependent rejection and declare the observations it consumes."""
    bindings = """
        let scoped_before = super::state_scope_permission::selected(&current);
        let scoped_after = super::state_scope_permission::selected(&applied.selection);
        if scoped_after && !super::keyed_state::selected(&applied.selection) {
          iroha_logger::warn!(change_set = %id, $keyed_log:literal); return false; }
        let loses_revoke = scoped_before && scoped_after
            && super::state_scope_permission::revocation_executable(&current)
            && !super::state_scope_permission::revocation_executable(&applied.selection);
    """
    parts, names, guards = [], [], []

    def check(label, condition, success):
        names.append(label)
        parts.append("if " + condition + " { iroha_logger::warn!(change_set = %id, %reason, "
                     + f"${label}_log:literal); return false; }}")
        guards.append(success)

    parts.append("""
        match crate::governance::parliament_anonymous::ballot_capacity::installation_lapse(
            &*wtx, &current, &applied.selection, height $(,)?) {
            Ok(None) => {} $(,)?
            Ok(Some(reason)) => {
                iroha_logger::warn!(change_set = %id, %reason, $ballot_capacity_log:literal);
                return false;
            } $(,)?
            Err(original) => { support_refusal = Some(original); return false; } $(,)?
        }
    """)
    names.append("ballotCapacity")
    guards.append("n .ballotCapacity")
    parts.append("""
        if !crate::smartcontracts::isi::sccp::risk::preserves_obligations(&*wtx, &applied.selection) {
            iroha_logger::warn!(change_set = %id, $sccp_accounting_log:literal); return false; }
    """)
    names.append("sccpAccounting")
    guards.append("n .sccpAccounting")
    check("soracloud", "let Err(reason) = super::soracloud_service_permission::check_transition("
          "&*wtx, &current, &applied.selection,)", "n .soracloud")
    check("vaultDepositQuery", "let Err(reason) = super::vault_deposit_query::validate_transition("
          "catalog, &record.change_set, &current, &applied.selection,)", "n .vaultDepositQuery")
    parts.append(bindings)
    names.extend(["scopeBefore", "scopeAfter", "keyed", "revokeBefore", "revokeAfter"])
    guards.append("(!n .scopeAfter || n .keyed)")
    check("scopeInventory", "(scoped_before != scoped_after || loses_revoke) && let Err(reason) = "
          "super::state_scope_permission::validate_activation_inventory(&*wtx)",
          "(!(n .scopeBefore != n .scopeAfter || (n .scopeBefore && n .scopeAfter && n .revokeBefore && !n .revokeAfter)) || n .scopeInventory)")
    for module, label in [("state_row_permission", "row"), ("content_publish_permission", "content")]:
        names.extend([label + "Before", label + "After"])
        check(label + "Inventory", f"!super::{module}::selected(&current) && super::{module}::selected(&applied.selection) "
              f"&& let Err(reason) = super::{module}::validate_activation_inventory(&*wtx)",
              f"(n .{label}Before || !n .{label}After || n .{label}Inventory)")
    parts.append("""if matches!((super::sorafs_authority_enabled(&current),
        super::sorafs_authority_enabled(&applied.selection),), (Ok(false), Ok(true))) {""")
    names.append("sorafsNewlyEnabled")
    check("sorafsInventory", "let Err(reason) = crate::smartcontracts::isi::sorafs_authority::validate_activation_inventory(&*wtx)",
          "(!n .sorafsNewlyEnabled || n .sorafsInventory)")
    parts.append("}")
    check("redemptionTransition", """let Err(reason) = crate::kagemusha_wallet_v1::redemption::check_transition(
        &*wtx, &applied.selection, record.change_set.effective_height)""",
          "n .redemptionTransition")
    names.append("spartanCutover")
    check("spartanTransition", """let Err(reason) = crate::kagemusha_wallet_v1::spartan::validate_cutover(
        &current, &applied.selection, record.change_set.effective_height)
        .and_then(|()| crate::kagemusha_wallet_v1::spartan::check_transition(&*wtx, &applied.selection))""",
          "(n .spartanCutover && n .spartanTransition)")
    for label, module, method in [
        ("parliament", "catalog::parliament_runtime_enactment", "check_transition"),
        ("consent", "deferred_consent", "check_transition"),
    ]:
        check(label, f"let Err(reason) = super::{module}::{method}(&*wtx, &current, &applied.selection $(,)?)", f"n .{label}")
    check("privateSponsorship", """let Err(reason) = super::catalog::private_sponsorship::check_governed_transition(
        &*wtx, &current, &applied.selection, record.change_set.effective_height)""", "n .privateSponsorship")
    check("padding", """let Err(reason) = super::catalog::private_settlement_padding::check_transition(
        &*wtx, &current, &applied.selection $(,)?)""", "n .padding")
    # The complete enclosing rule pins the index writes to the activated branch.
    # These writes are outside the projection of the definition store.
    parts.append("""replication_index = match super::sorafs_reliability::check_transition(
        &*wtx, &current, &applied.selection, now_ms) {
        Ok(index) => index,
        Err(reason) => {
            iroha_logger::warn!(change_set = %id, %reason, $replication_log:literal);
            return false;
        }
    };""")
    names.append("replication")
    guards.append("n .replication")
    for label, module, method in [
        ("amx", "native_amx_capture", "check_transition"),
        ("game", "native_game_capture", "check_transition"),
        ("retirement", "retirement", "check_transition"),
        ("escrow", "native_escrow_capture", "check_transition"),
        ("policy", "committed_policy", "check_retirement"),
        ("contentRetires", "content_publish_permission", "check_retirement"),
        ("cleanup", "content_publish_permission", "check_cleanup"),
    ]:
        check(label, f"let Err(reason) = super::{module}::{method}(&*wtx, &current, &applied.selection $(,)?)", f"n .{label}")
    parts.append("""super::ironwood::validate_cutover(&current, &applied.selection,
        &Staged {published: &PublishedDefinitions(&wtx.runtime_definitions), added: &applied.published,},)
        .is_ok()""")
    names.append("ironwood")
    guards.append("n .ironwood")
    return " ".join(parts), names, guards


def check_module_wiring():
    """Bind the ordinary module paths and ready's imported lifecycle function."""
    for path, declaration in [
        ("crates/iroha_core/src/lib.rs", "pub mod runtime;"),
        ("crates/iroha_core/src/runtime.rs", "pub(crate) mod change_set;"),
        ("crates/iroha_core/src/runtime.rs", "pub(crate) mod obligations;"),
        ("crates/iroha_core/src/runtime.rs", "pub(crate) mod native_amx_capture;"),
        ("crates/iroha_core/src/runtime.rs", "pub(crate) mod vault_deposit_query;"),
        ("crates/iroha_core/src/runtime.rs", "pub mod catalog;"),
        ("crates/iroha_core/src/runtime/catalog.rs", "pub(crate) mod private_sponsorship;"),
        ("crates/iroha_data_model/src/lib.rs", "pub mod runtime;"),
        ("crates/iroha_data_model/src/runtime/mod.rs", "pub mod lifecycle;"),
    ]:
        code = _source_code((ROOT / path).read_text())
        if code.count(declaration) != 1:
            raise ValueError(f"{path}: expected unique {declaration}")
        offset = code.index(declaration)
        groups, start = _scope(code, offset)
        attributes = "".join(code[start:offset].split())
        if groups or attributes not in ("", "#[cfg_attr(test,deny(clippy::large_stack_arrays))]"):
            raise ValueError(f"{path}: unexpected module owner or path for {declaration}")
    code = _source_code((ROOT / CORE).read_text())
    for use in re.finditer(r"\bcommittee_supports\s*,", code):
        groups, _ = _scope(code, use.start())
        if len(groups) == 3 and all(delimiter == "{" for delimiter, _, _ in groups):
            owners = ["".join(code[start:opening].split()) for _, start, opening in groups]
            if owners[0] == "useiroha_data_model::" and owners[1].endswith(",runtime::") and owners[2].endswith("lifecycle::"):
                return
    raise ValueError("ready no longer imports committee_supports from the production lifecycle module")


def read_items() -> dict[str, str]:
    """Read the live items, disallowing conditional definitions or duplicate owners."""
    check_module_wiring()
    items = {}
    for name, (path, owner, declaration, _) in RULES.items():
        source = (ROOT / path).read_text()
        code = _source_code(source)
        code = re.sub(r"#\s*\[\s*must_use\s*\]", lambda m: " " * len(m[0]), code)
        items[name] = read_body(source, code, declaration, owner, path)
    return items


def capture(patterns: dict[str, tuple[str, str]]) -> dict[str, str]:
    """Let rustc decompose the full token trees. We only execute stringify! printers."""
    macros, calls = [], []
    for name, (pattern, item) in patterns.items():
        names = re.findall(r"@(\w+)@", pattern)
        singles = re.findall(r"\$([a-z]\w*):(?:ident|literal|expr|tt)", pattern)
        pattern = re.sub(r"@(\w+)@", lambda m: f"$(${m[1]}:tt)*", pattern)
        captures = [(n, f"$(${n})*") for n in names] + [(n, f"${n}") for n in singles]
        prints = "".join(f'print!("{n}\\x1f{{}}\\x1e", stringify!({value}));' for n, value in captures)
        macros.append(f"macro_rules! {name} {{ ({pattern}) => {{{{{prints}}}}}; }}")
        calls.append(f"{name}!{{{item}}};")
    with tempfile.TemporaryDirectory(prefix="parliament-activation-") as tmp:
        binary = str(Path(tmp) / "read")
        source = "\n".join(macros) + "\nfn main() {\n" + "\n".join(calls) + "\n}"
        subprocess.run(["rustc", "--edition=2024", "--crate-name=read_activation", "-o", binary, "-"],
                       cwd=ROOT, input=source, text=True, check=True)
        result = subprocess.check_output([binary], text=True)
    return dict(item.split("\x1f", 1) for item in result.split("\x1e") if item)


class Expression:
    """Precedence parser for the side-effect-free expression language of these four methods."""

    fields = {"change_set": "changeSet", "effective_height": "effective", "valid_from": "validFrom",
              "valid_until": "validUntil", "proposed_ms": "proposedMs", "approved_ms": "approvedMs",
              "notice": "notice", "ms": "ms", "approval_cushion_ms": "cushion", "attestations": "attestations",
              "validator": "validator", "committee": "committee", "status": "status",
              "predecessor": "predecessor", "successor": "successor", "network": "network", "root": "root"}
    variables = {"record": "r", "height": "height", "now_ms": "nowMs", "signed": "a", "member": "v",
                 "committee": "committee", "id": "id", "change_set": "id", "previous": "prev",
                 "start": "start", "end": "finish"}
    relations = {"==": "==", "!=": "!=", "<=": "≤", ">=": "≥", "<": "<", ">": ">"}
    precedence = {"||": 1, "&&": 2, **dict.fromkeys(relations, 3)}

    def __init__(self, source: str, receiver: str = ""):
        self.tokens = re.findall(r"\w+|::|&&|\|\||==|!=|<=|>=|[^\s]", source)
        self.variables = dict(self.variables)
        if receiver == "admission":
            self.variables.update(attestation="a", change_set="r.changeSet")
        self.receiver = receiver
        self.pos = 0

    def peek(self):
        return self.tokens[self.pos] if self.pos < len(self.tokens) else ""

    def take(self, expected=None):
        word = self.peek()
        if not word or (expected is not None and word != expected):
            raise ValueError(f"expected {expected}, found {word!r} in {self.tokens}")
        self.pos += 1
        return word

    def expression(self, precedence=0):
        lhs = self.atom()
        while (op := self.peek()) in self.precedence and self.precedence[op] >= precedence:
            self.take()
            rhs = self.expression(self.precedence[op] + 1)
            symbol = self.relations.get(op, op)
            lhs = f"(decide ({lhs} {symbol} {rhs}))" if op in ("<", ">", "<=", ">=") else f"({lhs} {symbol} {rhs})"
        return lhs

    def arguments(self):
        self.take("(")
        args = []
        if self.peek() != ")":
            args.append(self.expression())
            while self.peek() == ",":
                self.take()
                args.append(self.expression())
        self.take(")")
        return args

    def atom(self):
        word = self.take()
        if word in ("&", "*"):
            return self.atom()
        if word == "(":
            result = self.expression()
            self.take(")")
        elif word == "ChangeSetStatusV1":
            self.take("::")
            self.take("Scheduled")
            result = "Status.scheduled"
        elif word == "self" and self.receiver:
            result = self.receiver
        elif word == "committee_supports":
            args = self.arguments()
            if len(args) != 4:
                raise ValueError("committee_supports arity")
            result = "(committeeSupports verify " + " ".join(args) + ")"
        else:
            result = self.variables[word]
        while self.peek() == ".":
            self.take()
            field = self.take()
            if self.peek() == "(":
                args = self.arguments()
                arity = {"verify": 0, "is_ok": 0, "counts_for": 2, "notice_elapsed": 1,
                         "in_support_window": 1, "saturating_add": 1}
                if len(args) != arity[field]:
                    raise ValueError(f"unsupported arity for {field}")
                if field == "is_ok":
                    if result != "(verify a)":
                        raise ValueError("is_ok outside the signature verifier")
                else:
                    function = {"verify": "verify", "counts_for": "countsFor", "notice_elapsed": "noticeElapsed",
                                "in_support_window": "inWindow", "saturating_add": "u64SatAdd"}[field]
                    result = "(" + " ".join([function, result, *args]) + ")"
            elif field == "attestation" and result == "a":
                # The model's attestation contains the signed payload and a signature identity.
                continue
            else:
                result += "." + self.fields[field]
        return result

    def lower(self):
        result = self.expression()
        if self.peek():
            raise ValueError(f"unexpected trailing token {self.peek()!r}")
        return result


def guard(source, receiver=""):
    return Expression(source, receiver).lower()


def generate(items=None):
    items = read_items() if items is None else items
    fields = capture({k: (RULES[k][3], v) for k, v in items.items()})
    native_pattern, names, guards = native_checks()
    fields.update(capture({"common": (COMMON, fields["common"]), "native": (native_pattern, fields["native"])}))
    native_labels = "\n".join("  | " + name for name in names)
    native_body = " &&\n  ".join(guards)
    # The transition callback may reject or compute the successor's components.
    # Its result cannot bypass either identity check or replace the accumulated publications.
    engine = _source_code(fields["transition_engine"])
    if re.search(r"\b(?:added|published|selection_id|definition_id|Ok|unsafe|break)\b", engine):
        raise ValueError("transition callback can bypass the checked output binding")
    if any(not re.match(r"\s+Err\s*\(", engine[m.end():]) for m in re.finditer(r"\breturn\b", engine)):
        raise ValueError("transition callback can return outside its rejection channel")
    if re.sub(r"\s+", "", fields["call_ready"]) != "&record,id,height,now_ms,committee":
        raise ValueError("different readiness inputs in activate_due")
    convert = lambda field, mapping: mapping[fields[field]]
    iterator = {i: i for i in ("any", "all")}
    boolean = {i: i for i in ("false", "true")}
    option = {"is_some": "isSome", "is_none": "isNone"}
    equality = {"==": "==", "!=": "!="}
    outcome = {"Lapsed": "lapsed", "Activated": "activated"}
    wrong = " || ".join(["attestation." + fields["f_id"] + " != id"] + [
        "attestation." + fields["f_" + field] + " != change_set." + fields["c_" + field]
        for field in ("pred", "succ", "network", "root")])
    anchors = "\n".join(f"-- Rust: {path}::{declaration}" for path, _, declaration, _ in RULES.values())
    return f'''import ParliamentUpgrade.UpgradeHistory

/-! Generated from the production Rust items by `scripts/formal/parliament_activation_rust.py`.
The observation types give meanings to external World, encoding, crypto and native calls. -/
{anchors}

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Store Block Outcome Definitions Publications)

/-- Rust's unsigned saturating addition, in the natural-number representation of u64. -/
def u64SatAdd (x y : Nat) : Nat := if x + y > 2^64 - 1 then 2^64 - 1 else x + y

def countsFor (a : Attestation) (id height : Nat) : Bool :=
  {guard(fields["counts"], "a")}

def covers (a : Attestation) (id start finish : Nat) : Bool :=
  {guard(fields["covers"], "a")}

/-- The Rust Option is observed only by strict comparisons with natural heights.
An absent end admits no height, represented by an empty interval ending at zero. -/
def supportWindowEnd (r : Record) : Nat :=
  if validWindow r.changeSet.effective r.window then r.changeSet.effective + r.window else 0

def inWindow (r : Record) (height : Nat) : Bool :=
  decide (r.changeSet.effective ≤ height) && decide (height < supportWindowEnd r)

def hasLater (r : Record) (height : Nat) : Bool :=
  decide (u64SatAdd height 1 < supportWindowEnd r)

def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  {guard(fields["notice"], "r")}

def committeeSupports (verify : Attestation → Bool) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  committee.{convert("outer", iterator)} fun v => attestations.{convert("inner", iterator)} fun a =>
    {guard(fields["witness"])}

def ready (verify : Attestation → Bool) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  {guard(fields["ready"])}

def due (r : Record) (height : Nat) : Bool :=
  {guard(fields["due"])}

inductive Support | refusal | missing | supported
  deriving DecidableEq

/-- Named observations at their exact call sites in the release-specific filter. The SoraFS
flag represents the pair of returned results matching `(Ok(false), Ok(true))`.
`vaultDepositQuery` observes successful transition validation for this catalog, scheduled
change set, predecessor and applied successor. An error there lapses the change. -/
inductive NativeCheck where
{native_labels}
  deriving DecidableEq

def nativePass (n : NativeCheck → Bool) : Bool :=
  {native_body}

/-- The descriptors in publish order carry the exact outcomes of their Rust identity encoders.
Resolved includes the ordered transition computation, closure check and successor encoding. -/
structure Observations where
  predecessorEncodes : Bool
  descriptors : List (Option Nat × Nat)
  resolved : Option Nat
  capacity : Bool
  transitions : Bool
  migration : Bool
  sccpVerifiers : Bool
  /-- The first ordinary custody gap or conclusive selected AMX gap. -/
  stranded : Option Nat
  /-- With no conclusive gap, a local AMX refusal stops before release support.
  A refusal there or during installation_lapse also sets support_refusal.
  On a conclusive call, native .ballotCapacity
  is true for Ok(None) (including no installation) and false for Ok(Some(reason)). -/
  support : Support
  native : NativeCheck → Bool
  /-- The successor output check and all three fallible activated-branch World writes succeed. -/
  installs : Bool

/-- Check each encoded identity before inserting its descriptor in the fresh BTreeMap. -/
def collect (defs : Definitions) (previous : Option Nat) : List (Option Nat × Nat) → Option Publications
  | [] => some []
  | (encoded, descriptor) :: tail => do
    let id ← encoded
    if previous.any (fun prev => {guard(fields["order"])}) || (defs id).{convert("occupied", option)} then none
    else return (id, descriptor) :: (← collect defs (some id) tail)

structure Candidate where
  selection : Nat
  published : Publications

def apply (s : Store) (r : Record) (x : Observations) : Option Candidate := do
  if !x.predecessorEncodes || s.selection {convert("pred_op", equality)} r.changeSet.predecessor then none
  else
    let added ← collect s.definitions none x.descriptors
    let resolved ← x.resolved
    if resolved {convert("succ_op", equality)} r.changeSet.successor then none else return ⟨resolved, added⟩

def common (x : Observations) : Bool :=
  x.capacity && x.transitions && x.migration && x.sccpVerifiers && x.stranded.{convert("absence", option)}

/-- A missing definition or a local refusal stops this node before any row writes.
Only a supported selection reaches the native filter. -/
def filterRelease (x : Observations) (candidate : Option Candidate) : Option (Option Candidate) :=
  match candidate with
  | none => some none
  | some applied =>
    match x.support with
    | .refusal => none
    | .missing => none
    | .supported => some (if nativePass x.native then some applied else none)

/-- Pointwise view of inserting every published key/value into runtime_definitions. -/
def insertAll (defs : Definitions) : Publications → Definitions
  | [] => defs
  | (id, d) :: tail => insertAll (fun k => if k = id then some d else defs k) tail

/-- A skipped row emits no event. The loop writes the new row and event with this worklist
key and block height. The activated event also names the proposed successor. -/
structure RowResult where
  outcome : Outcome
  record : Record
  store : Store
  event : Option (Outcome × Nat × Nat × Option Nat)

def runDue (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult := do
  let canActivate := ready b.verify b.committee id b.height b.nowMs r
  if !canActivate && hasLater r b.height then
    if !x.predecessorEncodes then none
    else if s.selection == r.changeSet.predecessor then return ⟨.skipped, r, s, none⟩
    else return ⟨.lapsed, {{r with status := .lapsed b.height}}, s, some (.lapsed, id, b.height, none)⟩
  else
    let candidate := if canActivate then
      (apply s r x).filter (fun _ => common x) else none
    let accepted ← filterRelease x candidate
    match accepted with
    | none =>
      return ⟨.lapsed, {{r with status := .{convert("failed_status", outcome)} b.height}}, s,
        some (.{convert("failed_event", outcome)}, id, b.height, none)⟩
    | some applied =>
      if !x.installs then none else
        return ⟨.activated, {{r with status := .{convert("passed_status", outcome)} b.height}},
          ⟨applied.selection, insertAll s.definitions applied.published⟩,
          some (.{convert("passed_event", outcome)}, id, b.height, some r.changeSet.successor)⟩

def runRow (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult :=
  if !due r b.height then some ⟨.skipped, r, s, none⟩ else runDue b id r s x

/-- A retrieved row in the due worklist's lexicographic (effective height, change ID) order.
The callback result is relative to the store left by the previous row. -/
structure Work where
  id : Nat
  record : Record
  observations : Store → Observations

/-- Waiting is sticky for this pass, even if an intervening blocked row expires. -/
def blockedRow (b : Block) (id : Nat) (r : Record) (s : Store) : RowResult :=
  if hasLater r b.height then ⟨.skipped, r, s, none⟩
  else ⟨.lapsed, {{r with status := .lapsed b.height}}, s, some (.lapsed, id, b.height, none)⟩

def stepRow (b : Block) (waiting : Bool) (s : Store) (w : Work) : Option RowResult :=
  if waiting && due w.record b.height then some (blockedRow b w.id w.record s)
  else runRow b w.id w.record s (w.observations s)

def advance (b : Block) (waiting : Bool) (w : Work) (row : RowResult) : Bool :=
  waiting || (due w.record b.height && row.outcome == .skipped)

def runRowsFrom (b : Block) (waiting : Bool) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: ws => do
    let row ← stepRow b waiting s w
    runRowsFrom b (advance b waiting w row) row.store ws

def runRows (b : Block) (s : Store) := runRowsFrom b false s

/-- Final release support is recomputed after all rows. Output and retirement are the
two remaining fallible operations on this staged World. -/
structure FinalChecks where
  support : Support
  output : Bool
  retirement : Bool

def canCommit (x : FinalChecks) : Bool :=
  x.support == .supported && x.output && x.retirement

def runBlock (catalogOk : Bool) (b : Block) (s : Store) (ws : List Work)
    (finish : Store → FinalChecks) : Option Store := do
  if !catalogOk then none else
    let t ← runRows b s ws
    if canCommit (finish t) then some t else none

/-- `check_attestation` under its production caller. The attestation names no committee. -/
def admits (verify : Attestation → Bool) (committee : List Nat)
    (r : Record) (id : Nat) (a : Attestation) : Bool :=
  r.status == .scheduled && !{guard(wrong, "admission")} &&
    committee.contains a.validator && validWindow r.changeSet.effective r.window &&
    covers a id r.changeSet.effective (r.changeSet.effective + r.window) &&
    noRegression a r.attestations && verify a

/-- The result of slice::binary_search_by, with the production comparator on validator keys. -/
inductive Search | found (index : Nat) | vacant (index : Nat)

def recordAt (xs : List Attestation) (a : Attestation) : Search → List Attestation
  | .found i => xs.set i a
  | .vacant i => xs.insertIdx i a

structure Submission where
  records : Nat → Option Record
  event : Nat × Nat

/-- Submit against the exact signed ID, producing a row and event together. All failures
leave the transaction without a published attestation. -/
def submit (verify : Attestation → Bool) (s : State)
    (a : Attestation) (search : Search) : Option Submission := do
  let r ← s.records a.changeSet
  if r.status != .scheduled || !admits verify s.committee r a.changeSet a then none
  else return ⟨Iroha.Isi.Runtime.put s.records a.changeSet
    (some {{r with attestations := recordAt r.attestations a search}}), (a.changeSet, a.validator)⟩

/-- Only the outcome of submission is observable here. Rust looks up the scheduled
record before asking for the carrier's validated Ready slot. Either failure yields
no publication. The caller supplies the ordered keys from that slot on success. -/
def submitAt (verify : Attestation → Bool)
    (committeeAt : Nat → Option (List Nat)) (s : State) (a : Attestation)
    (search : Search) : Option Submission := do
  let members ← committeeAt s.height
  submit verify {{s with committee := members}} a search

end ParliamentUpgrade.ActivationRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="compare the current translation (default)")
    mode.add_argument("--write", action="store_true", help="write the generated Lean source")
    args = parser.parse_args()
    result = generate()
    if args.write:
        OUTPUT.write_text(result)
    elif OUTPUT.read_text() != result:
        parser.exit(1, "ActivationRustSource.lean differs from the production Rust translation\n")
    print("Checked the Rust activation translation.")


if __name__ == "__main__":
    main()
