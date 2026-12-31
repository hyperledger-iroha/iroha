//! When an economic attempt may open: the order of the three votes, retries, rounds, the 90
//! days of a motion, one open motion per proposer and the slot kept for later stages.
//!
//! [`check_opening`] reads recorded facts only, so admission, execution and restore share it.
//! [`check_proposer`] and [`slot_limit`] depend on what else is open at that moment and run at
//! admission. Restore checks separately that no proposer has two open attempts.

use iroha_data_model::governance::{
    anonymous_ballot::{
        BallotClosureRecordV1, BallotOutcomeV1, checked_anonymous_governance_attempt_id_v1,
    },
    economics::roll::MOTION_WINDOW_MS_V1,
    types::{MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1, ProposalContentId},
};

use super::*;
use crate::governance::parliament_anonymous::AnonymousAttemptRejectionV1;

/// The identity and the clock of an attempt that opens or opened.
#[derive(Clone, Copy)]
pub(super) struct Opening {
    pub(super) sequence: u32,
    pub(super) head: GovernanceExpectedHeadV1,
    pub(super) created_ms: u64,
}

impl Opening {
    pub(super) fn of(attempt: &Attempt) -> Self {
        Self {
            sequence: attempt.attempt().sequence,
            head: attempt.expected_head(),
            created_ms: attempt.qualification().created_at_ms(),
        }
    }
}

/// Whether the vote of all citizens reached a verdict: with ballots from two thirds of the
/// roll a result that does not pass is a no.
fn citizens_decided(attempt: &Attempt, closure: &BallotClosureRecordV1) -> Result<bool, RefusalV1> {
    Ok(closure.accepted_ballots >= roll::ballots_needed(attempt)?)
}

/// Whether the same stage may be tried again after `attempt`. A verdict ends the motion, and
/// so does another motion on the same power that won first. Everything that ended without a
/// verdict may be repeated.
pub(super) fn repeatable(attempt: &Attempt) -> Result<bool, RefusalV1> {
    let assent = attempt
        .economic_proposal()
        .is_some_and(|proposal| matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)));
    match attempt.attempt().status {
        // Its ballots passed and only the effect failed, for want of ballots from two thirds
        // of the roll or of another requirement.
        GovernanceAttemptStatusV1::ExecutionFailed => Ok(true),
        GovernanceAttemptStatusV1::Rejected => match attempt.rejection() {
            Some(AnonymousAttemptRejectionV1::Ballot(closure)) if !assent => {
                Ok(closure.outcome == BallotOutcomeV1::NoQuorum)
            }
            Some(AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(_)) if !assent => {
                Ok(true)
            }
            Some(
                AnonymousAttemptRejectionV1::Ballot(closure)
                | AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(closure),
            ) => citizens_decided(attempt, closure).map(|decided| !decided),
            Some(
                AnonymousAttemptRejectionV1::PublicFinding(_)
                | AnonymousAttemptRejectionV1::SortitionExhausted(_)
                | AnonymousAttemptRejectionV1::RequestLapsed(_),
            ) => Ok(true),
            None => Err(RefusalV1::Evidence),
        },
        _ => Ok(false),
    }
}

/// Attempt `sequence` of exactly `proposal`, if one was ever opened.
pub(super) fn attempt_of<'a>(
    world: &'a impl WorldReadOnly,
    content: ProposalContentId,
    sequence: u32,
) -> Checked<Option<&'a Attempt>> {
    let id = checked_anonymous_governance_attempt_id_v1(content, sequence)
        .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
    Ok(world.parliament_anonymous_attempts().get(&id))
}

pub(super) fn content(proposal: &EconomicProposalV1) -> Checked<ProposalContentId> {
    ProposalContentId::derive_checked_v1(&ProposalKind::EconomicMandate(Box::new(proposal.clone())))
        .map_err(|original| canonical_decode_attempt_error(original, invalid))
}

/// 90 days after `start_ms`.
fn window_end(start_ms: u64) -> Result<u64, RefusalV1> {
    start_ms
        .checked_add(MOTION_WINDOW_MS_V1)
        .ok_or(RefusalV1::Overflow)
}

/// A later stage opens no later than 90 days after the first assembly that passed opened.
pub(super) fn later_stage_in_time(first_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms > window_end(first_ms)? {
        return Err(RefusalV1::Expired);
    }
    Ok(())
}

/// A first assembly is repeated within 90 days of the opening before it. From then on the
/// motion comes back as its next round, which is a different text, and both could be open.
pub(super) fn retry_in_time(before_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms >= window_end(before_ms)? {
        return Err(RefusalV1::Expired);
    }
    Ok(())
}

/// The next round opens no earlier than 90 days after the last opening of the one before, at
/// whichever of its three votes that was.
pub(super) fn round_in_time(last_ms: u64, created_ms: u64) -> Result<(), RefusalV1> {
    if created_ms < window_end(last_ms)? {
        return Err(RefusalV1::Pending);
    }
    Ok(())
}

/// The end of the motion of `proposal`: 90 days after the block that opened the first
/// assembly that passed. `None` at a stage before that.
pub(super) fn motion_end(
    world: &impl WorldReadOnly,
    proposal: &EconomicProposalV1,
) -> Result<Option<u64>, RefusalV1> {
    roll::first_assembly(world, proposal)?
        .map(|first| window_end(first.qualification().created_at_ms()))
        .transpose()
}

/// Whether `opening` was possible at its time: a retry follows a stage without a verdict, a
/// new round comes 90 days after the last opening of the round before, and a later stage
/// follows the receipt of the one before it within 90 days of the first.
pub(super) fn check_opening(
    world: &impl WorldReadOnly,
    proposal: &EconomicProposalV1,
    opening: Opening,
) -> Checked<()> {
    predecessor(world, proposal, opening.head, opening.created_ms).map_err(refused)?;
    let Some(terms) = &proposal.motion.constitution else {
        return Ok(());
    };
    if let Some(first) = roll::first_assembly(world, proposal).map_err(refused)? {
        later_stage_in_time(first.qualification().created_at_ms(), opening.created_ms)
            .map_err(refused)?;
    }
    if let Some(earlier) = opening.sequence.checked_sub(1) {
        let earlier = attempt_of(world, content(proposal)?, earlier)?
            .ok_or_else(|| refused(RefusalV1::Evidence))?;
        if !repeatable(earlier).map_err(refused)? {
            return Err(ExecutionAttemptError::Rejected(invalid(
                "this vote was decided, and only a new round may bring the motion again",
            )));
        }
        if proposal.stage == EconomicStageV1::FirstAssembly {
            retry_in_time(earlier.qualification().created_at_ms(), opening.created_ms)
                .map_err(refused)?;
        }
        return Ok(());
    }
    if proposal.stage != EconomicStageV1::FirstAssembly {
        return Ok(());
    }
    let Some(round) = terms.round.checked_sub(1) else {
        return Ok(());
    };
    let mut before = proposal.clone();
    if let Some(terms) = before.motion.constitution.as_mut() {
        terms.round = round;
    }
    let last = last_opening(world, before)?.ok_or_else(|| refused(RefusalV1::Evidence))?;
    round_in_time(last, opening.created_ms).map_err(refused)
}

/// When the round of `proposal`, a first assembly, last opened an attempt at any of its
/// three votes. Each vote follows the one attempt of the vote before it that passed.
fn last_opening(
    world: &impl WorldReadOnly,
    mut proposal: EconomicProposalV1,
) -> Checked<Option<u64>> {
    let mut last = None;
    loop {
        let vote = content(&proposal)?;
        let mut passed = None;
        for sequence in 0..=MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1 {
            let Some(attempt) = attempt_of(world, vote, sequence)? else {
                break;
            };
            last = last.max(Some(attempt.qualification().created_at_ms()));
            if attempt.attempt().status == GovernanceAttemptStatusV1::Enacted {
                passed = Some(attempt.attempt().id);
            }
        }
        proposal.stage = match (proposal.stage, passed) {
            (EconomicStageV1::FirstAssembly, Some(first)) => EconomicStageV1::SecondAssembly(first),
            (EconomicStageV1::SecondAssembly(_), Some(second)) => {
                EconomicStageV1::CitizenAssent(second)
            }
            _ => return Ok(last),
        };
    }
}

/// Only a citizen opens a motion or its next stage, and only one at a time.
pub(super) fn check_proposer(
    world: &impl WorldReadOnly,
    proposer: &AccountId,
    eligible: &[AccountId],
) -> Checked<()> {
    if eligible.binary_search(proposer).is_err() {
        return Err(ExecutionAttemptError::Rejected(invalid(
            "only a citizen with the required bond can open an economic motion",
        )));
    }
    let attempts = world.parliament_anonymous_attempts();
    if world.parliament_anonymous_due().iter().any(|(id, _)| {
        attempts
            .get(id)
            .and_then(Attempt::economic_proposal)
            .is_some_and(|open| &open.motion.proposer == proposer)
    }) {
        return Err(ExecutionAttemptError::Rejected(invalid(
            "this proposer already has an open economic motion",
        )));
    }
    Ok(())
}

/// How many attempts may be open when one of `proposal` opens, of the configured `limit`. A
/// new motion leaves the last slot to the later stages of motions under way. A limit of one
/// leaves nothing to keep.
pub(crate) fn slot_limit(proposal: &ProposalKind, limit: usize) -> usize {
    match proposal {
        ProposalKind::EconomicMandate(proposal)
            if matches!(
                proposal.stage,
                EconomicStageV1::Ordinary | EconomicStageV1::FirstAssembly
            ) =>
        {
            limit.saturating_sub(1).max(1)
        }
        _ => limit,
    }
}
