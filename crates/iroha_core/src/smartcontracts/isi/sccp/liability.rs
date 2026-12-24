//! SCCP L3 stake-release gates over original generation and closed offence custody.
//!
//! These read-only guards add to native tenure and unbond-delay checks. They do not
//! authenticate or publish evidence. Pending SCCP generations must remain retained until
//! their penalties apply (§4.11); pruning uses the same exact recorded-offence join.

use super::{original_read::OriginalRead, store};
use crate::state::{
    WorldReadOnly,
    sccp_forgery_custody::{ForgeryStorageError, OffenceKey},
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    block::consensus::{EvidencePenaltyStatus, EvidenceScope, RecordedEvidenceV1},
    nexus::{PublicLaneUnbonding, PublicLaneValidatorRecord},
    sccp::generation::SccpGenerationMemberV1,
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::{cmpext::MinMaxExt, impl_as_dyn_key};
use mv::storage::StorageReadOnly as _;

/// Borrowed prefix for a single generation in the permanent offence index.
/// Its ordering on real keys is exactly the canonical (generation, lane, account).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OffenceOrder<'a>(u64, MinMaxExt<(LaneId, &'a AccountId)>);

impl AsOffenceOrder for OffenceKey {
    fn as_key(&self) -> OffenceOrder<'_> {
        OffenceOrder(self.generation(), MinMaxExt::Value((self.1, &self.2)))
    }
}
impl_as_dyn_key! {
    target: OffenceKey,
    key: OffenceOrder<'_>,
    trait: AsOffenceOrder
}

/// Seek only the at most 31 permanent entries for one generation. Neither the
/// retained account graph nor the original offence key needs to be cloned.
pub(super) fn generation_offences(
    world: &(impl WorldReadOnly + ?Sized),
    generation: u64,
) -> impl Iterator<Item = (&OffenceKey, &[u8; 32])> {
    use std::ops::Bound::Excluded;
    let lo: &dyn AsOffenceOrder = &OffenceOrder(generation, MinMaxExt::Min);
    let hi: &dyn AsOffenceOrder = &OffenceOrder(generation, MinMaxExt::Max);
    world
        .sccp_forgery_offences()
        .range::<dyn AsOffenceOrder>((Excluded(lo), Excluded(hi)))
}

/// Exclude lots which a prior recorded SCCP penalty can still spend. The union
/// of such prefixes ends at the latest pending cut for that exact registration.
/// Only retained generations can have a pending penalty, even after their
/// liability window ends or all deployments have moved above their generation.
/// Keep one slot per priced member, irrespective of the number of past offenders.
pub(super) fn prior_pending_cuts<E>(
    world: &(impl WorldReadOnly + ?Sized),
    generation: u64,
    members: &[Option<SccpGenerationMemberV1>],
    mut check: impl FnMut() -> Result<(), E>,
    unavailable: impl Fn() -> E,
) -> Result<[u64; 31], E> {
    let mut cuts = [0; 31];
    let Some(last) = store::forgery_max_generation(world) else {
        return Ok(cuts);
    };
    let last = last.min(generation.saturating_sub(1));
    for (id, prior) in store::committee_generations::range(world, ..=last) {
        check()?;
        if *id != prior.generation || prior.members.len() > cuts.len() {
            return Err(unavailable());
        }
        for (n, (key, evidence_id)) in generation_offences(world, *id).enumerate() {
            if n >= prior.members.len() {
                return Err(unavailable());
            }
            let original = prior
                .members
                .iter()
                .flatten()
                .find(|member| member.lane_id == key.1 && member.validator == key.2)
                .ok_or_else(&unavailable)?;
            let Some(index) = members
                .iter()
                .position(|member| member.as_ref() == Some(original))
            else {
                continue;
            };
            if offence_pending(
                world,
                prior,
                original.lane_id,
                &original.validator,
                original.activation_height,
                evidence_id,
            )
            .map_err(|_| unavailable())?
            {
                let cut = cuts.get_mut(index).ok_or_else(&unavailable)?;
                *cut = (*cut).max(prior.start_height);
            }
        }
    }
    Ok(cuts)
}

/// Deterministic reasons L3 retains the original validator registration or its stake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseBlocker {
    /// An original generation remains liable for the stake being released.
    LiabilityActive,
    /// An exact recorded SCCP offence still awaits its penalty.
    PenaltyPending,
}

/// Inspect at most the retained generations, using their exact captured registration.
///
/// `parent` supplies generation membership/current generation/destination clearance.
/// `current` supplies the block-start liability clock and pending penalty disposition.
/// A registration-wide check passes `None`. For an unbond only generations backed
/// by the remaining lots can hold it, including while a penalty awaits application.
/// The original caller pool funds each temporary canonical query key before any account
/// graph copy. No permanent evidence-history scan or present-day peer-key lookup occurs.
///
/// # Errors
/// Preserves original key-copy resource refusals. Inconsistent offence-to-record joins
/// refuse as source invariants; they are never interpreted as absence or applied penalties.
pub fn release_blocker<'a>(
    parent: impl OriginalRead<'a> + 'a,
    current: &(impl WorldReadOnly + ?Sized),
    validator: &PublicLaneValidatorRecord,
    pending: Option<&PublicLaneUnbonding>,
    budget: &AllocationBudget,
) -> Result<Option<ReleaseBlocker>, ForgeryStorageError> {
    // All lots in a request share one inclusive end. When a prior slash consumes
    // its oldest lot, the next surviving start becomes the request's lower bound.
    let window = if let Some(pending) = pending {
        pending
            .validate_lots()
            .map_err(|_| ForgeryStorageError::Invalid)?;
        let (&first, _) = pending
            .lots
            .first_key_value()
            .ok_or(ForgeryStorageError::Invalid)?;
        if first < validator.activation_height
            || pending.slashable_through_height == 0
            || pending.liability_release_height < pending.slashable_through_height
        {
            return Err(ForgeryStorageError::Invalid);
        }
        first..=pending.slashable_through_height
    } else {
        0..=u64::MAX
    };
    scan_stake_cuts(parent, current, validator, window, budget, |_| true)
}

/// Visit only the original, still-liable or pending generation starts that
/// intersect the requested heights. A withdrawal stops at the first blocker.
/// Compaction can retain earlier starts and continue until no pair remains.
///
/// # Errors
/// Propagates any original allocation refusal or inconsistent offence record.
pub(crate) fn scan_stake_cuts<'a>(
    parent: impl OriginalRead<'a> + 'a,
    current: &(impl WorldReadOnly + ?Sized),
    validator: &PublicLaneValidatorRecord,
    window: std::ops::RangeInclusive<u64>,
    budget: &AllocationBudget,
    mut stop_at: impl FnMut(u64) -> bool,
) -> Result<Option<ReleaseBlocker>, ForgeryStorageError> {
    let current_generation = parent.committee_current();
    let clock = *store::liability_clock::get(current);
    for (generation, record) in parent.generations() {
        if !record.members.iter().flatten().any(|member| {
            member.lane_id == validator.lane_id
                && member.validator == validator.validator
                && member.activation_height == validator.activation_height
        }) {
            continue;
        }
        // Construction and restore validated the immutable keys. A withdrawal must not
        // validate them again for every generation it was a member of.
        if *generation != record.generation {
            return Err(ForgeryStorageError::Invalid);
        }
        if !window.contains(&record.start_height) {
            continue;
        }
        let blocker = if !cfg!(all(test, sumeragi_core_mutation = "HC320"))
            && record.is_liable(current_generation, clock)
        {
            ReleaseBlocker::LiabilityActive
        } else if !cfg!(all(test, sumeragi_core_mutation = "HC321"))
            && member_has_pending_penalty(
                current,
                record,
                validator.lane_id,
                &validator.validator,
                validator.activation_height,
                budget,
            )?
        {
            ReleaseBlocker::PenaltyPending
        } else {
            continue;
        };
        if stop_at(record.start_height) {
            return Ok(Some(blocker));
        }
    }
    Ok(None)
}

/// Probe only this generation's captured members, never permanent evidence history.
/// Missing or substituted offence joins and original allocation refusals remain errors.
pub fn generation_has_pending_penalty(
    current: &(impl WorldReadOnly + ?Sized),
    record: &super::generation_record::RetainedSccpGeneration,
    budget: &AllocationBudget,
) -> Result<bool, ForgeryStorageError> {
    for member in record.members.iter().flatten() {
        if member_has_pending_penalty(
            current,
            record,
            member.lane_id,
            &member.validator,
            member.activation_height,
            budget,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn member_has_pending_penalty(
    current: &(impl WorldReadOnly + ?Sized),
    record: &super::generation_record::RetainedSccpGeneration,
    lane_id: iroha_model_base::topology::LaneId,
    validator: &iroha_data_model::account::AccountId,
    activation_height: u64,
    budget: &AllocationBudget,
) -> Result<bool, ForgeryStorageError> {
    let key = OffenceKey::try_copy(record.generation, lane_id, validator, budget)?;
    let Some(evidence_id) = store::forgery_offences::get(current, &key) else {
        return Ok(false);
    };
    offence_pending(
        current,
        record,
        lane_id,
        validator,
        activation_height,
        evidence_id,
    )
}

fn offence_pending(
    current: &(impl WorldReadOnly + ?Sized),
    record: &super::generation_record::RetainedSccpGeneration,
    lane_id: LaneId,
    validator: &AccountId,
    activation_height: u64,
    evidence_id: &[u8; 32],
) -> Result<bool, ForgeryStorageError> {
    let retained = current
        .consensus_evidence()
        .get(&Hash::prehashed(*evidence_id))
        .ok_or(ForgeryStorageError::Invalid)?;
    let RecordedEvidenceV1::SccpForgery(forgery) = &retained.evidence else {
        return Err(ForgeryStorageError::Invalid);
    };
    if retained.sccp_evidence_id() != Some(*evidence_id)
        || retained.attribution.scope
            != (EvidenceScope::SccpGeneration {
                generation: record.generation,
            })
        || retained.attribution.height != record.start_height
        || retained.attribution.authority_generation != record.committee_root
        || forgery.generation != record.generation
        || forgery.start_height != record.start_height
        || !forgery.offenders.iter().any(|offender| {
            offender.lane_id == lane_id
                && offender.validator == *validator
                && offender.activation_height == activation_height
                && usize::try_from(offender.signer)
                    .ok()
                    .and_then(|index| record.members.get(index))
                    .and_then(Option::as_ref)
                    .is_some_and(|member| {
                        member.lane_id == lane_id
                            && member.validator == *validator
                            && member.activation_height == activation_height
                    })
        })
    {
        return Err(ForgeryStorageError::Invalid);
    }
    Ok(retained.penalty_status == EvidencePenaltyStatus::Pending)
}

#[cfg(test)]
pub(super) mod tests;
