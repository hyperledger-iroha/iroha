//! One serialized native producer, driven by every validator at its applied parent.
//!
//! A height has at most one reducer, one retransmitted own partial and one unique finalized
//! pulse. View changes and empty payload fallback never reset the pulse. Followers do not read
//! this owner: they decode the exact signed header witness and validate it in pristine State.
//!
//! The round shares the original charged session and borrows each sender key from the
//! authenticated height schedule. Payload, partial slots and selected subset are inline.
//! TODO: complete original-pool admission for lower cryptographic scratch.

mod readiness;
pub use readiness::{NativeBeaconReadiness, NativeBeaconReadinessError};

use super::control;
use crate::{
    beacon::{
        GlobalThresholdBeaconError, GlobalThresholdBeaconPartialSignerV1,
        GlobalThresholdBeaconPulseAggregatorV1, GlobalThresholdBeaconSessionBindingV1,
        authenticated_global_threshold_beacon_roster_hash_iter_v1,
    },
    state::{NativeExecutionTip, StateReadOnly, WorldReadOnly},
    sumeragi::schedule,
};
use iroha_data_model::sumeragi::epoch::{BeaconEpochBindingV1, InstalledBeaconEpochBindingV1};
use iroha_data_model::{
    consensus::{
        FinalizedGlobalThresholdBeaconPulseV1 as Pulse, GlobalThresholdBeaconChainAnchorV1,
        GlobalThresholdBeaconPulseContextV1,
    },
    parameter::system::ConsensusMode,
    sumeragi::epoch::{ValidatorCommitteeMemberV1, ValidatorEpochContextV1},
};
use iroha_sumeragi::{
    api::{ApplicationControlContext, ControlWitnessContext},
    message::ApplicationControl,
    types::{ControlWitness, Hash32, PublicKey},
};
use mv::storage::StorageReadOnly;
use std::sync::Arc;

/// Producer failure. `AwaitingShares` and source/local signer failures are local availability,
/// never an invalid transaction, fabricated empty witness or author-punishment signal.
#[derive(Debug, thiserror::Error)]
pub enum NativeBeaconError {
    /// The local applied source has not reached the exact requested context.
    #[error("native beacon source is unavailable or inconsistent: {0}")]
    Source(String),
    /// A required control is waiting for authenticated shares or a PQ frame.
    #[error("native beacon at height {height} is waiting for authenticated shares")]
    AwaitingShares { height: u64 },
    /// The PQ boundary needs an election reconstructed at this exact parent.
    #[error("native PQ election at height {height} is not staged")]
    AwaitingElection { height: u64 },
    /// The custody provider could not produce the exact local share on this attempt.
    #[error("native beacon local share custody is unavailable")]
    LocalSigning,
    /// The authenticated sender does not own the claimed exact DKG seat.
    #[error("native beacon sender differs from its exact DKG seat")]
    Sender,
    /// This sideframe belongs to another instance, epoch, height or applied parent.
    #[error("native beacon application control differs from the current original source")]
    Context,
    /// The actual transcript or proof did not validate.
    #[error(transparent)]
    Beacon(#[from] GlobalThresholdBeaconError),
    /// The finite canonical frame failed validation.
    #[error(transparent)]
    Codec(#[from] control::ControlCodecError),
}

/// Caller action for a typed producer refusal, without inspecting diagnostic strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeControlFailure {
    /// Local source advancement, custody or actual shares can resolve this refusal.
    Retryable,
    /// Discard the remote sideframe without poisoning the retained local round.
    Rejected,
    /// The applied State source or an internal checked invariant requires recovery.
    RecoveryRequired,
}
impl NativeBeaconError {
    /// Classification for this node's drive/build requests; no user transaction is accused.
    pub(crate) fn local_classification(&self) -> NativeControlFailure {
        match self {
            Self::Source(_) | Self::Codec(_) | Self::Beacon(_) => {
                NativeControlFailure::RecoveryRequired
            }
            Self::AwaitingShares { .. }
            | Self::AwaitingElection { .. }
            | Self::LocalSigning
            | Self::Sender
            | Self::Context => NativeControlFailure::Retryable,
        }
    }
    /// Classification after authenticated peer ingress; bad remote data is simply rejected.
    pub(crate) fn ingress_classification(&self) -> NativeControlFailure {
        match self {
            Self::Source(_) => NativeControlFailure::RecoveryRequired,
            Self::AwaitingShares { .. } | Self::AwaitingElection { .. } | Self::LocalSigning => {
                NativeControlFailure::Retryable
            }
            Self::Sender | Self::Context | Self::Beacon(_) | Self::Codec(_) => {
                NativeControlFailure::Rejected
            }
        }
    }
}

/// Result of one authenticated sideframe; duplicate valid proofs do not add another seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IngressOutcome {
    Accepted,
    Duplicate,
    Finalized,
}

struct ActiveRound {
    aggregator: GlobalThresholdBeaconPulseAggregatorV1,
    local: Option<u16>,
    own: Option<ControlWitness>,
    finalized: Option<Pulse>,
}

#[derive(Clone, Copy)]
enum PqDuty {
    PublicFrame,
    Election,
}

/// Process-lifetime owner retained by the sole `StateExecutor` Worker. Its signer is runtime
/// custody, never exported into World, configuration, canonical control bytes or diagnostics.
pub struct NativeBeaconProducer {
    instance: Hash32,
    local_validator: Option<PublicKey>,
    signer: Option<Arc<dyn GlobalThresholdBeaconPartialSignerV1>>,
    prepared: Option<ApplicationControlContext>,
    active: Option<ActiveRound>,
    pq_duty: Option<PqDuty>,
    pq_control: Option<(ApplicationControlContext, ControlWitness)>,
    pq_election: Option<ApplicationControlContext>,
    readiness: Option<NativeBeaconReadiness>,
}
impl NativeBeaconProducer {
    /// Attach the actual native instance and optional runtime share custodian exactly once.
    pub(crate) fn new(
        instance: Hash32,
        local_validator: Option<PublicKey>,
        signer: Option<Arc<dyn GlobalThresholdBeaconPartialSignerV1>>,
    ) -> Self {
        Self {
            instance,
            local_validator,
            signer,
            prepared: None,
            active: None,
            pq_duty: None,
            pq_control: None,
            pq_election: None,
            readiness: None,
        }
    }

    /// Observe only the exact current State parent. No private custody or
    /// plaintext is read by the native control broadcaster.
    pub(crate) fn observe_staging(
        &mut self,
        state: &crate::state::State,
        view: &impl StateReadOnly,
        context: &ApplicationControlContext,
        generation: u64,
    ) {
        let tip = view.native_execution_tip().filter(|tip| {
            context.instance == self.instance
                && tip.height().checked_add(1) == Some(context.height)
                && tip.core_hash() == context.parent_hash
                && tip.result() == context.parent_result
                && crate::state::is_stable_state_view_generation(
                    generation,
                    state.state_view_generation(),
                )
        });
        if let Some(tip) = tip {
            state.pq_beacon_staging.retire_before(tip.height());
            state.drive_pq_inbox(context.instance.0, context.height, None);
        }
        self.pq_control = tip.and_then(|tip| {
            state
                .pq_beacon_staging
                .candidate(tip, context.instance.0)
                .map(|entry| (*context, entry.control()))
        });
        self.pq_election = tip
            .filter(|tip| state.pq_beacon_staging.has_election(*tip, generation))
            .map(|_| *context);
    }

    /// Every validator calls this at applied-parent advancement and bounded retry ticks.
    /// The returned exact same own share is broadcast to the current committee on every call;
    /// no unbounded fanout queue is retained. The driver owns recoverable per-peer egress.
    pub(crate) fn drive(
        &mut self,
        state: &impl StateReadOnly,
        context: &ApplicationControlContext,
        applied: (u64, Hash32),
    ) -> Result<Option<ControlWitness>, NativeBeaconError> {
        self.ensure_source(state, context, applied)?;
        let Some(active) = self.active.as_mut() else {
            return Ok(None);
        };
        if active.own.is_none()
            && let (Some(index), Some(signer)) = (active.local, self.signer.as_ref())
        {
            signer
                .attest_partial_signing_capability(active.aggregator.session(), index)
                .map_err(|_| NativeBeaconError::LocalSigning)?;
            let partial = signer
                .sign_partial(active.aggregator.session(), active.aggregator.payload())
                .map_err(|_| NativeBeaconError::LocalSigning)?;
            if partial.signer_index != index {
                return Err(NativeBeaconError::Sender);
            }
            // Encode before mutation; an encoding refusal cannot strand an admitted own
            // share without its exact retransmission bytes.
            let encoded = control::encode_partial(&partial)?;
            active
                .aggregator
                .accept_partial(partial)
                .map_err(|_| NativeBeaconError::LocalSigning)?;
            active.own = Some(encoded);
            active.finish()?;
        }
        Ok(active.own)
    }

    /// Admit an authenticated peer's bounded native sideframe. The same committed source is
    /// checked independently before touching the reducer, including ingress before first tick.
    pub(crate) fn accept(
        &mut self,
        state: &impl StateReadOnly,
        applied: (u64, Hash32),
        sender: &PublicKey,
        message: &ApplicationControl,
    ) -> Result<IngressOutcome, NativeBeaconError> {
        let current = self.ensure_source(state, &message.context, applied)?;
        let active = self.active.as_mut().ok_or(NativeBeaconError::Context)?;
        let partial = control::decode_partial(&message.bytes)?;
        let seat = usize::from(partial.signer_index)
            .checked_sub(1)
            .and_then(|index| current.committee.get(index))
            .ok_or(NativeBeaconError::Sender)?;
        if !seat_matches(seat, sender) && !cfg!(all(test, sumeragi_core_mutation = "HC932")) {
            return Err(NativeBeaconError::Sender);
        }
        let inserted = active.aggregator.accept_partial(partial)?;
        let was_finalized = active.finalized.is_some();
        active.finish()?;
        Ok(if !was_finalized && active.finalized.is_some() {
            IngressOutcome::Finalized
        } else if inserted {
            IngressOutcome::Accepted
        } else {
            IngressOutcome::Duplicate
        })
    }

    /// Build only for a checked source. A PQ boundary signs an empty witness
    /// only once the local election is available for that exact predecessor.
    pub(crate) fn build(
        &self,
        context: &ControlWitnessContext,
    ) -> Result<ControlWitness, NativeBeaconError> {
        let source = ApplicationControlContext {
            instance: self.instance,
            epoch: context.epoch,
            height: context.height,
            parent_hash: context.parent_hash,
            parent_result: context.parent_result,
        };
        if self.prepared.as_ref() != Some(&source) {
            return Err(NativeBeaconError::Context);
        }
        if let Some(duty) = self.pq_duty {
            let height = context.height;
            return match duty {
                PqDuty::PublicFrame => self
                    .pq_control
                    .as_ref()
                    .filter(|(original, _)| *original == source)
                    .map(|(_, control)| *control)
                    .ok_or(NativeBeaconError::AwaitingShares { height }),
                PqDuty::Election if self.pq_election == Some(source) => Ok(ControlWitness::empty()),
                PqDuty::Election => Err(NativeBeaconError::AwaitingElection { height }),
            };
        }
        let pulse = match &self.active {
            None => None,
            Some(active) => Some(active.finalized.ok_or(NativeBeaconError::AwaitingShares {
                height: context.height,
            })?),
        };
        control::encode(pulse.as_ref()).map_err(NativeBeaconError::from)
    }

    /// Bind only the current parent to the opaque authority retained by this State
    /// publication. The original worker (or authenticated replay) issued this tip;
    /// local frame decoding grants no additional authority for these fixed fields.
    fn parent_source(
        &self,
        state: &impl StateReadOnly,
        context: &ApplicationControlContext,
        applied: (u64, Hash32),
    ) -> Result<NativeExecutionTip, NativeBeaconError> {
        if context.instance != self.instance
            || applied.0.checked_add(1) != Some(context.height)
            || applied.1 != context.parent_hash
            || u64::try_from(state.height()).ok() != Some(applied.0)
        {
            return Err(NativeBeaconError::Context);
        }
        let parent = state.native_execution_tip().ok_or_else(|| {
            NativeBeaconError::Source("published State has no original execution tip".into())
        })?;
        let journal_matches = {
            #[cfg(all(test, sumeragi_core_mutation = "HC17"))]
            {
                true
            }
            #[cfg(not(all(test, sumeragi_core_mutation = "HC17")))]
            {
                state.block_hashes().last() == Some(&parent.iroha_hash())
            }
        };
        if parent.height() != applied.0 || !journal_matches {
            return Err(NativeBeaconError::Source(
                "original execution tip differs from the published State hash journal".into(),
            ));
        }
        if parent.core_hash() != context.parent_hash || parent.result() != context.parent_result {
            return Err(NativeBeaconError::Context);
        }
        Ok(parent)
    }

    /// Borrow this call's authenticated roster, even on a retry of a prepared round.
    fn ensure_source<'state>(
        &mut self,
        state: &'state impl StateReadOnly,
        context: &ApplicationControlContext,
        applied: (u64, Hash32),
    ) -> Result<&'state ValidatorEpochContextV1, NativeBeaconError> {
        let parent = self.parent_source(state, context, applied)?;
        let retained = state.world().consensus_schedule();
        let scheduled = retained
            .ready(context.height)
            .map_err(|error| NativeBeaconError::Source(error.to_string()))?;
        let current = &scheduled.epoch;
        if current.network_id != *state.network_id()
            || schedule::core_epoch(current)
                .map_err(|error| NativeBeaconError::Source(error.to_string()))?
                .id
                != context.epoch
        {
            return Err(NativeBeaconError::Context);
        }
        let root_scope = crate::sumeragi::lanes::routing::committed_root_scope(state.world())
            .ok_or_else(|| {
                NativeBeaconError::Source("native control requires immutable root scope".into())
            })?;
        let required = super::required(root_scope, state.world(), current, context.height)
            .map_err(NativeBeaconError::Source)?;
        if self.prepared.as_ref() == Some(context) {
            return Ok(current);
        }
        let pq_duty = match current.authorization.beacon {
            BeaconEpochBindingV1::PqV1 if required => Some(PqDuty::PublicFrame),
            BeaconEpochBindingV1::PqV1 if context.height == current.authorization.last_height => {
                Some(PqDuty::Election)
            }
            _ => None,
        };
        let active = if required && pq_duty.is_none() {
            super::validate_pending_slot(state.world(), current, context.height)
                .map_err(NativeBeaconError::Source)?;
            Some(ActiveRound::open(
                state.world(),
                current,
                context.height,
                GlobalThresholdBeaconChainAnchorV1 {
                    height: applied.0,
                    block_hash: parent.iroha_hash(),
                },
                self.local_validator.as_ref(),
                pulse_context(context),
            )?)
        } else {
            None
        };
        self.active = active;
        self.pq_duty = pq_duty;
        self.prepared = Some(*context);
        Ok(current)
    }
}

/// The authenticated epoch has already checked suite, width, order and every PoP.
/// Compare the full key without creating another owner for its bytes.
fn seat_matches(seat: &ValidatorCommitteeMemberV1, key: &PublicKey) -> bool {
    seat.validator
        .public_key()
        .borrowed_parts()
        .is_ok_and(|(algorithm, bytes)| {
            algorithm == crate::sumeragi::crypto::validator_algorithm(key)
                && bytes == key.as_bytes()
        })
}

/// DKG indices start at one. Observers and keys outside this epoch own no share.
fn local_seat(current: &ValidatorEpochContextV1, validator: Option<&PublicKey>) -> Option<u16> {
    let key = validator?;
    let index = current
        .committee
        .iter()
        .position(|seat| seat_matches(seat, key))?;
    u16::try_from(index + 1).ok()
}

/// Fixed-width projection used only after independently checking the native source above.
fn pulse_context(context: &ApplicationControlContext) -> GlobalThresholdBeaconPulseContextV1 {
    GlobalThresholdBeaconPulseContextV1 {
        instance: context.instance.0,
        epoch: context.epoch.epoch,
        epoch_context_id: context.epoch.context.0,
        parent_consensus_hash: context.parent_hash.0,
        parent_result: context.parent_result.0,
    }
}

impl ActiveRound {
    fn open(
        world: &impl WorldReadOnly,
        current: &ValidatorEpochContextV1,
        height: u64,
        anchor: GlobalThresholdBeaconChainAnchorV1,
        local_validator: Option<&PublicKey>,
        context: GlobalThresholdBeaconPulseContextV1,
    ) -> Result<Self, NativeBeaconError> {
        current.validate().map_err(NativeBeaconError::Source)?;
        let id = world
            .active_global_beacon_key_session()
            .ok_or_else(|| NativeBeaconError::Source("active session is absent".into()))?;
        let record = world
            .global_beacon_key_sessions()
            .get(&id)
            .ok_or_else(|| NativeBeaconError::Source("active session record is absent".into()))?;
        record
            .validate()
            .map_err(|error| NativeBeaconError::Source(error.to_string()))?;
        let binding = InstalledBeaconEpochBindingV1 {
            session_id: id,
            transcript_hash: record.session.transcript_hash,
        };
        if !record.is_active_at(height)
            || record.session.adaptive_dkg.finalized_at_height > anchor.height
            || record.session.network_id != current.network_id
            || record.session.adaptive_dkg.session.authority_generation
                != current.authorization.authority_generation
            || (current.authorization.beacon != BeaconEpochBindingV1::Bootstrap
                && current.authorization.beacon != BeaconEpochBindingV1::Installed(binding))
        {
            return Err(NativeBeaconError::Source(
                "active session differs from the authenticated epoch or finalized parent".into(),
            ));
        }
        let peers = current.committee.iter().map(|seat| &seat.validator);
        let roster_hash =
            authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, peers)
                .map_err(|error| NativeBeaconError::Source(error.to_string()))?;
        let session = record.session.clone();
        session
            .check_binding(&GlobalThresholdBeaconSessionBindingV1 {
                network_id: current.network_id,
                session_id: id,
                roster_hash,
                transcript_hash: record.session.transcript_hash,
            })
            .map_err(|error| NativeBeaconError::Source(error.to_string()))?;
        Ok(Self {
            aggregator: GlobalThresholdBeaconPulseAggregatorV1::new(
                session, height, anchor, context,
            )
            .map_err(|error| NativeBeaconError::Source(error.to_string()))?,
            local: local_seat(current, local_validator),
            own: None,
            finalized: None,
        })
    }
    fn finish(&mut self) -> Result<(), NativeBeaconError> {
        if self.finalized.is_none()
            && self.aggregator.verified_partial_count()
                >= usize::from(self.aggregator.session().record().threshold)
        {
            self.finalized = Some(
                self.aggregator
                    .finalize()
                    .map_err(|error| NativeBeaconError::Source(error.to_string()))?,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
