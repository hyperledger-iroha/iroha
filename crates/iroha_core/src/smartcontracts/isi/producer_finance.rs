//! Governed facility records and signed proposal admission.
//!
//! Only the G3 owner publishes a facility. The signed instruction cannot
//! supply a certificate or use a stored receipt to authorize spending.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::AccountId,
    governance::economics::{self, RefusalV1 as R, authority::EconomicActionV1, *},
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::definition::RootSelectionV1,
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use crate::{
    governance::parliament_anonymous::qualification,
    runtime::{catalog::additions::PARLIAMENT_ECONOMICS, release_catalog},
    smartcontracts::Execute,
    state::{StateTransaction, WorldReadOnly},
};

mod book;
use book::Book;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, R>;

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(R::Overflow)
}

fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(R::Overflow)
}

/// Both the executable binding and its authenticated store must be installed.
pub(crate) fn installed(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = release_catalog() else {
        return false;
    };
    let Some(addition) = catalog
        .additions
        .iter()
        .find(|entry| entry.module == PARLIAMENT_ECONOMICS.module)
    else {
        return false;
    };
    let wire = ExecuteEconomicOperationV1::WIRE_ID;
    let Some(binding) = selection.bindings.iter().find(|b| b.wire_id == wire) else {
        return false;
    };
    binding.implementation == addition.implementation
        && addition.interfaces.get(wire) == Some(&binding.interface)
        && addition
            .storage
            .get("world.economic_records")
            .is_some_and(|id| selection.installed_storage.binary_search(id).is_ok())
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::producer_finance::Facility")]
struct Facility {
    authorization: AuthorizationV1,
    book: Book,
}

fn facility_key(facility: Id) -> String {
    format!("facility/{}", hex::encode(facility))
}

fn read_facility(bytes: &[u8], facility: Id) -> Result<Facility> {
    let row: Facility = economics::read_frame(bytes)?;
    row.authorization.validate(&row.book.terms)?;
    if row.authorization.facility != facility || row.authorization.action != row.book.action {
        return Err(R::Evidence);
    }
    row.book.validate()?;
    Ok(row)
}

/// Missing records alone represent absent heads. Corrupt rows must refuse admission.
pub(crate) fn head(world: &impl WorldReadOnly, facility: Id) -> Result<Option<(u64, Id)>> {
    world
        .economic_records()
        .get(&facility_key(facility))
        .map(|bytes| {
            let auth = read_facility(bytes, facility)?.authorization;
            Ok((auth.sequence, auth.mandate))
        })
        .transpose()
}

/// Prepare a replacement on a detached copy. Only the certified effect transaction
/// can publish the returned row, after its final-stage and activation checks.
pub(crate) fn prepare_mandate(
    world: &impl WorldReadOnly,
    authorization: AuthorizationV1,
    terms: &MandateV1,
) -> Result<(String, Vec<u8>)> {
    authorization.validate(terms)?;
    let key = facility_key(terms.facility);
    let book = match world.economic_records().get(&key) {
        Some(bytes) => {
            let mut row = read_facility(bytes, terms.facility)?;
            row.book.successor(&authorization, terms)?;
            row.book
        }
        None if authorization.action == EconomicActionV1::Grant => Book::new(terms)?,
        None => return Err(R::Stale),
    };
    Ok((
        key,
        economics::frame(&Facility {
            authorization,
            book,
        })?,
    ))
}

fn refused(reason: R) -> Error {
    Error::InvariantViolation(format!("economic operation: {reason:?}").into())
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> std::result::Result<(), Error> {
        if !installed(state.world.runtime_selection())
            || qualification::qualified_record().is_none()
        {
            return Err(refused(R::Closed));
        }
        crate::runtime::change_set::anonymous::require_global(state)
            .map_err(|error| state.attempt_error_to_instruction_error(error))?;
        let op = self.operation().map_err(refused)?;
        let ActionV1::CreateEconomicAttempt {
            proposal,
            attempt_sequence,
        } = &op.action
        else {
            // TODO: Bind the P12 order and civic transitions to authenticated atomic cash legs.
            return Err(refused(R::Closed));
        };
        if op.business != op.facility || op.operation == [0; 32] {
            return Err(refused(R::InvalidTerms));
        }
        let prior = head(&*state.world, op.facility)
            .map_err(refused)?
            .map_or(0, |(sequence, _)| sequence);
        if prior != op.prior {
            return Err(refused(R::Stale));
        }
        let key = format!("operation/{}", hex::encode(op.operation));
        if state.world.economic_records.get(&key).is_some() {
            return Err(refused(R::Duplicate));
        }
        super::parliament_anonymous::create_economic_attempt(
            proposal,
            *attempt_sequence,
            op.facility,
            op.mandate,
            authority,
            state,
        )?;
        state.world.economic_records.insert(key, self.payload);
        Ok(())
    }
}
