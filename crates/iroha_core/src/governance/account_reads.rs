//! What one account can read about its own place in Parliament and about its citizenship bond.

use iroha_data_model::{
    account::AccountId,
    governance::{anonymous_ballot::ParliamentBallotParametersV1, types::GovernanceAttemptId},
};
use mv::storage::StorageReadOnly;

use super::parliament::{ParliamentAttemptStateV1, ParliamentMemberViewV1};
use crate::{
    smartcontracts::isi::{
        citizen_referendum::open_referendum_of,
        sorafs_authority::{proposal_deadline, proposal_is_closed},
    },
    state::{WorldReadOnly, WorldView},
};

/// What `member` holds in `attempt`, and what a block at `height` accepts from it.
pub fn parliament_member_view(
    world: &impl WorldReadOnly,
    attempt: &ParliamentAttemptStateV1,
    member: &AccountId,
    height: u64,
) -> ParliamentMemberViewV1 {
    let mut view = attempt.member_view(member, height, |ballot| {
        world.timed_ovn_evidence().get(ballot)
    });
    // A decision hosted for SoraFS ends at its own deadline, and the ledger then stores no
    // transition of the attempt.
    let content = attempt.proposal_content_id();
    let closed = proposal_is_closed(world, content)
        || world
            .sorafs_authority_proposals()
            .get(content.as_bytes())
            .is_some_and(|record| {
                proposal_deadline(&record.proposal).is_none_or(|deadline| height >= deadline)
            });
    if closed {
        view.actions.clear();
    }
    view
}

/// One reason why a citizen's bond cannot be released.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CitizenshipBondBlockerV1 {
    /// The citizen created a referendum that has not closed.
    OpenReferendumProposal(String),
    /// The citizen has a ballot in a referendum that has not closed.
    OpenReferendumBallot(String),
    /// A live Parliament attempt refers to the citizen as a candidate or a member.
    ParliamentAttempt(GovernanceAttemptId),
    /// A live attempt of the anonymous Parliament family does the same.
    AnonymousParliamentAttempt(GovernanceAttemptId),
}

/// Every reason why `UnregisterCitizen` cannot release `member`'s bond in a block at `height`.
///
/// `height` is the next block's. The rows come from the indexes and tables that the instruction
/// reads, less what the start of that block ends: a referendum past its window and a certified
/// Parliament attempt whose enactment is due. The own referendum comes first, then ballots,
/// Parliament attempts and anonymous attempts.
///
/// The start of a block can also end an anonymous attempt. That takes the block's time and
/// pulse, which nobody knows yet, so such an attempt is listed until it has ended.
pub fn citizenship_bond_blockers<'world>(
    world: &'world WorldView<'_>,
    member: &'world AccountId,
    height: u64,
) -> impl Iterator<Item = CitizenshipBondBlockerV1> + 'world {
    let proposal = open_referendum_of(world, member, height)
        .map(|id| CitizenshipBondBlockerV1::OpenReferendumProposal(id.clone()));
    let ballots = world
        .governance_locks()
        .iter()
        .filter(move |(id, locks)| {
            locks.locks.contains_key(member)
                && world
                    .governance_referenda()
                    .get(*id)
                    .is_none_or(|referendum| !referendum.is_closed_at(height))
        })
        .map(|(id, _)| CitizenshipBondBlockerV1::OpenReferendumBallot(id.clone()));
    // An enactment ends its attempt even when its effect fails.
    let enacting = world.parliament_certified_enactments.get(&height);
    // The reference count spares most citizens the scan of the attempts.
    let seats = world
        .parliament_member_reference_counts
        .get(member)
        .is_some_and(|counts| counts.retains_citizenship_bond())
        .then(|| {
            world
                .parliament_attempts()
                .iter()
                .filter(move |(id, attempt)| {
                    attempt.retains_bond_of(member) && enacting.is_none_or(|due| !due.contains(*id))
                })
                .map(|(id, _)| CitizenshipBondBlockerV1::ParliamentAttempt(*id))
        })
        .into_iter()
        .flatten();
    // An index that is too long, or that names no attempt, releases nobody.
    let live = world.parliament_anonymous_due();
    let too_long = live.len() > usize::from(ParliamentBallotParametersV1::MAX_NONTERMINAL_ATTEMPTS);
    let anonymous = live
        .iter()
        .filter(move |(id, _)| {
            too_long
                || world
                    .parliament_anonymous_attempts()
                    .get(id)
                    .is_none_or(|attempt| {
                        attempt.attempt().id != **id || attempt.retains_citizenship_bond(member)
                    })
        })
        .map(|(id, _)| CitizenshipBondBlockerV1::AnonymousParliamentAttempt(*id));
    proposal
        .into_iter()
        .chain(ballots)
        .chain(seats)
        .chain(anonymous)
}

#[cfg(test)]
mod tests;
