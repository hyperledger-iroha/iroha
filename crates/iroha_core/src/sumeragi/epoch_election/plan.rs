//! Borrowed original-prestate decision, before funded boundary payload materialization.
//!
//! This is deliberately not the finalizer capability: its references prevent transactions
//! from mutating the source while it is being read. The block owner must finish materializing
//! its immutable funded guard before releasing these borrows and beginning execution.

use super::*;
use iroha_data_model::sumeragi::epoch::{ValidatorEpochAuthorizationV1, ValidatorEpochDecisionV1};

/// Only public key and proof references survive ranking. The same projection
/// can re-admit a retained election after local rollback without reranking.
pub(super) struct FutureMembers<'a> {
    entries: [Option<(&'a PeerId, &'a [u8])>; MAX_VALIDATORS],
    len: usize,
}

impl<'a> FutureMembers<'a> {
    pub(super) fn from_selection(
        selection: &SelectedCommittee<'a>,
    ) -> Result<Self, BoundaryCaptureError> {
        Self::new(
            selection
                .seats()
                .map(|seat| (&seat.record.peer_id, seat.proof)),
        )
    }

    pub(super) fn new(
        members: impl ExactSizeIterator<Item = (&'a PeerId, &'a [u8])>,
    ) -> Result<Self, BoundaryCaptureError> {
        let len = members.len();
        if len > MAX_VALIDATORS {
            return Err("oversized future committee".into());
        }
        let mut entries = [None; MAX_VALIDATORS];
        for (entry, member) in entries.iter_mut().zip(members) {
            *entry = Some(member);
        }
        Ok(Self { entries, len })
    }

    pub(super) fn members(&self) -> impl ExactSizeIterator<Item = (&'a PeerId, &'a [u8])> + '_ {
        self.entries[..self.len]
            .iter()
            .map(|entry| entry.expect("complete future committee"))
    }
}

/// A complete checked boundary decision that still borrows its selecting prestate.
pub(super) struct BoundaryInputs<'a> {
    pub(super) current: &'a ValidatorEpochContextV1,
    pub(super) selection_anchor: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
    pub(super) authorization: ValidatorEpochAuthorizationV1,
    // The authorization retains the scalar generation and its canonical roster commitment;
    // the exact original committee remains borrowed until funded materialization.
    pub(super) committee: &'a [iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1],
    pub(super) entropy: BoundaryEntropy,
    pub(super) future: FutureMembers<'a>,
    pub(super) preparation_version: u16,
    pub(super) policy: Option<&'a ValidatorElectionPolicyV1>,
    pub(super) future_first: u64,
    pub(super) future_last: u64,
    pub(super) next_params: crate::sumeragi::schedule::ChainParamsRecord,
    pub(super) after_next_params: crate::sumeragi::schedule::ChainParamsRecord,
}

/// Every frozen seat needs protocol-specific readiness and original XOR custody.
/// The caller verifies the genuine attempt and every supplied proof before this check;
/// a target quorum never substitutes for the complete immutable target roster.
pub(super) fn prepared_committee_ready(
    source: &CheckedElectionView<'_>,
    transition: &iroha_data_model::nexus::ValidatorCommitteeTransitionV1,
) -> bool {
    let preparation = &transition.preparation;
    let complete_readiness = if cfg!(all(test, sumeragi_core_mutation = "HC102")) {
        transition.readiness.len()
            >= preparation.committee.len() - (preparation.committee.len() - 1) / 3
    } else {
        transition.readiness.len() == preparation.committee.len()
    };
    let pq_ready = !transition.pq_readiness.is_empty()
        && transition.pq_readiness.len() == preparation.committee.len();
    if !pq_ready && (transition.credentials.is_none() || !complete_readiness) {
        return false;
    }
    let has_custody = |seat: &iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1| {
        source
            .ready_under(
                &preparation.eligibility,
                &seat.validator,
                preparation.first_height,
                preparation.last_height,
            )
            .is_some()
    };
    #[cfg(all(test, sumeragi_core_mutation = "HC101"))]
    let complete_custody = preparation.committee.iter().any(has_custody);
    #[cfg(not(all(test, sumeragi_core_mutation = "HC101")))]
    let complete_custody = preparation.committee.iter().all(has_custody);
    complete_custody
}

/// A signed V1 XMSS roster is indexed by the original ordered validator
/// identities. Session refreshes can replace credentials without changing seats.
pub(super) fn same_poll_seats(
    original: &[ValidatorCommitteeMemberV1],
    next: &[ValidatorCommitteeMemberV1],
) -> bool {
    !original.is_empty()
        && original
            .iter()
            .map(|member| member.validator.public_key())
            .eq(next.iter().map(|member| member.validator.public_key()))
}

/// Read selection from the authenticated eligibility cut and custody from B−1.
/// Later B transactions cannot change this result.
/// No credential renewal is needed to retain the current generation. Invalid public proof or
/// custody-ledger corruption refuses the source, while incomplete legitimate target readiness
/// produces an exact cancellation and unchanged-generation retention.
#[allow(clippy::too_many_arguments)]
pub(super) fn boundary_inputs<'a>(
    world: &'a impl WorldReadOnly,
    hashes: &(impl BlockHashRead + ?Sized),
    current: &'a ValidatorEpochContextV1,
    policy: &'a ValidatorElectionPolicyV1,
    height: u64,
    original_budget: &AllocationBudget,
    eligibility: &'a impl WorldReadOnly,
    draw: Option<iroha_data_model::sumeragi_finality::pq_beacon::OutcomeV1>,
) -> Result<Option<BoundaryInputs<'a>>, Attempt<BoundaryCaptureError>> {
    current.validate()?;
    if height != current.authorization.last_height {
        return Ok(None);
    }
    if current.mode != iroha_data_model::parameter::system::ConsensusMode::Npos {
        return Err("a finite boundary requires the authenticated NPoS policy".into());
    }
    // On PqV1 the eligibility cut is B−2. A lawful policy update in the
    // opening block applies to future elections and cannot veto this draw.
    // For an installed session both views still name the same B−1 cut.
    let parameters = eligibility
        .sumeragi_npos_parameters()
        .map_err(|error| error.map_rejection(BoundaryCaptureError::Invalid))?
        .ok_or("boundary lacks signed NPoS parameters")?;
    policy.validate()?;
    if policy.xor_asset_definition_id != parameters.xor_asset_definition_id
        || policy.min_self_bond != parameters.min_self_bond
        || policy.min_nomination_bond != parameters.min_nomination_bond
        || policy.max_validators != parameters.max_validators
        || policy.epoch_length_blocks != parameters.epoch_length_blocks.get()
    {
        return Err("future election policy is not the original signed prestate policy".into());
    }
    let entropy = match (current.authorization.beacon, draw) {
        (BeaconEpochBindingV1::PqV1, Some(outcome)) => {
            if world.active_global_beacon_key_session().is_some()
                || world.global_beacon_pulses().iter().next().is_some()
                || world.global_beacon_key_sessions().iter().next().is_some()
            {
                return Err("threshold state on a PQ epoch".into());
            }
            BoundaryEntropy {
                leader_seed: outcome.leader_seed(),
                election_seed: outcome.election_seed(),
                beacon: BeaconEpochBindingV1::PqV1,
            }
        }
        (BeaconEpochBindingV1::PqV1, None) | (_, Some(_)) => {
            return Err("boundary requires the exact genesis-selected beacon evidence".into());
        }
        (_, None) => authenticated_boundary_entropy(world, hashes, current, height)?,
    };
    let anchor_index = height
        .checked_sub(2)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or("boundary anchor index overflows")?;
    let selection_anchor = *hashes
        .hash_at(anchor_index)
        .ok_or("boundary committed anchor is absent")?;
    let next_epoch = current
        .authorization
        .epoch
        .checked_add(1)
        .ok_or("next epoch overflows")?;
    let next_first = height
        .checked_add(1)
        .ok_or("boundary successor height overflows")?;
    let schedule = world.consensus_schedule();
    if schedule.tip().and_then(|tip| tip.checked_add(1)) != Some(height)
        || schedule
            .ready(height)
            .map_err(|error| error.to_string())?
            .epoch
            != *current
    {
        return Err("boundary context is not the exact retained prestate authority".into());
    }
    let next_slot = schedule
        .get(next_first)
        .ok_or("boundary successor parameters are absent")?;
    if !matches!(
        next_slot,
        crate::sumeragi::schedule::ScheduledSlot::PendingBoundary { .. }
    ) {
        return Err("boundary successor does not retain the exact application barrier".into());
    }
    let next_params = *next_slot.params();
    let after_next_params = crate::sumeragi::schedule::ChainParamsRecord::from_parameters(
        world.parameters().sumeragi(),
    );
    let source = CheckedElectionView::new(eligibility, policy, original_budget)?;
    let upgrade = crate::state::validator_committee::voting_upgrade(world)
        .map_err(|error| error.map_rejection(BoundaryCaptureError::Invalid))?;
    let completed = world.validator_committee_transitions().get(&next_epoch);
    // The verified B−2 State determines candidate identities and stake.
    // A late readiness change cannot steer activation after disclosure.
    if draw.is_some()
        && (upgrade.is_some()
            || completed
                != eligibility
                    .validator_committee_transitions()
                    .get(&next_epoch))
    {
        return Err("post-freeze committee change or voting upgrade in PQ epoch".into());
    }
    let (last_height, decision, transition_id, generation, committee, beacon) =
        if let Some(transition) = completed {
            if transition.outcome.is_some() {
                return Err("boundary attempt is already terminal".into());
            }
            let preparation = &transition.preparation;
            current.validate_preparation(preparation)?;
            crate::state::validator_committee::check_voting_order(
                upgrade,
                preparation.network_id,
                preparation.selection_epoch,
                preparation.version,
            )?;
            crate::state::validator_committee::validate_readiness_policy(
                current.authorization.beacon,
                transition,
            )?;
            crate::state::validator_committee::verify_progress(world, transition)?;
            // The target must qualify before the draw and keep its custody
            // through the opening. Mandatory slashing may remove that custody
            // at B−1. Cancel that attempt without stalling B or reranking E+2.
            // The foundation binds the first committee. Every accepted
            // handoff keeps those identities until a newer roster protocol.
            let fixed_seats = crate::runtime::catalog::single_rebind::threshold_poll_owner(
                world.runtime_selection(),
            )
            .map_err(|error| error.to_string())?;
            let ready = (!fixed_seats
                || same_poll_seats(&current.committee, &preparation.committee))
                && prepared_committee_ready(&source, transition)
                && (draw.is_none()
                    || prepared_committee_ready(
                        &CheckedElectionView::new(world, policy, original_budget)?,
                        transition,
                    ));
            let id = preparation.transition_id()?;
            if ready && draw.is_some() {
                (
                    preparation.last_height,
                    ValidatorEpochDecisionV1::Activate,
                    id,
                    preparation.authority_generation,
                    preparation.committee.as_slice(),
                    BeaconEpochBindingV1::PqV1,
                )
            } else if ready {
                let credentials = transition
                    .credentials
                    .as_ref()
                    .ok_or("ready committee lost credentials")?;
                let target = world
                    .global_beacon_key_sessions()
                    .get(&credentials.beacon.session_id)
                    .ok_or("ready beacon session is absent")?;
                if target.activated_at_height.is_some() || target.retired_at_height.is_some() {
                    return Err("target beacon session was already consumed".into());
                }
                (
                    preparation.last_height,
                    ValidatorEpochDecisionV1::Activate,
                    id,
                    preparation.authority_generation,
                    preparation.committee.as_slice(),
                    BeaconEpochBindingV1::Installed(credentials.beacon),
                )
            } else {
                (
                    preparation.last_height,
                    ValidatorEpochDecisionV1::RetainAndCancel,
                    id,
                    current.authorization.authority_generation,
                    current.committee.as_slice(),
                    entropy.beacon,
                )
            }
        } else {
            (
                height
                    .checked_add(policy.epoch_length_blocks)
                    .ok_or("retained epoch end overflows")?,
                ValidatorEpochDecisionV1::Retain,
                [0; 32],
                current.authorization.authority_generation,
                current.committee.as_slice(),
                entropy.beacon,
            )
        };
    if decision != ValidatorEpochDecisionV1::Activate {
        #[cfg(all(test, sumeragi_core_mutation = "HC103"))]
        if current.committee.iter().any(|seat| {
            selection_pop(
                source.keys.as_slice(),
                &seat.validator,
                next_first,
                last_height,
            )
            .map_or(true, |proof| proof.is_none())
        }) {
            return Err("retained authority requires fresh incumbent key publications".into());
        }
        if let BeaconEpochBindingV1::Installed(binding) = entropy.beacon {
            let incumbent = world
                .global_beacon_key_sessions()
                .get(&binding.session_id)
                .ok_or("retained beacon is absent")?;
            if !incumbent.is_active_at(next_first) {
                return Err("retained beacon does not cover the next epoch".into());
            }
        }
    }
    let generation_id = if decision == ValidatorEpochDecisionV1::Activate {
        // The canonical model's generation projection owns a roster. Admit that temporary
        // graph in the original pool rather than deep-cloning it outside allocation custody.
        super::owned::generation_id(current.network_id, generation, committee, original_budget)?
    } else {
        // current.validate() already checked this exact original network, number and roster.
        current.authorization.authority_id
    };
    let authorization = ValidatorEpochAuthorizationV1 {
        version: match (decision, completed) {
            (ValidatorEpochDecisionV1::Activate, Some(transition)) => {
                transition.preparation.version
            }
            _ => 1,
        },
        network_id: current.network_id,
        epoch: next_epoch,
        first_height: next_first,
        last_height,
        authority_generation: generation,
        authority_id: generation_id,
        beacon,
        previous_authorization_id: current
            .authorization
            .authorization_id()
            .map_err(|error| error.to_string())?,
        transition_id,
        decision,
    };
    authorization
        .validate_successor(&current.authorization)
        .map_err(|error| error.to_string())?;
    let future_first = last_height
        .checked_add(1)
        .ok_or("future activation overflows")?;
    let future_last = future_first
        .checked_add(policy.epoch_length_blocks - 1)
        .ok_or("future epoch end overflows")?;
    let future_epoch = next_epoch.checked_add(1).ok_or("future epoch overflows")?;
    if world
        .validator_committee_transitions()
        .get(&future_epoch)
        .is_some()
    {
        return Err("future attempt cannot be overwritten or rerolled".into());
    }
    // The E+1 roster has just been decided. On successful handoff it already votes
    // with the target algorithm. Cancellation continues with the unmodified incumbent.
    let preparing = committee
        .first()
        .ok_or("missing preparing committee")?
        .validator
        .public_key()
        .try_algorithm()
        .map_err(|error| error.to_string())?;
    let elected = match upgrade {
        Some(plan) => {
            plan.election_algorithm(current.network_id, current.authorization.epoch, preparing)?
        }
        None => preparing,
    };
    let preparation_version = if elected == preparing {
        1
    } else {
        iroha_data_model::sumeragi::epoch::VOTING_UPGRADE_VERSION
    };
    let future = source.select(
        elected,
        current.network_id,
        current.authorization.epoch,
        entropy.election_seed,
        future_first,
        future_last,
        completed
            .filter(|_| decision == ValidatorEpochDecisionV1::RetainAndCancel)
            .map(|attempt| CancelledPreparation {
                attempt,
                pq: current.authorization.beacon == BeaconEpochBindingV1::PqV1,
                incumbents: &current.committee,
            }),
    )?;
    Ok(Some(BoundaryInputs {
        current,
        selection_anchor,
        authorization,
        committee,
        entropy,
        future: FutureMembers::from_selection(&future)?,
        preparation_version,
        policy: Some(policy),
        future_first,
        future_last,
        next_params,
        after_next_params,
    }))
}
