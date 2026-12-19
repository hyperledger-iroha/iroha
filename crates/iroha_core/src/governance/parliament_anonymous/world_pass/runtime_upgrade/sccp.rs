//! The Parliament side of the SCCP G3 boundary (§4.14.3). Only this owner reads the
//! certificate and its original boards. Neither SCCP nor an instruction supplies a cause.

use super::*;
use crate::smartcontracts::isi::sccp::governance;
use iroha_data_model::{
    governance::anonymous_ballot::{
        AnonymousGovernanceCertificateV1, checked_anonymous_governance_certificate_id_v1,
    },
    isi::error::InstructionExecutionError as InstructionError,
    sccp::governance::SccpGovernanceProposalV1,
};

/// Bound to the immutable proposal of this attempt and consumed once in its G3 child.
pub(super) struct Authenticated<'a> {
    proposal: &'a SccpGovernanceProposalV1,
    certificate_id: [u8; 32],
    effect_hash: [u8; 32],
    s0: GovernanceAnchorV1,
}

/// Rebuild each certifying board, including its corpus and closure. A Confirmation vote
/// never replaces the Policy Jury's opening, even when it decides the final outcome.
pub(super) fn policy_opening(
    tx: &StateTransaction<'_, '_>,
    attempt: &Attempt,
    certificate: &AnonymousGovernanceCertificateV1,
) -> Result<GovernanceAnchorV1, PassError> {
    let mut s0 = None;
    for body in [ParliamentBody::PolicyJury, ParliamentBody::ConfirmationJury] {
        let Some(binding) = certificate.body(body).and_then(|binding| binding.ballot()) else {
            continue;
        };
        let (scope, record) = jury_board(tx, certificate.governance_attempt_id, body)?;
        attempt.validate_board_lifecycle(&record)?;
        if record.closure.as_ref() != Some(&binding.closure)
            || record.opening != Some(binding.closure.opening_anchor)
        {
            return Err(PassError::World(
                "SCCP certificate differs from its original ballot",
            ));
        }
        let board = typed_board(record)?;
        if board.scope() != &scope || attempt.check_board_identity(&board, tx.network_id())? != body
        {
            return Err(PassError::World(
                "SCCP certificate names another ballot board",
            ));
        }
        if body == ParliamentBody::PolicyJury {
            s0 = Some(binding.closure.opening_anchor);
        }
    }
    s0.ok_or(PassError::World(
        "SCCP certificate lacks the Policy Jury opening",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        governance::parliament_anonymous::{
            AnonymousBallotDecisionV1,
            test_driver::{Driver, network},
            world_pass::tests::{Rows, header},
        },
        smartcontracts::{Execute, isi::sccp::test_support::sample_proposal},
        state::parliament_anonymous_tables::{latest_sccp_attempts, validate_cut},
    };
    use iroha_data_model::governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1, SubmitAnonymousParliamentTransitionV1,
        },
        types::{RiskTierV1, SccpRouteGovernanceProposal},
    };

    #[test]
    fn sccp_candidate_never_reaches_the_production_receipt_or_its_effect() {
        let proposal = ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
            proposal: Box::new(sample_proposal(network())),
        });
        let mut driver =
            Driver::for_proposal(proposal, RiskTierV1::Constitutional).drive_to_policy_reflection();
        let id = driver.id();
        assert_eq!(
            driver.close_ballot(ParliamentBody::PolicyJury, (25, 0, 0)),
            Ok(AnonymousBallotDecisionV1::Certified)
        );
        let at = GovernanceAnchorV1 {
            height: driver.height + 1,
            position: 7,
            timestamp_ms: driver.now_ms + 1_000_000,
        };
        let mut rows = Rows::default();
        rows.attempts.push((id, driver.state.clone()));
        let state = rows.state_on_global_root();
        let mut block = state.block(header(at.height, at.timestamp_ms));
        assert!(items(&[(id, &driver.state)], at.timestamp_ms).is_empty());
        assert!(!live(&driver.state, at.timestamp_ms));
        let mut tx = block.transaction();
        assert_eq!(
            latest_sccp_attempts(&*tx.world).get(&driver.state.attempt().proposal_content_id),
            Some(&(0, GovernanceAttemptStatusV1::Certified))
        );
        assert!(authenticate(&mut tx, &driver.state, id, at).is_err());
        // Even presenting all three original candidate scalars directly to the isolated
        // child cannot skip its independent, live production check.
        let ProposalKind::SccpRouteGovernance(payload) = driver.state.proposal() else {
            panic!("SCCP fixture");
        };
        let certificate = driver.state.certificate().unwrap();
        let supplied = Authenticated {
            proposal: &payload.proposal,
            certificate_id: *checked_anonymous_governance_certificate_id_v1(certificate)
                .unwrap()
                .as_bytes(),
            effect_hash: certificate.effect_preimage_hash,
            s0: certificate
                .body(ParliamentBody::PolicyJury)
                .unwrap()
                .ballot()
                .unwrap()
                .closure
                .opening_anchor,
        };
        assert!(matches!(
            supplied.enact(&mut tx),
            Ok(Err(ExecutionAttemptError::Rejected(InstructionError::InvariantViolation(reason))))
                if &*reason == "ParliamentBallotUnavailable"
        ));
        assert!(tx.world.sccp_governance_revisions.iter().next().is_none());
        assert!(store_pass_attempt(&mut tx, id, driver.state.clone()).is_err());
        let early = SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id: id,
            transition: AnonymousParliamentTransitionV1::CloseQualificationEarly,
        };
        assert!(
            early
                .execute(&iroha_test_samples::ALICE_ID, &mut tx)
                .unwrap_err()
                .to_string()
                .contains("core-derived")
        );
        drop(tx);
        assert!(validate_cut(&block.world, &block.chain_id, &network(), at.height).is_err());
        let mut results = RuntimeEnactmentResultsV1::new(at.height, at.timestamp_ms);
        assert!(apply(&mut block, id, at, &mut results).is_err());
        assert!(results.is_empty());
        assert!(
            block
                .world
                .parliament_anonymous_runtime_enactments
                .get(&id)
                .is_none()
        );
        assert_eq!(
            block.world.parliament_anonymous_attempts.get(&id),
            Some(&driver.state)
        );
    }
}

pub(super) fn authenticate<'a>(
    tx: &mut StateTransaction<'_, '_>,
    attempt: &'a Attempt,
    id: GovernanceAttemptId,
    at: GovernanceAnchorV1,
) -> Result<Authenticated<'a>, PassError> {
    let certificate = attempt.certificate_for_execution(id, at)?;
    let ProposalKind::SccpRouteGovernance(payload) = attempt.proposal() else {
        return Err(PassError::World("SCCP item names another proposal kind"));
    };
    let proposal = crate::state::parliament_anonymous_tables::sccp_proposal(
        &*tx.world,
        attempt,
        tx.network_id(),
    )
    .map_err(PassError::World)?;
    if proposal.status != crate::state::GovernanceProposalStatus::Proposed {
        return Err(PassError::World("SCCP proposal is no longer open"));
    }
    attempt.validate_bindings()?;
    attempt.validate_restored_bodies(tx.network_id())?;
    if certificate != &attempt.build_certificate() {
        return Err(PassError::World(
            "SCCP certificate differs from its attempt",
        ));
    }
    certificate.validate_checked_v1().map_err(Error::from)?;
    let s0 = policy_opening(tx, attempt, certificate)?;
    let certificate_id =
        checked_anonymous_governance_certificate_id_v1(certificate).map_err(Error::from)?;
    Ok(Authenticated {
        proposal: &payload.proposal,
        certificate_id: *certificate_id.as_bytes(),
        effect_hash: certificate.effect_preimage_hash,
        s0,
    })
}

impl Authenticated<'_> {
    pub(super) fn enact(
        self,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<Result<(), ExecutionAttemptError<InstructionError>>, PassError> {
        // A service or hold may have changed since certification. A deterministic refusal
        // of the live policy fails this isolated effect, leaving later passes runnable.
        let result = governance::require_parliament_attempt(tx).and_then(|()| {
            governance::enact(
                tx,
                self.certificate_id,
                self.effect_hash,
                self.s0,
                self.proposal,
            )
        });
        // Never turn a failed original reservation or deferred verifier into a committed
        // execution failure. Check the original child before dropping it on rejection.
        tx.require_storage_admission().map_err(PassError::Storage)?;
        tx.ensure_execution_ready().map_err(PassError::Execution)?;
        Ok(result.map_err(ExecutionAttemptError::Rejected))
    }
}
