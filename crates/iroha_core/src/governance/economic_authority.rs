//! Procedure for SORA Parliament economic authority.
//!
//! A first or second assembly has a G3 receipt but cannot change a facility. Each
//! subsequent attempt names an earlier receipt on exactly the same text and head.
//! Citizen assent uses a separate anonymous attempt with every eligible account
//! seated. If the electorate exceeds the anonymous ballot bound or anyone is
//! missing at seal, there is no mandate. A standalone referendum is never read.
//! All monetary effects remain closed without the independently qualified release.

use std::collections::BTreeSet;

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousBodyResultV1, FrozenParliamentAttemptPolicyV1, ParliamentBallotPurposeV1,
        },
        economics::{
            MandateV1, RefusalV1,
            authority::{
                ConstitutionalTermsV1, ECONOMIC_REVIEW_BODIES_V1, EconomicActionV1,
                EconomicProposalV1, EconomicStageV1,
            },
        },
        types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, GovernanceExpectedHeadV1,
            PARLIAMENT_BODIES_V1, ParliamentBody, ProposalKind, RiskTierV1,
        },
    },
    isi::error::InstructionExecutionError as Error,
    runtime::lifecycle::ChangeSetStatusV1,
};
use mv::storage::StorageReadOnly;

use super::parliament_anonymous::{AnonymousParliamentAttemptStateV1 as Attempt, qualification};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    smartcontracts::isi::producer_finance,
    state::{
        StateReadOnly, StateTransaction, WorldReadOnly,
        parliament_anonymous_tables::eligible_citizens,
    },
};

type Checked<T> = Result<T, ExecutionAttemptError<Error>>;

/// Capability created only after final-stage approval, qualification and activation checks.
pub(crate) struct ApprovedMandate<'a> {
    authorization: &'a iroha_data_model::governance::economics::AuthorizationV1,
    mandate: &'a MandateV1,
}

impl<'a> ApprovedMandate<'a> {
    /// Consume the approval for exactly the validated authorization and terms.
    pub(crate) fn parts(
        self,
    ) -> (
        &'a iroha_data_model::governance::economics::AuthorizationV1,
        &'a MandateV1,
    ) {
        (self.authorization, self.mandate)
    }
}

fn invalid(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("economic authority: {reason}").into())
}

fn refused(reason: RefusalV1) -> ExecutionAttemptError<Error> {
    ExecutionAttemptError::Rejected(invalid(format_args!("{reason:?}")))
}

/// The sole accepted production purpose. A deployment's bootstrap only concerns runtime upgrades.
pub(crate) fn qualified(purpose: &ParliamentBallotPurposeV1) -> bool {
    matches!(purpose, ParliamentBallotPurposeV1::Qualified(_))
        && purpose.require_production().is_ok()
        && qualification::qualified_record().is_some()
}

/// Predecessor and version must already match on admission. The ordinary G3 owner independently
/// detects a winning competing motion between admission and execution.
fn head_matches(head: GovernanceExpectedHeadV1, terms: &MandateV1) -> bool {
    match head {
        GovernanceExpectedHeadV1::Absent(_) => terms.predecessor.is_none() && terms.sequence == 1,
        GovernanceExpectedHeadV1::Present(row) => {
            terms.predecessor == Some(row.head_root)
                && row.version.checked_add(1) == Some(terms.sequence)
        }
    }
}

fn previous_stage(
    current: &EconomicProposalV1,
    previous: &EconomicProposalV1,
    previous_ms: u64,
    created_ms: u64,
) -> Result<(), RefusalV1> {
    let terms = current
        .motion
        .constitution
        .as_ref()
        .ok_or(RefusalV1::Evidence)?;
    if previous.motion != current.motion {
        return Err(RefusalV1::Stale);
    }
    let gap = match (current.stage, previous.stage) {
        (EconomicStageV1::SecondAssembly(_), EconomicStageV1::FirstAssembly) => terms.interval_ms,
        (EconomicStageV1::CitizenAssent(_), EconomicStageV1::SecondAssembly(_)) => terms.notice_ms,
        _ => return Err(RefusalV1::Unauthorized),
    };
    if created_ms < previous_ms.checked_add(gap).ok_or(RefusalV1::Overflow)? {
        return Err(RefusalV1::Pending);
    }
    Ok(())
}

/// A constant number of exact lookups, independent of the number of retired proposals.
/// Restore checks each predecessor's own link and G3 receipt independently.
fn predecessor<'a>(
    world: &'a impl WorldReadOnly,
    proposal: &EconomicProposalV1,
    head: GovernanceExpectedHeadV1,
    created_ms: u64,
) -> Result<Option<&'a Attempt>, RefusalV1> {
    let id = match proposal.stage {
        EconomicStageV1::FirstAssembly | EconomicStageV1::Ordinary => return Ok(None),
        EconomicStageV1::SecondAssembly(id) | EconomicStageV1::CitizenAssent(id) => id,
    };
    let previous = world
        .parliament_anonymous_attempts()
        .get(&id)
        .ok_or(RefusalV1::Evidence)?;
    let receipt = world
        .parliament_anonymous_runtime_enactments()
        .get(&id)
        .ok_or(RefusalV1::Evidence)?;
    let ProposalKind::EconomicMandate(earlier) = previous.proposal() else {
        return Err(RefusalV1::Unauthorized);
    };
    if previous.attempt().id != id
        || receipt.governance_attempt_id != id
        || previous.attempt().status != GovernanceAttemptStatusV1::Enacted
        || receipt.status != GovernanceAttemptStatusV1::Enacted
        || !qualified(previous.purpose())
        || previous.expected_head() != head
    {
        return Err(RefusalV1::Unauthorized);
    }
    previous_stage(proposal, earlier, receipt.anchor.timestamp_ms, created_ms)?;
    Ok(Some(previous))
}

fn assembly(attempt: &Attempt) -> BTreeSet<&AccountId> {
    PARLIAMENT_BODIES_V1
        .into_iter()
        .filter_map(|body| attempt.body(body))
        .flat_map(|state| state.seats().iter().map(|seat| &seat.member))
        .collect()
}

/// Exclude every disclosed party before inviting anyone. A second assembly excludes every
/// member of the first one, including public bodies and any contingent confirmation seats.
pub(crate) fn filter_candidates(
    world: &impl WorldReadOnly,
    proposal: &EconomicProposalV1,
    candidates: &mut Vec<AccountId>,
) {
    candidates.retain(|id| proposal.motion.recusals.binary_search(id).is_err());
    if let EconomicStageV1::SecondAssembly(id) = proposal.stage {
        let Some(first) = world.parliament_anonymous_attempts().get(&id) else {
            candidates.clear();
            return;
        };
        let excluded = assembly(first);
        candidates.retain(|id| !excluded.contains(id));
    }
}

fn check_electorate(constitution: &ConstitutionalTermsV1, citizens: &[AccountId]) -> Checked<u16> {
    if !(3..=1000).contains(&citizens.len()) {
        return Err(refused(RefusalV1::Capacity));
    }
    if ConstitutionalTermsV1::electorate_digest(citizens)
        .map_err(|original| canonical_decode_attempt_error(original, invalid))?
        != constitution.electorate
    {
        return Err(refused(RefusalV1::Stale));
    }
    u16::try_from(citizens.len()).map_err(|_| refused(RefusalV1::Capacity))
}

/// Freeze the complete constitutional electorate before invitations, against the actual eligible
/// registry. On assent, only the complete electorate may seal. The ordinary Policy and Confirmation
/// thresholds still apply. A narrow assent that cannot form a fresh confirmation therefore fails.
pub(crate) fn admit(
    state: &StateTransaction<'_, '_>,
    proposal: &EconomicProposalV1,
    purpose: &ParliamentBallotPurposeV1,
    head: GovernanceExpectedHeadV1,
    created_ms: u64,
    policy: &mut FrozenParliamentAttemptPolicyV1,
) -> Checked<()> {
    crate::runtime::change_set::anonymous::require_global(state)?;
    if !qualified(purpose) || !producer_finance::installed(state.world.runtime_selection()) {
        return Err(refused(RefusalV1::Unauthorized));
    }
    let mandate = proposal
        .checked_mandate()
        .map_err(|e| canonical_decode_attempt_error(e, invalid))?;
    if &mandate.root != state.network_id().as_bytes() || !head_matches(head, &mandate) {
        return Err(refused(RefusalV1::Stale));
    }
    predecessor(&*state.world, proposal, head, created_ms).map_err(refused)?;
    if let Some(terms) = &proposal.motion.constitution {
        let mut citizens = eligible_citizens(
            &state.world.citizens,
            &policy.sortition_policy.minimum_citizenship_bond,
        );
        citizens.retain(|id| proposal.motion.recusals.binary_search(id).is_err());
        let size = check_electorate(terms, &citizens)?;
        if matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) {
            let jury = policy
                .required_bodies
                .iter_mut()
                .find(|r| r.body == ParliamentBody::PolicyJury)
                .ok_or_else(|| refused(RefusalV1::InvalidTerms))?;
            jury.target_seats = size;
            jury.alternate_cap = 0;
            policy
                .validate()
                .map_err(|e| ExecutionAttemptError::Rejected(invalid(e)))?;
        }
    }
    Ok(())
}

/// The only admissible positive finding for the body named by this sealed instance.
pub(crate) fn finding_matches(
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
    instance: iroha_data_model::governance::types::BodyInstanceId,
    root: [u8; 32],
) -> bool {
    ECONOMIC_REVIEW_BODIES_V1.into_iter().any(|body| {
        proposal.motion.findings.required(body) == Some(root)
            && attempt
                .body(body)
                .is_some_and(|state| state.sealed_body().body_instance_id == instance)
    })
}

fn validate_approval(attempt: &Attempt, proposal: &EconomicProposalV1) -> Checked<()> {
    for body in ECONOMIC_REVIEW_BODIES_V1 {
        let Some(AnonymousBodyResultV1::PublicFinding(finding)) =
            attempt.result(body).map(|r| &r.result)
        else {
            return Err(refused(RefusalV1::Evidence));
        };
        if proposal.motion.findings.required(body) != Some(finding.result_root) {
            return Err(refused(RefusalV1::Evidence));
        }
    }
    if matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) {
        let terms = proposal
            .motion
            .constitution
            .as_ref()
            .ok_or_else(|| refused(RefusalV1::Evidence))?;
        let jury = attempt
            .body(ParliamentBody::PolicyJury)
            .ok_or_else(|| refused(RefusalV1::Evidence))?;
        let mut citizens: Vec<_> = jury.seats().iter().map(|s| s.member.clone()).collect();
        citizens.sort_unstable();
        let size = check_electorate(terms, &citizens)?;
        if attempt
            .policy()
            .required_body(ParliamentBody::PolicyJury)
            .is_none_or(|r| r.target_seats != size || r.alternate_cap != 0)
        {
            return Err(refused(RefusalV1::Capacity));
        }
    }
    Ok(())
}

/// Admission invariants that can be repeated against a later certified cut.
pub(crate) fn validate_retained(
    world: &impl WorldReadOnly,
    network_id: &NetworkId,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
) -> Checked<MandateV1> {
    let mandate = proposal
        .checked_mandate()
        .map_err(|e| canonical_decode_attempt_error(e, invalid))?;
    if !qualified(attempt.purpose())
        || (!attempt.is_terminal() && !producer_finance::installed(world.runtime_selection()))
        || &mandate.root != network_id.as_bytes()
        || !head_matches(attempt.expected_head(), &mandate)
        || attempt.attempt().risk_tier != RiskTierV1::Constitutional
        || !attempt
            .policy()
            .required_bodies
            .iter()
            .map(|r| r.body)
            .eq(PARLIAMENT_BODIES_V1)
    {
        return Err(refused(RefusalV1::Unauthorized));
    }
    let prior = predecessor(
        world,
        proposal,
        attempt.expected_head(),
        attempt.qualification().created_at_ms(),
    )
    .map_err(refused)?;
    let all = assembly(attempt);
    if all
        .iter()
        .any(|member| proposal.motion.recusals.binary_search(member).is_ok())
        || (matches!(proposal.stage, EconomicStageV1::SecondAssembly(_))
            && prior.is_none_or(|prior| !all.is_disjoint(&assembly(prior))))
    {
        return Err(refused(RefusalV1::Conflict));
    }
    if attempt.attempt().status == GovernanceAttemptStatusV1::Enacted {
        validate_approval(attempt, proposal)?;
    }
    Ok(mandate)
}

/// The status as of the original enactment position. An activation in a later block cannot
/// repair a failed economic action.
fn require_activation(status: Option<ChangeSetStatusV1>, height: u64) -> Result<(), RefusalV1> {
    match status {
        Some(ChangeSetStatusV1::Activated(h)) if h <= height => Ok(()),
        Some(ChangeSetStatusV1::Lapsed(h)) if h <= height => Err(RefusalV1::Expired),
        Some(ChangeSetStatusV1::Cancelled(h)) if h <= height => Err(RefusalV1::Closed),
        _ => Err(RefusalV1::Pending),
    }
}

/// Resolve a failed G3 receipt against the separately retained runtime support record.
/// A later activation cannot make this receipt successful or turn it into a prior lapse.
#[must_use]
pub fn upgrade_refusal(
    world: &impl WorldReadOnly,
    attempt_id: GovernanceAttemptId,
) -> Option<RefusalV1> {
    let attempt = world.parliament_anonymous_attempts().get(&attempt_id)?;
    let receipt = world
        .parliament_anonymous_runtime_enactments()
        .get(&attempt_id)?;
    let ProposalKind::EconomicMandate(proposal) = attempt.proposal() else {
        return None;
    };
    if receipt.status != GovernanceAttemptStatusV1::ExecutionFailed || !proposal.stage.final_stage()
    {
        return None;
    }
    let change = proposal.motion.required_upgrade?;
    let status = world
        .runtime_change_sets()
        .get(&change)
        .map(|row| row.status);
    require_activation(status, receipt.anchor.height).err()
}

/// Repeat all legal and technical checks in the isolated G3 effect transaction.
pub(crate) fn enact(
    state: &mut StateTransaction<'_, '_>,
    attempt: &Attempt,
    certificate: [u8; 32],
    height: u64,
) -> Checked<()> {
    crate::runtime::change_set::anonymous::require_global(state)?;
    let ProposalKind::EconomicMandate(proposal) = attempt.proposal() else {
        return Err(refused(RefusalV1::Unauthorized));
    };
    let mandate = validate_retained(&*state.world, state.network_id(), attempt, proposal)?;
    validate_approval(attempt, proposal)?;
    if !proposal.stage.final_stage() {
        return Ok(());
    }
    if let Some(change) = proposal.motion.required_upgrade {
        let status = state
            .world
            .runtime_change_sets
            .get(&change)
            .map(|row| row.status);
        require_activation(status, height).map_err(refused)?;
    }
    if !matches!(
        proposal.motion.action,
        EconomicActionV1::Suspend | EconomicActionV1::Terminate
    ) && height > mandate.review
    {
        return Err(refused(RefusalV1::Expired));
    }
    let authorization = iroha_data_model::governance::economics::AuthorizationV1 {
        root: mandate.root,
        facility: mandate.facility,
        sequence: mandate.sequence,
        mandate: mandate.id().map_err(refused)?,
        predecessor: mandate.predecessor,
        action: proposal.motion.action,
        certificate,
        activated_at: height,
    };
    authorization.validate(&mandate).map_err(refused)?;
    producer_finance::enact(
        &mut state.world,
        ApprovedMandate {
            authorization: &authorization,
            mandate: &mandate,
        },
    )
    .map_err(|error| error.map_rejection(|reason| invalid(format_args!("{reason:?}"))))
}

#[cfg(test)]
pub(crate) mod tests;
