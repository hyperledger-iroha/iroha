//! Governed producer finance, funded from existing balances only.
//!
//! Only G3 can install a mandate. Orders retain their original mandate through
//! amendments and servicing. All changes are prepared before custody is touched,
//! then published in the same state transaction as the asset movements.
use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountClass, AccountId},
    asset::{AssetBalancePolicy, AssetId},
    governance::{
        anonymous_ballot::{
            AnonymousBallotCodecErrorV1,
            framing::{decode_enc_bounded, enc_bounded},
        },
        economics::{
            authority::{EconomicActionV1, EconomicProposalV1},
            civic::CivicActionV1,
            *,
        },
    },
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::definition::RootSelectionV1,
};
use iroha_primitives::numeric::{Numeric, Quantity};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use super::Execute;
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    governance::economic_participation::CivicStateV1,
    runtime,
    state::{StateReadOnly, StateTransaction, WorldReadOnly, WorldTransaction},
};
use RefusalV1 as R;
use book::Book;
use loan::Loan;

mod book;
mod loan;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, R>;
type Execution = std::result::Result<(), Error>;

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(R::Overflow)
}
fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(R::Limit)
}
fn require(actual: &AccountId, expected: &AccountId) -> Result<()> {
    if actual != expected {
        return Err(R::Unauthorized);
    }
    Ok(())
}
fn refused(reason: R) -> Error {
    Error::InvariantViolation(format!("producer finance: {reason:?}").into())
}

#[derive(Debug, PartialEq, Eq)]
enum Cash {
    Lock(u64),
    Pay(AccountId, u64),
    Issue(AccountId, u64),
    Retire(u64),
}

/// The selected implementation, interface and persistent store must agree.
pub(crate) fn installed(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = runtime::release_catalog() else {
        return false;
    };
    let Some(def) = catalog
        .additions
        .iter()
        .find(|d| d.module == runtime::catalog::additions::PARLIAMENT_ECONOMICS.module)
    else {
        return false;
    };
    let wire = ExecuteEconomicOperationV1::WIRE_ID;
    def.storage
        .get("world.economic_records")
        .is_some_and(|s| selection.installed_storage.binary_search(s).is_ok())
        && selection.bindings.iter().any(|b| {
            b.wire_id == wire
                && def.interfaces.get(wire) == Some(&b.interface)
                && b.implementation == def.implementation
        })
        && runtime::obligations::executable(selection, wire)
}

// A book or civic ledger aggregates multiple bounded commands. Use a separate
// bound for those internal rows, never for incoming instructions.
const MAX_ROW_BYTES: usize = 1024 * 1024;
fn key(kind: &str, id: Id) -> String {
    format!("{kind}/{}", hex::encode(id))
}
fn row<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>> {
    enc_bounded(value, "economic state", MAX_ROW_BYTES).map_err(|_| R::Capacity)
}
fn load<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
    world: &impl WorldReadOnly,
    key: &str,
) -> Result<T> {
    let bytes = world
        .economic_records()
        .get(&key.to_owned())
        .ok_or(R::Evidence)?;
    decode_enc_bounded(bytes, "economic state", MAX_ROW_BYTES).map_err(|_| R::Evidence)
}
fn vacant(world: &impl WorldReadOnly, key: &String) -> Result<()> {
    if world.economic_records().get(key).is_some() {
        return Err(R::Duplicate);
    }
    Ok(())
}
fn authorized(world: &impl WorldReadOnly, id: Id) -> Result<(MandateV1, AuthorizationV1)> {
    let pair: (MandateV1, AuthorizationV1) = load(world, &key("mandate", id))?;
    pair.1.validate(&pair.0)?;
    if pair.1.mandate != id {
        return Err(R::Evidence);
    }
    Ok(pair)
}
fn current(world: &impl WorldReadOnly, facility: Id) -> Result<Book> {
    let book: Book = load(world, &key("book", facility))?;
    book.validate()?;
    let (terms, auth) = authorized(world, book.terms.id()?)?;
    if terms.facility != facility
        || terms != book.terms
        || auth.action != book.action
        || book.totals.custody < add(book.totals.administration, book.civic_balance)?
    {
        return Err(R::Evidence);
    }
    Ok(book)
}

/// Parliament compares the installed mandate head, independent of loan activity.
pub(crate) fn head(world: &impl WorldReadOnly, facility: Id) -> Result<Option<(u64, Id)>> {
    if world
        .economic_records()
        .get(&key("book", facility))
        .is_none()
    {
        return Ok(None);
    }
    let book = current(world, facility)?;
    Ok(Some((book.terms.sequence, book.terms.id()?)))
}

fn funded(world: &impl WorldReadOnly, m: &MandateV1) -> Result<()> {
    if m.funding != FundingV1::Subscribed {
        return Err(R::Unauthorized);
    }
    let asset = world
        .asset_definition(&m.currency.asset)
        .map_err(|_| R::Currency)?;
    if asset.balance_scope_policy() != AssetBalancePolicy::Global
        || asset.spec().scale() != Some(m.currency.scale)
    {
        return Err(R::Currency);
    }
    Ok(())
}

/// Called only by the certificate owner after the final stage, on its checked head.
pub(crate) fn enact(
    world: &mut WorldTransaction<'_, '_>,
    auth: &AuthorizationV1,
    m: &MandateV1,
) -> Result<()> {
    if !installed(world.runtime_selection()) {
        return Err(R::Unauthorized);
    }
    auth.validate(m)?;
    funded(world, m)?;
    let mandate_key = key("mandate", auth.mandate);
    vacant(world, &mandate_key)?;
    let book_key = key("book", m.facility);
    let mut records = Vec::new();
    let book = if auth.action == EconomicActionV1::Grant {
        vacant(world, &book_key)?;
        let escrow = custody_key(&AssetId::new(m.currency.asset.clone(), m.custody()));
        vacant(world, &escrow)?;
        records.push((escrow, row(&m.facility)?));
        if let Some(bytes) = &m.civic_policy {
            let name = key("civic", m.facility);
            vacant(world, &name)?;
            records.push((name, row(&CivicStateV1::new(read_frame(bytes)?)?)?));
        }
        Book::new(m)?
    } else {
        let mut book = current(world, m.facility)?;
        book.successor(auth, m)?;
        book
    };
    records.push((mandate_key, row(&(m.clone(), auth.clone()))?));
    records.push((book_key, row(&book)?));
    for (name, bytes) in records {
        world.economic_records.insert(name, bytes);
    }
    Ok(())
}

fn civic_step(
    tx: &StateTransaction<'_, '_>,
    book: &mut Book,
    signer: &AccountId,
    h: u64,
    bytes: &[u8],
    cash: &mut Vec<Cash>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let policy = book.terms.civic_policy.as_deref().ok_or(R::Unauthorized)?;
    let mut state: CivicStateV1 = load(&*tx.world, &key("civic", book.terms.facility))?;
    state.validate()?;
    if frame(state.policy())? != policy || state.escrow_balance()? != book.civic_balance {
        return Err(R::Evidence);
    }
    let action = CivicActionV1::from_frame(bytes)?;
    if !book.admits(h)
        && matches!(
            action,
            CivicActionV1::Accredit(_)
                | CivicActionV1::Confirm(_)
                | CivicActionV1::FundInvestigations(_)
                | CivicActionV1::Subscribe(_)
                | CivicActionV1::ApplyForBacking
                | CivicActionV1::Service(
                    civic::ServiceActionV1::Fund | civic::ServiceActionV1::Enroll
                )
                | CivicActionV1::Petition(civic::PetitionCommandV1 {
                    step: civic::PetitionStepV1::File(_),
                    ..
                })
        )
    {
        return Err(R::Closed);
    }
    state.sync_pulse(tx)?;
    let receipt = state.apply(signer, h, action)?;
    if let Some(t) = &receipt.transfer {
        let custody = book.terms.custody();
        if t.from == custody {
            cash.push(Cash::Pay(t.to.clone(), t.amount));
        } else if t.from == *signer && t.to == custody {
            cash.push(Cash::Lock(t.amount));
        } else {
            return Err(R::Unauthorized);
        }
    }
    book.civic_balance = state.escrow_balance()?;
    Ok((row(&state)?, frame(&receipt)?))
}

// Every order and civic case requires the administration reserve, which remains
// earmarked through the final dispute even after termination. V1 does not
// authorize spending or returning that reserve. Keep one bounded census key.
const FUNDED: &str = "funded";
pub(crate) fn has_obligations(world: &impl WorldReadOnly) -> bool {
    world.economic_records().get(&FUNDED.to_owned()).is_some()
}

fn custody_key(id: &AssetId) -> String {
    format!(
        "custody/{}/{}",
        hex::encode(id.account().id_bytes().as_bytes()),
        id.definition().canonical_address()
    )
}

/// Delegated asset permissions never authorize spending a facility's reserves.
pub(super) fn is_custody_asset(world: &impl WorldReadOnly, id: &AssetId) -> bool {
    id.account().class() == AccountClass::Protocol
        && world.economic_records().get(&custody_key(id)).is_some()
}

/// Only a checked transition in this module can construct a settlement leg.
pub(super) struct SettlementLeg {
    signer: AccountId,
    source: AssetId,
    destination: AssetId,
    amount: Quantity,
    request: Id,
    lock: bool,
}
impl SettlementLeg {
    pub(super) fn into_parts(self) -> (AccountId, AssetId, AssetId, Quantity, Id, bool) {
        (
            self.signer,
            self.source,
            self.destination,
            self.amount,
            self.request,
            self.lock,
        )
    }
}

fn quantity(n: u64, m: &MandateV1) -> Result<Quantity> {
    Quantity::try_from_numeric(Numeric::new(i128::from(n), m.currency.scale))
        .map_err(|_| R::Currency)
}

struct Changes {
    records: Vec<(String, Vec<u8>)>,
    release_title: Option<String>,
    legs: Vec<SettlementLeg>,
    escrow: AssetId,
    expected: Quantity,
}

fn balance(world: &impl WorldReadOnly, asset: &AssetId) -> Quantity {
    world
        .assets()
        .get(asset)
        .map_or_else(Quantity::zero, |a| a.as_ref().clone())
}

impl Changes {
    fn new(world: &impl WorldReadOnly, book: &Book) -> Result<Self> {
        let m = &book.terms;
        funded(world, m)?;
        if load::<Id>(
            world,
            &custody_key(&AssetId::new(m.currency.asset.clone(), m.custody())),
        )? != m.facility
        {
            return Err(R::Evidence);
        }
        let escrow = AssetId::new(m.currency.asset.clone(), m.custody());
        let expected = balance(world, &escrow);
        if expected < quantity(book.totals.custody, m)? {
            return Err(R::Evidence);
        }
        Ok(Self {
            records: Vec::new(),
            release_title: None,
            legs: Vec::new(),
            escrow,
            expected,
        })
    }

    fn settle(
        &mut self,
        book: &mut Book,
        signer: &AccountId,
        request: Id,
        cash: Vec<Cash>,
    ) -> Result<()> {
        let m = &book.terms;
        for movement in cash {
            let (party, n, lock) = match movement {
                Cash::Lock(n) => (signer.clone(), n, true),
                Cash::Pay(to, n) => (to, n, false),
                Cash::Issue(..) | Cash::Retire(_) => return Err(R::Unauthorized),
            };
            if n == 0 || party.class() == AccountClass::Protocol {
                return Err(R::InvalidTerms);
            }
            let external = AssetId::new(m.currency.asset.clone(), party);
            let amount = quantity(n, m)?;
            let (source, destination) = if lock {
                book.totals.custody = add(book.totals.custody, n)?;
                self.expected = self
                    .expected
                    .checked_add(&amount)
                    .map_err(|_| R::Overflow)?;
                (external, self.escrow.clone())
            } else {
                book.totals.custody = sub(book.totals.custody, n)?;
                self.expected = self.expected.checked_sub(&amount).map_err(|_| R::Limit)?;
                (self.escrow.clone(), external)
            };
            self.legs.push(SettlementLeg {
                signer: signer.clone(),
                source,
                destination,
                amount,
                request,
                lock,
            });
        }
        if book.totals.custody < add(book.totals.administration, book.civic_balance)? {
            return Err(R::Limit);
        }
        book.validate()
    }

    fn order(
        &mut self,
        world: &impl WorldReadOnly,
        book: &mut Book,
        op: &OperationV1,
        signer: &AccountId,
        h: u64,
        cash: &mut Vec<Cash>,
    ) -> Result<(u64, StageV1)> {
        let name = key("order", op.business);
        let mut loan = if let ActionV1::Apply(c) = &op.action {
            vacant(world, &name)?;
            if op.prior != 0
                || c.order != op.business
                || op.mandate != book.terms.id()?
                || c.mandate != op.mandate
            {
                return Err(R::Stale);
            }
            if !book.admits(h) || book.administrator.is_none() {
                return Err(R::Closed);
            }
            book.live = add(book.live, 1)?;
            Loan::open(c.clone(), &book.terms, signer, h)?
        } else {
            let mut loan: Loan = load(world, &name)?;
            let (m, _) = authorized(world, op.mandate)?;
            let previous = loan.stage;
            loan.step(book, &m, signer, op, h, cash)?;
            let title = key("title", loan.c.title);
            if previous != StageV1::Reserved && loan.stage == StageV1::Reserved {
                // Claims stay consumed even after a title is discharged.
                for index in std::iter::once(title.clone())
                    .chain(loan.c.schedule.iter().map(|claim| key("claim", claim.id)))
                {
                    vacant(world, &index)?;
                    self.records.push((index, row(&op.business)?));
                }
            }
            if loan.stage == StageV1::Closed
                || (loan.stage == StageV1::Impaired && loan.lost == loan.recovered)
            {
                book.live = sub(book.live, 1)?;
                if !matches!(previous, StageV1::Quoting | StageV1::Selected) {
                    if load::<Id>(world, &title)? != op.business {
                        return Err(R::Evidence);
                    }
                    self.release_title = Some(title);
                }
            }
            loan
        };
        loan.revision = add(loan.revision, 1)?;
        self.records.push((name, row(&loan)?));
        Ok((loan.revision, loan.stage))
    }

    fn commit(self, state: &mut StateTransaction<'_, '_>) -> Execution {
        if !self.legs.is_empty() {
            super::helpers::ensure_custody_account(self.escrow.account(), state)?;
            for leg in self.legs {
                super::asset::isi::execute_producer_finance_transfer(state, leg)?;
            }
            if balance(&*state.world, &self.escrow) != self.expected {
                return Err(refused(R::Evidence));
            }
        }
        if let Some(title) = self.release_title {
            state.world.economic_records.remove(title);
        }
        for (key, value) in self.records {
            state.world.economic_records.insert(key, value);
        }
        Ok(())
    }
}

fn prepare(
    tx: &StateTransaction<'_, '_>,
    op: &OperationV1,
    signer: &AccountId,
    h: u64,
    request: Id,
) -> Result<Changes> {
    let world = &*tx.world;
    if matches!(
        op.action,
        ActionV1::FundAdministration | ActionV1::Apply(_) | ActionV1::Reserve | ActionV1::Subscribe
    ) && !runtime::obligations::can_admit_with_completion(
        world.runtime_selection(),
        &runtime::change_set::PublishedDefinitions(world.runtime_definitions()),
        ExecuteEconomicOperationV1::WIRE_ID,
    ) {
        return Err(R::Closed);
    }
    let mut book = current(world, op.facility)?;
    if &book.terms.root != tx.network_id().as_bytes() {
        return Err(R::Stale);
    }
    let mut changes = Changes::new(world, &book)?;
    let mut cash = Vec::new();
    let mut civic = None;
    book.revision = add(book.revision, 1)?;
    let (revision, stage) = if op.business == op.facility {
        if op.mandate != book.terms.id()? || add(op.prior, 1)? != book.revision {
            return Err(R::Stale);
        }
        match &op.action {
            ActionV1::FundAdministration => {
                require(signer, &book.terms.manager)?;
                if !book.admits(h) {
                    return Err(R::Closed);
                }
                if book.administrator.is_some() {
                    return Err(R::Duplicate);
                }
                if !has_obligations(world) {
                    changes
                        .records
                        .push((FUNDED.to_owned(), row(&op.facility)?));
                }
                book.administrator = Some(signer.clone());
                book.totals.administration = book.terms.limits.administration;
                cash.push(Cash::Lock(book.totals.administration));
            }
            ActionV1::Observe(x) => {
                require(signer, &book.terms.publisher)?;
                book.observe(*x, h)?;
            }
            ActionV1::Civic(bytes) => {
                if book.administrator.is_none() {
                    return Err(R::Pending);
                }
                let (state, receipt) = civic_step(tx, &mut book, signer, h, bytes, &mut cash)?;
                changes.records.push((key("civic", op.facility), state));
                civic = Some(receipt);
            }
            _ => return Err(R::InvalidTerms),
        }
        (book.revision, StageV1::Facility)
    } else {
        changes.order(world, &mut book, op, signer, h, &mut cash)?
    };
    changes.settle(&mut book, signer, request, cash)?;
    let receipt = FacilityReceiptV1 {
        request,
        facility: op.facility,
        mandate: op.mandate,
        business: op.business,
        operation: op.operation,
        height: h,
        revision,
        stage,
        totals: book.totals,
        civic,
    };
    changes
        .records
        .push((key("book", op.facility), row(&book)?));
    changes
        .records
        .push((key("operation", op.operation), row(&receipt)?));
    Ok(changes)
}

fn decode<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
    bytes: &[u8],
    state: &mut StateTransaction<'_, '_>,
) -> std::result::Result<T, Error> {
    decode_enc_bounded(bytes, "economic operation", MAX_OPERATION_BYTES).map_err(
        |error| match error {
            AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => state
                .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(
                    original.into(),
                )),
            _ => refused(R::InvalidTerms),
        },
    )
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(self, authority: &AccountId, state: &mut StateTransaction<'_, '_>) -> Execution {
        runtime::change_set::anonymous::require_global(state)
            .map_err(|e| state.attempt_error_to_instruction_error(e))?;
        if authority.class() == AccountClass::Protocol
            || !installed(state.world.runtime_selection())
        {
            return Err(refused(R::Unauthorized));
        }
        let op: OperationV1 = decode(&self.payload, state)?;
        if [op.business, op.mandate, op.facility, op.operation].contains(&[0; 32]) {
            return Err(refused(R::InvalidTerms));
        }
        let operation = key("operation", op.operation);
        vacant(&*state.world, &operation).map_err(refused)?;
        let request = digest(&(
            authority.clone(),
            Id::from(iroha_crypto::Hash::new(&self.payload)),
        ))
        .map_err(refused)?;
        // A registered terminal effect can execute under an older binding. It
        // cannot convert new financing into completion of that earlier contract.
        let canonical = state.world.runtime_selection.canonical();
        if !installed(canonical) {
            return Err(refused(R::Unauthorized));
        }
        if !canonical.restrictions.is_empty() {
            let instruction = self.into();
            runtime::resolve(
                &instruction,
                canonical,
                state._curr_block.height().get(),
                || runtime::obligations::step(&instruction, &state.world),
            )?;
        }
        if let ActionV1::CreateEconomicAttempt {
            proposal,
            attempt_sequence,
        } = &op.action
        {
            let payload: EconomicProposalV1 = decode(proposal, state)?;
            let m = payload.checked_mandate().map_err(|e| {
                state.attempt_error_to_instruction_error(canonical_decode_attempt_error(e, |_| {
                    refused(R::InvalidTerms)
                }))
            })?;
            funded(&*state.world, &m).map_err(refused)?;
            let prior = head(&*state.world, op.facility).map_err(refused)?;
            if op.facility != m.facility
                || op.business != m.facility
                || op.mandate != m.id().map_err(refused)?
                || state.network_id().as_bytes() != &m.root
                || op.prior != prior.map_or(0, |v| v.0)
                || m.predecessor != prior.map(|v| v.1)
            {
                return Err(refused(R::Stale));
            }
            let identity = row(&request).map_err(refused)?;
            super::parliament_anonymous::create_economic_attempt(
                proposal,
                *attempt_sequence,
                authority,
                state,
            )?;
            state.world.economic_records.insert(operation, identity);
            return Ok(());
        }
        let h = state._curr_block.height().get();
        prepare(state, &op, authority, h, request)
            .map_err(refused)?
            .commit(state)
    }
}
