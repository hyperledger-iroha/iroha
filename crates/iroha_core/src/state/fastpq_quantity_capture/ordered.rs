//! Ordered execution of the numeric part of repeated, authority-paid transfers.
//!
//! An earlier applied tape supplies only a prediction of the next transfer and
//! burn. A segmented scan computes every intermediate balance in source order.
//! Workers see only these fixed facts, never a State handle. A prepared step
//! replaces exactly one canonical commitment calculation iff the actual live
//! operation, its prefix and its context still agree. In particular it cannot
//! authorize a movement, predict its verdict or acknowledge a write.

use super::super::output_capacity::OwnedExecutionSource;
use super::*;
use iroha_allocation::{AllocationBudget, ChargedShared};
use iroha_data_model::{
    asset::{AssetBalanceScope, instructions::TransferAsset},
    fastpq::{
        FastpqExecutionBalanceV1 as Balance, FastpqExecutionEffectCommitmentV1 as Commitment,
        FastpqExecutionEffectRefV1 as EffectRef, FastpqExecutionSupplyChangeV1 as Burn,
        FastpqExecutionTransferV1 as Transfer,
    },
    isi::TransferBox,
    transaction::{Executable, SignedTransaction},
};
use rayon::prelude::*;
use std::sync::LazyLock;

// Lookahead and both disposable archive indices share this 16 MiB process
// ceiling, separate from the original execution pool. One block holds at
// most two 65,536-u32 indices, WINDOW fixed-width pairs, 2*HISTORY templates
// and 6*HISTORY balance cells, with one resolved table per pass.
// Drop the old window before any new reservation.
// Scratch refusal is a miss, never a reason to retry execution or admission.
static SCRATCH: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(16 * 1024 * 1024));
const HISTORY: usize = 256;
pub(in crate::state) const WINDOW: usize = 1_024;

/// Length of the next ordinary chunk after one that led to no payment run.
pub(in crate::state) fn next_chunk(current: usize) -> usize {
    (2 * current).min(WINDOW)
}

pub(in crate::state) mod run;

/// Only one fresh observation of a window's already-executed prefix is allowed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Pass {
    Initial,
    Resume,
}

impl Pass {
    fn history<T>(self, preceding: &[T]) -> &[T] {
        let limit = match self {
            Self::Initial => HISTORY,
            Self::Resume => 2 * HISTORY,
        };
        &preceding[preceding.len().saturating_sub(limit)..]
    }

    // Stop projection at the first gap, including arithmetic refusal.
    // Inspect only shapes after it. Never reuse the possibly incomplete
    // balances of a failed prediction. The next pass starts after the
    // gap has executed normally and may discover newly recurring payers.
    fn resume_at(
        self,
        prepared: usize,
        count: usize,
        remaining_matches: impl Iterator<Item = bool>,
    ) -> Option<usize> {
        if self == Self::Resume || prepared >= count {
            return None;
        }
        let after_gap = prepared + 1;
        let search = (count - after_gap).min(HISTORY);
        let skip = remaining_matches
            .take(search)
            .position(|matches| matches)
            .unwrap_or(search);
        let offset = after_gap + skip;
        (offset < count).then_some(offset)
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::state) static HITS: std::cell::Cell<[usize; 2]> = const {std::cell::Cell::new([0; 2])};
}

fn units(value: &Quantity) -> Option<u64> {
    if value.scale() != 0 || !super::super::fastpq_quantity_archive::quantity_clone_is_inline(value)
    {
        return None;
    }
    value.mantissa().try_to_u64()
}

fn inline_global(key: &Balance) -> bool {
    let mut inline = true;
    key.scope == AssetBalanceScope::Global
        && key.account.single_key_algorithm() == Ok(iroha_crypto::Algorithm::Ed25519)
        && key
            .account
            .for_each_admission_clone_layout(|_| inline = false)
            .is_ok()
        && inline
}

struct Pattern<'a> {
    transfer: &'a Transfer,
    burn: &'a Burn,
    authority: Hash,
    authorizations: [Hash; 2],
}

impl<'a> Pattern<'a> {
    fn from_applied(tape: &'a FastpqExecutionEffectsV1) -> Option<Self> {
        let [a, b] = tape.effects.as_slice() else {
            return None;
        };
        let (FastpqExecutionEffectKindV1::Transfer(t), FastpqExecutionEffectKindV1::Burn(f)) =
            (&a.kind, &b.kind)
        else {
            return None;
        };
        if a.ordinal != 0
            || b.ordinal != 1
            || a.authority_digest != b.authority_digest
            || t.source.account != f.balance.account
            || t.source.asset != t.destination.asset
            || ![&t.source, &t.destination, &f.balance]
                .into_iter()
                .all(inline_global)
            || units(&t.amount)? == 0
            || units(&f.amount)? == 0
        {
            return None;
        }
        Some(Self {
            transfer: t,
            burn: f,
            authority: a.authority_digest,
            authorizations: [a.authorization_context, b.authorization_context],
        })
    }

    fn matches(&self, payment: &TransferAsset) -> bool {
        let t = self.transfer;
        payment.source.definition() == &t.source.asset.definition
            && payment.source.scope() == &t.source.scope
            && payment.source.account() == &t.source.account
            && payment.destination == t.destination.account
            && payment.object.scale() == 0
            && payment.object == t.amount
    }
}

type Key<'a> = (&'a AssetDefinitionId, &'a AccountId);
fn key(balance: &Balance) -> Key<'_> {
    (&balance.asset.definition, &balance.account)
}

// Every entry is a global bucket. Supply is separate from all balances.
// Applied pairs in the recent suffix must agree on one fee currency. Tapes and
// controller keys stay borrowed until all worker input copies have been made.
struct Scan<'a> {
    balances: ChargedBuffer<(Key<'a>, u64)>,
    patterns: ChargedBuffer<Pattern<'a>>,
    supply: u64,
}

impl<'a> Scan<'a> {
    fn new(count: usize) -> Option<Self> {
        Some(Self {
            balances: ChargedBuffer::new(count * 3, &SCRATCH).ok()?,
            patterns: ChargedBuffer::new(count, &SCRATCH).ok()?,
            supply: 0,
        })
    }

    fn remember(&mut self, id: &'a Balance, value: &Quantity) -> Option<()> {
        let balance = units(value)?;
        let bucket = key(id);
        match self
            .balances
            .as_slice()
            .binary_search_by_key(&bucket, |r| r.0)
        {
            Ok(i) => self.balances.as_mut_slice()[i].1 = balance,
            Err(i) => self.balances.insert_reserved(i, (bucket, balance)),
        }
        Some(())
    }

    fn observe_tape(&mut self, tape: &'a FastpqExecutionEffectsV1) -> Option<()> {
        if let Some(pattern) = Pattern::from_applied(tape) {
            return self.observe(pattern);
        }
        // A paid non-transfer or a rejected transfer may have left only a
        // burn. Its actual post-state supersedes the last payment's supply
        // and payer balance. It is never a template for a future payment.
        if let [only] = tape.effects.as_slice()
            && only.ordinal == 0
            && let FastpqExecutionEffectKindV1::Burn(burn) = &only.kind
            && let Some(template) = self.patterns.as_slice().first()
            && burn.balance.asset == template.burn.balance.asset
            && inline_global(&burn.balance)
        {
            self.supply = units(&burn.supply_after)?;
            self.remember(&burn.balance, &burn.balance_after)?;
        }
        Some(())
    }

    fn observe(&mut self, pattern: Pattern<'a>) -> Option<()> {
        let t = pattern.transfer;
        let f = pattern.burn;
        if let Some(prior) = self.patterns.as_slice().first()
            && prior.burn.balance.asset != f.balance.asset
        {
            return None;
        }
        self.supply = units(&f.supply_after)?;
        self.remember(&t.source, &t.source_after)?;
        self.remember(&t.destination, &t.destination_after)?;
        self.remember(&f.balance, &f.balance_after)?;
        match self
            .patterns
            .as_slice()
            .binary_search_by(|r| r.transfer.source.account.cmp(&t.source.account))
        {
            Ok(i) => self.patterns.as_mut_slice()[i] = pattern,
            Err(i) => self.patterns.insert_reserved(i, pattern),
        }
        Some(())
    }

    fn pattern_index(&self, signed: &SignedTransaction) -> Option<usize> {
        let Executable::Instructions(list) = signed.instructions() else {
            return None;
        };
        let [one] = list.as_ref() else { return None };
        let any = one.as_any();
        let payment = match any.downcast_ref::<TransferBox>() {
            Some(TransferBox::Asset(transfer)) => transfer,
            _ => any.downcast_ref::<TransferAsset>()?,
        };
        let rows = self.patterns.as_slice();
        let index = rows
            .binary_search_by(|r| r.transfer.source.account.cmp(signed.authority()))
            .ok()?;
        if !rows[index].matches(payment) || signed.fee_payment_intent().sponsor_program().is_some()
        {
            return None;
        }
        Some(index)
    }

    // No position is stable until the last insertion, including an isolated
    // fee burn. Consume the builder so no subsequent observation can move a
    // bucket. A missing identity or scratch refusal disables this entire hint.
    fn resolve(self, budget: &AllocationBudget) -> Option<Projection<'a>> {
        let mut table = ChargedBuffer::new(self.patterns.as_slice().len(), budget).ok()?;
        let locate = |balance: &'a Balance| {
            self.balances
                .as_slice()
                .binary_search_by_key(&key(balance), |r| r.0)
                .ok()
        };
        for pattern in self.patterns.as_slice() {
            let t = pattern.transfer;
            let f = pattern.burn;
            table.push_reserved(Resolved {
                slots: [
                    locate(&t.source)?,
                    locate(&t.destination)?,
                    locate(&f.balance)?,
                ],
                source: t.source.clone(),
                destination: t.destination.clone(),
                balance: f.balance.clone(),
                amount: t.amount.clone(),
                fee: f.amount.clone(),
                debit: units(&t.amount)?,
                cost: units(&f.amount)?,
                authority: pattern.authority,
                authorizations: pattern.authorizations,
            });
        }
        let mut reservation = budget.try_reserve(Templates::allocation_layout()).ok()?;
        let templates = Templates::from_reservation(table, &mut reservation).ok()?;
        Some(Projection {
            scan: self,
            templates,
        })
    }
}

// Only fixed-width, previously checked clone layouts can reach this table.
// Both worker and caller refer to one immutable copy. Neither retains a
// reference into the actual block journal after the prediction pass.
type Templates = ChargedShared<ChargedBuffer<Resolved>>;

struct Resolved {
    slots: [usize; 3],
    source: Balance,
    destination: Balance,
    balance: Balance,
    amount: Quantity,
    fee: Quantity,
    debit: u64,
    cost: u64,
    authority: Hash,
    authorizations: [Hash; 2],
}

struct Projection<'a> {
    scan: Scan<'a>,
    templates: Templates,
}

impl Projection<'_> {
    fn next(
        &mut self,
        signed: &SignedTransaction,
        context: FastpqExecutionEffectContextV1,
    ) -> Option<Payment> {
        let index = self.scan.pattern_index(signed)?;
        let template = &self.templates.as_slice()[index];
        let [payer, recipient, burn] = template.slots;
        // Do not combine deltas. Sequential updates give the correct
        // intermediate values even for a self-transfer or a fee paid from
        // the principal. Any failed operation ends this speculative suffix.
        let mut advance = |i: usize, debit: bool, change: u64| {
            let value = &mut self.scan.balances.as_mut_slice()[i].1;
            let before = *value;
            *value = if debit {
                before.checked_sub(change)?
            } else {
                before.checked_add(change)?
            };
            usize::try_from(*value).ok()?;
            Some((Quantity::from(before), Quantity::from(*value)))
        };
        let source = advance(payer, true, template.debit)?;
        let destination = advance(recipient, false, template.debit)?;
        let balance = advance(burn, true, template.cost)?;
        let supply_before = Quantity::from(self.scan.supply);
        self.scan.supply = self.scan.supply.checked_sub(template.cost)?;
        Some(Payment {
            context,
            index,
            source,
            destination,
            balance,
            supply: (supply_before, Quantity::from(self.scan.supply)),
            steps: None,
        })
    }
}

struct Payment {
    context: FastpqExecutionEffectContextV1,
    index: usize,
    source: (Quantity, Quantity),
    destination: (Quantity, Quantity),
    balance: (Quantity, Quantity),
    supply: (Quantity, Quantity),
    steps: Option<[(Commitment, usize); 2]>,
}

impl Payment {
    fn kind<'a>(&'a self, template: &'a Resolved, ordinal: usize) -> QuantityKindInput<'a> {
        match ordinal {
            0 => QuantityKindInput::Transfer(QuantityTransferInput {
                source: (&template.source).into(),
                destination: (&template.destination).into(),
                amount: &template.amount,
                source_before: &self.source.0,
                source_after: &self.source.1,
                destination_before: &self.destination.0,
                destination_after: &self.destination.1,
            }),
            1 => QuantityKindInput::Burn(QuantitySupplyInput {
                balance: (&template.balance).into(),
                amount: &template.fee,
                balance_before: &self.balance.0,
                balance_after: &self.balance.1,
                supply_before: &self.supply.0,
                supply_after: &self.supply.1,
            }),
            _ => unreachable!("a payment has exactly two effects"),
        }
    }

    fn execute(&mut self, templates: &[Resolved]) {
        self.steps = self.commitments(&templates[self.index]);
    }

    /// Commit both effects in order and measure each canonical frame.
    fn commitments(&self, template: &Resolved) -> Option<[(Commitment, usize); 2]> {
        if !norito::core::unmetered_encode_root() {
            return None;
        }
        let mut journal = Commitment::new(self.context);
        let mut append = |i: usize| {
            let len = journal
                .append_measured(EffectRef {
                    ordinal: u32::try_from(i).ok()?,
                    authority_digest: template.authority,
                    authorization_context: template.authorizations[i],
                    kind: self.kind(template, i).commitment_input(),
                })
                .ok()??;
            Some((journal, len))
        };
        let first = append(0)?;
        Some([first, append(1)?])
    }

    fn checked(
        &self,
        templates: &[Resolved],
        before: Option<&Commitment>,
        context: &FastpqExecutionEffectContextV1,
        authority: &Hash,
        authorization: &Hash,
        kind: &QuantityKindInput<'_>,
    ) -> Option<&(Commitment, usize)> {
        if &self.context != context {
            return None;
        }
        let steps = self.steps.as_ref()?;
        let i = match before {
            None => 0,
            Some(prefix) if prefix == &steps[0].0 => 1,
            _ => return None,
        };
        let template = templates.get(self.index)?;
        if authority != &template.authority
            || authorization != &template.authorizations[i]
            || kind != &self.kind(template, i)
        {
            return None;
        }
        // Equality alone may coalesce equivalent decimal representations.
        // The prepared frame contains scale-zero quantities exclusively.
        let quantities = match kind {
            QuantityKindInput::Transfer(t) => [
                t.amount,
                t.source_before,
                t.source_after,
                t.destination_before,
                t.destination_after,
            ],
            QuantityKindInput::Burn(b) => [
                b.amount,
                b.balance_before,
                b.balance_after,
                b.supply_before,
                b.supply_after,
            ],
            _ => return None,
        };
        if !quantities.iter().all(|v| v.scale() == 0) {
            return None;
        }
        #[cfg(test)]
        HITS.set({
            let mut hits = HITS.get();
            hits[i] += 1;
            hits
        });
        Some(&steps[i])
    }
}

pub(super) struct Window {
    start: usize,
    templates: Templates,
    rows: ChargedBuffer<Payment>,
}

/// Only complete windows may be lent to State. A rescan observes the real
/// applied prefix, including any gap, after both halves have retired.
#[derive(Default)]
pub(in crate::state) struct PlannedWindow<'pool> {
    pub(in crate::state) resume: Option<usize>,
    pub(in crate::state) pending: Option<PendingWindow<'pool>>,
}

pub(in crate::state) struct PendingWindow<'pool> {
    pool: &'pool rayon::ThreadPool,
    lead: usize,
    window: Window,
}

pub(in crate::state) struct FinishedWindow(Window);

impl FinishedWindow {
    pub(in crate::state) fn install(self, archive: &mut QuantityCandidateArchive) {
        archive.window = Some(self.0);
    }
}

impl PendingWindow<'_> {
    /// Only fixed predictions cross threads. Even errors and unwinds join
    /// the suffix before its scratch can retire or another scan can start.
    pub(in crate::state) fn finish_during<T>(
        mut self,
        execute: impl FnOnce(usize) -> T,
    ) -> (T, FinishedWindow) {
        let templates = self.window.templates.as_slice();
        let rows = self.window.rows.as_mut_slice();
        let result = self.pool.in_place_scope(|scope| {
            scope.spawn(move |_| {
                rows.par_iter_mut()
                    .with_min_len(16)
                    .for_each(|payment| payment.execute(templates));
            });
            execute(self.lead)
        });
        (result, FinishedWindow(self.window))
    }
}

impl QuantityCandidateArchive {
    pub(in crate::state) fn plan_network(&mut self, count: usize) {
        self.entries.plan_appends(count, &SCRATCH);
        self.commitments.plan_appends(count, &SCRATCH);
    }

    pub(in crate::state) fn clear_window(&mut self) {
        self.window = None;
    }

    pub(super) fn prepared_step(
        &self,
        position: Option<u64>,
        before: Option<&Commitment>,
        context: &FastpqExecutionEffectContextV1,
        authority: &Hash,
        authorization: &Hash,
        kind: &QuantityKindInput<'_>,
    ) -> Option<&(Commitment, usize)> {
        let window = self.window.as_ref()?;
        let i = usize::try_from(position?).ok()?.checked_sub(window.start)?;
        let payment = window.rows.as_slice().get(i)?;
        if !norito::core::unmetered_encode_root() {
            return None;
        }
        payment.checked(
            window.templates.as_slice(),
            before,
            context,
            authority,
            authorization,
            kind,
        )
    }
}

impl StateBlock<'_> {
    /// Return a possible offset at which to rebuild from actual applied facts.
    /// Each original window scans at most HISTORY + 2*HISTORY applied entries
    /// with bounded sorted insertion into the fixed scratch above. Across both
    /// passes it visits at most WINDOW + 1 future inputs and hashes at most
    /// WINDOW pairs. No failed or unknown operation is executed speculatively.
    pub(in crate::state) fn plan_payment_window<'a, 'pool>(
        &mut self,
        start: usize,
        preceding: &[OwnedExecutionSource],
        inputs: impl Iterator<Item = Option<(&'a SignedTransaction, &'a OwnedExecutionSource)>>,
        count: usize,
        pass: Pass,
        pool: Option<&'pool rayon::ThreadPool>,
    ) -> Option<PlannedWindow<'pool>> {
        self.fastpq_quantity_candidate.window = None;
        if count == 0 || count > WINDOW || !norito::core::unmetered_encode_root() {
            return None;
        }
        let frozen = self.fastpq_source_context.as_ref()?;
        let history = pass.history(preceding);
        let mut scan = Scan::new(history.len())?;
        for source in history {
            if let Some(entry) = self.fastpq_quantity_candidate.entries.get(&source.call()) {
                scan.observe_tape(entry.wire())?;
            }
        }
        if scan.patterns.as_slice().is_empty() {
            return Some(PlannedWindow {
                resume: (pass == Pass::Initial && count > HISTORY).then_some(HISTORY),
                pending: None,
            });
        }
        // A small ready prefix covers dispatch and independent commitment
        // work. Both reservations together cover exactly the original count.
        // The caller passes None while the pool owns the digest suffix.
        let parallel = pool.filter(|p| p.current_num_threads() > 1 && count >= 32);
        let lead = if parallel.is_some() {
            count.div_ceil(16)
        } else {
            count
        };
        let mut projection = scan.resolve(&SCRATCH)?;
        let mut rows = ChargedBuffer::new(lead, &SCRATCH).ok()?;
        let mut later = match parallel {
            Some(pool) => Some(PendingWindow {
                pool,
                lead,
                window: Window {
                    start: start.checked_add(lead)?,
                    templates: projection.templates.clone(),
                    rows: ChargedBuffer::new(count - lead, &SCRATCH).ok()?,
                },
            }),
            None => None,
        };
        let mut inputs = inputs.take(count);
        for item in inputs.by_ref() {
            let Some((signed, source)) = item else { break };
            let Ok(origin) = frozen.capture_transcript(
                Some(source.call()),
                source.call(),
                source.lane(),
                Some(source.dataspace()),
                self.committed_fragments,
            ) else {
                break;
            };
            let context = FastpqExecutionEffectContextV1 {
                source: origin.source(),
                entry: FastpqSourceExecutionEntryV1 {
                    entry_hash: source.call(),
                    execution_kind: origin.execution_kind(),
                    route: origin.route(),
                    dataspace_id: origin.dataspace_id(),
                },
            };
            let Some(payment) = projection.next(signed, context) else {
                break;
            };
            if let Some(pending) = &mut later
                && rows.as_slice().len() == lead
            {
                pending.window.rows.push_reserved(payment);
            } else {
                rows.push_reserved(payment);
            }
        }
        let pending = later.filter(|p| !p.window.rows.as_slice().is_empty());
        let resume = pass.resume_at(
            rows.as_slice().len()
                + pending
                    .as_ref()
                    .map_or(0, |p| p.window.rows.as_slice().len()),
            count,
            inputs.map(|item| {
                item.is_some_and(|(signed, _)| projection.scan.pattern_index(signed).is_some())
            }),
        );
        let Projection { scan, templates } = projection;
        drop(scan);
        let plan = PlannedWindow { resume, pending };
        if rows.as_slice().is_empty() {
            return Some(plan);
        }
        // All windows with at least two 16-row worker grains now split.
        // The caller never queues a synchronous install for the ready prefix.
        rows.as_mut_slice()
            .iter_mut()
            .for_each(|payment| payment.execute(templates.as_slice()));
        self.fastpq_quantity_candidate.window = Some(Window {
            start,
            templates,
            rows,
        });
        Some(plan)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use iroha_crypto::HashOf;
    use iroha_data_model::{
        NetworkId,
        fastpq::{
            FastpqSourceExecutionKindV1, FastpqSourceRouteV1, FastpqSourceStatementContextV1,
        },
        nexus::AxtAssetIncarnationV1,
    };
    use iroha_model_base::topology::DataSpaceId;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    use iroha_data_model::fastpq::FastpqExecutionEffectV1 as Effect;

    /// One whole-unit payment, also used by the witness replay controls.
    pub(in crate::state::fastpq_quantity_capture) fn pair() -> FastpqExecutionEffectsV1 {
        let context = FastpqExecutionEffectContextV1 {
            source: FastpqSourceStatementContextV1 {
                network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                    Hash::new(b"network"),
                )),
                height: 9,
            },
            entry: FastpqSourceExecutionEntryV1 {
                entry_hash: Hash::new(b"payment"),
                execution_kind: FastpqSourceExecutionKindV1::ExecutionCall,
                route: FastpqSourceRouteV1::Unrouted,
                dataspace_id: DataSpaceId::UNIVERSAL,
            },
        };
        let source = Balance {
            asset: FastpqExecutionAssetV1 {
                definition: AssetDefinitionId::parse_address_literal(
                    &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
                )
                .unwrap(),
                incarnation: AxtAssetIncarnationV1::try_from_bytes(Hash::new(b"registered").into())
                    .unwrap(),
            },
            account: ALICE_ID.clone(),
            scope: AssetBalanceScope::Global,
        };
        let mut destination = source.clone();
        destination.account = BOB_ID.clone();
        let transfer = Transfer {
            source: source.clone(),
            destination,
            amount: 1_u32.into(),
            source_before: 10_u32.into(),
            source_after: 9_u32.into(),
            destination_before: 0_u32.into(),
            destination_after: 1_u32.into(),
        };
        let fee = Burn {
            balance: source,
            amount: 1_u32.into(),
            balance_before: 9_u32.into(),
            balance_after: 8_u32.into(),
            supply_before: 10_u32.into(),
            supply_after: 9_u32.into(),
        };
        let authority = Hash::new(b"owner");
        let auth = Hash::new(b"purpose");
        let effect = |ordinal, kind| Effect {
            ordinal,
            authority_digest: authority,
            authorization_context: auth,
            kind,
        };
        FastpqExecutionEffectsV1 {
            context,
            effects: vec![
                effect(0, FastpqExecutionEffectKindV1::Transfer(transfer)),
                effect(1, FastpqExecutionEffectKindV1::Burn(fee)),
            ],
        }
    }

    fn projection(
        tape: &FastpqExecutionEffectsV1,
        scratch: &AllocationBudget,
    ) -> (Templates, Payment) {
        let mut scan = Scan::new(1).unwrap();
        scan.observe_tape(tape).unwrap();
        let templates = scan.resolve(scratch).unwrap().templates;
        let payment = Payment {
            context: tape.context,
            index: 0,
            source: (10_u32.into(), 9_u32.into()),
            destination: (0_u32.into(), 1_u32.into()),
            balance: (9_u32.into(), 8_u32.into()),
            supply: (10_u32.into(), 9_u32.into()),
            steps: None,
        };
        (templates, payment)
    }

    #[test]
    fn prediction_stops_at_the_first_non_inline_recipient_credit() {
        use iroha_data_model::{
            asset::AssetId,
            isi,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_test_samples::ALICE_KEYPAIR;

        let mut seed = pair();
        let FastpqExecutionEffectKindV1::Transfer(t) = &mut seed.effects[0].kind else {
            unreachable!()
        };
        let limit = usize::MAX as u128;
        t.destination_before = (limit - 2).into();
        t.destination_after = (limit - 1).into();
        let signed = TransactionBuilder::new(
            seed.context.source.network_id,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![], None),
        )
        .with_instructions([isi::Transfer::asset_quantity(
            AssetId::of(t.source.asset.definition.clone(), ALICE_ID.clone()),
            1_u64,
            BOB_ID.clone(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let mut scan = Scan::new(1).unwrap();
        scan.observe_tape(&seed).unwrap();
        let mut projection = scan.resolve(&SCRATCH).unwrap();
        let last = projection.next(&signed, seed.context).unwrap();
        assert_eq!(last.destination, ((limit - 1).into(), limit.into()));
        // Only the prediction runs out of room. The next ordinary credit
        // is representable and must not be rejected, truncated or wrapped.
        let ordinary = last.destination.1.checked_add(&1_u32.into()).unwrap();
        assert_eq!(ordinary, Quantity::from(limit + 1));
        assert!(units(&ordinary).is_none());
        assert!(projection.next(&signed, seed.context).is_none());
    }

    #[test]
    fn resolved_slots_follow_late_fee_insertions_and_share_one_charge() {
        let mut seed = pair();
        let (first, last) = if *ALICE_ID < *BOB_ID {
            (&*ALICE_ID, &*BOB_ID)
        } else {
            (&*BOB_ID, &*ALICE_ID)
        };
        let [move_effect, fee] = seed.effects.as_mut_slice() else {
            unreachable!()
        };
        let FastpqExecutionEffectKindV1::Transfer(t) = &mut move_effect.kind else {
            unreachable!()
        };
        t.source.account = last.clone();
        t.destination.account = last.clone();
        let FastpqExecutionEffectKindV1::Burn(f) = &mut fee.kind else {
            unreachable!()
        };
        f.balance.account = last.clone();
        let mut later = pair();
        later.effects.remove(0);
        later.effects[0].ordinal = 0;
        let FastpqExecutionEffectKindV1::Burn(b) = &mut later.effects[0].kind else {
            unreachable!()
        };
        b.balance.account = first.clone();
        b.balance_after = 44_u32.into();
        b.supply_after = 65_u32.into();
        let history = || {
            let mut scan = Scan::new(2).unwrap();
            scan.observe_tape(&seed).unwrap();
            scan.observe_tape(&later).unwrap();
            scan
        };
        let bytes = size_of::<Resolved>() + Templates::allocation_layout().size();
        for limit in [0, bytes - 1] {
            let scratch = AllocationBudget::new(limit);
            assert!(history().resolve(&scratch).is_none());
            assert_eq!(scratch.reserved_bytes(), 0);
        }
        let scratch = AllocationBudget::new(bytes);
        let projection = history().resolve(&scratch).unwrap();
        assert_eq!(projection.scan.supply, 65);
        assert_eq!(projection.scan.balances.as_slice()[0].1, 44);
        assert_eq!(projection.scan.balances.as_slice()[1].1, 8);
        let suffix = projection.templates.clone();
        drop(projection);
        assert_eq!(scratch.reserved_bytes(), bytes);
        assert_eq!(suffix.as_slice()[0].slots, [1, 1, 1]);
        drop(suffix);
        assert_eq!(scratch.reserved_bytes(), 0);
        assert!(size_of::<Payment>() < size_of::<[Effect; 2]>());
    }

    #[test]
    fn ordered_suffix_joins_before_installation_and_releases_on_unwind() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let scratch = AllocationBudget::new(
            32 * size_of::<Payment>()
                + 2 * size_of::<Resolved>()
                + Templates::allocation_layout().size(),
        );
        let pending = || {
            let (templates, payment) = projection(&pair(), &scratch);
            let mut rows = ChargedBuffer::new(32, &scratch).unwrap();
            for _ in 0..32 {
                rows.push_reserved(Payment {
                    context: payment.context,
                    index: 0,
                    source: payment.source.clone(),
                    destination: payment.destination.clone(),
                    balance: payment.balance.clone(),
                    supply: payment.supply.clone(),
                    steps: None,
                });
            }
            PendingWindow {
                pool: &pool,
                lead: 8,
                window: Window {
                    start: 40,
                    templates,
                    rows,
                },
            }
        };
        let caller = std::thread::current().id();
        let mut archive = QuantityCandidateArchive::default();
        let (lead, finished) = pending().finish_during(|lead| {
            assert_eq!(std::thread::current().id(), caller);
            assert!(archive.window.is_none());
            lead
        });
        assert_eq!(lead, 8);
        finished.install(&mut archive);
        let ready = archive.window.as_ref().unwrap();
        assert_eq!(ready.start, 40);
        let (_templates, mut scalar) = projection(&pair(), &SCRATCH);
        scalar.execute(ready.templates.as_slice());
        assert!(scalar.steps.is_some());
        assert!(
            ready
                .rows
                .as_slice()
                .iter()
                .all(|row| row.steps == scalar.steps)
        );
        archive.clear_window();
        assert_eq!(scratch.reserved_bytes(), 0);
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = pending().finish_during(|_| panic!("discard ordered prefix"));
        }));
        assert!(failure.is_err());
        assert_eq!(scratch.reserved_bytes(), 0);
    }

    #[test]
    fn ordinary_chunks_double_up_to_one_window() {
        let sizes: Vec<_> = std::iter::successors(Some(32), |&size| Some(next_chunk(size)))
            .take(7)
            .collect();
        assert_eq!(sizes, [32, 64, 128, 256, 512, WINDOW, WINDOW]);
    }

    #[test]
    fn unknown_inputs_can_request_only_one_bounded_resume() {
        let mut probes = 0;
        let mut misses = std::iter::from_fn(|| {
            probes += 1;
            Some(false)
        });
        assert_eq!(
            Pass::Initial.resume_at(0, WINDOW, &mut misses),
            Some(HISTORY + 1)
        );
        assert_eq!(Pass::Resume.resume_at(0, WINDOW, &mut misses), None);
        assert_eq!(Pass::Initial.resume_at(WINDOW, WINDOW, &mut misses), None);
        assert_eq!(
            Pass::Initial.resume_at(WINDOW - 1, WINDOW, &mut misses),
            None
        );
        assert_eq!(probes, HISTORY);
        assert_eq!(
            Pass::Initial.resume_at(7, 16, [false, false, true, false].into_iter()),
            Some(10)
        );
    }

    #[test]
    fn rotating_257_payers_resume_with_the_actual_shared_credit_and_supply() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            asset::AssetId,
            isi,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_test_samples::{ALICE_KEYPAIR, BOB_KEYPAIR, CARPENTER_ID};

        let original = pair();
        let context = original.context;
        let owners: Vec<_> = (0_u32..257)
            .map(|i| match i {
                0 => ALICE_ID.clone(),
                1 => BOB_ID.clone(),
                _ => {
                    let mut seed = vec![0x53; 32];
                    seed[..4].copy_from_slice(&i.to_le_bytes());
                    AccountId::new(
                        KeyPair::from_seed(seed, Algorithm::Ed25519)
                            .public_key()
                            .clone(),
                    )
                }
            })
            .collect();
        // Each payer starts with ten units of the same principal and fee
        // asset. After a full cycle, Alice and Bob each start with eight.
        let applied = |payer: usize, credits: u32, before: u32| {
            let mut effects = original.effects.clone();
            let [principal, fee] = effects.as_mut_slice() else {
                unreachable!()
            };
            let FastpqExecutionEffectKindV1::Transfer(t) = &mut principal.kind else {
                unreachable!()
            };
            let FastpqExecutionEffectKindV1::Burn(f) = &mut fee.kind else {
                unreachable!()
            };
            t.source.account = owners[payer].clone();
            t.destination.account = CARPENTER_ID.clone();
            t.source_before = before.into();
            t.source_after = (before - 1).into();
            t.destination_before = credits.into();
            t.destination_after = (credits + 1).into();
            f.balance.account = owners[payer].clone();
            f.balance_before = (before - 1).into();
            f.balance_after = (before - 2).into();
            f.supply_before = (2570 - credits).into();
            f.supply_after = (2570 - credits - 1).into();
            FastpqExecutionEffectsV1 {
                context,
                effects: effects.to_vec(),
            }
        };
        let mut tapes: Vec<_> = (0..owners.len())
            .map(|index| applied(index, u32::try_from(index).unwrap(), 10))
            .collect();
        let definition = Pattern::from_applied(&tapes[0])
            .unwrap()
            .transfer
            .source
            .asset
            .definition
            .clone();
        let signed = |index: usize, keys: &KeyPair| {
            TransactionBuilder::new(
                context.source.network_id,
                owners[index].clone(),
                FeePaymentIntent::authority(vec![], None),
            )
            .with_instructions([isi::Transfer::asset_quantity(
                AssetId::of(definition.clone(), owners[index].clone()),
                Quantity::one(),
                CARPENTER_ID.clone(),
            )])
            .sign(keys.private_key())
        };
        let a = signed(0, &ALICE_KEYPAIR);
        let b = signed(1, &BOB_KEYPAIR);
        {
            let history = Pass::Initial.history(&tapes);
            let mut scan = Scan::new(history.len()).unwrap();
            for tape in history {
                scan.observe_tape(tape).unwrap();
            }
            let mut scan = scan.resolve(&SCRATCH).unwrap();
            assert!(scan.next(&a, context).is_none());
            assert_eq!(
                Pass::Initial.resume_at(
                    0,
                    2,
                    std::iter::once(scan.scan.pattern_index(&b).is_some())
                ),
                Some(1)
            );
        }
        tapes.push(applied(0, 257, 8));
        let history = Pass::Resume.history(&tapes);
        let mut scan = Scan::new(history.len()).unwrap();
        for tape in history {
            scan.observe_tape(tape).unwrap();
        }
        let mut scan = scan.resolve(&SCRATCH).unwrap();
        let mut predicted = scan.next(&b, context).expect("second payer after gap");
        let actual = applied(1, 258, 8);
        let templates = scan.templates.as_slice();
        for (index, effect) in actual.effects.iter().enumerate() {
            let template = &templates[predicted.index];
            assert_eq!(effect.ordinal as usize, index);
            assert_eq!(template.authority, effect.authority_digest);
            assert_eq!(template.authorizations[index], effect.authorization_context);
            assert!(predicted.kind(template, index) == QuantityKindInput::from(&effect.kind));
        }
        predicted.execute(templates);
        HITS.set([0; 2]);
        let mut prefix = None;
        for effect in &actual.effects {
            let (step, _) = predicted
                .checked(
                    templates,
                    prefix,
                    &context,
                    &effect.authority_digest,
                    &effect.authorization_context,
                    &QuantityKindInput::from(&effect.kind),
                )
                .unwrap();
            prefix = Some(step);
        }
        assert_eq!(HITS.get(), [1, 1]);
    }

    #[test]
    fn scan_preserves_shared_balances_fee_aliasing_and_every_intermediate_credit() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            asset::AssetId,
            isi,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_test_samples::{ALICE_KEYPAIR, BOB_KEYPAIR};
        let recipient = AccountId::new(
            KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let context = pair().context;
        let seed = |account: &AccountId, destination: &AccountId, credits: u32| {
            let mut row = pair();
            let [principal, fee] = row.effects.as_mut_slice() else {
                unreachable!()
            };
            let FastpqExecutionEffectKindV1::Transfer(t) = &mut principal.kind else {
                unreachable!()
            };
            let FastpqExecutionEffectKindV1::Burn(f) = &mut fee.kind else {
                unreachable!()
            };
            t.source.account = account.clone();
            f.balance.account = account.clone();
            t.destination.account = destination.clone();
            t.destination_before = (credits - 1).into();
            t.destination_after = credits.into();
            f.supply_before = (21 - credits).into();
            f.supply_after = (20 - credits).into();
            if account == destination {
                f.balance_before = credits.into();
                f.balance_after = (credits - 1).into();
            }
            FastpqExecutionEffectsV1 {
                context,
                effects: row.effects.to_vec(),
            }
        };
        let alice = seed(&ALICE_ID, &recipient, 1);
        let bob = seed(&BOB_ID, &recipient, 2);
        let definition = Pattern::from_applied(&alice)
            .unwrap()
            .transfer
            .source
            .asset
            .definition
            .clone();
        let signed = |owner: &AccountId, keys: &KeyPair, to: &AccountId, amount: u64| {
            TransactionBuilder::new(
                context.source.network_id,
                owner.clone(),
                FeePaymentIntent::authority(vec![], None),
            )
            .with_instructions([isi::Transfer::asset_quantity(
                AssetId::of(definition.clone(), owner.clone()),
                amount,
                to.clone(),
            )])
            .sign(keys.private_key())
        };
        let mut scan = Scan::new(2).unwrap();
        scan.observe(Pattern::from_applied(&alice).unwrap())
            .unwrap();
        scan.observe(Pattern::from_applied(&bob).unwrap()).unwrap();
        let mut scan = scan.resolve(&SCRATCH).unwrap();
        let a = signed(&ALICE_ID, &ALICE_KEYPAIR, &recipient, 1);
        let b = signed(&BOB_ID, &BOB_KEYPAIR, &recipient, 1);
        for (i, tx) in [&a, &b, &b, &a, &b, &a, &b, &a].into_iter().enumerate() {
            let row = scan.next(tx, context).unwrap();
            let QuantityKindInput::Transfer(t) = row.kind(&scan.templates.as_slice()[row.index], 0)
            else {
                unreachable!()
            };
            let QuantityKindInput::Burn(f) = row.kind(&scan.templates.as_slice()[row.index], 1)
            else {
                unreachable!()
            };
            let step = u64::try_from(i).unwrap();
            assert_eq!(units(t.destination_before), Some(2 + step));
            assert_eq!(units(t.destination_after), Some(3 + step));
            assert_eq!(t.source_after, f.balance_before);
            assert_eq!(units(f.supply_after), Some(17 - step));
        }
        assert!(scan.next(&a, context).is_none());
        let own = seed(&ALICE_ID, &ALICE_ID, 10);
        let mut scan = Scan::new(1).unwrap();
        scan.observe(Pattern::from_applied(&own).unwrap()).unwrap();
        let mut scan = scan.resolve(&SCRATCH).unwrap();
        assert!(
            scan.next(&signed(&ALICE_ID, &ALICE_KEYPAIR, &ALICE_ID, 2), context)
                .is_none()
        );
        let row = scan
            .next(&signed(&ALICE_ID, &ALICE_KEYPAIR, &ALICE_ID, 1), context)
            .unwrap();
        let QuantityKindInput::Transfer(t) = row.kind(&scan.templates.as_slice()[row.index], 0)
        else {
            unreachable!()
        };
        let QuantityKindInput::Burn(f) = row.kind(&scan.templates.as_slice()[row.index], 1) else {
            unreachable!()
        };
        assert_eq!(units(t.source_before), Some(9));
        assert_eq!(units(t.destination_before), Some(8));
        assert_eq!(units(t.destination_after), Some(9));
        assert_eq!(units(f.balance_after), Some(8));
    }

    #[test]
    fn prepared_commitments_require_every_fact_and_the_exact_prior_step() {
        let expected = pair();
        let (templates, mut row) = projection(&expected, &SCRATCH);
        let templates = templates.as_slice();
        let context = row.context;
        let authority = expected.effects[0].authority_digest;
        let auth = expected.effects[0].authorization_context;
        row.execute(templates);
        let t = QuantityKindInput::from(&expected.effects[0].kind);
        let b = QuantityKindInput::from(&expected.effects[1].kind);
        let (prefix, first) = row
            .checked(templates, None, &context, &authority, &auth, &t)
            .unwrap();
        let (result, second) = row
            .checked(templates, Some(prefix), &context, &authority, &auth, &b)
            .unwrap();
        let mut scalar = Commitment::new(context);
        for (item, &length) in expected.effects.iter().zip([first, second]) {
            assert_eq!(norito::encode_canonical(item).unwrap().len(), length);
            scalar.append(EffectRef::from(item)).unwrap();
        }
        assert_eq!(result, &scalar);
        let steps = row.steps.as_ref().unwrap();
        assert!(std::ptr::eq(prefix, &steps[0].0));
        assert!(std::ptr::eq(result, &steps[1].0));
        let other = Hash::new(b"changed");
        let mut changed = context;
        changed.entry.entry_hash = other;
        assert!(
            row.checked(templates, None, &changed, &authority, &auth, &t)
                .is_none()
        );
        assert!(
            row.checked(templates, None, &context, &other, &auth, &t)
                .is_none()
        );
        assert!(
            row.checked(templates, None, &context, &authority, &other, &t)
                .is_none()
        );
        assert!(
            row.checked(templates, None, &context, &authority, &auth, &b)
                .is_none()
        );
        assert!(
            row.checked(templates, Some(result), &context, &authority, &auth, &b)
                .is_none()
        );
        let mut different = expected.effects[0].clone();
        different.authorization_context = other;
        let mut foreign = Commitment::new(context);
        foreign.append(EffectRef::from(&different)).unwrap();
        assert!(
            row.checked(templates, Some(&foreign), &context, &authority, &auth, &b)
                .is_none()
        );
        let QuantityKindInput::Transfer(mut wrong) = t else {
            unreachable!()
        };
        wrong.destination.incarnation =
            AxtAssetIncarnationV1::try_from_bytes(other.into()).unwrap();
        assert!(
            row.checked(
                templates,
                None,
                &context,
                &authority,
                &auth,
                &QuantityKindInput::Transfer(wrong)
            )
            .is_none()
        );
        let QuantityKindInput::Burn(mut wrong) = b else {
            unreachable!()
        };
        let zero = Quantity::zero();
        wrong.supply_after = &zero;
        assert!(
            row.checked(
                templates,
                Some(prefix),
                &context,
                &authority,
                &auth,
                &QuantityKindInput::Burn(wrong)
            )
            .is_none()
        );
        assert_eq!(units(&Quantity::from(1_u128 << 100)), None);
    }
}
