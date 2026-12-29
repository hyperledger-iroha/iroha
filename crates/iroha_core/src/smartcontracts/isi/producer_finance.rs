//! Governed economic mandates. Only the authenticated Parliament effect can
//! install a mandate. An order projection has no authority to move assets.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountClass, AccountId},
    governance::{
        anonymous_ballot::{AnonymousBallotCodecErrorV1, framing::decode_enc_bounded},
        economics::{authority::EconomicActionV1, *},
    },
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::definition::{DefinitionDescriptorV1, EntrypointV1, RootSelectionV1},
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use crate::{
    execution_attempt::ExecutionAttemptError,
    governance::parliament_anonymous::qualification,
    runtime::{self, catalog::additions::PARLIAMENT_ECONOMICS},
    smartcontracts::Execute,
    state::{StateReadOnly as _, StateTransaction, WorldReadOnly, WorldTransaction},
};

mod book;
mod loan;
#[cfg(test)]
mod tests;

use RefusalV1 as R;
use book::Book;
use loan::Loan;

type Result<T> = std::result::Result<T, R>;

#[derive(Debug, PartialEq, Eq)]
enum Cash {
    Lock(u64),
    Pay(AccountId, u64),
    Issue(AccountId, u64),
    Retire(u64),
}

fn add(left: u64, right: u64) -> Result<u64> {
    left.checked_add(right).ok_or(R::Overflow)
}

fn sub(left: u64, right: u64) -> Result<u64> {
    left.checked_sub(right).ok_or(R::Overflow)
}

fn require(signer: &AccountId, expected: &AccountId) -> Result<()> {
    if signer != expected || signer.class() == AccountClass::Protocol {
        return Err(R::Unauthorized);
    }
    Ok(())
}

/// An active interface and its installed table must belong to the same addition.
pub(crate) fn installed(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = runtime::release_catalog() else {
        return false;
    };
    let Some(owner) = catalog
        .additions
        .iter()
        .find(|a| a.module == PARLIAMENT_ECONOMICS.module)
    else {
        return false;
    };
    let wire = ExecuteEconomicOperationV1::WIRE_ID;
    let Some(binding) = selection.bindings.iter().find(|b| b.wire_id == wire) else {
        return false;
    };
    // Activating Parliament can replace the native implementation with one
    // compiled for the new services profile while preserving its module.
    let id = &binding.implementation;
    let Some(DefinitionDescriptorV1::Implementation(native)) = catalog.definitions.get(id) else {
        return false;
    };
    owner
        .storage
        .get("world.economic_records")
        .is_some_and(|table| selection.installed_storage.binary_search(table).is_ok())
        && owner.interfaces.get(wire) == Some(&binding.interface)
        && catalog.native_module(id) == Some(owner.module)
        && native.services_profile == selection.services_profile
        && matches!(&native.entrypoint, EntrypointV1::Instructions(interfaces)
            if interfaces.binary_search(&binding.interface).is_ok())
        && selection.active.binary_search(&binding.interface).is_ok()
        && selection.active.binary_search(id).is_ok()
}

fn book_key(facility: Id) -> String {
    format!("facility/{}", hex::encode(facility))
}

fn load_book(world: &impl WorldReadOnly, facility: Id) -> Result<Option<Book>> {
    let Some(bytes) = world.economic_records().get(&book_key(facility)) else {
        return Ok(None);
    };
    let book: Book = read_frame(bytes)?;
    if book.terms.facility != facility {
        return Err(R::Evidence);
    }
    book.validate()?;
    Ok(Some(book))
}

/// The governance head follows mandate succession, independently of order revisions.
pub(crate) fn head(world: &impl WorldReadOnly, facility: Id) -> Result<Option<(u64, Id)>> {
    load_book(world, facility)?
        .map(|book| Ok((book.terms.sequence, book.terms.id()?)))
        .transpose()
}

/// Apply only the checked result supplied by the G3 effect transaction.
pub(crate) fn enact(
    world: &mut WorldTransaction<'_, '_>,
    authorization: &AuthorizationV1,
    mandate: &MandateV1,
) -> Result<()> {
    if qualification::qualified_record().is_none() {
        return Err(R::Unauthorized);
    }
    record_mandate(world, authorization, mandate)
}

/// Publish the facility revision, immutable terms and authorization atomically.
fn record_mandate(
    world: &mut WorldTransaction<'_, '_>,
    auth: &AuthorizationV1,
    mandate: &MandateV1,
) -> Result<()> {
    if !installed(world.runtime_selection()) {
        return Err(R::Closed);
    }
    auth.validate(mandate)?;
    let mut book = match load_book(world, mandate.facility)? {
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

fn refused(reason: R) -> Error {
    Error::InvariantViolation(format!("producer finance: {reason:?}").into())
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> std::result::Result<(), Error> {
        if !installed(state.world.runtime_selection())
            || qualification::qualified_record().is_none()
            || authority.class() == AccountClass::Protocol
        {
            return Err(refused(R::Unauthorized));
        }
        runtime::change_set::anonymous::require_global(state)
            .map_err(|error| state.attempt_error_to_instruction_error(error))?;
        let op: OperationV1 =
            decode_enc_bounded(&self.payload, "economic record", MAX_OPERATION_BYTES).map_err(
                |error| match error {
                    AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => state
                        .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(
                            original.into(),
                        )),
                    _ => refused(R::InvalidTerms),
                },
            )?;
        if op.operation == [0; 32] || op.facility == [0; 32] || op.mandate == [0; 32] {
            return Err(refused(R::InvalidTerms));
        }
        let replay = format!("operation/{}", hex::encode(op.operation));
        if state.world.economic_records.get(&replay).is_some() {
            return Err(refused(R::Duplicate));
        }
        let current = load_book(&*state.world, op.facility).map_err(refused)?;
        if matches!(op.action, ActionV1::CreateEconomicAttempt { .. }) {
            if op.business != op.facility || op.prior != current.map_or(0, |book| book.revision) {
                return Err(refused(R::Stale));
            }
            let request = frame(&digest(&op).map_err(refused)?).map_err(refused)?;
            super::parliament_anonymous::create_economic_attempt(&op, authority, state)?;
            state.world.economic_records.insert(replay, request);
            return Ok(());
        }
        let book = current.ok_or_else(|| refused(R::Unauthorized))?;
        if &book.terms.root != state.network_id().as_bytes() {
            return Err(refused(R::Unauthorized));
        }
        let previous = state
            .world
            .economic_records
            .get(&format!("order/{}", hex::encode(op.business)));
        project(
            book,
            previous.map(Vec::as_slice),
            authority,
            &op,
            state.block_height(),
        )
        .map_err(refused)?;
        // TODO(P12 E3): publish the projection only together with authenticated
        // title custody, the complete cash legs and their replay receipt.
        Err(refused(R::Closed))
    }
}

/// Check the candidate against private copies. No partially checked mutation can
/// escape if a later role, limit, or cash-leg check refuses the operation.
fn project(
    mut book: Book,
    previous: Option<&[u8]>,
    signer: &AccountId,
    op: &OperationV1,
    height: u64,
) -> Result<()> {
    let terms = book.terms.clone();
    if op.facility != terms.facility || op.mandate != terms.id()? {
        return Err(R::Stale);
    }
    match &op.action {
        ActionV1::Observe(observation) => {
            require(signer, &terms.publisher)?;
            if op.business != terms.facility || op.prior != book.revision {
                return Err(R::Stale);
            }
            book.observe(*observation, height)
        }
        ActionV1::Apply(commitment) => {
            if previous.is_some() || op.prior != 0 || op.business != commitment.order {
                return Err(R::Stale);
            }
            if !book.admits(height) {
                return Err(R::Closed);
            }
            Loan::open(commitment.clone(), &terms, signer, height)?.validate(&terms)
        }
        _ => {
            let mut loan: Loan = read_frame(previous.ok_or(R::Stale)?)?;
            loan.validate(&terms)?;
            loan.step(&mut book, &terms, signer, op, height, &mut Vec::new())
        }
    }
}
