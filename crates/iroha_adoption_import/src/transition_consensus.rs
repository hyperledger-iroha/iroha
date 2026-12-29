//! Reconstruct the consensus inputs of a transition from the exact verified
//! archive walk used by the receipt audit. The restored schedule, certified
//! election records, beacon pulses and minimum seat liabilities can be
//! compared before building a successor. The complete DKG transcripts,
//! validator custody, stake rows, local safety records and any pending seat
//! readiness must still come from their authenticated owners. No unverified
//! candidate can become a source of authority through this module.

/// Materialize the public NPoS transition records for an offline cut.
pub mod producer;

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::PublicKey;
use iroha_data_model::{
    consensus::FinalizedGlobalThresholdBeaconPulseV1,
    nexus::{ValidatorCommitteePreparationV1, ValidatorCommitteeTransitionV1},
    parameter::system::ConsensusMode,
    sumeragi::epoch::{
        ValidatorCommitteeMemberV1, ValidatorEpochAuthorizationV1, ValidatorEpochDecisionV1,
    },
    sumeragi_finality::{
        ConsensusSchedule, ExecutionResultCommitment, ScheduleOutcome, ScheduledConfig,
        SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{TairaHistoryV1, TairaOriginV1, TairaSourceAnchorV1},
        validate_beacon_pulse_shape,
    },
};
use thiserror::Error;

/// Refusals name no validator or custody identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TransitionError {
    /// The rolling epoch graph is malformed, discontinuous or belongs to another chain.
    #[error("transition would change the authenticated NPoS schedule")]
    Schedule,
    /// An incumbent-certified preparation or disposition is inconsistent.
    #[error("transition differs from a certified committee preparation or decision")]
    Election,
    /// Missing, duplicated or altered threshold pulse.
    #[error("transition differs from certified beacon history")]
    Beacon,
    /// A purported current decision did not extend the certified source.
    #[error("current decisions did not extend the authenticated source")]
    Successor,
}

/// Historical minimums through H and obligations still live for H + 1.
/// Each value is an inclusive last height. They are requirements to check
/// against actual stake custody, never synthetic validator registrations.
/// An account that was only chosen for a later committee, and is not in the
/// committee of H + 1, has no duty here.
#[derive(
    Clone, Debug, PartialEq, Eq, Default, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::TairaSeatObligationsV1")]
pub struct SeatObligations {
    /// Longest commitment made to each seat of a committee that served or serves next.
    /// The committee check of `iroha_core` uses the same word for more: there a member that
    /// was only chosen counts too, and only a registration that exists is compared with it.
    pub historical: BTreeMap<PublicKey, u64>,
    /// Seats of the next committee. A still-pending preparation can only extend them.
    pub live: BTreeMap<PublicKey, u64>,
}

/// Projection of one certified preparation. Credentials and seat readiness
/// are purposefully absent because the outcome alone cannot reconstruct them.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCertifiedPreparationV1")]
pub struct CertifiedPreparation {
    /// Exact committee frozen at the selecting boundary.
    pub preparation: ValidatorCommitteePreparationV1,
    /// Its later certified terminal authorization, if any.
    pub outcome: Option<ValidatorEpochAuthorizationV1>,
}

fn include(
    seats: &mut BTreeMap<PublicKey, u64>,
    members: &[ValidatorCommitteeMemberV1],
    last: u64,
) {
    for member in members {
        let through = seats
            .entry(member.validator.public_key().clone())
            .or_default();
        *through = (*through).max(last);
    }
}

// Election alone confers no office. Extend only seats in the next committee.
fn extend_live(
    live: &mut BTreeMap<PublicKey, u64>,
    chosen: &[ValidatorCommitteeMemberV1],
    last_height: u64,
) {
    for member in chosen {
        if let Some(until) = live.get_mut(member.validator.public_key()) {
            *until = (*until).max(last_height);
        }
    }
}

fn npos(outcome: &ScheduleOutcome) -> Result<(), TransitionError> {
    if outcome.current.mode != ConsensusMode::Npos
        || outcome.current.network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
        || outcome
            .boundary
            .as_ref()
            .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
    {
        return Err(TransitionError::Schedule);
    }
    Ok(())
}

pub(crate) struct Progress {
    schedule: ConsensusSchedule,
    pulses: BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1>,
    slots: BTreeSet<u64>,
    preparations: BTreeMap<u64, CertifiedPreparation>,
    historical: BTreeMap<PublicKey, u64>,
}

impl Progress {
    pub(crate) fn begin(origin: &TairaOriginV1) -> Result<Self, TransitionError> {
        let outcome = &origin.commitment().schedule;
        npos(outcome)?;
        let mut progress = Self {
            schedule: ConsensusSchedule::from_genesis_outcome(outcome)
                .map_err(|_| TransitionError::Schedule)?,
            pulses: BTreeMap::new(),
            slots: BTreeSet::new(),
            preparations: BTreeMap::new(),
            historical: BTreeMap::new(),
        };
        progress.retain(origin.commitment())?;
        Ok(progress)
    }

    pub(crate) fn advance(&mut self, anchor: &TairaSourceAnchorV1) -> Result<(), TransitionError> {
        let commitment = anchor.commitment();
        npos(&commitment.schedule)?;
        // A test can name the committee that it signed A with. No release contains this.
        #[cfg(all(test, feature = "native-successor"))]
        {
            let held = self.schedule.clone();
            self.schedule = TairaHistoryV1::test_window_before_archived(held, commitment);
        }
        self.schedule = self
            .schedule
            .advanced(&commitment.schedule)
            .map_err(|_| TransitionError::Schedule)?;
        self.retain(commitment)
    }

    fn retain(&mut self, commitment: &ExecutionResultCommitment) -> Result<(), TransitionError> {
        let schedule = &commitment.schedule;
        let current = &schedule.current;
        include(
            &mut self.historical,
            &current.committee,
            current.authorization.last_height,
        );
        if let Some(pulse) = commitment.beacon {
            // The certified result binds the pulse. Public shape validation
            // alone could not verify a threshold signature without a session.
            validate_beacon_pulse_shape(&pulse).map_err(|_| TransitionError::Beacon)?;
            if pulse.network_id != current.network_id
                || pulse.height != commitment.height
                || !self.slots.insert(pulse.height)
                || self.pulses.insert(pulse.pulse_id, pulse).is_some()
            {
                return Err(TransitionError::Beacon);
            }
        }
        let Some(boundary) = &schedule.boundary else {
            return Ok(());
        };
        if let Some(frozen) = &boundary.preparation {
            // The incumbent at the end of E certifies the selection. E+1
            // prepares the frozen E+2 committee under its own authorization.
            boundary
                .next
                .validate_preparation(frozen)
                .map_err(|_| TransitionError::Election)?;
            let certified_height = commitment.height;
            if frozen.selection_height != certified_height
                || frozen.selection_anchor != boundary.selection_anchor
                || self
                    .preparations
                    .insert(
                        frozen.target_epoch,
                        CertifiedPreparation {
                            preparation: frozen.clone(),
                            outcome: None,
                        },
                    )
                    .is_some()
            {
                return Err(TransitionError::Election);
            }
        }
        let outcome = boundary.next.authorization;
        match (outcome.decision, self.preparations.get_mut(&outcome.epoch)) {
            (ValidatorEpochDecisionV1::Retain, None) => {}
            (
                ValidatorEpochDecisionV1::Activate | ValidatorEpochDecisionV1::RetainAndCancel,
                Some(row),
            ) => {
                if row.outcome.is_some()
                    || row
                        .preparation
                        .transition_id()
                        .map_err(|_| TransitionError::Election)?
                        != outcome.transition_id
                {
                    return Err(TransitionError::Election);
                }
                row.outcome = Some(outcome);
            }
            _ => return Err(TransitionError::Election),
        }
        Ok(())
    }

    pub(crate) fn finish(
        self,
        history: TairaHistoryV1,
        anchor: &TairaSourceAnchorV1,
    ) -> Result<TransitionConsensus, TransitionError> {
        if history.tip() != (anchor.height(), anchor.core_hash(), anchor.result())
            || self.schedule.tip() != Some(anchor.height())
        {
            return Err(TransitionError::Schedule);
        }
        let cut = TransitionConsensus {
            history,
            state: self,
        };
        cut.obligations()?;
        Ok(cut)
    }
}

/// Authenticated source consensus inputs, produced by
/// [crate::retained_history::RetainedHistoryAudit::finish_with_consensus].
/// There is no decoder or constructor for an asserted source schedule.
pub struct TransitionConsensus {
    history: TairaHistoryV1,
    state: Progress,
}

/// Offline projection of certified rows before execution of the first
/// successor. Reading this image never creates a trusted consensus state.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaNposProjectionV1")]
pub struct TairaNposProjectionV1 {
    /// Source height, Sumeragi core hash and execution result hash.
    pub tip: (u64, [u8; 32], [u8; 32]),
    /// Rolling schedule including the currently selected next epoch.
    pub schedule: ConsensusSchedule,
    /// All published beacon pulses, keyed by original ID.
    pub pulses: BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1>,
    /// All certified election preparations and their outcomes.
    pub preparations: BTreeMap<u64, CertifiedPreparation>,
    /// Lower bounds for the separate custody check.
    pub obligations: SeatObligations,
}

impl TransitionConsensus {
    /// Emit the reproducible, certified subset for comparison with independently
    /// reconstructed rows. Requires the complete validator records separately.
    ///
    /// # Errors
    /// Refuses invalid election obligations or an unencodable projection.
    pub fn projection_bytes(&self) -> Result<Vec<u8>, TransitionError> {
        let projection = TairaNposProjectionV1 {
            tip: self.history.tip(),
            schedule: self.schedule().clone(),
            pulses: self.pulses().clone(),
            preparations: self.preparations().clone(),
            obligations: self.obligations()?,
        };
        norito::encode_canonical(&projection).map_err(|_| TransitionError::Schedule)
    }

    /// Three retained slots, including any pending future boundary.
    #[must_use]
    pub fn schedule(&self) -> &ConsensusSchedule {
        &self.state.schedule
    }

    /// Configuration already authorized to vote at H + 1.
    ///
    /// # Errors
    /// A missing, overflowing or pending slot cannot sign a successor.
    pub fn next(&self) -> Result<&ScheduledConfig, TransitionError> {
        let height = self
            .history
            .tip()
            .0
            .checked_add(1)
            .ok_or(TransitionError::Schedule)?;
        self.schedule()
            .ready(height)
            .map_err(|_| TransitionError::Schedule)
    }

    /// Original pulse rows, keyed by their authenticated public pulse IDs.
    #[must_use]
    pub fn pulses(&self) -> &BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1> {
        &self.state.pulses
    }

    /// All frozen elections and certified decisions, keyed by target epoch.
    #[must_use]
    pub fn preparations(&self) -> &BTreeMap<u64, CertifiedPreparation> {
        &self.state.preparations
    }

    /// Include every seat that served and every next-height seat. A pending frozen election
    /// extends the duty of a next-height seat and gives no duty to any other account.
    ///
    /// # Errors
    /// Refuses unresolved past elections or a preparation incompatible with the incumbent.
    pub fn obligations(&self) -> Result<SeatObligations, TransitionError> {
        let next = self.next()?;
        let mut obligations = SeatObligations {
            historical: self.state.historical.clone(),
            live: BTreeMap::new(),
        };
        include(
            &mut obligations.live,
            &next.epoch.committee,
            next.epoch.authorization.last_height,
        );
        for row in self
            .preparations()
            .values()
            .filter(|row| row.outcome.is_none())
        {
            let frozen = &row.preparation;
            if frozen.first_height <= next.height {
                return Err(TransitionError::Election);
            }
            next.epoch
                .validate_preparation(frozen)
                .map_err(|_| TransitionError::Election)?;
            extend_live(&mut obligations.live, &frozen.committee, frozen.last_height);
        }
        for (member, until) in &obligations.live {
            let historical = obligations.historical.entry(member.clone()).or_default();
            *historical = (*historical).max(*until);
        }
        Ok(obligations)
    }

    /// Compare exactly the consensus rows covered by the certified source.
    /// Caller must separately verify stake custody, session transcripts,
    /// credentials and readiness from the authenticated snapshot.
    ///
    /// # Errors
    /// Refuses missing, additional or different certified rows or schedule.
    pub fn verify_projection(
        &self,
        schedule: &ConsensusSchedule,
        pulses: &BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1>,
        transitions: &BTreeMap<u64, ValidatorCommitteeTransitionV1>,
    ) -> Result<(), TransitionError> {
        if self.schedule() != schedule {
            return Err(TransitionError::Schedule);
        }
        if self.pulses() != pulses {
            return Err(TransitionError::Beacon);
        }
        if transitions.len() != self.preparations().len()
            || self.preparations().iter().any(|(epoch, frozen)| {
                transitions.get(epoch).is_none_or(|row| {
                    row.preparation != frozen.preparation || row.outcome != frozen.outcome
                })
            })
        {
            return Err(TransitionError::Election);
        }
        Ok(())
    }

    /// Project the candidate H + 1 window *without* granting authority.
    /// Checks the already elected committee, lag-two parameters and boundary
    /// geometry. Only [Self::verify_successors] authenticates actual decisions.
    ///
    /// # Errors
    /// Refuses a different network, mode, schedule, incumbent or invalid epoch transition.
    pub fn candidate_schedule(
        &self,
        first: &ScheduleOutcome,
    ) -> Result<ConsensusSchedule, TransitionError> {
        npos(first)?;
        self.schedule()
            .advanced(first)
            .map_err(|_| TransitionError::Schedule)
    }

    /// Verify two complete current-format native decisions, including
    /// election, quorum, availability and both ordinary schedule advances.
    /// Returns the authenticated H + 1 and H + 2 windows. No migration
    /// authorization or State-root comparison is implied by this result.
    ///
    /// # Errors
    /// Refuses incomplete or nonconsecutive decisions and any changed authority.
    pub fn verify_successors(
        &self,
        first: &SumeragiFinalityProof,
        second: &SumeragiFinalityProof,
    ) -> Result<[ConsensusSchedule; 2], TransitionError> {
        let mut history = self.history.clone();
        let a = history
            .advance_current(first)
            .map_err(|_| TransitionError::Successor)?;
        let b = history
            .advance_current(second)
            .map_err(|_| TransitionError::Successor)?;
        b.verify_immediate_global_successor_of(
            &a,
            self.next()?.epoch.network_id,
            TAIRA_CHAIN_ID_V1,
        )
        .map_err(|_| TransitionError::Successor)?;
        let one = self.candidate_schedule(&a.commitment().schedule)?;
        let outcome = &b.commitment().schedule;
        npos(outcome)?;
        let two = one
            .advanced(outcome)
            .map_err(|_| TransitionError::Schedule)?;
        Ok([one, two])
    }
}

#[cfg(test)]
mod tests;
