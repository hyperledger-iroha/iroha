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
    use iroha_data_model::{
        account::AccountId,
        governance::{
            anonymous_ballot::{
                BallotOutcomeV1, FrozenParliamentAttemptPolicyV1, ParliamentBallotParametersV1,
                ParliamentBallotPurposeErrorV1,
            },
            economics::{authority::EconomicStageV1, roll::RollSizeV1},
            types::{PARLIAMENT_BODIES_V1, RiskTierV1},
        },
    };
    use std::collections::BTreeSet;

    fn assembly_driver() -> Driver {
        candidate_driver(EconomicStageV1::FirstAssembly)
    }

    fn candidate_driver(stage: EconomicStageV1) -> Driver {
        let mut proposal = example();
        proposal.stage = stage;
        let eligible = citizens(120);
        let mut policy = FrozenParliamentAttemptPolicyV1::freeze_v1(
            &PARLIAMENT_BODIES_V1,
            &lifecycle_parameters(),
            Some(&ParliamentBallotParametersV1::default()),
            1_000,
            CADENCE_BLOCKS,
        )
        .unwrap();
        if matches!(stage, EconomicStageV1::CitizenAssent(_)) {
            RollSizeV1::new(eligible.len())
                .unwrap()
                .fit_assent(&mut policy)
                .unwrap();
        }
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
    fn c5_second_draw_excludes_every_seat_and_everyone_outside_the_roll() {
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
        let seated: BTreeSet<_> = PARLIAMENT_BODIES_V1
            .into_iter()
            .filter_map(|body| driver.state.body(body))
            .flat_map(|draw| draw.seats().iter().map(|seat| seat.member.clone()))
            .collect();
        let draw = |eligible: &[AccountId]| {
            economic_authority::voters(&*tx.world, &driver.state, &second, eligible.to_vec())
                .unwrap()
                .invited
        };
        let expected: Vec<_> = driver
            .citizens
            .iter()
            .filter(|account| {
                !seated.contains(account) && second.motion.recusals.binary_search(account).is_err()
            })
            .cloned()
            .collect();
        assert!(!seated.is_empty() && !expected.is_empty());
        assert_eq!(draw(&driver.citizens), expected);
        // Someone who joined or left since the first draw changes nothing for the others.
        let mut changed = driver.citizens.clone();
        changed.retain(|account| account != &expected[0]);
        changed.extend(
            citizens(121)
                .into_iter()
                .filter(|account| !driver.citizens.contains(account)),
        );
        assert_eq!(draw(&changed), expected[1..]);
    }

    #[test]
    fn c6_candidate_test_certificate_never_lists_or_executes_an_economic_grant() {
        assert_no_grant(assembly_driver(), 25);
    }

    #[test]
    fn c6_unanimous_final_assent_still_requires_production_authority_at_g3() {
        // The predecessor is only a reference. G3 must refuse candidate purpose
        // before looking up the prior assembly or preparing any facility effect.
        let stage = EconomicStageV1::CitizenAssent(GovernanceAttemptId::new([2; 32]));
        assert!(stage.final_stage());
        let driver = candidate_driver(stage);
        let mut seated: Vec<_> = driver
            .state
            .body(ParliamentBody::PolicyJury)
            .unwrap()
            .seats()
            .iter()
            .map(|seat| seat.member.clone())
            .collect();
        seated.sort_unstable();
        assert_eq!(seated, driver.citizens);
        assert_no_grant(driver, u32::try_from(seated.len()).unwrap());
    }

    fn assert_candidate_refusal<T>(result: Result<T, PassError>) {
        match result {
            Err(PassError::Reducer(error)) => assert_eq!(
                *error,
                Error::Purpose(ParliamentBallotPurposeErrorV1::CandidateTesting)
            ),
            Err(error) => panic!("unexpected G3 refusal {error:?}"),
            Ok(_) => panic!("G3 accepted a candidate certificate"),
        }
    }

    fn assert_no_grant(mut driver: Driver, votes: u32) {
        let id = driver.id();
        assert_eq!(
            driver.close_ballot(ParliamentBody::PolicyJury, (votes, 0, 0)),
            Ok(AnonymousBallotDecisionV1::Certified)
        );
        let at = GovernanceAnchorV1 {
            height: driver.height + 1,
            position: 7,
            timestamp_ms: driver.state.certificate().unwrap().enact_at_ms().unwrap(),
        };
        let mut rows = Rows::default();
        rows.attempts.push((id, driver.state.clone()));
        let state = rows.state_on_global_root();
        let mut block = state.block(header(at.height, at.timestamp_ms));
        let due_before = block.world.parliament_anonymous_due.get(&id).cloned();
        assert!(block.world.economic_records.is_empty());
        assert!(
            block
                .world
                .parliament_anonymous_runtime_enactments
                .is_empty()
        );
        assert!(items(&[(id, &driver.state)], at.timestamp_ms).is_empty());
        let tx = block.transaction();
        assert_candidate_refusal(authenticate(&tx, &driver.state, id, at));
        drop(tx);
        let mut results = RuntimeEnactmentResultsV1::new(at.height, at.timestamp_ms);
        assert_candidate_refusal(apply(&mut block, id, at, &mut results));
        assert!(results.is_empty());
        assert!(block.world.economic_records.is_empty());
        assert!(
            block
                .world
                .parliament_anonymous_runtime_enactments
                .is_empty()
        );
        assert_eq!(
            block.world.parliament_anonymous_due.get(&id),
            due_before.as_ref()
        );
        assert_eq!(
            block.world.parliament_anonymous_attempts.get(&id),
            Some(&driver.state)
        );
    }
}
