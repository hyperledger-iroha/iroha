//! Signed producer finance operations on the global root.
//!
//! Only a qualified parliamentary execution can publish a mandate. The signed
//! operation path can request such a vote but cannot manufacture its outcome.
//! Prepare all rows, including the receipt, before executing any cash leg.
//! Both the cash legs and the rows belong to the same State transaction.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountClass, AccountId},
    governance::economics::{
        ActionV1, AuthorizationV1, ClaimV1, CommitmentV1, FacilityReceiptV1, FinalityV1, FundingV1,
        Id, MandateV1, OperationV1, QuoteV1, RefusalV1 as R, ReleaseV1, StageV1, TotalsV1,
        authority::{EconomicActionV1, EconomicProposalV1},
        digest, frame, guidance,
    },
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::definition::{DefinitionDescriptorV1, EntrypointV1, RootSelectionV1},
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    governance::{
        economic_authority::ApprovedMandate, economic_participation::CivicStateV1,
        parliament_anonymous::qualification,
    },
    runtime::{self, catalog::additions::PARLIAMENT_ECONOMICS},
    smartcontracts::Execute,
    state::{StateReadOnly, StateTransaction, WorldReadOnly, WorldTransaction},
};

mod book;
pub(in crate::smartcontracts::isi) mod cash;
mod civic;
mod loan;
mod operations;
mod records;
#[cfg(test)]
mod tests;

use book::Book;
use cash::Cash;
use loan::Loan;
use records::{Changes, key, load};

#[cfg(test)]
use iroha_data_model::governance::economics::{read_frame, sample_mandate};

// Interrupted reads are local deferrals, never consensus-visible refusals.
type Attempt<T> = std::result::Result<T, ExecutionAttemptError<R>>;
type Result<T> = std::result::Result<T, R>;

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(R::Overflow)
}

fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(R::Limit)
}

fn require(actor: &AccountId, expected: &AccountId) -> Result<()> {
    if actor != expected || actor.class() == AccountClass::Protocol {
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
    owner.storage.contains_key("world.economic_records")
        && owner
            .storage
            .values()
            .all(|table| selection.installed_storage.binary_search(table).is_ok())
        && owner.interfaces.get(wire) == Some(&binding.interface)
        && catalog.native_module(id) == Some(owner.module)
        && native.services_profile == selection.services_profile
        && matches!(&native.entrypoint, EntrypointV1::Instructions(interfaces)
            if interfaces.binary_search(&binding.interface).is_ok())
        && selection.active.binary_search(&binding.interface).is_ok()
        && selection.active.binary_search(id).is_ok()
}

/// Governance advances the mandate sequence. Order execution cannot change that head.
pub(crate) fn head(world: &impl WorldReadOnly, facility: Id) -> Attempt<Option<(u64, Id)>> {
    let Some(book) = records::current(world, facility)? else {
        return Ok(None);
    };
    Ok(Some((book.terms.sequence, book.terms.id()?)))
}

/// Persist only the final-stage authority produced by the G3 execution owner.
pub(crate) fn enact(
    world: &mut WorldTransaction<'_, '_>,
    approval: ApprovedMandate<'_>,
) -> Attempt<()> {
    let (auth, terms) = approval.parts();
    if !installed(world.runtime_selection()) || qualification::qualified_record().is_none() {
        return Err(R::Unauthorized.into());
    }
    auth.validate(terms)?;
    let id = auth.mandate;
    let facility = terms.facility;
    let mandate_key = key("mandate", id);
    let certificate_key = key("certificate", auth.certificate);
    if world.economic_records.get(&mandate_key).is_some()
        || world.economic_records.get(&certificate_key).is_some()
    {
        return Err(R::Duplicate.into());
    }
    let mut changes = Changes::default();
    let previous = records::current(world, facility)?;
    let mut book = records::advance(previous, auth, terms)?;
    let civic_key = key("civic", facility);
    let stored = load::<CivicStateV1>(world, &civic_key)?;
    if auth.action == EconomicActionV1::Grant {
        if stored.is_some() {
            return Err(R::Conflict.into());
        }
        if let Some(initial) = civic::initial(&book)? {
            changes.put(civic_key, &initial)?;
        }
    } else {
        civic::check(&book, stored.as_ref())?;
    }
    book.revision = add(book.revision, 1)?;
    changes.put(mandate_key, &(terms.clone(), *auth))?;
    changes.put(certificate_key, &id)?;
    changes.put(key("book", facility), &book)?;
    if auth.action == EconomicActionV1::Grant {
        cash::register(world, terms)?;
    }
    changes.publish(world);
    Ok(())
}

fn refused(reason: R) -> Error {
    Error::InvariantViolation(format!("economic operation refused: {reason:?}").into())
}

fn attempt_error(
    state: &mut StateTransaction<'_, '_>,
    error: ExecutionAttemptError<Error>,
) -> Error {
    match error {
        ExecutionAttemptError::Rejected(err) => err,
        ExecutionAttemptError::Deferred(reason) => {
            let _ = state.defer_execution(reason);
            Error::InvariantViolation("economic operation read did not complete".into())
        }
    }
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(
        self,
        signer: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> std::result::Result<(), Error> {
        runtime::change_set::anonymous::require_global(state)
            .map_err(|error| attempt_error(state, error))?;
        if !installed(state.world.runtime_selection()) || signer.class() == AccountClass::Protocol {
            return Err(refused(R::Unauthorized));
        }
        let op: OperationV1 = records::input(&self.payload)
            .map_err(|error| attempt_error(state, error.map_rejection(refused)))?;
        let request = records::request_id(signer, &op).map_err(refused)?;
        let receipt_key = key("receipt", op.operation);
        if let Some(receipt) = load::<FacilityReceiptV1>(&*state.world, &receipt_key)
            .map_err(|error| attempt_error(state, error.map_rejection(refused)))?
        {
            return records::replay(&receipt, &op, request).map_err(refused);
        }
        if qualification::qualified_record().is_none() {
            return Err(refused(R::Unauthorized));
        }
        let height = state.block_height();
        let mut changes = Changes::default();
        if let ActionV1::CreateEconomicAttempt { proposal, .. } = &op.action {
            let payload = records::input::<EconomicProposalV1>(proposal)
                .map_err(|error| attempt_error(state, error.map_rejection(refused)))?;
            let terms = payload.checked_mandate().map_err(|error| {
                attempt_error(
                    state,
                    canonical_decode_attempt_error(error, |_| refused(R::InvalidTerms)),
                )
            })?;
            let book = records::current(&*state.world, op.facility)
                .map_err(|error| attempt_error(state, error.map_rejection(refused)))?;
            let receipt = operations::proposal_receipt(&op, &terms, book.as_ref(), request, height)
                .map_err(refused)?;
            changes.put(receipt_key, &receipt).map_err(refused)?;
            super::parliament_anonymous::create_economic_attempt(&op, signer, state)?;
        } else {
            let prepared = operations::prepare(state, signer, &op, height, &mut changes)
                .map_err(|error| attempt_error(state, error.map_rejection(refused)))?;
            let receipt = prepared.receipt(&op, request, height);
            changes.put(receipt_key, &receipt).map_err(refused)?;
            cash::execute(state, signer, &prepared.book, &prepared.legs)?;
        }
        changes.publish(&mut state.world);
        Ok(())
    }
}
