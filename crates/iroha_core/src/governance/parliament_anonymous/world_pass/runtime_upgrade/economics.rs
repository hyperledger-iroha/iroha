//! This G3 child authenticates the exact original attempt, certificate and boards before
//! any comparison or facility effect. No caller-supplied certificate is accepted.

use super::*;
use crate::governance::economic_authority;
use iroha_data_model::{
    governance::anonymous_ballot::checked_anonymous_governance_certificate_id_v1,
    isi::error::InstructionExecutionError as InstructionError,
};

/// Private to the G3 result owner. The original stored attempt stays borrowed until execution.
pub(super) struct Authenticated<'a> {
    attempt: &'a Attempt,
    certificate: [u8; 32],
    height: u64,
}

pub(super) fn authenticate<'a>(
    tx: &StateTransaction<'_, '_>,
    attempt: &'a Attempt,
    id: GovernanceAttemptId,
    at: GovernanceAnchorV1,
) -> Result<Authenticated<'a>, PassError> {
    let certificate = attempt.certificate_for_execution(id, at)?;
    if !matches!(attempt.proposal(), ProposalKind::EconomicMandate(_))
        || !economic_authority::qualified(attempt.purpose())
    {
        return Err(PassError::World(
            "economic attempt lacks qualified authority",
        ));
    }
    attempt.validate_bindings()?;
    attempt.validate_restored_bodies(tx.network_id())?;
    if certificate != &attempt.build_certificate() {
        return Err(PassError::World(
            "economic certificate differs from its attempt",
        ));
    }
    certificate.validate_checked_v1().map_err(Error::from)?;
    sccp::policy_opening(tx, attempt, certificate)?;
    let certificate_id =
        checked_anonymous_governance_certificate_id_v1(certificate).map_err(Error::from)?;
    Ok(Authenticated {
        attempt,
        certificate: *certificate_id.as_bytes(),
        height: at.height,
    })
}

impl Authenticated<'_> {
    pub(super) fn enact(
        self,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<Result<(), ExecutionAttemptError<InstructionError>>, PassError> {
        let result = economic_authority::enact(tx, self.attempt, self.certificate, self.height);
        tx.require_storage_admission().map_err(PassError::Storage)?;
        tx.ensure_execution_ready().map_err(PassError::Execution)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::{
        economic_authority::tests::example,
        parliament_anonymous::{
            AnonymousBallotDecisionV1,
            test_driver::{
                CADENCE_BLOCKS, Driver, candidate, citizens, lifecycle_parameters, network,
            },
            world_pass::tests::{Rows, header},
        },
    };
    use iroha_data_model::governance::{
        anonymous_ballot::{
            BallotOutcomeV1, FrozenParliamentAttemptPolicyV1, ParliamentBallotParametersV1,
        },
        economics::authority::{ConstitutionalTermsV1, EconomicStageV1},
        types::{PARLIAMENT_BODIES_V1, RiskTierV1},
    };

    fn assembly_driver() -> Driver {
        let mut proposal = example();
        let eligible = citizens(120);
        proposal.motion.constitution.as_mut().unwrap().electorate =
            ConstitutionalTermsV1::electorate_digest(&eligible).unwrap();
        let policy = FrozenParliamentAttemptPolicyV1::freeze_v1(
            &PARLIAMENT_BODIES_V1,
            &lifecycle_parameters(),
            Some(&ParliamentBallotParametersV1::default()),
            1_000,
            CADENCE_BLOCKS,
        )
        .unwrap();
        let mut driver = Driver::for_policy_and_proposal(
            candidate(),
            policy,
            ProposalKind::EconomicMandate(Box::new(proposal)),
            RiskTierV1::Constitutional,
        );
        driver.citizens = eligible;
        driver.drive_to_policy_reflection()
    }

    #[test]
    fn open_economic_attempt_retains_the_proposer_and_seated_jurors() {
        use crate::smartcontracts::Execute;
        use iroha_data_model::prelude::Unregister;

        let driver = assembly_driver();
        let ProposalKind::EconomicMandate(motion) = driver.state.proposal() else {
            unreachable!()
        };
        let juror = &driver
            .state
            .body(ParliamentBody::PolicyJury)
            .unwrap()
            .seats()[0]
            .member;
        let mut rows = Rows::default();
        rows.attempts.push((driver.id(), driver.state.clone()));
        let state = rows.state_on_global_root();
        let mut block = state.block(header(driver.height + 1, driver.now_ms + 1));
        let mut tx = block.transaction();
        for account in [&motion.motion.proposer, juror] {
            let error = Unregister::account(account.clone())
                .execute(account, &mut tx)
                .unwrap_err();
            assert!(error.to_string().contains("economic obligation"), "{error}");
        }
    }

    #[test]
    fn c4_no_quorum_or_disjoint_confirmation_capacity_never_produces_a_certificate() {
        let mut driver = assembly_driver();
        let mut no_quorum = driver.state.clone();
        let body = ParliamentBody::PolicyJury;
        let mut closure = driver.close_record(body, (13, 12, 0));
        let narrow = closure;
        closure.aye = 12;
        closure.nay = 0;
        closure.accepted_ballots = 12;
        closure.narrow = false;
        closure.outcome = BallotOutcomeV1::NoQuorum;
        assert_eq!(
            no_quorum.close_ballot(driver.id(), closure, &network(), Vec::new),
            Ok(AnonymousBallotDecisionV1::Rejected(
                BallotOutcomeV1::NoQuorum
            ))
        );
        assert!(no_quorum.certificate().is_none());
        driver.citizens = driver
            .state
            .body(body)
            .unwrap()
            .seats()
            .iter()
            .map(|seat| seat.member.clone())
            .collect();
        driver.citizens.sort_unstable();
        let id = driver.id();
        assert_eq!(
            driver
                .state
                .close_ballot(id, narrow, &network(), || driver.citizens.clone()),
            Ok(AnonymousBallotDecisionV1::ConfirmationCapacityUnavailable)
        );
        assert!(driver.state.certificate().is_none());
    }

    #[test]
    fn c5_second_draw_excludes_every_seat_and_rejects_a_changed_roll() {
        let mut driver = assembly_driver();
        assert_eq!(
            driver.close_ballot(ParliamentBody::PolicyJury, (25, 0, 0)),
            Ok(AnonymousBallotDecisionV1::Certified)
        );
        let ProposalKind::EconomicMandate(first) = driver.state.proposal() else {
            unreachable!()
        };
        let mpc = driver
            .state
            .sealed_body(ParliamentBody::MpcCommittee)
            .unwrap()
            .body_instance_id;
        assert!(economic_authority::finding_matches(
            &driver.state,
            first,
            mpc,
            first.motion.findings.coverage_and_loss
        ));
        assert!(!economic_authority::finding_matches(
            &driver.state,
            first,
            mpc,
            first.motion.findings.custody_and_markets
        ));
        let mut second = first.clone();
        second.stage = EconomicStageV1::SecondAssembly(driver.id());
        let mut rows = Rows::default();
        rows.attempts.push((driver.id(), driver.state.clone()));
        let state = rows.state_on_global_root();
        let mut block = state.block(header(driver.height + 1, driver.now_ms + 1));
        let tx = block.transaction();
        let mut remaining = driver.citizens.clone();
        economic_authority::filter_candidates(&*tx.world, &second, &mut remaining).unwrap();
        assert!(!remaining.is_empty());
        for body in PARLIAMENT_BODIES_V1 {
            if let Some(draw) = driver.state.body(body) {
                assert!(
                    draw.seats()
                        .iter()
                        .all(|seat| !remaining.contains(&seat.member))
                );
            }
        }
        let mut changed = driver.citizens.clone();
        changed.pop();
        economic_authority::filter_candidates(&*tx.world, &second, &mut changed).unwrap();
        assert!(changed.is_empty());
    }

    #[test]
    fn c6_candidate_test_certificate_never_lists_or_executes_an_economic_grant() {
        let mut driver = assembly_driver();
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
        let tx = block.transaction();
        assert!(authenticate(&tx, &driver.state, id, at).is_err());
        drop(tx);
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
