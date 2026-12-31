//! Procedure for SORA Parliament economic authority.
//!
//! A first or second assembly has a G3 receipt but cannot change a facility. Each
//! subsequent attempt names an earlier receipt on exactly the same text and head.
//! Citizen assent uses a separate anonymous attempt with a seat for every citizen on the
//! roll that the first assembly took ([`roll`]). It needs ballots from two thirds of that
//! roll, so one absent person cannot stop it. Retries, rounds and the 90 days of a motion
//! are in [`lineage`], the consent of the people it names in [`offices`]. A standalone
//! referendum is never read. All monetary effects remain closed without the independently
//! qualified release.

use std::collections::BTreeSet;

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousBodyResultV1, FrozenParliamentAttemptPolicyV1, ParliamentBallotPurposeV1,
            checked_anonymous_governance_certificate_id_v1, parliament_ballot_qualified_v1,
        },
        economics::{
            AuthorizationV1, FundingV1, MandateV1, RefusalV1,
            authority::{
                ECONOMIC_REVIEW_BODIES_V1, EconomicActionV1, EconomicProposalV1, EconomicStageV1,
            },
            civic::CivicPolicyV1,
        },
        types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, GovernanceExpectedHeadV1,
            PARLIAMENT_BODIES_V1, ParliamentBody, ProposalKind, RiskTierV1,
        },
    },
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::{
        definition::{RestrictionV1, RootSelectionV1},
        lifecycle::ChangeSetStatusV1,
    },
};
use mv::storage::StorageReadOnly;

use super::parliament_anonymous::{AnonymousParliamentAttemptStateV1 as Attempt, qualification};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    smartcontracts::isi::producer_finance::{self, office::Retained},
    state::{
        StateReadOnly, StateTransaction, WorldReadOnly,
        parliament_anonymous_tables::eligible_citizens,
    },
};

mod lineage;
mod offices;
mod roll;

use lineage::Opening;
pub(crate) use lineage::slot_limit;
pub(crate) use roll::{confirmation_voters, register_first_draw, voters};

type Checked<T> = Result<T, ExecutionAttemptError<Error>>;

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

/// Whether ballots of `purpose` bind: [`qualified`], and nothing else outside this crate's
/// unit tests. No test could otherwise reach the rules behind the switch while it is off.
pub(crate) fn binds(purpose: &ParliamentBallotPurposeV1) -> bool {
    #[cfg(test)]
    if tests::StandIn::active() {
        return true;
    }
    qualified(purpose)
}

/// Whether this release may hold economic State: only once its ballots are qualified.
pub(crate) fn ballots_bind() -> bool {
    #[cfg(test)]
    if tests::StandIn::active() {
        return true;
    }
    parliament_ballot_qualified_v1()
}

/// Pending decisions retain authority to complete their exact action. A restricted handler
/// that can finish earlier loans cannot admit a new grant or amendment.
pub(crate) fn selected(selection: &RootSelectionV1) -> bool {
    producer_finance::installed(selection)
        && selection.bindings.iter().any(|binding| {
            binding.wire_id == ExecuteEconomicOperationV1::WIRE_ID
                && selection.restrictions.iter().all(|entry| {
                    ![binding.interface, binding.implementation].contains(&entry.definition)
                        || matches!(entry.restriction, RestrictionV1::Deprecated(_))
                })
        })
}

/// This release knows the book and servicing rules for loans only. A purchase
/// or stabilization proposal needs a separately selected legal and monetary owner.
fn loan_funding(funding: FundingV1) -> Result<(), RefusalV1> {
    match funding {
        FundingV1::Subscribed | FundingV1::Productive => Ok(()),
        FundingV1::Purchase | FundingV1::Stabilization => Err(RefusalV1::Unauthorized),
    }
}

/// Validate mutable currency state at admission and at execution. The original receipt
/// survives subsequent closure or asset retirement independently of the current registry.
fn currency(
    world: &impl WorldReadOnly,
    mandate: &MandateV1,
    action: EconomicActionV1,
) -> Checked<()> {
    loan_funding(mandate.funding).map_err(refused)?;
    if mandate.funding == FundingV1::Productive {
        if mandate.currency.scale != 9 {
            return Err(refused(RefusalV1::Currency));
        }
        crate::state::validate_network_xor_asset(world, &mandate.currency.asset)?;
        // Parliament must be able to stop issuance even on a fixed-supply asset.
        if !matches!(
            action,
            EconomicActionV1::Suspend | EconomicActionV1::Terminate
        ) {
            let definition = crate::state::stored_asset_definition(world, &mandate.currency.asset)
                .map_err(|_| refused(RefusalV1::Currency))?;
            producer_finance::require_productive_mintability(definition.mintable())
                .map_err(refused)?;
        }
    }
    Ok(())
}

/// Only an initial grant installs a civic calendar. Later decisions must
/// service that calendar, even if the active schedule changes.
fn grant_policy(mandate: &MandateV1, action: EconomicActionV1) -> Checked<Option<CivicPolicyV1>> {
    use iroha_data_model::governance::{
        anonymous_ballot::{AnonymousBallotCodecErrorV1, framing::decode_enc_bounded},
        economics::MAX_OPERATION_BYTES,
    };

    let (EconomicActionV1::Grant, Some(bytes)) = (action, &mandate.civic_policy) else {
        return Ok(None);
    };
    decode_enc_bounded(bytes, "economic record", MAX_OPERATION_BYTES)
        .map(Some)
        .map_err(|error| match error {
            AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => {
                ExecutionAttemptError::Deferred(original.into())
            }
            _ => refused(RefusalV1::InvalidTerms),
        })
}

/// Validate a new campaign against the current native calendar both before
/// invitations and at G3. The enrollment check keeps this before the draw, so
/// synchronization on an empty civic record only validates the committed slot.
fn live_terms(
    state: &StateTransaction<'_, '_>,
    mandate: &MandateV1,
    action: EconomicActionV1,
) -> Checked<()> {
    use super::economic_participation::CivicStateV1;

    action
        .check_enrollment(mandate, state.block_height())
        .map_err(refused)?;
    currency(&*state.world, mandate, action)?;
    if let Some(policy) = grant_policy(mandate, action)? {
        let mut civic = CivicStateV1::new(policy).map_err(refused)?;
        civic.sync_pulse(state).map_err(refused)?;
    }
    Ok(())
}

/// The admitting transaction froze the same native epoch length used by
/// enrollment. Recheck the first pulse after cutoff using only that attempt's
/// snapshot. Neither the current schedule nor the ballot clock is historical evidence.
fn check_frozen_campaign(
    mandate: &MandateV1,
    action: EconomicActionV1,
    snapshot: &FrozenParliamentAttemptPolicyV1,
) -> Checked<()> {
    let Some(terms) = grant_policy(mandate, action)?.and_then(|policy| policy.experiment) else {
        return Ok(());
    };
    let first = terms
        .cutoff
        .checked_add(1)
        .ok_or_else(|| refused(RefusalV1::Overflow))?;
    if super::parliament::aligned_sortition_pulse_height_v1(
        first,
        snapshot.sortition_policy.pulse_cadence_blocks,
    ) != Some(terms.slot)
    {
        return Err(refused(RefusalV1::InvalidTerms));
    }
    Ok(())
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
        || !binds(previous.purpose())
        || previous.expected_head() != head
    {
        return Err(RefusalV1::Unauthorized);
    }
    previous_stage(proposal, earlier, receipt.anchor.timestamp_ms, created_ms)?;
    Ok(Some(previous))
}

/// Admit an economic attempt that opens now, fix its sizes and keep the accounts of the
/// people who signed for an office.
///
/// The live part is the switch, the handler, the currency, that these accounts exist, the
/// proposer's own standing and the electorate of a new motion. Everything else is shared with restore: the people the
/// motion names and the order of its votes.
pub(crate) fn admit(
    state: &mut StateTransaction<'_, '_>,
    proposal: &EconomicProposalV1,
    sequence: u32,
    purpose: &ParliamentBallotPurposeV1,
    head: GovernanceExpectedHeadV1,
    created_ms: u64,
    policy: &mut FrozenParliamentAttemptPolicyV1,
) -> Checked<()> {
    crate::runtime::change_set::anonymous::require_global(state)?;
    if !binds(purpose) || !selected(state.world.runtime_selection()) {
        return Err(refused(RefusalV1::Unauthorized));
    }
    let mandate = proposal
        .checked_mandate()
        .map_err(|e| canonical_decode_attempt_error(e, invalid))?;
    if &mandate.root != state.network_id().as_bytes() || !head_matches(head, &mandate) {
        return Err(refused(RefusalV1::Stale));
    }
    live_terms(state, &mandate, proposal.motion.action)?;
    let nominees = offices::check(&*state.world, proposal, &mandate, created_ms, None)?;
    offices::check_registered(&*state.world, &nominees)?;
    let opening = Opening {
        sequence,
        head,
        created_ms,
    };
    lineage::check_opening(&*state.world, proposal, opening)?;
    let eligible = eligible_citizens(
        &state.world.citizens,
        &policy.sortition_policy.minimum_citizenship_bond,
    );
    lineage::check_proposer(&*state.world, &proposal.motion.proposer, &eligible)?;
    roll::fit_opening(&*state.world, proposal, sequence, &eligible, policy)?;
    producer_finance::office::keep_nominees(&mut state.world, &nominees, created_ms)
        .map_err(refused)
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

/// Every finding of the approved motion, and for the vote of all citizens ballots from two
/// thirds of the roll in a voting window that closed within the 90 days.
fn validate_approval(
    world: &impl WorldReadOnly,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
) -> Checked<()> {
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
    if !matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)) {
        return Ok(());
    }
    let closure = &attempt
        .result(ParliamentBody::PolicyJury)
        .and_then(|result| result.ballot())
        .ok_or_else(|| refused(RefusalV1::Evidence))?
        .closure;
    let needed = roll::ballots_needed(attempt).map_err(refused)?;
    if closure.accepted_ballots < needed {
        return Err(ExecutionAttemptError::Rejected(invalid(format_args!(
            "{} citizens voted, and two thirds of the roll are {needed}",
            closure.accepted_ballots
        ))));
    }
    let end = lineage::motion_end(world, proposal)
        .map_err(refused)?
        .ok_or_else(|| refused(RefusalV1::Evidence))?;
    if closure.closing_ms > end {
        return Err(refused(RefusalV1::Expired));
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
    let mandate = validate_attempt(world, network_id, attempt, proposal, &Retained(world))?;
    check_frozen_campaign(&mandate, proposal.motion.action, attempt.policy())?;
    Ok(mandate)
}

/// Execution retains the original storage deferral on the live transaction. Restore
/// instead uses the read-only retained cut and checks the terminal receipt as well.
fn validate_attempt(
    world: &impl WorldReadOnly,
    network_id: &NetworkId,
    attempt: &Attempt,
    proposal: &EconomicProposalV1,
    records: &impl producer_finance::office::AuthorityRecords,
) -> Checked<MandateV1> {
    let mandate = proposal
        .checked_mandate()
        .map_err(|e| canonical_decode_attempt_error(e, invalid))?;
    loan_funding(mandate.funding).map_err(refused)?;
    if !binds(attempt.purpose())
        || (!attempt.is_terminal() && !selected(world.runtime_selection()))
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
    let qualification = attempt.qualification();
    let nominees = offices::check(
        records,
        proposal,
        &mandate,
        qualification.created_at_ms(),
        qualification.started().map(|anchor| anchor.height),
    )?;
    offices::check_kept(records, &nominees, qualification.created_at_ms())?;
    lineage::check_opening(world, proposal, Opening::of(attempt))?;
    roll::check_retained(world, attempt, proposal)?;
    if attempt.attempt().status == GovernanceAttemptStatusV1::Enacted {
        validate_approval(world, attempt, proposal)?;
        if proposal.stage.final_stage() {
            let authorization =
                producer_finance::authorization(world, mandate.id().map_err(refused)?)
                    .map_err(refused)?
                    .ok_or_else(|| refused(RefusalV1::Evidence))?;
            if authorization.attempt != attempt.attempt().id {
                return Err(refused(RefusalV1::Conflict));
            }
            let certificate = attempt
                .certificate()
                .ok_or_else(|| refused(RefusalV1::Evidence))?;
            let expected = checked_anonymous_governance_certificate_id_v1(certificate)
                .map_err(|original| canonical_decode_attempt_error(original, invalid))?;
            if authorization.certificate != *expected.as_bytes() {
                return Err(refused(RefusalV1::Evidence));
            }
        }
    }
    Ok(mandate)
}

/// Reverse direction of the restored-cut join. Every retained facility revision must name an
/// enacted, qualified final attempt on its exact text. The anonymous cut validates the original
/// boards, certificate digest, predecessor chain and terminal receipt digest independently.
pub(crate) fn check_authorization(
    world: &impl WorldReadOnly,
    auth: &AuthorizationV1,
    mandate: &MandateV1,
) -> Result<(), RefusalV1> {
    auth.validate(mandate)?;
    loan_funding(mandate.funding)?;
    let attempt = world
        .parliament_anonymous_attempts()
        .get(&auth.attempt)
        .ok_or(RefusalV1::Evidence)?;
    let receipt = world
        .parliament_anonymous_runtime_enactments()
        .get(&auth.attempt)
        .ok_or(RefusalV1::Evidence)?;
    let ProposalKind::EconomicMandate(proposal) = attempt.proposal() else {
        return Err(RefusalV1::Unauthorized);
    };
    if !binds(attempt.purpose())
        || auth.attempt != attempt.attempt().id
        || receipt.governance_attempt_id != auth.attempt
        || receipt.anchor.height != auth.activated_at
        || receipt.status != GovernanceAttemptStatusV1::Enacted
        || attempt.attempt().status != GovernanceAttemptStatusV1::Enacted
        || !proposal.stage.final_stage()
        || auth.action != proposal.motion.action
        || proposal.motion.mandate
            != norito::encode_canonical(mandate).map_err(|_| RefusalV1::Evidence)?
        || (!matches!(
            auth.action,
            EconomicActionV1::Suspend | EconomicActionV1::Terminate
        ) && auth.activated_at > mandate.review)
    {
        return Err(RefusalV1::Unauthorized);
    }
    if let Some(change) = proposal.motion.required_upgrade {
        let status = world
            .runtime_change_sets()
            .get(&change)
            .map(|row| row.status);
        require_activation(status, auth.activated_at)?;
    }
    Ok(())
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
    let mandate = validate_attempt(
        &*state.world,
        state.network_id(),
        attempt,
        proposal,
        &*state.world,
    )?;
    live_terms(state, &mandate, proposal.motion.action)?;
    validate_approval(&*state.world, attempt, proposal)?;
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
    let authorization = AuthorizationV1 {
        root: mandate.root,
        facility: mandate.facility,
        sequence: mandate.sequence,
        mandate: mandate.id().map_err(refused)?,
        predecessor: mandate.predecessor,
        action: proposal.motion.action,
        attempt: attempt.attempt().id,
        certificate,
        activated_at: height,
    };
    authorization.validate(&mandate).map_err(refused)?;
    producer_finance::enact(&mut state.world, &authorization, &mandate).map_err(refused)
}

#[cfg(test)]
pub(crate) mod tests;
