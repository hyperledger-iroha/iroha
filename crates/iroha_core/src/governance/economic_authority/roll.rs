//! The voter roll of a constitutional motion.
//!
//! The network takes it once: it is the candidate list of the first draw that any attempt of
//! the first assembly requested, which State keeps. No motion names it. Later draws of the
//! same motion, a repeated first assembly included, invite only people on it, and the vote of
//! all citizens is measured against its size.
//!
//! [`check_retained`] repeats on the records what the draw requests enforced. Two facts are
//! live only: when someone on the roll registered, because leaving deletes that row, and who
//! has a bond at a later draw. The number of citizens that the vote of all citizens needs is
//! kept with its first draw.

use iroha_data_model::governance::{
    economics::roll::{RollErrorV1, RollSizeV1},
    types::ProposalContentId,
};

use super::*;
use crate::governance::parliament_anonymous::AnonymousParliamentErrorV1;

/// A refused roll or body size, with the reason in words.
fn unfit(error: RollErrorV1) -> ExecutionAttemptError<Error> {
    ExecutionAttemptError::Rejected(invalid(error))
}

/// The first assembly of the motion of `proposal`, or `None` at a stage before it.
pub(super) fn first_assembly<'a>(
    world: &'a impl WorldReadOnly,
    proposal: &EconomicProposalV1,
) -> Result<Option<&'a Attempt>, RefusalV1> {
    let attempts = world.parliament_anonymous_attempts();
    let first = match proposal.stage {
        EconomicStageV1::Ordinary | EconomicStageV1::FirstAssembly => return Ok(None),
        EconomicStageV1::SecondAssembly(first) => first,
        EconomicStageV1::CitizenAssent(second) => {
            let second = attempts.get(&second).ok_or(RefusalV1::Evidence)?;
            match second.economic_proposal().map(|earlier| earlier.stage) {
                Some(EconomicStageV1::SecondAssembly(first)) => first,
                _ => return Err(RefusalV1::Unauthorized),
            }
        }
    };
    attempts.get(&first).map(Some).ok_or(RefusalV1::Evidence)
}

/// The roll that the first assemblies up to `sequence` of the motion `content` took, in
/// account order: the candidates of the first draw request of the earliest one that had any.
/// An attempt that ended without a request took none. `own` is the attempt at `sequence`,
/// which the World may hold in an earlier state or not at all.
fn taken<'a>(
    world: &'a impl WorldReadOnly,
    content: ProposalContentId,
    sequence: u32,
    own: Option<&'a Attempt>,
) -> Checked<Option<&'a [AccountId]>> {
    let roll = |attempt: &'a Attempt| {
        attempt
            .generations()
            .first()
            .map(|generation| generation.candidates())
    };
    for earlier in 0..sequence {
        let attempt = lineage::attempt_of(world, content, earlier)?
            .ok_or_else(|| refused(RefusalV1::Evidence))?;
        if let Some(roll) = roll(attempt) {
            return Ok(Some(roll));
        }
    }
    Ok(own.and_then(roll))
}

/// [`taken`] up to and including `first`, an attempt of the first assembly.
fn roll_of<'a>(
    world: &'a impl WorldReadOnly,
    first: &'a Attempt,
) -> Checked<Option<&'a [AccountId]>> {
    let attempt = first.attempt();
    taken(
        world,
        attempt.proposal_content_id,
        attempt.sequence,
        Some(first),
    )
}

/// Everyone who sat in any body of an assembly.
fn assembly(attempt: &Attempt) -> BTreeSet<&AccountId> {
    PARLIAMENT_BODIES_V1
        .into_iter()
        .filter_map(|body| attempt.body(body))
        .flat_map(|state| state.seats().iter().map(|seat| &seat.member))
        .collect()
}

/// Who the next draw of an attempt may invite.
pub(crate) struct Voters {
    /// People this draw may invite, in account order.
    pub(crate) invited: Vec<AccountId>,
    /// Everyone eligible now with the same exclusions, on the roll or not.
    eligible: usize,
    /// Whether the invited people become the roll of the motion.
    take_roll: bool,
}

/// Apply the exclusions and the roll of `proposal` to the citizens `eligible` now.
///
/// # Errors
/// A deferral of this node, which decides nothing. A missing earlier assembly is refused.
/// Admission and restore admit no attempt without it.
pub(crate) fn voters(
    world: &impl WorldReadOnly,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
    mut eligible: Vec<AccountId>,
) -> Checked<Voters> {
    eligible.retain(|account| proposal.motion.recusals.binary_search(account).is_err());
    let count = eligible.len();
    let mut take_roll = false;
    match first_assembly(world, proposal).map_err(refused)? {
        None if proposal.stage == EconomicStageV1::Ordinary => {}
        None => match roll_of(world, attempt)? {
            Some(roll) => eligible.retain(|account| roll.binary_search(account).is_ok()),
            None => {
                take_roll = true;
                // Registering during the review of the motion comes too late for it.
                let started = attempt
                    .qualification()
                    .started()
                    .map_or(0, |anchor| anchor.height);
                eligible.retain(|account| {
                    world
                        .citizens()
                        .get(account)
                        .is_some_and(|bond| bond.bonded_height < started)
                });
            }
        },
        Some(first) => {
            let roll = roll_of(world, first)?.ok_or_else(|| refused(RefusalV1::Evidence))?;
            let seated = if matches!(proposal.stage, EconomicStageV1::SecondAssembly(_)) {
                assembly(first)
            } else {
                BTreeSet::new()
            };
            eligible
                .retain(|account| roll.binary_search(account).is_ok() && !seated.contains(account));
        }
    }
    Ok(Voters {
        invited: eligible,
        eligible: count,
        take_roll,
    })
}

/// Who may join the Confirmation Jury that a narrow result of the stored attempt `id` calls.
/// The vote of all citizens has none: every citizen was already asked.
///
/// # Errors
/// As [`voters`].
pub(crate) fn confirmation_voters(
    world: &impl WorldReadOnly,
    id: &GovernanceAttemptId,
    eligible: Vec<AccountId>,
) -> Checked<Vec<AccountId>> {
    let attempt = world
        .parliament_anonymous_attempts()
        .get(id)
        .ok_or_else(|| refused(RefusalV1::Evidence))?;
    match attempt.economic_proposal() {
        None => Ok(eligible),
        Some(proposal) if matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) => {
            Ok(Vec::new())
        }
        Some(proposal) => voters(world, attempt, proposal, eligible).map(|voters| voters.invited),
    }
}

/// Register the first draw of an economic attempt among its [`voters`]: the first assembly
/// takes the roll here and gets its sizes. A repeated one and each later stage check that
/// enough of the roll is left.
///
/// # Errors
/// [`AnonymousParliamentErrorV1::Roll`] with the reason, and as the reducer's registration.
pub(crate) fn register_first_draw(
    attempt: &mut Attempt,
    proposal: &EconomicProposalV1,
    height: u64,
    now_ms: u64,
    network_id: &NetworkId,
    voters: Voters,
) -> Result<(), AnonymousParliamentErrorV1> {
    attempt.ensure_first_request()?;
    let Voters {
        invited,
        eligible,
        take_roll,
    } = voters;
    match proposal.stage {
        EconomicStageV1::Ordinary => {}
        EconomicStageV1::FirstAssembly if take_roll => {
            attempt.fit_assembly_to_roll(RollSizeV1::new(invited.len())?)?;
        }
        EconomicStageV1::FirstAssembly | EconomicStageV1::SecondAssembly(_) => {
            check_left(attempt.policy(), invited.len())?;
        }
        EconomicStageV1::CitizenAssent(_) => {
            return attempt
                .register_assent_sortition(network_id, height, now_ms, invited, eligible)
                .map(|_| ());
        }
    }
    let id = attempt.attempt().id;
    attempt
        .register_initial_sortition(id, network_id, height, now_ms, invited)
        .map(|_| ())
}

/// An assembly on a roll taken before needs as many people as it may seat.
fn check_left(policy: &FrozenParliamentAttemptPolicyV1, present: usize) -> Result<(), RollErrorV1> {
    let needed = RollSizeV1::seated_people(policy)?;
    if present < usize::from(needed) {
        return Err(RollErrorV1::TooFewLeft { present, needed });
    }
    Ok(())
}

/// Fit the sizes of an attempt that opens now. A first assembly without a roll gets its own
/// at its first draw request. Until then this only refuses a motion that nobody could vote on.
pub(super) fn fit_opening(
    world: &impl WorldReadOnly,
    proposal: &EconomicProposalV1,
    sequence: u32,
    eligible: &[AccountId],
    policy: &mut FrozenParliamentAttemptPolicyV1,
) -> Checked<()> {
    if proposal.motion.constitution.is_none() {
        return Ok(());
    }
    let roll = match first_assembly(world, proposal).map_err(refused)? {
        None => {
            let content = lineage::content(proposal)?;
            taken(world, content, sequence, None)?
        }
        Some(first) => Some(roll_of(world, first)?.ok_or_else(|| refused(RefusalV1::Evidence))?),
    };
    match roll {
        None => {
            let citizens = eligible
                .iter()
                .filter(|account| proposal.motion.recusals.binary_search(account).is_err())
                .count();
            let roll = RollSizeV1::new(citizens).map_err(unfit)?;
            roll.fit_assembly(&mut policy.clone()).map_err(unfit)
        }
        Some(roll) => fit(proposal.stage, roll, policy),
    }
}

fn fit(
    stage: EconomicStageV1,
    roll: &[AccountId],
    policy: &mut FrozenParliamentAttemptPolicyV1,
) -> Checked<()> {
    let roll = RollSizeV1::new(roll.len()).map_err(unfit)?;
    if matches!(stage, EconomicStageV1::CitizenAssent(_)) {
        roll.fit_assent(policy)
    } else {
        roll.fit_assembly(policy)
    }
    .map_err(unfit)
}

/// Repeat on the records of an attempt what its draw requests enforced: nobody excluded was
/// ever a candidate, nobody outside the roll, nobody seated before, and the sizes are the
/// ones the roll gives.
pub(super) fn check_retained(
    world: &impl WorldReadOnly,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
) -> Checked<()> {
    // An invalid invitation pool can influence the draw even if nobody ineligible ultimately
    // took a seat. Check every retained snapshot, including retries and Confirmation.
    let candidates = || {
        attempt
            .generations()
            .iter()
            .flat_map(|generation| generation.candidates())
    };
    if candidates().any(|account| proposal.motion.recusals.binary_search(account).is_ok()) {
        return Err(refused(RefusalV1::Conflict));
    }
    if proposal.motion.constitution.is_none() {
        return Ok(());
    }
    let first = first_assembly(world, proposal).map_err(refused)?;
    let Some(roll) = roll_of(world, first.unwrap_or(attempt))? else {
        // The first assembly before its first draw request.
        return if first.is_none() {
            Ok(())
        } else {
            Err(refused(RefusalV1::Evidence))
        };
    };
    let mut fitted = attempt.policy().clone();
    fit(proposal.stage, roll, &mut fitted)?;
    if &fitted != attempt.policy() {
        return Err(refused(RefusalV1::Capacity));
    }
    let second = matches!(proposal.stage, EconomicStageV1::SecondAssembly(_));
    let seated = first.filter(|_| second).map(assembly).unwrap_or_default();
    if candidates().any(|account| roll.binary_search(account).is_err() || seated.contains(account))
    {
        return Err(refused(RefusalV1::Conflict));
    }
    if !matches!(proposal.stage, EconomicStageV1::CitizenAssent(_))
        && let Some(initial) = attempt.generations().first()
    {
        check_left(attempt.policy(), initial.candidates().len()).map_err(unfit)?;
    }
    if matches!(proposal.stage, EconomicStageV1::CitizenAssent(_))
        && attempt
            .generations()
            .iter()
            .flat_map(|generation| generation.elections())
            .any(|election| election.body() == ParliamentBody::ConfirmationJury)
    {
        return Err(refused(RefusalV1::Conflict));
    }
    Ok(())
}

/// The ballots a vote of all citizens needs. Its Policy Jury has one seat per person of the
/// roll, whether or not they took it.
pub(super) fn ballots_needed(attempt: &Attempt) -> Result<u32, RefusalV1> {
    let seats = attempt
        .policy()
        .required_body(ParliamentBody::PolicyJury)
        .ok_or(RefusalV1::Evidence)?
        .target_seats;
    RollSizeV1::new(usize::from(seats))
        .map(|roll| u32::from(roll.two_thirds()))
        .map_err(|_| RefusalV1::Capacity)
}
