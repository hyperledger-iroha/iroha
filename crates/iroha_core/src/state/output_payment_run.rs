//! Execute consecutive ordinary payments as one State child.
//!
//! The ordinary executor runs the first payment of a payer. When its completed
//! child passes the payment audit, that payer's later payments of the same asset
//! under the same signed terms need no new account, permission or fee decision:
//! only balances and one supply have changed since. A payer who first appears
//! after the ordinary prefix gets the same execution and audit one step early,
//! in a child that is always dropped, so that its payment need not end a run.
//! Each new recipient first passes the complete ordinary transfer preparation.
//! A run then projects every balance in input order on the State thread. Workers
//! build every per-input artefact, and one child writes the net balances.
//!
//! A run either applies completely or leaves no trace. Whatever it cannot prove
//! goes to the ordinary executor in the original order, which also owns every
//! rejection, limit result and diagnosis.

use super::*;
use crate::{
    fastpq::{
        FastpqCapturedTranscriptSource, PoseidonDigestScratch,
        source_reservation::entry_bundle::MeasuredEntryBundle,
    },
    queue::policy_route::PhysicalExecutionPolicyRoute,
    smartcontracts::isi::asset::isi as asset_isi,
    state::fastpq_quantity_capture::ordered::run::{
        ObservedPayment, PaymentFacts, PreparedQuantityRow, ProjectedPayment, Recipient, RunLedger,
        map_bytes,
    },
    status::NexusFeeEvent,
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetId, instructions::TransferAsset},
    block::{consensus::NexusFeeReceipt, output_budget::MeasuredNetworkRow},
    events::{
        SharedDataEvent,
        data::prelude::{
            AssetDefinitionEvent, AssetDefinitionTotalQuantityChanged, AssetEvent, DataEvent,
            DomainEvent,
        },
    },
    fastpq::{
        FastpqExecutionEffectContextV1, FastpqSourceExecutionEntryV1, TransferDeltaTranscript,
        TransferTranscript,
    },
    isi::TransferBox,
    transaction::{Executable, SignedTransaction},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;
use rayon::prelude::*;
use std::collections::BTreeMap;

/// Below this length the ordinary executor is at least as fast.
pub(super) const MIN_RUN: usize = 32;
/// Bound the disposable projection and artefacts of one run.
const MAX_RUN: usize = 4_096;
/// Inputs inspected from the start of a block before runs are considered.
///
/// Half of them must repeat an earlier payment's terms. At most `PAYERS` can be
/// a payer's first, so a full sample from that many payers always passes.
const REPEAT_SAMPLE: usize = 2 * RunLedger::PAYERS;
/// Runs in a row that may end at a payer without a slot before the block stops
/// auditing its payments. Each of them doubles the ordinary share after it.
const CROWDED_TRIES: usize = 4;
const WORKER_GRAIN: usize = 16;
/// Execution memory that stays free beside a complete run.
///
/// An ordinary payment briefly holds a pending journal and archive row, its
/// shorter tape and its write permits beside the storage it retains. A run
/// needs none of them. Without this much room to spare it could finish where
/// the ordinary executor defers or records an archive refusal.
pub(super) const ORDINARY_HEADROOM: usize = 1024 * 1024;

/// The sole direct transfer of a signature without optional inputs.
fn plain_payment(signed: &SignedTransaction) -> Option<&TransferAsset> {
    let payload = signed.payload();
    let Executable::Instructions(list) = &payload.instructions else {
        return None;
    };
    let [instruction] = list.as_ref() else {
        return None;
    };
    if !payload.metadata.is_empty()
        || payload.attachments.is_some()
        || payload.fee_payment.sponsor_program().is_some()
    {
        return None;
    }
    let any = instruction.as_any();
    match any.downcast_ref::<TransferBox>() {
        Some(TransferBox::Asset(transfer)) => Some(transfer),
        Some(_) => None,
        None => any.downcast_ref::<TransferAsset>(),
    }
}

/// Whether two payments have the same signed terms apart from the recipient,
/// the amount, the time and the nonce. The sample confers no admission.
fn same_terms(known: &SignedTransaction, signed: &SignedTransaction) -> bool {
    let boxed = |signed: &SignedTransaction| match signed.instructions() {
        Executable::Instructions(list) => list
            .first()
            .is_some_and(|instruction| instruction.as_any().is::<TransferBox>()),
        _ => false,
    };
    let (x, y) = (known.payload(), signed.payload());
    boxed(known) == boxed(signed)
        && x.authority == y.authority
        && x.domain == y.domain
        && x.time_to_live_ms == y.time_to_live_ms
        && x.nonce.is_some() == y.nonce.is_some()
        && x.fee_payment == y.fee_payment
        // Independent admission binds each witness to its account by hash.
        // Ordinary execution also compares it with the retained controller.
        && known.carried_authority_witness() == signed.carried_authority_witness()
}

/// Whether an event is the fee debit of this exact balance.
fn is_fee_debit(event: &DataEvent, fee: &AssetId, amount: &Quantity) -> bool {
    let event = match event {
        DataEvent::Asset(event) => event,
        DataEvent::Domain(DomainEvent::Asset(scoped)) => &scoped.event,
        _ => return false,
    };
    matches!(event, AssetEvent::Removed(change) if &change.asset == fee && &change.amount == amount)
}

/// The definition total carried by a supply event.
fn total_of(event: &DataEvent) -> Option<&AssetDefinitionTotalQuantityChanged> {
    let event = match event {
        DataEvent::AssetDefinition(event) => event,
        DataEvent::Domain(DomainEvent::AssetDefinition(scoped)) => &scoped.event,
        _ => return None,
    };
    match event {
        AssetDefinitionEvent::TotalQuantityChanged(total) => Some(total),
        _ => None,
    }
}

/// Rebuild a supply event with its original routing and a later total.
fn with_total(event: &DataEvent, total: &Quantity) -> DataEvent {
    let mut event = event.clone();
    let inner = match &mut event {
        DataEvent::AssetDefinition(event) => Some(event),
        DataEvent::Domain(DomainEvent::AssetDefinition(scoped)) => Some(&mut scoped.event),
        _ => None,
    };
    if let Some(AssetDefinitionEvent::TotalQuantityChanged(changed)) = inner {
        changed.total_amount = total.clone();
    }
    event
}

/// Reproduce the bare V1 authority preimage of `crate::fastpq::authority_digest`
/// in stack scratch. Neither the prepared account row nor the burn cache can
/// establish the provenance of an observation. A scratch miss declines reuse.
fn payment_digests_match(
    signer: &AccountId,
    fee: &AssetId,
    amount: &Quantity,
    transcript_authority: Hash,
    effect_authority: Hash,
    burn_authorization: Hash,
) -> bool {
    // The compact AccountId payload is an eight-byte count and 50 ID bytes.
    let mut bytes = [0; 64];
    let Ok(Some(len)) = norito::codec::encode_adaptive_into_scratch(signer, &mut bytes) else {
        return false;
    };
    let authority = Hash::new_from_chunks(&[b"iroha:fastpq:v1:authority|", &bytes[..len]]);
    transcript_authority == authority
        && effect_authority == authority
        && asset_isi::payment_burn_authorization(signer, fee, amount) == Some(burn_authorization)
}

/// Two mistaken consumers of the same prepared account row still disagree
/// with the independent canonical signer digest.
#[test]
fn payment_audit_requires_the_actual_signer_and_burn() {
    use iroha_data_model::asset::AssetDefinitionId;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    let definition = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap();
    let fee = AssetId::of(definition, ALICE_ID.clone());
    let one = Quantity::one();
    let signer = crate::fastpq::authority_digest(&ALICE_ID);
    let other = crate::fastpq::authority_digest(&BOB_ID);
    let burn = asset_isi::payment_burn_authorization(&ALICE_ID, &fee, &one).unwrap();
    let wrong_burn = asset_isi::payment_burn_authorization(&ALICE_ID, &fee, &2_u32.into()).unwrap();
    let matches = |transcript, effect, authorization| {
        payment_digests_match(&ALICE_ID, &fee, &one, transcript, effect, authorization)
    };
    assert!(matches(signer, signer, burn));
    assert!(!matches(other, signer, burn));
    assert!(!matches(signer, other, burn));
    assert!(!matches(other, other, burn));
    assert!(!matches(signer, signer, wrong_burn));
}

/// Everything one audited payment fixes for its payer's later payments.
struct PlainPayment {
    observed: ObservedPayment,
    shape: PaymentShape,
}

/// Parts of a payment that do not depend on its recipient, amount or position.
struct PaymentShape {
    routing: RoutingDecision,
    policy: PhysicalExecutionPolicyRoute,
    /// Encoded width of the amount, if the fee schedule prices signed bytes.
    priced_width: Option<usize>,
    /// Largest fee admission may demand before the principal moves.
    signed_reserve: u64,
    receipt: NexusFeeReceipt,
    transcript: TransferTranscript,
    /// Domain that owns the transferred definition and routes its events.
    domain: Option<DomainId>,
    supply_event: SharedDataEvent,
    fee_debit: SharedDataEvent,
    fee_event: NexusFeeEvent,
    #[cfg(feature = "telemetry")]
    block_fee: Quantity,
    gas: u64,
    controller_record_gas: u64,
}

/// One ordinary attempt's answer for its producer.
///
/// An attempt that leaves it empty changed something else, was rejected or was
/// no plain payment. No earlier repeatable payment survives such an attempt.
#[derive(Default)]
pub(in crate::state::output_capacity::producer) struct PaymentObservation(Option<PlainPayment>);

impl PaymentObservation {
    /// Audit a completed child immediately before its application or disposal.
    pub(super) fn capture(
        &mut self,
        attempt: &OutputTransaction<'_, '_>,
        input: &TransactionEntrypoint,
        row: &ExecutionOutputV1,
        work: &CompletedOutputWork,
        routing: RoutingDecision,
        policy: &CapturedNetworkPolicyRoute,
    ) {
        // Take the whole policy pool, as other local work could at this point.
        #[cfg(test)]
        let _held = probe::STARVE.get().then(|| {
            let pool = crate::execution_attempt::policy_decode_pool(&attempt.transaction.world);
            pool.try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
                .expect("the rest of the policy pool")
        });
        self.0 = PlainPayment::audit(attempt, input, row, work, routing, policy);
    }
}

impl PlainPayment {
    /// Read only what this child staged. A stored policy decodes from a finite
    /// local pool, and a refusal there would defer the payment itself, so every
    /// policy question waits for the disposable child in `admit_recipients`.
    fn audit(
        attempt: &OutputTransaction<'_, '_>,
        input: &TransactionEntrypoint,
        row: &ExecutionOutputV1,
        work: &CompletedOutputWork,
        routing: RoutingDecision,
        policy: &CapturedNetworkPolicyRoute,
    ) -> Option<Self> {
        let TransactionEntrypoint::External(signed) = input else {
            return None;
        };
        let payment = plain_payment(signed)?;
        let transaction = &attempt.transaction;
        let call = Hash::from(input.execution_call_hash());
        let observed = ObservedPayment::from_pending(transaction, &call)?;
        let balances = observed.assets();
        let [source, destination, fee] = &balances;
        let currency = fee.definition();
        if source.account() != signed.authority()
            || &payment.destination != destination.account()
            || &payment.object != observed.amount()
            || !transaction.applied_one_plain_payment(&call, &balances, currency)
            || !attempt.witness.holds_only_transcripts()
            || work.confidential_operations != 0
            || work.verify_calls != 0
            || work.proof_bytes != 0
            || work.confidential_gas != 0
        {
            return None;
        }
        let receipt = row.result().nexus_fee_receipt()?.clone();
        let fee_event = transaction.pending_nexus_fee_event.clone()?;
        if &successful_row(
            row.network_index()?,
            Some(receipt.clone()),
            row.trigger_lifecycle().is_some(),
        ) != row
            || receipt.source_id != *Hash::from(input.hash()).as_ref()
            || &receipt.fee_amount != observed.fee()
            || &receipt.fee_asset_id != currency
            || !matches!(&fee_event, NexusFeeEvent::Charged { amount, .. } if amount == observed.fee())
        {
            return None;
        }
        let domain = transaction
            .world
            .asset_definition_domains
            .get(source.definition())
            .cloned();
        let [removed, added, transferred, total, debit] =
            transaction.world.external_event_buf.as_slice()
        else {
            return None;
        };
        let movement = asset_isi::numeric_asset_transfer_events(
            domain.as_ref(),
            source.clone(),
            destination.clone(),
            observed.amount().clone(),
        );
        let shared = |event: &EventBox| match event {
            EventBox::Data(event) => Some(event.clone()),
            _ => None,
        };
        let supply_event = shared(total)?;
        let fee_debit = shared(debit)?;
        let supply = total_of(supply_event.as_ref())?;
        if [removed, added, transferred]
            .into_iter()
            .zip(&movement)
            .any(|(event, expected)| {
                !shared(event).is_some_and(|event| event.as_ref() == expected.as_ref())
            })
            || &supply.asset_definition != currency
            || Some(&supply.total_amount)
                != transaction
                    .world
                    .asset_definitions
                    .get(currency)
                    .map(iroha_data_model::asset::AssetDefinition::total_quantity)
            || !is_fee_debit(fee_debit.as_ref(), fee, observed.fee())
        {
            return None;
        }
        // Admission compares the opening fee balance with a bound that never
        // exceeds these signed limits. Requiring all of them is stricter.
        let mut signed_reserve = 0_u64;
        for limit in signed.fee_payment_intent().charge_limits() {
            if &limit.asset_definition_id != currency || limit.max_amount.scale() != 0 {
                return None;
            }
            let units = limit.max_amount.mantissa().try_to_u64()?;
            signed_reserve = signed_reserve.checked_add(units)?;
        }
        let [transcript] = transaction.pending_transfer_transcripts.as_slice() else {
            return None;
        };
        let [delta] = transcript.deltas.as_slice() else {
            return None;
        };
        // The worker's independent computation must reproduce this original.
        if transcript.poseidon_preimage_digest.is_none()
            || asset_isi::user_payment_authorization(source, destination, delta)
                != Some(observed.transfer_authorization())
            || !payment_digests_match(
                signed.authority(),
                fee,
                &receipt.fee_amount,
                transcript.authority_digest,
                observed.authority_digest(),
                observed.burn_authorization(),
            )
        {
            return None;
        }
        Some(Self {
            shape: PaymentShape {
                routing,
                policy: (*policy).physical()?,
                priced_width: (!receipt.schedule.per_byte_fee.is_zero())
                    .then(|| payment.object.mantissa().twos_byte_len()),
                signed_reserve,
                receipt,
                transcript: transcript.clone(),
                domain,
                supply_event,
                fee_debit,
                fee_event,
                #[cfg(feature = "telemetry")]
                block_fee: transaction.pending_block_fee_amount.clone(),
                gas: work.gas,
                controller_record_gas: work.controller_record_gas,
            },
            observed,
        })
    }
}

/// A success with no trigger, callback or contract effect. Workers start
/// without a receipt and bind one to the actual signed input in the model.
fn successful_row(
    index: u32,
    receipt: Option<NexusFeeReceipt>,
    lifecycle: bool,
) -> ExecutionOutputV1 {
    let mut result = TransactionResult::new(Ok(Vec::new()));
    result.set_nexus_fee_receipt(receipt);
    lifecycle::empty(
        network_result_row(None, index, result, Vec::new()),
        lifecycle,
    )
}

/// One ordinary observation and all decisions still covered by it.
struct RetainedPayer<'source> {
    signed: &'source SignedTransaction,
    facts: PaymentFacts,
    shape: PaymentShape,
    /// Whether every later debit of this payer was proved to ignore its amount.
    debits_ignore_amounts: bool,
    /// Every recipient already decided for this payer; `None` is a refusal.
    recipients: BTreeMap<&'source AccountId, Option<Recipient>>,
}

impl RetainedPayer<'_> {
    /// Whether this payer's audited payment decides everything but the
    /// recipient and the balances of `signed`.
    fn covers(&self, signed: &SignedTransaction, payment: &TransferAsset) -> bool {
        same_terms(self.signed, signed)
            && self.facts.covers(payment)
            && self
                .shape
                .priced_width
                .is_none_or(|width| width == payment.object.mantissa().twos_byte_len())
    }
}

/// Audited payers of one block, valid while only such payments apply.
pub(in crate::state::output_capacity::producer) struct RepeatablePayments<'source> {
    // Declared before the credits, which must outlive the tables they fund.
    /// Only observation changes the slots. A covered payment can use its
    /// index until publication or abandonment of the entire attempt.
    by_payer: BTreeMap<&'source AccountId, usize>,
    /// Dense storage permits direct lookup in the serial passes over a run.
    payers: Vec<RetainedPayer<'source>>,
    /// Also funds every payer's recipients.
    ledger: RunLedger,
    /// Payers whose observation ahead of their turn was refused. They wait for
    /// an ordinary payment, so none of them costs a second attempt.
    refused: Vec<&'source AccountId>,
    /// Observations attempted ahead of their turn in this block.
    attempts: usize,
    /// Payments that runs of this block completed.
    completed: usize,
    /// Short runs in a row that ended at a payer without a slot.
    crowded: usize,
    /// Credit for the index, the payer records and the refused payers.
    _payers: iroha_allocation::AllocationReservation,
}

impl<'source> RepeatablePayments<'source> {
    /// Reserve both tables before accepting the first observation.
    fn new(inputs: usize) -> Option<Self> {
        let index = map_bytes::<&AccountId, usize>(1, RunLedger::PAYERS)?;
        let record = size_of::<RetainedPayer<'_>>() + size_of::<&AccountId>();
        let records = RunLedger::PAYERS.checked_mul(record)?;
        let credit = RunLedger::fund(index.checked_add(records)?)?;
        let mut payers = Vec::new();
        payers.try_reserve_exact(RunLedger::PAYERS).ok()?;
        let mut refused = Vec::new();
        refused.try_reserve_exact(RunLedger::PAYERS).ok()?;
        Some(Self {
            ledger: RunLedger::new(inputs, MAX_RUN)?,
            _payers: credit,
            by_payer: BTreeMap::new(),
            payers,
            refused,
            attempts: 0,
            completed: 0,
            crowded: 0,
        })
    }

    /// Retain or clear repeatable payments after one ordinary attempt applied.
    pub(super) fn observe(
        &mut self,
        input: &'source TransactionEntrypoint,
        seen: PaymentObservation,
    ) {
        let (Some(seen), TransactionEntrypoint::External(signed)) = (seen.0, input) else {
            self.by_payer.clear();
            for forgotten in self.payers.drain(..) {
                self.ledger.release_decisions(forgotten.recipients.len());
            }
            self.ledger.forget_credits();
            return;
        };
        let (payer, Some(payment)) = (signed.authority(), plain_payment(signed)) else {
            return;
        };
        // The audited child changed no policy, so facts that already cover this
        // payment are still exact, together with every recipient decision.
        if let Some(&slot) = self.by_payer.get(payer) {
            if self.payers[slot].covers(signed, payment) {
                return;
            }
            // Forget the old decision even if retaining the new facts fails.
            // No candidate survives across this ordinary transaction.
            self.by_payer.remove(payer);
            let forgotten = self.payers.swap_remove(slot);
            self.ledger.release_decisions(forgotten.recipients.len());
            if let Some(moved) = self.payers.get(slot) {
                self.by_payer.insert(moved.signed.authority(), slot);
            }
        }
        self.keep(signed, seen);
    }

    /// Give a payer without a slot the next one. A full table keeps no facts.
    fn keep(&mut self, signed: &'source SignedTransaction, seen: PlainPayment) -> Option<usize> {
        let slot = self.payers.len();
        if slot >= RunLedger::PAYERS {
            return None;
        }
        let PlainPayment { observed, shape } = seen;
        let facts = self.ledger.retain(observed, shape.signed_reserve)?;
        self.by_payer.insert(signed.authority(), slot);
        self.payers.push(RetainedPayer {
            signed,
            facts,
            shape,
            debits_ignore_amounts: false,
            recipients: BTreeMap::new(),
        });
        Some(slot)
    }

    /// Whether this payer may cost an execution ahead of its turn.
    ///
    /// Every payer has one attempt at most while its block changes no rule. If
    /// other transactions clear the table again and again, the attempts stay
    /// below a quarter of the payments that runs completed meanwhile.
    fn may_observe(&self, payer: &AccountId) -> bool {
        self.payers.len() < RunLedger::PAYERS
            && self.refused.len() < RunLedger::PAYERS
            && self.attempts < RunLedger::PAYERS + self.completed / 4
            && !self.is_refused(payer)
    }

    fn is_refused(&self, payer: &AccountId) -> bool {
        self.refused.iter().any(|&refused| refused == payer)
    }

    /// Whether nothing known so far keeps this payment out of a run.
    fn may_cover(&self, signed: &SignedTransaction, payment: &TransferAsset) -> bool {
        match self.by_payer.get(signed.authority()) {
            Some(&slot) => self.payers[slot].covers(signed, payment),
            None => !self.is_refused(signed.authority()),
        }
    }
}

/// Execute `work` on this thread and count the payments its runs complete.
/// With `refuse` every run is dropped after its complete child was staged.
#[cfg(test)]
pub(crate) fn payments_in_runs<R>(refuse: bool, work: impl FnOnce() -> R) -> (R, usize) {
    probe::RUNS.set(0);
    probe::REFUSE.set(refuse);
    let result = work();
    probe::REFUSE.set(false);
    (result, probe::RUNS.get())
}

/// One later payment covered by its payer's audited terms.
struct Candidate<'source> {
    index: usize,
    /// Payer slot resolved once from this input's exact authority.
    payer: usize,
    signed: &'source SignedTransaction,
    payment: &'source TransferAsset,
}

/// One admitted payment with its exact position in the serial chain.
struct PlannedPayment<'run, 'source> {
    index: usize,
    /// Stable payer slot for status aggregation in this run.
    payer: usize,
    call: Hash,
    signed: &'source SignedTransaction,
    payment: &'source TransferAsset,
    known: &'run RetainedPayer<'source>,
    capture: FastpqCapturedTranscriptSource,
    projected: ProjectedPayment<'run>,
}

/// Worker output for the child and Network row. Its quantity evidence goes
/// straight into the separate vector consumed by the archive.
struct PreparedPayment {
    /// The block's sole transcript of this call, in its final list.
    transcripts: Vec<TransferTranscript>,
    /// The witness recorder's own copy, built away from the State thread.
    recorded: Option<TransferTranscript>,
    bundle: MeasuredEntryBundle,
    /// Moved once into the disposable child in canonical order. Only the
    /// final fee debit needs a shared reference to the payer's original.
    events: Option<[SharedDataEvent; 4]>,
    row: MeasuredNetworkRow,
}

/// Events of one payment: removal, addition, transfer, supply and fee debit.
const EVENTS_PER_PAYMENT: usize = 5;
/// Local bytes of the tables that hold one payment of a run at the same time.
/// Both indexed worker outputs go directly into their final slots. The child's
/// event list exists beside them until it is applied.
const ROW_SCRATCH: usize = size_of::<Candidate<'_>>()
    + size_of::<PlannedPayment<'_, '_>>()
    + size_of::<Option<PreparedPayment>>()
    + size_of::<TransferTranscript>()
    + size_of::<Option<PreparedQuantityRow>>()
    + size_of::<iroha_allocation::AllocationReservation>()
    + size_of::<usize>()
    + size_of::<(NexusFeeEvent, u64)>()
    + EVENTS_PER_PAYMENT * size_of::<EventBox>();
/// Maximum local storage for one run, including the fixed payer index.
const fn run_scratch(count: usize) -> usize {
    count * ROW_SCRATCH + size_of::<[usize; RunLedger::PAYERS]>()
}

/// Collect charges in reverse order of last occurrence, then restore the
/// ordinary status order. Slots cannot change during a run.
fn fee_events(
    planned: &[PlannedPayment<'_, '_>],
    payers: usize,
) -> Option<Vec<(NexusFeeEvent, u64)>> {
    let mut fees: Vec<(NexusFeeEvent, u64)> = Vec::new();
    fees.try_reserve_exact(planned.len().min(payers)).ok()?;
    let mut positions = [usize::MAX; RunLedger::PAYERS];
    let positions = positions.get_mut(..payers)?;
    for payment in planned.iter().rev() {
        let position = positions.get_mut(payment.payer)?;
        if *position == usize::MAX {
            *position = fees.len();
            fees.push((payment.known.shape.fee_event.clone(), 1));
        } else {
            fees[*position].1 += 1;
        }
    }
    fees.reverse();
    Some(fees)
}

/// Reserve the exact credit of one tape for each of `count` payments.
fn prepay_tapes(
    budget: &iroha_allocation::AllocationBudget,
    count: usize,
) -> Option<Vec<iroha_allocation::AllocationReservation>> {
    let bytes = PaymentFacts::tape_bytes()?;
    let mut tapes = Vec::new();
    tapes.try_reserve_exact(count).ok()?;
    let mut all = budget.try_reserve_bytes(bytes.checked_mul(count)?).ok()?;
    for _ in 0..count {
        tapes.push(all.try_partition_bytes(bytes).ok()?);
    }
    Some(tapes)
}

/// Immutable block facts shared by all workers of one run.
#[derive(Clone, Copy)]
struct RunInputs<'a> {
    source: &'a SignedBlock,
    routes: &'a crate::state::network_policy_routes::CapturedNetworkPolicyRoutes,
    digests: &'a crate::fastpq::PreparedTransferDigests,
    policy: iroha_data_model::parameter::FastpqSourcePolicyV1,
    meter: crate::fastpq::source_reservation::admission::SourceEntryMeter,
    lifecycle: bool,
}

impl PlannedPayment<'_, '_> {
    /// Build this payment's artefacts, or refuse the run without any effect.
    fn prepare(
        &self,
        inputs: &RunInputs<'_>,
        tape: iroha_allocation::AllocationReservation,
        scratch: &mut PoseidonDigestScratch,
    ) -> Option<(PreparedPayment, PreparedQuantityRow)> {
        let shape = &self.known.shape;
        let facts = &self.known.facts;
        // The captured capability must still name this input, its signature and
        // the same physical lane.
        let (native, route) = inputs.routes.get(inputs.source, self.index).ok()?;
        if native != shape.routing || !route.grants(self.signed, native, shape.policy) {
            return None;
        }
        let [source_id, destination_id, _] = facts.assets_to(&self.payment.destination);
        let amount = &self.payment.object;
        let expanded = self.projected.expand();
        let (source, destination) = (expanded.source(), expanded.destination());
        let known = shape.transcript.deltas.first()?;
        let delta = TransferDeltaTranscript {
            to_account: self.payment.destination.clone(),
            amount: amount.clone(),
            from_balance_before: source.0.clone(),
            from_balance_after: source.1.clone(),
            to_balance_before: destination.0.clone(),
            to_balance_after: destination.1.clone(),
            ..known.clone()
        };
        let authorization = match facts.observed_authorization(&self.projected) {
            Some(known) => known,
            None => asset_isi::user_payment_authorization(&source_id, &destination_id, &delta)?,
        };
        let digest = inputs
            .digests
            .digest_occurrence(&delta, &self.call, scratch);
        let transcript = TransferTranscript {
            batch_hash: self.call,
            deltas: vec![delta],
            authority_digest: shape.transcript.authority_digest,
            poseidon_preimage_digest: Some(digest),
        };
        let bundle = inputs
            .meter
            .measure(self.call, core::iter::once(&transcript))
            .ok()?;
        let quantity = facts.prepare(&expanded, authorization, &inputs.policy, tape)?;
        let row = successful_row(u32::try_from(self.index).ok()?, None, inputs.lifecycle)
            .with_measured_transfer_fee(inputs.source, self.signed, shape.receipt.clone())?;
        let [removed, added, transferred] = asset_isi::numeric_asset_transfer_events(
            shape.domain.as_ref(),
            source_id,
            destination_id,
            amount.clone(),
        );
        let mut transcripts = Vec::new();
        transcripts.try_reserve_exact(1).ok()?;
        transcripts.push(transcript.clone());
        Some((
            PreparedPayment {
                recorded: Some(transcript),
                transcripts,
                bundle,
                events: Some([
                    removed,
                    added,
                    transferred,
                    with_total(shape.supply_event.as_ref(), expanded.supply_after()).into(),
                ]),
                row: MeasuredNetworkRow::measure(row).ok()?,
            },
            quantity,
        ))
    }
}

/// Whether half of a block's first inputs repeat the terms of the same payer's
/// previous payment.
///
/// The answer depends on the signed inputs alone, so the validation caller and
/// the ordered executor agree. A full sample has `PAYERS` places for a first
/// payment and as many for a repeat. No order of the payments of that many
/// payers or fewer can fail it, while payers who hardly repeat fail it after
/// half of the sample. The stack holds one payment per payer, so no execution
/// or run scratch is borrowed while signatures are pending.
pub(super) fn repeated_payments<'a>(
    count: usize,
    prefix: usize,
    inputs: impl Iterator<Item = Option<&'a SignedTransaction>>,
) -> bool {
    if count.saturating_sub(prefix) < MIN_RUN {
        return false;
    }
    let sample = count.min(REPEAT_SAMPLE);
    let wanted = sample.div_ceil(2);
    // The last plain payment of each payer so far, in the order of the payers.
    let mut known: [Option<&'a SignedTransaction>; RunLedger::PAYERS] = [None; RunLedger::PAYERS];
    let (mut payers, mut repeats) = (0, 0);
    for (position, input) in inputs.take(sample).enumerate() {
        if let Some(tx) = input.filter(|tx| plain_payment(tx).is_some()) {
            let place = known[..payers].binary_search_by_key(&Some(tx.authority()), |prior| {
                prior.map(SignedTransaction::authority)
            });
            match place {
                Ok(slot) if known[slot].is_some_and(|prior| same_terms(prior, tx)) => {
                    repeats += 1;
                    if repeats == wanted {
                        return true;
                    }
                }
                Ok(slot) => known[slot] = Some(tx),
                Err(slot) if payers < known.len() => {
                    known[slot..=payers].rotate_right(1);
                    known[slot] = Some(tx);
                    payers += 1;
                }
                Err(_) => return false,
            }
        }
        if position + 1 - repeats > sample - wanted {
            return false;
        }
    }
    false
}

/// Metrics that no exporter reads, for executions that never apply.
#[cfg(feature = "telemetry")]
static UNOBSERVED: std::sync::LazyLock<crate::telemetry::StateTelemetry> =
    std::sync::LazyLock::new(|| {
        crate::telemetry::StateTelemetry::new(std::sync::Arc::default(), false)
    });

impl<'source> ExecutionOutputProducer<'_, '_, 'source> {
    /// Fund the observation tables before the first payment executes. A scratch
    /// miss selects the ordinary numeric windows.
    pub(super) fn fund_payment_observation(&mut self, count: usize) -> bool {
        self.payments = RepeatablePayments::new(count);
        self.payments.is_some()
    }

    /// Whether ordinary attempts of this block should be audited.
    pub(super) fn observes_payments(&self) -> bool {
        self.payments.is_some()
    }

    /// Payments a run may complete before an evidence table has to grow, or
    /// `None` if no run is possible in this block's present state.
    pub(super) fn payment_run_room(&self) -> Option<usize> {
        self.payments
            .as_ref()
            .and_then(|_| self.state.fastpq_quantity_candidate.run_room())
    }

    /// Apply the longest provable run at the start of `order`.
    ///
    /// Returns how many inputs were completed. Zero leaves State, budget and
    /// rows exactly as they were.
    pub(super) fn execute_payment_run(
        &mut self,
        order: &[usize],
        pool: Option<&rayon::ThreadPool>,
        cache: &mut IvmCache,
    ) -> Result<usize, ExecutionAttemptError<String>> {
        // Also reached for an ordinary window with observation disabled.
        #[cfg(test)]
        if let Some(leave) = probe::AFTER_PREFIX.take() {
            let budget = self.state.pipeline_ivm_prepared_cache.execution_budget();
            let take = budget.limit_bytes() - budget.reserved_bytes() - leave;
            probe::HELD.set(Some(budget.try_reserve_bytes(take).unwrap()));
        }
        // The ordinary executor performs every growth of an evidence table.
        // Read the room first: it is `None` while the payments are taken.
        let room = self.payment_run_room().unwrap_or(0);
        let Some(mut payments) = self.payments.take() else {
            return Ok(0);
        };
        let order = &order[..order.len().min(MAX_RUN).min(room)];
        let done = match pool {
            Some(pool) if order.len() >= MIN_RUN => {
                // The children of a run stand for no single payment, and a run
                // only covers payments without a UID binding. Keep the native
                // sequence of binding reads out of them. A complete run passes
                // over one occurrence for the child each payment replaces.
                let mut bindings = self.state.world.uid_binding_run.take();
                let done =
                    self.apply_payment_run(&mut payments, order, pool, bindings.as_mut(), cache);
                self.state.world.uid_binding_run = bindings;
                done
            }
            _ => Ok(0),
        };
        if let Ok(count) = &done
            && *count > 0
        {
            payments.completed += *count;
            payments.crowded = 0;
        }
        // With more payers than slots hardly any run may form. Such a block goes
        // on without audits, exactly as if its observation had not been funded.
        let crowded = payments.crowded >= CROWDED_TRIES;
        #[cfg(test)]
        probe::GAVE_UP.set(probe::GAVE_UP.get() || crowded);
        self.payments = (!crowded).then_some(payments);
        #[cfg(test)]
        if let Ok(count) = &done
            && *count > 0
        {
            probe::RANGES.with_borrow_mut(|ranges| {
                if let Some(ranges) = ranges {
                    ranges.push(order[0]..order[0] + count);
                }
            });
        }
        done
    }

    /// The plain payment at `index`, if it is the input `offset` places after
    /// the last completed row and its frozen admission and route leave nothing
    /// but the terms of its payer to decide.
    fn payment_at(
        &self,
        index: usize,
        offset: usize,
    ) -> Option<(
        &'source SignedTransaction,
        &'source TransferAsset,
        RoutingDecision,
    )> {
        let row = self.network_sources.as_ref()?.sources.get(index)?;
        let entry = self.source_entries.get(index)?;
        let TransactionEntrypoint::External(signed) = self.source.network_entrypoint_at(index)?
        else {
            return None;
        };
        let payment = plain_payment(signed)?;
        let routing = row.routing;
        (index == self.rows.len() + offset
            && index < self.rows.capacity()
            && self.network_resolved.get(index) == Some(&false)
            && row.quarantine == QuarantineAdmission::Normal
            && row.admission.as_ref()?.is_ok()
            && entry.lane() == Some(routing.lane_id)
            && entry.dataspace() == routing.dataspace_id)
            .then_some((signed, payment, routing))
    }

    /// Select the longest prefix of covered inputs, observing each payer on the
    /// way who has no slot yet. No covered payment reads a balance here.
    fn covered_payments(
        &mut self,
        payments: &mut RepeatablePayments<'source>,
        order: &[usize],
        cache: &mut IvmCache,
    ) -> Vec<Candidate<'source>> {
        let mut covered = Vec::new();
        if covered.try_reserve_exact(order.len()).is_err() {
            return covered;
        }
        let mut common = None;
        for (offset, &index) in order.iter().enumerate() {
            let Some((signed, payment, routing)) = self.payment_at(index, offset) else {
                break;
            };
            // All payments of a run share one route.
            if *common.get_or_insert(routing) != routing {
                break;
            }
            let known = payments.by_payer.get(signed.authority()).copied();
            let Some(payer) =
                known.or_else(|| self.observe_payer(payments, order, offset, routing, cache))
            else {
                if payments.payers.len() >= RunLedger::PAYERS && offset < MIN_RUN {
                    payments.crowded += 1;
                }
                break;
            };
            let known = &payments.payers[payer];
            if known.shape.routing != routing || !known.covers(signed, payment) {
                break;
            }
            covered.push(Candidate {
                index,
                payer,
                signed,
                payment,
            });
        }
        covered
    }

    /// Give the unknown payer at `offset` its slot before its first payment, or
    /// remember that this payer waits for the ordinary executor.
    fn observe_payer(
        &mut self,
        payments: &mut RepeatablePayments<'source>,
        order: &[usize],
        offset: usize,
        routing: RoutingDecision,
        cache: &mut IvmCache,
    ) -> Option<usize> {
        let &index = order.get(offset)?;
        let (signed, _, _) = self.payment_at(index, offset)?;
        let payer = signed.authority();
        if !payments.may_observe(payer) {
            return None;
        }
        // No attempt is worth it if the run is already known to stay too short.
        let shortest = order.iter().enumerate().take(MIN_RUN).skip(offset);
        for (offset, &index) in shortest {
            let (signed, payment, native) = self.payment_at(index, offset)?;
            if native != routing || !payments.may_cover(signed, payment) {
                return None;
            }
        }
        payments.attempts += 1;
        #[cfg(test)]
        probe::AHEAD.set(probe::AHEAD.get() + 1);
        let slot = self
            .observe_ahead(index, routing, cache)
            .and_then(|seen| payments.keep(signed, seen));
        if slot.is_none() {
            payments.refused.push(payer);
        }
        slot
    }

    /// Audit one payment before its turn, and leave the block as it was.
    ///
    /// The caller knows a payer, so only plain payments applied since a complete
    /// audit saw the built-in executor, no data trigger and no policy engine.
    /// The complete ordinary attempt therefore runs built-in code only. Its child
    /// is always dropped, which restores State, quota, witness and journals. The
    /// other places an attempt can write are kept away from it:
    /// - the output budget, the source invocation and the AMX legs belong to the
    ///   payment's own execution, so this child retains an empty invocation of
    ///   its own and is lent neither of the others;
    /// - a child poisons the execution plan or records a storage refusal in the
    ///   block itself, so the block's own values are put back;
    /// - a child counts in the native sequence of UID binding reads, which the
    ///   caller holds, so it reads bindings in a sequence of its own;
    /// - its metrics go to a registry that nobody reads, and its status events
    ///   are not recorded.
    ///
    /// Later payments rely on the same argument as after an applied payment: the
    /// facts name no balance, and until this payer's turn only covered payments
    /// apply. Any refusal here, local or not, says nothing about the payment.
    fn observe_ahead(
        &mut self,
        index: usize,
        routing: RoutingDecision,
        cache: &mut IvmCache,
    ) -> Option<PlainPayment> {
        use crate::state::asset_uid::binding_custody::retry::BindingPreparations;

        let sources = &self.network_sources.as_ref()?.sources;
        let accepted = sources.get(index)?.admission.as_ref()?.as_ref().ok()?;
        let accepted = accepted.lend();
        let input = self.source.network_entrypoint_at(index)?;
        let position = u32::try_from(index).ok()?;
        let routes = self.state.network_policy_routes.as_ref()?;
        let (native, policy) = routes.get(self.source.block(), index).ok()?;
        if native != routing || self.state.require_storage_admission().is_err() {
            return None;
        }
        let call = Hash::from(input.execution_call_hash());
        let quota = self.state.fastpq_source_quota.as_ref()?.as_ref().ok()?;
        let invocation = quota
            .ordinary_meter()
            .measure(call, core::iter::empty())
            .ok()?;
        let maximum = self.state.callback_output_byte_limit();
        let enabled = self.lifecycle;
        let pool = self
            .state
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let bindings = BindingPreparations::try_new(&pool).ok()?.run(&pool).ok()?;

        let fields = self
            .state
            .fields
            .as_mut()
            .expect("original executing State");
        let plan = fields
            .execution_output_plan
            .replace(ExecutionOutputPlanState::Running);
        fields.world.uid_binding_run = Some(bindings);
        let unrecorded = crate::status::isolate_replay_observations();
        let seen = (|| {
            let mut attempt = OutputTransaction::new(self.state).ok()?;
            let transaction = &mut attempt.transaction;
            #[cfg(feature = "telemetry")]
            {
                transaction.telemetry = &UNOBSERVED;
                transaction.world.telemetry = None;
            }
            transaction
                .fastpq_source_quota
                .retain_measured_entries([&invocation])
                .ok()?;
            lifecycle::arm(transaction, enabled, maximum).ok()?;
            bind_source(transaction, input, u64::from(position), routing).ok()?;
            // From here in the order of `execute_network_attempt_with_amx`.
            StateBlock::execute_accepted_transaction_in_overlay(
                accepted,
                transaction,
                cache,
                routing,
                &policy,
                None,
            )
            .ok()?;
            #[cfg(test)]
            if probe::SPOIL.take() {
                transaction.fail_fastpq_rejection_tail("spoiled observation".into());
                transaction.arm_local_storage_refusal(
                    crate::state::StateStorageAdmissionError::World(
                        mv::storage::AdmittedStorageError::Allocation(
                            iroha_allocation::AllocationRefusal::DemandOverflow,
                        ),
                    ),
                );
            }
            transaction.ensure_execution_ready().ok()?;
            if transaction.fastpq_source_quota.intrinsic_rejected().ok()? {
                return None;
            }
            transaction.require_storage_admission().ok()?;
            require_source(transaction, input, u64::from(position), routing).ok()?;
            transaction
                .require_completed_execution_effect_owner()
                .ok()?;
            if transaction.execution_effect_limit_exceeded() {
                return None;
            }
            let work = CompletedOutputWork::capture(transaction);
            transaction.take_execution_fee_settlement().ok()?;
            if lifecycle::output_limit(transaction).ok()? {
                return None;
            }
            let receipt = transaction.pending_nexus_fee_receipt.take();
            let DrainedCallbacks::Complete { steps, completions } =
                transaction.callback_journal.take(call).ok()?
            else {
                return None;
            };
            let budget = transaction.execution_budget();
            let DrainedContractEvents::Complete(events) = transaction
                .contract_event_journal
                .take(call, &budget)
                .ok()?
            else {
                return None;
            };
            let mut result = TransactionResult::new(Ok(steps));
            result.set_nexus_fee_receipt(receipt);
            result.set_contract_events(events);
            let row = network_result_row(None, position, result, completions);
            let (row, custody) = lifecycle::take(transaction, row).ok()?;
            let mut seen = PaymentObservation::default();
            if custody.is_none() {
                seen.capture(&attempt, input, &row, &work, routing, &policy);
            }
            seen.0
        })();
        drop(unrecorded);
        // Go around the mutation guard, which refuses a poisoned plan.
        let fields = self
            .state
            .fields
            .as_mut()
            .expect("original executing State");
        fields.execution_output_plan = plan;
        fields.local_storage_refusal = None;
        fields.world.uid_binding_run = None;
        seen
    }

    /// Decide every recipient that has no answer for its payer in this block yet.
    ///
    /// One disposable child runs the ordinary transfer preparation for each new
    /// pair. The proof that no gate behind it reads an amount splits into a part
    /// for the payer and a part for the recipient, so each is made only once. No
    /// answer reads an amount or a balance beyond its presence, so it stays exact
    /// while only covered payments apply. A local refusal stays in that child and
    /// only sends the payment to the ordinary executor.
    fn admit_recipients(
        &mut self,
        payments: &mut RepeatablePayments<'source>,
        covered: &[Candidate<'source>],
    ) -> Result<(), String> {
        let RepeatablePayments { ledger, payers, .. } = payments;
        // Covered payments share one route, so one child can decide them all.
        let Some((first, routing)) = covered.iter().enumerate().find_map(|(index, candidate)| {
            let known = payers.get(candidate.payer)?;
            (!known
                .recipients
                .contains_key(&candidate.payment.destination))
            .then_some((index, known.shape.routing))
        }) else {
            return Ok(());
        };
        let mut child = OutputTransaction::new(self.state)?;
        let transaction = &mut child.transaction;
        transaction.current_lane_id = Some(routing.lane_id);
        transaction.current_dataspace_id = Some(routing.dataspace_id);
        transaction.world.current_dataspace_id = Some(routing.dataspace_id);
        for candidate in &covered[first..] {
            let account = &candidate.payment.destination;
            let Some(known) = payers.get_mut(candidate.payer) else {
                break;
            };
            let facts = &known.facts;
            let std::collections::btree_map::Entry::Vacant(slot) = known.recipients.entry(account)
            else {
                continue;
            };
            // Without room for another answer the run ends before this pair.
            if !ledger.admit_decision() {
                break;
            }
            let [source, destination, fee] = facts.assets_to(account);
            let admitted = asset_isi::admits_later_payments(transaction, &source, &destination)
                && (known.debits_ignore_amounts
                    || asset_isi::debits_ignore_amounts(transaction, &source, &fee));
            known.debits_ignore_amounts |= admitted;
            let recipient = admitted
                .then(|| ledger.recipient(facts, account))
                .flatten()
                .filter(|recipient| {
                    ledger.credits_ignore_amounts(recipient, || {
                        asset_isi::credits_ignore_amounts(transaction, &destination)
                    })
                });
            let refused = recipient.is_none();
            slot.insert(recipient);
            // The run ends here, and a refused child may retain a deferral.
            if refused {
                break;
            }
        }
        Ok(())
    }

    /// Advance the serial chain on the State thread, stopping at the first
    /// payment that the ordinary executor must decide.
    fn plan_payment_run<'run>(
        &self,
        ledger: &mut RunLedger,
        payers: &'run [RetainedPayer<'source>],
        covered: &[Candidate<'source>],
    ) -> Vec<PlannedPayment<'run, 'source>>
    where
        'source: 'run,
    {
        let mut planned = Vec::new();
        if planned.try_reserve_exact(covered.len()).is_err() {
            return planned;
        }
        let Some(context) = self.state.fastpq_source_context.as_ref() else {
            return planned;
        };
        let limit = self.state.gas_limit_per_block;
        let mut gas = self.state.gas_used_in_block;
        ledger.begin();
        for (offset, candidate) in covered.iter().enumerate() {
            let &Candidate {
                index,
                payer,
                signed,
                payment,
            } = candidate;
            let next = (|| {
                let entry = self.source_entries.get(index)?;
                let known = payers.get(payer)?;
                let shape = &known.shape;
                let recipient = known.recipients.get(&payment.destination)?.as_ref()?;
                if !crate::gas::gas_components_fit_block_limit(
                    limit,
                    [gas, shape.gas, shape.controller_record_gas],
                ) {
                    return None;
                }
                let capture = context
                    .capture_transcript(
                        Some(entry.call()),
                        entry.call(),
                        entry.lane(),
                        Some(entry.dataspace()),
                        self.state.committed_fragments.checked_add(offset)?,
                    )
                    .ok()?;
                let effect = FastpqExecutionEffectContextV1 {
                    source: capture.source(),
                    entry: FastpqSourceExecutionEntryV1 {
                        entry_hash: entry.call(),
                        execution_kind: capture.execution_kind(),
                        route: capture.route(),
                        dataspace_id: capture.dataspace_id(),
                    },
                };
                // The chain advances only after every other check passed.
                let projected = ledger.project(
                    &self.state.world,
                    &known.facts,
                    recipient,
                    &payment.object,
                    effect,
                )?;
                gas = gas
                    .saturating_add(shape.gas)
                    .saturating_add(shape.controller_record_gas);
                Some(PlannedPayment {
                    index,
                    payer,
                    call: entry.call(),
                    signed,
                    payment,
                    known,
                    capture,
                    projected,
                })
            })();
            let Some(next) = next else { break };
            planned.push(next);
        }
        planned
    }

    #[allow(clippy::too_many_lines)]
    fn apply_payment_run(
        &mut self,
        payments: &mut RepeatablePayments<'source>,
        order: &[usize],
        pool: &rayon::ThreadPool,
        bindings: Option<&mut crate::state::asset_uid::binding_custody::retry::BindingRun>,
        cache: &mut IvmCache,
    ) -> Result<usize, ExecutionAttemptError<String>> {
        let unchanged_quarantine = self.network_sources.as_ref().is_some_and(|sources| {
            sources.quarantine_policy.max_sources
                == self.state.pipeline.quarantine_max_txs_per_block
                && sources.quarantine_policy.max_gas == self.state.pipeline.quarantine_tx_max_gas
        });
        // Ordinary admission projects these commitments again for every
        // transaction, with its own reservation in the execution pool.
        let private_lanes = self
            .state
            .lane_manifests
            .iter_statuses()
            .any(|status| !status.privacy_commitments.is_empty());
        // A cross-space receipt binds the State root on both sides of its own
        // payment, so ordinary execution has to stop at each of them. It also
        // reports an unreadable selection.
        let receipts = self.state.axt_source_receipts_selected() != Ok(false);
        if payments.by_payer.is_empty()
            || !unchanged_quarantine
            || private_lanes
            || receipts
            || !norito::core::unmetered_encode_root()
        {
            return Ok(0);
        }
        // Hold the run's local tables under the scratch ceiling, or shorten it.
        let mut order = order;
        let _scratch = loop {
            if order.len() < MIN_RUN {
                return Ok(0);
            }
            if let Some(credit) = RunLedger::fund(run_scratch(order.len())) {
                break credit;
            }
            order = &order[..order.len() / 2];
        };
        // Hold the ordinary executor's temporary room until the child is staged,
        // so that everything a run retains was admitted beside it.
        let budget = self
            .state
            .pipeline_ivm_prepared_cache
            .execution_budget()
            .clone();
        let Ok(headroom) = budget.try_reserve_bytes(ORDINARY_HEADROOM) else {
            return Ok(0);
        };
        let covered = self.covered_payments(payments, order, cache);
        if covered.len() < MIN_RUN {
            return Ok(0);
        }
        self.admit_recipients(payments, &covered)?;
        let RepeatablePayments { ledger, payers, .. } = payments;
        let payer_count = payers.len();
        let planned = self.plan_payment_run(ledger, payers, &covered);
        let count = planned.len();
        if count < MIN_RUN {
            return Ok(0);
        }

        // Reserve every tape here: a worker thread has no part in this attempt's
        // credits, so its own reservation would wake the pool on rollback.
        let Some(tapes) = prepay_tapes(&budget, count) else {
            return Ok(0);
        };

        // Keep the indexed producer all the way into the two final vectors.
        // A refused slot invalidates the run before any owner sees a row.
        let mut prepared = Vec::new();
        let mut evidence = Vec::new();
        let mut ranked = Vec::new();
        if prepared.try_reserve_exact(count).is_err()
            || evidence.try_reserve_exact(count).is_err()
            || ranked.try_reserve_exact(count).is_err()
        {
            return Ok(0);
        }
        // Workers share immutable block facts only and write no State.
        let (policy, _) = self.state.fastpq_source_policy_at_block_start();
        // Indexed collection still owes a slot for every input after a
        // refusal. Skip remaining work when possible. The serial owner
        // checks the slots themselves independently of this hint.
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        #[cfg(test)]
        let refuse_worker = probe::WORKER.get();
        #[cfg(test)]
        let refused = std::sync::atomic::AtomicBool::new(false);
        let (fresh, fees) = {
            let (Some(Ok(quota)), Some(routes)) = (
                self.state.fastpq_source_quota.as_ref(),
                self.state.network_policy_routes.as_ref(),
            ) else {
                return Ok(0);
            };
            let inputs = RunInputs {
                source: self.source.block(),
                routes,
                digests: &self.state.prepared_transfer_digests,
                policy,
                meter: quota.ordinary_meter(),
                lifecycle: self.lifecycle,
            };
            let profile = iroha_data_model::account::address::chain_discriminant();
            let prepare = || {
                planned
                    .par_iter()
                    .zip(tapes)
                    .with_min_len(WORKER_GRAIN)
                    .map_init(
                        PoseidonDigestScratch::default,
                        |scratch, (payment, tape)| {
                            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                                return None;
                            }
                            #[cfg(test)]
                            if refuse_worker == Some(payment.index) {
                                refused.store(true, std::sync::atomic::Ordering::Relaxed);
                                return None;
                            }
                            let _profile =
                                iroha_data_model::account::address::ChainDiscriminantGuard::enter(
                                    profile,
                                );
                            norito::core::unmetered_encode_root()
                                .then(|| payment.prepare(&inputs, tape, scratch))
                                .flatten()
                        },
                    )
                    .map(|result| {
                        if result.is_none() {
                            cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        result.unzip()
                    })
                    .unzip_into_vecs(&mut prepared, &mut evidence);
            };
            // This thread would only wait, so it orders and checks the calls
            // and totals the fees. Both verdicts are read in their order below.
            pool.in_place_scope(|scope| {
                scope.spawn(move |_| prepare());
                let fresh = self.rank_unused_calls(&planned, &mut ranked);
                (fresh, fee_events(&planned, payer_count))
            })
        };
        let complete = prepared.len() == count
            && evidence.len() == count
            && prepared.iter().all(Option::is_some);
        #[cfg(test)]
        if refused.into_inner() {
            probe::WORKER.set(None);
            assert!(!complete, "worker refusal lost at join");
            assert!(
                prepared.iter().any(Option::is_some) && evidence.iter().any(Option::is_some),
                "the refusal must discard finished payments"
            );
        }
        if !complete {
            return Ok(0);
        }

        // Check every shared bound before the first change of any owner.
        let Some(outputs) = self
            .budget
            .as_ref()
            .ok_or("output budget already consumed")?
            .check_network_run(prepared.iter().flatten().map(|payment| &payment.row))?
        else {
            return Ok(0);
        };
        let Some(quantities) = self
            .state
            .fastpq_quantity_candidate
            .prepare_run(evidence, &policy)
        else {
            return Ok(0);
        };
        if !fresh {
            return Ok(0);
        }

        let Some(fees) = fees else {
            return Ok(0);
        };

        // Occupy entries only in the disposable child. The real producer's
        // frozen quota still covers all its ordinary sources after rollback.
        #[cfg(test)]
        let extra = probe::FILL_QUOTA_TO.take().map(|target| {
            let quota = self
                .state
                .fastpq_source_quota
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            let used = quota.ordinary_usage().executed_entries;
            assert!(used < target);
            let meter = quota.ordinary_meter();
            (used..target)
                .map(|index| {
                    meter
                        .measure(Hash::new(index.to_le_bytes()), std::iter::empty())
                        .unwrap()
                })
                .collect::<Vec<_>>()
        });
        let mut attempt = OutputTransaction::new(self.state)?;
        let staged = (|| {
            let transaction = &mut attempt.transaction;
            #[cfg(test)]
            if let Some(extra) = &extra {
                transaction
                    .fastpq_source_quota
                    .retain_measured_entries(extra)
                    .unwrap();
            }
            transaction
                .fastpq_source_quota
                .retain_measured_entries(
                    ranked
                        .iter()
                        .filter_map(|&position| prepared[position].as_ref())
                        .map(|payment| &payment.bundle),
                )
                .ok()?;
            ledger.write(transaction).ok()?;
            let shape = &planned.first()?.known.shape;
            transaction.current_lane_id = Some(shape.routing.lane_id);
            let events = &mut transaction.world.external_event_buf;
            events
                .try_reserve_exact(count.checked_mul(EVENTS_PER_PAYMENT)?)
                .ok()?;
            let mut recorded = Vec::new();
            recorded.try_reserve_exact(count).ok()?;
            for (payment, prepared) in planned.iter().zip(prepared.iter_mut().flatten()) {
                events.extend(prepared.events.take()?.into_iter().map(EventBox::Data));
                events.push(EventBox::Data(payment.known.shape.fee_debit.clone()));
                recorded.push(core::mem::take(&mut prepared.recorded)?);
            }
            crate::exec_witness::record_fastpq_transcripts(recorded);
            #[cfg(test)]
            if probe::REFUSE.get() {
                probe::STAGED.set(probe::STAGED.get() + 1);
                return None;
            }
            Some(())
        })();
        #[cfg(test)]
        if extra.is_some() {
            assert!(staged.is_none(), "run exceeded the remaining source quota");
        }
        if staged.is_none() {
            // Dropping the pair restores State, quota and witness together.
            drop(attempt);
            return Ok(0);
        }
        // The last check before any effect outlives this child. A binding that an
        // earlier pass retained in this range abandons the whole execution.
        if let Some(bindings) = bindings {
            bindings
                .skip_unbound(count)
                .map_err(ExecutionAttemptError::Deferred)?;
        }
        drop(headroom);
        attempt.apply()?;
        self.publish_payment_run(planned, prepared, &ranked, outputs, quantities, fees)?;
        #[cfg(test)]
        probe::RUNS.set(probe::RUNS.get() + count);
        Ok(count)
    }

    /// List the positions of `planned` in key order while the workers build the
    /// payments, and check that no earlier entry of the block used a call.
    ///
    /// The State thread sorts its own calls, so no worker can choose the order.
    /// Tables that hold one row per call then grow with neighbouring lookups.
    /// A call that repeats within the run is refused by the quota journal.
    fn rank_unused_calls(
        &self,
        planned: &[PlannedPayment<'_, 'source>],
        ranked: &mut Vec<usize>,
    ) -> bool {
        ranked.clear();
        ranked.extend(0..planned.len());
        ranked.sort_unstable_by_key(|&position| planned[position].call);
        let mut calls = ranked.iter().map(|&position| &planned[position].call);
        self.state.fastpq_source_captures.accepts_new(calls.clone())
            && calls.all(|call| !self.state.fastpq_transcripts.contains_key(call))
    }

    /// Append the block-level evidence of an applied run in its source order.
    /// Every capacity and key was checked while the child was still disposable,
    /// and its own lists were allocated then. The block's transcript and capture
    /// maps grow here one key at a time, as they do for each ordinary payment,
    /// but in the key order of `ranked`.
    fn publish_payment_run(
        &mut self,
        planned: Vec<PlannedPayment<'_, 'source>>,
        mut prepared: Vec<Option<PreparedPayment>>,
        ranked: &[usize],
        outputs: iroha_data_model::block::output_budget::NetworkRunAdmission,
        quantities: crate::state::fastpq_quantity_capture::ordered::run::PreparedQuantityRun,
        fees: Vec<(NexusFeeEvent, u64)>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        let count = planned.len();
        let sources = self
            .network_sources
            .as_mut()
            .ok_or("Network admission has no frozen plan")?;
        let state = &mut *self.state;
        for &position in ranked {
            let payment = &planned[position];
            if let Some(prepared) = &mut prepared[position] {
                state
                    .fastpq_transcripts
                    .insert(payment.call, core::mem::take(&mut prepared.transcripts));
                state.fastpq_source_captures.record(Ok(payment.capture));
            }
        }
        #[cfg(feature = "telemetry")]
        let mut block_fee = Quantity::zero();
        for (payment, prepared) in planned.iter().zip(prepared.into_iter().flatten()) {
            let shape = &payment.known.shape;
            self.rows.push(prepared.row.into_row());
            self.network_resolved[payment.index] = true;
            sources.sources[payment.index].admission = None;
            #[cfg(feature = "telemetry")]
            {
                #[allow(clippy::float_arithmetic)]
                for amount in [&payment.payment.object, &shape.receipt.fee_amount] {
                    state
                        .telemetry
                        .observe_tx_amount(amount.as_numeric().clone().to_f64_lossy());
                }
                state
                    .telemetry
                    .set_block_gas_used(state.gas_used_in_block.saturating_add(shape.gas));
                block_fee = block_fee
                    .checked_add(&shape.block_fee)
                    .map_err(|_| "payment run fee total exceeds the quantity domain")?;
            }
            state.gas_used_in_block = state
                .gas_used_in_block
                .saturating_add(shape.gas)
                .saturating_add(shape.controller_record_gas);
        }
        #[cfg(feature = "telemetry")]
        if !block_fee.is_zero() {
            state.telemetry.add_block_fee_amount(&block_fee);
        }
        state.fastpq_quantity_candidate.append_run(quantities);
        // The one World child already counted once.
        state.committed_fragments += count - 1;
        for (event, repeats) in fees {
            crate::status::record_repeated_nexus_fee_charge(event, repeats);
        }
        self.budget
            .as_mut()
            .ok_or("output budget already consumed")?
            .commit_network_run(outputs)?;
        Ok(())
    }
}

/// The decision that the runs of a whole block depend on.
#[cfg(test)]
mod repeat_tests {
    use super::{MIN_RUN, REPEAT_SAMPLE, RunLedger, repeated_payments};
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        asset::{AssetDefinitionId, AssetId, instructions::TransferAsset},
        transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
    };
    use iroha_model_base::domain::DomainId;

    const COUNT: usize = 20_000;
    const PREFIX: usize = 128;

    /// One payment of each payer. A lifetime makes the terms differ.
    fn payments(payers: usize, lifetime: Option<u64>) -> Vec<SignedTransaction> {
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"repeated payments",
        )));
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        (1..=payers)
            .map(|index| {
                // An all-zero seed is not an admissible Ed25519 key.
                let seed = u16::try_from(index).unwrap().to_le_bytes().repeat(16);
                let key = KeyPair::from_seed(seed, Algorithm::Ed25519);
                let payer = AccountId::new(key.public_key().clone());
                let mut builder = TransactionBuilder::new(
                    network,
                    payer.clone(),
                    FeePaymentIntent::authority(vec![], None),
                );
                if let Some(seconds) = lifetime {
                    builder.set_ttl(core::time::Duration::from_secs(seconds));
                }
                builder
                    .with_instructions([TransferAsset::asset_quantity(
                        AssetId::of(asset.clone(), payer.clone()),
                        1_u32,
                        payer,
                    )])
                    .sign(key.private_key())
            })
            .collect()
    }

    fn decide(
        count: usize,
        signed: &[SignedTransaction],
        payment: impl Fn(usize) -> Option<usize>,
    ) -> bool {
        let inputs = (0..count).map(|index| payment(index).map(|payment| &signed[payment]));
        repeated_payments(count, PREFIX, inputs)
    }

    /// Showing every payer once before the first repeat is the worst order.
    #[test]
    fn no_order_of_payers_that_fit_the_table_is_refused() {
        let signed = payments(2 * RunLedger::PAYERS, None);
        for payers in [1, 8, 32, 128, RunLedger::PAYERS] {
            assert!(decide(COUNT, &signed, |index| Some(index % payers)));
            // The other direction puts each new payer before all known ones.
            assert!(decide(COUNT, &signed, |index| Some(
                payers - 1 - index % payers
            )));
            // Nothing after the sample can change the answer.
            assert!(decide(COUNT, &signed, |index| (index < REPEAT_SAMPLE)
                .then_some(index % payers)));
        }
        for payers in [RunLedger::PAYERS + 1, signed.len()] {
            assert!(!decide(COUNT, &signed, |index| Some(index % payers)));
        }
    }

    #[test]
    fn other_inputs_and_changed_terms_are_no_repeats() {
        let mut signed = payments(8, None);
        assert!(decide(COUNT, &signed, |index| (index % 3 != 0)
            .then_some(index % 8)));
        assert!(!decide(COUNT, &signed, |index| (index % 2 != 0)
            .then_some(index % 8)));
        // Payment 8 has the payer of payment 0 and a lifetime of its own.
        signed.extend(payments(1, Some(77)));
        assert!(!decide(COUNT, &signed, |index| Some(index % 2 * 8)));
        assert!(decide(COUNT, &signed, |index| Some(
            usize::from(index >= 200) * 8
        )));
    }

    #[test]
    fn a_block_needs_one_whole_run_after_its_prefix() {
        let signed = payments(1, None);
        for (count, expected) in [
            (PREFIX, false),
            (PREFIX + MIN_RUN - 1, false),
            (PREFIX + MIN_RUN, true),
            (REPEAT_SAMPLE + 1, true),
        ] {
            assert_eq!(decide(count, &signed, |_| Some(0)), expected);
        }
    }
}

/// Test-only observations of the path that did the work.
#[cfg(test)]
pub(in crate::state::output_capacity::producer) mod probe {
    use std::cell::{Cell, RefCell};

    /// Compare signed terms without sending a deliberately unbound witness
    /// through the block's independent signature checks.
    pub(in crate::state::output_capacity::producer) fn matches_terms(
        known: &super::SignedTransaction,
        signed: &super::SignedTransaction,
    ) -> bool {
        super::same_terms(known, signed)
    }

    /// Execution memory that must stay free beside a run.
    pub(in crate::state::output_capacity::producer) const HEADROOM: usize =
        super::ORDINARY_HEADROOM;

    /// Whether the tables of a block and its longest run fit the scratch together.
    pub(in crate::state::output_capacity::producer) fn scratch_holds(inputs: usize) -> bool {
        let tables = super::RepeatablePayments::new(inputs);
        let run = super::RunLedger::fund(super::run_scratch(super::MAX_RUN));
        let writes = super::RunLedger::fund(super::RunLedger::write_bytes(super::MAX_RUN));
        tables.is_some() && run.is_some() && writes.is_some()
    }

    /// Leave the requested capacity once the chosen input has been executed.
    pub(in crate::state::output_capacity::producer) fn hold_after(
        index: usize,
        budget: &iroha_allocation::AllocationBudget,
    ) {
        if let Some((input, leave)) = HOLD_AFTER.get()
            && input == index
        {
            HOLD_AFTER.set(None);
            let take = budget.limit_bytes() - budget.reserved_bytes() - leave;
            HELD.set(Some(budget.try_reserve_bytes(take).unwrap()));
        }
    }

    thread_local! {
        /// Occupy this many total ordinary entries during the next run only.
        pub(in crate::state::output_capacity::producer) static FILL_QUOTA_TO: Cell<Option<u64>> =
            const { Cell::new(None) };
        /// Published intervals for tests that care which payments ran.
        pub(in crate::state::output_capacity::producer) static RANGES:
            RefCell<Option<Vec<std::ops::Range<usize>>>> = const { RefCell::new(None) };
        /// Refuse preparation at this source position, once, inside a worker.
        pub(in crate::state::output_capacity::producer) static WORKER: Cell<Option<usize>> =
            const { Cell::new(None) };
        /// Number of complete children deliberately discarded.
        pub(in crate::state::output_capacity::producer) static STAGED: Cell<usize> =
            const { Cell::new(0) };
        /// Remaining execution capacity at entry to the first suffix window.
        pub(in crate::state::output_capacity::producer) static AFTER_PREFIX: Cell<Option<usize>> =
            const { Cell::new(None) };
        /// Remaining execution capacity once this input was executed ordinarily.
        pub(in crate::state::output_capacity::producer) static HOLD_AFTER:
            Cell<Option<(usize, usize)>> = const { Cell::new(None) };
        /// Local competing allocation held until the producer returns.
        pub(in crate::state::output_capacity::producer) static HELD:
            Cell<Option<iroha_allocation::AllocationReservation>> = const { Cell::new(None) };
        /// Payments completed by runs since the last reset.
        pub(in crate::state::output_capacity::producer) static RUNS: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
        /// Leave no policy decode capacity while a payment is audited.
        pub(in crate::state::output_capacity::producer) static STARVE: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
        /// Payers observed before their turn, whatever the answer was.
        pub(in crate::state::output_capacity::producer) static AHEAD: Cell<usize> =
            const { Cell::new(0) };
        /// Poison the plan and refuse local storage inside the next such child.
        pub(in crate::state::output_capacity::producer) static SPOIL: Cell<bool> =
            const { Cell::new(false) };
        /// Whether a block stopped auditing because its payers had no slots left.
        pub(in crate::state::output_capacity::producer) static GAVE_UP: Cell<bool> =
            const { Cell::new(false) };
        /// Refuse each run after its complete child was staged.
        pub(in crate::state::output_capacity::producer) static REFUSE: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }
}
