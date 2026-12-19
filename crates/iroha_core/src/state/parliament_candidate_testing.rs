//! Immutable candidate selection from the original signed genesis instruction.
//!
//! The authenticated selection is source data. Only its exact direct native Initial
//! executor frame may install the reserved parameter.
//! Contracts, callbacks, user executors and later transactions cannot install it.
//! Native replay repeats this original installation; executor reconciliation preserves
//! the reserved slot and the final genesis seal compares it to the original source.
//!
//! A second original instruction can grant one candidate activation. The grant receipt
//! belongs to the native runtime. The custom slot itself retains opaque baseline semantics.
//! It requires Global scope and the testing policy, in either instruction order.
//! Neither slot grants production qualification, SCCP or enactment authority.

use super::{StateBlock, StateTransaction, WorldReadOnly};
use crate::execution_attempt::{
    ExecutionAttemptError, genesis_read_attempt_error, json_decode_attempt_error,
    norito_decode_attempt_error,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::AccountId,
    block::{SignedBlock, consensus::SumeragiRootScope},
    governance::anonymous_ballot::{
        AnonymousBallotCodecErrorV1, AuthenticatedParliamentCandidateTestingV1,
        ParliamentCandidateTestingErrorV1, ParliamentCandidateTestingPolicyV1,
    },
    isi::{InstructionBox, SetParameter, error::InstructionExecutionError},
    parameter::{CustomParameter, Parameter},
    runtime::parliament_candidate_activation::{
        PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1, parliament_candidate_activation_grant_id_v1,
    },
    transaction::{Executable, SignedTransaction},
};
use iroha_model_base::state_path::StatePath;
use mv::storage::StorageReadOnly;

/// A native receipt bound to the genesis hash, inaccessible through custom parameters.
pub(crate) fn candidate_grant_path() -> StatePath {
    "runtime/parliament_candidate_activation/grant"
        .parse()
        .expect("fixed original grant path")
}

/// Original codec refusals retain local retry authority before error diagnostics.
pub fn candidate_policy_attempt_error(
    error: ParliamentCandidateTestingErrorV1,
) -> ExecutionAttemptError<&'static str> {
    const INVALID: &str = "Network genesis has no authenticated original candidate policy";
    match error {
        ParliamentCandidateTestingErrorV1::Genesis(error) => genesis_read_attempt_error(
            error,
            |_| "Network genesis has no authenticated original authority",
        ),
        ParliamentCandidateTestingErrorV1::Json(error) => {
            json_decode_attempt_error(error, |_| INVALID)
        }
        ParliamentCandidateTestingErrorV1::Encoding(error) => {
            norito_decode_attempt_error(error, |_| INVALID)
        }
        ParliamentCandidateTestingErrorV1::Codec(
            AnonymousBallotCodecErrorV1::DecodeUnavailable(original),
        ) => ExecutionAttemptError::Deferred(original.into()),
        _ => ExecutionAttemptError::Rejected(INVALID),
    }
}

/// A transient exact native frame, never serialized or reconstructed from a World flag.
pub(super) struct DirectCandidateTesting {
    selection: Option<AuthenticatedParliamentCandidateTestingV1>,
    signed_hash: HashOf<SignedTransaction>,
    parameter: CustomParameter,
    authority: AccountId,
}

impl StateTransaction<'_, '_> {
    /// Arm only the original explicit instruction at its authenticated source coordinate.
    pub(crate) fn arm_direct_parliament_candidate_testing(
        &mut self,
        signed: &SignedTransaction,
        authority: &AccountId,
        instruction: &InstructionBox,
        instruction_index: usize,
        direct: bool,
    ) {
        self.clear_direct_parliament_candidate_testing();
        if !direct || self.execution_callback_active() || signed.authority() != authority {
            return;
        }
        let Some(scope) = self.genesis_execution_scope.as_ref() else {
            return;
        };
        if self.current_tx_hash != Some(signed.hash())
            || self.tx_call_hash != Some(Hash::from(signed.hash_as_entrypoint()))
            || self.current_network_entrypoint_hash != Some(signed.hash_as_entrypoint())
        {
            return;
        }
        let Executable::Instructions(originals) = signed.instructions() else {
            return;
        };
        if originals.get(instruction_index) != Some(instruction) {
            return;
        }
        let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
            return;
        };
        let Parameter::Custom(parameter) = set.inner() else {
            return;
        };
        let selection = if parameter.id() == ParliamentCandidateTestingPolicyV1::parameter_id() {
            let Some(selection) = scope.candidate_testing(self) else {
                return;
            };
            if selection.source_position().1 != instruction_index
                || selection.source_entrypoint_hash() != signed.hash_as_entrypoint()
            {
                return;
            }
            Some(selection)
        } else if parameter.id() == parliament_candidate_activation_grant_id_v1()
            && parameter.payload().get() == PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1
            && scope.for_transaction(self) == Some(SumeragiRootScope::Global)
        {
            // This exact signed instruction is independent of the policy's coordinate.
            None
        } else {
            return;
        };
        self.direct_parliament_candidate_testing = Some(DirectCandidateTesting {
            selection,
            signed_hash: signed.hash(),
            parameter: parameter.clone(),
            authority: authority.clone(),
        });
    }

    /// Remove direct authority before entering any user executor, contract or callback.
    pub(crate) fn clear_direct_parliament_candidate_testing(&mut self) {
        self.direct_parliament_candidate_testing = None;
        self.direct_parliament_registration = None;
        self.direct_parliament_runtime = None;
    }

    /// Consume the exact direct marker before the parameter handler can perform any effect.
    pub(crate) fn consume_parliament_candidate_testing_parameter(
        &mut self,
        parameter: &Parameter,
        authority: &AccountId,
    ) -> Result<(), InstructionExecutionError> {
        let Parameter::Custom(parameter) = parameter else {
            return Ok(());
        };
        // Only an authenticated H1 frame can issue a receipt. An ordinary write
        // to this otherwise opaque identifier has no scheduling effect.
        let grant = self.genesis_execution_scope.is_some()
            && parameter.id() == parliament_candidate_activation_grant_id_v1()
            && parameter.payload().get() == PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1;
        if !grant && parameter.id() != ParliamentCandidateTestingPolicyV1::parameter_id() {
            return Ok(());
        }
        let original = self.direct_parliament_candidate_testing.take();
        let scope = self.genesis_execution_scope.as_ref();
        let global =
            scope.and_then(|scope| scope.for_transaction(self)) == Some(SumeragiRootScope::Global);
        let scope_selection = scope.and_then(|scope| scope.candidate_testing(self));
        if !grant && let Some(scope) = self.genesis_execution_scope.as_mut() {
            scope.clear_candidate_testing();
        }
        if self.execution_callback_active()
            || self
                .world
                .parameters
                .get()
                .custom()
                .contains_key(parameter.id())
            || !original.is_some_and(|original| {
                original.parameter == *parameter
                    && original.authority == *authority
                    && self.current_tx_hash == Some(original.signed_hash)
                    && self.tx_call_hash == self.current_network_entrypoint_hash.map(Hash::from)
                    && match original.selection {
                        None => grant && global,
                        Some(original) => {
                            !grant
                                && scope_selection.is_some_and(|selection| {
                                    selection.network_id() == original.network_id()
                                        && selection.source_position() == original.source_position()
                                        && selection.source_entrypoint_hash()
                                            == original.source_entrypoint_hash()
                                        && self.tx_call_hash
                                            == Some(Hash::from(original.source_entrypoint_hash()))
                                        && selection.policy() == original.policy()
                                })
                        }
                    }
            })
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "candidate testing requires its original one-use direct genesis instruction".into(),
            ));
        }
        if grant {
            let network = self.network_id.as_bytes().to_vec();
            self.world
                .smart_contract_state
                .insert(candidate_grant_path(), network);
        }
        Ok(())
    }
}

/// Require the sealed genesis output to reproduce the original policy and any grant.
/// Comparison uses original canonical values and introduces no second decoder.
pub fn validate_genesis_output(
    original: &SignedBlock,
    state: &StateBlock<'_>,
) -> Result<(), &'static str> {
    let policy = ParliamentCandidateTestingPolicyV1::parameter_id();
    let grant = parliament_candidate_activation_grant_id_v1();
    let custom = state.world().parameters().custom();
    let receipt = state
        .world()
        .smart_contract_state()
        .get(&candidate_grant_path());
    let mut selected = None;
    let mut consent = None;
    let mut repeated_grant = false;
    for transaction in original.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions.iter() {
            let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(parameter) = set.inner() else {
                continue;
            };
            if parameter.id() == policy && selected.replace(parameter).is_some() {
                return Err("duplicate original candidate-testing policy");
            }
            if parameter.id() == grant {
                repeated_grant |= consent.replace(parameter).is_some();
            }
        }
    }
    if custom.get(policy) != selected {
        return Err("genesis must execute exactly its original optional candidate-testing policy");
    }
    // An unrelated opaque payload, including an executor default, grants nothing.
    let consent =
        consent.filter(|p| p.payload().get() == PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1);
    if consent.is_some() {
        let network = iroha_data_model::NetworkId::from_genesis_hash(original.hash());
        if selected.is_none()
            || repeated_grant
            || custom.get(grant) != consent
            || receipt.map(Vec::as_slice) != Some(network.as_bytes().as_slice())
        {
            return Err(
                "candidate activation requires the original testing policy and grant receipt",
            );
        }
    } else if receipt.is_some() {
        return Err("candidate grant lacks an original signed instruction");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
