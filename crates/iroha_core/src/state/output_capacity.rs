//! Constructor-owned agreed output policy and one retained terminal reservation.
//!
//! A terminal plan is not complete source/wire/host admission. Its unfinished
//! owner blocks publication until the actual producer consumes every reservation,
//! captures the full witness and joins exact durable finality. Publication then
//! retains and verifies the resulting journals and deterministic metadata tail.
//! TODO: compose remaining source/metadata/trace/resident admission under the
//! complete global carrier owner before enabling native runtime admission.

use super::{StateBlock, StateTransaction};
use crate::smartcontracts::isi::triggers::set::SetReadOnly;
use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_data_model::{
    block::{
        BlockHeader, SignedBlock,
        output_budget::{ExecutionOutputBudget, ExecutionOutputTerminalCeilings},
    },
    events::TriggeringEventType,
    isi::error::{InstructionExecutionError, InvalidParameterError},
    parameter::{BlockParameter, ExecutionOutputPolicyV1, Parameter},
    transaction::signed::TransactionEntrypoint,
    trigger::TriggerId,
};
use mv::storage::StorageReadOnly;

/// Validate the whole proposal now. Read its network root at the caller's
/// original comparison point so a short-circuited check charges no extra work.
fn checked_proposal_input_root(
    block: &SignedBlock,
) -> Result<impl FnOnce() -> Option<Hash> + '_, String> {
    block.validate_proposal_commitments()?;
    Ok(move || {
        if norito::core::decode_limits_active() || norito::core::encode_work_accounting_active() {
            return MerkleTree::root_from_typed_leaves(
                block.network_entrypoints().map(TransactionEntrypoint::hash),
            )
            .map(Hash::from);
        }
        // Proposal validation checked this root against the same immutable
        // external entrypoint slice that supplies every network input.
        block.header().merkle_root().map(Hash::from)
    })
}

fn registered_count(
    baseline: usize,
    c10: &impl StorageReadOnly<TriggerId, TriggeringEventType>,
    category: TriggeringEventType,
) -> usize {
    baseline.saturating_add(c10.iter().filter(|(_, kind)| **kind == category).count())
}

/// Immutable logical capacity observed after this constructor's start effects.
pub(super) struct FrozenExecutionOutputCapacity {
    policy: ExecutionOutputPolicyV1,
    time_invocations: u32,
    // Include every stored Pipeline action, including disabled/depleted ones.
    // New/replaced incarnations are deferred by the registration-height guard;
    // public metadata writes cannot forge that reserved lifecycle field.
    pipeline_candidates: u32,
    terminals: ExecutionOutputTerminalCeilings,
    lifecycle: bool,
    lifecycle_selection: Option<iroha_data_model::runtime::definition::SelectionId>,
}

/// Sole retained terminal plan for the authenticated input projection.
/// No public scalar constructor or second mutable budget is exposed.
pub(super) struct ReservedExecutionOutputPlan {
    proposal: HashOf<BlockHeader>,
    input_root: Option<Hash>,
    network_inputs: u32,
    maximum_rows: u32,
    budget: ExecutionOutputBudget,
}

/// Immutable actual invocation source, constructed only by the execution producer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OwnedExecutionSource {
    call: Hash,
    lane: Option<iroha_model_base::topology::LaneId>,
    dataspace: iroha_model_base::topology::DataSpaceId,
}

impl OwnedExecutionSource {
    pub(in crate::state) fn new(
        call: Hash,
        lane: Option<iroha_model_base::topology::LaneId>,
        dataspace: iroha_model_base::topology::DataSpaceId,
    ) -> Self {
        Self {
            call,
            lane,
            dataspace,
        }
    }
    pub(super) fn call(&self) -> Hash {
        self.call
    }
    pub(super) fn lane(&self) -> Option<iroha_model_base::topology::LaneId> {
        self.lane
    }
    pub(super) fn dataspace(&self) -> iroha_model_base::topology::DataSpaceId {
        self.dataspace
    }
}

/// Complete source list from actual Network/Pipeline/Time execution, including
/// rejected and zero-transcript invocations. A transcript archive cannot build it.
pub(super) struct OwnedExecutionSources {
    proposal: HashOf<BlockHeader>,
    source_context: iroha_data_model::fastpq::FastpqSourceStatementContextV1,
    entries: Vec<OwnedExecutionSource>,
    network_routes: Vec<crate::queue::RoutingDecision>,
    // The actual authenticated callback root, captured before its execution.
    internal_dataspace: Option<iroha_model_base::topology::DataSpaceId>,
}

impl OwnedExecutionSources {
    pub(super) fn proposal(&self) -> HashOf<BlockHeader> {
        self.proposal
    }
    pub(super) fn source_context(
        &self,
    ) -> iroha_data_model::fastpq::FastpqSourceStatementContextV1 {
        self.source_context
    }
    pub(super) fn entries(&self) -> &[OwnedExecutionSource] {
        &self.entries
    }
    pub(super) fn network_routes(&self) -> &[crate::queue::RoutingDecision] {
        &self.network_routes
    }
    pub(super) fn internal_dataspace(&self) -> Option<iroha_model_base::topology::DataSpaceId> {
        self.internal_dataspace
    }
    pub(super) fn carrier_network_routes(&self) -> &[crate::queue::RoutingDecision] {
        &self.network_routes
    }
}

/// Publication remains blocked throughout ownership transfer, including unwind.
/// Completed rows still require the common source/witness/wire sealing owner.
pub(super) enum ExecutionOutputPlanState {
    Reserved(ReservedExecutionOutputPlan),
    Running,
    Retained(producer::RetainedExecutionOutputs),
    /// Source-only fixture custody cannot authorize witness capture or publication.
    #[cfg(test)]
    Inspecting,
    Sealing,
    Sealed(producer::SealedExecutionOutputs),
    Authorized(producer::AuthorizedExecutionOutputs),
    Finalizing,
    Finalized(producer::FinalizedExecutionOutputs),
    Poisoned,
}

#[path = "output_attempt.rs"]
mod attempt;
#[path = "output_producer.rs"]
mod producer;
pub use attempt::ExecutionOutputAttemptError;
pub(crate) use producer::VerifiedExecutionOutput;
pub use producer::{ExecutionOutputSealError, ExecutionOutputSealMetadata};
pub use producer::{
    SorafsRepairRehearsalReport, SorafsRepairWorldChange, TairaActivationRehearsalReport,
    TairaKeyedStateCaptureReport, TairaKeyedStateCellDigest, TairaKeyedStatePoolReport,
    TairaKeyedStateRehearsalReport, TairaKeyedStateStepReport,
};

impl StateBlock<'_> {
    /// Capture once; an invalid restored policy is retained as an explicit refusal.
    pub(super) fn capture_execution_output_capacity(&mut self) {
        // Constructor capture is write-once, including an invalid restored value.
        // Later State mutation cannot replace either its capacity or its refusal.
        if self.frozen_execution_output_capacity.is_some() {
            return;
        }
        self.frozen_execution_output_capacity = Some((|| {
            let parameters = self.world.parameters.get().block();
            let (_, policy) = self.fastpq_source_policy_at_block_start();
            policy.validate()?;
            let time_invocations = parameters.max_time_trigger_invocations().get();
            policy.validate_time_invocations(time_invocations)?;
            let pipeline_candidates = u32::try_from(registered_count(
                self.world.triggers.pipeline_triggers().len(),
                &self.world.c10_trigger_candidates,
                TriggeringEventType::Pipeline,
            ))
            .map_err(|_| "Pipeline registry count exceeds u32")?;
            let time_registered = u32::try_from(registered_count(
                self.world.triggers.time_triggers().len(),
                &self.world.c10_trigger_candidates,
                TriggeringEventType::Time,
            ))
            .map_err(|_| "Time registry count exceeds u32")?;
            if pipeline_candidates > policy.max_pipeline_triggers
                || time_registered > policy.max_time_triggers
            {
                return Err("trigger registry exceeds agreed execution capacity".into());
            }
            let lifecycle =
                crate::runtime::trigger_lifecycle_enabled(self.world.runtime_selection.get())
                    .map_err(|error| error.to_string())?;
            Ok(FrozenExecutionOutputCapacity {
                policy,
                time_invocations,
                pipeline_candidates,
                terminals: ExecutionOutputTerminalCeilings::derive_for_profiles(
                    lifecycle,
                    crate::smartcontracts::ivm::profile::resolve_selected(
                        &self.world,
                        ivm::IvmProfileId::C10_ABI_V1,
                    )
                    .is_some(),
                )?,
                lifecycle,
                lifecycle_selection: if lifecycle {
                    Some(
                        self.world
                            .runtime_selection
                            .get()
                            .id()
                            .map_err(|error| error.to_string())?,
                    )
                } else {
                    None
                },
            })
        })());
    }

    fn frozen_output_capacity(&self) -> Result<&FrozenExecutionOutputCapacity, String> {
        self.frozen_execution_output_capacity
            .as_ref()
            .ok_or_else(|| "execution requires captured carrier output capacity".to_owned())?
            .as_ref()
            .map_err(Clone::clone)
    }

    /// Semantics frozen from the committed selection at the beginning of this block.
    pub(super) fn lifecycle_output_enabled(&self) -> Result<bool, String> {
        Ok(self.frozen_output_capacity()?.lifecycle)
    }

    /// Exact committed selection frozen before roots execute; absent for predecessor output.
    pub(super) fn lifecycle_execution_selection(
        &self,
    ) -> Result<Option<iroha_data_model::runtime::definition::SelectionId>, String> {
        Ok(self.frozen_output_capacity()?.lifecycle_selection)
    }

    /// Frozen row ceiling for transaction-owned callback capture.
    pub(super) fn callback_output_byte_limit(&self) -> u64 {
        let (_, output) = self.fastpq_source_policy_at_block_start();
        output.max_output_bytes
    }

    /// Frozen Pipeline candidate count per source event, captured before execution.
    pub(super) fn pipeline_trigger_candidate_limit(&self) -> Result<u32, String> {
        Ok(self.frozen_output_capacity()?.pipeline_candidates)
    }

    /// Return the independent applying Time count, never a late WSV value.
    pub(super) fn time_trigger_invocation_limit(&self) -> Result<usize, String> {
        usize::try_from(self.frozen_output_capacity()?.time_invocations)
            .map_err(|_| "Time invocation limit exceeds the host index width".to_owned())
    }

    /// Reserve all terminal rows from this actual ordinary source before execution.
    /// # Errors
    /// Rejects foreign/mixed proposals, repeated ownership or infeasible capacity.
    pub(crate) fn reserve_ordinary_execution_outputs(
        &mut self,
        block: &SignedBlock,
    ) -> Result<(), String> {
        if block.header() != self._curr_block {
            return Err("ordinary output plan differs from its applying source".into());
        }
        let checked_root = checked_proposal_input_root(block)?;
        let count = u32::try_from(block.network_entrypoint_count())
            .map_err(|_| "Network input count exceeds u32")?;
        self.reserve_execution_outputs(count, checked_root())
    }

    #[cfg(test)]
    pub(super) fn reserved_output_input_count_for_test(&self) -> Option<u32> {
        match self.execution_output_plan.as_ref()? {
            ExecutionOutputPlanState::Reserved(plan) => Some(plan.network_inputs),
            _ => None,
        }
    }

    fn reserve_execution_outputs(
        &mut self,
        count: u32,
        input_root: Option<Hash>,
    ) -> Result<(), String> {
        if self.execution_output_plan.is_some() {
            return Err("carrier output reservations already have an owner".into());
        }
        let (source_profile, source_output) = self.fastpq_source_policy_at_block_start();
        if count > source_profile.maximum_network_inputs(source_output)? {
            return Err("selected carrier exceeds frozen FASTPQ source capacity".into());
        }
        let frozen = self.frozen_output_capacity()?;
        if frozen.policy != source_output {
            return Err(
                "execution output and FASTPQ source policies have different frozen owners".into(),
            );
        }
        let limits = frozen.policy.limits();
        let phases = frozen
            .terminals
            .envelope(frozen.pipeline_candidates, frozen.time_invocations)
            .reservations(count, &limits)?;
        let maximum_rows = phases.iter().try_fold(0_u32, |total, phase| {
            total
                .checked_add(phase.count)
                .ok_or("reserved row count overflows u32")
        })?;
        let budget = ExecutionOutputBudget::new(limits, phases)?;
        self.execution_output_plan = Some(ExecutionOutputPlanState::Reserved(
            ReservedExecutionOutputPlan {
                proposal: self._curr_block.hash(),
                input_root,
                network_inputs: count,
                maximum_rows,
                budget,
            },
        ));
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        message.into(),
    ))
}

impl StateTransaction<'_, '_> {
    /// Validate the projected agreed parameter before publishing any configuration event.
    /// # Errors
    /// Rejects post-genesis capacity replacement, malformed profiles and above-cap Time counts.
    pub(crate) fn validate_execution_output_parameter(
        &mut self,
        parameter: &Parameter,
    ) -> Result<(), InstructionExecutionError> {
        let current = self.world.parameters.get().block();
        match parameter {
            Parameter::Block(BlockParameter::FastpqSource(next)) => {
                if self.block_height() != 1 {
                    return Err(invalid("FASTPQ source capacity is immutable after genesis"));
                }
                next.validate(current.execution_output()).map_err(invalid)?;
                super::fastpq_governance_source::validate_retained(
                    *next,
                    self.world.governance_locks.iter(),
                    None,
                    None,
                )
                .map_err(invalid)?;
            }
            Parameter::Block(BlockParameter::ExecutionOutput(next)) => {
                if self.block_height() != 1 {
                    return Err(invalid(
                        "execution output capacity is immutable after genesis",
                    ));
                }
                next.validate().map_err(invalid)?;
                current.fastpq_source().validate(*next).map_err(invalid)?;
                next.validate_time_invocations(current.max_time_trigger_invocations().get())
                    .map_err(invalid)?;
                if u32::try_from(registered_count(
                    self.world.triggers.pipeline_triggers().len(),
                    &self.world.c10_trigger_candidates,
                    TriggeringEventType::Pipeline,
                ))
                .map_err(|_| invalid("Pipeline registry exceeds protocol index width"))?
                    > next.max_pipeline_triggers
                    || u32::try_from(registered_count(
                        self.world.triggers.time_triggers().len(),
                        &self.world.c10_trigger_candidates,
                        TriggeringEventType::Time,
                    ))
                    .map_err(|_| invalid("Time registry exceeds protocol index width"))?
                        > next.max_time_triggers
                {
                    return Err(invalid(
                        "execution output capacity would omit existing trigger registrations",
                    ));
                }
            }
            Parameter::Block(BlockParameter::MaxTimeTriggerInvocations(next)) => {
                current.execution_output().validate().map_err(invalid)?;
                current
                    .execution_output()
                    .validate_time_invocations(next.get())
                    .map_err(invalid)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Bound total stored Pipeline/Time actions before program validation or loading.
    /// Disabled/depleted registrations still occupy capacity; duplicate handling stays with Register.
    /// # Errors
    /// Rejects an invalid committed policy or a registry already at its agreed cap.
    pub(crate) fn validate_execution_output_registration(
        &self,
        id: &TriggerId,
        kind: TriggeringEventType,
    ) -> Result<(), InstructionExecutionError> {
        let policy = self.world.parameters.get().block().execution_output();
        policy.validate().map_err(invalid)?;
        if self.world.triggers.ids().get(id).is_some() || self.world.c10_triggers.get(id).is_some()
        {
            return Ok(());
        }
        let full = match kind {
            TriggeringEventType::Pipeline => {
                u32::try_from(registered_count(
                    self.world.triggers.pipeline_triggers().len(),
                    &self.world.c10_trigger_candidates,
                    TriggeringEventType::Pipeline,
                ))
                .map_err(|_| invalid("Pipeline registry exceeds protocol index width"))?
                    >= policy.max_pipeline_triggers
            }
            TriggeringEventType::Time => {
                u32::try_from(registered_count(
                    self.world.triggers.time_triggers().len(),
                    &self.world.c10_trigger_candidates,
                    TriggeringEventType::Time,
                ))
                .map_err(|_| invalid("Time registry exceeds protocol index width"))?
                    >= policy.max_time_triggers
            }
            _ => false,
        };
        if full {
            return Err(invalid(
                "trigger registration exceeds agreed execution capacity",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "output_capacity_tests.rs"]
mod tests;

impl StateTransaction<'_, '_> {
    /// Bind once from the actual producer before body, rejection fee or callback execution.
    /// Fixed scalar custody cannot authorize execution or allocate a replacement graph.
    pub(in crate::state) fn bind_original_fastpq_invocation_source(
        &mut self,
        source: OwnedExecutionSource,
    ) -> Result<(), String> {
        if self.original_fastpq_invocation_source.is_some()
            || self.tx_call_hash != Some(source.call())
            || self.current_lane_id != source.lane()
            || self.current_dataspace_id != Some(source.dataspace())
            || self.world.current_dataspace_id != Some(source.dataspace())
        {
            return Err("FASTPQ invocation source differs from its original producer".into());
        }
        self.original_fastpq_invocation_source = Some(source);
        Ok(())
    }

    /// Require the same original producer record at its completed transaction boundary.
    pub(in crate::state) fn require_original_fastpq_invocation_source(
        &self,
        source: OwnedExecutionSource,
    ) -> Result<(), String> {
        if self.original_fastpq_invocation_source != Some(source)
            || self.tx_call_hash != Some(source.call())
            || self.current_lane_id != source.lane()
            || self.current_dataspace_id != Some(source.dataspace())
            || self.world.current_dataspace_id != Some(source.dataspace())
        {
            return Err("FASTPQ invocation lost its original producer source".into());
        }
        Ok(())
    }

    /// Shared quantity/transcript capture retains the invocation namespace while fee
    /// effects independently retain their actual global/restricted balance scope.
    pub(in crate::state) fn capture_original_fastpq_transcript_source(
        &self,
        batch_hash: Hash,
    ) -> Result<
        crate::fastpq::FastpqCapturedTranscriptSource,
        crate::fastpq::FastpqSourceCaptureError,
    > {
        use crate::fastpq::FastpqSourceCaptureError;
        let (lane, dataspace) = match self.original_fastpq_invocation_source {
            Some(original) => {
                if self.tx_call_hash != Some(original.call()) {
                    return Err(FastpqSourceCaptureError::ExecutionIdentityMismatch);
                }
                if self.current_lane_id != original.lane() {
                    return Err(FastpqSourceCaptureError::ConflictingSource {
                        entry_hash: batch_hash,
                    });
                }
                // SPEC: §13.4 HC121 — fee storage cannot replace invocation provenance.
                #[cfg(all(test, sumeragi_core_mutation = "HC121"))]
                let dataspace = self.current_dataspace_id;
                #[cfg(not(all(test, sumeragi_core_mutation = "HC121")))]
                let dataspace = Some(original.dataspace());
                (original.lane(), dataspace)
            }
            // Typed native-purpose execution retains its existing purpose/quota
            // custody and namespace. Capture cannot grant ordinary invocation
            // authority or construct a complete producer/output owner; actual
            // Network/Pipeline/Time paths bind their original above first.
            None => (self.current_lane_id, self.current_dataspace_id),
        };
        self.fastpq_source_context.capture_transcript(
            self.tx_call_hash,
            batch_hash,
            lane,
            dataspace,
            *self.committed_fragments,
        )
    }
}
