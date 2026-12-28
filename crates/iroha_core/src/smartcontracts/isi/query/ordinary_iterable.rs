//! Allocation primitives and the fail-closed boundary for ordinary iterables.
//!
//! A generic [`ValidQuery`] iterator is not a source proof: producer-local clones, candidate
//! collections, and synthetic-field predicate evaluators can allocate before pagination observes an
//! item. Unadapted producers stop before `ValidQuery::execute`; each admitted producer instead owns
//! rows through its query-specific bounded adapter.
#![allow(unsafe_code)]

/// Exact uninitialized row storage and its charged byte count.
type ExactRowStorage<T> = (Box<[MaybeUninit<T>]>, u64);
mod asset_escrow_scope;
mod asset_fi_context;
mod asset_fi_receipt;
mod asset_relationship;
mod asset_uid;
use super::{
    OrdinaryQueryExecutionLimits, QueryAttemptError, QueryExecutionStats,
    ordinary_memory::OrdinaryCursorMode, singular_memory::SingularQueryFrame,
};
use crate::{
    smartcontracts::{
        ValidQuery,
        isi::triggers::set::{BorrowedTriggerSourceReadOnly as _, SetReadOnly},
    },
    state::{StateReadOnly, WorldReadOnly},
};
use asset_uid::collect_asset_uid_policies;
use iroha_data_model::{
    account::AccountId,
    query::{
        QueryOutputBatchBox, QueryOutputBatchBoxTuple, dsl::CompoundPredicate,
        error::QueryExecutionFail as Error, parameters::QueryParams,
    },
    trigger::{Trigger, TriggerId},
};
use iroha_model_base::peer::PeerId;
use mv::storage::StorageReadOnly as _;
use norito::{
    core::NoritoSerialize,
    json::{JsonSerialize, Value},
};
use std::{
    alloc::{Layout, alloc},
    any::TypeId,
    io,
    mem::MaybeUninit,
    ptr::NonNull,
};
/// The world-state producer count admitted through a source-specific adapter.
#[cfg(test)]
pub(super) const ADMITTED_WORLD_PRODUCERS: usize = 10;
/// The world-state producer count still awaiting source-specific bounded
/// ownership and exact predicate parity.
#[cfg(test)]
pub(super) const WORLD_PRODUCER_RESIDUALS: usize = 33;
/// The Kura producer count awaiting an authenticated bounded reader/projection.
#[cfg(test)]
pub(super) const KURA_PRODUCER_RESIDUALS: usize = 3;
/// Execute a legacy iterable only for callers which did not attach the
/// server-owned ordinary memory corridor.
///
/// The limit-bearing branch deliberately returns before source execution. A
/// preflight followed by the legacy producer would not couple its infallible
/// clones and eager collections to the admitted allocation envelope.
pub(super) fn execute<T, Q, E>(
    query: Q,
    predicate: CompoundPredicate<T>,
    params: &QueryParams,
    mode: OrdinaryCursorMode,
    limits: Option<OrdinaryQueryExecutionLimits>,
    state: &impl StateReadOnly,
) -> Result<(impl Iterator<Item = T>, QueryExecutionStats), QueryAttemptError>
where
    T: NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de> + Send + Sync + 'static,
    Q: ValidQuery<E, Item = T> + 'static,
    E: Into<QueryAttemptError>,
{
    if let Some(limits) = limits {
        if TypeId::of::<Q>()
            == TypeId::of::<iroha_data_model::query::asset_uid::FindAssetUidPoliciesV1>()
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::asset::uid::AssetUidPolicyViewV1>()
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query = cast_owned_exact::<
                Q,
                iroha_data_model::query::asset_uid::FindAssetUidPoliciesV1,
            >(query)?;
            let (rows, execution_stats) =
                collect_asset_uid_policies(&query, params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<iroha_data_model::asset::uid::AssetUidPolicyViewV1>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>()
            == TypeId::of::<iroha_data_model::query::asset_fi_context::FindAssetFiContextV1>()
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::asset::fi_context::AssetFiContextSnapshotV1>()
            && mode == OrdinaryCursorMode::Ephemeral
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query = cast_owned_exact::<
                Q,
                iroha_data_model::query::asset_fi_context::FindAssetFiContextV1,
            >(query)?;
            let (rows, execution_stats) =
                asset_fi_context::collect(&query, params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<iroha_data_model::asset::fi_context::AssetFiContextSnapshotV1>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>()
            == TypeId::of::<iroha_data_model::query::asset_fi::FindAssetFiTransferReceiptV1>()
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::asset::fi_link::AssetFiTransferReceiptV1>()
            && mode == OrdinaryCursorMode::Ephemeral
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query = cast_owned_exact::<
                Q,
                iroha_data_model::query::asset_fi::FindAssetFiTransferReceiptV1,
            >(query)?;
            let (rows, execution_stats) =
                asset_fi_receipt::collect(&query, params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<iroha_data_model::asset::fi_link::AssetFiTransferReceiptV1>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>() == TypeId::of::<iroha_data_model::query::asset_fi::FindAssetFiLinkV1>()
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::asset::fi_link::AssetFiRelationshipViewV1>()
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query =
                cast_owned_exact::<Q, iroha_data_model::query::asset_fi::FindAssetFiLinkV1>(query)?;
            let (rows, execution_stats) =
                asset_relationship::collect_asset_fi(&query, params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<iroha_data_model::asset::fi_link::AssetFiRelationshipViewV1>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>()
            == TypeId::of::<
                iroha_data_model::query::asset_escrow_scope::FindAssetEscrowsByAssetDefinitionV1,
            >()
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::escrow::scoped::AssetEscrowScopeOriginalV1>()
            && mode == OrdinaryCursorMode::Ephemeral
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query = cast_owned_exact::<
                Q,
                iroha_data_model::query::asset_escrow_scope::FindAssetEscrowsByAssetDefinitionV1,
            >(query)?;
            let (rows, execution_stats) =
                asset_escrow_scope::collect(&query, params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<iroha_data_model::escrow::scoped::AssetEscrowScopeOriginalV1>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>()
            == TypeId::of::<iroha_data_model::query::asset_uid_enrollment::FindAssetUidEnrollmentV1>(
            )
            && TypeId::of::<T>()
                == TypeId::of::<iroha_data_model::asset::uid_enrollment::AssetUidEnrollmentViewV1>()
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let query = cast_owned_exact::<
                Q,
                iroha_data_model::query::asset_uid_enrollment::FindAssetUidEnrollmentV1,
            >(query)?;
            let (rows, execution_stats) = asset_relationship::collect_asset_uid_enrollment(
                &query, params, mode, limits, state,
            )?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<
                        iroha_data_model::asset::uid_enrollment::AssetUidEnrollmentViewV1,
                    >,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>() == TypeId::of::<iroha_data_model::query::peer::prelude::FindPeers>()
            && TypeId::of::<T>() == TypeId::of::<PeerId>()
            && mode == OrdinaryCursorMode::Ephemeral
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let (rows, execution_stats) = collect_peers(params, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<PeerId>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if TypeId::of::<Q>()
            == TypeId::of::<iroha_data_model::query::account::prelude::FindAccountIds>()
            && TypeId::of::<T>() == TypeId::of::<AccountId>()
            && params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            drop(predicate);
            let (rows, execution_stats) = collect_account_ids(params, mode, limits, state)?;
            return Ok((
                OrdinaryIterable::Owned(cast_owned_exact::<
                    ExactOwnedRows<AccountId>,
                    ExactOwnedRows<T>,
                >(rows)?),
                execution_stats,
            ));
        }
        if params.pagination.offset_value() == 0
            && params.sorting.sort_by_metadata_key.is_none()
            && predicate.is_pass()
        {
            if TypeId::of::<Q>()
                == TypeId::of::<iroha_data_model::query::trigger::prelude::FindActiveTriggerIds>()
                && TypeId::of::<T>() == TypeId::of::<TriggerId>()
            {
                drop(predicate);
                let (rows, execution_stats) =
                    collect_active_trigger_ids(params, mode, limits, state)?;
                return Ok((
                    OrdinaryIterable::Owned(cast_owned_exact::<
                        ExactOwnedRows<TriggerId>,
                        ExactOwnedRows<T>,
                    >(rows)?),
                    execution_stats,
                ));
            }
            if TypeId::of::<Q>()
                == TypeId::of::<iroha_data_model::query::trigger::prelude::FindTriggers>()
                && TypeId::of::<T>() == TypeId::of::<Trigger>()
            {
                drop(predicate);
                let (rows, execution_stats) = collect_triggers(params, mode, limits, state)?;
                return Ok((
                    OrdinaryIterable::Owned(cast_owned_exact::<
                        ExactOwnedRows<Trigger>,
                        ExactOwnedRows<T>,
                    >(rows)?),
                    execution_stats,
                ));
            }
        }
        // Admission refuses every other shape before execution; this is the
        // fail-closed backstop. Admitting another of the remaining 33 world
        // producers requires a query-specific borrowed scan which preserves its
        // synthetic-field predicate rules and owns only the requested
        // prefix/top-K through fallible exact storage. The three Kura producers
        // additionally need an authenticated fixed projection in the reader.
        let query = std::any::type_name::<Q>()
            .rsplit("::")
            .next()
            .unwrap_or("iterable query");
        return Err(super::ordinary_memory::signed_query_shape_not_admitted(
            query,
            "has no bounded signed-query source for this predicate, offset, sorting or cursor mode",
        )
        .into());
    }
    Ok((
        OrdinaryIterable::Legacy(
            ValidQuery::execute(query, predicate, state)
                .map_err(Into::<QueryAttemptError>::into)?,
        ),
        QueryExecutionStats::default(),
    ))
}
enum OrdinaryIterable<I, T> {
    Legacy(I),
    Owned(ExactOwnedRows<T>),
}
impl<I, T> Iterator for OrdinaryIterable<I, T>
where
    I: Iterator<Item = T>,
{
    type Item = T;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Legacy(iter) => iter.next(),
            Self::Owned(iter) => iter.next(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Legacy(iter) => iter.size_hint(),
            Self::Owned(iter) => iter.size_hint(),
        }
    }
}
fn cast_owned_exact<From: 'static, To: 'static>(value: From) -> Result<To, Error> {
    if TypeId::of::<From>() != TypeId::of::<To>() {
        return Err(Error::Conversion(
            "ordinary iterable source/item type mismatch".to_owned(),
        ));
    }
    let value = core::mem::ManuallyDrop::new(value);
    // SAFETY: equality of `'static` TypeIds proves the concrete types match;
    // `ManuallyDrop` transfers the one owned value through this read.
    let source: *const From = &raw const *value;
    Ok(unsafe { source.cast::<To>().read() })
}
/// Serialize a predicate candidate through the checked ordinary JSON helper.
pub fn predicate_json_value_for_execution<T: JsonSerialize + ?Sized>(value: &T) -> Option<Value> {
    iroha_data_model::query::json::predicate_json_value_for_execution(value)
}
fn try_exact_uninit_box<T>(len: usize) -> Result<ExactRowStorage<T>, Error> {
    let layout = Layout::array::<MaybeUninit<T>>(len).map_err(|_| Error::CapacityLimit)?;
    let bytes = u64::try_from(layout.size()).map_err(|_| Error::CapacityLimit)?;
    let allocation = if layout.size() == 0 {
        NonNull::<MaybeUninit<T>>::dangling()
    } else {
        // SAFETY: `layout` describes exactly `len` consecutive slots. Null is
        // handled before ownership is constructed; `Box` later deallocates the
        // identical slice layout.
        crate::execution_attempt::query_allocation(|| {
            NonNull::new(unsafe { alloc(layout).cast::<MaybeUninit<T>>() })
        })?
    };
    let slice = core::ptr::slice_from_raw_parts_mut(allocation.as_ptr(), len);
    // SAFETY: `slice` is the exact allocation above (or the aligned dangling
    // representation permitted for a zero-sized allocation) and is unique.
    Ok((unsafe { Box::from_raw(slice) }, bytes))
}
fn exact_slot_bytes<T>(len: usize) -> Result<u64, Error> {
    let layout = Layout::array::<MaybeUninit<T>>(len).map_err(|_| Error::CapacityLimit)?;
    u64::try_from(layout.size()).map_err(|_| Error::CapacityLimit)
}

/// Aggregate graph budget left after reserving exact inline row slots.
///
/// The per-row ceiling is enforced again immediately before every decode, so
/// neither one row nor the retained set as a whole can exceed the admitted
/// envelope: `selected * S`, or a page or cursor envelope that varying rows
/// share.
struct RetainedDecodeBudget {
    per_item_graph_bytes: u64,
    remaining_graph_bytes: u64,
}
impl RetainedDecodeBudget {
    fn new<T>(rows: usize, per_item_bytes: u64) -> Result<(Self, u64), Error> {
        let aggregate_bytes = u64::try_from(rows)
            .map_err(|_| Error::CapacityLimit)?
            .checked_mul(per_item_bytes)
            .ok_or(Error::CapacityLimit)?;
        Self::shared::<T>(rows, aggregate_bytes, per_item_bytes)
    }

    /// Share one admitted aggregate between `rows` exact slots whose graphs vary
    /// in size. Each row still stays within `per_item_bytes`.
    fn shared<T>(
        rows: usize,
        aggregate_bytes: u64,
        per_item_bytes: u64,
    ) -> Result<(Self, u64), Error> {
        let slot_bytes = exact_slot_bytes::<T>(rows)?;
        let remaining_graph_bytes = aggregate_bytes
            .checked_sub(slot_bytes)
            .ok_or(Error::CapacityLimit)?;
        let inline_bytes =
            u64::try_from(core::mem::size_of::<T>()).map_err(|_| Error::CapacityLimit)?;
        let per_item_graph_bytes = per_item_bytes
            .checked_sub(inline_bytes)
            .ok_or(Error::CapacityLimit)?;
        Ok((
            Self {
                per_item_graph_bytes,
                remaining_graph_bytes,
            },
            slot_bytes,
        ))
    }

    fn next_limit(&self) -> Result<usize, Error> {
        usize::try_from(self.per_item_graph_bytes.min(self.remaining_graph_bytes))
            .map_err(|_| Error::CapacityLimit)
    }

    /// Decode one preflighted native row and charge its owned graph exactly once.
    ///
    /// The measured query allowance encloses the admission observer. Passing that
    /// allowance as the schema limit as well would turn a genuine shortfall into
    /// a protocol refusal because Norito checks protocol layers first.
    fn decode_native_row<T>(
        &mut self,
        bytes: &[u8],
        table: &'static str,
    ) -> Result<T, QueryAttemptError>
    where
        T: NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de>,
    {
        let elements = bytes.len().checked_mul(8).ok_or(Error::CapacityLimit)?;
        let query =
            norito::DecodeLimits::new(elements, bytes.len(), elements, self.next_limit()?, 64);
        let (result, usage) = norito::core::with_decode_limits_measured(query, || {
            norito::decode_canonical_for_admission(
                bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
        });
        let value = result.map_err(|error| super::stored_decode_error(error, table))?;
        self.record_decoded(usage.total_allocated_bytes())?;
        Ok(value)
    }

    fn record_decoded(&mut self, allocated_bytes: usize) -> Result<(), Error> {
        let allocated_bytes = u64::try_from(allocated_bytes).map_err(|_| Error::CapacityLimit)?;
        self.remaining_graph_bytes = self
            .remaining_graph_bytes
            .checked_sub(allocated_bytes)
            .ok_or(Error::CapacityLimit)?;
        Ok(())
    }
}
pub(super) struct ExactOwnedRows<T> {
    slots: Box<[MaybeUninit<T>]>,
    len: usize,
    next: usize,
}

/// Build the one-column response tuple without an infallible `vec![..]`
/// allocation at the ordinary-query memory boundary.
pub(super) fn exact_one_column_batch(
    batch: QueryOutputBatchBox,
) -> Result<QueryOutputBatchBoxTuple, Error> {
    build_exact_one_column_batch(|| Ok(batch))
}

/// Reserve the column before the builder takes any rows from a stored cursor.
pub(super) fn build_exact_one_column_batch(
    build: impl FnOnce() -> Result<QueryOutputBatchBox, Error>,
) -> Result<QueryOutputBatchBoxTuple, Error> {
    let slot_bytes = exact_slot_bytes::<QueryOutputBatchBox>(1)?;
    let mut columns = ExactOwnedRows::new(1, slot_bytes)?;
    columns.push(build()?)?;
    QueryOutputBatchBoxTuple::new(columns.finish()?.into_vec()?)
        .map_err(|error| Error::Conversion(error.to_string()))
}
impl<T> ExactOwnedRows<T> {
    pub(super) fn new(len: usize, maximum_bytes: u64) -> Result<Self, Error> {
        let layout = Layout::array::<MaybeUninit<T>>(len).map_err(|_| Error::CapacityLimit)?;
        let bytes = u64::try_from(layout.size()).map_err(|_| Error::CapacityLimit)?;
        if bytes > maximum_bytes {
            return Err(Error::CapacityLimit);
        }
        let (slots, allocated_bytes) = try_exact_uninit_box(len)?;
        debug_assert_eq!(bytes, allocated_bytes);
        Ok(Self {
            slots,
            len: 0,
            next: 0,
        })
    }
    pub(super) fn push(&mut self, value: T) -> Result<(), Error> {
        let Some(slot) = self.slots.get_mut(self.len) else {
            return Err(Error::CapacityLimit);
        };
        slot.write(value);
        self.len += 1;
        Ok(())
    }
    pub(super) fn finish(self) -> Result<Self, Error> {
        if self.len != self.slots.len() {
            return Err(Error::CapacityLimit);
        }
        Ok(self)
    }
    pub(super) fn into_vec(self) -> Result<Vec<T>, Error> {
        if self.next != 0 || self.len != self.slots.len() {
            return Err(Error::CapacityLimit);
        }
        let this = core::mem::ManuallyDrop::new(self);
        let slots = unsafe { core::ptr::read(&raw const this.slots) };
        let len = slots.len();
        let raw = Box::into_raw(slots).cast::<MaybeUninit<T>>();
        let raw = core::ptr::slice_from_raw_parts_mut(raw.cast::<T>(), len);
        // SAFETY: `finish` established that every slot is initialized, and
        // `MaybeUninit<T>` has the same layout as `T`.
        Ok(unsafe { Box::from_raw(raw) }.into_vec())
    }
}
impl<T> Iterator for ExactOwnedRows<T> {
    type Item = T;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next == self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        // SAFETY: `index < len` is initialized and transferred once.
        Some(unsafe { self.slots[index].assume_init_read() })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.len.saturating_sub(self.next);
        (remaining, Some(remaining))
    }
}
impl<T> ExactSizeIterator for ExactOwnedRows<T> {}
impl<T> Drop for ExactOwnedRows<T> {
    fn drop(&mut self) {
        for slot in &mut self.slots[self.next..self.len] {
            // SAFETY: precisely the unconsumed initialized suffix remains.
            unsafe { slot.assume_init_drop() };
        }
    }
}
struct ExactFrameWriter {
    bytes: Box<[MaybeUninit<u8>]>,
    written: usize,
}
impl ExactFrameWriter {
    fn new(len: usize) -> Result<Self, Error> {
        let (bytes, _) = try_exact_uninit_box(len)?;
        Ok(Self { bytes, written: 0 })
    }
    fn finish(self) -> Result<Box<[u8]>, Error> {
        if self.written != self.bytes.len() {
            return Err(Error::CapacityLimit);
        }
        // SAFETY: the exact writer initialized every byte in the box.
        Ok(unsafe { self.bytes.assume_init() })
    }
}
impl io::Write for ExactFrameWriter {
    fn write(&mut self, source: &[u8]) -> io::Result<usize> {
        let remaining = self.bytes.len().saturating_sub(self.written);
        if remaining == 0 && !source.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "canonical frame exceeded its counted length",
            ));
        }
        let take = remaining.min(source.len());
        for (slot, byte) in self.bytes[self.written..self.written + take]
            .iter_mut()
            .zip(&source[..take])
        {
            slot.write(*byte);
        }
        self.written += take;
        Ok(take)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// Encode one canonical frame through an exact fallible allocation. Converting
/// the completed box into a vector is zero-copy and preserves `capacity == len`.
pub(super) fn encode_bounded_frame<T: NoritoSerialize>(
    value: &T,
    maximum: usize,
) -> Result<Vec<u8>, Error> {
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let encoded_len = norito::core::encoded_frame_len_bounded(value, maximum)
        .map_err(|_| Error::CapacityLimit)?;
    if encoded_len > maximum {
        return Err(Error::CapacityLimit);
    }
    let mut writer = ExactFrameWriter::new(encoded_len)?;
    norito::core::write_canonical_to_writer(value, &mut writer)
        .map_err(|_| Error::CapacityLimit)?;
    Ok(writer.finish()?.into_vec())
}
/// Copy an already validated world-state peer into its exact admitted key allocation.
///
/// Peer constructors and decoders establish key validity before world-state insertion. Re-decoding
/// a canonical frame here would charge parser scratch against the retained graph allowance and
/// reject BLS keys that fit that allowance. The compact clone preserves the validated key bytes;
/// its fallible allocation remains charged to both this row and any enclosing Norito budget.
fn clone_peer_for_admission(
    peer: &PeerId,
    maximum_allocated_bytes: usize,
) -> Result<(PeerId, usize), Error> {
    // This operation allocates a compact key but does not decode a wire value.
    let limits = norito::DecodeLimits::new(0, 0, 0, maximum_allocated_bytes, 0);
    let (cloned, usage) = norito::core::with_decode_limits_measured(limits, || {
        peer.public_key().try_clone_for_admission().map(PeerId::new)
    });
    Ok((
        cloned.map_err(|_| Error::CapacityLimit)?,
        usage.total_allocated_bytes(),
    ))
}
fn account_prefix_target(
    fetch: u64,
    limit: Option<u64>,
    mode: OrdinaryCursorMode,
    retained: u64,
) -> Result<u64, Error> {
    let keep = match mode {
        OrdinaryCursorMode::Ephemeral => fetch,
        OrdinaryCursorMode::Stored => fetch.checked_add(retained).ok_or(Error::CapacityLimit)?,
    };
    let probe = keep.checked_add(1).ok_or(Error::CapacityLimit)?;
    Ok(limit.map_or(probe, |limit| limit.min(probe)))
}
fn collect_account_ids(
    params: &QueryParams,
    mode: OrdinaryCursorMode,
    limits: OrdinaryQueryExecutionLimits,
    state: &impl StateReadOnly,
) -> Result<(ExactOwnedRows<AccountId>, QueryExecutionStats), Error> {
    let fetch = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE)
        .get();
    if fetch > limits.max_page_items() {
        return Err(Error::CapacityLimit);
    }
    let maximum_rows = usize::try_from(account_prefix_target(
        fetch,
        params.pagination.limit_value().map(std::num::NonZero::get),
        mode,
        limits.max_cursor_retained_items(),
    )?)
    .map_err(|_| Error::CapacityLimit)?;
    let maximum =
        usize::try_from(limits.max_source_item_bytes()).map_err(|_| Error::CapacityLimit)?;
    let work = limits
        .max_source_item_bytes()
        .checked_mul(3)
        .ok_or(Error::CapacityLimit)?;
    let budget = Some(limits.execution_budget());
    let mut execution_stats = QueryExecutionStats::default();
    let mut selected = 0_usize;
    for (account, _) in state.world().accounts().iter().take(maximum_rows) {
        execution_stats.record_preflighted_item(work, budget)?;
        drop(encode_bounded_frame(account, maximum)?);
        selected = selected.checked_add(1).ok_or(Error::CapacityLimit)?;
    }
    // An account ID is 50 inline bytes with no graph: the slots are the whole
    // retained allocation, and a copy allocates nothing.
    let (_, slot_bytes) =
        RetainedDecodeBudget::new::<AccountId>(selected, limits.max_source_item_bytes())?;
    let mut rows = ExactOwnedRows::new(selected, slot_bytes)?;
    for (account, _) in state.world().accounts().iter().take(selected) {
        execution_stats.record_preflighted_item(work, budget)?;
        drop(encode_bounded_frame(account, maximum)?);
        rows.push(account.clone())?;
    }
    Ok((rows.finish()?, execution_stats))
}
/// Share the same finite prefix/probe contract for ids and complete trigger rows.
fn trigger_source_limits(
    params: &QueryParams,
    mode: OrdinaryCursorMode,
    limits: OrdinaryQueryExecutionLimits,
) -> Result<(usize, usize, u64), Error> {
    let fetch = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE)
        .get();
    if fetch > limits.max_page_items() {
        return Err(Error::CapacityLimit);
    }
    let rows = usize::try_from(account_prefix_target(
        fetch,
        params.pagination.limit_value().map(std::num::NonZero::get),
        mode,
        limits.max_cursor_retained_items(),
    )?)
    .map_err(|_| Error::CapacityLimit)?;
    let bytes =
        usize::try_from(limits.max_source_item_bytes()).map_err(|_| Error::CapacityLimit)?;
    let work = limits
        .max_source_item_bytes()
        .checked_mul(3)
        .ok_or(Error::CapacityLimit)?;
    Ok((rows, bytes, work))
}
/// Source items charged to at most one composite row: an exact FI relationship,
/// FI receipt, FI context, or one UID policy view.
///
/// Each such row composes several native records (eligibility, attestation,
/// owner link, UID binding and policy, controller, holdings and usage), so it
/// exceeds one name-backed source item. With 1 KiB source items, a
/// controller-bearing receipt charges about 2.6 KB and a populated context about
/// 3.8 KB, or 5.6 KB with the largest UID policy that one source row admits. A
/// UID policy view charges 1.3 KB with one member and 3.3 KB with that largest
/// policy.
const COMPOSITE_ROW_SOURCE_ITEMS: u64 = 8;
/// Byte ceiling of one composite row, shared by its inline slot, its retained
/// graph and its key scratch, and bounding its canonical frame.
///
/// Every admitted policy reserves `max_page_items * max_source_item_bytes` for
/// owned page values, and one row never charges more than that page admits.
/// The exact FI lookups return at most one row. The UID roster also shares its
/// page and cursor envelopes between its rows.
fn composite_row_bytes(limits: OrdinaryQueryExecutionLimits) -> Result<u64, Error> {
    COMPOSITE_ROW_SOURCE_ITEMS
        .min(limits.max_page_items())
        .checked_mul(limits.max_source_item_bytes())
        .ok_or(Error::CapacityLimit)
}
/// Decode only after frame and exact row slots are admitted. Nested allocations
/// consume both the per-row and aggregate retained graph allowance.
fn decode_trigger_row<T>(frame: &[u8], graph: &mut RetainedDecodeBudget) -> Result<T, Error>
where
    T: NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de>,
{
    let elements = frame.len().checked_mul(8).ok_or(Error::CapacityLimit)?;
    let limits =
        norito::DecodeLimits::new(elements, frame.len(), elements, graph.next_limit()?, 64);
    let (owned, usage) = norito::core::with_decode_limits_measured(limits, || {
        norito::decode_from_bytes_with_limits::<T>(frame, limits)
    });
    let owned = owned.map_err(|_| Error::CapacityLimit)?;
    graph.record_decoded(usage.total_allocated_bytes())?;
    Ok(owned)
}
fn collect_active_trigger_ids(
    params: &QueryParams,
    mode: OrdinaryCursorMode,
    limits: OrdinaryQueryExecutionLimits,
    state: &impl StateReadOnly,
) -> Result<(ExactOwnedRows<TriggerId>, QueryExecutionStats), Error> {
    let (maximum_rows, maximum, work) = trigger_source_limits(params, mode, limits)?;
    let source = state.world().triggers();
    let mut execution_stats = QueryExecutionStats::default();
    let mut selected = 0usize;
    for id in source.active_trigger_ids_iter().take(maximum_rows) {
        execution_stats.record_preflighted_item(work, Some(limits.execution_budget()))?;
        drop(encode_bounded_frame(id, maximum)?);
        selected = selected.checked_add(1).ok_or(Error::CapacityLimit)?;
    }
    let (mut graph, slot_bytes) =
        RetainedDecodeBudget::new::<TriggerId>(selected, limits.max_source_item_bytes())?;
    let mut rows = ExactOwnedRows::new(selected, slot_bytes)?;
    for id in source.active_trigger_ids_iter().take(selected) {
        execution_stats.record_preflighted_item(work, Some(limits.execution_budget()))?;
        let frame = encode_bounded_frame(id, maximum)?;
        rows.push(decode_trigger_row(&frame, &mut graph)?)?;
    }
    Ok((rows.finish()?, execution_stats))
}
/// Own validated identities and metadata without parser staging allocations.
/// Empty executable vectors and fixed-size typed selectors need no decoder
/// staging. Other projections retain strict canonical decoding; all final
/// owners and decoder work share the original row and aggregate allowance.
fn own_trigger_row(
    source: &crate::smartcontracts::isi::triggers::set::BorrowedTriggerSource<'_>,
    maximum: usize,
    graph: &mut RetainedDecodeBudget,
) -> Result<Trigger, Error> {
    use iroha_data_model::{
        events::EventFilterBox, transaction::Executable, trigger::action::Action,
    };
    let executable = encode_bounded_frame(
        &SingularQueryFrame::<Executable>::new(source.executable()),
        maximum,
    )?;
    let filter = encode_bounded_frame(
        &SingularQueryFrame::<EventFilterBox>::new(source.filter()),
        maximum
            .checked_sub(executable.len())
            .ok_or(Error::CapacityLimit)?,
    )?;
    let bytes = executable
        .len()
        .checked_add(filter.len())
        .ok_or(Error::CapacityLimit)?;
    let elements = bytes.checked_mul(8).ok_or(Error::CapacityLimit)?;
    let limits = norito::DecodeLimits::new(elements, bytes, elements, graph.next_limit()?, 64);
    let (owned, usage) = norito::core::with_decode_limits_measured(limits, || {
        let id = TriggerId::new(
            source
                .id()
                .name()
                .try_clone_for_admission()
                .map_err(|_| Error::CapacityLimit)?,
        );
        let authority = source
            .authority()
            .try_clone_for_admission()
            .map_err(|_| Error::CapacityLimit)?;
        let executable = match source.allocation_free_executable() {
            Some(executable) => executable,
            None => norito::decode_from_bytes_with_limits::<Executable>(&executable, limits)
                .map_err(|_| Error::CapacityLimit)?,
        };
        let filter = match source
            .try_own_filter_without_staging()
            .map_err(|_| Error::CapacityLimit)?
        {
            Some(filter) => filter,
            None => norito::decode_from_bytes_with_limits::<EventFilterBox>(&filter, limits)
                .map_err(|_| Error::CapacityLimit)?,
        };
        // Stored by-call actions already bind their authority. Refuse a missing
        // binding before the public constructor could create an uncharged clone.
        if matches!(&filter, EventFilterBox::ExecuteTrigger(filter) if filter.authority().is_none())
        {
            return Err(Error::CapacityLimit);
        }
        let mut action = Action::new(executable, source.repeats(), authority, filter)
            .map_err(|_| Error::CapacityLimit)?;
        if let Some(retry_policy) = source.retry_policy() {
            action = action
                .with_retry_policy(retry_policy)
                .map_err(|_| Error::CapacityLimit)?;
        }
        action.metadata = source
            .metadata()
            .try_clone_for_admission()
            .map_err(|_| Error::CapacityLimit)?;
        Ok::<_, Error>(Trigger::new(id, action))
    });
    let owned = owned?;
    graph.record_decoded(usage.total_allocated_bytes())?;
    Ok(owned)
}
fn collect_triggers(
    params: &QueryParams,
    mode: OrdinaryCursorMode,
    limits: OrdinaryQueryExecutionLimits,
    state: &impl StateReadOnly,
) -> Result<(ExactOwnedRows<Trigger>, QueryExecutionStats), Error> {
    use std::ops::ControlFlow;
    let (maximum_rows, maximum, work) = trigger_source_limits(params, mode, limits)?;
    let source = state.world().triggers();
    let mut execution_stats = QueryExecutionStats::default();
    let mut selected = 0usize;
    if maximum_rows != 0 {
        source.visit_borrowed_trigger_sources(|source| {
            execution_stats.record_preflighted_item(work, Some(limits.execution_budget()))?;
            if let Some(source) = source {
                drop(encode_bounded_frame(
                    &SingularQueryFrame::<Trigger>::new(source),
                    maximum,
                )?);
                selected = selected.checked_add(1).ok_or(Error::CapacityLimit)?;
            }
            Ok(if selected == maximum_rows {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
    }
    let (mut graph, slot_bytes) =
        RetainedDecodeBudget::new::<Trigger>(selected, limits.max_source_item_bytes())?;
    let mut rows = ExactOwnedRows::new(selected, slot_bytes)?;
    if selected != 0 {
        source.visit_borrowed_trigger_sources(|source| {
            execution_stats.record_preflighted_item(work, Some(limits.execution_budget()))?;
            if let Some(source) = source {
                rows.push(own_trigger_row(source, maximum, &mut graph)?)?;
            }
            Ok(if rows.len == selected {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
    }
    Ok((rows.finish()?, execution_stats))
}
fn collect_peers(
    params: &QueryParams,
    limits: OrdinaryQueryExecutionLimits,
    state: &impl StateReadOnly,
) -> Result<(ExactOwnedRows<PeerId>, QueryExecutionStats), Error> {
    let maximum =
        usize::try_from(limits.max_source_item_bytes()).map_err(|_| Error::CapacityLimit)?;
    let fetch = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE)
        .get();
    let maximum_rows = peer_prefix_target(
        fetch,
        params.pagination.limit_value().map(std::num::NonZero::get),
    )?;
    if maximum_rows
        > limits
            .max_page_items()
            .checked_add(1)
            .ok_or(Error::CapacityLimit)?
    {
        return Err(Error::CapacityLimit);
    }
    let mut selected = 0_u64;
    let mut execution_stats = QueryExecutionStats::default();
    let budget = limits.execution_budget();
    let source_work_per_item = limits
        .max_source_item_bytes()
        .checked_mul(3)
        .ok_or(Error::CapacityLimit)?;
    for peer in state.world().peers() {
        let frame = encode_bounded_frame(peer, maximum)?;
        execution_stats.record_preflighted_item(source_work_per_item, Some(budget))?;
        drop(frame);
        selected = selected.checked_add(1).ok_or(Error::CapacityLimit)?;
        if selected == maximum_rows {
            break;
        }
    }
    let selected = usize::try_from(selected).map_err(|_| Error::CapacityLimit)?;
    let (mut retained_decode, slot_bytes) =
        RetainedDecodeBudget::new::<PeerId>(selected, limits.max_source_item_bytes())?;
    let mut rows = ExactOwnedRows::new(selected, slot_bytes)?;
    if selected == 0 {
        return Ok((rows.finish()?, execution_stats));
    }
    for peer in state.world().peers() {
        let frame = encode_bounded_frame(peer, maximum)?;
        execution_stats.record_preflighted_item(source_work_per_item, Some(budget))?;
        let decode_limit = retained_decode.next_limit()?;
        drop(frame);
        let (owned, allocated) = clone_peer_for_admission(peer, decode_limit)?;
        retained_decode.record_decoded(allocated)?;
        rows.push(owned)?;
        if rows.len == selected {
            break;
        }
    }
    Ok((rows.finish()?, execution_stats))
}
fn peer_prefix_target(fetch: u64, limit: Option<u64>) -> Result<u64, Error> {
    let probe = fetch.checked_add(1).ok_or(Error::CapacityLimit)?;
    Ok(limit.map_or(probe, |limit| limit.min(probe)))
}
/// Fixed-layout fallible max-heap used to retain the smallest `capacity`
/// values without `Vec`/`BinaryHeap` capacity excess.
pub(super) struct ExactTopK<T> {
    slots: Box<[MaybeUninit<T>]>,
    len: usize,
    next: usize,
}
impl<T: Ord> ExactTopK<T> {
    /// Allocate exactly `keep` slots, rejecting layout overflow, the caller's
    /// byte ceiling, or allocator failure before any item is inserted.
    pub(super) fn new(keep: usize, maximum_bytes: u64) -> Result<(Self, u64), Error> {
        let layout = Layout::array::<MaybeUninit<T>>(keep).map_err(|_| Error::CapacityLimit)?;
        let bytes = u64::try_from(layout.size()).map_err(|_| Error::CapacityLimit)?;
        if bytes > maximum_bytes {
            return Err(Error::CapacityLimit);
        }
        let (slots, allocated_bytes) = try_exact_uninit_box(keep)?;
        debug_assert_eq!(bytes, allocated_bytes);
        Ok((
            Self {
                slots,
                len: 0,
                next: 0,
            },
            bytes,
        ))
    }
    fn initialized(&self) -> &[T] {
        // SAFETY: every slot below `len` is initialized and `MaybeUninit<T>`
        // has the same layout as `T`.
        unsafe { core::slice::from_raw_parts(self.slots.as_ptr().cast::<T>(), self.len) }
    }
    fn initialized_mut(&mut self) -> &mut [T] {
        // SAFETY: every slot below `len` is initialized and uniquely borrowed.
        unsafe { core::slice::from_raw_parts_mut(self.slots.as_mut_ptr().cast::<T>(), self.len) }
    }
    fn sift_up(&mut self, mut index: usize) {
        let values = self.initialized_mut();
        while index > 0 {
            let parent = (index - 1) / 2;
            if values[parent] >= values[index] {
                break;
            }
            values.swap(parent, index);
            index = parent;
        }
    }
    fn sift_down(&mut self, mut index: usize) {
        let len = self.len;
        let values = self.initialized_mut();
        loop {
            let left = index.saturating_mul(2).saturating_add(1);
            if left >= len {
                break;
            }
            let right = left + 1;
            let largest = if right < len && values[right] > values[left] {
                right
            } else {
                left
            };
            if values[index] >= values[largest] {
                break;
            }
            values.swap(index, largest);
            index = largest;
        }
    }
    /// Retain the smallest `capacity` values and return the displaced value.
    pub(super) fn retain_smallest(&mut self, value: T) -> Option<T> {
        if self.slots.is_empty() {
            return Some(value);
        }
        if self.len < self.slots.len() {
            self.slots[self.len].write(value);
            self.len += 1;
            self.sift_up(self.len - 1);
            return None;
        }
        if self.initialized()[0] <= value {
            return Some(value);
        }
        let displaced = core::mem::replace(&mut self.initialized_mut()[0], value);
        self.sift_down(0);
        Some(displaced)
    }
    /// Convert the retained heap into ascending iterator order in-place.
    pub(super) fn into_sorted(mut self) -> Self {
        self.initialized_mut().sort_unstable();
        self.next = 0;
        self
    }
}
impl<T> Iterator for ExactTopK<T> {
    type Item = T;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next == self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        // SAFETY: `index < len` is initialized and advancing `next` transfers
        // that slot's ownership exactly once.
        Some(unsafe { self.slots[index].assume_init_read() })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.len.saturating_sub(self.next);
        (remaining, Some(remaining))
    }
}
impl<T> ExactSizeIterator for ExactTopK<T> {}
impl<T> Drop for ExactTopK<T> {
    fn drop(&mut self) {
        for slot in &mut self.slots[self.next..self.len] {
            // SAFETY: precisely the unconsumed initialized suffix remains
            // owned by this container.
            unsafe { slot.assume_init_drop() };
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    #[test]
    fn residual_inventory_is_explicit_and_exhaustive() {
        assert_eq!(ADMITTED_WORLD_PRODUCERS, 10);
        assert_eq!(WORLD_PRODUCER_RESIDUALS, 33);
        assert_eq!(KURA_PRODUCER_RESIDUALS, 3);
        assert_eq!(
            ADMITTED_WORLD_PRODUCERS + WORLD_PRODUCER_RESIDUALS + KURA_PRODUCER_RESIDUALS,
            46
        );
    }
    fn trigger_test_limits(source_bytes: u64) -> OrdinaryQueryExecutionLimits {
        let items = 2;
        let response = 16 * 1024;
        let archive = 1024;
        let decode = norito::DecodeLimits::new(64, 4096, 256, 16 * 1024, 16);
        let execution = OrdinaryQueryExecutionLimits::required_execution_headroom_bytes(
            items,
            source_bytes,
            response,
            4096,
            archive,
            decode,
        )
        .unwrap();
        let cursor = OrdinaryQueryExecutionLimits::required_cursor_retained_bytes(
            items,
            source_bytes,
            source_bytes,
            archive,
        )
        .unwrap();
        OrdinaryQueryExecutionLimits::try_new(
            1,
            super::super::QueryExecutionBudget::from_weighted_limit(256 * 1024, 1, 1),
            items,
            execution,
            source_bytes,
            response,
            items,
            source_bytes,
            cursor,
            4096,
            archive,
            decode,
        )
        .unwrap()
    }
    fn trigger_test_state() -> crate::state::State {
        use crate::smartcontracts::isi::triggers::specialized::{
            SpecializedAction, SpecializedTrigger,
        };
        use iroha_data_model::{events::pipeline::BlockEventFilter, prelude::*};
        use iroha_primitives::const_vec::ConstVec;
        let world = crate::state::World::default();
        {
            let mut block = world.block();
            let mut triggers = block.triggers.transaction();
            let authority = iroha_test_samples::ALICE_ID.clone();
            let instructions = || Executable::Instructions(ConstVec::new_empty());
            let mut data = SpecializedAction::new(
                instructions(),
                Repeats::Indefinitely,
                authority.clone(),
                DataEventFilter::Any,
            )
            .unwrap();
            data.metadata = crate::smartcontracts::isi::triggers::global_data_trigger_scope_metadata_for_testing(&authority);
            assert!(
                triggers
                    .add_data_trigger(SpecializedTrigger::new("zdata".parse().unwrap(), data))
                    .unwrap()
            );
            assert!(
                triggers
                    .add_pipeline_trigger(SpecializedTrigger::new(
                        "apipeline".parse().unwrap(),
                        SpecializedAction::new(
                            instructions(),
                            Repeats::Exactly(1),
                            authority.clone(),
                            PipelineEventFilterBox::from(BlockEventFilter::new()),
                        )
                        .unwrap(),
                    ))
                    .unwrap()
            );
            assert!(
                triggers
                    .add_time_trigger(SpecializedTrigger::new(
                        "mtime".parse().unwrap(),
                        SpecializedAction::new(
                            instructions(),
                            Repeats::Exactly(1),
                            authority.clone(),
                            TimeEventFilter(ExecutionTime::PreCommit),
                        )
                        .unwrap(),
                    ))
                    .unwrap()
            );
            assert!(
                triggers
                    .add_by_call_trigger(SpecializedTrigger::new(
                        "bcall".parse().unwrap(),
                        SpecializedAction::new(
                            instructions(),
                            Repeats::Exactly(0),
                            authority,
                            ExecuteTriggerEventFilter::new(),
                        )
                        .unwrap(),
                    ))
                    .unwrap()
            );
            triggers.apply();
            block.commit();
        }
        crate::state::State::new(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        )
    }
    /// Exercise the row reader directly as well as through the adapter. A constrained
    /// query can run out of memory while deriving a key before reaching the row.
    fn noncanonical_row<T>(value: &T, table: &'static str) -> Vec<u8>
    where
        T: NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de>,
    {
        let bytes =
            norito::encode_canonical_with_layout(value, norito::core::WireLayout::Fixed).unwrap();
        super::super::assert_stored_row_projection(table, || {
            let mut graph = RetainedDecodeBudget {
                per_item_graph_bytes: 16_777_216,
                remaining_graph_bytes: 16_777_216,
            };
            graph
                .decode_native_row::<T>(&bytes, table)
                .err()
                .expect("a Fixed row fails the Compact canonical comparison")
        });
        bytes
    }

    /// The native decoder keeps protocol ties and live server limits distinct.
    #[test]
    fn native_row_decode_rejects_input_limits_and_retains_the_query_budget_owner() {
        use base64::Engine as _;
        use iroha_data_model::prelude::InstructionBox;
        use norito::core::DecodeResourceError;

        let graph = |bytes| RetainedDecodeBudget {
            per_item_graph_bytes: bytes,
            remaining_graph_bytes: bytes,
        };
        let (literal, resource) =
            crate::execution_attempt::forged_instruction::self_limited_instruction_json();
        let frame = base64::engine::general_purpose::STANDARD
            .decode(literal.trim_matches('"'))
            .unwrap();
        let own = norito::canonical_decode_limits(frame.len());
        let mut ample = graph(u64::try_from(own.max_total_allocated_bytes()).unwrap());
        assert_eq!(
            norito::decode_canonical::<InstructionBox>(&frame)
                .unwrap_err()
                .decode_resource_error(),
            Some(resource)
        );
        let withheld = ample.remaining_graph_bytes;
        let refused = ample
            .decode_native_row::<InstructionBox>(&frame, "invalid row")
            .unwrap_err();
        assert!(matches!(
            refused,
            QueryAttemptError::StoredRowDecode {
                table: "invalid row"
            }
        ));
        assert_eq!(ample.remaining_graph_bytes, withheld);

        let value = vec![7_u8; 128];
        let valid = norito::encode_canonical(&value).unwrap();
        assert_eq!(
            ample
                .decode_native_row::<Vec<u8>>(&valid, "invalid row")
                .unwrap(),
            value
        );
        let used = withheld - ample.remaining_graph_bytes;
        assert!(used > 0);
        let mut short = graph(used - 1);
        let refused = short
            .decode_native_row::<Vec<u8>>(&valid, "invalid row")
            .unwrap_err();
        assert!(matches!(&refused, QueryAttemptError::Deferred(reason)
            if matches!(reason.decode_refusal().map(|owner| owner.resource_error()),
                Some(DecodeResourceError::TotalAllocationExceeded { limit, .. })
                    if limit == used - 1)));
        assert!(matches!(
            super::super::query_transport_error(refused),
            crate::query::snapshot::SnapshotQueryError::Execution(Error::CapacityLimit)
        ));
        assert_eq!(short.remaining_graph_bytes, used - 1);
        let mut exact = graph(used);
        assert_eq!(
            exact
                .decode_native_row::<Vec<u8>>(&valid, "invalid row")
                .unwrap(),
            value
        );
        assert_eq!(exact.remaining_graph_bytes, 0);
    }

    #[test]
    fn bounded_escrow_scope_distinguishes_uninitialized_zero_and_refused_sources() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::AssetBalancePolicy,
            escrow::scoped::{AssetEscrowScopeV1, scope_key},
            nexus::AxtAssetIncarnationV1,
            prelude::*,
            query::{
                asset_escrow_scope::FindAssetEscrowsByAssetDefinitionV1,
                parameters::{FetchSize, Pagination},
            },
        };
        use std::num::NonZeroU64;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let definition: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().unwrap();
        let incarnation =
            AxtAssetIncarnationV1::try_from_bytes(*Hash::new("bounded-scope").as_ref()).unwrap();
        let mut world =
            World::with(
                [],
                [Account::new(owner.clone()).build(&owner)],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&owner)],
            );
        world
            .axt_asset_incarnations
            .insert(definition.clone(), incarnation);
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetEscrowsByAssetDefinitionV1 {
            asset_definition_id: definition.clone(),
            expected_incarnation: incarnation,
        };
        let limits = trigger_test_limits(4_096);
        let mut params = QueryParams {
            fetch_size: FetchSize::new(NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "absent scope is never zero"
        );
        let key = scope_key(&definition, &incarnation).unwrap();
        let mut scope = AssetEscrowScopeV1 {
            asset_definition_id: definition.clone(),
            asset_incarnation: incarnation,
            revision: 1,
            record_count: 0,
        };
        let write = |bytes| {
            let mut block = state.world.block();
            block.smart_contract_state.insert(key.clone(), bytes);
            block.commit();
        };
        write(norito::encode_canonical(&scope).unwrap());
        let (mut rows, _) = asset_escrow_scope::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            limits,
            &state.view(),
        )
        .unwrap();
        assert!(rows.next().unwrap().records.is_empty());
        assert!(
            rows.next().is_none(),
            "one complete original has no partial continuation"
        );
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err()
        );
        params.pagination = Pagination::new(None, 1);
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err()
        );
        params.pagination = Pagination::new(None, 0);
        scope.record_count = u64::MAX;
        write(norito::encode_canonical(&scope).unwrap());
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "record slots are bounded before allocation"
        );
        scope.record_count = 1;
        write(norito::encode_canonical(&scope).unwrap());
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "incomplete count cannot return an empty complete original"
        );
        write(noncanonical_row(&scope, "asset_escrow_scope"));
        {
            let view = state.view();
            super::super::assert_stored_row_projection("asset_escrow_scope", || {
                asset_escrow_scope::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &view,
                )
                .err()
                .expect("noncanonical stored row")
            });
        }
        write(vec![0; 4_097]);
        assert!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "oversized scope refuses before decode"
        );
    }

    fn escrow_scope_test_limits(
        source_bytes: u64,
        budget: super::super::QueryExecutionBudget,
    ) -> OrdinaryQueryExecutionLimits {
        let items = 1;
        let response = source_bytes;
        let archive = 1024;
        let decode = norito::DecodeLimits::new(64, 4096, 256, 16 * 1024, 16);
        let execution = OrdinaryQueryExecutionLimits::required_execution_headroom_bytes(
            items,
            source_bytes,
            response,
            4096,
            archive,
            decode,
        )
        .unwrap();
        let cursor = OrdinaryQueryExecutionLimits::required_cursor_retained_bytes(
            items,
            source_bytes,
            source_bytes,
            archive,
        )
        .unwrap();
        OrdinaryQueryExecutionLimits::try_new(
            1,
            budget,
            items,
            execution,
            source_bytes,
            response,
            items,
            source_bytes,
            cursor,
            4096,
            archive,
            decode,
        )
        .expect("scope fixture reserves one complete row with a valid work envelope")
    }

    fn escrow_scope_fixture(
        matching: usize,
        unrelated: usize,
    ) -> (
        crate::state::State,
        iroha_data_model::query::asset_escrow_scope::FindAssetEscrowsByAssetDefinitionV1,
        Vec<iroha_data_model::escrow::AssetEscrowRecord>,
        Vec<u8>,
    ) {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::AssetBalancePolicy,
            escrow::scoped::{AssetEscrowScopeV1, scope_key},
            nexus::AxtAssetIncarnationV1,
            prelude::*,
            query::asset_escrow_scope::FindAssetEscrowsByAssetDefinitionV1,
        };
        let owner = iroha_test_samples::ALICE_ID.clone();
        let buyer = iroha_test_samples::BOB_ID.clone();
        let definition: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().unwrap();
        let incarnation =
            AxtAssetIncarnationV1::try_from_bytes(*Hash::new("one-record-scope").as_ref()).unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new("scope-fixture-genesis"),
        ));
        let id = EscrowId::new(Hash::new("one-record-escrow"));
        let record = AssetEscrowRecord {
            id,
            seller: owner.clone(),
            buyer: Some(buyer.clone()),
            asset_definition: definition.clone(),
            amount: Quantity::from(40_u32),
            custody: crate::smartcontracts::isi::escrow::escrow_custody_account_id(
                &network,
                &id,
                &definition,
            ),
            status: AssetEscrowStatus::Released,
            kind: AssetEscrowKind::Marketplace,
            remaining_amount: Quantity::zero(),
            release_authority: None,
            expires_at_ms: None,
            evidence_hashes: vec![Hash::new("fiat-invoice")],
            conditions: Vec::new(),
            created_at_ms: 1,
            accepted_at_ms: Some(2),
            payment_sent_at_ms: Some(3),
            disputed_at_ms: None,
            closed_at_ms: Some(4),
            resolution: None,
        };
        let scope = AssetEscrowScopeV1 {
            asset_definition_id: definition.clone(),
            asset_incarnation: incarnation,
            revision: 5,
            record_count: u64::try_from(matching).unwrap(),
        };
        let mut world =
            World::with(
                [],
                [
                    Account::new(owner.clone()).build(&owner),
                    Account::new(buyer).build(&owner),
                ],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&owner)],
            );
        world
            .axt_asset_incarnations
            .insert(definition.clone(), incarnation);
        let mut expected = Vec::with_capacity(matching);
        for index in 0..matching {
            let mut item = record.clone();
            item.id = EscrowId::new(Hash::new(format!("matching-escrow-{index}")));
            item.custody = crate::smartcontracts::isi::escrow::escrow_custody_account_id(
                &network,
                &item.id,
                &definition,
            );
            world.asset_escrows.insert(item.id, item.clone());
            expected.push(item);
        }
        expected.sort_by_key(|record| record.id);
        let unrelated_definition = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("unrelated", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        for index in 0..unrelated {
            let mut item = record.clone();
            item.id = EscrowId::new(Hash::new(format!("unrelated-escrow-{index}")));
            item.asset_definition = unrelated_definition.clone();
            item.custody = crate::smartcontracts::isi::escrow::escrow_custody_account_id(
                &network,
                &item.id,
                &unrelated_definition,
            );
            world.asset_escrows.insert(item.id, item);
        }
        let key = scope_key(&definition, &incarnation).unwrap();
        let scope_original = norito::encode_canonical(&scope).unwrap();
        world
            .smart_contract_state
            .insert(key, scope_original.clone());
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetEscrowsByAssetDefinitionV1 {
            asset_definition_id: definition,
            expected_incarnation: incarnation,
        };
        (state, query, expected, scope_original)
    }

    fn one_scope_query_params() -> QueryParams {
        QueryParams {
            fetch_size: iroha_data_model::query::parameters::FetchSize::new(
                std::num::NonZeroU64::new(1),
            ),
            ..QueryParams::default()
        }
    }

    #[test]
    fn bounded_escrow_scope_one_record_requires_its_complete_source_budget() {
        let (state, query, expected, scope_original) = escrow_scope_fixture(1, 0);
        let params = one_scope_query_params();
        let budget = super::super::QueryExecutionBudget::from_weighted_limit(256 * 1024, 1, 1);
        // A complete scope includes retained nested records, not merely its index row:
        // 512 bytes hold the index row but not the scope with its record.
        assert!(scope_original.len() < 512);
        assert!(matches!(
            asset_escrow_scope::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                escrow_scope_test_limits(512, budget),
                &state.view()
            ),
            Err(QueryAttemptError::Rejected(Error::CapacityLimit))
        ));
        let (mut rows, _) = asset_escrow_scope::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            escrow_scope_test_limits(16 * 1_024, budget),
            &state.view(),
        )
        .expect("reserved source space fits one complete escrow record");
        let original = rows.next().unwrap();
        assert_eq!(original.scope_original, scope_original);
        assert_eq!(original.records, expected);
        assert!(
            rows.next().is_none(),
            "complete scope cannot offer a partial continuation"
        );
    }

    #[test]
    fn bounded_escrow_scope_charges_actual_matching_frames_and_fixed_unrelated_scans() {
        // More than four matching records and many unrelated rows must fit the
        // one-row aggregate reservation when their actual retained bytes fit.
        let (state, query, expected, scope_original) = escrow_scope_fixture(6, 64);
        let params = one_scope_query_params();
        let budget = super::super::QueryExecutionBudget::from_weighted_limit(256 * 1024, 1, 1);
        let (mut rows, _) = asset_escrow_scope::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            escrow_scope_test_limits(16 * 1024, budget),
            &state.view(),
        )
        .expect("small records must not pay the aggregate ceiling per scan");
        let original = rows.next().unwrap();
        assert_eq!(original.scope_original, scope_original);
        assert_eq!(original.records, expected);
        assert!(rows.next().is_none());

        // This still admits the standard one-row geometry, but not seventy scans.
        let item_budget = super::super::QueryExecutionBudget::from_weighted_limit(64, 1, 0);
        assert!(
            matches!(
                asset_escrow_scope::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    escrow_scope_test_limits(16 * 1024, item_budget),
                    &state.view()
                ),
                Err(QueryAttemptError::Rejected(Error::GasBudgetExceeded))
            ),
            "cumulative item exhaustion must refuse the complete result"
        );
    }

    #[test]
    fn bounded_escrow_scope_unrelated_scans_exhaust_byte_work_without_partial_output() {
        let (state, query, _, _) = escrow_scope_fixture(0, 8192);
        let budget = super::super::QueryExecutionBudget::from_weighted_limit(256 * 1024, 0, 1);
        assert!(
            matches!(
                asset_escrow_scope::collect(
                    &query,
                    &one_scope_query_params(),
                    OrdinaryCursorMode::Ephemeral,
                    escrow_scope_test_limits(16 * 1024, budget),
                    &state.view()
                ),
                Err(QueryAttemptError::Rejected(Error::GasBudgetExceeded))
            ),
            "unrelated records still consume the cumulative bounded scan work"
        );
    }

    pub(super) fn fi_context_test_limits(source_bytes: u64) -> OrdinaryQueryExecutionLimits {
        page_geometry_test_limits(2, source_bytes)
    }
    /// Torii's ordinary-query geometry: fixed 1 KiB name-ID source rows and
    /// its default 500-item page.
    fn torii_geometry_test_limits() -> OrdinaryQueryExecutionLimits {
        page_geometry_test_limits(
            u64::from(iroha_config::parameters::defaults::torii::APP_API_MAX_FETCH_SIZE),
            super::super::ORDINARY_NAME_ID_SOURCE_BYTES,
        )
    }
    fn page_geometry_test_limits(items: u64, source_bytes: u64) -> OrdinaryQueryExecutionLimits {
        cursor_geometry_test_limits(items, items, source_bytes)
    }
    /// A stored cursor retains `retained` source items, as Torii sizes it.
    fn cursor_geometry_test_limits(
        items: u64,
        retained: u64,
        source_bytes: u64,
    ) -> OrdinaryQueryExecutionLimits {
        let response = 16 * 1024;
        let archive = 1024;
        let decode = norito::DecodeLimits::new(64, 4096, 256, 16 * 1024, 16);
        let execution = OrdinaryQueryExecutionLimits::required_execution_headroom_bytes(
            items,
            source_bytes,
            response,
            4096,
            archive,
            decode,
        )
        .unwrap();
        let cursor_values = retained * source_bytes;
        let cursor = OrdinaryQueryExecutionLimits::required_cursor_retained_bytes(
            retained,
            source_bytes,
            cursor_values,
            archive,
        )
        .unwrap();
        OrdinaryQueryExecutionLimits::try_new(
            1,
            super::super::QueryExecutionBudget::from_weighted_limit(4 * 1024 * 1024, 1, 1),
            items,
            execution,
            source_bytes,
            response,
            retained,
            cursor_values,
            cursor,
            4096,
            archive,
            decode,
        )
        .unwrap()
    }
    #[test]
    fn bounded_current_fi_context_matches_native_snapshot_and_preserves_absent_observations() {
        use crate::{
            smartcontracts::isi::asset_fi_context as native,
            state::{asset_fi, asset_uid},
        };
        use iroha_data_model::Registrable as _;
        use iroha_data_model::{
            asset::fi_context::AssetFiContextTargetV1,
            isi::asset_fi::TransferToLinkedFiV1,
            nexus::AxtAssetIncarnationV1,
            query::{asset_fi_context::FindAssetFiContextV1, parameters::FetchSize},
        };
        let (f, state) = asset_fi::FiLinkReaderFixture::new();
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            1_000,
            0,
        ));
        let mut tx = block.transaction();
        let incarnation = AxtAssetIncarnationV1::try_from_bytes(
            *iroha_crypto::Hash::new("query-live-incarnation").as_ref(),
        )
        .unwrap();
        tx.world
            .axt_asset_incarnations
            .insert(f.definition.clone(), incarnation);
        let query = FindAssetFiContextV1 {
            target: AssetFiContextTargetV1::Transfer {
                instruction: TransferToLinkedFiV1 {
                    asset_definition_id: f.definition.clone(),
                    account_id: f.wallet.clone(),
                    amount: 5_u32.into(),
                    expected_link_revision: 1,
                    expected_policy_revision: 1,
                },
                fi_account_id: f.bank.clone(),
                reference_digest: [9; 32],
                expected_fi_revision: 1,
                expected_attestation_revision: 1,
            },
            expected_incarnation: incarnation,
            expected_uid: [7; 32],
        };
        let params = QueryParams {
            fetch_size: FetchSize::new(std::num::NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        let limits = torii_geometry_test_limits();
        let get = |tx: &crate::state::StateTransaction<'_, '_>, query: &FindAssetFiContextV1| {
            let (mut rows, execution_stats) = asset_fi_context::collect(
                query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                tx,
            )
            .unwrap();
            let value = rows.next().unwrap();
            assert!(rows.next().is_none());
            assert!(execution_stats.processed_items() >= 7);
            value
        };
        let empty = get(&tx, &query);
        assert!(
            empty.binding.is_none()
                && empty.policy.is_none()
                && empty.fi.is_none()
                && empty.attestation.is_none()
                && empty.link.is_none()
                && empty.controller.is_none()
        );
        assert_eq!(
            empty,
            native::current_snapshot(&tx, &query.target, &incarnation, &query.expected_uid)
                .unwrap()
        );
        f.install(&mut tx);
        let observed = get(&tx, &query);
        assert_eq!(observed.fi, Some(f.fi()));
        assert_eq!(observed.attestation, Some(f.attestation()));
        assert_eq!(observed.link, Some(f.link()));
        assert_eq!(
            observed.controller.as_ref().unwrap().subject,
            f.context.contract_subject
        );
        assert_eq!(
            observed,
            native::current_snapshot(&tx, &query.target, &incarnation, &query.expected_uid)
                .unwrap(),
            "selector revisions are descriptive, not substituted for observed revisions"
        );
        let source_bytes = super::super::ORDINARY_NAME_ID_SOURCE_BYTES;
        let policy = |members: u8| iroha_data_model::asset::uid::AssetUidPolicyV1 {
            asset_definition_id: f.definition.clone(),
            uid: [7; 32],
            revision: 1,
            accounts: std::iter::once(f.wallet.clone())
                .chain((1..members).map(|seed| {
                    AccountId::new(
                        iroha_crypto::KeyPair::from_seed(
                            vec![seed; 32],
                            iroha_crypto::Algorithm::Ed25519,
                        )
                        .public_key()
                        .clone(),
                    )
                }))
                .collect(),
            holding_limit: Some(10_u32.into()),
            daily_window: iroha_data_model::asset::uid::AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: Some(5_u32.into()),
            daily_outgoing_limit: Some(7_u32.into()),
        };
        let policy_key = asset_uid::policy_key(&f.definition, &[7; 32]);
        asset_fi::FiLinkReaderFixture::put(
            &mut tx,
            asset_uid::binding_key(&f.definition, &f.wallet),
            &iroha_data_model::asset::uid::AssetUidBindingV1 {
                asset_definition_id: f.definition.clone(),
                account_id: f.wallet.clone(),
                uid: [7; 32],
            },
        );
        // Fourteen members are the most that one 1 KiB source row admits.
        for members in [1, 14] {
            asset_fi::FiLinkReaderFixture::put(&mut tx, policy_key.clone(), &policy(members));
            let member = get(&tx, &query);
            assert!(member.binding.is_some() && member.policy.is_some());
            assert_eq!(
                member,
                native::current_snapshot(&tx, &query.target, &incarnation, &query.expected_uid)
                    .unwrap()
            );
            assert!(
                norito::encode_canonical(&member).unwrap().len() > source_bytes as usize,
                "a populated context exceeds one name-ID source item"
            );
        }
        asset_fi::FiLinkReaderFixture::put(&mut tx, policy_key.clone(), &policy(15));
        assert!(
            matches!(
                asset_fi_context::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &tx
                ),
                Err(QueryAttemptError::Rejected(Error::CapacityLimit))
            ),
            "each selected native row stays within one source item"
        );
        asset_fi::FiLinkReaderFixture::put(&mut tx, policy_key.clone(), &policy(1));
        // The inline slot is charged before any key scratch. A page that
        // cannot hold the slot fails admission. The exact slot leaves zero
        // graph space, so even the first account rendering must defer.
        let inline = u64::try_from(core::mem::size_of_val(&observed)).unwrap();
        let single = |bytes| {
            asset_fi_context::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                page_geometry_test_limits(1, bytes),
                &tx,
            )
        };
        assert!(matches!(
            single(inline - 1),
            Err(QueryAttemptError::Rejected(Error::CapacityLimit))
        ));
        assert!(matches!(
            single(inline),
            Err(QueryAttemptError::Deferred(_))
        ));
        assert!(
            matches!(
                asset_fi_context::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    page_geometry_test_limits(1, source_bytes),
                    &tx
                ),
                Err(QueryAttemptError::Rejected(Error::CapacityLimit))
            ),
            // A one-member snapshot is larger than a one-item row: no retry can fit it.
            "the FI row never exceeds the page that the policy reserves"
        );
        tx.world.smart_contract_state.remove(policy_key);
        tx.world
            .smart_contract_state
            .remove(asset_uid::binding_key(&f.definition, &f.wallet));
        let mut disabled = f.fi();
        disabled.enabled = false;
        disabled.revision += 1;
        asset_fi::FiLinkReaderFixture::put(
            &mut tx,
            asset_fi::fi_key(&f.definition, &f.bank),
            &disabled,
        );
        assert_eq!(
            get(&tx, &query).fi,
            Some(disabled),
            "disabled/stale eligibility remains an observation"
        );
        let mut outdated = query.clone();
        outdated.expected_incarnation = AxtAssetIncarnationV1::try_from_bytes(
            *iroha_crypto::Hash::new("stale-incarnation").as_ref(),
        )
        .unwrap();
        assert!(
            asset_fi_context::collect(
                &outdated,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &tx
            )
            .is_err()
        );
        let binding = iroha_data_model::asset::uid::AssetUidBindingV1 {
            asset_definition_id: f.definition.clone(),
            account_id: f.wallet.clone(),
            uid: [8; 32],
        };
        asset_fi::FiLinkReaderFixture::put(
            &mut tx,
            asset_uid::binding_key(&f.definition, &f.wallet),
            &binding,
        );
        assert!(
            asset_fi_context::collect(&query, &params, OrdinaryCursorMode::Ephemeral, limits, &tx)
                .is_err(),
            "wrong UID cannot become an absent binding"
        );
        tx.world
            .smart_contract_state
            .remove(asset_uid::binding_key(&f.definition, &f.wallet));
        let refused = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(0, 0, 0, 0, 0),
            || {
                asset_fi_context::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &tx,
                )
            },
        );
        assert!(
            matches!(refused, Err(QueryAttemptError::Deferred(_))),
            "local codec refusal remains retryable"
        );
        tx.world.smart_contract_state.insert(
            asset_fi::fi_key(&f.definition, &f.bank),
            noncanonical_row(&f.fi(), "asset_fi_context"),
        );
        super::super::assert_stored_row_projection("asset_fi_context", || {
            asset_fi_context::collect(&query, &params, OrdinaryCursorMode::Ephemeral, limits, &tx)
                .err()
                .expect("noncanonical stored row")
        });
        assert!(
            matches!(
                asset_fi_context::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &tx
                ),
                Err(QueryAttemptError::StoredRowDecode {
                    table: "asset_fi_context"
                })
            ),
            "malformed retained FI is not an absent observation"
        );
        tx.world
            .smart_contract_state
            .insert(asset_fi::fi_key(&f.definition, &f.bank), vec![0; 16_385]);
        assert!(
            asset_fi_context::collect(&query, &params, OrdinaryCursorMode::Ephemeral, limits, &tx)
                .is_err(),
            "oversized retained row is rejected before decode"
        );
        tx.world.asset_definitions.insert(
            f.definition.clone(),
            iroha_data_model::asset::AssetDefinition::numeric(
                f.definition.clone(),
                "DS",
                iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
                None,
            )
            .build(&f.owner),
        );
        assert!(
            matches!(
                asset_fi_context::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &tx
                ),
                Err(QueryAttemptError::Rejected(Error::Conversion(_)))
            ),
            "non-Global definition is refused before malformed private rows are read"
        );
    }

    #[test]
    fn bounded_fi_receipt_lookup_keeps_absence_exact_and_rejects_altered_originals() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World, asset_fi::receipt},
        };
        use iroha_data_model::{
            asset::{
                AssetBalancePolicy,
                fi_link::{
                    AssetFiLinkAttestationV1, AssetFiLinkV1, AssetFiTransferReceiptV1, AssetFiV1,
                },
            },
            isi::{InstructionBox, asset_fi::TransferToLinkedFiV1},
            prelude::*,
            query::{asset_fi::FindAssetFiTransferReceiptV1, parameters::FetchSize},
        };
        use std::num::NonZeroU64;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let wallet = iroha_test_samples::BOB_ID.clone();
        let definition: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().unwrap();
        let world =
            World::with(
                [],
                [
                    Account::new(owner.clone()).build(&owner),
                    Account::new(wallet.clone()).build(&owner),
                ],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&owner)],
            );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetFiTransferReceiptV1 {
            asset_definition_id: definition.clone(),
            account_id: wallet.clone(),
            expected_incarnation: iroha_data_model::nexus::AxtAssetIncarnationV1::try_from_bytes(
                *Hash::new("receipt-incarnation").as_ref(),
            )
            .unwrap(),
            execution_call_hash: Hash::new("receipt-query"),
            transcript_index: 0,
        };
        let params = QueryParams {
            fetch_size: FetchSize::new(NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        let limits = torii_geometry_test_limits();
        let (mut rows, execution_stats) = asset_fi_receipt::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            limits,
            &state.view(),
        )
        .unwrap();
        assert!(rows.next().is_none());
        assert_eq!(
            execution_stats.processed_items(),
            1,
            "missing lookup still pays for its inspection"
        );
        let instruction = TransferToLinkedFiV1 {
            asset_definition_id: definition.clone(),
            account_id: wallet.clone(),
            amount: 5_u32.into(),
            expected_link_revision: 1,
            expected_policy_revision: 1,
        };
        let original = AssetFiTransferReceiptV1 {
            asset_incarnation: query.expected_incarnation,
            network: *state.view().network_id(),
            execution_call_hash: query.execution_call_hash,
            instruction_hash: Hash::new(
                norito::encode_canonical(&InstructionBox::from(instruction.clone())).unwrap(),
            ),
            instruction,
            authority: wallet.clone(),
            controller: None,
            fi: AssetFiV1 {
                asset_definition_id: definition.clone(),
                fi_account_id: owner.clone(),
                revision: 1,
                enabled: true,
            },
            attestation: AssetFiLinkAttestationV1 {
                asset_definition_id: definition.clone(),
                account_id: wallet.clone(),
                fi_account_id: owner.clone(),
                reference_digest: [19; 32],
                revision: 1,
                enabled: true,
            },
            link: AssetFiLinkV1 {
                asset_definition_id: definition.clone(),
                account_id: wallet.clone(),
                fi_account_id: owner.clone(),
                reference_digest: [19; 32],
                fi_revision: 1,
                attestation_revision: 1,
                revision: 1,
                enabled: true,
                controller: None,
                waterfall: false,
                reverse_waterfall: false,
            },
            uid: [7; 32],
            uid_policy_revision: 1,
            uid_policy_hash: Hash::new("retained-policy"),
            execution_height: 2,
            execution_time_ms: 1_000,
            transcript_index: 0,
        };
        let key = receipt::key(&definition, &wallet, &query.execution_call_hash, 0);
        let write = |bytes| {
            let mut block = state.world.block();
            block.smart_contract_state.insert(key.clone(), bytes);
            block.commit();
        };
        write(norito::encode_canonical(&original).unwrap());
        let (mut rows, _) = asset_fi_receipt::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            limits,
            &state.view(),
        )
        .unwrap();
        assert_eq!(rows.next(), Some(original.clone()));
        assert!(rows.next().is_none(), "exact lookup has no continuation");
        let source_bytes = super::super::ORDINARY_NAME_ID_SOURCE_BYTES;
        assert!(
            norito::encode_canonical(&original).unwrap().len() as u64
                <= composite_row_bytes(limits).unwrap(),
            "a receipt frame fits the composite row the policy reserves"
        );
        assert_eq!(
            composite_row_bytes(limits).unwrap(),
            COMPOSITE_ROW_SOURCE_ITEMS * source_bytes
        );
        let one_item_page = page_geometry_test_limits(1, source_bytes);
        assert_eq!(composite_row_bytes(one_item_page).unwrap(), source_bytes);
        assert!(
            matches!(
                asset_fi_receipt::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    one_item_page,
                    &state.view()
                ),
                Err(QueryAttemptError::Deferred(_))
            ),
            "the FI row never exceeds the page that the policy reserves"
        );
        assert!(
            crate::state::asset_fi::link(state.view().world(), &definition, &wallet)
                .unwrap()
                .is_none(),
            "fixture has no current link: history must not depend on it"
        );
        let mut wrong_incarnation = query.clone();
        wrong_incarnation.expected_incarnation =
            iroha_data_model::nexus::AxtAssetIncarnationV1::try_from_bytes(
                *Hash::new("wrong-captured-incarnation").as_ref(),
            )
            .unwrap();
        assert!(
            asset_fi_receipt::collect(
                &wrong_incarnation,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "wrong captured incarnation is not absence"
        );
        {
            let mut world = state.world.block();
            world
                .axt_asset_incarnations
                .insert(definition.clone(), wrong_incarnation.expected_incarnation);
            world.commit();
        }
        assert_eq!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .unwrap()
            .0
            .next(),
            Some(original.clone()),
            "history compares requested to captured incarnation, never the current map"
        );
        let mut other = query.clone();
        other.transcript_index = 1;
        assert!(
            asset_fi_receipt::collect(
                &other,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .unwrap()
            .0
            .next()
            .is_none()
        );
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err()
        );
        let mut offset = params.clone();
        offset.pagination = iroha_data_model::query::parameters::Pagination::new(None, 1);
        assert!(
            asset_fi_receipt::collect(
                &query,
                &offset,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err()
        );
        let mut altered = original.clone();
        altered.transcript_index = 1;
        write(norito::encode_canonical(&altered).unwrap());
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "wrong occurrence is not absence"
        );
        altered = original.clone();
        altered.instruction_hash = Hash::new("changed-instruction");
        write(norito::encode_canonical(&altered).unwrap());
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err()
        );
        altered = original.clone();
        altered.attestation.reference_digest = [20; 32];
        write(norito::encode_canonical(&altered).unwrap());
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err()
        );
        let address = iroha_data_model::smart_contract::ContractAddress::derive(
            state.view().network_id(),
            &owner,
            911,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        )
        .unwrap();
        altered = original.clone();
        altered.authority = address.subject_id();
        altered.link.controller = Some(address.clone());
        altered.link.waterfall = true;
        altered.controller = Some(
            iroha_data_model::asset::fi_link::AssetFiTransferControllerV1 {
                address,
                subject: altered.authority.clone(),
                entrypoint: "settle".into(),
            },
        );
        write(norito::encode_canonical(&altered).unwrap());
        assert_eq!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .unwrap()
            .0
            .next(),
            Some(altered.clone()),
            "actual controller subject is derived within the bounded query"
        );
        altered.authority = owner.clone();
        altered.controller.as_mut().unwrap().subject = owner.clone();
        write(norito::encode_canonical(&altered).unwrap());
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err(),
            "self-consistent forged authority still fails address derivation"
        );
        let mut trailing = norito::encode_canonical(&original).unwrap();
        trailing.push(0);
        write(trailing);
        assert!(
            asset_fi_receipt::collect(
                &query,
                &params,
                OrdinaryCursorMode::Ephemeral,
                limits,
                &state.view()
            )
            .is_err()
        );
        let row = usize::try_from(composite_row_bytes(limits).unwrap()).unwrap();
        write(vec![0; row + 1]);
        assert!(
            matches!(
                asset_fi_receipt::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &state.view()
                ),
                Err(QueryAttemptError::Rejected(Error::CapacityLimit))
            ),
            "oversized source never decodes or becomes absent"
        );
        write(noncanonical_row(&original, "asset_fi_receipt"));
        {
            let view = state.view();
            super::super::assert_stored_row_projection("asset_fi_receipt", || {
                asset_fi_receipt::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &view,
                )
                .err()
                .expect("noncanonical stored row")
            });
        }
        write(vec![0; row]);
        assert!(
            matches!(
                asset_fi_receipt::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &state.view()
                ),
                Err(QueryAttemptError::StoredRowDecode {
                    table: "asset_fi_receipt"
                })
            ),
            "a frame within the FI row envelope decodes and is refused as malformed"
        );
        write(norito::encode_canonical(&original).unwrap());
        let refused = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(0, 0, 0, 0, 0),
            || {
                asset_fi_receipt::collect(
                    &query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    limits,
                    &state.view(),
                )
            },
        );
        assert!(
            matches!(refused, Err(QueryAttemptError::Deferred(_))),
            "local capacity refusal must remain retryable"
        );
    }

    #[test]
    fn bounded_fi_receipt_lookup_rejects_dataspace_scoped_assets_before_read() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::AssetBalancePolicy,
            prelude::*,
            query::{asset_fi::FindAssetFiTransferReceiptV1, parameters::FetchSize},
        };
        let owner = iroha_test_samples::ALICE_ID.clone();
        let definition: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().unwrap();
        let domain = iroha_model_base::domain::DomainId::try_new("receipt", "universal").unwrap();
        let state = State::new_for_testing(
            World::with(
                [Domain::new(domain.clone()).build(&owner)],
                [Account::new(owner.clone()).build(&owner)],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::DataspaceRestricted,
                    Some(domain),
                )
                .build(&owner)],
            ),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetFiTransferReceiptV1 {
            asset_definition_id: definition,
            account_id: owner,
            expected_incarnation: iroha_data_model::nexus::AxtAssetIncarnationV1::try_from_bytes(
                *Hash::new("receipt-incarnation").as_ref(),
            )
            .unwrap(),
            execution_call_hash: Hash::new("private-receipt"),
            transcript_index: 0,
        };
        let params = QueryParams {
            fetch_size: FetchSize::new(std::num::NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        // A valid restricted definition must be refused before its private row is read.
        let key = crate::state::asset_fi::receipt::key(
            &query.asset_definition_id,
            &query.account_id,
            &query.execution_call_hash,
            query.transcript_index,
        );
        {
            let mut world = state.world.block();
            world.smart_contract_state.insert(key, vec![0; 16_385]);
            world.commit();
        }
        let refused = asset_fi_receipt::collect(
            &query,
            &params,
            OrdinaryCursorMode::Ephemeral,
            fi_context_test_limits(16_384),
            &state.view(),
        );
        assert!(refused.is_err());
        assert!(
            matches!(
                refused,
                Err(QueryAttemptError::Rejected(
                    Error::Conversion(message)
                )) if message == "FI receipt lookup requires a Global asset definition"
            ),
            "non-Global definition is refused before the oversized private receipt is read"
        );
    }

    #[test]
    fn bounded_native_relationship_queries_preserve_missing_state_and_refuse_bad_rows() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::{AssetBalancePolicy, fi_link::AssetFiV1},
            prelude::*,
            query::{
                asset_fi::FindAssetFiLinkV1, asset_uid_enrollment::FindAssetUidEnrollmentV1,
                parameters::FetchSize,
            },
        };
        use std::num::NonZeroU64;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let wallet = iroha_test_samples::BOB_ID.clone();
        let definition = AssetDefinitionId::from_uuid_bytes([
            0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0x48, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8,
            0xa8, 0xa8,
        ])
        .unwrap();
        let world =
            World::with(
                [],
                [
                    Account::new(owner.clone()).build(&owner),
                    Account::new(wallet.clone()).build(&owner),
                ],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&owner)],
            );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetFiLinkV1 {
            asset_definition_id: definition.clone(),
            account_id: wallet,
            fi_account_id: owner.clone(),
            reference_digest: [19; 32],
        };
        let enrollment = FindAssetUidEnrollmentV1 {
            asset_definition_id: definition.clone(),
        };
        let limits = trigger_test_limits(4_096);
        let params = QueryParams {
            fetch_size: FetchSize::new(NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        assert!(
            asset_relationship::collect_asset_fi(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err()
        );
        let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 1_000, 0);
        state
            .block(header)
            .commit_empty_block_for_testing()
            .unwrap();
        state.update_latest_block_header_cache_for_tests(header);
        let (mut rows, execution_stats) = asset_relationship::collect_asset_fi(
            &query,
            &params,
            OrdinaryCursorMode::Stored,
            limits,
            &state.view(),
        )
        .unwrap();
        let row = rows.next().unwrap();
        assert!(row.fi.is_none() && row.attestation.is_none() && row.link.is_none());
        assert_eq!((row.ledger_time_ms, row.as_of_height), (1_000, 1));
        assert_eq!(
            execution_stats.processed_items(),
            3,
            "even absent point lookups consume bounded work"
        );
        assert!(rows.next().is_none());
        let (mut rows, _) = asset_relationship::collect_asset_uid_enrollment(
            &enrollment,
            &params,
            OrdinaryCursorMode::Stored,
            limits,
            &state.view(),
        )
        .unwrap();
        let row = rows.next().unwrap();
        assert_eq!(row.asset_definition_id, definition);
        assert!(
            row.enrollment.is_none(),
            "not activated is explicit, never an empty page"
        );
        // Banks can use a threshold account while a customer has a single signing key.
        let members = (1_u8..=4)
            .map(|seed| {
                let pair = iroha_crypto::KeyPair::try_from_seed(
                    vec![seed; 32],
                    iroha_crypto::Algorithm::Ed25519,
                )
                .unwrap();
                MultisigMember::new(pair.public_key().clone(), 1).unwrap()
            })
            .collect();
        let bank = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
        let bank_query = FindAssetFiLinkV1 {
            fi_account_id: bank.clone(),
            ..query.clone()
        };
        let eligibility = AssetFiV1 {
            asset_definition_id: definition.clone(),
            fi_account_id: bank,
            revision: 1,
            enabled: true,
        };
        let bank_key = crate::state::asset_fi::fi_key(&definition, &bank_query.fi_account_id);
        {
            let mut world = state.world.block();
            world
                .smart_contract_state
                .insert(bank_key, norito::encode_canonical(&eligibility).unwrap());
            world.commit();
        }
        for mode in [OrdinaryCursorMode::Ephemeral, OrdinaryCursorMode::Stored] {
            let (mut rows, _) = asset_relationship::collect_asset_fi(
                &bank_query,
                &params,
                mode,
                torii_geometry_test_limits(),
                &state.view(),
            )
            .expect("a multisig bank eligibility record fits the exact FI relationship query");
            let row = rows.next().unwrap();
            assert_eq!(row.fi.as_ref(), Some(&eligibility));
            assert!(row.attestation.is_none() && row.link.is_none());
            assert!(rows.next().is_none());
        }
        {
            let mut world = state.world.block();
            let key = crate::state::asset_fi::fi_key(&definition, &bank_query.fi_account_id);
            world
                .smart_contract_state
                .insert(key, noncanonical_row(&eligibility, "asset_relationship"));
            world.commit();
        }
        {
            let view = state.view();
            super::super::assert_stored_row_projection("asset_relationship", || {
                asset_relationship::collect_asset_fi(
                    &bank_query,
                    &params,
                    OrdinaryCursorMode::Ephemeral,
                    torii_geometry_test_limits(),
                    &view,
                )
                .err()
                .expect("noncanonical stored row")
            });
        }
        let key = crate::state::asset_fi::fi_key(&definition, &owner);
        {
            let mut world = state.world.block();
            world
                .smart_contract_state
                .insert(key.clone(), vec![0; 4_097]);
            world.commit();
        }
        assert!(
            asset_relationship::collect_asset_fi(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err(),
            "oversized source must refuse before decoding"
        );
        {
            let mut world = state.world.block();
            let invalid = AssetFiV1 {
                asset_definition_id: definition,
                fi_account_id: owner,
                revision: 0,
                enabled: true,
            };
            world
                .smart_contract_state
                .insert(key, norito::encode_canonical(&invalid).unwrap());
            world.commit();
        }
        assert!(
            asset_relationship::collect_asset_fi(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err(),
            "canonical bytes with invalid native revision must not be reported as eligibility"
        );
    }
    #[test]
    fn bounded_uid_roster_source_is_exact_and_preserves_stored_cursor() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            smartcontracts::Execute,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::{
                AssetBalancePolicy,
                uid::{AssetUidDailyWindowV1, AssetUidPolicyV1, AssetUidPolicyViewV1},
            },
            isi::asset_uid::SetAssetUidPolicyV1,
            prelude::*,
            query::{asset_uid::FindAssetUidPoliciesV1, parameters::FetchSize},
        };
        use std::{collections::BTreeSet, num::NonZeroU64};
        let owner = iroha_test_samples::ALICE_ID.clone();
        let second = iroha_test_samples::BOB_ID.clone();
        let definition = AssetDefinitionId::from_uuid_bytes([
            0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0x48, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8,
            0xa8, 0xa8,
        ])
        .unwrap();
        let world =
            World::with(
                [],
                [
                    Account::new(owner.clone()).build(&owner),
                    Account::new(second.clone()).build(&owner),
                ],
                [AssetDefinition::numeric(
                    definition.clone(),
                    "DS",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&owner)],
            );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let query = FindAssetUidPoliciesV1 {
            asset_definition_id: definition.clone(),
            uid: None,
            wallet_account_id: None,
        };
        let limits = torii_geometry_test_limits();
        let params = QueryParams {
            fetch_size: FetchSize::new(NonZeroU64::new(1)),
            ..QueryParams::default()
        };
        assert!(
            collect_asset_uid_policies(
                &query,
                &params,
                OrdinaryCursorMode::Stored,
                limits,
                &state.view()
            )
            .is_err(),
            "missing authenticated time must not look like an empty roster"
        );
        {
            let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 1_000, 0);
            let mut block = state.block(header);
            let mut tx = block.transaction();
            for (uid, account) in [(7, owner.clone()), (8, second)] {
                SetAssetUidPolicyV1 {
                    policy: AssetUidPolicyV1 {
                        asset_definition_id: definition.clone(),
                        uid: [uid; 32],
                        revision: 1,
                        accounts: BTreeSet::from([account]),
                        holding_limit: Some(50_u32.into()),
                        daily_window: AssetUidDailyWindowV1::UtcDay,
                        daily_spend_limit: Some(50_u32.into()),
                        daily_outgoing_limit: None,
                    },
                }
                .execute(&owner, &mut tx)
                .unwrap();
            }
            tx.apply();
            block.commit_empty_block_for_testing().unwrap();
            state.update_latest_block_header_cache_for_tests(header);
        }
        let view = state.view();
        let (rows, execution_stats) =
            collect_asset_uid_policies(&query, &params, OrdinaryCursorMode::Stored, limits, &view)
                .unwrap();
        let rows: Vec<AssetUidPolicyViewV1> = rows.collect();
        assert_eq!(
            rows.iter().map(|row| row.policy.uid).collect::<Vec<_>>(),
            [[7; 32], [8; 32]]
        );
        assert!(
            rows.iter()
                .all(|row| row.ledger_time_ms == 1_000 && row.as_of_height == 1)
        );
        assert!(execution_stats.processed_items() >= 4);
        let point = FindAssetUidPoliciesV1 {
            uid: Some([8; 32]),
            ..query.clone()
        };
        assert_eq!(
            collect_asset_uid_policies(&point, &params, OrdinaryCursorMode::Stored, limits, &view)
                .unwrap()
                .0
                .count(),
            1
        );
        let (rows, execution_stats) =
            collect_asset_uid_policies(&query, &params, OrdinaryCursorMode::Stored, limits, &view)
                .unwrap();
        let output = super::super::ordinary_stored::handle(
            rows,
            &params,
            super::super::QueryLimits::new(2)
                .with_count_mode(super::super::QueryCountMode::Bounded)
                .with_ordinary_execution_limits(limits),
            limits,
            view.query_handle(),
            &owner,
            None,
            execution_stats,
        )
        .unwrap();
        assert!(output.has_more);
        assert!(output.continue_cursor.is_some());
        assert_eq!(output.batch.len(), 1);
        let cursor = output.continue_cursor.unwrap();
        assert!(
            view.query_handle()
                .handle_iter_continue(cursor.clone(), &iroha_test_samples::BOB_ID)
                .is_err(),
            "another participant cannot take the owner's UID cursor"
        );
        let next = view
            .query_handle()
            .handle_iter_continue(cursor, &owner)
            .unwrap();
        assert_eq!(next.batch.len(), 1);
        assert!(!next.has_more);
        assert!(next.continue_cursor.is_none());
        let tiny = trigger_test_limits(1_024);
        let mut invalid = query.clone();
        invalid.asset_definition_id = AssetDefinitionId::from_uuid_bytes([
            0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0x48, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8,
            0xb8, 0xb8,
        ])
        .unwrap();
        assert_eq!(
            collect_asset_uid_policies(&invalid, &params, OrdinaryCursorMode::Stored, tiny, &view)
                .unwrap()
                .0
                .count(),
            0
        );
    }
    #[test]
    fn bounded_uid_rows_share_the_page_and_cursor_envelopes() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World, asset_uid::policy_key},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            asset::{
                AssetBalancePolicy,
                uid::{AssetUidDailyWindowV1, AssetUidPolicyV1, AssetUidPolicyViewV1},
            },
            prelude::*,
            query::{asset_uid::FindAssetUidPoliciesV1, parameters::FetchSize},
        };
        use std::num::NonZeroU64;
        let source_bytes = super::super::ORDINARY_NAME_ID_SOURCE_BYTES;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let definition = |byte: u8| {
            let mut bytes = [byte; 16];
            bytes[6] = 0x48;
            AssetDefinitionId::from_uuid_bytes(bytes).unwrap()
        };
        let roster = definition(0xa8);
        let largest_home = definition(0xb8);
        let world = World::with(
            [],
            [Account::new(owner.clone()).build(&owner)],
            [&roster, &largest_home].map(|definition| {
                AssetDefinition::numeric(definition.clone(), "DS", AssetBalancePolicy::Global, None)
                    .build(&owner)
            }),
        );
        let policy = |definition: &AssetDefinitionId, uid: u8, members: u8| AssetUidPolicyV1 {
            asset_definition_id: definition.clone(),
            uid: [uid; 32],
            revision: 1,
            accounts: (0..members)
                .map(|index| {
                    AccountId::new(
                        KeyPair::from_seed(vec![uid * 16 + index; 32], Algorithm::Ed25519)
                            .public_key()
                            .clone(),
                    )
                })
                .collect(),
            holding_limit: Some(100_u32.into()),
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: Some(50_u32.into()),
            daily_outgoing_limit: Some(50_u32.into()),
        };
        let frame = |value: &AssetUidPolicyV1| norito::encode_canonical(value).unwrap();
        // The largest policy that one 1 KiB source row admits.
        let largest = (1..16)
            .take_while(|&members| {
                frame(&policy(&largest_home, 4, members)).len() <= source_bytes as usize
            })
            .last()
            .unwrap();
        let policies = [
            policy(&roster, 1, 1),
            policy(&roster, 2, 2),
            policy(&roster, 3, 4),
        ];
        {
            let mut records = world.smart_contract_state.block();
            for value in policies.iter().chain([&policy(&largest_home, 4, largest)]) {
                records.insert(
                    policy_key(&value.asset_definition_id, &value.uid),
                    frame(value),
                );
            }
            records.commit();
        }
        let (decoded, usage) = norito::core::with_decode_limits_measured(
            norito::DecodeLimits::new(8192, 1024, 8192, 1 << 20, 64),
            || norito::decode_from_bytes::<AssetUidPolicyV1>(&frame(&policies[0])),
        );
        assert_eq!(decoded.unwrap(), policies[0]);
        assert!(
            core::mem::size_of::<AssetUidPolicyViewV1>() + usage.total_allocated_bytes()
                > source_bytes as usize,
            "even a one-member view exceeds one name-ID source item"
        );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 1_000, 0);
        state
            .block(header)
            .commit_empty_block_for_testing()
            .unwrap();
        state.update_latest_block_header_cache_for_tests(header);
        let read = |definition: &AssetDefinitionId,
                    fetch: u64,
                    mode: OrdinaryCursorMode,
                    limits: OrdinaryQueryExecutionLimits| {
            let query = FindAssetUidPoliciesV1 {
                asset_definition_id: definition.clone(),
                uid: None,
                wallet_account_id: None,
            };
            let params = QueryParams {
                fetch_size: FetchSize::new(NonZeroU64::new(fetch)),
                ..QueryParams::default()
            };
            collect_asset_uid_policies(&query, &params, mode, limits, &state.view())
                .map(|(rows, _)| rows.map(|row| row.policy).collect::<Vec<_>>())
        };
        // Torii's geometry reads a populated roster whole, in one ephemeral page.
        let torii = torii_geometry_test_limits();
        for mode in [OrdinaryCursorMode::Ephemeral, OrdinaryCursorMode::Stored] {
            assert_eq!(read(&roster, 32, mode, torii).unwrap(), policies);
            assert_eq!(
                read(&largest_home, 32, mode, torii).unwrap(),
                [policy(&largest_home, 4, largest)]
            );
        }
        // Page rows and an ephemeral probe share the page envelope.
        assert!(matches!(
            read(
                &roster,
                1,
                OrdinaryCursorMode::Ephemeral,
                page_geometry_test_limits(2, source_bytes)
            ),
            Err(Error::CapacityLimit)
        ));
        assert_eq!(
            read(
                &roster,
                1,
                OrdinaryCursorMode::Ephemeral,
                page_geometry_test_limits(4, source_bytes)
            )
            .unwrap(),
            policies[..2]
        );
        // Rows past a stored page share only the cursor envelope.
        assert!(matches!(
            read(
                &roster,
                1,
                OrdinaryCursorMode::Stored,
                cursor_geometry_test_limits(8, 2, source_bytes)
            ),
            Err(Error::CapacityLimit)
        ));
        assert_eq!(
            read(
                &roster,
                1,
                OrdinaryCursorMode::Stored,
                cursor_geometry_test_limits(8, 4, source_bytes)
            )
            .unwrap(),
            policies
        );
        // A client reads its whole bounded roster (at most 256 UIDs) in one ephemeral
        // Start at fetch 257.
        let example_roster = definition(0x98);
        let mut block = state.world.block();
        for index in 0_u16..256 {
            let mut seed = [0xc8; 32];
            seed[..2].copy_from_slice(&index.to_le_bytes());
            let value = AssetUidPolicyV1 {
                asset_definition_id: example_roster.clone(),
                uid: seed,
                accounts: [AccountId::new(
                    KeyPair::from_seed(seed.to_vec(), Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                )]
                .into(),
                ..policy(&example_roster, 1, 1)
            };
            block
                .smart_contract_state
                .insert(policy_key(&example_roster, &value.uid), frame(&value));
        }
        block.commit();
        assert_eq!(
            read(&example_roster, 257, OrdinaryCursorMode::Ephemeral, torii)
                .unwrap()
                .len(),
            256
        );
        // Each stored policy still stays within one source item.
        let oversized = policy(&largest_home, 4, largest + 1);
        let mut block = state.world.block();
        block
            .smart_contract_state
            .insert(policy_key(&largest_home, &oversized.uid), frame(&oversized));
        block.commit();
        assert!(matches!(
            read(&largest_home, 32, OrdinaryCursorMode::Ephemeral, torii),
            Err(Error::CapacityLimit)
        ));
    }

    #[test]
    fn bounded_trigger_rows_preserve_typed_order_and_frozen_cursor_prefix() {
        use iroha_data_model::query::parameters::FetchSize;
        use iroha_primitives::nonzero;
        let state = trigger_test_state();
        let view = state.view();
        // Full trigger actions and active IDs have separate Torii source profiles.
        let limits = trigger_test_limits(super::super::ORDINARY_TRIGGER_SOURCE_BYTES);
        let id_limits = trigger_test_limits(super::super::ORDINARY_NAME_ID_SOURCE_BYTES);
        let params = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
            ..QueryParams::default()
        };
        let expected = view.world().triggers().triggers_iter().collect::<Vec<_>>();
        assert_eq!(
            expected
                .iter()
                .map(|t| t.id().to_string())
                .collect::<Vec<_>>(),
            ["zdata", "apipeline", "mtime", "bcall"]
        );
        let (ephemeral, execution_stats) =
            collect_triggers(&params, OrdinaryCursorMode::Ephemeral, limits, &view).unwrap();
        assert_eq!(
            ephemeral
                .map(|row| norito::encode_canonical(&row).unwrap())
                .collect::<Vec<_>>(),
            expected[..3]
                .iter()
                .map(|row| norito::encode_canonical(row).unwrap())
                .collect::<Vec<_>>()
        );
        assert_eq!(execution_stats.processed_items(), 6);
        assert_eq!(
            execution_stats.processed_bytes(),
            18 * limits.max_source_item_bytes()
        );
        {
            use iroha_data_model::query::{
                ErasedIterQuery, QueryBox, QueryRequest, QueryWithParams,
                dsl::SelectorTuple,
                trigger::prelude::{FindActiveTriggerIds, FindTriggers},
            };
            let queries: [QueryBox<QueryOutputBatchBox>; 2] = [
                Box::new(ErasedIterQuery::<Trigger>::new(
                    CompoundPredicate::PASS,
                    SelectorTuple::default(),
                    norito::codec::Encode::encode(&FindTriggers),
                )),
                Box::new(ErasedIterQuery::<TriggerId>::new(
                    CompoundPredicate::PASS,
                    SelectorTuple::default(),
                    norito::codec::Encode::encode(&FindActiveTriggerIds),
                )),
            ];
            for (query, limits) in queries.into_iter().zip([limits, id_limits]) {
                let request = super::super::ValidQueryRequest {
                    request: QueryRequest::Start(
                        QueryWithParams::new(&query, params.clone()).unwrap(),
                    ),
                    limits: super::super::QueryLimits::new(2)
                        .with_count_mode(super::super::QueryCountMode::Bounded)
                        .with_ordinary_execution_limits(limits),
                };
                request
                    .execute_ephemeral_with_stats(
                        view.query_handle(),
                        &view,
                        &iroha_test_samples::ALICE_ID,
                        None,
                    )
                    .expect("actual server-owned start shape and source adapter");
            }
        }
        let (stored, execution_stats) =
            collect_triggers(&params, OrdinaryCursorMode::Stored, limits, &view).unwrap();
        assert_eq!(execution_stats.processed_items(), 8);
        drop(view);
        {
            let mut block = state.world.block();
            let mut triggers = block.triggers.transaction();
            assert!(triggers.remove(&"zdata".parse().unwrap()));
            triggers.apply();
            block.commit();
        }
        assert_eq!(
            stored
                .map(|row| norito::encode_canonical(&row).unwrap())
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|row| norito::encode_canonical(row).unwrap())
                .collect::<Vec<_>>(),
            "retained rows own the original immutable action bytes"
        );
    }
    #[test]
    fn bounded_active_trigger_ids_exclude_depleted_actions_and_honor_exact_limits() {
        use iroha_data_model::query::parameters::FetchSize;
        use iroha_primitives::nonzero;
        let state = trigger_test_state();
        let view = state.view();
        let limits = trigger_test_limits(super::super::ORDINARY_NAME_ID_SOURCE_BYTES);
        let params = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
            ..QueryParams::default()
        };
        let (ids, execution_stats) =
            collect_active_trigger_ids(&params, OrdinaryCursorMode::Stored, limits, &view).unwrap();
        assert_eq!(
            ids.map(|id| id.to_string()).collect::<Vec<_>>(),
            ["zdata", "apipeline", "mtime"]
        );
        assert_eq!(execution_stats.processed_items(), 6);
        assert_eq!(
            execution_stats.processed_bytes(),
            18 * limits.max_source_item_bytes()
        );
        let frame = encode_bounded_frame(&"zdata".parse::<TriggerId>().unwrap(), 1024).unwrap();
        assert!(RetainedDecodeBudget::new::<TriggerId>(1, 1).is_err());
        assert!(
            encode_bounded_frame(&"zdata".parse::<TriggerId>().unwrap(), frame.len() - 1).is_err()
        );
        let (mut graph, _) =
            RetainedDecodeBudget::new::<TriggerId>(1, core::mem::size_of::<TriggerId>() as u64)
                .unwrap();
        assert!(decode_trigger_row::<TriggerId>(&frame, &mut graph).is_err());
        let too_many = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(3_u64))),
            ..QueryParams::default()
        };
        assert!(trigger_source_limits(&too_many, OrdinaryCursorMode::Ephemeral, limits).is_err());
    }
    #[test]
    fn trigger_field_ownership_preserves_canonical_bytes_and_exact_shared_graph_limits() {
        let state = trigger_test_state();
        let view = state.view();
        let expected = view.world().triggers().triggers_iter().collect::<Vec<_>>();
        let source_bytes = super::super::ORDINARY_TRIGGER_SOURCE_BYTES;
        let maximum = usize::try_from(source_bytes).unwrap();
        let mut ordinal = 0;
        let mut allocating = 0;
        view.world()
            .triggers()
            .visit_borrowed_trigger_sources(|source| {
                let source = source.expect("all four original executable sources exist");
                let canonical = norito::encode_canonical(&expected[ordinal]).unwrap();
                let frame =
                    encode_bounded_frame(&SingularQueryFrame::<Trigger>::new(source), maximum)?;
                assert_eq!(frame, canonical);
                assert!(
                    encode_bounded_frame(
                        &SingularQueryFrame::<Trigger>::new(source),
                        frame.len() - 1
                    )
                    .is_err()
                );
                let (mut graph, inline) = RetainedDecodeBudget::new::<Trigger>(1, source_bytes)?;
                let before = graph.remaining_graph_bytes;
                let owned = own_trigger_row(source, maximum, &mut graph)?;
                // A trigger whose executable, filter and metadata own no heap
                // memory fits in its inline size: fixed-width account IDs
                // allocate nothing. Only an owned graph can be one byte short.
                let allocated = before - graph.remaining_graph_bytes;
                assert_eq!(norito::encode_canonical(&owned).unwrap(), canonical);
                let exact = inline.checked_add(allocated).unwrap();
                let (mut exact_graph, _) = RetainedDecodeBudget::new::<Trigger>(1, exact)?;
                let exact_owned = own_trigger_row(source, maximum, &mut exact_graph)?;
                assert_eq!(exact_graph.remaining_graph_bytes, 0);
                assert_eq!(norito::encode_canonical(&exact_owned).unwrap(), canonical);
                if allocated == 0 {
                    ordinal += 1;
                    return Ok(std::ops::ControlFlow::Continue(()));
                }
                allocating += 1;
                let (mut short_graph, _) = RetainedDecodeBudget::new::<Trigger>(1, exact - 1)?;
                assert!(matches!(
                    own_trigger_row(source, maximum, &mut short_graph),
                    Err(Error::CapacityLimit)
                ));
                let (mut outer_graph, _) = RetainedDecodeBudget::new::<Trigger>(1, source_bytes)?;
                let outer = norito::DecodeLimits::new(
                    usize::MAX,
                    usize::MAX,
                    usize::MAX,
                    usize::try_from(allocated.saturating_sub(1)).unwrap(),
                    usize::MAX,
                );
                let (result, _) = norito::core::with_decode_limits_measured(outer, || {
                    own_trigger_row(source, maximum, &mut outer_graph)
                });
                if allocated == 0 {
                    assert_eq!(norito::encode_canonical(&result?).unwrap(), canonical);
                } else {
                    assert!(matches!(result, Err(Error::CapacityLimit)));
                }
                ordinal += 1;
                Ok(std::ops::ControlFlow::Continue(()))
            })
            .unwrap();
        assert_eq!(ordinal, 4);
        assert!(
            allocating > 0,
            "the data trigger owns a graph beyond its inline size"
        );
    }
    #[test]
    fn account_prefix_target_bounds_each_cursor_mode_and_explicit_limit() {
        assert_eq!(
            account_prefix_target(2, None, OrdinaryCursorMode::Ephemeral, 8).unwrap(),
            3
        );
        assert_eq!(
            account_prefix_target(2, None, OrdinaryCursorMode::Stored, 8).unwrap(),
            11
        );
        assert_eq!(
            account_prefix_target(2, Some(2), OrdinaryCursorMode::Stored, 8).unwrap(),
            2
        );
        assert_eq!(
            account_prefix_target(2, Some(10), OrdinaryCursorMode::Stored, 8).unwrap(),
            10
        );
        assert!(account_prefix_target(u64::MAX, None, OrdinaryCursorMode::Stored, 1).is_err());
    }
    #[test]
    fn account_ids_are_fixed_frames_that_copy_without_allocation() {
        use iroha_crypto::{Algorithm, KeyPair};
        let keys: Vec<_> = [0x91_u8, 0x92, 0x93]
            .into_iter()
            .map(|seed| {
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .expect("key")
                    .public_key()
                    .clone()
            })
            .collect();
        let members = keys
            .iter()
            .cloned()
            .map(|key| MultisigMember::new(key, 1).unwrap())
            .collect();
        let large = KeyPair::try_from_seed(vec![0x94; 32], Algorithm::MlDsa)
            .unwrap()
            .public_key()
            .clone();
        let ids = [
            AccountId::new(keys[0].clone()),
            AccountId::new(large),
            AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap()),
        ];
        // Every class encodes to one frame length: the source bound no longer
        // depends on a key or a member list.
        let frame = encode_bounded_frame(&ids[0], usize::MAX).unwrap().len();
        for id in &ids {
            assert_eq!(encode_bounded_frame(id, frame).unwrap().len(), frame);
            assert!(matches!(
                encode_bounded_frame(id, frame - 1),
                Err(Error::CapacityLimit)
            ));
            let mut copy = None;
            let allocations =
                crate::test_allocations::allocations_during(|| copy = Some(id.clone()));
            assert_eq!(allocations, 0);
            assert_eq!(copy.as_ref(), Some(id));
        }
    }
    #[test]
    fn bounded_peer_prefix_matches_ephemeral_pagination_probe() {
        assert_eq!(peer_prefix_target(16, None).expect("probe"), 17);
        assert_eq!(peer_prefix_target(16, Some(7)).expect("short limit"), 7);
        assert_eq!(peer_prefix_target(16, Some(16)).expect("page limit"), 16);
        assert_eq!(peer_prefix_target(16, Some(32)).expect("long limit"), 17);
    }
    #[test]
    fn exact_topk_retains_smallest_values_in_order() {
        let (mut heap, bytes) = ExactTopK::new(3, 3 * 8).expect("three exact u64 slots");
        assert_eq!(bytes, 3 * 8);
        for value in [7_u64, 2, 11, 5, 3] {
            let _ = heap.retain_smallest(value);
        }
        assert_eq!(heap.into_sorted().collect::<Vec<_>>(), [2, 3, 5]);
    }
    #[test]
    fn exact_topk_rejects_max_minus_one_before_allocation() {
        assert!(ExactTopK::<u64>::new(3, 3 * 8 - 1).is_err());
    }
    #[test]
    fn retained_decode_budget_reserves_slots_before_graph_decodes() {
        let (mut budget, slot_bytes) =
            RetainedDecodeBudget::new::<u64>(2, 16).expect("two admitted rows");
        assert_eq!(slot_bytes, 2 * 8);
        assert_eq!(budget.remaining_graph_bytes, 2 * 16 - slot_bytes);
        assert_eq!(budget.next_limit().expect("first cap"), 8);
        budget.record_decoded(7).expect("first graph");
        assert_eq!(budget.next_limit().expect("second cap"), 8);
        budget.record_decoded(8).expect("second graph");
        assert_eq!(budget.next_limit().expect("aggregate remainder"), 1);
    }
    #[test]
    fn retained_decode_budget_rejects_inline_slots_above_aggregate_cap() {
        assert!(RetainedDecodeBudget::new::<u64>(1, 7).is_err());
    }
    #[test]
    fn exact_one_column_batch_uses_the_fallible_exact_container() {
        let batch = QueryOutputBatchBox::String(Vec::new());
        let tuple = exact_one_column_batch(batch).expect("one exact column");
        assert_eq!(tuple.column_count(), 1);
        let refused = crate::execution_attempt::with_refused_execution_reservations(|| {
            build_exact_one_column_batch(|| panic!("read rows before reserving the column"))
        });
        assert!(matches!(refused, Err(Error::CapacityLimit)));
    }
    #[test]
    fn ordinary_postprocessing_does_not_recharge_precounted_source_rows() {
        use iroha_data_model::{
            query::{dsl::SelectorTuple, parameters::FetchSize},
            role::RoleId,
        };
        use iroha_primitives::nonzero;
        let budget = super::super::QueryExecutionBudget::from_weighted_limit(128 * 1_024, 1, 1);
        let ordinary = OrdinaryQueryExecutionLimits::try_new(
            1,
            budget,
            16,
            64 * 1_024,
            1_024,
            16 * 1_024,
            16,
            16 * 1_024,
            32 * 1_024,
            16 * 1_024,
            4 * 1_024,
            norito::DecodeLimits::new(64, 4 * 1_024, 256, 16 * 1_024, 16),
        )
        .expect("ordinary limits");
        let params = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
            ..QueryParams::default()
        };
        let source_stats = super::super::QueryExecutionStats {
            processed_items: 6,
            processed_bytes: 18 * 1_024,
        };
        let values = ["one", "two", "probe"].map(|value| {
            value
                .parse::<RoleId>()
                .expect("protocol-bounded role identifier")
        });
        let (output, execution_stats) =
            super::super::apply_query_postprocessing_ephemeral_with_budget_from_stats(
                values.into_iter(),
                SelectorTuple::default(),
                &params,
                super::super::QueryLimits::new(16)
                    .with_count_mode(super::super::QueryCountMode::Bounded)
                    .with_ordinary_execution_limits(ordinary),
                Some(budget),
                source_stats,
            )
            .expect("bounded ordinary postprocessing");
        assert!(output.has_more);
        assert_eq!(execution_stats, source_stats);
    }
    #[test]
    fn peer_adapter_carries_mixed_key_source_work_into_the_final_response_budget() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, StateReadOnly, World},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::query::{
            ErasedIterQuery, QueryBox, QueryRequest, QueryResponse, QueryWithParams,
            dsl::{CompoundPredicate, SelectorTuple},
            parameters::FetchSize,
            peer::prelude::FindPeers,
        };
        use iroha_primitives::nonzero;
        use iroha_test_samples::ALICE_ID;

        let world = World::default();
        {
            let mut world_block = world.block();
            let mut peers = world_block.peers_mut_for_testing().transaction();
            for (seed, algorithm) in [
                (0x31_u8, Algorithm::Ed25519),
                (0x32, Algorithm::BlsNormal),
                (0x33, Algorithm::BlsSmall),
            ] {
                let peer = PeerId::new(
                    KeyPair::try_from_seed(vec![seed; 32], algorithm)
                        .expect("peer key")
                        .public_key()
                        .clone(),
                );
                let _ = peers.push(peer);
            }
            peers.apply();
            world_block.commit();
        }
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let view = state.view();
        let max_page_items = 2_u64;
        let source_bytes = super::super::ORDINARY_NAME_ID_SOURCE_BYTES;
        let response_bytes = 16 * 1_024;
        let archive_bytes = 1_024;
        let decode = norito::DecodeLimits::new(64, 4 * 1_024, 256, 16 * 1_024, 16);
        let execution_headroom = OrdinaryQueryExecutionLimits::required_execution_headroom_bytes(
            max_page_items,
            source_bytes,
            response_bytes,
            4 * 1_024,
            archive_bytes,
            decode,
        )
        .expect("execution geometry");
        let cursor_retained = OrdinaryQueryExecutionLimits::required_cursor_retained_bytes(
            max_page_items,
            source_bytes,
            source_bytes,
            archive_bytes,
        )
        .expect("cursor geometry");
        let ordinary = OrdinaryQueryExecutionLimits::try_new(
            1,
            super::super::QueryExecutionBudget::from_weighted_limit(256 * 1_024, 1, 1),
            max_page_items,
            execution_headroom,
            source_bytes,
            response_bytes,
            max_page_items,
            source_bytes,
            cursor_retained,
            4 * 1_024,
            archive_bytes,
            decode,
        )
        .expect("peer corridor limits");
        let query: QueryBox<QueryOutputBatchBox> = Box::new(ErasedIterQuery::<PeerId>::new(
            CompoundPredicate::PASS,
            SelectorTuple::default(),
            norito::codec::Encode::encode(&FindPeers),
        ));
        let params = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
            ..QueryParams::default()
        };
        let request = super::super::ValidQueryRequest {
            request: QueryRequest::Start(
                QueryWithParams::new(&query, params)
                    .expect("peer query type has a canonical mapping"),
            ),
            limits: super::super::QueryLimits::new(max_page_items)
                .with_count_mode(super::super::QueryCountMode::Bounded)
                .with_ordinary_execution_limits(ordinary),
        };
        let (response, execution_stats) = request
            .execute_ephemeral_with_stats(view.query_handle(), &view, &ALICE_ID, None)
            .expect("bounded peer query");
        let response_work = super::super::bounded_framed_encoded_len(&response, response_bytes)
            .expect("bounded response length");
        assert_eq!(
            execution_stats.processed_items(),
            6,
            "two passes over F + 1 rows"
        );
        assert_eq!(
            execution_stats.processed_bytes(),
            18 * source_bytes + response_work
        );
        let QueryResponse::Iterable(output) = response else {
            panic!("expected iterable response")
        };
        assert_eq!(
            output.batch.columns().first().map(QueryOutputBatchBox::len),
            Some(2)
        );
        assert!(output.has_more);
        let expected = view
            .world()
            .peers()
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            output.batch.columns(),
            &[QueryOutputBatchBox::from(expected)],
            "the bounded copy preserves peer order and exact key bytes"
        );
    }
    #[test]
    fn peer_clone_admission_charges_exact_key_bytes_and_enforces_row_budget() {
        use iroha_crypto::{Algorithm, KeyPair};

        for (algorithm, compact_bytes) in [
            (Algorithm::Ed25519, 33),
            (Algorithm::BlsNormal, 49),
            (Algorithm::BlsSmall, 97),
        ] {
            let peer = PeerId::new(
                KeyPair::try_from_seed(vec![0xb9; 32], algorithm)
                    .expect("validated peer fixture key")
                    .public_key()
                    .clone(),
            );
            let (copy, charged) = clone_peer_for_admission(&peer, compact_bytes)
                .expect("exact compact key budget admits the validated peer");
            assert_eq!(copy, peer);
            assert_eq!(charged, compact_bytes);
            assert!(matches!(
                clone_peer_for_admission(&peer, compact_bytes - 1),
                Err(Error::CapacityLimit)
            ));
            let mut copied_wire = Vec::new();
            norito::core::write_canonical_to_writer(&copy, &mut copied_wire)
                .expect("copied peer wire");
            let mut original_wire = Vec::new();
            norito::core::write_canonical_to_writer(&peer, &mut original_wire)
                .expect("original peer wire");
            assert_eq!(copied_wire, original_wire);
        }
    }
    #[test]
    fn peer_clone_admission_preserves_enclosing_aggregate_budget() {
        use iroha_crypto::{Algorithm, KeyPair};

        let peer = PeerId::new(
            KeyPair::try_from_seed(vec![0xbb; 32], Algorithm::BlsSmall)
                .expect("validated BLS peer fixture key")
                .public_key()
                .clone(),
        );
        let outer = norito::DecodeLimits::new(0, 0, 0, 193, 0);
        let ((first, second), usage) = norito::core::with_decode_limits_measured(outer, || {
            (
                clone_peer_for_admission(&peer, 97),
                clone_peer_for_admission(&peer, 97),
            )
        });
        assert_eq!(first.expect("first peer fits the aggregate").0, peer);
        assert!(matches!(second, Err(Error::CapacityLimit)));
        assert_eq!(usage.total_allocated_bytes(), 97);
    }
    #[test]
    fn exact_canonical_frame_has_no_capacity_excess() {
        let expected = norito::core::encoded_frame_len(&17_u64).expect("count frame");
        let bytes = encode_bounded_frame(&17_u64, expected).expect("exact maximum");
        assert_eq!(bytes.len(), expected);
        assert_eq!(bytes.capacity(), expected);
        assert!(encode_bounded_frame(&17_u64, expected - 1).is_err());
    }
    #[test]
    fn ordinary_source_never_reaches_legacy_execute() {
        let source = include_str!("ordinary_iterable.rs");
        let boundary = source
            .split_once("pub(super) fn execute")
            .expect("ordinary execution boundary")
            .1
            .split_once("pub(crate) fn predicate_json_value_for_execution")
            .expect("end of execution boundary")
            .0;
        let limited = boundary
            .find("if let Some(limits) = limits")
            .expect("limit gate");
        assert!(limited < boundary.find("ValidQuery::execute").expect("legacy path"));
        assert!(!source.contains(concat!("new_uninit_", "slice")));
        assert!(!source.contains(concat!("BinaryHeap", "::with_capacity")));
        assert!(!source.contains(concat!("to_bytes_", "bounded(")));
    }
}
