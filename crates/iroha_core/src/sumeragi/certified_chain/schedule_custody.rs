//! Backing that survives a native proof decoder stage.
//!
//! Only validated, canonical source projections enter this inventory. A stage
//! still pays for the complete result and all of its transient validation.
//! The workspace prepays this inventory separately for the entire read.

use super::{
    ChainReadError, ExecutionAttemptError, ValidatorEpochContextV1, query_reader,
    retained_query_authority,
    schedule::{ConsensusSchedule, ScheduleOutcome, ScheduledSlot},
};
use iroha_primitives::numeric::MAX_MANTISSA_BYTES;

const PREFIX_SLOTS: usize = 3;

fn prefix_slot_bytes() -> Option<usize> {
    query_reader::vector_capacity_series(PREFIX_SLOTS)?
        .checked_mul(std::mem::size_of::<ScheduledSlot>())
}

/// One genesis committee, the target and a gap, and the old and new
/// three-slot prefixes. This also covers the reverse walk's two outcomes.
pub(super) fn retained_schedule_bytes() -> Option<usize> {
    let committee = query_reader::maximum_committee_bytes()?;
    let prefix = committee
        .checked_mul(PREFIX_SLOTS)?
        .checked_add(prefix_slot_bytes()?)?;
    committee
        .checked_add(prefix.checked_mul(2)?)?
        .checked_add(outcome_bytes()?.checked_mul(2)?)
}

/// One outcome can carry current, two Ready slots, boundary.next and
/// boundary.preparation. Only the latter has two election bond quantities.
/// Canonical BigInt decoding materializes exactly the native digits of
/// each bounded magnitude. Reserve their maximum even when stored inline.
pub(super) fn outcome_bytes() -> Option<usize> {
    query_reader::maximum_committee_bytes()?
        .checked_mul(5)?
        .checked_add(MAX_MANTISSA_BYTES.checked_mul(2)?)
}

type Check = Result<(), ExecutionAttemptError<ChainReadError>>;

fn require(fits: bool) -> Check {
    if fits {
        Ok(())
    } else {
        Err(ExecutionAttemptError::Deferred(
            retained_query_authority::invariant(),
        ))
    }
}

fn check_committee(actual: Option<usize>) -> Check {
    require(
        actual
            .zip(query_reader::maximum_committee_bytes())
            .is_some_and(|(bytes, maximum)| bytes <= maximum),
    )
}

pub(super) fn check_epoch(epoch: &ValidatorEpochContextV1) -> Check {
    check_committee(query_reader::epoch_owned_bytes(epoch))
}

fn check_slot(slot: &ScheduledSlot) -> Check {
    match slot {
        ScheduledSlot::Ready(config) => check_epoch(&config.epoch),
        ScheduledSlot::PendingBoundary { .. } => Ok(()),
    }
}

pub(super) fn check_prefix(schedule: &ConsensusSchedule) -> Check {
    require(
        schedule.entries().len() <= PREFIX_SLOTS
            && prefix_slot_bytes().is_some_and(|max| schedule.retained_slot_bytes() <= max),
    )?;
    schedule.entries().iter().try_for_each(check_slot)
}

pub(super) fn check_outcome(outcome: &ScheduleOutcome) -> Check {
    let ScheduleOutcome {
        height: _,
        current,
        next,
        after_next,
        boundary,
    } = outcome;
    check_epoch(current)?;
    check_slot(next)?;
    check_slot(after_next)?;
    if let Some(boundary) = boundary {
        check_epoch(&boundary.next)?;
        if let Some(preparation) = &boundary.preparation {
            check_committee(query_reader::committee_owned_bytes(&preparation.committee))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committee_backing_accepts_the_limit_and_refuses_overflow() {
        let maximum = query_reader::maximum_committee_bytes().unwrap();
        check_committee(Some(maximum)).unwrap();
        assert!(check_committee(None).is_err());
        assert!(check_committee(Some(maximum + 1)).is_err());
    }
}
