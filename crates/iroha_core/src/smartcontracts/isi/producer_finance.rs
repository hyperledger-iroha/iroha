//! Governed producer finance. An account can propose a mandate. Only the
//! authenticated final Parliament effect can install one, without moving funds.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountClass, AccountId},
    governance::{
        anonymous_ballot::{AnonymousBallotCodecErrorV1, framing::decode_enc_bounded},
        economics::{authority::EconomicActionV1, *},
    },
    isi::producer_finance::ExecuteEconomicOperationV1,
    runtime::definition::{DefinitionDescriptorV1, RootSelectionV1},
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use super::{Error, parliament_anonymous};
use crate::{
    execution_attempt::ExecutionAttemptError,
    runtime::{catalog::additions::PARLIAMENT_ECONOMICS, release_catalog},
    smartcontracts::Execute,
    state::{StateTransaction, WorldReadOnly, WorldTransaction},
};

mod book;
use RefusalV1 as R;
use book::Book;
type Result<T> = std::result::Result<T, R>;

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(R::Overflow)
}

/// The instruction, its implementation and its records must be selected together.
pub(crate) fn installed(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = release_catalog() else {
        return false;
    };
    let Some(service) = catalog
        .additions
        .iter()
        .find(|a| a.module == PARLIAMENT_ECONOMICS.module)
    else {
        return false;
    };
    let Some(DefinitionDescriptorV1::Implementation(native)) =
        catalog.definitions.get(&service.implementation)
    else {
        return false;
    };
    let wire = ExecuteEconomicOperationV1::WIRE_ID;
    native.services_profile == selection.services_profile
        && selection
            .active
            .binary_search(&service.implementation)
            .is_ok()
        && service
            .storage
            .values()
            .all(|id| selection.installed_storage.binary_search(id).is_ok())
        && selection.bindings.iter().any(|binding| {
            binding.wire_id == wire
                && binding.implementation == service.implementation
                && service.interfaces.get(wire) == Some(&binding.interface)
                && selection.active.binary_search(&binding.interface).is_ok()
        })
}

fn book_key(facility: Id) -> String {
    format!("facility/{}", hex::encode(facility))
}

fn current(world: &impl WorldReadOnly, facility: Id) -> Result<Option<Book>> {
    let Some(bytes) = world.economic_records().get(&book_key(facility)) else {
        return Ok(None);
    };
    let book: Book = read_frame(bytes)?;
    book.validate()?;
    if book.terms.facility != facility {
        return Err(R::Evidence);
    }
    Ok(Some(book))
}

/// The compare-and-set subject is the facility, including suspended and terminated mandates.
pub(crate) fn head(world: &impl WorldReadOnly, facility: Id) -> Result<Option<(u64, Id)>> {
    current(world, facility)?
        .map(|book| Ok((book.terms.sequence, book.terms.id()?)))
        .transpose()
}

/// Called by the G3 effect transaction after it authenticates the final certificate.
/// Prepare every frame before publishing the head and the immutable terms and receipt.
pub(crate) fn enact(
    world: &mut WorldTransaction<'_, '_>,
    auth: &AuthorizationV1,
    mandate: &MandateV1,
) -> Result<()> {
    if !installed(world.runtime_selection()) {
        return Err(R::Closed);
    }
    auth.validate(mandate)?;
    let mut book = match current(world, mandate.facility)? {
        None if auth.action == EconomicActionV1::Grant => Book::new(mandate)?,
        None => return Err(R::Stale),
        Some(mut book) => {
            book.successor(auth, mandate)?;
            book
        }
    };
    book.revision = add(book.revision, 1)?;
    let id = hex::encode(auth.mandate);
    let terms = format!("mandate/{id}");
    let receipt = format!("authorization/{id}");
    if world.economic_records.get(&terms).is_some()
        || world.economic_records.get(&receipt).is_some()
    {
        return Err(R::Duplicate);
    }
    let records = [
        (terms, frame(mandate)?),
        (receipt, frame(auth)?),
        (book_key(mandate.facility), frame(&book)?),
    ];
    for (key, bytes) in records {
        world.economic_records.insert(key, bytes);
    }
    Ok(())
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> std::result::Result<(), Error> {
        if !installed(state.world.runtime_selection())
            || authority.class() == AccountClass::Protocol
        {
            return Err(Error::InvariantViolation(
                "economic operation unauthorized".into(),
            ));
        }
        let operation: OperationV1 =
            decode_enc_bounded(&self.payload, "economic operation", MAX_OPERATION_BYTES).map_err(
                |error| match error {
                    AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => state
                        .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(
                            original.into(),
                        )),
                    other => Error::InvariantViolation(other.to_string().into()),
                },
            )?;
        if !matches!(operation.action, ActionV1::CreateEconomicAttempt { .. }) {
            // TODO(P12 E3): qualify funded custody, title and atomic cash settlement
            // before any order, civic transfer or monetary operation can execute.
            return Err(Error::InvariantViolation(
                "economic settlement is not qualified".into(),
            ));
        }
        let revision = current(&*state.world, operation.facility)
            .map_err(|reason| {
                Error::InvariantViolation(format!("invalid facility: {reason:?}").into())
            })?
            .map_or(0, |book| book.revision);
        if operation.operation == [0; 32]
            || operation.business != operation.facility
            || operation.prior != revision
        {
            return Err(Error::InvariantViolation(
                "invalid economic operation identity or revision".into(),
            ));
        }
        parliament_anonymous::create_economic_attempt(&operation, authority, state)
    }
}

// E3 conformance tests model proposed cash legs. They have no access to an asset handler.
#[cfg(test)]
mod loan;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
enum Cash {
    Lock(u64),
    Pay(AccountId, u64),
    Issue(AccountId, u64),
    Retire(u64),
}

#[cfg(test)]
fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(R::Overflow)
}

#[cfg(test)]
fn require(actual: &AccountId, expected: &AccountId) -> Result<()> {
    if actual != expected {
        return Err(R::Unauthorized);
    }
    Ok(())
}
