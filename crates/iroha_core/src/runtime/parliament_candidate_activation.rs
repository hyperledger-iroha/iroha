//! Genesis-authorized scheduling of one testing-only Parliament addition (§12.3).
//!
//! The grant and testing policy are distinct, immutable outputs of direct original
//! genesis instructions. The four current validators sign the exact addition. This
//! receipt is never consulted by purpose selection, enactment or SCCP.

use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId, ValidationFail,
    account::AccountId,
    block::consensus::SumeragiRootScope,
    governance::{
        anonymous_ballot::{ParliamentCandidateTestingPolicyV1, parliament_ballot_qualified_v1},
        types::RuntimeUpgradeProposal,
    },
    isi::{
        error::InstructionExecutionError,
        parliament_candidate_activation::ScheduleParliamentCandidateActivationV1,
    },
    runtime::{
        lifecycle::RuntimeUpgradeActionV1,
        parliament_candidate_activation::{
            ParliamentCandidateActivationCertificateV1, ParliamentCandidateActivationErrorV1,
        },
    },
};
use iroha_model_base::{chain::ChainId, state_path::StatePath};
use mv::storage::StorageReadOnly;

use super::taira_activation::AdmittedSchedule;
use crate::{
    execution_attempt::ExecutionAttemptError,
    smartcontracts::Execute,
    state::{
        StateTransaction, WorldReadOnly,
        parliament_candidate_testing::{candidate_grant_path, candidate_policy_attempt_error},
    },
};

fn certificate_path() -> StatePath {
    "runtime/parliament_candidate_activation/certificate"
        .parse()
        .expect("fixed certificate path")
}

pub(super) fn validate_context(
    received: &ParliamentCandidateActivationCertificateV1,
    world: &impl WorldReadOnly,
    chain_id: &ChainId,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    committee: &[PublicKey],
) -> Result<[u8; 32], ExecutionAttemptError<ValidationFail>> {
    let invalid = |reason: &str| {
        ValidationFail::NotPermitted(format!("Parliament candidate activation: {reason}"))
    };
    let reject = |reason: &str| ExecutionAttemptError::Rejected(invalid(reason));
    let certificate_error = |error| match error {
        ParliamentCandidateActivationErrorV1::Unavailable(original) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        error => reject(&error.to_string()),
    };
    let plan = &received.plan;
    if height <= 1
        || parliament_ballot_qualified_v1()
        || super::taira_activation::is_taira(chain_id, network)
        || &plan.chain_id != chain_id
        || plan.network_id != network
        || committee != plan.committee
        || world.runtime_child_admin_state().is_some()
        || crate::sumeragi::lanes::routing::read_routing_root_scope(world)
            .map_err(ExecutionAttemptError::Deferred)?
            != Some(SumeragiRootScope::Global)
    {
        return Err(reject(
            "requires the unqualified Global testing network and its four validators",
        ));
    }
    let custom = world.parameters().custom();
    if world
        .smart_contract_state()
        .get(&candidate_grant_path())
        .map(Vec::as_slice)
        != Some(network.as_bytes().as_slice())
    {
        return Err(reject("missing original candidate activation grant"));
    }
    let parameter = custom
        .get(ParliamentCandidateTestingPolicyV1::parameter_id())
        .ok_or_else(|| reject("missing original candidate testing policy"))?;
    ParliamentCandidateTestingPolicyV1::from_custom_parameter(parameter)
        .map_err(|error| candidate_policy_attempt_error(error).map_rejection(invalid))?;
    if now_ms == 0
        || now_ms > plan.expires_at_unix_ms
        || plan
            .change_set
            .effective_height
            .checked_sub(height)
            .is_none_or(|distance| distance < plan.notice.blocks)
    {
        return Err(reject("expired plan or insufficient scheduling notice"));
    }
    let release = super::release_catalog().map_err(|error| reject(&error.to_string()))?;
    if world
        .smart_contract_state()
        .get(&certificate_path())
        .is_some()
        || world.runtime_change_sets().iter().next().is_some()
        || world.runtime_selection() != &release.baseline
    {
        return Err(reject(
            "requires a fresh foundation with no earlier schedule",
        ));
    }
    received.verify().map_err(&certificate_error)?;
    // The authenticated Global scope above and the verified universal plan already
    // bind the root. Operator drafting would decode it again and turn a local
    // refusal under a cumulative codec budget into a rejection.
    let exact = super::draft_addition_for_selection(
        world,
        network,
        super::catalog::additions::PARLIAMENT_ANONYMOUS.module,
        plan.change_set.effective_height,
        plan.change_set.qualification,
    )
    .map_err(|error| reject(&error.to_string()))?;
    if plan.change_set != exact {
        return Err(reject(
            "change differs from the exact anonymous Parliament addition",
        ));
    }
    plan.id().map_err(certificate_error)
}

impl Execute for ScheduleParliamentCandidateActivationV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let reject = |reason: &str| {
            InstructionExecutionError::InvariantViolation(
                format!("Parliament candidate schedule: {reason}").into(),
            )
        };
        let plan = &self.certificate.plan;
        let certificate_error = |error| match error {
            ParliamentCandidateActivationErrorV1::Unavailable(original) => state
                .world
                .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(
                    original.into(),
                )),
            error => reject(&error.to_string()),
        };
        let id = plan.id().map_err(&certificate_error)?;
        if state.taira_activation_entrypoint != Some(AdmittedSchedule::ParliamentCandidate(id)) {
            return Err(reject("requires the exact signed transaction"));
        }
        let bytes = self.certificate.to_bytes().map_err(certificate_error)?;
        // Consume the one-use marker before enactment. In particular, the Taira
        // shortcut to a single support height does not apply to this addition.
        state.taira_activation_entrypoint = None;
        let action = RuntimeUpgradeActionV1::Schedule(plan.change_set.clone());
        let (notice, proposed_ms) =
            super::change_set::anonymous::admit_proposal(&action, &[], state)
                .map_err(|error| state.attempt_error_to_instruction_error(error))?;
        if plan.notice != notice {
            return Err(reject("signed notice differs from committed policy"));
        }
        super::change_set::anonymous::enact(
            state,
            &RuntimeUpgradeProposal {
                proposal_operator: authority.clone(),
                action,
                notice,
                proposed_ms,
            },
        )
        .map_err(|error| state.attempt_error_to_instruction_error(error))?;
        state
            .world
            .smart_contract_state
            .insert(certificate_path(), bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
