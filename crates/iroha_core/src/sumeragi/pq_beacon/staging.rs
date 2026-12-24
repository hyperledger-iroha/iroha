//! A local, replaceable proposal for the next native height. This is not
//! publication or finality. Consensus rechecks the selected bytes, phase,
//! parent, and native context on every validation attempt. A replacement
//! never changes a borrowed candidate. Durable originals belong to custody
//! and the evidence archive, not this in-process staging area.
use super::*;
use crate::{
    block::pq_beacon::PqEvidence,
    execution_attempt::ExecutionAttemptError,
    state::{
        NativeExecutionTip, State, StateReadOnly, WorldReadOnly, is_stable_state_view_generation,
    },
    sumeragi::epoch_election::FrozenEpochBoundary,
};
use iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1;
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct BeaconStaging {
    pub(super) custody: std::sync::OnceLock<Box<super::live::Custody>>,
    pub(super) inbox: std::sync::OnceLock<Box<super::inbox::Inbox>>,
    candidate: Mutex<Option<Arc<PublicCandidate>>>,
    election: Mutex<Option<Arc<StagedElection>>>,
}

pub(crate) struct PublicCandidate {
    tip: NativeExecutionTip,
    instance: [u8; 32],
    control: ControlWitness,
    frame: Vec<u8>,
    frozen: Option<FrozenV1>,
}

impl PublicCandidate {
    pub(crate) fn evidence(&self) -> PqEvidence<'_> {
        match &self.frozen {
            None => PqEvidence::Freeze(&self.frame),
            Some(frozen) => PqEvidence::Opening {
                frozen,
                frame: &self.frame,
            },
        }
    }
    pub(crate) fn control(&self) -> ControlWitness {
        self.control
    }
}

/// Whether the next Global block is B, the last block of an epoch with an ML-DSA beacon.
///
/// B elects from the original rows of B−2 and checks them against B−1. A State restored from
/// a snapshot of B−1 has only the second cut, so it could never apply B. The snapshot writer
/// skips that height and restore continues with an older generation.
pub(crate) fn next_block_applies_election(view: &impl StateReadOnly) -> bool {
    u64::try_from(view.height())
        .ok()
        .and_then(|height| height.checked_add(1))
        .is_some_and(|next| {
            view.world()
                .consensus_schedule()
                .ready(next)
                .is_ok_and(|ready| {
                    let authorization = &ready.epoch.authorization;
                    authorization.beacon == BeaconEpochBindingV1::PqV1
                        && authorization.last_height == next
                })
        })
}

struct StagedElection {
    tip: NativeExecutionTip,
    generation: u64,
    election: PqElectionV1,
}

impl BeaconStaging {
    // Release stale evidence and the charged decision after application.
    // Discarding an old candidate never invalidates an outstanding borrow.
    pub(crate) fn retire_before(&self, height: u64) {
        let old = self.election.lock().take_if(|e| e.tip.height() < height);
        drop(old);
        let old = self.candidate.lock().take_if(|c| c.tip.height() < height);
        drop(old);
    }

    fn install(&self, tip: NativeExecutionTip, generation: u64, election: PqElectionV1) {
        let staged = Arc::new(StagedElection {
            tip,
            generation,
            election,
        });
        let old = self.election.lock().replace(staged);
        drop(old);
    }

    pub(crate) fn candidate(
        &self,
        tip: NativeExecutionTip,
        instance: [u8; 32],
    ) -> Option<Arc<PublicCandidate>> {
        self.candidate
            .lock()
            .as_ref()
            .filter(|c| c.tip == tip && c.instance == instance)
            .cloned()
    }

    pub(crate) fn has_election(&self, tip: NativeExecutionTip, generation: u64) -> bool {
        self.election
            .lock()
            .as_ref()
            .is_some_and(|e| e.tip == tip && e.generation == generation)
    }

    pub(crate) fn prepare_election(
        &self,
        tip: NativeExecutionTip,
        generation: u64,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<Option<FrozenEpochBoundary>, BoundaryCaptureError> {
        // Never hold the staging lock during admission or release callbacks.
        let entry = self.election.lock().clone();
        entry
            .as_ref()
            .filter(|e| e.tip == tip && e.generation == generation)
            .map(|e| e.election.for_attempt(budget))
            .transpose()
    }
}

impl State {
    fn pq_proposal_cut(
        &self,
        instance: [u8; 32],
        remaining: u64,
    ) -> Result<(NativeExecutionTip, RoundV1), BeaconError> {
        let view = self.try_view_once().map_err(|_| BeaconError::Parent)?;
        let tip = view.native_execution_tip().ok_or(BeaconError::Parent)?;
        let height = tip.height().checked_add(1).ok_or(BeaconError::Parent)?;
        let schedule = view.world().consensus_schedule();
        let current = &schedule
            .ready(height)
            .map_err(|_| BeaconError::Authority)?
            .epoch;
        let round = RoundV1::new(instance, current)?;
        if tip.root_scope() != iroha_data_model::block::consensus::SumeragiRootScope::Global
            || view.block_hashes().last() != Some(&tip.iroha_hash())
            || round.boundary().checked_sub(remaining) != Some(height)
        {
            return Err(BeaconError::Parent);
        }
        Ok((tip, round))
    }

    /// Stage a locally produced or peer-supplied proposal for B−2. Keep the
    /// original frame for retransmission. Only a verified native decision
    /// authorizes the release of a private row.
    ///
    /// # Errors
    /// Refuses another round, phase, committee or invalid public frame.
    pub fn stage_pq_freeze(
        &self,
        instance: [u8; 32],
        proposal: &ProposalV1,
    ) -> Result<(), BeaconError> {
        let (tip, round) = self.pq_proposal_cut(instance, 2)?;
        let checked = ProposalV1::check(&round, proposal.control(), proposal.evidence())?;
        *self.pq_beacon_staging.candidate.lock() = Some(Arc::new(PublicCandidate {
            tip,
            instance,
            control: checked.control,
            frame: checked.wire,
            frozen: None,
        }));
        Ok(())
    }

    /// Recheck the selected freeze and stage a recovery panel against the
    /// exact executed predecessor. Any valid recovery panel may be used.
    ///
    /// # Errors
    /// Refuses another parent, an unverified freeze or an inconsistent draw.
    pub fn stage_pq_opening(
        &self,
        instance: [u8; 32],
        parent: &VerifiedSumeragiBlock,
        freeze: &[u8],
        proposal: &PulseProposalV1,
    ) -> Result<(), BeaconError> {
        let (tip, round) = self.pq_proposal_cut(instance, 1)?;
        if tip.iroha_hash() != parent.header().hash()
            || tip.core_hash() != parent.core_hash()
            || tip.result() != parent.result()
            || tip.height() != parent.height()
        {
            return Err(BeaconError::Parent);
        }
        let frozen = round.freeze(parent, freeze)?;
        let checked = PulseProposalV1::check(&frozen, proposal.control(), proposal.evidence())?;
        let (control, frame) = checked.into_parts();
        *self.pq_beacon_staging.candidate.lock() = Some(Arc::new(PublicCandidate {
            tip,
            instance,
            control,
            frame,
            frozen: Some(frozen),
        }));
        Ok(())
    }

    /// Derive B directly from the two original versions retained by the
    /// native publisher. No external eligibility snapshot is accepted.
    /// A node restored at B−1 without that predecessor must replay from
    /// an earlier cut or use [Self::stage_pq_election] with isolated replay.
    ///
    /// # Errors
    /// Missing or mismatched original publications, changed generation,
    /// unavailable undo, resource refusal, or invalid public evidence.
    pub fn stage_retained_pq_election(
        &self,
        parent: &VerifiedSumeragiBlock,
        pulse: &VerifiedSumeragiBlock,
        freeze: &[u8],
        opening: &[u8],
    ) -> Result<(), ExecutionAttemptError<BoundaryCaptureError>> {
        let generation = self.state_view_generation();
        let view = self.try_view_once().map_err(|error| error.to_string())?;
        let tip = view
            .native_execution_tip()
            .ok_or("missing authenticated pulse tip")?;
        let previous = (*view.native_execution_tip_predecessor.get())
            .flatten()
            .ok_or("missing original pre-opening publication")?;
        if previous.root_scope() != parent.root_scope()
            || previous.height() != parent.height()
            || previous.iroha_hash() != parent.header().hash()
            || previous.core_hash() != parent.core_hash()
            || previous.result() != parent.result()
            || previous.height().checked_add(1) != Some(tip.height())
        {
            return Err("retained predecessor differs from certified PQ freeze".into());
        }
        let before = self.pq_predecessor_world(
            previous,
            tip,
            pulse.commitment().execution.parent_world_state_root,
        )?;
        let election =
            PqElectionV1::from_original_world(&before, &view, parent, pulse, freeze, opening)?;
        drop(before);
        drop(view);
        if !is_stable_state_view_generation(generation, self.state_view_generation()) {
            return Err("State changed during retained PQ election".into());
        }
        self.pq_beacon_staging.install(tip, generation, election);
        Ok(())
    }

    /// Recompute B locally before acquiring the execution writer. The isolated
    /// B−2 replay must reproduce the original World root certified by B−1.
    /// Each proposal gets independently funded custody of the same decision.
    /// Restage after a restart or a change in the original State generation.
    ///
    /// # Errors
    /// Refuses mixed State cuts, changes during capture, unauthenticated
    /// evidence or an election that cannot be admitted in the original pool.
    pub fn stage_pq_election(
        &self,
        eligibility: &State,
        parent: &VerifiedSumeragiBlock,
        pulse: &VerifiedSumeragiBlock,
        freeze: &[u8],
        opening: &[u8],
    ) -> Result<(), ExecutionAttemptError<BoundaryCaptureError>> {
        if std::ptr::eq(self, eligibility) {
            return Err("expected an isolated B-2 execution".into());
        }
        let original = eligibility.state_view_generation();
        let root = eligibility
            .verify_replayed_state_commitment()
            .map_err(|error| error.to_string())?;
        if root != pulse.commitment().execution.parent_world_state_root {
            return Err("pre-disclosure World differs from the certified parent root".into());
        }
        let before = eligibility
            .try_view_once()
            .map_err(|error| error.to_string())?;
        let generation = self.state_view_generation();
        let view = self.try_view_once().map_err(|error| error.to_string())?;
        let tip = view
            .native_execution_tip()
            .ok_or("missing authenticated native tip")?;
        let election = PqElectionV1::prepare(&before, &view, parent, pulse, freeze, opening)?;
        if !is_stable_state_view_generation(original, eligibility.state_view_generation())
            || !is_stable_state_view_generation(generation, self.state_view_generation())
        {
            return Err("State changed during PQ election".into());
        }
        self.pq_beacon_staging.install(tip, generation, election);
        Ok(())
    }
}
