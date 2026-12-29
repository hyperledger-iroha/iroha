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
            test_driver::Driver,
            world_pass::tests::{Rows, header},
        },
    };
    use iroha_data_model::governance::types::RiskTierV1;

    #[test]
    fn c6_candidate_test_certificate_never_lists_or_executes_an_economic_grant() {
        let proposal = ProposalKind::EconomicMandate(Box::new(example()));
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
