//! Physically admitted immutable complete tapes and allocation-free archive publication.
//!
//! The original execution pool funds exact canonical effect backing and nested
//! controller/quantity clones before any copy. Archive growth moves these owners;
//! it never clones payloads or allocates after the quantity callback returns.

use std::{alloc::Layout, ops::Deref};

use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationReservation, ChargedBuffer, ChargedBufferError,
    ChargedShared, ReservedChargedShared,
};
use iroha_crypto::Hash;
use iroha_data_model::fastpq::{
    FastpqExecutionAssetV1, FastpqExecutionBalanceV1, FastpqExecutionEffectContextV1,
    FastpqExecutionEffectKindV1, FastpqExecutionEffectV1, FastpqExecutionEffectsV1,
    FastpqExecutionSupplyChangeV1, FastpqExecutionTransferV1,
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId},
    nexus::AxtAssetIncarnationV1,
};
use iroha_primitives::numeric::Quantity;

use super::fastpq_quantity_capture::QuantityCaptureIssue;

/// Borrowed physical identity. This is not a wire type and never acquires a schema name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct QuantityBalanceInput<'a> {
    pub(super) definition: &'a AssetDefinitionId,
    pub(super) incarnation: AxtAssetIncarnationV1,
    pub(super) account: &'a AccountId,
    pub(super) scope: AssetBalanceScope,
}

impl<'a> From<&'a FastpqExecutionBalanceV1> for QuantityBalanceInput<'a> {
    fn from(value: &'a FastpqExecutionBalanceV1) -> Self {
        Self {
            definition: &value.asset.definition,
            incarnation: value.asset.incarnation,
            account: &value.account,
            scope: value.scope,
        }
    }
}

/// Views of the values computed by the original transfer preparation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct QuantityTransferInput<'a> {
    pub(super) source: QuantityBalanceInput<'a>,
    pub(super) destination: QuantityBalanceInput<'a>,
    pub(super) amount: &'a Quantity,
    pub(super) source_before: &'a Quantity,
    pub(super) source_after: &'a Quantity,
    pub(super) destination_before: &'a Quantity,
    pub(super) destination_after: &'a Quantity,
}

/// Views of the values that the original supply preparation will actually apply.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct QuantitySupplyInput<'a> {
    pub(super) balance: QuantityBalanceInput<'a>,
    pub(super) amount: &'a Quantity,
    pub(super) balance_before: &'a Quantity,
    pub(super) balance_after: &'a Quantity,
    pub(super) supply_before: &'a Quantity,
    pub(super) supply_after: &'a Quantity,
}

/// Allocation-free inputs; only the existing owned canonical DTO is serialized.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QuantityKindInput<'a> {
    Transfer(QuantityTransferInput<'a>),
    Mint(QuantitySupplyInput<'a>),
    Burn(QuantitySupplyInput<'a>),
    Retire(&'a AssetDefinitionId, AxtAssetIncarnationV1),
}

impl<'a> From<&'a FastpqExecutionEffectKindV1> for QuantityKindInput<'a> {
    fn from(kind: &'a FastpqExecutionEffectKindV1) -> Self {
        match kind {
            FastpqExecutionEffectKindV1::Retire(asset) => {
                Self::Retire(&asset.definition, asset.incarnation)
            }
            FastpqExecutionEffectKindV1::Transfer(value) => Self::Transfer(QuantityTransferInput {
                source: (&value.source).into(),
                destination: (&value.destination).into(),
                amount: &value.amount,
                source_before: &value.source_before,
                source_after: &value.source_after,
                destination_before: &value.destination_before,
                destination_after: &value.destination_after,
            }),
            FastpqExecutionEffectKindV1::Mint(value) | FastpqExecutionEffectKindV1::Burn(value) => {
                let input = QuantitySupplyInput {
                    balance: (&value.balance).into(),
                    amount: &value.amount,
                    balance_before: &value.balance_before,
                    balance_after: &value.balance_after,
                    supply_before: &value.supply_before,
                    supply_after: &value.supply_after,
                };
                if matches!(kind, FastpqExecutionEffectKindV1::Mint(_)) {
                    Self::Mint(input)
                } else {
                    Self::Burn(input)
                }
            }
        }
    }
}

impl<'a> QuantityKindInput<'a> {
    /// Borrow the exact original facts into the sole model commitment projection.
    pub(super) fn commitment_input(
        self,
    ) -> iroha_data_model::fastpq::FastpqExecutionEffectKindRefV1<'a> {
        use iroha_data_model::fastpq::{
            FastpqExecutionAssetRefV1 as Asset, FastpqExecutionBalanceRefV1 as Balance,
            FastpqExecutionEffectKindRefV1 as Kind, FastpqExecutionSupplyChangeRefV1 as Supply,
            FastpqExecutionTransferRefV1 as Transfer,
        };
        fn balance(value: QuantityBalanceInput<'_>) -> Balance<'_> {
            Balance {
                asset: Asset {
                    definition: value.definition,
                    incarnation: value.incarnation,
                },
                account: value.account,
                scope: value.scope,
            }
        }
        fn supply(value: QuantitySupplyInput<'_>) -> Supply<'_> {
            Supply {
                balance: balance(value.balance),
                amount: value.amount,
                balance_before: value.balance_before,
                balance_after: value.balance_after,
                supply_before: value.supply_before,
                supply_after: value.supply_after,
            }
        }
        match self {
            Self::Transfer(value) => Kind::Transfer(Transfer {
                source: balance(value.source),
                destination: balance(value.destination),
                amount: value.amount,
                source_before: value.source_before,
                source_after: value.source_after,
                destination_before: value.destination_before,
                destination_after: value.destination_after,
            }),
            Self::Mint(value) => Kind::Mint(supply(value)),
            Self::Burn(value) => Kind::Burn(supply(value)),
            Self::Retire(definition, incarnation) => Kind::Retire(Asset {
                definition,
                incarnation,
            }),
        }
    }
}

/// The concrete canonical Vec and every nested clone retain their original funding.
/// Only immutable access escapes; no safe operation can grow or extract the Vec.
pub(super) struct QuantityTape {
    wire: FastpqExecutionEffectsV1,
    // Physical payload above must drop before either backing or nested credits.
    _effects_charge: AllocationCharge,
    _nested_charges: ChargedBuffer<AllocationCharge>,
}

impl Deref for QuantityTape {
    type Target = FastpqExecutionEffectsV1;
    fn deref(&self) -> &Self::Target {
        &self.wire
    }
}
impl std::fmt::Debug for QuantityTape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuantityTape")
            .field("effects", &self.wire.effects.len())
            .finish_non_exhaustive()
    }
}
impl QuantityTape {
    pub(super) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self._effects_charge.belongs_to(budget)
            && self._nested_charges.belongs_to(budget)
            && self
                ._nested_charges
                .as_slice()
                .iter()
                .all(|charge| charge.belongs_to(budget))
    }
    pub(super) fn wire(&self) -> &FastpqExecutionEffectsV1 {
        &self.wire
    }

    /// Corrupt only the fixed entry identity for original-census adversarial controls.
    #[cfg(test)]
    pub(super) fn substitute_entry_hash_for_test(&mut self, entry_hash: Hash) {
        self.wire.context.entry.entry_hash = entry_hash;
    }

    /// Change only the scope of a disposable ordinary fee burn for the
    /// payment-shape guard. The altered tape must never be published.
    #[cfg(test)]
    pub(super) fn substitute_fee_scope_for_test(&mut self, scope: AssetBalanceScope) {
        let [_, fee] = self.wire.effects.as_mut_slice() else {
            panic!("expected a transfer and fee burn")
        };
        let FastpqExecutionEffectKindV1::Burn(burn) = &mut fee.kind else {
            panic!("expected a fee burn")
        };
        assert_ne!(burn.balance.scope, scope);
        burn.balance.scope = scope;
    }

    #[cfg(test)]
    pub(super) fn prepare(
        context: FastpqExecutionEffectContextV1,
        prefix: &[FastpqExecutionEffectV1],
        added: &[FastpqExecutionEffectKindV1],
        authority_digest: Hash,
        authorization_context: Hash,
        max_effects: usize,
        budget: &AllocationBudget,
    ) -> Result<Self, QuantityCaptureIssue> {
        Self::prepare_inputs(
            context,
            prefix,
            added.iter().map(|kind| Ok(kind.into())),
            authority_digest,
            authorization_context,
            max_effects,
            budget,
        )
    }

    /// Retain one complete replacement before executing its new original effects.
    pub(super) fn prepare_inputs<'a, Inputs>(
        context: FastpqExecutionEffectContextV1,
        prefix: &[FastpqExecutionEffectV1],
        added: Inputs,
        authority_digest: Hash,
        authorization_context: Hash,
        max_effects: usize,
        budget: &AllocationBudget,
    ) -> Result<Self, QuantityCaptureIssue>
    where
        Inputs:
            Clone + ExactSizeIterator<Item = Result<QuantityKindInput<'a>, QuantityCaptureIssue>>,
    {
        Self::prepare_authorized(
            context,
            prefix,
            added.map(|kind| kind.map(|kind| (authorization_context, kind))),
            authority_digest,
            max_effects,
            |bytes| {
                budget
                    .try_reserve_bytes(bytes)
                    .map_err(QuantityCaptureIssue::Admission)
            },
        )
    }

    /// Bytes of a complete tape of `count` effects whose copies are all inline.
    pub(super) fn inline_bytes(count: usize) -> Option<usize> {
        Layout::array::<FastpqExecutionEffectV1>(count)
            .ok()
            .map(|layout| layout.size())
    }

    /// Prepare a complete tape whose added effects each name their own purpose.
    /// One authority owns the whole entry, exactly as successive appends record it.
    /// `reserve` supplies the complete credit before the first copy.
    pub(super) fn prepare_authorized<'a, Inputs>(
        context: FastpqExecutionEffectContextV1,
        prefix: &[FastpqExecutionEffectV1],
        added: Inputs,
        authority_digest: Hash,
        max_effects: usize,
        reserve: impl FnOnce(usize) -> Result<AllocationReservation, QuantityCaptureIssue>,
    ) -> Result<Self, QuantityCaptureIssue>
    where
        Inputs: Clone
            + ExactSizeIterator<Item = Result<(Hash, QuantityKindInput<'a>), QuantityCaptureIssue>>,
    {
        let count = prefix
            .len()
            .checked_add(added.len())
            .ok_or(QuantityCaptureIssue::Capacity)?;
        if count > max_effects || u32::try_from(count).is_err() {
            return Err(QuantityCaptureIssue::Capacity);
        }
        if prefix
            .iter()
            .enumerate()
            .any(|(index, effect)| usize::try_from(effect.ordinal).ok() != Some(index))
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let mut nested_count = 0usize;
        let mut nested_bytes = 0usize;
        let mut add_layout = |layout: Layout| {
            nested_count = nested_count
                .checked_add(1)
                .ok_or(QuantityCaptureIssue::Capacity)?;
            nested_bytes = nested_bytes
                .checked_add(layout.size())
                .ok_or(QuantityCaptureIssue::Capacity)?;
            Ok(())
        };
        for effect in prefix {
            visit_layouts((&effect.kind).into(), &mut add_layout)?;
        }
        for effect in added.clone() {
            visit_layouts(effect?.1, &mut add_layout)?;
        }
        let backing = Layout::array::<FastpqExecutionEffectV1>(count)
            .map_err(|_| QuantityCaptureIssue::Capacity)?;
        let ledger = Layout::array::<AllocationCharge>(nested_count)
            .map_err(|_| QuantityCaptureIssue::Capacity)?;
        let bytes = nested_bytes
            .checked_add(backing.size())
            .and_then(|n| n.checked_add(ledger.size()))
            .ok_or(QuantityCaptureIssue::Capacity)?;
        let mut reservation = reserve(bytes)?;
        if reservation.remaining_bytes() != bytes {
            return Err(QuantityCaptureIssue::Capacity);
        }
        // Locals drop in reverse declaration order during a partial-clone refusal.
        let mut nested = ChargedBuffer::from_reservation(nested_count, &mut reservation)
            .map_err(QuantityCaptureIssue::from_prepaid)?;
        let mut effects = ChargedBuffer::from_reservation(count, &mut reservation)
            .map_err(QuantityCaptureIssue::from_prepaid)?;
        for original in prefix {
            let kind = clone_kind((&original.kind).into(), &mut reservation, &mut nested)?;
            effects.push_reserved(FastpqExecutionEffectV1 {
                ordinal: original.ordinal,
                authority_digest: original.authority_digest,
                authorization_context: original.authorization_context,
                kind,
            });
        }
        for (index, effect) in added.enumerate() {
            if effects.as_slice().len() == count {
                return Err(QuantityCaptureIssue::Capacity);
            }
            let (authorization_context, kind) = effect?;
            let kind = clone_kind(kind, &mut reservation, &mut nested)?;
            effects.push_reserved(FastpqExecutionEffectV1 {
                ordinal: u32::try_from(prefix.len() + index)
                    .map_err(|_| QuantityCaptureIssue::Capacity)?,
                authority_digest,
                authorization_context,
                kind,
            });
        }
        if effects.as_slice().len() != count || reservation.remaining_bytes() != 0 {
            return Err(QuantityCaptureIssue::Capacity);
        }
        // SAFETY: the exact Vec/charge pair is immediately installed in this move-only
        // owner. Its only accessors are immutable. The wire payload is the first field,
        // so the Vec and all nested clones are destroyed before either set of credits.
        // No fallible operation runs between extraction and construction.
        #[allow(unsafe_code)]
        let (effects, charge) = unsafe { effects.into_allocation_parts() };
        Ok(Self {
            wire: FastpqExecutionEffectsV1 { context, effects },
            _effects_charge: charge,
            _nested_charges: nested,
        })
    }
}

/// The pinned num-bigint BigDigits::clone copies a zero or single native
/// digit inline, even when the source was prepared with a heap-backed Vec.
/// Its entire destination is already paid for in the effect or write array.
/// Wider clones must use the fallible exact-allocation path. Use the same
/// predicate in the reservation pass and again before materialization.
pub(super) fn quantity_clone_is_inline(value: &Quantity) -> bool {
    let digit_bits = if cfg!(target_pointer_width = "64") {
        64
    } else {
        32
    };
    value.mantissa().bit_len() <= digit_bits
}

fn visit_layouts(
    kind: QuantityKindInput<'_>,
    mut visit: impl FnMut(Layout) -> Result<(), QuantityCaptureIssue>,
) -> Result<(), QuantityCaptureIssue> {
    fn account(
        balance: QuantityBalanceInput<'_>,
        visit: &mut impl FnMut(Layout) -> Result<(), QuantityCaptureIssue>,
    ) -> Result<(), QuantityCaptureIssue> {
        let mut failure = None;
        balance
            .account
            .for_each_admission_clone_layout(|layout| {
                if failure.is_none() {
                    failure = visit(layout).err();
                }
            })
            .map_err(|_| QuantityCaptureIssue::Capacity)?;
        failure.map_or(Ok(()), Err)
    }
    let quantities = match kind {
        // Definition and incarnation are fixed-width values; retirement retains no
        // controller, quantity, or output-sized temporary allocation.
        QuantityKindInput::Retire(_, _) => return Ok(()),
        QuantityKindInput::Transfer(value) => {
            account(value.source, &mut visit)?;
            account(value.destination, &mut visit)?;
            [
                value.amount,
                value.source_before,
                value.source_after,
                value.destination_before,
                value.destination_after,
            ]
        }
        QuantityKindInput::Mint(value) | QuantityKindInput::Burn(value) => {
            account(value.balance, &mut visit)?;
            [
                value.amount,
                value.balance_before,
                value.balance_after,
                value.supply_before,
                value.supply_after,
            ]
        }
    };
    for quantity in quantities {
        if quantity_clone_is_inline(quantity) {
            continue;
        }
        visit(
            quantity
                .admission_clone_layout()
                .map_err(|_| QuantityCaptureIssue::Capacity)?,
        )?;
    }
    Ok(())
}
fn retain(
    layout: Layout,
    reservation: &mut AllocationReservation,
    ledger: &mut ChargedBuffer<AllocationCharge>,
) -> Result<(), QuantityCaptureIssue> {
    let charge = reservation
        .try_split(layout)
        .map_err(|_| QuantityCaptureIssue::Capacity)?;
    ledger.try_push(charge).map_err(|charge| {
        drop(charge);
        QuantityCaptureIssue::Capacity
    })
}
fn clone_balance(
    value: QuantityBalanceInput<'_>,
    reservation: &mut AllocationReservation,
    ledger: &mut ChargedBuffer<AllocationCharge>,
) -> Result<FastpqExecutionBalanceV1, QuantityCaptureIssue> {
    let mut failure = None;
    value
        .account
        .for_each_admission_clone_layout(|layout| {
            if failure.is_none() {
                failure = retain(layout, reservation, ledger).err();
            }
        })
        .map_err(|_| QuantityCaptureIssue::Capacity)?;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(FastpqExecutionBalanceV1 {
        asset: FastpqExecutionAssetV1 {
            definition: value.definition.clone(), // fixed identity, no nested allocation
            incarnation: value.incarnation,
        },
        account: value
            .account
            .try_clone_for_admission()
            .map_err(|_| QuantityCaptureIssue::Capacity)?,
        scope: value.scope,
    })
}
fn clone_quantity(
    value: &Quantity,
    reservation: &mut AllocationReservation,
    ledger: &mut ChargedBuffer<AllocationCharge>,
) -> Result<Quantity, QuantityCaptureIssue> {
    if quantity_clone_is_inline(value) {
        return Ok(value.clone());
    }
    retain(
        value
            .admission_clone_layout()
            .map_err(|_| QuantityCaptureIssue::Capacity)?,
        reservation,
        ledger,
    )?;
    value
        .try_clone_for_admission()
        .map_err(|_| QuantityCaptureIssue::Capacity)
}
fn clone_kind(
    kind: QuantityKindInput<'_>,
    reservation: &mut AllocationReservation,
    ledger: &mut ChargedBuffer<AllocationCharge>,
) -> Result<FastpqExecutionEffectKindV1, QuantityCaptureIssue> {
    Ok(match kind {
        QuantityKindInput::Retire(definition, incarnation) => {
            FastpqExecutionEffectKindV1::Retire(FastpqExecutionAssetV1 {
                definition: definition.clone(),
                incarnation,
            })
        }
        QuantityKindInput::Transfer(value) => {
            FastpqExecutionEffectKindV1::Transfer(FastpqExecutionTransferV1 {
                source: clone_balance(value.source, reservation, ledger)?,
                destination: clone_balance(value.destination, reservation, ledger)?,
                amount: clone_quantity(value.amount, reservation, ledger)?,
                source_before: clone_quantity(value.source_before, reservation, ledger)?,
                source_after: clone_quantity(value.source_after, reservation, ledger)?,
                destination_before: clone_quantity(value.destination_before, reservation, ledger)?,
                destination_after: clone_quantity(value.destination_after, reservation, ledger)?,
            })
        }
        QuantityKindInput::Mint(value) | QuantityKindInput::Burn(value) => {
            let cloned = FastpqExecutionSupplyChangeV1 {
                balance: clone_balance(value.balance, reservation, ledger)?,
                amount: clone_quantity(value.amount, reservation, ledger)?,
                balance_before: clone_quantity(value.balance_before, reservation, ledger)?,
                balance_after: clone_quantity(value.balance_after, reservation, ledger)?,
                supply_before: clone_quantity(value.supply_before, reservation, ledger)?,
                supply_after: clone_quantity(value.supply_after, reservation, ledger)?,
            };
            if matches!(kind, QuantityKindInput::Mint(_)) {
                FastpqExecutionEffectKindV1::Mint(cloned)
            } else {
                FastpqExecutionEffectKindV1::Burn(cloned)
            }
        }
    })
}

/// One immutable observation of both rollback levels, used only for preparation.
/// Neither the original rows nor the required lengths are trusted after the callback.
pub(super) struct QuantityInsert<'a, V> {
    pub(super) baseline: Option<&'a V>,
    pub(super) current: Option<&'a V>,
    pub(super) pending_capacity: Option<usize>,
    pub(super) parent_capacity: Option<usize>,
}

/// Keyed archive with exact admitted backing; absent maps allocate nothing.
///
/// A large block can reserve a bounded position index before execution and
/// append new rows in execution order. Without it, mutable rows form three
/// sorted runs. Freezing restores one key-ordered run on the original backing.
/// No lookup, publication or merge acquires additional credits.
pub(super) struct QuantityArchiveMap<V> {
    rows: Option<ChargedBuffer<(Hash, V)>>,
    positions: Option<ChargedBuffer<u32>>,
    /// The sorted runs end at `prefix_end`, `middle_end` and `rows.len()`.
    prefix_end: usize,
    middle_end: usize,
    frozen: Option<ChargedShared<FrozenQuantityArchive<V>>>,
}

/// Inserting shifts O(t) rows in a tail of length t. A middle run of length
/// t² costs O(t²) moves every t inserts, and the prefix costs O(n) moves
/// every t² inserts with spare backing. Balance t and n/t² by rounding the
/// cube root up to the next larger power of two. The minimum is 16 rows.
fn tail_limit(len: usize) -> usize {
    const MIN_TAIL: usize = 16;
    (2_usize << (len.max(1).ilog2() / 3)).max(MIN_TAIL)
}

/// The same original immutable map backing after its completed source finalizer.
/// No Clone/extraction/mutation API exists for the payload. Shared handles retain
/// the original control allocation, original map and every nested tape charge.
pub(super) struct FrozenQuantityArchive<V> {
    rows: Option<ChargedBuffer<(Hash, V)>>,
}

impl<V> FrozenQuantityArchive<V> {
    pub(super) fn rows(&self) -> &[(Hash, V)] {
        self.rows.as_ref().map_or(&[][..], ChargedBuffer::as_slice)
    }
}

impl<V> std::fmt::Debug for FrozenQuantityArchive<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrozenQuantityArchive")
            .field("entries", &self.rows().len())
            .finish()
    }
}
impl<V> Default for QuantityArchiveMap<V> {
    fn default() -> Self {
        Self {
            rows: None,
            positions: None,
            prefix_end: 0,
            middle_end: 0,
            frozen: None,
        }
    }
}
impl<V> std::fmt::Debug for QuantityArchiveMap<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuantityArchiveMap")
            .field("entries", &self.len())
            .finish()
    }
}
impl<V> QuantityArchiveMap<V> {
    /// Keep a 16-bit hash tag beside each one-based position. The index has
    /// at most 65,536 slots and is at most half full, so both fields fit in
    /// the original u32. Growth preserves positions and all keys stay in
    /// the original admitted storage. Never allocate during publication.
    pub(super) fn plan_appends(&mut self, count: usize, scratch: &AllocationBudget) {
        if count < 128 || self.is_frozen() || !self.is_empty() || self.positions.is_some() {
            return;
        }
        let slots = (count.min(32_768) * 2).next_power_of_two();
        if let Ok(mut positions) = ChargedBuffer::new(slots, scratch) {
            for _ in 0..slots {
                positions.push_reserved(0);
            }
            self.positions = Some(positions);
        }
    }

    /// A bounded probe is exact even for hostile collisions. Indexing is
    /// abandoned *before* inserting a key that would exceed the same bound.
    /// Zero denotes vacant, and a stored position is one-based. There are
    /// no removals or tombstones while the index is live.
    fn probe(&self, slots: &[u32], hash: &Hash) -> Result<usize, Option<(usize, u32)>> {
        const TAG: u32 = 0xffff_0000;
        let bytes: &[u8] = hash.as_ref();
        let prefix = u32::from_le_bytes(bytes[..4].try_into().expect("hash prefix"));
        let rows = self.rows();
        for offset in 0..48 {
            let slot = (prefix as usize).wrapping_add(offset) & (slots.len() - 1);
            let word = slots[slot];
            if word == 0 {
                return Err(Some((slot, prefix & TAG)));
            }
            // Most lookups probe an absent parent key. Skip the large, cold
            // row on a tag mismatch, but always compare the complete key on a hit.
            if (word ^ prefix) & TAG != 0 {
                continue;
            }
            let pos = (word & !TAG) as usize;
            if rows[pos - 1].0 == *hash {
                return Ok(pos - 1);
            }
        }
        Err(None)
    }

    fn finish_appends(&mut self) {
        if let Some(mut positions) = self.positions.take()
            && let Some(rows) = &mut self.rows
        {
            // Reuse the admitted index for the permutation. Sort small source
            // positions instead of repeatedly moving complete tapes and journals.
            // A cycle closes when its final row is already in place.
            let rows = rows.as_mut_slice();
            let order = &mut positions.as_mut_slice()[..rows.len()];
            for (index, slot) in order.iter_mut().enumerate() {
                *slot = u32::try_from(index).expect("bounded position");
            }
            order.sort_unstable_by_key(|&source| rows[source as usize].0);
            for start in 0..order.len() {
                let mut destination = start;
                loop {
                    let source = order[destination] as usize;
                    order[destination] = u32::try_from(destination).expect("bounded position");
                    if source == start {
                        break;
                    }
                    rows.swap(destination, source);
                    destination = source;
                }
            }
            self.prefix_end = rows.len();
            self.middle_end = self.prefix_end;
        }
    }

    pub(super) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.frozen.as_ref().map_or_else(
            || {
                self.rows
                    .as_ref()
                    .is_none_or(|rows| rows.belongs_to(budget))
            },
            |frozen| {
                frozen.belongs_to(budget)
                    && frozen
                        .rows
                        .as_ref()
                        .is_none_or(|rows| rows.belongs_to(budget))
            },
        )
    }
    fn rows(&self) -> &[(Hash, V)] {
        self.frozen.as_ref().map_or_else(
            || self.rows.as_ref().map_or(&[][..], ChargedBuffer::as_slice),
            |frozen| frozen.rows(),
        )
    }
    pub(super) fn is_frozen(&self) -> bool {
        self.frozen.is_some()
    }
    pub(super) fn retains_frozen(
        &self,
        original: &ChargedShared<FrozenQuantityArchive<V>>,
    ) -> bool {
        self.frozen
            .as_ref()
            .is_some_and(|current| ChargedShared::ptr_eq(current, original))
    }
    /// Move only original backing into a previously admitted shell. Finalization
    /// is one-shot and grants no finality or proof capability.
    pub(super) fn freeze(
        &mut self,
        shell: ReservedChargedShared<FrozenQuantityArchive<V>>,
    ) -> Result<ChargedShared<FrozenQuantityArchive<V>>, QuantityCaptureIssue> {
        if self.is_frozen() {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        self.merge_tail();
        let original = shell.initialize(FrozenQuantityArchive {
            rows: self.rows.take(),
        });
        self.frozen = Some(original.clone());
        Ok(original)
    }
    pub(super) fn len(&self) -> usize {
        self.rows().len()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Find an existing row in any run, or its insertion point in the tail.
    fn position(&self, hash: &Hash) -> Result<usize, usize> {
        let rows = self.rows();
        if let Ok(index) = rows[..self.prefix_end].binary_search_by_key(hash, |(key, _)| *key) {
            return Ok(index);
        }
        if let Ok(index) =
            rows[self.prefix_end..self.middle_end].binary_search_by_key(hash, |(key, _)| *key)
        {
            return Ok(self.prefix_end + index);
        }
        rows[self.middle_end..]
            .binary_search_by_key(hash, |(key, _)| *key)
            .map(|index| self.middle_end + index)
            .map_err(|index| self.middle_end + index)
    }
    pub(super) fn get(&self, hash: &Hash) -> Option<&V> {
        // Rollback-local journals usually contain just the current entry. Avoid
        // consulting any sorted-run boundaries or the append index in this case.
        match self.rows() {
            [] => return None,
            [(key, value)] => return (key == hash).then_some(value),
            _ => {}
        }
        let pos = match &self.positions {
            Some(slots) => self.probe(slots.as_slice(), hash).ok(),
            None => self.position(hash).ok(),
        };
        pos.map(|index| &self.rows()[index].1)
    }
    pub(super) fn iter(&self) -> impl ExactSizeIterator<Item = (&Hash, &V)> {
        self.rows().iter().map(|(key, value)| (key, value))
    }
    /// Capacity already paid for by the original backing or the child's retained successor.
    pub(super) fn capacity_after(&self, successor: Option<&ChargedBuffer<(Hash, V)>>) -> usize {
        successor
            .or(self.rows.as_ref())
            .map_or(0, ChargedBuffer::capacity)
    }

    /// Reserve an empty successor only when the next publication outgrows its physical owner.
    /// The exact layout remains admissible when geometric headroom would exhaust the pool.
    pub(super) fn prepare_growth(
        &self,
        retained: Option<&ChargedBuffer<(Hash, V)>>,
        required: usize,
        budget: &AllocationBudget,
    ) -> Result<Option<ChargedBuffer<(Hash, V)>>, ChargedBufferError> {
        let capacity = self.capacity_after(retained);
        if required <= capacity {
            return Ok(None);
        }
        if let Some(doubled) = capacity.checked_mul(2)
            && doubled > required
            && let Ok(backing) = ChargedBuffer::new(doubled, budget)
        {
            return Ok(Some(backing));
        }
        ChargedBuffer::new(required, budget).map(Some)
    }

    /// Size both levels for this replacement using the same lookups as validation.
    /// A transfer followed by its fee updates the sole pending row. The parent
    /// then grows exactly when this key had no baseline. Other pending entries
    /// still have to be reconciled individually against the parent.
    pub(super) fn prepare_insert<'a>(
        &'a self,
        pending: &'a Self,
        hash: &Hash,
    ) -> QuantityInsert<'a, V> {
        let baseline = self.get(hash);
        let current = pending.get(hash);
        let pending_capacity = pending.len().checked_add(usize::from(current.is_none()));
        let parent_capacity = if pending.len() == usize::from(current.is_some()) {
            self.len().checked_add(usize::from(baseline.is_none()))
        } else {
            self.merged_len(pending)
                .and_then(|n| n.checked_add(usize::from(baseline.is_none() && current.is_none())))
        };
        QuantityInsert {
            baseline,
            current,
            pending_capacity,
            parent_capacity,
        }
    }

    /// Exact count after replacing overlapping keys and admitting every new key.
    pub(super) fn merged_len(&self, pending: &Self) -> Option<usize> {
        self.len().checked_add(
            pending
                .iter()
                .filter(|(hash, _)| self.get(hash).is_none())
                .count(),
        )
    }

    #[cfg(test)]
    pub(super) fn reserve(
        capacity: usize,
        budget: &AllocationBudget,
    ) -> Result<ChargedBuffer<(Hash, V)>, QuantityCaptureIssue> {
        ChargedBuffer::new(capacity, budget).map_err(QuantityCaptureIssue::from_buffer)
    }
    pub(super) fn for_each_mut(&mut self, mut visit: impl FnMut(&mut V)) {
        assert!(
            !self.is_frozen(),
            "completed quantity source has immutable backing"
        );
        if let Some(rows) = &mut self.rows {
            for (_, value) in rows.as_mut_slice() {
                visit(value);
            }
        }
    }
    /// Install pre-admitted successor backing without cloning any retained payload.
    pub(super) fn grow(&mut self, mut successor: ChargedBuffer<(Hash, V)>) {
        assert!(!self.is_frozen(), "completed quantity source cannot grow");
        assert!(successor.as_slice().is_empty() && successor.capacity() >= self.len());
        // Rows move in order, so the run boundaries are unchanged.
        if let Some(previous) = &mut self.rows {
            for row in previous.drain_all() {
                successor.push_reserved(row);
            }
        }
        self.rows = Some(successor);
    }
    /// Finish both levels before moving the backing into its immutable shell.
    fn merge_tail(&mut self) {
        self.finish_appends();
        if let Some(rows) = self.rows.as_mut() {
            merge_runs(rows, self.prefix_end, self.middle_end);
            merge_runs(rows, 0, self.prefix_end);
            self.prefix_end = rows.as_slice().len();
            self.middle_end = self.prefix_end;
        }
    }
    /// Replace/insert inside the capacity already reserved before callback execution.
    pub(super) fn insert_reserved(&mut self, hash: Hash, value: V) {
        assert!(
            !self.is_frozen(),
            "completed quantity source cannot replace a tape"
        );
        if let Some(slots) = &self.positions {
            match self.probe(slots.as_slice(), &hash) {
                Ok(pos) => {
                    self.rows.as_mut().expect("indexed row").as_mut_slice()[pos].1 = value;
                    return;
                }
                Err(Some((slot, tag))) if self.len() < slots.capacity() / 2 => {
                    let rows = self
                        .rows
                        .as_mut()
                        .expect("original reserved archive backing");
                    rows.push_reserved((hash, value));
                    let position = u16::try_from(rows.as_slice().len()).expect("bounded position");
                    self.positions
                        .as_mut()
                        .expect("index in use")
                        .as_mut_slice()[slot] = tag | u32::from(position);
                    return;
                }
                Err(_) => self.finish_appends(),
            }
        }
        // A rollback-local transfer creates the only row and its fee replaces
        // that exact key. Neither case can split a sorted run. An indexed
        // parent must still install its position above, even for its first row.
        if let Some(rows) = &mut self.rows {
            match rows.as_mut_slice() {
                [] => {
                    rows.push_reserved((hash, value));
                    return;
                }
                [(key, current)] if *key == hash => {
                    *current = value;
                    return;
                }
                _ => {}
            }
        }
        let position = self.position(&hash);
        let rows = self
            .rows
            .as_mut()
            .expect("original reserved archive backing");
        match position {
            Ok(index) => rows.as_mut_slice()[index].1 = value,
            Err(index) => {
                rows.insert_reserved(index, (hash, value));
                let len = rows.as_slice().len();
                let limit = tail_limit(len);
                if len - self.middle_end > limit {
                    merge_runs(rows, self.prefix_end, self.middle_end);
                    self.middle_end = len;
                    if len - self.prefix_end >= limit * limit {
                        merge_runs(rows, 0, self.prefix_end);
                        self.prefix_end = len;
                    }
                }
            }
        }
    }

    /// Transfer complete pending replacements after World application with no allocation.
    /// Each pending row replaces its key or joins the parent; child keys are unique.
    pub(super) fn apply_pending(
        &mut self,
        mut pending: Self,
        successor: Option<ChargedBuffer<(Hash, V)>>,
    ) {
        assert!(
            !self.is_frozen() && !pending.is_frozen(),
            "completed quantity source cannot apply another child"
        );
        if let Some(successor) = successor {
            self.grow(successor);
        }
        let Some(incoming) = pending.rows.as_mut() else {
            return;
        };
        for (hash, value) in incoming.drain_all() {
            self.insert_reserved(hash, value);
        }
    }
}
impl<V> std::ops::Index<&Hash> for QuantityArchiveMap<V> {
    type Output = V;
    fn index(&self, hash: &Hash) -> &V {
        self.get(hash).expect("retained quantity entry")
    }
}

/// Merge adjacent sorted runs `[start..split]` and `[split..]` in place.
/// The prefix before `start` is never part of either run or its scratch.
fn merge_runs<V>(rows: &mut ChargedBuffer<(Hash, V)>, start: usize, split: usize) {
    let run = split - start;
    let tail = rows.as_slice().len() - split;
    if run == 0 || tail == 0 {
        return;
    }
    let spare = rows.spare_capacity_mut();
    if spare.len() < tail {
        let suffix = &mut rows.as_mut_slice()[start..];
        // Rotating a short tail is linear when tail² <= run. A complete
        // middle run can be much larger. Bound its work with an allocation-free
        // sort of these distinct keys even under an exact-capacity admission.
        if tail > 32 && tail > run / tail {
            suffix.sort_unstable_by_key(|row| row.0);
        } else {
            merge_by_rotation(suffix, run);
        }
        return;
    }
    let len = run + tail;
    let parked = spare.as_mut_ptr().cast::<(Hash, V)>();
    let base = rows.as_mut_slice()[start..].as_mut_ptr();
    // SAFETY: `base` covers the `len` initialized suffix rows and `parked` the first
    // `tail` spare slots of the same allocation; the two ranges are disjoint and
    // never accessed through overlapping borrows. The tail is bit-copied into
    // the spare slots, leaving its original slots logically vacant.
    // The loop keeps `write == left + right`: unread run rows
    // are `base[..left]`, unread parked rows `parked[..right]`, and every slot
    // in `base[write..len]` holds exactly one moved row. Each step fills slot
    // `write - 1` from a run row strictly below it or from a parked row, so no
    // copy overlaps and no unread row is overwritten. When `right` reaches zero
    // the remaining run rows are already in place, every original tail slot has
    // been refilled, and the parked copies are uninitialized spare memory again
    // (never dropped). The length is unchanged and comparing keys cannot unwind,
    // so no row is duplicated or lost.
    #[allow(unsafe_code)]
    unsafe {
        std::ptr::copy_nonoverlapping(base.add(run), parked, tail);
        let (mut left, mut right, mut write) = (run, tail, len);
        while right != 0 {
            write -= 1;
            if left != 0 && (*base.add(left - 1)).0 > (*parked.add(right - 1)).0 {
                left -= 1;
                std::ptr::copy_nonoverlapping(base.add(left), base.add(write), 1);
            } else {
                right -= 1;
                std::ptr::copy_nonoverlapping(parked.add(right), base.add(write), 1);
            }
        }
        debug_assert_eq!(write, left);
    }
}

/// Merge the sorted `rows[run..]` into the sorted `rows[..run]` without spare capacity.
///
/// Tail keys are placed from largest to smallest. Rotating the run suffix above
/// each key past the remaining tail moves every run row once in total, plus a
/// triangular number of tail moves.
fn merge_by_rotation<V>(rows: &mut [(Hash, V)], run: usize) {
    let mut run_end = run;
    let mut tail_len = rows.len() - run_end;
    while tail_len != 0 && run_end != 0 {
        let largest = rows[run_end + tail_len - 1].0;
        let split = rows[..run_end].partition_point(|(key, _)| *key < largest);
        if split != run_end {
            rows[split..run_end + tail_len].rotate_left(run_end - split);
        }
        run_end = split;
        tail_len -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_appends_preserve_growth_replacements_freeze_and_scratch_refusal() {
        let count = 20_000;
        let pool = AllocationBudget::new(4 << 20);
        for bytes in [0, 1 << 20] {
            let scratch = AllocationBudget::new(bytes);
            let mut map = QuantityArchiveMap::default();
            map.plan_appends(count, &scratch);
            assert_eq!(map.positions.is_some(), bytes != 0);
            let mut expected = std::collections::BTreeMap::new();
            for i in 0..count {
                let hash = Hash::new(i.to_le_bytes());
                let next = map.prepare_growth(None, i + 1, &pool).unwrap();
                if let Some(backing) = next {
                    map.grow(backing);
                }
                assert_eq!(map.get(&hash), None);
                map.insert_reserved(hash, i);
                assert_eq!(map.get(&hash), Some(&i));
                map.insert_reserved(hash, i + 1);
                expected.insert(hash, i + 1);
            }
            assert_eq!(map.positions.is_some(), bytes != 0);
            let original = map.rows().as_ptr();
            let mut shell = pool
                .try_reserve(ChargedShared::<FrozenQuantityArchive<usize>>::allocation_layout())
                .unwrap();
            let frozen = map
                .freeze(ChargedShared::reserve_from(&mut shell).unwrap())
                .unwrap();
            assert_eq!(frozen.rows().as_ptr(), original);
            assert!(frozen.rows().iter().copied().eq(expected.into_iter()));
            assert_eq!(scratch.reserved_bytes(), 0);
        }
    }

    #[test]
    fn tagged_positions_require_the_full_key_even_after_wraparound_and_growth() {
        let budget = AllocationBudget::new(1 << 20);
        let mut map = QuantityArchiveMap::default();
        map.plan_appends(128, &budget);
        let key = |tag: u16, suffix: u8| {
            let mut bytes = [0xff; 32];
            bytes[2..4].copy_from_slice(&tag.to_le_bytes());
            bytes[4] = suffix;
            Hash::prehashed(bytes)
        };
        let keys = [key(0, 1), key(0xffff, 2), key(0, 3), key(0xffff, 4)];
        for (i, &hash) in keys.iter().enumerate() {
            if let Some(next) = map.prepare_growth(None, i + 1, &budget).unwrap() {
                map.grow(next);
            }
            assert!(map.get(&hash).is_none());
            map.insert_reserved(hash, i);
            map.insert_reserved(hash, 10 + i);
        }
        let slots = map.positions.as_ref().unwrap().as_slice();
        assert_eq!(slots[slots.len() - 1], 1);
        assert_eq!(&slots[..3], &[0xffff_0002, 3, 0xffff_0004]);
        assert!(map.get(&key(0xffff, 5)).is_none());
        assert!(map.get(&key(1, 2)).is_none());
        map.merge_tail();
        for (i, hash) in keys.iter().enumerate() {
            assert_eq!(map.get(hash), Some(&(10 + i)));
        }
    }

    #[test]
    fn bounded_collisions_and_extra_rows_convert_back_before_the_next_insert() {
        let budget = AllocationBudget::new(1 << 20);
        for collided in [true, false] {
            let mut map = QuantityArchiveMap::default();
            map.plan_appends(128, &budget);
            map.grow(QuantityArchiveMap::reserve(256, &budget).unwrap());
            let mut keys = Vec::new();
            for i in 0_u32..200 {
                let mut bytes = [0xff; 32];
                if !collided {
                    bytes[..4].copy_from_slice(&i.to_le_bytes());
                }
                bytes[4..8].copy_from_slice(&i.to_le_bytes());
                let hash = Hash::prehashed(bytes);
                keys.push(hash);
                assert_eq!(map.get(&hash), None);
                map.insert_reserved(hash, i);
                assert_eq!(map.positions.is_some(), i < if collided { 48 } else { 128 });
                for (j, h) in keys.iter().enumerate() {
                    assert_eq!(map.get(h).copied().map(|n| n as usize), Some(j));
                }
            }
            assert_sorted_runs(&map);
        }
    }

    #[test]
    fn completed_map_moves_original_backing_into_exact_prepaid_shared_shell() {
        let map_bytes = Layout::array::<(Hash, u64)>(1).unwrap().size();
        let shell_layout = ChargedShared::<FrozenQuantityArchive<u64>>::allocation_layout();
        let budget = AllocationBudget::new(map_bytes + shell_layout.size());
        let foreign = AllocationBudget::new(map_bytes + shell_layout.size());
        let key = Hash::new(b"original completed entry");
        let mut map = QuantityArchiveMap::default();
        map.grow(QuantityArchiveMap::reserve(1, &budget).unwrap());
        map.insert_reserved(key, 7_u64);
        let original = map.rows().as_ptr();
        let mut reservation = budget.try_reserve(shell_layout).unwrap();
        let shell = ChargedShared::reserve_from(&mut reservation).unwrap();
        let owner = map.freeze(shell).unwrap();
        assert_eq!(owner.rows().as_ptr(), original);
        assert_eq!(map.rows().as_ptr(), original);
        assert!(map.retains_frozen(&owner));
        assert!(map.belongs_to(&budget));
        assert!(!map.belongs_to(&foreign));
        assert!(owner.belongs_to(&budget));
        assert!(!owner.belongs_to(&foreign));
        assert_eq!(budget.reserved_bytes(), map_bytes + shell_layout.size());
        drop(map);
        assert_eq!(owner.rows(), &[(key, 7)]);
        assert_eq!(budget.reserved_bytes(), map_bytes + shell_layout.size());
        let final_owner = owner.clone();
        assert!(ChargedShared::ptr_eq(&owner, &final_owner));
        drop(owner);
        assert_eq!(budget.reserved_bytes(), map_bytes + shell_layout.size());
        drop(final_owner);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn completed_map_refuses_second_freeze_and_returns_only_unused_shell_credit() {
        let shell_layout = ChargedShared::<FrozenQuantityArchive<u64>>::allocation_layout();
        let budget = AllocationBudget::new(shell_layout.size() * 2);
        let mut map = QuantityArchiveMap::<u64>::default();
        let mut first = budget.try_reserve(shell_layout).unwrap();
        let owner = map
            .freeze(ChargedShared::reserve_from(&mut first).unwrap())
            .unwrap();
        let mut second = budget.try_reserve(shell_layout).unwrap();
        assert!(matches!(
            map.freeze(ChargedShared::reserve_from(&mut second).unwrap()),
            Err(QuantityCaptureIssue::InvalidFacts)
        ));
        assert!(map.retains_frozen(&owner));
        assert_eq!(budget.reserved_bytes(), shell_layout.size());
        drop(map);
        drop(owner);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn sorted_archive_growth_and_complete_replacement_only_move_original_payloads() {
        let budget = AllocationBudget::new(8192);
        let first = Hash::new(b"first");
        let second = Hash::new(b"second");
        let mut parent = QuantityArchiveMap::default();
        parent.grow(QuantityArchiveMap::reserve(2, &budget).unwrap());
        parent.insert_reserved(second, 20_u64);
        parent.insert_reserved(first, 10_u64);
        let mut pending = QuantityArchiveMap::default();
        pending.grow(QuantityArchiveMap::reserve(1, &budget).unwrap());
        pending.insert_reserved(first, 11_u64);
        let successor = QuantityArchiveMap::reserve(3, &budget).unwrap();
        let peak_before_apply = budget.peak_reserved_bytes();
        parent.apply_pending(pending, Some(successor));
        assert_eq!(parent.len(), 2);
        assert_eq!(parent.get(&first), Some(&11));
        assert_eq!(parent.get(&second), Some(&20));
        assert_eq!(
            budget.peak_reserved_bytes(),
            peak_before_apply,
            "publication never reacquires credits"
        );
        assert_eq!(
            budget.reserved_bytes(),
            Layout::array::<(Hash, u64)>(3).unwrap().size()
        );
        let keys = parent.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        drop(parent);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn preadmitted_growth_reuses_spare_and_falls_back_to_the_exact_original_layout() {
        let row = Layout::new::<(Hash, u64)>().size();
        // Hold two existing slots. Only three successors fit, while doubling requests four.
        let budget = AllocationBudget::new(5 * row);
        let mut map = QuantityArchiveMap::default();
        map.grow(QuantityArchiveMap::reserve(2, &budget).unwrap());
        map.insert_reserved(Hash::new([1]), 1u64);
        map.insert_reserved(Hash::new([2]), 2);
        let replacement = map.prepare_growth(None, 3, &budget).unwrap().unwrap();
        assert_eq!(replacement.capacity(), 3);
        assert!(replacement.belongs_to(&budget));
        assert_eq!(budget.reserved_bytes(), 5 * row);
        assert!(
            map.prepare_growth(Some(&replacement), 3, &budget)
                .unwrap()
                .is_none()
        );
        // Dropping unpublished preparation leaves the original entries and charge in place.
        drop(replacement);
        assert_eq!(map.len(), 2);
        assert_eq!(budget.reserved_bytes(), 2 * row);
        let hold = budget.try_reserve_bytes(1).unwrap();
        let error = map.prepare_growth(None, 3, &budget).err().unwrap();
        let ChargedBufferError::Admission(refusal) = error else {
            panic!("exact layout exceeded original credits")
        };
        assert!(matches!(
            refusal,
            iroha_allocation::AllocationRefusal::Capacity { requested_bytes, .. } if requested_bytes == 3 * row
        ));
        drop(hold);
        map.grow(map.prepare_growth(None, 3, &budget).unwrap().unwrap());
        assert_eq!(map.capacity_after(None), 3);
        assert_eq!(map.get(&Hash::new([2])), Some(&2));
        drop(map);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn prepared_insert_matches_union_for_every_rollback_overlap() {
        use std::collections::BTreeMap;
        let budget = AllocationBudget::new(1 << 20);
        for indexed in [false, true] {
            for mask in 0_u32..64 {
                let mut parent = QuantityArchiveMap::default();
                let mut pending = QuantityArchiveMap::default();
                if indexed {
                    parent.plan_appends(512, &budget);
                    assert!(parent.positions.is_some());
                }
                let mut committed = BTreeMap::new();
                let mut local = BTreeMap::new();
                for (map, reference, shift) in [
                    (&mut parent, &mut committed, 0),
                    (&mut pending, &mut local, 3),
                ] {
                    map.grow(QuantityArchiveMap::reserve(3, &budget).unwrap());
                    for i in 0..3_u8 {
                        if mask & (1 << (shift + i)) != 0 {
                            let hash = Hash::new([i]);
                            map.insert_reserved(hash, shift + i);
                            reference.insert(hash, shift + i);
                        }
                    }
                }
                for i in 0..4_u8 {
                    let hash = Hash::new([i]);
                    let prepared = parent.prepare_insert(&pending, &hash);
                    assert_eq!(prepared.baseline, committed.get(&hash));
                    assert_eq!(prepared.current, local.get(&hash));
                    let mut child = local.clone();
                    child.insert(hash, 9);
                    assert_eq!(prepared.pending_capacity, Some(child.len()));
                    let mut published = committed.clone();
                    published.extend(child);
                    assert_eq!(prepared.parent_capacity, Some(published.len()));
                }
            }
        }
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn singleton_children_reuse_geometric_backing_and_publish_sorted_unique_rows() {
        let budget = AllocationBudget::new(1 << 20);
        let mut map = QuantityArchiveMap::<u64>::default();
        let mut replacements = 0;
        for i in 0..2048u32 {
            let key = Hash::new(i.to_le_bytes());
            let mut child = QuantityArchiveMap::default();
            child.grow(QuantityArchiveMap::reserve(1, &budget).unwrap());
            let child_ptr = child.rows().as_ptr();
            let paid = budget.reserved_bytes();
            child.insert_reserved(key, u64::MAX);
            child.insert_reserved(key, u64::from(i));
            assert_eq!(child.rows(), &[(key, u64::from(i))]);
            assert_eq!(child.rows().as_ptr(), child_ptr);
            assert_eq!(budget.reserved_bytes(), paid);
            let old_ptr = map.rows().as_ptr();
            let required = map.merged_len(&child).unwrap();
            let successor = map.prepare_growth(None, required, &budget).unwrap();
            let reused = successor.is_none();
            if !reused {
                replacements += 1;
            }
            let peak = budget.peak_reserved_bytes();
            map.apply_pending(child, successor);
            assert_eq!(budget.peak_reserved_bytes(), peak);
            assert_eq!(reused, old_ptr == map.rows().as_ptr());
        }
        assert_eq!(replacements, 12);
        assert_eq!(map.len(), 2048);
        assert_sorted_runs(&map);
        let mut overlap = QuantityArchiveMap::default();
        overlap.grow(QuantityArchiveMap::reserve(3, &budget).unwrap());
        for i in [1u32, 2047, 2048] {
            overlap.insert_reserved(Hash::new(i.to_le_bytes()), 99);
        }
        let required = map.merged_len(&overlap).unwrap();
        assert_eq!(required, 2049);
        let successor = map.prepare_growth(None, required, &budget).unwrap();
        map.apply_pending(overlap, successor);
        assert_eq!(map.len(), 2049);
        assert_sorted_runs(&map);
        for i in [1u32, 2047, 2048] {
            assert_eq!(map.get(&Hash::new(i.to_le_bytes())), Some(&99));
        }
        assert_eq!(map.get(&Hash::new(12u32.to_le_bytes())), Some(&12));
    }

    #[test]
    fn rejected_archive_growth_preserves_old_storage_and_original_charges() {
        let bytes = Layout::array::<(Hash, u64)>(1).unwrap().size();
        let budget = AllocationBudget::new(bytes);
        let key = Hash::new(b"retained");
        let mut map: QuantityArchiveMap<u64> = QuantityArchiveMap::default();
        map.grow(QuantityArchiveMap::reserve(1, &budget).unwrap());
        map.insert_reserved(key, 9);
        assert!(QuantityArchiveMap::<u64>::reserve(2, &budget).is_err());
        assert_eq!(budget.reserved_bytes(), bytes);
        assert_eq!(map.get(&key), Some(&9));
        drop(map);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    fn assert_sorted_runs<V>(map: &QuantityArchiveMap<V>) {
        let (prefix, rest) = map.rows().split_at(map.prefix_end);
        let (middle, tail) = rest.split_at(map.middle_end - map.prefix_end);
        let limit = tail_limit(map.len());
        assert!(prefix.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(middle.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(tail.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(middle.len() < limit * limit);
        assert!(tail.len() <= limit);
        // Searching earlier runs first detects any duplicate across runs.
        for (index, (key, _)) in rest.iter().enumerate() {
            assert_eq!(map.position(key), Ok(prefix.len() + index));
        }
    }

    #[test]
    fn tail_limit_follows_the_cube_root_with_a_small_minimum() {
        assert_eq!(tail_limit(0), 16);
        assert_eq!(tail_limit(4095), 16);
        assert_eq!(tail_limit(4096), 32);
        assert_eq!(tail_limit(20_000), 32);
        assert_eq!(tail_limit(32_768), 64);
        assert!(tail_limit(usize::MAX).checked_pow(2).is_some());
    }

    #[test]
    fn merge_tail_interleaves_keys_in_place_and_freezes_one_sorted_run() {
        let row = Layout::new::<(Hash, u64)>().size();
        let shell_layout = ChargedShared::<FrozenQuantityArchive<u64>>::allocation_layout();
        let budget = AllocationBudget::new(8 * row + shell_layout.size());
        let mut keys = (0u8..7).map(|i| Hash::new([i])).collect::<Vec<_>>();
        keys.sort();
        let mut map = QuantityArchiveMap::default();
        map.grow(QuantityArchiveMap::reserve(8, &budget).unwrap());
        for index in [1_usize, 3, 5] {
            map.insert_reserved(keys[index], index as u64);
        }
        map.merge_tail();
        assert_eq!(map.prefix_end, 3);
        for index in [6_usize, 0, 4, 2] {
            map.insert_reserved(keys[index], index as u64);
        }
        assert_eq!(map.prefix_end, 3);
        assert_sorted_runs(&map);
        // Replacing a key in the run or in the tail keeps one row per key.
        map.insert_reserved(keys[3], 30);
        map.insert_reserved(keys[4], 40);
        assert_eq!(map.len(), 7);
        assert_eq!(map.get(&keys[3]), Some(&30));
        assert_eq!(map.get(&keys[4]), Some(&40));
        let backing = map.rows().as_ptr();
        let reserved = budget.reserved_bytes();
        map.merge_tail();
        assert_eq!(map.rows().as_ptr(), backing);
        assert_eq!(budget.reserved_bytes(), reserved);
        assert_eq!(map.prefix_end, 7);
        let expected = keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                let value = match index {
                    3 => 30,
                    4 => 40,
                    _ => index as u64,
                };
                (*key, value)
            })
            .collect::<Vec<_>>();
        assert_eq!(map.rows(), expected.as_slice());
        let late = Hash::new([200]);
        map.insert_reserved(late, 200);
        assert_eq!(map.prefix_end, 7);
        let mut reservation = budget.try_reserve(shell_layout).unwrap();
        let owner = map
            .freeze(ChargedShared::reserve_from(&mut reservation).unwrap())
            .unwrap();
        assert_eq!(owner.rows().len(), 8);
        assert!(owner.rows().windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(map.prefix_end, 8);
        assert_eq!(map.get(&late), Some(&200));
        assert_eq!(map.get(&keys[0]), Some(&0));
    }

    #[test]
    fn spare_and_rotation_merges_produce_the_same_rows_in_the_same_backing() {
        let budget = AllocationBudget::new(1 << 16);
        let mut seed = 0x5bd1_e995_u64;
        let keys = (0..40)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                Hash::new(seed.to_le_bytes())
            })
            .collect::<Vec<_>>();
        let build = |capacity: usize| {
            let mut map = QuantityArchiveMap::default();
            map.grow(QuantityArchiveMap::reserve(capacity, &budget).unwrap());
            for (value, key) in keys[..24].iter().enumerate() {
                map.insert_reserved(*key, value as u64);
            }
            map.merge_tail();
            for (value, key) in keys.iter().enumerate().skip(24) {
                map.insert_reserved(*key, value as u64);
            }
            assert_eq!(map.prefix_end, 24);
            map
        };
        // Exact capacity has no spare slot; ample capacity parks the tail.
        let mut exact = build(40);
        let mut ample = build(64);
        let exact_backing = exact.rows().as_ptr();
        let ample_backing = ample.rows().as_ptr();
        let reserved = budget.reserved_bytes();
        exact.merge_tail();
        ample.merge_tail();
        assert_eq!(budget.reserved_bytes(), reserved);
        assert_eq!(exact.rows().as_ptr(), exact_backing);
        assert_eq!(ample.rows().as_ptr(), ample_backing);
        assert_eq!(exact.rows(), ample.rows());
        assert!(exact.rows().windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (value, key) in keys.iter().enumerate() {
            assert_eq!(ample.get(key), Some(&(value as u64)));
        }
        // Growth moves rows in order and keeps the tail boundary.
        let mut grown = build(40);
        grown.grow(QuantityArchiveMap::reserve(80, &budget).unwrap());
        assert_eq!(grown.prefix_end, 24);
        assert_sorted_runs(&grown);
        grown.merge_tail();
        assert_eq!(grown.rows(), ample.rows());
        // Every row is dropped exactly once after either merge path.
        struct Counted(std::rc::Rc<std::cell::Cell<usize>>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        for capacity in [40, 64] {
            let drops = std::rc::Rc::new(std::cell::Cell::new(0_usize));
            let mut counted = QuantityArchiveMap::default();
            counted.grow(QuantityArchiveMap::reserve(capacity, &budget).unwrap());
            for key in &keys[..24] {
                counted.insert_reserved(*key, Counted(drops.clone()));
            }
            counted.merge_tail();
            for key in &keys[24..] {
                counted.insert_reserved(*key, Counted(drops.clone()));
            }
            counted.merge_tail();
            assert_eq!(drops.get(), 0, "merges move rows without dropping any");
            drop(counted);
            assert_eq!(
                drops.get(),
                40,
                "capacity {capacity}: each row dropped once"
            );
            assert_eq!(std::rc::Rc::strong_count(&drops), 1);
        }
    }

    #[test]
    fn twenty_thousand_entries_freeze_identically_with_exact_and_spare_backing() {
        const COUNT: usize = 20_000;
        let keys = (0..COUNT)
            .map(|i| Hash::new(i.to_le_bytes()))
            .collect::<Vec<_>>();
        let shell = ChargedShared::<FrozenQuantityArchive<usize>>::allocation_layout();
        for capacity in [COUNT, COUNT.next_power_of_two()] {
            let bytes = Layout::array::<(Hash, usize)>(capacity).unwrap().size();
            let budget = AllocationBudget::new(bytes + shell.size());
            let mut map = QuantityArchiveMap::default();
            map.grow(QuantityArchiveMap::reserve(capacity, &budget).unwrap());
            let backing = map.rows().as_ptr();
            let mut expected = Vec::with_capacity(COUNT);
            for (i, key) in keys.iter().copied().enumerate() {
                map.insert_reserved(key, i);
                expected.push((key, i));
            }
            assert_sorted_runs(&map);
            assert!(
                0 < map.prefix_end && map.prefix_end < map.middle_end && map.middle_end < COUNT
            );
            // Replace one existing row in each run even with no remaining slots.
            for index in [0, map.prefix_end, map.middle_end] {
                let (key, i) = map.rows()[index];
                map.insert_reserved(key, COUNT + i);
                expected[i].1 += COUNT;
            }
            assert_eq!(map.len(), COUNT);
            assert_eq!(budget.reserved_bytes(), bytes);
            let mut reservation = budget.try_reserve(shell).unwrap();
            let owner = map
                .freeze(ChargedShared::reserve_from(&mut reservation).unwrap())
                .unwrap();
            expected.sort_unstable_by_key(|row| row.0);
            assert_eq!(owner.rows(), expected);
            assert_eq!(owner.rows().as_ptr(), backing);
            assert_eq!(budget.reserved_bytes(), bytes + shell.size());
            drop((map, owner, reservation));
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    #[test]
    fn three_run_archive_matches_an_ordered_reference_under_mixed_publications() {
        use std::collections::BTreeMap;
        let budget = AllocationBudget::new(1 << 22);
        let shell_layout = ChargedShared::<FrozenQuantityArchive<u64>>::allocation_layout();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut map = QuantityArchiveMap::<u64>::default();
        let mut reference = BTreeMap::new();
        for step in 0..3000_u64 {
            // Mostly singleton children, sometimes wider ones; about a fifth replace a key.
            let width = if next() % 16 == 0 {
                1 + (next() % 40) as usize
            } else {
                1
            };
            let mut child = QuantityArchiveMap::default();
            child.grow(QuantityArchiveMap::reserve(width, &budget).unwrap());
            let mut published = BTreeMap::new();
            for _ in 0..width {
                let key = if !reference.is_empty() && next() % 5 == 0 {
                    let index = (next() % reference.len() as u64) as usize;
                    *reference.keys().nth(index).unwrap()
                } else {
                    Hash::new(next().to_le_bytes())
                };
                let value = step * 1000 + next() % 1000;
                child.insert_reserved(key, value);
                published.insert(key, value);
            }
            let required = map.merged_len(&child).unwrap();
            let successor = map.prepare_growth(None, required, &budget).unwrap();
            let peak = budget.peak_reserved_bytes();
            map.apply_pending(child, successor);
            assert_eq!(
                budget.peak_reserved_bytes(),
                peak,
                "publication allocates nothing"
            );
            reference.extend(published);
            assert_eq!(map.len(), reference.len());
            assert_sorted_runs(&map);
            if step % 97 == 0 {
                for (key, value) in &reference {
                    assert_eq!(map.get(key), Some(value));
                }
            }
        }
        assert_eq!(map.get(&Hash::new(b"absent")), None);
        let mut reservation = budget.try_reserve(shell_layout).unwrap();
        let owner = map
            .freeze(ChargedShared::reserve_from(&mut reservation).unwrap())
            .unwrap();
        let expected = reference.into_iter().collect::<Vec<_>>();
        assert_eq!(owner.rows(), expected.as_slice());
        for (key, value) in &expected {
            assert_eq!(map.get(key), Some(value));
        }
    }
}

#[cfg(test)]
mod inline_tests {
    use super::*;

    #[test]
    fn inline_and_nested_copies_preserve_canonical_values_and_exact_charges() {
        let bits = if cfg!(target_pointer_width = "64") {
            64
        } else {
            32
        };
        for (value, inline) in [
            (Quantity::zero(), true),
            (Quantity::one(), true),
            (Quantity::from((1_u128 << bits) - 1), true),
            (Quantity::from(1_u128 << bits), false),
            (Quantity::from(u128::MAX), false),
        ] {
            // Exercise heap-backed inputs as well as native constructors.
            for original in [&value, &value.try_clone_for_admission().unwrap()] {
                assert_eq!(quantity_clone_is_inline(original), inline);
                let count = usize::from(!inline);
                let demand = count
                    * (size_of::<AllocationCharge>()
                        + original.admission_clone_layout().unwrap().size());
                let budget = AllocationBudget::new(demand);
                {
                    let mut reservation = budget.try_reserve_bytes(demand).unwrap();
                    let mut ledger =
                        ChargedBuffer::from_reservation(count, &mut reservation).unwrap();
                    let copied = clone_quantity(original, &mut reservation, &mut ledger).unwrap();
                    assert_eq!(reservation.remaining_bytes(), 0);
                    assert_eq!(ledger.as_slice().len(), count);
                    assert_eq!(budget.reserved_bytes(), demand);
                    assert_eq!(
                        norito::encode_canonical(&copied).unwrap(),
                        norito::encode_canonical(original).unwrap()
                    );
                }
                assert_eq!(budget.reserved_bytes(), 0);
            }
        }
    }
}
