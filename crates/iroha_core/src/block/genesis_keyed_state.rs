//! A fresh Global genesis can authorize one keyed State plan, optionally including Stock.
//! The capability belongs to the original signed instruction, not to a parameter
//! value, height, account, network setting, or ordinary governance transaction.

use iroha_crypto::Algorithm;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::{SignedBlock, consensus::SumeragiRootScope},
    governance::types::RuntimeUpgradeProposal,
    isi::SetParameter,
    parameter::{
        CustomParameter, Parameter, RuntimeProvenancePolicyV1, RuntimeUpgradePolicyV1,
        system::ConsensusMode,
    },
    runtime::lifecycle::RuntimeUpgradeActionV1,
    sumeragi::epoch::BeaconEpochBindingV1,
    transaction::{Executable, SignedTransaction, signed::EncodeRefusal},
};

use super::AuthenticatedGenesisTransaction;
use crate::{
    execution_attempt::ExecutionAttemptError,
    runtime::{
        catalog::has_foundation_form,
        change_set,
        keyed_state::genesis::{self, FoundingRoot},
    },
    state::{StateTransaction, StorageReadOnly},
};

/// Selected exclusively by the authenticated genesis transaction constructor.
pub(super) struct KeyedIntent {
    instruction: usize,
    recipe: CustomParameter,
    notice: CustomParameter,
    root: FoundingRoot,
}

fn parameters(signed: &SignedTransaction) -> impl Iterator<Item = (usize, &CustomParameter)> {
    let instructions = match signed.instructions() {
        Executable::Instructions(instructions) => Some(instructions),
        _ => None,
    };
    instructions.into_iter().flat_map(|instructions| {
        instructions
            .iter()
            .enumerate()
            .filter_map(|(index, instruction)| {
                let set = instruction.as_any().downcast_ref::<SetParameter>()?;
                match set.inner() {
                    Parameter::Custom(parameter) => Some((index, parameter)),
                    _ => None,
                }
            })
    })
}

/// Check every original policy assignment, even ones following the scheduling
/// transaction. A later assignment cannot hide a provenance requirement or change
/// the notice at the founding boundary.
pub(super) fn select(
    block: &SignedBlock,
    index: usize,
    signed: &SignedTransaction,
) -> Result<Option<Box<KeyedIntent>>, String> {
    let Some((instruction, recipe)) = parameters(signed)
        .find(|(_, parameter)| parameter.id().name().as_ref() == genesis::PARAMETER)
    else {
        return Ok(None);
    };
    let mut notice = None;
    let mut root = FoundingRoot::Baseline;
    for (tx, transaction) in block.external_transactions().enumerate() {
        for (isi, parameter) in parameters(transaction) {
            if parameter.id().name().as_ref() == genesis::PARAMETER
                && (tx, isi) != (index, instruction)
            {
                return Err("genesis repeats its keyed State recipe".into());
            }
            if has_foundation_form(parameter.id()) {
                // The signed foundation, never a selection id in the recipe or a value
                // copied into World, determines which publication may be projected.
                if root != FoundingRoot::Baseline
                    || (tx, isi) >= (index, instruction)
                    || parameter != &genesis::taira_foundation()?.parameter
                {
                    return Err("a keyed State plan requires the unique signed Taira Cars foundation before its recipe or no foundation".into());
                }
                root = FoundingRoot::TairaCars;
            }
            if parameter.id() == RuntimeProvenancePolicyV1::parameter_id() {
                // Endorsements sign actual network-bound change ids. This format cannot
                // carry them before the network's own signed genesis hash exists.
                return Err("keyed State genesis cannot satisfy a provenance policy".into());
            }
            if parameter.id() == RuntimeUpgradePolicyV1::parameter_id() {
                if notice.is_some() || (tx, isi) >= (index, instruction) {
                    return Err(
                        "sign exactly one notice policy before the keyed State recipe".into(),
                    );
                }
                notice = Some(parameter);
            }
        }
    }
    let notice = notice.ok_or("keyed State genesis omits its signed runtime notice policy")?;
    if recipe.payload().get().len() > genesis::MAX_BYTES
        || notice.payload().get().len() > RuntimeUpgradePolicyV1::MAX_PAYLOAD_BYTES
    {
        return Err("oversized signed keyed State recipe or runtime notice".into());
    }
    Ok(Some(Box::new(KeyedIntent {
        instruction,
        recipe: recipe.clone(),
        notice: notice.clone(),
        root,
    })))
}

impl AuthenticatedGenesisTransaction {
    /// Schedule in the original disposable transaction, after the signed instructions
    /// have succeeded and before trigger dispatch. Failure discards the entire plan.
    pub(crate) fn schedule_keyed_state(
        &self,
        signed: &SignedTransaction,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        let Some(intent) = &self.keyed_intent else {
            return Ok(());
        };
        self.validate(signed, state)?;
        if !self.header.is_genesis()
            || state
                .genesis_execution_scope
                .as_ref()
                .and_then(|scope| scope.for_transaction(state))
                != Some(SumeragiRootScope::Global)
            || signed.authority().single_key_algorithm() != Ok(Algorithm::MlDsa)
            || !parameters(signed)
                .any(|(i, value)| i == intent.instruction && value == &intent.recipe)
        {
            return Err("keyed State requires its exact signed Global ML-DSA genesis input".into());
        }
        let hash =
            self.header.try_hash().map_err(|error| {
                match crate::tx::encode_refusal_deferral(EncodeRefusal::classify(&error)) {
                    Some(reason) => ExecutionAttemptError::Deferred(reason.into()),
                    None => ExecutionAttemptError::Rejected(error.to_string()),
                }
            })?;
        let network = NetworkId::from_genesis_hash(hash);
        // This is the authenticated original schedule, never a topology reconstructed
        // from mutable instructions, a later committee or a node's configuration.
        let epoch = state
            .native_genesis_context
            .ok_or("missing signed genesis schedule")?;
        // Authenticated from the entire original genesis before any instruction
        // executes. Only that source can opt into the PQ beacon. Reading a
        // mutable World parameter here could also depend on transaction order.
        let eligible = match (epoch.mode, epoch.authorization.beacon) {
            (ConsensusMode::Permissioned, BeaconEpochBindingV1::Bootstrap) => {
                intent.root == FoundingRoot::Baseline && epoch.committee.len() == 4
            }
            (ConsensusMode::Npos, BeaconEpochBindingV1::PqV1) => {
                iroha_model_base::topology::is_valid_committee_size(epoch.committee.len())
            }
            _ => false,
        };
        if state.network_id != network
            || epoch.network_id != network
            || !eligible
            || epoch.committee.iter().any(|member| {
                let key = member.validator.public_key();
                key.try_algorithm().ok() != Some(Algorithm::MlDsa)
                    || &AccountId::new(key.clone()) == signed.authority()
            })
            || !state.crypto_admission_policy()?.allows(Algorithm::MlDsa)
        {
            return Err(
                "keyed State genesis requires independent ML-DSA validators and either four fixed seats or signed PQ NPoS".into(),
            );
        }
        let committed = state.world.parameters.get().custom();
        let predecessor = match intent.root {
            FoundingRoot::Baseline => {
                &crate::runtime::release_catalog()
                    .map_err(|error| error.to_string())?
                    .baseline
            }
            FoundingRoot::TairaCars => {
                let foundation = genesis::taira_foundation()?;
                if committed.get(foundation.parameter.id()) != Some(&foundation.parameter)
                    || state.world.runtime_child_admin_state.get().is_some()
                    || !state
                        .world
                        .runtime_definitions
                        .iter()
                        .eq(foundation.definitions.iter())
                {
                    return Err("Stock requires the original Taira Cars foundation and its exact published definitions".into());
                }
                &foundation.selection
            }
        };
        if committed.get(intent.recipe.id()) != Some(&intent.recipe)
            || committed.get(intent.notice.id()) != Some(&intent.notice)
            || state.world.runtime_selection.get() != predecessor
            || !state.world.runtime_change_sets.is_empty()
        {
            return Err(
                "keyed State genesis requires its signed parameters and pristine predecessor"
                    .into(),
            );
        }
        let changes = genesis::reconstruct(network, intent.root, &intent.recipe)?;
        for change in changes {
            let action = RuntimeUpgradeActionV1::Schedule(change);
            // Some(empty) deliberately invokes the same provenance check as an
            // endorsed proposal. None would silently skip that check.
            let (notice, proposed_ms) = change_set::admit_proposal(&action, Some(&[]), state)
                .map_err(|error| error.to_string())?;
            change_set::enact(
                state,
                &RuntimeUpgradeProposal {
                    proposal_operator: signed.authority().clone(),
                    action,
                    notice,
                    proposed_ms,
                },
            )
            .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
