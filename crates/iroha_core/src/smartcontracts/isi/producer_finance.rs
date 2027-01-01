//! Governed SORA Parliament economic records. Only the qualified anonymous
//! enactment owner can install terms. An operation proposes one state change
//! against a specific revision. Asset movements and the receipt share the
//! transaction's rollback boundary. Evidence references never credit money.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountClass, AccountId},
    asset::{AssetBalancePolicy, AssetId, Mintable},
    governance::{
        anonymous_ballot::framing::{decode_enc_bounded, enc_bounded},
        economics::{
            authority::{EconomicActionV1, EconomicProposalV1},
            civic::*,
            *,
        },
    },
    isi::{
        error::InstructionExecutionError as Error, producer_finance::ExecuteEconomicOperationV1,
    },
    runtime::definition::{DefinitionDescriptorV1, EntrypointV1, RootSelectionV1},
};
use iroha_primitives::numeric::{Numeric, Quantity};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use super::Execute;
use crate::{
    governance::{economic_authority::ballots_bind, economic_participation::CivicStateV1},
    runtime::catalog::additions::PARLIAMENT_ECONOMICS,
    state::{StateReadOnly, StateTransaction, WorldReadOnly, WorldTransaction},
};

mod bindings;
use bindings::References;
pub(super) use bindings::kept_account;
#[cfg(test)]
use bindings::retained_account;
mod book;
mod journal;
mod loan;
pub(crate) mod office;
mod origin;
mod payout;
#[cfg(test)]
use journal::apply_entry;
use journal::{Applied, Entry, entry_key};
pub use origin::mandate_summary;
pub use payout::claimable;
mod restore;
pub(crate) use restore::validate_restore;
#[cfg(test)]
mod tests;

use RefusalV1 as R;
use book::Book;
use loan::Loan;
type Result<T> = core::result::Result<T, R>;
type Execution<T> = core::result::Result<T, Error>;

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(R::Overflow)
}
fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(R::Limit)
}
fn require(signer: &AccountId, expected: &AccountId) -> Result<()> {
    if signer != expected || signer.class() == AccountClass::Protocol {
        Err(R::Unauthorized)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
enum Cash {
    Lock(u64),
    Pay(AccountId, u64),
    Issue(AccountId, u64),
    Retire(u64),
    /// Unused money owed to the exact account that locked it.
    Refund(AccountId, u64),
    /// Recorded in the private journal. This leg stays in custody.
    Reserved(AccountId, u64),
    /// Must reach the invited citizen before the availability response.
    Advance(AccountId, u64),
}

fn quantity(n: u64, scale: u32) -> Result<Quantity> {
    Numeric::try_new(n, scale)
        .map_err(|_| R::Currency)
        .and_then(|v| Quantity::try_from_numeric(v).map_err(|_| R::Currency))
}

fn key(family: &str, id: Id) -> String {
    format!("{family}/{}", hex::encode(id))
}

// Book limits bound live producers, clusters and open schedule slots. The
// civic procedure caps cohorts, hearings and the documents in each case.
const ROW_LIMIT: usize = 4 * 1024 * 1024;

fn encode<T: norito::NoritoSerialize>(row: &T) -> Result<Vec<u8>> {
    enc_bounded(row, "economic State", ROW_LIMIT).map_err(|_| R::Capacity)
}

fn decode<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    bytes: &[u8],
) -> Result<T> {
    decode_enc_bounded(bytes, "economic State", ROW_LIMIT).map_err(|_| R::Evidence)
}

// A node-local allocation or enclosing decoder refusal is never evidence of
// a bad transaction. Preserve its original owner across the ISI boundary.
fn transaction_error(
    world: &WorldTransaction<'_, '_>,
    error: iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1,
    invalid: R,
) -> R {
    use iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1;
    if let AnonymousBallotCodecErrorV1::DecodeUnavailable(original) = error {
        world.record_execution_deferral(original);
        R::Pending
    } else {
        invalid
    }
}

fn request_frame<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    world: &WorldTransaction<'_, '_>,
    bytes: &[u8],
    limit: usize,
) -> Result<T> {
    decode_enc_bounded(bytes, "economic record", limit)
        .map_err(|e| transaction_error(world, e, R::InvalidTerms))
}

fn encode_transaction<T: norito::NoritoSerialize>(
    world: &WorldTransaction<'_, '_>,
    row: &T,
) -> Result<Vec<u8>> {
    enc_bounded(row, "economic State", ROW_LIMIT)
        .map_err(|e| transaction_error(world, e, R::Capacity))
}

fn read_transaction<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    world: &WorldTransaction<'_, '_>,
    family: &str,
    id: Id,
) -> Result<Option<T>> {
    world
        .economic_records
        .get(&key(family, id))
        .map(|bytes| request_frame(world, bytes, ROW_LIMIT))
        .transpose()
}

fn read<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    world: &impl WorldReadOnly,
    family: &str,
    id: Id,
) -> Result<Option<T>> {
    world
        .economic_records()
        .get(&key(family, id))
        .map(|bytes| decode(bytes))
        .transpose()
}

/// Whether both the economic handler and its storage were installed by this selection.
#[must_use]
pub fn installed(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = crate::runtime::release_catalog() else {
        return false;
    };
    let Some(binding) = selection
        .bindings
        .iter()
        .find(|b| b.wire_id == ExecuteEconomicOperationV1::WIRE_ID)
    else {
        return false;
    };
    // Each Parliament services profile compiles its own economic interface.
    // Check the selected owner's entrypoint, not the addition template.
    let id = &binding.implementation;
    let Some(DefinitionDescriptorV1::Implementation(native)) = catalog.definitions.get(id) else {
        return false;
    };
    storage_installed(selection)
        && catalog.native_module(id) == Some(PARLIAMENT_ECONOMICS.module)
        && native.services_profile == selection.services_profile
        && matches!(&native.entrypoint, EntrypointV1::Instructions(interfaces)
            if interfaces.binary_search(&binding.interface).is_ok())
        && selection.active.binary_search(&binding.interface).is_ok()
        && selection.active.binary_search(id).is_ok()
}

// A closed facility retains its historical evidence after the final instruction
// binding retires. The selected authenticated storage must still be available.
fn storage_installed(selection: &RootSelectionV1) -> bool {
    crate::runtime::release_catalog().is_ok_and(|catalog| {
        catalog
            .world_storage
            .get("world.economic_records")
            .is_some_and(|id| selection.installed_storage.binary_search(id).is_ok())
    })
}

/// Read the committed head while retaining a transaction's local retry owner.
pub(crate) fn transaction_head(
    world: &WorldTransaction<'_, '_>,
    facility: Id,
) -> Result<Option<(u64, Id)>> {
    read_transaction::<Book>(world, "book", facility)?
        .map(|b| {
            if b.terms.facility != facility {
                return Err(R::Evidence);
            }
            b.validate()?;
            Ok((b.terms.sequence, b.terms.id()?))
        })
        .transpose()
}

/// Read the exact prior terms inside a governance execution attempt.
pub(crate) fn transaction_mandate(
    world: &WorldTransaction<'_, '_>,
    id: Id,
) -> Result<Option<MandateV1>> {
    read_transaction(world, "terms", id)
}

/// Retrieve the exact terms of a retained mandate for independent role checks.
pub(crate) fn mandate(world: &impl WorldReadOnly, id: Id) -> Result<Option<MandateV1>> {
    read(world, "terms", id)
}

/// Reverse join from an approved final stage to its recorded terms.
pub(crate) fn authorization(
    world: &impl WorldReadOnly,
    mandate: Id,
) -> Result<Option<AuthorizationV1>> {
    read(world, "authorization", mandate)
}

/// Committed civic state for the signed status and participation projections.
/// Query handlers expose only approved public observations.
///
/// # Errors
/// Fails on malformed committed data.
pub fn civic_observation(world: &impl WorldReadOnly, facility: Id) -> Result<Option<CivicStateV1>> {
    read(world, "civic", facility)
}

/// Committed receipt for the privacy-filtered public projection.
///
/// # Errors
/// Fails if committed data is malformed.
pub fn receipt(world: &impl WorldReadOnly, operation: Id) -> Result<Option<FacilityReceiptV1>> {
    read(world, "receipt", operation)
}

/// Return the monetary position of one order at the committed view height.
/// Names, evidence, non-selected offers and personal explanations are excluded.
///
/// # Errors
/// Refuses an inconsistent order, index or mandate.
pub fn order_status(
    world: &impl WorldReadOnly,
    order: Id,
    height: u64,
) -> Result<Option<reads::OrderStatusV1>> {
    let Some(loan) = read::<Loan>(world, "order", order)? else {
        return Ok(None);
    };
    if loan.c.order != order || loan.revision == 0 {
        return Err(R::Evidence);
    }
    let terms = mandate(world, loan.c.mandate)?.ok_or(R::Evidence)?;
    loan.validate_at(&terms, height)?;
    loan.status(terms.facility, height).map(Some)
}

// Use the same financial scope for current and historical public reads.
// Otherwise two order receipts or heads could reveal one civic payment.
fn financial_totals(book: &Book) -> Result<TotalsV1> {
    let mut totals = book.totals;
    totals.reserved_payouts = sub(totals.reserved_payouts, book.civic_reserved)?;
    totals.custody = totals
        .custody
        .checked_sub(book.civic_balance)
        .and_then(|remaining| remaining.checked_sub(book.civic_reserved))
        .filter(|remaining| {
            remaining
                .checked_sub(totals.administration)
                .is_some_and(|net| net >= totals.reserved_payouts)
        })
        .ok_or(R::Evidence)?;
    Ok(totals)
}

/// Governing terms and financial balances. Custody includes administration
/// and protection, and excludes restricted civic funds.
///
/// # Errors
/// Fails if committed data is malformed.
pub fn summary(
    world: &impl WorldReadOnly,
    facility: Id,
) -> Result<Option<reads::FacilitySummaryV1>> {
    let Some(b) = read::<Book>(world, "book", facility)? else {
        return Ok(None);
    };
    let exposure = b.exposure();
    let totals = financial_totals(&b)?;
    Ok(Some((b.terms, b.action, totals, b.revision, exposure)))
}

fn has_completion(world: &impl WorldReadOnly) -> bool {
    crate::runtime::obligations::can_admit_with_completion(
        world.runtime_selection(),
        &crate::runtime::change_set::PublishedDefinitions(world.runtime_definitions()),
        ExecuteEconomicOperationV1::WIRE_ID,
    )
}

/// A finite mint budget belongs to the definition and cannot be reserved for
/// this loan. Another authorized mint could use the final token before delivery.
/// The economic book independently limits every draw and cumulative issuance.
pub(crate) fn require_productive_mintability(mode: Mintable) -> Result<()> {
    match mode {
        Mintable::Infinitely => Ok(()),
        Mintable::Not | Mintable::Once | Mintable::Limited(_) => Err(R::Currency),
    }
}

// G3 invokes this only after checking the actual certificate and its predecessors.
// The signed operation dispatcher never accepts an AuthorizationV1 from an applicant.
pub(crate) fn enact(
    world: &mut WorldTransaction<'_, '_>,
    auth: &AuthorizationV1,
    m: &MandateV1,
) -> Result<()> {
    if !installed(world.runtime_selection()) || !ballots_bind() || !has_completion(world) {
        return Err(R::Unauthorized);
    }
    auth.validate(m)?;
    let definition = world
        .asset_definition(&m.currency.asset)
        .map_err(|_| R::Currency)?;
    if definition.spec().scale() != Some(m.currency.scale)
        || definition.balance_scope_policy() != AssetBalancePolicy::Global
    {
        return Err(R::Currency);
    }
    if world
        .economic_records
        .get(&key("order", m.facility))
        .is_some()
    {
        return Err(R::Duplicate);
    }
    let previous = read_transaction::<Book>(world, "book", m.facility)?;
    let service = world
        .economic_records
        .get(&key("service", m.facility))
        .is_some();
    let mut before = References::default();
    let book = match previous {
        None if auth.action == EconomicActionV1::Grant => Book::new(m)?,
        Some(mut b) => {
            before.book(&b, service)?;
            b.successor(auth, m)?;
            b
        }
        None => return Err(R::Stale),
    };
    let origin_key = key("origin", auth.mandate);
    if world.economic_records.get(&origin_key).is_some() {
        return Err(R::Duplicate);
    }
    let mut writes = vec![
        (
            origin_key,
            encode_transaction(world, &reads::MandateSummaryV1::new(m)?)?,
        ),
        (key("book", m.facility), encode_transaction(world, &book)?),
        (key("terms", auth.mandate), encode_transaction(world, m)?),
        (
            key("authorization", auth.mandate),
            encode_transaction(world, auth)?,
        ),
        (
            key("custody", digest(&m.custody())?),
            encode_transaction(world, &m.facility)?,
        ),
    ];
    if auth.action == EconomicActionV1::Grant
        && let Some(bytes) = &m.civic_policy
    {
        writes.push((
            key("civic", m.facility),
            encode_transaction(
                world,
                &CivicStateV1::new(request_frame(world, bytes, MAX_OPERATION_BYTES)?)?,
            )?,
        ));
    }
    let mut after = References::default();
    after.book(&book, service)?;
    let mut removes = Vec::new();
    before.stage(world, after, &mut writes, &mut removes)?;
    for k in removes {
        world.economic_records.remove(k);
    }
    for (k, v) in writes {
        world.economic_records.insert(k, v);
    }
    Ok(())
}

pub(super) fn in_custody(state: &StateTransaction<'_, '_>, account: &AccountId) -> bool {
    if account.class() != AccountClass::Protocol || state.world.economic_records.is_empty() {
        return false;
    }
    digest(account).map_or(true, |id| {
        state
            .world
            .economic_records
            .get(&key("custody", id))
            .is_some()
    })
}

fn is_live(book: &Book) -> bool {
    book.live != 0 || book.totals.custody != 0
}

pub(crate) fn has_live(world: &WorldTransaction<'_, '_>) -> bool {
    world.economic_records.get(&"live".to_owned()).is_some()
}

pub(super) fn retains_asset(
    world: &impl WorldReadOnly,
    assets: &std::collections::BTreeSet<iroha_data_model::asset::AssetDefinitionId>,
) -> bool {
    assets.iter().any(|asset| {
        digest(asset).map_or(true, |id| {
            world.economic_records().get(&key("asset", id)).is_some()
        })
    })
}

fn refusal(r: R) -> Error {
    Error::InvariantViolation(format!("parliament_economics_v1/{r:?}").into())
}

fn completion(action: &ActionV1) -> bool {
    use ActionV1::*;
    match action {
        Refuse(_)
        | Release(_)
        | Expire
        | Repay(_)
        | PayFee
        | WaiveFee(_)
        | Commission(_)
        | ClaimReserved(_)
        | Workout(_)
        | WriteOff(_)
        | Recover { .. }
        | Inspect(_)
        | Dispute { .. }
        | Resolve(_)
        | Reconcile { .. }
        | Decline
        | CloseAdministration => true,
        Settlement { action, .. } => action.is_cancel(),
        Civic(frame) => CivicActionV1::from_frame(frame).is_ok_and(|a| match a {
            CivicActionV1::ReturnInvestigationFunds
            | CivicActionV1::ReturnSubscription(_)
            | CivicActionV1::ReleasePersonalBond(_)
            | CivicActionV1::RecordDraw
            | CivicActionV1::CancelReview(_) => true,
            CivicActionV1::Service(s) => {
                !matches!(s, ServiceActionV1::Fund | ServiceActionV1::Enroll)
            }
            CivicActionV1::Petition(p) => {
                !matches!(p.step, PetitionStepV1::File(_) | PetitionStepV1::Defer(_))
            }
            _ => false,
        }),
        _ => false,
    }
}

/// Classify servicing against the recorded facility. The reducer still checks
/// the exact mandate, order, revision and signer before changing any balance.
pub(crate) fn obligation_step(
    world: &WorldTransaction<'_, '_>,
    request: &ExecuteEconomicOperationV1,
) -> Option<crate::runtime::obligations::Step> {
    use crate::runtime::obligations::Step;
    use ActionV1::*;

    if !has_live(world) || !installed(world.runtime_selection()) {
        return None;
    }
    let op = request_frame::<OperationV1>(world, &request.payload, MAX_OPERATION_BYTES).ok()?;
    world.economic_records.get(&key("book", op.facility))?;
    if let Civic(bytes) = &op.action {
        let action = request_frame::<CivicActionV1>(world, bytes, MAX_CIVIC_COMMAND_BYTES).ok()?;
        if matches!(action, CivicActionV1::FundInvestigations(_)) {
            world.economic_records.get(&key("service", op.facility))?;
            let row = read_transaction::<CivicStateV1>(world, "civic", op.facility).ok()??;
            return row
                .funds_pending_hearings(&action, None)
                .then_some(Step::Complete);
        }
    }
    if completion(&op.action) {
        return Some(Step::Complete);
    }
    match op.action {
        // An existing order can still need external cover before Start or
        // Release. Only Cancel qualified as completion above. A new pledge
        // may advance admitted work, but cannot run under completion-only.
        Quote(_)
        | Choose(_)
        | Approve { .. }
        | Subscribe
        | Reserve
        | Deposit
        | Start
        | Settlement { .. } => {
            world.economic_records.get(&key("order", op.business))?;
            Some(Step::Continue)
        }
        _ => None,
    }
}

fn account_cash(b: &mut Book, cash: &[Cash]) -> Result<()> {
    // A single atomic payment may pass through a full vault. Check every
    // debit in order and bound the balance committed after all legs settle.
    let mut custody = u128::from(b.totals.custody);
    for movement in cash {
        custody = match movement {
            Cash::Lock(n) => custody.checked_add(u128::from(*n)).ok_or(R::Overflow)?,
            Cash::Pay(_, n) | Cash::Advance(_, n) | Cash::Refund(_, n) | Cash::Retire(n) => {
                custody.checked_sub(u128::from(*n)).ok_or(R::Limit)?
            }
            Cash::Issue(..) | Cash::Reserved(..) => custody,
        };
    }
    let custody = u64::try_from(custody).map_err(|_| R::Overflow)?;
    if custody
        < add(
            add(b.totals.administration, b.civic_balance)?,
            b.totals.reserved_payouts,
        )?
    {
        return Err(R::Limit);
    }
    // Principal is either outstanding, collected once, or still lost. Junior
    // capital returns to its owner even when senior principal is retired.
    let t = b.totals;
    let lost = add(
        sub(t.realized, t.recovered)?,
        sub(t.junior_lost, t.junior_recovered)?,
    )?;
    let collected = add(t.retired, t.returned)?;
    if add(add(collected, t.outstanding)?, lost)? != t.released
        || (b.terms.funding == FundingV1::Productive && t.returned > t.junior_released)
    {
        return Err(R::Evidence);
    }
    b.totals.custody = custody;
    Ok(())
}

fn custody_balance(world: &impl WorldReadOnly, terms: &MandateV1) -> Quantity {
    let vault = AssetId::new(terms.currency.asset.clone(), terms.custody());
    world
        .assets()
        .get(&vault)
        .map_or_else(Quantity::zero, |value| value.as_ref().clone())
}

struct Prepared {
    writes: Vec<(String, Vec<u8>)>,
    removes: Vec<String>,
    cash: Vec<Cash>,
    terms: MandateV1,
    receipt: FacilityReceiptV1,
    expected_balance: Quantity,
}

fn prepare(
    state: &StateTransaction<'_, '_>,
    signer: &AccountId,
    op: &OperationV1,
) -> Result<Prepared> {
    use ActionV1::*;
    let world = &*state.world;
    let height = state._curr_block.height().get();
    if op.operation == [0; 32] || op.business == [0; 32] {
        return Err(R::InvalidTerms);
    }
    if world
        .economic_records
        .get(&key("receipt", op.operation))
        .is_some()
    {
        return Err(R::Duplicate);
    }
    let mut b: Book = read_transaction(world, "book", op.facility)?.ok_or(R::Unauthorized)?;
    let m = transaction_mandate(world, op.mandate)?.ok_or(R::Stale)?;
    if m.facility != op.facility
        || m.id()? != op.mandate
        || &m.root != state.network_id().as_bytes()
    {
        return Err(R::Stale);
    }
    let admission = has_completion(world);
    if !matches!(op.action, Civic(_)) && !admission && !completion(&op.action) {
        return Err(R::Closed);
    }
    b.validate()?;
    if read_transaction::<Id>(world, "custody", digest(&m.custody())?)? != Some(m.facility) {
        return Err(R::Evidence);
    }
    // Unsolicited funds cannot count as a deposit or cover another facility.
    let surplus = custody_balance(world, &m)
        .checked_sub(&quantity(b.totals.custody, m.currency.scale)?)
        .map_err(|_| R::Evidence)?;
    let service_key = key("service", op.facility);
    let had_service = world.economic_records.get(&service_key).is_some();
    let mut service = had_service;
    let was_live = is_live(&b) || had_service;
    let mut before = References::default();
    let mut after = References::default();
    before.book(&b, had_service)?;
    let mut writes = Vec::new();
    let mut removes = Vec::new();
    let mut observation = None;
    let mut hearing_funding = false;
    let civic = if let Civic(bytes) = &op.action {
        if b.administrator.is_none() {
            return Err(R::Closed);
        }
        if bytes.len() > MAX_CIVIC_COMMAND_BYTES {
            return Err(R::Limit);
        }
        let mut row: CivicStateV1 =
            read_transaction(world, "civic", op.facility)?.ok_or(R::Unauthorized)?;
        if before.civic(&row)? != had_service {
            return Err(R::Evidence);
        }
        let action = request_frame(world, bytes, MAX_CIVIC_COMMAND_BYTES)?;
        hearing_funding = had_service && row.funds_pending_hearings(&action, Some(height));
        if (!admission || !b.administration_ready() || !b.admits(height))
            && !completion(&op.action)
            && !hearing_funding
        {
            return Err(R::Closed);
        }
        let filing_sponsor = if matches!(
            &action,
            CivicActionV1::Petition(PetitionCommandV1 {
                step: PetitionStepV1::File(_),
                ..
            })
        ) {
            state.admitted_fee_sponsor().map_err(|_| R::Evidence)?
        } else {
            None
        };
        observation = Some(journal::CivicInputs {
            pulse: row.sync_pulse(state)?,
            filing_sponsor: filing_sponsor.cloned(),
        });
        let outcome = row.apply_with_filing_sponsor(signer, height, action, filing_sponsor)?;
        service = after.civic(&row)?;
        if service != had_service {
            if service {
                writes.push((service_key, encode_transaction(world, &op.facility)?));
            } else {
                removes.push(service_key);
            }
        }
        writes.push((key("civic", op.facility), encode_transaction(world, &row)?));
        Some((outcome, row.escrow_balance()?))
    } else {
        None
    };
    let active = b.terms.id()?;
    let previous = if op.business == op.facility {
        None
    } else {
        if matches!(op.action, Apply(_))
            && world
                .economic_records
                .get(&key("book", op.business))
                .is_some()
        {
            return Err(R::Duplicate);
        }
        read_transaction::<Loan>(world, "order", op.business)?
    };
    if let Some(loan) = &previous {
        before.order(loan, &m)?;
    }
    let prior_totals = b.totals;
    let expected_civic = civic.as_ref().map(|(_, balance)| *balance);
    let mut payouts = payout::Changes::default();
    let Applied {
        receipt,
        cash,
        order,
    } = journal::apply_with_payouts(
        &mut b,
        &m,
        signer,
        op,
        previous,
        (
            height,
            journal::CivicStep {
                had_service,
                hearing_funding,
                outcome: civic.map(|(outcome, _)| outcome),
            },
        ),
        |book, legs| {
            payouts.settle(
                book,
                op,
                signer,
                legs,
                |owner| payout::balance(world, op.facility, owner),
                |prior, owner, amount| payout::blocked(state, &m, signer, prior, owner, amount),
            )
        },
    )?;
    payouts.stage(
        world,
        op.facility,
        &mut before,
        &mut after,
        &mut writes,
        &mut removes,
    )?;
    if expected_civic.is_some_and(|balance| balance != b.civic_balance) {
        return Err(R::Evidence);
    }
    if matches!(op.action, SealClearing(_)) {
        let k = clearing_key(&m);
        if world.economic_records.get(&k).is_some() {
            return Err(R::Duplicate);
        }
        // Reject the entire seal before it consumes the policy's one use.
        // Subscription still has to acquire each title against current State.
        b.check_seal_availability(
            |id| {
                world.economic_records.get(&key("order", id)).is_some()
                    || world.economic_records.get(&key("book", id)).is_some()
            },
            |id| world.economic_records.get(&key("title", id)).is_some(),
        )?;
        let ledger = read_transaction(world, "origin", op.mandate)?.ok_or(R::Evidence)?;
        let updated = origin::seal(ledger, &m, op.mandate, b.clearing_outcomes(height)?)?;
        writes.push((
            key("origin", op.mandate),
            encode_transaction(world, &updated)?,
        ));
        writes.push((k, encode_transaction(world, &op.operation)?));
    }
    if let Observe(x) = &op.action {
        writes.push((key("vintage", op.operation), encode_transaction(world, x)?));
    }
    if let Some(loan) = order {
        let ledger = read_transaction(world, "origin", op.mandate)?.ok_or(R::Evidence)?;
        let updated = origin::post(&ledger, &m, op, &loan, prior_totals, b.totals)?;
        writes.push((
            key("origin", op.mandate),
            encode_transaction(world, &updated)?,
        ));
        after.order(&loan, &m)?;
        if matches!(op.action, Apply(_)) {
            writes.push((due_key(&loan.c), encode_transaction(world, &op.business)?));
        }
        if let Settlement { action, .. } = &op.action
            && let Some(title) = action.title()
        {
            let k = key("title", title);
            if world.economic_records.get(&k).is_some() {
                return Err(R::Conflict);
            }
            writes.push((k, encode_transaction(world, &op.business)?));
        }
        // Register one global title before locking cash. Individual claims
        // cannot be registered again under a different parent order.
        if matches!(op.action, Subscribe) {
            for k in encumbrances(&loan.c) {
                if world.economic_records.get(&k).is_some() {
                    return Err(R::Conflict);
                }
                writes.push((k, encode_transaction(world, &op.business)?));
            }
        }
        if loan.stage == StageV1::Closed {
            removes.push(due_key(&loan.c));
            if matches!(op.action, Expire) && !loan.has_paid() {
                for k in encumbrances(&loan.c) {
                    if world
                        .economic_records
                        .get(&k)
                        .map(|r| request_frame::<Id>(world, r, ROW_LIMIT))
                        .transpose()?
                        == Some(op.business)
                    {
                        removes.push(k);
                    }
                }
            }
        }
        writes.push((key("order", op.business), encode_transaction(world, &loan)?));
    }
    journal::stage_availability(world, op, b.entries, &mut writes)?;
    let entry = Entry {
        active,
        signer: signer.clone(),
        request: op.clone(),
        cash: cash.clone(),
        observation,
    };
    writes.push((
        entry_key(op.facility, b.entries),
        encode_transaction(world, &entry)?,
    ));
    writes.push((
        key("receipt", op.operation),
        encode_transaction(world, &receipt)?,
    ));
    after.book(&b, service)?;
    before.stage(world, after, &mut writes, &mut removes)?;
    if was_live != (is_live(&b) || service) {
        for k in ["live".to_owned(), key("asset", digest(&m.currency.asset)?)] {
            let count = world
                .economic_records()
                .get(&k)
                .map(|v| request_frame::<u64>(world, v, ROW_LIMIT))
                .transpose()?
                .unwrap_or(0);
            let next = if was_live {
                sub(count, 1)?
            } else {
                add(count, 1)?
            };
            if next == 0 {
                removes.push(k);
            } else {
                writes.push((k, encode_transaction(world, &next)?));
            }
        }
    }
    writes.push((key("book", op.facility), encode_transaction(world, &b)?));
    let expected_balance = surplus
        .checked_add(&quantity(b.totals.custody, m.currency.scale)?)
        .map_err(|_| R::Overflow)?;
    Ok(Prepared {
        writes,
        removes,
        cash,
        terms: m,
        receipt,
        expected_balance,
    })
}

fn encumbered_titles(c: &CommitmentV1) -> impl Iterator<Item = Id> + '_ {
    std::iter::once(c.title).chain(c.schedule.iter().map(|v| v.id))
}

fn encumbrances(c: &CommitmentV1) -> impl Iterator<Item = String> + '_ {
    encumbered_titles(c).map(|id| key("title", id))
}
// This policy may be sealed only once per facility, even after a later
// amendment returns to the same allocation rule or a different officer.
fn clearing_key(m: &MandateV1) -> String {
    format!(
        "clearing/{}/{}",
        hex::encode(m.facility),
        hex::encode(m.rules.priority)
    )
}

fn due_key(c: &CommitmentV1) -> String {
    format!("due/{:020}/{}", c.due, hex::encode(c.order))
}

impl Execute for ExecuteEconomicOperationV1 {
    fn execute(self, a: &AccountId, state: &mut StateTransaction<'_, '_>) -> Execution<()> {
        if !installed(state.world.runtime_selection()) {
            return Err(refusal(R::Closed));
        }
        if a.class() == AccountClass::Protocol {
            return Err(refusal(R::Unauthorized));
        }
        if let Err(e) = crate::runtime::change_set::anonymous::require_global(state) {
            return Err(match e {
                crate::execution_attempt::ExecutionAttemptError::Rejected(e) => e,
                crate::execution_attempt::ExecutionAttemptError::Deferred(r) => {
                    let _ = state.defer_execution(r);
                    refusal(R::Pending)
                }
            });
        }
        let op: OperationV1 =
            request_frame(&state.world, &self.payload, MAX_OPERATION_BYTES).map_err(refusal)?;
        if let ActionV1::CreateEconomicAttempt {
            proposal,
            attempt_sequence,
        } = &op.action
        {
            use iroha_data_model::governance::{
                anonymous_ballot::checked_anonymous_governance_attempt_id_v1,
                types::{ProposalContentId, ProposalKind},
            };

            let p: EconomicProposalV1 =
                request_frame(&state.world, proposal, MAX_OPERATION_BYTES).map_err(refusal)?;
            let terms: MandateV1 =
                request_frame(&state.world, &p.motion.mandate, MAX_OPERATION_BYTES)
                    .map_err(refusal)?;
            if op.facility != terms.facility
                || op.business != op.facility
                || op.mandate != terms.id().map_err(refusal)?
                || op.prior.checked_add(1) != Some(terms.sequence)
            {
                return Err(refusal(R::Stale));
            }
            // Keep the same proposal lineage across retries. Each signed submission
            // names its exact anonymous attempt, including the retry sequence.
            let kind = ProposalKind::EconomicMandate(Box::new(p));
            let attempt = ProposalContentId::derive_checked_v1(&kind)
                .and_then(|id| checked_anonymous_governance_attempt_id_v1(id, *attempt_sequence))
                .map_err(|original| {
                    state.attempt_error_to_instruction_error(
                        crate::execution_attempt::canonical_decode_attempt_error(original, |_| {
                            refusal(R::InvalidTerms)
                        }),
                    )
                })?;
            if op.operation != attempt.into_bytes() {
                return Err(refusal(R::Stale));
            }
            return super::parliament_anonymous::create_economic_attempt(
                proposal,
                *attempt_sequence,
                a,
                state,
            );
        }
        if let ActionV1::AcceptOffice { motion } = &op.action {
            return office::accept(state, a, &op, motion);
        }
        let p = prepare(state, a, &op).map_err(refusal)?;
        let asset = &p.terms.currency.asset;
        let definition = state.world.asset_definition(asset)?;
        if definition.balance_scope_policy() != AssetBalancePolicy::Global
            || state.numeric_spec_for(asset)?.scale() != Some(p.terms.currency.scale)
        {
            return Err(refusal(R::Currency));
        }
        if p.terms.funding == FundingV1::Productive
            && let Err(error) = crate::state::validate_network_xor_asset(&*state.world, asset)
        {
            return Err(match error {
                crate::execution_attempt::ExecutionAttemptError::Rejected(e) => e,
                crate::execution_attempt::ExecutionAttemptError::Deferred(r) => {
                    let _ = state.defer_execution(r);
                    refusal(R::Pending)
                }
            });
        }
        // Recheck before accepting a new credit application or committing any
        // capital. A grant alone does not retain the definition. Existing
        // payments, recoveries, and refunds require no new mint authority.
        if p.terms.funding == FundingV1::Productive
            && matches!(
                op.action,
                ActionV1::Apply(_)
                    | ActionV1::SealClearing(_)
                    | ActionV1::Subscribe
                    | ActionV1::Reserve
                    | ActionV1::Deposit
                    | ActionV1::Start
            )
        {
            require_productive_mintability(definition.mintable()).map_err(refusal)?;
        }
        if !p.cash.is_empty() {
            super::helpers::ensure_custody_account(&p.terms.custody(), state)?;
        }
        for leg in p.cash {
            if matches!(leg, Cash::Reserved(..)) {
                continue;
            }
            let spending = VerifiedMovement {
                action: leg,
                terms: &p.terms,
                actor: a,
                receipt: &p.receipt,
            };
            super::asset::isi::execute_economic_movement(state, spending)?;
        }
        if custody_balance(&*state.world, &p.terms) != p.expected_balance {
            return Err(refusal(R::Evidence));
        }
        for k in p.removes {
            state.world.economic_records.remove(k);
        }
        for (k, v) in p.writes {
            state.world.economic_records.insert(k, v);
        }
        Ok(())
    }
}

/// Single-use private capability created only by the checked operation above.
pub(super) struct VerifiedMovement<'a> {
    action: Cash,
    terms: &'a MandateV1,
    actor: &'a AccountId,
    receipt: &'a FacilityReceiptV1,
}

/// All payments from custody, including refunds and claims, enforce receiver controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CashPurpose {
    Funding,
    Payment,
}

pub(super) enum Movement {
    Transfer(AssetId, AssetId, Quantity, CashPurpose),
    Supply(AssetId, Quantity, bool),
}

impl VerifiedMovement<'_> {
    pub(super) fn redeem(
        self,
        state: &StateTransaction<'_, '_>,
    ) -> Execution<(AccountId, Vec<u8>, Movement)> {
        let m = self.terms;
        if &m.root != state.network_id().as_bytes()
            || self.receipt.height != state._curr_block.height().get()
            || m.id().map_err(refusal)? != self.receipt.mandate
            || state
                .world
                .economic_records
                .get(&key("receipt", self.receipt.operation))
                .is_some()
        {
            return Err(refusal(R::Stale));
        }
        let asset = |a| AssetId::new(m.currency.asset.clone(), a);
        let vault = asset(m.custody());
        let amount = |n| quantity(n, m.currency.scale).map_err(refusal);
        let leg = match self.action {
            Cash::Lock(n) => Movement::Transfer(
                asset(self.actor.clone()),
                vault,
                amount(n)?,
                CashPurpose::Funding,
            ),
            Cash::Pay(to, n) | Cash::Advance(to, n) | Cash::Refund(to, n) => {
                Movement::Transfer(vault, asset(to), amount(n)?, CashPurpose::Payment)
            }
            Cash::Reserved(..) => return Err(refusal(R::Evidence)),
            Cash::Issue(to, n) => Movement::Supply(asset(to), amount(n)?, true),
            Cash::Retire(n) => Movement::Supply(vault, amount(n)?, false),
        };
        if matches!(leg, Movement::Supply(..)) && m.funding != FundingV1::Productive {
            return Err(refusal(R::Unauthorized));
        }
        Ok((
            self.actor.clone(),
            encode_transaction(&state.world, self.receipt).map_err(refusal)?,
            leg,
        ))
    }
}
