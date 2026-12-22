//! G3: the enactment of a certified binding anonymous attempt (design §12.3 slice 5;
//! `specs/sccp.md` §4.14.3 step 4).
//!
//! A binding attempt decides SCCP route governance only. Its exact proposal is the record
//! `ProposeSccpRouteGovernance` stored under the attempt's proposal content id, which the
//! admission required ([`admit_binding_proposal`]); the attempt keeps only its digest, and the
//! enactment compares the record with that digest and with the certified effect hash before it
//! reads anything else of it.
//!
//! At its due position the item re-derives the binding authority, reads the subject heads,
//! and either supersedes the certificate (another head is current) or executes the effect in
//! its own World transaction: `sccp::governance::enact` with the certificate id, the effect
//! hash and the approving Policy Jury's casting-open anchor `s0`. A refused effect drops that
//! transaction; a fresh one records the deterministic execution failure. Every outcome is
//! mirrored into the proposal record.

use iroha_data_model::governance::{
    GovernanceAnchorV1,
    anonymous_ballot::{
        AnonymousGovernanceCertificateV1, ParliamentBallotPurposeV1,
        anonymous_governance_certificate_id_v1, digests::proposal_digest_v1,
    },
    types::{GovernanceAttemptId, ParliamentBody, ProposalKind},
};
use iroha_data_model::isi::error::InstructionExecutionError as Error;
use mv::storage::StorageReadOnly;

use super::AnonymousParliamentAttemptStateV1 as Attempt;
use crate::{
    execution_attempt::ExecutionAttemptError,
    smartcontracts::isi::world::isi::parliament_expected_head_v1,
    state::{GovernanceProposalRecord, GovernanceProposalStatus, StateTransaction},
};

/// What the effect transaction of one enactment did.
pub(crate) enum EnactmentV1 {
    /// The attempt is `Enacted` or `Superseded`; apply the transaction.
    Applied(Box<Attempt>),
    /// The effect was refused: drop the transaction and record the failure.
    EffectFailed,
}

/// Why an enactment could not be decided by this node, or met State restore never produces.
#[derive(Debug)]
pub(crate) enum EnactmentErrorV1 {
    /// A read or the effect deferred: the node could not decide.
    Deferred(String),
    /// The reducer refused a transition of a due, live item.
    Reducer(super::AnonymousParliamentErrorV1),
    /// World refused a write.
    World(&'static str),
}

fn refused(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(reason.to_string().into())
}

/// The binding admission of `proposal` (design §12.3 slice 5): a binding attempt decides only
/// SCCP route governance, whose exact proposal `ProposeSccpRouteGovernance` recorded under this
/// content id with the proposer's authority, and which no attempt enacted. The record mirrors
/// the latest attempt, so a retry after a rejected, superseded or failed attempt makes it
/// `Proposed` again. The SCCP attempt preflight is repeated so that a stale proposal never
/// draws a Parliament.
///
/// # Errors
/// Another proposal kind, a proposal without its exact record, an enacted proposal, or a
/// failed preflight.
pub(crate) fn admit_binding_proposal(
    proposal: &ProposalKind,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let ProposalKind::SccpRouteGovernance(payload) = proposal else {
        return Err(refused(
            "a binding anonymous Parliament attempt decides SCCP route governance only",
        ));
    };
    let id = proposal.fingerprint();
    let record = state
        .world
        .governance_proposals
        .get(&id)
        .filter(|record| record.kind == *proposal)
        .cloned()
        .ok_or_else(|| {
            refused(
                "a binding anonymous Parliament attempt needs the exact Proposed record of \
                 ProposeSccpRouteGovernance",
            )
        })?;
    if record.status == GovernanceProposalStatus::Enacted {
        return Err(refused("the proposal is already enacted"));
    }
    crate::smartcontracts::isi::sccp::governance::preflight_attempt(state, &payload.proposal)?;
    if record.status != GovernanceProposalStatus::Proposed {
        write_status(state, record, GovernanceProposalStatus::Proposed)
            .map_err(|error| refused(format!("proposal record: {error:?}")))?;
    }
    Ok(())
}

/// The approving Policy Jury's casting-open anchor `s0` (`specs/sccp.md` §4.14.3, §4.14.7).
fn policy_jury_opening(
    certificate: &AnonymousGovernanceCertificateV1,
) -> Option<GovernanceAnchorV1> {
    certificate
        .body(ParliamentBody::PolicyJury)?
        .ballot()
        .map(|ballot| ballot.closure.opening_anchor)
}

/// The proposal record the certified attempt decides, if it is exactly the certified one and
/// still awaits its outcome.
fn certified_record(
    state: &StateTransaction<'_, '_>,
    attempt: &Attempt,
    certificate: &AnonymousGovernanceCertificateV1,
) -> Option<GovernanceProposalRecord> {
    let record = state
        .world
        .governance_proposals
        .get(certificate.proposal_content_id.as_bytes())?
        .clone();
    let exact = record.status == GovernanceProposalStatus::Proposed
        && record.kind.fingerprint() == *certificate.proposal_content_id.as_bytes()
        && proposal_digest_v1(&record.kind)
            .is_ok_and(|digest| digest == *attempt.proposal_digest())
        && record.kind.effect_preimage_hash_v1() == certificate.effect_preimage_hash;
    exact.then_some(record)
}

/// Whether the certificate's binding authority still holds at its enactment: a qualification
/// is the release's own; a testnet purpose must name exactly the authority Core derives now.
fn authority_holds(
    state: &StateTransaction<'_, '_>,
    certificate: &AnonymousGovernanceCertificateV1,
) -> Result<bool, EnactmentErrorV1> {
    if certificate.require_binding().is_err() {
        return Ok(false);
    }
    match certificate.purpose {
        ParliamentBallotPurposeV1::TairaTestnet(recorded) => {
            let current = crate::runtime::taira_keyed_state::taira_testnet_parliament_authority(
                &*state.world,
                &state.chain_id,
                state.network_id,
            )
            .map_err(EnactmentErrorV1::Deferred)?;
            Ok(current == Some(recorded))
        }
        ParliamentBallotPurposeV1::Qualified(_) => Ok(true),
        ParliamentBallotPurposeV1::CandidateTesting(_) => Ok(false),
    }
}

fn write_status(
    state: &mut StateTransaction<'_, '_>,
    mut record: GovernanceProposalRecord,
    status: GovernanceProposalStatus,
) -> Result<(), EnactmentErrorV1> {
    let id = record.kind.fingerprint();
    record.status = status;
    state
        .world
        .put_governance_proposal(id, record)
        .map_err(EnactmentErrorV1::World)
}

/// Execute the due certified effect of the binding attempt `id` in `effect`, its own World
/// transaction, at the pass position `at`.
///
/// # Errors
/// [`EnactmentErrorV1`] when the node cannot decide or the reducer refuses a live item.
pub(crate) fn enact_v1(
    effect: &mut StateTransaction<'_, '_>,
    id: GovernanceAttemptId,
    mut attempt: Attempt,
    at: GovernanceAnchorV1,
) -> Result<EnactmentV1, EnactmentErrorV1> {
    let certificate = attempt
        .certificate()
        .cloned()
        .ok_or(EnactmentErrorV1::World(
            "a due enactment has no certificate",
        ))?;
    if !authority_holds(effect, &certificate)? {
        return Ok(EnactmentV1::EffectFailed);
    }
    let Some(record) = certified_record(effect, &attempt, &certificate) else {
        return Ok(EnactmentV1::EffectFailed);
    };
    let ProposalKind::SccpRouteGovernance(payload) = &record.kind else {
        return Ok(EnactmentV1::EffectFailed);
    };
    let Some(s0) = policy_jury_opening(&certificate) else {
        return Ok(EnactmentV1::EffectFailed);
    };
    let observed = match parliament_expected_head_v1(&record.kind, effect) {
        Ok(head) => head,
        Err(ExecutionAttemptError::Deferred(reason)) => {
            return Err(EnactmentErrorV1::Deferred(format!("{reason:?}")));
        }
        Err(ExecutionAttemptError::Rejected(_)) => return Ok(EnactmentV1::EffectFailed),
    };
    if observed != certificate.expected_head {
        attempt
            .mark_superseded(id, at, observed)
            .map_err(EnactmentErrorV1::Reducer)?;
        write_status(effect, record, GovernanceProposalStatus::Superseded)?;
        return Ok(EnactmentV1::Applied(Box::new(attempt)));
    }
    attempt
        .mark_enacted(id, at)
        .map_err(EnactmentErrorV1::Reducer)?;
    let certificate_id = *anonymous_governance_certificate_id_v1(&certificate).as_bytes();
    let result = crate::smartcontracts::isi::sccp::governance::enact(
        effect,
        certificate_id,
        certificate.effect_preimage_hash,
        s0,
        &payload.proposal,
    );
    effect
        .ensure_execution_ready()
        .map_err(|reason| EnactmentErrorV1::Deferred(format!("{reason:?}")))?;
    if result.is_err() {
        return Ok(EnactmentV1::EffectFailed);
    }
    write_status(effect, record, GovernanceProposalStatus::Enacted)?;
    Ok(EnactmentV1::Applied(Box::new(attempt)))
}

/// Record the deterministic failure of the due certified effect of `id` in `state`, a fresh
/// transaction after the effect's was dropped.
///
/// # Errors
/// As [`enact_v1`].
pub(crate) fn record_failure_v1(
    state: &mut StateTransaction<'_, '_>,
    id: GovernanceAttemptId,
    mut attempt: Attempt,
    at: GovernanceAnchorV1,
) -> Result<Attempt, EnactmentErrorV1> {
    attempt
        .mark_execution_failed(id, at)
        .map_err(EnactmentErrorV1::Reducer)?;
    let record = attempt.certificate().and_then(|certificate| {
        state
            .world
            .governance_proposals
            .get(certificate.proposal_content_id.as_bytes())
            .filter(|record| record.status == GovernanceProposalStatus::Proposed)
            .cloned()
    });
    if let Some(record) = record {
        write_status(state, record, GovernanceProposalStatus::ExecutionFailed)?;
    }
    Ok(attempt)
}
