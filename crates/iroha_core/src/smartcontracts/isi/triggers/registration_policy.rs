//! Who may register triggers (`specs/genesis_bound_node_configuration.md`, "Trigger
//! registration").
//!
//! A trigger runs without a new transaction. A network can limit who registers one: if its genesis
//! installs `trigger_registration_policy_v1`, only the listed accounts may register triggers, add
//! repeats or write trigger metadata. The list is checked against the submitting account, in
//! addition to the ownership rules. Genesis and contracts that an enacted Parliament proposal
//! activates stay free. A network without the parameter has no such rule.

use iroha_data_model::{
    isi::error::{InstructionExecutionError as Error, InvalidParameterError},
    parameter::{CustomParameter, trigger_registration},
    prelude::AccountId,
    trigger::TriggerId,
};

use crate::{execution_attempt::json_decode_attempt_error, state::StateTransaction};

/// The contract activation that registers a manifest trigger.
#[derive(Clone, Copy)]
pub(crate) struct ManifestOrigin<'a> {
    /// The contract's exact derived subject, which may own the trigger without its own consent.
    pub(crate) subject: &'a AccountId,
    /// An enacted Parliament proposal activates the contract.
    pub(crate) enacted: bool,
}

/// What the submitting account wants to do.
#[derive(Clone, Copy)]
pub(super) enum Growth<'a> {
    Register(Option<ManifestOrigin<'a>>),
    AddRepeats,
    WriteMetadata,
}

fn refuse(message: String) -> Error {
    Error::InvalidParameter(InvalidParameterError::SmartContract(message))
}

fn read(
    state_transaction: &StateTransaction<'_, '_>,
    parameter: &CustomParameter,
    refusal: impl FnOnce(norito::json::Error) -> Error,
) -> Result<Vec<AccountId>, Error> {
    // A local refusal defers this attempt and never decides the instruction.
    trigger_registration::registrars(parameter).map_err(|error| {
        state_transaction
            .world
            .attempt_error_to_instruction_error(json_decode_attempt_error(error, refusal))
    })
}

/// Admit a new value of the list: genesis installs it, and a later change keeps it readable.
pub(crate) fn admit_parameter(
    state_transaction: &StateTransaction<'_, '_>,
    parameter: &CustomParameter,
) -> Result<(), Error> {
    if parameter.id() != trigger_registration::parameter_id() {
        return Ok(());
    }
    if !state_transaction._curr_block.is_genesis()
        && !state_transaction
            .world
            .parameters
            .get()
            .custom()
            .contains_key(parameter.id())
    {
        return Err(refuse(format!(
            "`{}` can only be installed by genesis",
            trigger_registration::PARAMETER_ID_STR
        )));
    }
    read(state_transaction, parameter, |error| {
        refuse(format!(
            "`{}` must be a JSON array of at most {} different account addresses: {error}",
            trigger_registration::PARAMETER_ID_STR,
            trigger_registration::MAX_REGISTRARS,
        ))
    })
    .map(drop)
}

/// Refuse `growth` of trigger `id` unless the network's list admits `authority`.
pub(super) fn ensure_admitted(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    id: &TriggerId,
    growth: Growth<'_>,
) -> Result<(), Error> {
    if state_transaction._curr_block.is_genesis()
        || matches!(
            growth,
            Growth::Register(Some(ManifestOrigin { enacted: true, .. }))
        )
    {
        return Ok(());
    }
    let parameters = state_transaction.world.parameters.get();
    let Some(parameter) = parameters
        .custom()
        .get(trigger_registration::parameter_id())
    else {
        return Ok(());
    };
    let name = trigger_registration::PARAMETER_ID_STR;
    let (refused, hint) = match growth {
        Growth::Register(None) => (
            format!("cannot register trigger `{id}`"),
            " A multisig contract call registers a one-time trigger, so there the multisig account itself must be listed.",
        ),
        Growth::Register(Some(_)) => (
            format!("cannot activate this contract, because its manifest declares trigger `{id}`"),
            " A contract without manifest triggers can be activated by any account.",
        ),
        Growth::AddRepeats => (format!("cannot add repeats to trigger `{id}`"), ""),
        Growth::WriteMetadata => (format!("cannot write metadata of trigger `{id}`"), ""),
    };
    let registrars = read(state_transaction, parameter, |_| {
        refuse(format!(
            "{refused}: the network parameter `{name}` is unreadable, so no account may do this until an account with CanSetParameters repairs it."
        ))
    })?;
    if registrars.contains(authority) {
        return Ok(());
    }
    Err(refuse(format!(
        "{refused}: on this network only the accounts listed in the network parameter `{name}` may do this, and the submitting account is not listed. An account with CanSetParameters can add it.{hint}"
    )))
}
