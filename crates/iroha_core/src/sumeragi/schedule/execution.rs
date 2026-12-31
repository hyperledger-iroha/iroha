//! Original-prestate capture and atomic native epoch application inside the output seal.

use super::{ChainParamsRecord, NativeExecutionInputs, ScheduleError};
use crate::{
    execution_attempt::ExecutionAttemptError,
    state::{
        BlockHashRead, GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, StateBlock, StateReadOnly,
        WorldReadOnly,
    },
    sumeragi::{
        epoch_beacon,
        epoch_election::{self, FrozenEpochBoundary},
    },
};
use iroha_allocation::RetainedPayload;
use iroha_data_model::{
    block::SignedBlock,
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, GlobalThresholdBeaconPulseContextV1},
    runtime::adoption::certificate::VerifiedAdoption,
};
use mv::storage::StorageReadOnly;
use std::fmt;

/// A sealed original capture stays alive through every local post-execution refusal.
pub enum CapturedExecution {
    Boundary(FrozenEpochBoundary),
    Ordinary(RetainedPayload<NativeExecutionInputs>),
    /// Ordinary native capture lent from its original pre-World bank.
    Retained(super::continuation::ContinuationLease),
}
impl CapturedExecution {
    fn inputs(&self) -> &NativeExecutionInputs {
        match self {
            Self::Boundary(boundary) => boundary.execution_inputs(),
            Self::Ordinary(inputs) => inputs.get(),
            Self::Retained(lease) => lease.get(),
        }
    }
    #[allow(
        unsafe_code,
        reason = "moves the unchanged retained canonical graph and assigns only fixed-size fields"
    )]
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the pulse is transferred into the retained native execution inputs"
    )]
    fn finish(
        self,
        params: ChainParamsRecord,
        pulse: Option<FinalizedGlobalThresholdBeaconPulseV1>,
    ) -> CompletedExecution {
        match self {
            Self::Boundary(boundary) => {
                CompletedExecution::Standalone(boundary.into_execution_inputs(params, pulse))
            }
            Self::Retained(lease) => CompletedExecution::Retained(lease.complete(params, pulse)),
            Self::Ordinary(inputs) => {
                // SAFETY: every original nested allocation moves unchanged. Only fixed-size
                // post-state lag-two parameters and verified pulse fields are assigned.
                CompletedExecution::Standalone(unsafe {
                    inputs.map_payload(|mut inputs| {
                        if inputs.schedule.height == 1 {
                            set_params(&mut inputs.schedule.next, params);
                        }
                        set_params(&mut inputs.schedule.after_next, params);
                        inputs.beacon = pulse;
                        inputs
                    })
                })
            }
        }
    }
}
pub(super) fn set_params(slot: &mut super::ScheduledSlot, next: ChainParamsRecord) {
    match slot {
        super::ScheduledSlot::Ready(config) => config.params = next,
        super::ScheduledSlot::PendingBoundary { params, .. } => *params = next,
    }
}

/// Completed original inputs keep their rollback lease through every output-seal finalizer.
pub enum CompletedExecution {
    /// Standalone/genesis and boundary paths retain their existing original graph owner.
    Standalone(RetainedPayload<NativeExecutionInputs>),
    /// Native ordinary execution returns this same graph if its World is abandoned.
    Retained(super::continuation::ContinuationLease),
}
impl CompletedExecution {
    pub(crate) fn get(&self) -> &NativeExecutionInputs {
        match self {
            Self::Standalone(value) => value.get(),
            Self::Retained(value) => value.get(),
        }
    }
    /// Preserve the original allocation graph and its rollback lease through result creation.
    ///
    /// # Safety
    /// The mapping must retain every schedule/beacon allocation and add only fixed-size fields.
    #[allow(
        unsafe_code,
        reason = "the caller maps the original fields without allocating"
    )]
    pub(crate) unsafe fn map_result(
        self,
        map: impl FnOnce(
            NativeExecutionInputs,
        ) -> iroha_data_model::sumeragi_finality::CertifiedResultV1,
    ) -> CompletedResult {
        match self {
            // SAFETY: both branches preserve the caller's original allocation ledger.
            Self::Standalone(value) => {
                CompletedResult::Standalone(unsafe { value.map_payload(map) })
            }
            Self::Retained(value) => CompletedResult::Retained(unsafe { value.map_result(map) }),
        }
    }
}
impl std::ops::Deref for CompletedExecution {
    type Target = RetainedPayload<NativeExecutionInputs>;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Standalone(value) => value,
            Self::Retained(value) => value.retained(),
        }
    }
}

/// A completed result retains the exact ordinary schedule lease until publication or rollback.
pub(crate) enum CompletedResult {
    Standalone(RetainedPayload<iroha_data_model::sumeragi_finality::CertifiedResultV1>),
    Retained(super::continuation::ContinuationResultLease),
}
impl std::ops::Deref for CompletedResult {
    type Target = RetainedPayload<iroha_data_model::sumeragi_finality::CertifiedResultV1>;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Standalone(value) => value,
            Self::Retained(value) => value.retained(),
        }
    }
}

/// One native block's sealed schedule lifecycle. The original owner is never recreated on retry.
#[derive(Default)]
#[expect(
    clippy::large_enum_variant,
    reason = "Variants retain their original paid owners across suspension and retry without new unbudgeted allocations."
)]
pub enum ScheduleStep {
    /// This overlay has no native consensus execution request.
    #[default]
    Off,
    /// Captured from the exact pristine original State before block-start or transaction effects.
    Requested {
        /// Original complete context, guards and same-pool nested allocations.
        captured: CapturedExecution,
        /// Original root scope authenticated before transaction effects, retained on retry.
        root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
        /// Fixed-width transported proof authenticated against that same original cut.
        pulse: epoch_beacon::VerifiedEpochPulse,
    },
    /// Schedule finalized; its original lease still spans subsequent output-seal checks.
    Done(CompletedExecution),
}
impl fmt::Debug for ScheduleStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("Off"),
            Self::Requested { captured, .. } => f
                .debug_tuple("Requested")
                .field(&captured.inputs().schedule.height)
                .finish(),
            Self::Done(inputs) => f
                .debug_tuple("Done")
                .field(&inputs.get().schedule.height)
                .finish(),
        }
    }
}
impl ScheduleStep {
    /// Borrow the scope authenticated for this exact uncompleted native execution.
    /// An absent or completed request cannot grant block-start lifecycle authority.
    pub(crate) fn original_root_scope(
        &self,
    ) -> Option<iroha_data_model::block::consensus::SumeragiRootScope> {
        match self {
            Self::Requested { root_scope, .. } => Some(*root_scope),
            Self::Off | Self::Done(_) => None,
        }
    }
    /// Fixed authenticated pulse from this original global execution, before finalization.
    /// Consensus verifies it at the pre-boundary carrying height; the committee
    /// boundary itself is one block later. Lanes and absent/completed captures
    /// cannot grant a panel draw, and ordinary heights carry no verified pulse.
    pub(crate) fn original_native_pulse(&self) -> Option<FinalizedGlobalThresholdBeaconPulseV1> {
        match self {
            Self::Requested {
                captured,
                root_scope: iroha_data_model::block::consensus::SumeragiRootScope::Global,
                pulse,
            } => {
                if cfg!(all(test, sumeragi_core_mutation = "HC303"))
                    && !matches!(captured, CapturedExecution::Boundary(_))
                {
                    return None;
                }
                pulse.pulse()
            }
            _ => None,
        }
    }
    /// Borrow the original signed genesis authority before any transaction effects.
    /// The completed or absent lifecycle cannot grant initialization authority.
    pub(crate) fn original_genesis_context(
        &self,
    ) -> Option<&iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1> {
        match self {
            Self::Requested {
                captured,
                root_scope: iroha_data_model::block::consensus::SumeragiRootScope::Global,
                ..
            } if captured.inputs().schedule.height == 1 => {
                Some(&captured.inputs().schedule.current)
            }
            _ => None,
        }
    }
    pub(crate) fn frozen_boundary(&self) -> Option<&FrozenEpochBoundary> {
        match self {
            Self::Requested {
                captured: CapturedExecution::Boundary(boundary),
                ..
            } => Some(boundary),
            _ => None,
        }
    }
}

/// Authenticate a successor's original native context at one committed State cut.
/// Reused before event attribution and by the pristine writer before schedule effects.
pub fn authenticate_successor_context(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    require_successor_cut(state, header)?;
    let height = header.height().get();
    if state
        .kura()
        .verified_adoption()
        .is_some_and(|approval| approval.record().height == height - 1)
    {
        let instance = crate::sumeragi::certified_chain::authenticated_instance(state)
            .map_err(|error| error.map_rejection(ScheduleError::from))?;
        return compare_approved_successor_context(state, header, expected, instance);
    }
    if state.kura().checkpoint_prefix_height() == Some(height - 1) {
        let portable = crate::sumeragi::certified_chain::portable_checkpoint_for_state(state)
            .map_err(|error| error.map_rejection(ScheduleError::from))?
            .ok_or_else(|| {
                ScheduleError::Epoch("original portable predecessor disappeared".into())
            })?;
        return compare_portable_successor_context(state, header, expected, &portable);
    }
    #[cfg(feature = "taira-cut")]
    if crate::sumeragi::certified_chain::taira_cut_tip(state)
        .map_err(ScheduleError::from)?
        .is_some()
    {
        let instance = crate::sumeragi::certified_chain::authenticated_instance(state)
            .map_err(|error| error.map_rejection(ScheduleError::from))?;
        return compare_cut_successor_context(state, header, expected, instance);
    }
    // Canonical committed reads exclude differences in local QC signer subsets.
    let parent = crate::sumeragi::certified_chain::committed_block(state, height - 1)
        .map_err(|error| error.map_rejection(ScheduleError::from))?;
    // The executed parent above supplies original current R. Root identity needs
    // only this cut's independently authenticated durable signed genesis, never
    // its unsigned result-only preimage or another full historical reverse walk.
    #[cfg(all(test, sumeragi_core_mutation = "HC139"))]
    let instance = {
        let genesis = crate::sumeragi::certified_chain::committed_block(state, 1)
            .map_err(|error| error.map_rejection(ScheduleError::from))?;
        crate::sumeragi::node::root_instance(genesis.block(), &state.chain_id().to_string())
            .map_err(|error| error.map_rejection(ScheduleError::Epoch))?
    };
    #[cfg(not(all(test, sumeragi_core_mutation = "HC139")))]
    let instance = crate::sumeragi::certified_chain::authenticated_instance(state)
        .map_err(|error| error.map_rejection(ScheduleError::from))?;
    compare_successor_context(state, header, expected, &parent, instance)
}

/// The common current-State predecessor check, before any history preparation.
pub fn require_successor_cut(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    let height = header.height().get();
    if height <= 1
        || u64::try_from(state.block_hashes().hash_count())
            .ok()
            .and_then(|cut| cut.checked_add(1))
            != Some(height)
        || header.prev_block_hash()
            != state
                .block_hashes()
                .hash_count()
                .checked_sub(1)
                .and_then(|index| state.block_hashes().hash_at(index))
                .copied()
    {
        return Err(ScheduleError::Epoch(
            "native successor differs from its original committed header/parent cut".into(),
        )
        .into());
    }
    Ok(())
}

/// Compare authenticated original history with the current schedule and transported context.
pub fn compare_successor_context(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
    parent: &crate::sumeragi::certified_chain::CommittedBlock,
    instance: iroha_sumeragi::types::Hash32,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    compare_successor_context_values(
        state,
        header,
        expected,
        parent.core_hash(),
        parent.result(),
        instance,
    )
}

/// Compare only a separately verified portable parent, never a caller-authored parent DTO.
pub(crate) fn compare_portable_successor_context(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
    portable: &iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    let parent = portable.checkpoint();
    let tip = state.native_execution_tip().ok_or_else(|| {
        ScheduleError::Epoch("portable parent lacks native execution identity".into())
    })?;
    if parent.header().height().get().checked_add(1) != Some(header.height().get())
        || header.prev_block_hash() != Some(parent.header().hash())
        || tip.height() != parent.header().height().get()
        || tip.iroha_hash() != parent.header().hash()
        || tip.core_hash() != parent.core_hash()
        || tip.result() != parent.result()
        || tip.root_scope() != parent.root_scope()
    {
        return Err(ScheduleError::Epoch(
            "portable successor differs from the exact original predecessor".into(),
        )
        .into());
    }
    compare_successor_context_values(
        state,
        header,
        expected,
        parent.core_hash(),
        parent.result(),
        portable.successor_header().instance,
    )
}

/// Check the original H schedule against the entire certified window. Only the cold
/// imported State supplies H's own parameters. The certificate supplies its election
/// and the two subsequent slots. Callers independently recheck both journal endpoints.
pub(crate) fn approved_parent_schedule<'a>(
    state: &'a (impl StateReadOnly + ?Sized),
    approval: &VerifiedAdoption,
) -> Result<&'a super::ScheduledConfig, ScheduleError> {
    let height = approval.record().height;
    let mismatch =
        || ScheduleError::Epoch("original State differs from the approved checkpoint".into());
    let tip = state.native_execution_tip().ok_or_else(mismatch)?;
    let outcome = &approval.certified_result().commitment().schedule;
    let schedule = state.world().consensus_schedule();
    let current = schedule.ready(height)?;
    if !state
        .kura()
        .verified_adoption()
        .is_some_and(|original| std::ptr::eq(original, approval))
        || tip.height() != height
        || usize::try_from(height).ok() != Some(state.height())
        || tip.iroha_hash() != approval.checkpoint_header().hash()
        || tip.core_hash() != approval.core_hash()
        || tip.result() != approval.result()
        || tip.root_scope() != approval.facts().root_scope
        || schedule.tip() != Some(height)
        || outcome.height != height
        || current.epoch != outcome.current
        || height.checked_add(1).and_then(|h| schedule.get(h)) != Some(&outcome.next)
        || height.checked_add(2).and_then(|h| schedule.get(h)) != Some(&outcome.after_next)
        || !crate::runtime::keyed_state::selected(state.world().runtime_selection())
        || state
            .world()
            .runtime_selection()
            .id()
            .map_err(|_| mismatch())?
            != approval.record().selection
    {
        return Err(mismatch());
    }
    Ok(current)
}

/// Compare H+1 with the approved H decision, using only the instance authenticated
/// against this State's original journal. There is no current-format receipt at H.
pub(crate) fn compare_approved_successor_context(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
    instance: iroha_sumeragi::types::Hash32,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    let approval = state
        .kura()
        .verified_adoption()
        .filter(|approval| {
            approval.record().height.checked_add(1) == Some(header.height().get())
                && header.prev_block_hash() == Some(approval.checkpoint_header().hash())
                && approval.instance() == instance
        })
        .ok_or_else(|| {
            ScheduleError::Epoch("successor differs from the approved checkpoint".into())
        })?;
    approved_parent_schedule(state, approval)?;
    compare_successor_context_values(
        state,
        header,
        expected,
        approval.core_hash(),
        approval.result(),
        instance,
    )
}

/// Compare the context of A+1 with the audited decision of A, whose body is archived.
///
/// Only the one-time run at the cut has such a parent. The decision comes from the archive of
/// this State's own Kura, never from the caller.
#[cfg(feature = "taira-cut")]
pub(crate) fn compare_cut_successor_context(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
    instance: iroha_sumeragi::types::Hash32,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    let parent = crate::sumeragi::certified_chain::taira_cut_tip(state)
        .map_err(ScheduleError::from)?
        .filter(|parent| {
            parent.height().checked_add(1) == Some(header.height().get())
                && header.prev_block_hash() == Some(parent.block_hash())
                && parent.core_header().instance == instance
        })
        .ok_or_else(|| {
            ScheduleError::Epoch(
                "the first current block differs from its archived predecessor".into(),
            )
        })?;
    compare_successor_context_values(
        state,
        header,
        expected,
        iroha_sumeragi::types::Hash32(parent.core_hash()),
        iroha_sumeragi::types::Hash32(parent.result()),
        instance,
    )
}

fn compare_successor_context_values(
    state: &(impl StateReadOnly + ?Sized),
    header: &iroha_data_model::block::BlockHeader,
    expected: &GlobalThresholdBeaconPulseContextV1,
    parent_hash: iroha_sumeragi::types::Hash32,
    parent_result: iroha_sumeragi::types::Hash32,
    instance: iroha_sumeragi::types::Hash32,
) -> Result<(), ExecutionAttemptError<ScheduleError>> {
    let height = header.height().get();
    let current = &state.world().consensus_schedule().ready(height)?.epoch;
    expected
        .validate()
        .map_err(|error| ScheduleError::Epoch(error.into()))?;
    if expected.instance != instance.0
        || expected.parent_consensus_hash != parent_hash.0
        || expected.parent_result != parent_result.0
        || expected.epoch != current.authorization.epoch
        || expected.epoch_context_id != current.context_id().map_err(ScheduleError::Epoch)?
    {
        return Err(ScheduleError::Epoch(
            "native control differs from the pristine committed instance/parent/result/epoch"
                .into(),
        )
        .into());
    }
    Ok(())
}

impl StateBlock<'_> {
    /// Capture the exact authenticated source in the pristine constructor callback, after
    /// source-generation/header validation and before any schedule or execution effect.
    /// Missing mandatory transported beacon work is refused; local aggregation is irrelevant.
    /// A native attempt supplies its retained history; standalone callers pass `None` and
    /// use the same authentication kernel through the ordinary read.
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the supplied pulse is transferred into the original native schedule result"
    )]
    pub(crate) fn request_sumeragi_schedule_with_preparation(
        &mut self,
        genesis_height: u64,
        source: &SignedBlock,
        supplied_pulse: Option<FinalizedGlobalThresholdBeaconPulseV1>,
        expected_context: Option<GlobalThresholdBeaconPulseContextV1>,
        successor: Option<&crate::sumeragi::certified_chain::SuccessorContextPreparation>,
    ) -> Result<(), ExecutionAttemptError<ScheduleError>> {
        if !matches!(self.sumeragi_schedule, ScheduleStep::Off) {
            return Err(
                ScheduleError::Epoch("native schedule capture already exists".into()).into(),
            );
        }
        let height = self._curr_block.height().get();
        if genesis_height != 1
            || source.header() != self._curr_block
            || u64::try_from(self.block_hashes().hash_count())
                .ok()
                .and_then(|cut| cut.checked_add(1))
                != Some(height)
            || source.header().prev_block_hash()
                != self
                    .block_hashes()
                    .hash_count()
                    .checked_sub(1)
                    .and_then(|index| self.block_hashes().hash_at(index))
                    .copied()
        {
            return Err(ScheduleError::Epoch(
                "native schedule request differs from its pristine original header/parent cut"
                    .into(),
            )
            .into());
        }
        if height == genesis_height {
            if expected_context.is_some() || supplied_pulse.is_some() {
                return Err(ScheduleError::Epoch(
                    "signed genesis cannot carry native successor control".into(),
                )
                .into());
            }
        } else {
            let expected = expected_context.as_ref().ok_or_else(|| {
                ScheduleError::Epoch(
                    "native successor lacks its authenticated header context".into(),
                )
            })?;
            if let Some(original) = successor {
                original.recheck(self, &self._curr_block, expected)?;
            } else {
                authenticate_successor_context(self, &self._curr_block, expected)?;
            }
        }
        let root_scope = if height == genesis_height {
            iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(source)
                .map_err(|error| {
                    crate::execution_attempt::genesis_read_attempt_error(error, |error| {
                        ScheduleError::Epoch(error.to_string())
                    })
                })?
                .sumeragi_context
                .root_scope
        } else {
            crate::sumeragi::lanes::routing::committed_root_scope(&self.world).ok_or_else(|| {
                ScheduleError::Epoch("native control requires immutable root scope".into())
            })?
        };
        let budget = self.pipeline_ivm_prepared_cache.execution_budget();
        let params = ChainParamsRecord::from_parameters(self.world.parameters().sumeragi());
        let (captured, pulse) = if height == genesis_height {
            if !self.world.consensus_schedule().entries().is_empty() {
                return Err(ScheduleError::Epoch(
                    "genesis cannot replace retained native authority".into(),
                )
                .into());
            }
            let epoch = crate::sumeragi::epoch::authenticated_genesis(source)
                .map(|genesis| genesis.into_parts().0)
                .map_err(|error| {
                    crate::execution_attempt::genesis_read_attempt_error(error, |error| {
                        ScheduleError::Epoch(error.to_string())
                    })
                })?;
            let pulse = epoch_beacon::capture(
                root_scope,
                &self.world,
                self.block_hashes(),
                &epoch,
                height,
                supplied_pulse,
                expected_context,
            )
            .map_err(ScheduleError::Epoch)?;
            let inputs = epoch_election::capture_continuation(&epoch, height, None, params, budget)
                .map_err(ScheduleError::from)?;
            (CapturedExecution::Ordinary(inputs), pulse)
        } else {
            let schedule = self.world.consensus_schedule();
            if schedule.tip().and_then(|tip| tip.checked_add(1)) != Some(height) {
                return Err(ScheduleError::Malformed.into());
            }
            let current = &schedule.ready(height)?.epoch;
            let pq = current.authorization.beacon
                == iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::PqV1;
            let lease = successor.and_then(|original| original.pq_beacon.as_ref());
            if pq != lease.is_some()
                || lease.is_some_and(|lease| !lease.matches(height, expected_context))
            {
                return Err(ScheduleError::Epoch(
                    "native PQ control lacks its verified source and original parent".into(),
                )
                .into());
            }
            let pulse = epoch_beacon::capture(
                root_scope,
                &self.world,
                self.block_hashes(),
                current,
                height,
                supplied_pulse,
                expected_context,
            )
            .map_err(ScheduleError::Epoch)?;
            let captured = if current.mode
                == iroha_data_model::parameter::system::ConsensusMode::Npos
                && height == current.authorization.last_height
            {
                let frozen = if let Some(lease) = lease {
                    let selected = lease.take_boundary().ok_or_else(|| {
                        ScheduleError::Epoch("missing original funded PQ election".into())
                    })?;
                    if selected.current() != current || selected.boundary().height != height {
                        return Err(ScheduleError::Epoch(
                            "PQ election differs from original schedule".into(),
                        )
                        .into());
                    }
                    selected
                } else {
                    let parameters = self
                        .world
                        .sumeragi_npos_parameters()
                        .map_err(|error| error.map_rejection(ScheduleError::Epoch))?
                        .ok_or_else(|| {
                            ScheduleError::Epoch("boundary lacks signed NPoS policy".into())
                        })?;
                    let policy =
                        iroha_data_model::nexus::ValidatorElectionPolicyV1::from_npos_parameters(
                            &parameters,
                        )
                        .map_err(ScheduleError::Epoch)?;
                    epoch_election::freeze_boundary(
                        &self.world,
                        self.block_hashes(),
                        current,
                        &policy,
                        height,
                        budget,
                    )
                    .map_err(boundary_capture_attempt_error)?
                    .ok_or_else(|| {
                        ScheduleError::Epoch("required native boundary was not captured".into())
                    })?
                };
                CapturedExecution::Boundary(frozen)
            } else if let Some(original) = successor {
                // The bank was prepared after certified lane expansion against this exact
                // expanded execution header (`specs/sumeragi_lanes.md` §4.3); parent-service
                // custody, not this continuation, keeps the original proposal-header identity.
                CapturedExecution::Retained(original.lend_continuation(
                    self,
                    &self._curr_block,
                    root_scope,
                    &pulse,
                )?)
            } else {
                CapturedExecution::Ordinary(
                    epoch_election::capture_continuation(
                        current,
                        height,
                        schedule.get(height.checked_add(1).ok_or(ScheduleError::HeightOverflow)?),
                        params,
                        budget,
                    )
                    .map_err(ScheduleError::from)?,
                )
            };
            (captured, pulse)
        };
        // All source/proof/custody and complete retained allocation checks preceded any write.
        // This consensus-native pulse is a mandatory original block-start effect. Stored here, it
        // is readable by later transactions of this same block (governance consumes it by its
        // own transition and never demands it); failure/drop discards its journal with the block.
        if let (Some(value), Some(link)) = (pulse.pulse(), pulse.link()) {
            let slot = (
                iroha_data_model::governance::types::BeaconSessionId::for_network_v1(
                    &value.network_id,
                ),
                value.height,
            );
            self.world
                .global_beacon_pulses
                .insert(value.pulse_id, value);
            self.world
                .global_beacon_pulse_slots
                .insert(slot, value.pulse_id);
            self.world
                .global_beacon_latest_pulse
                .insert(GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, link);
        }
        self.sumeragi_schedule = ScheduleStep::Requested {
            captured,
            pulse,
            root_scope,
        };
        Ok(())
    }

    /// Finalize within the exact original output seal. Every fallible preparation precedes
    /// writes; a local refusal restores the same capture for retry instead of recomputation.
    pub(crate) fn advance_requested_sumeragi_schedule(
        &mut self,
    ) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ScheduleError>> {
        let step = std::mem::take(&mut self.sumeragi_schedule);
        let ScheduleStep::Requested {
            captured,
            pulse,
            root_scope,
        } = step
        else {
            self.sumeragi_schedule = step;
            return Ok(());
        };
        let prepare = (|| {
            let source = &captured.inputs().schedule;
            let params = ChainParamsRecord::from_parameters(self.world.parameters().sumeragi());
            params.validate().map_err(ScheduleError::Params)?;
            let current_params = if source.height == 1 {
                validate_executed_genesis(&self.world, &source.current)?;
                params
            } else {
                crate::resource_coherence::validate_block_policy(&self.world, source.height)
                    .map_err(|error| {
                        error.map_rejection(|error| ScheduleError::Epoch(error.to_string()))
                    })?;
                self.world.consensus_schedule().ready(source.height)?.params
            };
            let graph = epoch_election::retain_outcome_schedule(
                source,
                current_params,
                params,
                self.pipeline_ivm_prepared_cache.execution_budget(),
            )
            .map_err(boundary_capture_attempt_error)?;
            if let CapturedExecution::Boundary(boundary) = &captured {
                self.finalize_validator_committee_boundary(boundary)
                    .map_err(|error| error.map_rejection(ScheduleError::Epoch))?;
            }
            Ok::<_, crate::execution_attempt::ExecutionAttemptError<ScheduleError>>((graph, params))
        })();
        match prepare {
            Err(error) => {
                self.sumeragi_schedule = ScheduleStep::Requested {
                    captured,
                    pulse,
                    root_scope,
                };
                Err(error)
            }
            Ok((graph, params)) => {
                *self.world.consensus_schedule.get_mut() = graph;
                self.sumeragi_schedule = ScheduleStep::Done(captured.finish(params, pulse.pulse()));
                Ok(())
            }
        }
    }
}

/// Retain local boundary refusal evidence before projecting deterministic schedule failures.
pub(crate) fn boundary_capture_attempt_error(
    error: impl Into<
        crate::execution_attempt::ExecutionAttemptError<epoch_election::BoundaryCaptureError>,
    >,
) -> crate::execution_attempt::ExecutionAttemptError<ScheduleError> {
    use crate::execution_attempt::ExecutionAttemptError;
    let error = match error.into() {
        ExecutionAttemptError::Deferred(reason) => return ExecutionAttemptError::Deferred(reason),
        ExecutionAttemptError::Rejected(error) => error,
    };
    match error {
        epoch_election::BoundaryCaptureError::Admission(refusal) => {
            ExecutionAttemptError::Deferred(refusal.into())
        }
        epoch_election::BoundaryCaptureError::Allocator { .. } => ExecutionAttemptError::Deferred(
            ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
        ),
        epoch_election::BoundaryCaptureError::Invalid(message) => {
            ExecutionAttemptError::Rejected(ScheduleError::Epoch(message))
        }
    }
}

/// Reconcile signed genesis authority with the actual executed registration state. Later
/// epochs deliberately do not reread mutable validity when retaining original credentials.
pub fn validate_executed_genesis(
    world: &impl WorldReadOnly,
    context: &iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ScheduleError>> {
    use iroha_data_model::{consensus::ConsensusKeyRole, parameter::system::ConsensusMode};
    context.validate().map_err(ScheduleError::Epoch)?;
    world
        .parameters()
        .sumeragi()
        .validate_clock_policy()
        .map_err(|error| ScheduleError::Epoch(error.to_string()))?;
    iroha_data_model::sumeragi_amx::amx_max_time_window_ms(
        world.parameters().sumeragi().block_cadence_ms().get(),
    )
    .map_err(|error| ScheduleError::Epoch(error.to_string()))?;
    // Genesis is a consensus decision. Preserve the policy's exact invariant and
    // keep a local refusal attached to the original decode attempt.
    crate::smartcontracts::isi::sccp::keepalive::checked_clock_parameters(world).map_err(
        |error| {
            error.map_rejection(|cause| match cause {
                iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                    reason,
                ) => ScheduleError::Epoch(reason.into()),
                other => ScheduleError::Epoch(other.to_string()),
            })
        },
    )?;
    crate::resource_coherence::validate_final_policy(world, 1)
        .map_err(|error| error.map_rejection(|error| ScheduleError::Epoch(error.to_string())))?;
    crate::executor::root_fees::validate_committed(world).map_err(|error| {
        error.map_rejection(|error| {
            ScheduleError::Epoch(format!(
                "executed genesis fee policy is invalid: {}",
                error.reason()
            ))
        })
    })?;
    if context.authorization.epoch != 0 || context.authorization.first_height != 1 {
        return Err(ScheduleError::Epoch("executed genesis has a non-genesis epoch".into()).into());
    }
    for member in &context.committee {
        if !world.peers().iter().any(|peer| peer == &member.validator)
            || !world.consensus_keys().iter().any(|(id, record)| {
                id == &record.id
                    && id.role == ConsensusKeyRole::Validator
                    && record.public_key == *member.validator.public_key()
                    && record.is_live_at(1, 0, 0)
                    && record.pop.as_deref() == Some(member.proof_of_possession.as_slice())
            })
        {
            return Err(ScheduleError::Epoch(
                "executed genesis omits an exact signed validator registration".into(),
            )
            .into());
        }
    }
    for peer in world.peers() {
        if world.consensus_keys().iter().any(|(id, record)| {
            id == &record.id
                && id.role == ConsensusKeyRole::Validator
                && record.public_key == *peer.public_key()
                && record.is_live_at(1, 0, 0)
        }) && !context
            .committee
            .iter()
            .any(|member| &member.validator == peer)
        {
            return Err(ScheduleError::Epoch(
                "executed genesis introduces an unsigned voting registration".into(),
            )
            .into());
        }
    }
    if context.mode == ConsensusMode::Npos {
        let parameters = world
            .sumeragi_npos_parameters()
            .map_err(|error| error.map_rejection(ScheduleError::Epoch))?
            .ok_or_else(|| {
                ScheduleError::Epoch("executed NPoS genesis omits signed parameters".into())
            })?;
        if parameters.epoch_length_blocks.get() != context.authorization.last_height
            || parameters.epoch_seed != context.leader_seed
        {
            return Err(ScheduleError::Epoch(
                "executed genesis changes signed epoch geometry or seed".into(),
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "execution_tests.rs"]
mod tests;
