//! Quantity facts and source artefacts for one run of ordinary payments.
//!
//! The ordinary executor applies one payment of each payer first. Its complete
//! tape supplies the assets, authority and fee of that payer's later payments.
//! Each later payment brings its own recipient and amount. A run projects every
//! balance and the fee supply in source order from applied State, and workers
//! then build the same tape, commitment and measurement that the ordinary
//! executor would append for each payment. Intermediate values stay in those
//! artefacts. World receives one checked net write per balance or supply.
//!
//! Nothing here decides whether a payment may execute. The network owner proves
//! that before it asks for a projection, and it drops the whole run on refusal.

use super::*;
use crate::state::fastpq_quantity_capture::commitment_journal::PreparedRunJournal;
use crate::state::fastpq_quantity_write_plan::ExpectedQuantityWrite;
use iroha_allocation::AllocationReservation;
use iroha_data_model::parameter::FastpqSourcePolicyV1;

// Every table of all payment runs in this process shares this ceiling, apart
// from the execution pool and the lookahead's own scratch. It holds the ledger,
// both lookup maps and the rows of one run. The artefacts those rows own are
// the ones each ordinary child stages. A refusal shortens the run or leaves the
// payments to the ordinary executor; it never reaches a result.
static RUN_SCRATCH: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(64 * 1024 * 1024));
/// Bytes that `maps` ordered maps need for `entries` entries together.
///
/// Below its root a B-tree node is at least five elevenths full, which leaves
/// the rest of a third slot per entry for its links. A root may hold a single
/// entry, so each map also funds one complete node.
pub(in crate::state) const fn map_bytes<K, V>(maps: usize, entries: usize) -> Option<usize> {
    let (Some(roots), Some(slots)) = (maps.checked_mul(12), entries.checked_mul(3)) else {
        return None;
    };
    match roots.checked_add(slots) {
        Some(slots) => slots.checked_mul(size_of::<(K, V)>()),
        None => None,
    }
}

/// One whole quantity that a payment may move.
struct Cell<K> {
    key: K,
    /// Projection that last read this key from State.
    epoch: u64,
    // Applied value at that read, or none if it is absent, fractional or too
    // large for an inline word. Such a cell admits no projection.
    applied: Option<u64>,
    value: u64,
    moved: bool,
    /// Era of the last proof that credits to this key ignore every amount.
    credited: u64,
}

impl<K> Cell<K> {
    fn set(&mut self, value: u64) {
        self.value = value;
        self.moved = true;
    }
}

fn asset_id(balance: &Balance) -> AssetId {
    AssetId::with_scope(
        balance.asset.definition.clone(),
        balance.account.clone(),
        balance.scope,
    )
}

/// The complete facts of one payment staged by the ordinary executor.
pub(in crate::state) struct ObservedPayment(Resolved);

impl ObservedPayment {
    /// Read the sole pending tape of an execution that has not been applied yet.
    /// Any other shape, scope, fraction or self-payment has no reusable facts.
    pub(in crate::state) fn from_pending(
        transaction: &StateTransaction<'_, '_>,
        call: &Hash,
    ) -> Option<Self> {
        let pending = &transaction.pending_fastpq_quantity_candidate;
        if pending.issue.is_some()
            || pending.entries.len() != 1
            || pending.commitments.entry_count() != 1
        {
            return None;
        }
        let entry = pending.entries.get(call)?;
        let pattern = Pattern::from_applied(entry.wire())?;
        let (t, f) = (pattern.transfer, pattern.burn);
        if t.source.account == t.destination.account
            || pending.commitments.get(call)?.count() != 2
            || [&t.source_after, &t.destination_after, &f.balance_after]
                .into_iter()
                .any(|value| units(value).is_none_or(|value| value == 0))
        {
            return None;
        }
        Some(Self(Resolved {
            slots: [0; 3],
            source: t.source.clone(),
            destination: t.destination.clone(),
            balance: f.balance.clone(),
            amount: t.amount.clone(),
            fee: f.amount.clone(),
            debit: units(&t.amount)?,
            cost: units(&f.amount)?,
            authority: pattern.authority,
            authorizations: pattern.authorizations,
        }))
    }

    /// Principal source, principal destination and fee balance, in that order.
    pub(in crate::state) fn assets(&self) -> [AssetId; 3] {
        [&self.0.source, &self.0.destination, &self.0.balance].map(asset_id)
    }

    pub(in crate::state) fn amount(&self) -> &Quantity {
        &self.0.amount
    }

    pub(in crate::state) fn fee(&self) -> &Quantity {
        &self.0.fee
    }

    /// Digest of the transfer's typed authorization in this payment's tape.
    pub(in crate::state) fn transfer_authorization(&self) -> Hash {
        self.0.authorizations[0]
    }

    /// Common authority recorded by both owned effects.
    pub(in crate::state) fn authority_digest(&self) -> Hash {
        self.0.authority
    }

    /// Authorization recorded by the fee burn.
    pub(in crate::state) fn burn_authorization(&self) -> Hash {
        self.0.authorizations[1]
    }
}

/// Immutable facts shared by every later payment of one payer.
pub(in crate::state) struct PaymentFacts {
    /// The observed payment. Its recipient and amount are only an example.
    resolved: Resolved,
    supply: usize,
    /// Largest fee admission may demand before the principal moves.
    reserve: u64,
}

impl PaymentFacts {
    /// Whether an instruction moves this payer's observed asset in whole units.
    pub(in crate::state) fn covers(&self, payment: &TransferAsset) -> bool {
        let source = &self.resolved.source;
        payment.source.account() == &source.account
            && payment.source.definition() == &source.asset.definition
            && payment.source.scope() == &source.scope
            && units(&payment.object).is_some_and(|amount| amount != 0)
    }

    /// Principal source, one named recipient and fee balance, in that order.
    pub(in crate::state) fn assets_to(&self, recipient: &AccountId) -> [AssetId; 3] {
        let mut destination = asset_id(&self.resolved.destination);
        destination.account = recipient.clone();
        [
            asset_id(&self.resolved.source),
            destination,
            asset_id(&self.resolved.balance),
        ]
    }

    /// The observed transfer authorization, valid for exactly its own payment.
    pub(in crate::state) fn observed_authorization(
        &self,
        payment: &ProjectedPayment<'_>,
    ) -> Option<Hash> {
        let known = &self.resolved;
        (known.destination.account == payment.recipient.balance.account
            && known.debit == payment.debit
            && &known.amount == payment.amount)
            .then_some(known.authorizations[0])
    }

    /// Credit for the tape of one projected payment, all of it inline.
    pub(in crate::state) fn tape_bytes() -> Option<usize> {
        QuantityTape::inline_bytes(2)
    }

    /// Build both effects of one projected payment away from State.
    ///
    /// `paid` is this tape's exact credit. The State thread reserved it, so its
    /// refund belongs to the native attempt whichever thread drops the tape.
    /// Every bound equals the ordinary optional-tape bound. A refusal returns
    /// no partial artefact.
    pub(in crate::state) fn prepare(
        &self,
        expanded: &ExpandedPayment<'_>,
        transfer_authorization: Hash,
        policy: &FastpqSourcePolicyV1,
        paid: AllocationReservation,
    ) -> Option<PreparedQuantityRow> {
        let limit = &policy.intrinsic;
        let known = &self.resolved;
        let projected = expanded.projected;
        // Every copied identity is inline, so this needs no allocation.
        let resolved = Resolved {
            slots: [0; 3],
            source: known.source.clone(),
            destination: projected.recipient.balance.clone(),
            balance: known.balance.clone(),
            amount: projected.amount.clone(),
            fee: known.fee.clone(),
            debit: projected.debit,
            cost: known.cost,
            authority: known.authority,
            authorizations: [transfer_authorization, known.authorizations[1]],
        };
        let payment = &expanded.payment;
        let [(_, first), (commitment, second)] = payment.commitments(&resolved)?;
        let tape = QuantityTape::prepare_authorized(
            payment.context,
            &[],
            (0..2).map(|i| Ok((resolved.authorizations[i], payment.kind(&resolved, i)))),
            resolved.authority,
            usize::try_from(limit.max_deltas).ok()?,
            |_| Ok(paid),
        )
        .ok()?;
        // Both writers consume Payment::kind. Only the serial projection is
        // independent of field selection in that shared worker representation.
        if !projected.matches_tape(tape.wire()) {
            return None;
        }
        let input_bytes = u64::try_from(first.checked_add(second)?).ok()?;
        let statement_bytes = QuantityTapeLength::new(payment.context, None)
            .and_then(|length| length.append(first)?.append(second)?.bytes())
            .or_else(|| norito::canonical_frame_len(tape.wire()).ok())?;
        let full = QuantityCandidateUsage {
            entries: 1,
            deltas: 2,
            input_bytes,
            statement_bytes: u64::try_from(statement_bytes).ok()?,
        };
        if full.input_bytes > limit.max_input_transcript_bytes
            || full.statement_bytes > limit.max_statement_bytes
        {
            return None;
        }
        Some(PreparedQuantityRow {
            entry: QuantityArchivedEntry {
                tape,
                measurement: QuantityEntryMeasurement {
                    baseline: QuantityCandidateUsage::default(),
                    full,
                },
            },
            commitment,
        })
    }
}

/// One recipient of a payer's observed asset and its ledger position.
pub(in crate::state) struct Recipient {
    balance: Balance,
    slot: usize,
}

/// One payment's exact position in the serial chain. Keep the checked words
/// until the worker actually needs the canonical quantities. In particular the
/// projection never carries the ordinary lookahead's two commitment slots.
pub(in crate::state) struct ProjectedPayment<'run> {
    /// Original entry and physical routing for the two effects.
    context: FastpqExecutionEffectContextV1,
    /// Principal before and after transfer, before any fee debit.
    source: (u64, u64),
    /// Recipient before and after transfer.
    destination: (u64, u64),
    /// Fee balance before and after burn, possibly the same cell as source.
    balance: (u64, u64),
    /// Fee asset supply before and after burn.
    supply: (u64, u64),
    recipient: &'run Recipient,
    amount: &'run Quantity,
    debit: u64,
}

impl ProjectedPayment<'_> {
    /// Check the owned intermediate quantities directly against the ledger,
    /// including the intervening balance when the fee and principal share a key.
    fn matches_tape(&self, tape: &FastpqExecutionEffectsV1) -> bool {
        let [first, second] = tape.effects.as_slice() else {
            return false;
        };
        let (FastpqExecutionEffectKindV1::Transfer(t), FastpqExecutionEffectKindV1::Burn(b)) =
            (&first.kind, &second.kind)
        else {
            return false;
        };
        units(&t.source_before) == Some(self.source.0)
            && units(&t.source_after) == Some(self.source.1)
            && units(&t.destination_before) == Some(self.destination.0)
            && units(&t.destination_after) == Some(self.destination.1)
            && units(&b.balance_before) == Some(self.balance.0)
            && units(&b.balance_after) == Some(self.balance.1)
            && units(&b.supply_before) == Some(self.supply.0)
            && units(&b.supply_after) == Some(self.supply.1)
    }

    /// Materialize the same eight scale-zero quantities once on the worker.
    pub(in crate::state) fn expand(&self) -> ExpandedPayment<'_> {
        let pair = |(before, after): (u64, u64)| (Quantity::from(before), Quantity::from(after));
        ExpandedPayment {
            projected: self,
            payment: Payment {
                context: self.context,
                index: 0,
                source: pair(self.source),
                destination: pair(self.destination),
                balance: pair(self.balance),
                supply: pair(self.supply),
                steps: None,
            },
        }
    }
}

/// Worker-local quantities shared by the transcript, tape and supply event.
pub(in crate::state) struct ExpandedPayment<'run> {
    /// Immutable identities, amount and debit behind this expansion.
    projected: &'run ProjectedPayment<'run>,
    /// Canonical input for both ordinary effect commitments.
    payment: Payment,
}

impl ExpandedPayment<'_> {
    /// Principal source before and after the transfer.
    pub(in crate::state) fn source(&self) -> &(Quantity, Quantity) {
        &self.payment.source
    }

    /// Recipient before and after the transfer.
    pub(in crate::state) fn destination(&self) -> &(Quantity, Quantity) {
        &self.payment.destination
    }

    /// Fee supply immediately after this burn.
    pub(in crate::state) fn supply_after(&self) -> &Quantity {
        &self.payment.supply.1
    }
}

/// Every balance and supply the observed payers and their recipients may move.
///
/// Positions are append-only for the life of one block, so retained facts keep
/// their indexes. A new projection reads each value from State at first use.
pub(in crate::state) struct RunLedger {
    epoch: u64,
    /// Advances when an ordinary payment may have changed a recipient's rules.
    era: u64,
    balances: ChargedBuffer<Cell<AssetId>>,
    /// Lookup only. It holds one entry per admitted cell and is never iterated.
    positions: BTreeMap<AssetId, usize>,
    /// Cells read by the current projection, in the order of first use.
    touched: ChargedBuffer<usize>,
    supplies: ChargedBuffer<Cell<AssetDefinitionId>>,
    /// Recipient decisions held by all payers together, and their bound.
    decisions: usize,
    max_decisions: usize,
    /// Credit for `positions` and for every payer's decided recipients.
    _maps: AllocationReservation,
}

impl RunLedger {
    /// Distinct payers retained at once.
    pub(in crate::state) const PAYERS: usize = HISTORY;
    /// Distinct recipients retained for one block. The scratch pool funds them.
    const RECIPIENTS: usize = 32_768;

    /// Fund every row for a block of `inputs` and runs of at most `run` payments.
    pub(in crate::state) fn new(inputs: usize, run: usize) -> Option<Self> {
        let max_decisions = inputs.min(Self::RECIPIENTS);
        let capacity = 3 * Self::PAYERS + max_decisions;
        // Every payer keeps its own recipient map, often with a single entry.
        let maps = map_bytes::<AssetId, usize>(1, capacity)?.checked_add(map_bytes::<
            &AccountId,
            Option<Recipient>,
        >(
            Self::PAYERS,
            max_decisions,
        )?)?;
        Some(Self {
            epoch: 0,
            era: 1,
            balances: ChargedBuffer::new(capacity, &RUN_SCRATCH).ok()?,
            positions: BTreeMap::new(),
            touched: ChargedBuffer::new(capacity.min(3 * run), &RUN_SCRATCH).ok()?,
            supplies: ChargedBuffer::new(4, &RUN_SCRATCH).ok()?,
            decisions: 0,
            max_decisions,
            _maps: Self::fund(maps)?,
        })
    }

    /// Hold run scratch for tables of `bytes` until the credit is dropped.
    pub(in crate::state) fn fund(bytes: usize) -> Option<AllocationReservation> {
        RUN_SCRATCH.try_reserve_bytes(bytes).ok()
    }

    /// Admit one more retained recipient decision of any payer.
    pub(in crate::state) fn admit_decision(&mut self) -> bool {
        let admitted = self.decisions < self.max_decisions;
        self.decisions += usize::from(admitted);
        admitted
    }

    /// Release the decisions that a forgotten payer retained.
    pub(in crate::state) fn release_decisions(&mut self, count: usize) {
        self.decisions = self.decisions.saturating_sub(count);
    }

    fn locate(&mut self, key: AssetId) -> Option<usize> {
        if let Some(&index) = self.positions.get(&key) {
            return Some(index);
        }
        let index = self.balances.as_slice().len();
        self.balances
            .try_push(Cell {
                key: key.clone(),
                epoch: 0,
                applied: None,
                value: 0,
                moved: false,
                credited: 0,
            })
            .ok()?;
        self.positions.insert(key, index);
        Some(index)
    }

    fn locate_supply(&mut self, key: &AssetDefinitionId) -> Option<usize> {
        let rows = self.supplies.as_slice();
        if let Some(index) = rows.iter().position(|cell| &cell.key == key) {
            return Some(index);
        }
        let index = rows.len();
        self.supplies
            .try_push(Cell {
                key: key.clone(),
                epoch: 0,
                applied: None,
                value: 0,
                moved: false,
                credited: 0,
            })
            .ok()?;
        Some(index)
    }

    /// Assign positions to one observed payment. Capacity refusal retains no facts.
    pub(in crate::state) fn retain(
        &mut self,
        observed: ObservedPayment,
        reserve: u64,
    ) -> Option<PaymentFacts> {
        let mut resolved = observed.0;
        resolved.slots = [
            self.locate(asset_id(&resolved.source))?,
            self.locate(asset_id(&resolved.destination))?,
            self.locate(asset_id(&resolved.balance))?,
        ];
        let supply = self.locate_supply(&resolved.balance.asset.definition)?;
        Some(PaymentFacts {
            resolved,
            supply,
            reserve,
        })
    }

    /// Assign a position to one recipient of a payer's observed asset.
    /// An account whose copy needs its own allocation has no position.
    pub(in crate::state) fn recipient(
        &mut self,
        facts: &PaymentFacts,
        account: &AccountId,
    ) -> Option<Recipient> {
        let mut balance = facts.resolved.destination.clone();
        balance.account = account.clone();
        if !inline_global(&balance) {
            return None;
        }
        let slot = self.locate(asset_id(&balance))?;
        Some(Recipient { balance, slot })
    }

    /// Whether every later credit of this recipient ignores its amount.
    ///
    /// The answer names no payer, so the first proof serves all of them until
    /// `forget_credits`. Only a proof is kept, never a refusal.
    pub(in crate::state) fn credits_ignore_amounts(
        &mut self,
        recipient: &Recipient,
        prove: impl FnOnce() -> bool,
    ) -> bool {
        let era = self.era;
        let cell = &mut self.balances.as_mut_slice()[recipient.slot];
        if cell.credited != era {
            if !prove() {
                return false;
            }
            cell.credited = era;
        }
        true
    }

    /// Drop every retained proof about a recipient.
    pub(in crate::state) fn forget_credits(&mut self) {
        self.era += 1;
    }

    /// Start an empty projection that reads every value from State again.
    pub(in crate::state) fn begin(&mut self) {
        self.epoch += 1;
        self.touched.truncate(0);
    }

    /// Current value of one balance, read from State once per projection.
    fn balance(&mut self, world: &impl WorldReadOnly, index: usize) -> Option<u64> {
        let cell = &mut self.balances.as_mut_slice()[index];
        if cell.epoch != self.epoch {
            self.touched.try_push(index).ok()?;
            cell.epoch = self.epoch;
            cell.applied = world
                .assets()
                .get(&cell.key)
                .and_then(|value| units(value.as_ref()));
            cell.value = cell.applied.unwrap_or(0);
            cell.moved = false;
        }
        cell.applied.map(|_| cell.value)
    }

    fn supply(&mut self, world: &impl WorldReadOnly, index: usize) -> Option<u64> {
        let cell = &mut self.supplies.as_mut_slice()[index];
        if cell.epoch != self.epoch {
            cell.epoch = self.epoch;
            cell.applied = world
                .asset_definitions()
                .get(&cell.key)
                .and_then(|definition| units(definition.total_quantity()));
            cell.value = cell.applied.unwrap_or(0);
            cell.moved = false;
        }
        cell.applied.map(|_| cell.value)
    }

    /// Advance one payment, or leave every value unchanged.
    ///
    /// All balances stay positive. The ordinary executor must handle an empty
    /// balance, which also creates or removes its row and holder entry. The fee
    /// balance must cover the signed fee limit before the principal moves.
    pub(in crate::state) fn project<'run>(
        &mut self,
        world: &impl WorldReadOnly,
        facts: &PaymentFacts,
        recipient: &'run Recipient,
        amount: &'run Quantity,
        context: FastpqExecutionEffectContextV1,
    ) -> Option<ProjectedPayment<'run>> {
        let [payer, _, burn] = facts.resolved.slots;
        let credited = recipient.slot;
        if payer == credited || burn == credited {
            return None;
        }
        let debit = units(amount)?;
        let cost = facts.resolved.cost;
        let source_before = self.balance(world, payer)?;
        let destination_before = self.balance(world, credited)?;
        let fee_before = self.balance(world, burn)?;
        let supply_before = self.supply(world, facts.supply)?;
        let source_after = source_before.checked_sub(debit)?;
        let destination_after = destination_before.checked_add(debit)?;
        let balance_before = if burn == payer {
            source_after
        } else {
            fee_before
        };
        let balance_after = balance_before.checked_sub(cost)?;
        let supply_after = supply_before.checked_sub(cost)?;
        if debit == 0
            || fee_before < facts.reserve
            || [
                source_after,
                destination_before,
                balance_after,
                supply_after,
            ]
            .contains(&0)
            || usize::try_from(destination_after).is_err()
        {
            return None;
        }
        let balances = self.balances.as_mut_slice();
        balances[payer].set(source_after);
        balances[credited].set(destination_after);
        balances[burn].set(balance_after);
        self.supplies.as_mut_slice()[facts.supply].set(supply_after);
        Some(ProjectedPayment {
            context,
            source: (source_before, source_after),
            destination: (destination_before, destination_after),
            balance: (balance_before, balance_after),
            supply: (supply_before, supply_after),
            recipient,
            amount,
            debit,
        })
    }

    /// Largest scratch that `write` takes for a run of `payments`.
    #[cfg(test)]
    pub(in crate::state) const fn write_bytes(payments: usize) -> usize {
        // A source and a fee balance of each payer, every recipient, the supplies.
        (2 * Self::PAYERS + payments + 4)
            * size_of::<ExpectedQuantityWrite<QuantityWriteKey, Quantity>>()
    }

    /// Write the net change of the whole projection inside one World child.
    ///
    /// Each write consumes a permit that binds the applied value before it. An
    /// error leaves a partial child, which its owner must drop.
    pub(in crate::state) fn write(
        &self,
        transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), &'static str> {
        let cells = self.balances.as_slice();
        let balances = self
            .touched
            .as_slice()
            .iter()
            .map(|&index| &cells[index])
            .filter(|cell| cell.moved);
        let supplies = self
            .supplies
            .as_slice()
            .iter()
            .filter(|cell| cell.epoch == self.epoch && cell.moved);
        let count = balances.clone().count() + supplies.clone().count();
        let mut rows = ChargedBuffer::new(count, &RUN_SCRATCH)
            .map_err(|_| "payment run has no write scratch")?;
        let mut push = |key, applied: Option<u64>, value: u64| {
            rows.push_reserved(ExpectedQuantityWrite {
                key,
                before: Quantity::from(applied.unwrap_or(0)),
                after: Quantity::from(value),
            });
        };
        for cell in balances.clone() {
            push(
                QuantityWriteKey::Balance(cell.key.clone()),
                cell.applied,
                cell.value,
            );
        }
        for cell in supplies.clone() {
            push(
                QuantityWriteKey::Supply(cell.key.clone()),
                cell.applied,
                cell.value,
            );
        }
        let budget = transaction
            .pipeline_ivm_prepared_cache
            .execution_budget()
            .clone();
        let plan = QuantityWritePlan::from_net_writes(rows.drain_all(), &budget)
            .map_err(|_| "payment run write permits were refused")?;
        let observation = &mut transaction.world.quantity_mutation_observation;
        if !observation.is_unused() {
            return Err("payment run needs an unused quantity owner");
        }
        observation.owned = true;
        observation.plan = Some(plan);
        for cell in balances {
            transaction
                .world
                .assign_prechecked_quantity_balance(&cell.key, Quantity::from(cell.value));
        }
        for cell in supplies {
            transaction
                .world
                .assign_quantity_supply(&cell.key, Quantity::from(cell.value));
        }
        let observation = &mut transaction.world.quantity_mutation_observation;
        observation.owned = false;
        let plan = observation
            .plan
            .take()
            .ok_or("payment run lost its write permits")?;
        if transaction.world.assets.has_raw_write()
            || transaction.world.asset_definitions.has_raw_write()
            || !transaction.quantity_post_state_matches(&plan)
            || plan.finish().is_err()
        {
            return Err("payment run differs from its projected balances");
        }
        Ok(())
    }
}

/// One payment's complete archived tape, measurement and final commitment.
pub(in crate::state) struct PreparedQuantityRow {
    entry: QuantityArchivedEntry,
    commitment: Commitment,
}

/// Checked block accounting for one complete run inside the present tables.
pub(in crate::state) struct PreparedQuantityRun {
    /// Owned worker slots in input order. Only a complete, checked vector
    /// can reach publication, and no caller can replace an individual slot.
    rows: Vec<Option<PreparedQuantityRow>>,
    count: usize,
    before: QuantityCandidateUsage,
    after: QuantityCandidateUsage,
    journal: PreparedRunJournal,
}

impl QuantityCandidateArchive {
    /// Payments a run may append before either evidence table has to grow.
    ///
    /// The ordinary executor performs every growth, so both tables keep the
    /// capacity, the allocation order and the refusal they have without runs.
    /// `None` if this block's archive already belongs to that executor alone.
    pub(in crate::state) fn run_room(&self) -> Option<usize> {
        if self.issue.is_some()
            || self.base_usage.is_some()
            || self.source_census.is_preparing_or_sealed()
            || self.entries.is_frozen()
        {
            return None;
        }
        let archived = self
            .entries
            .capacity_after(None)
            .saturating_sub(self.entries.len());
        Some(archived.min(self.commitments.run_room()?))
    }

    /// Physical rows of the optional archive and of the mandatory journal.
    #[cfg(test)]
    pub(in crate::state) fn table_capacities_for_test(&self) -> [usize; 2] {
        [
            self.entries.capacity_after(None),
            self.commitments.capacity_for_test(),
        ]
    }

    /// Check a run of fresh entries against the block bounds and table room.
    ///
    /// `None` changes nothing. In particular an archive that already recorded
    /// an issue stays with the ordinary executor, which owns that diagnosis.
    pub(in crate::state) fn prepare_run(
        &self,
        rows: Vec<Option<PreparedQuantityRow>>,
        policy: &FastpqSourcePolicyV1,
    ) -> Option<PreparedQuantityRun> {
        let count = rows.len();
        if count > self.run_room()? {
            return None;
        }
        let mut after = self.usage;
        for slot in &rows {
            let row = slot.as_ref()?;
            if self
                .entries
                .get(&row.entry.context.entry.entry_hash)
                .is_some()
            {
                return None;
            }
            after = after.checked_add(row.entry.measurement.full)?;
        }
        let block = &policy.block;
        if after.entries > u64::from(block.max_executed_entries)
            || after.deltas > u64::from(block.max_deltas)
            || after.input_bytes > block.max_input_transcript_bytes
            || after.statement_bytes > block.max_total_statement_bytes
        {
            return None;
        }
        let journal = self.commitments.prepare_run(rows.iter().map(|slot| {
            let row = slot.as_ref().expect("every worker slot was checked");
            row.commitment.context().entry.entry_hash
        }))?;
        Some(PreparedQuantityRun {
            rows,
            count,
            before: self.usage,
            after,
            journal,
        })
    }

    /// Publish the prepared rows after their one World child was applied.
    pub(in crate::state) fn append_run(&mut self, prepared: PreparedQuantityRun) {
        let expected = self.entries.len() + prepared.count;
        if self.usage != prepared.before
            || prepared.rows.len() != prepared.count
            || self.run_room().is_none_or(|room| room < prepared.count)
        {
            self.poison(QuantityCaptureIssue::InvalidFacts);
            self.commitments.invalidate();
            return;
        }
        let entries = &mut self.entries;
        self.commitments.append_run(
            prepared.journal,
            prepared.rows.into_iter().map(|slot| {
                // prepare_run checked every slot and transferred the vector
                // into this private owner without any intervening mutation.
                let row = slot.expect("prepared quantity run contains only complete rows");
                entries.insert_reserved(row.entry.context.entry.entry_hash, row.entry);
                row.commitment
            }),
        );
        self.usage = prepared.after;
        if self.entries.len() != expected {
            self.poison(QuantityCaptureIssue::InvalidFacts);
        }
    }
}

/// One proof serves every payer, and none outlives a change of the rules.
#[test]
fn a_credit_proof_lasts_until_the_ledger_forgets_it() {
    let original = super::tests::pair();
    let transfer = Pattern::from_applied(&original).unwrap().transfer;
    let mut ledger = RunLedger::new(64, 64).unwrap();
    let [first, second] = [&transfer.destination, &transfer.source].map(|balance| Recipient {
        balance: balance.clone(),
        slot: ledger.locate(asset_id(balance)).unwrap(),
    });
    let mut asked = 0;
    let mut proves = |ledger: &mut RunLedger, recipient: &Recipient, answer: bool| {
        ledger.credits_ignore_amounts(recipient, || {
            asked += 1;
            answer
        })
    };
    // A refusal is asked again, and a proof is not.
    assert!(!proves(&mut ledger, &first, false));
    assert!(proves(&mut ledger, &first, true));
    assert!(proves(&mut ledger, &first, false));
    assert!(!proves(&mut ledger, &second, false));
    ledger.forget_credits();
    assert!(!proves(&mut ledger, &first, false));
    assert_eq!(asked, 4);
}

/// A producer substitution can make both writers agree while the ledger differs.
#[test]
fn prepared_tape_checks_each_intermediate_against_the_serial_projection() {
    let original = super::tests::pair();
    let pattern = Pattern::from_applied(&original).unwrap();
    let transfer = pattern.transfer;
    let burn = pattern.burn;
    let facts = PaymentFacts {
        resolved: Resolved {
            slots: [0, 1, 0],
            source: transfer.source.clone(),
            destination: transfer.destination.clone(),
            balance: burn.balance.clone(),
            amount: transfer.amount.clone(),
            fee: burn.amount.clone(),
            debit: 1,
            cost: 1,
            authority: pattern.authority,
            authorizations: pattern.authorizations,
        },
        supply: 0,
        reserve: 1,
    };
    let recipient = Recipient {
        balance: transfer.destination.clone(),
        slot: 1,
    };
    let projected = ProjectedPayment {
        context: original.context,
        source: (10, 9),
        destination: (0, 1),
        balance: (9, 8),
        supply: (10, 9),
        recipient: &recipient,
        amount: &transfer.amount,
        debit: 1,
    };
    let credit = PaymentFacts::tape_bytes().unwrap();
    let budget = AllocationBudget::new(credit);
    let prepare = |expanded: &ExpandedPayment<'_>| {
        facts.prepare(
            expanded,
            pattern.authorizations[0],
            &FastpqSourcePolicyV1::bootstrap(),
            budget.try_reserve_bytes(credit).unwrap(),
        )
    };
    let good = prepare(&projected.expand()).unwrap();
    assert_eq!(good.entry.wire(), &original);
    assert_eq!(good.commitment, Commitment::try_from(&original).unwrap());
    drop(good);
    for field in 0..8 {
        let mut expanded = projected.expand();
        let payment = &mut expanded.payment;
        match field {
            0 => payment.source.0.clone_from(&payment.source.1),
            1 => payment.source.1.clone_from(&payment.source.0),
            2 => payment.destination.0.clone_from(&payment.destination.1),
            3 => payment.destination.1.clone_from(&payment.destination.0),
            4 => payment.balance.0.clone_from(&payment.balance.1),
            5 => payment.balance.1.clone_from(&payment.balance.0),
            // Both writers now take supply_after in place of supply_before.
            6 => payment.supply.0.clone_from(&payment.supply.1),
            _ => payment.supply.1.clone_from(&payment.supply.0),
        }
        assert!(prepare(&expanded).is_none(), "substitution {field}");
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
