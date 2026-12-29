//! Query functionality. The common error type is also defined here,
//! alongside functions for converting them into HTTP responses.
mod canonical_topk;
mod fast_iter_decode;
mod ordinary_iterable;
mod ordinary_memory;
mod singular_memory;
use crate::{
    prelude::ValidSingularQuery,
    query::{
        cursor::ErasedQueryIterator,
        store::{
            DeferredQueryContinuation, LiveQueryStoreHandle, PagedQueryContinuation,
            PreparedPagedQueryStart, PreparedQueryStart,
        },
    },
    smartcontracts::ValidQuery,
    smartcontracts::isi::tx::{
        TransactionHistoryAnchor, TransactionHistoryCursor, visit_committed_transactions,
    },
    state::{State, StateReadOnly, WorldReadOnly},
};
pub use canonical_topk::{
    CANONICAL_QUERY_OUTPUT_CONTAINER_OVERHEAD_BYTES, CANONICAL_QUERY_PREBOUNDED_SOURCE_BYTES,
    CANONICAL_QUERY_RETAINED_ITEM_OVERHEAD_BYTES, CanonicalQueryOutputAccumulator,
    CanonicalQueryOutputLimits, canonical_query_candidate_allocation_bytes,
};
use eyre::Result;
use fast_iter_decode::{FastIterComponentDecoder, decode_iter_query_payload_exact};
use iroha_config::parameters::{
    actual::{Pipeline as PipelineActual, Torii as ToriiActual},
    defaults::pipeline as pipeline_defaults,
};
use iroha_data_model::{
    escrow::AssetEscrowRecord,
    prelude::*,
    query::{
        CommittedTransaction, QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple,
        QueryRequest, QueryResponse, SingularQueryBox, SingularQueryOutputBox,
        dsl::{CompoundPredicate, EvaluateSelector, HasProjection, SelectorMarker},
        error::QueryExecutionFail as Error,
        parameters::{DEFAULT_FETCH_SIZE, QueryParams, SortOrder},
    },
};
use norito::core::{Header, NoritoSerialize};
pub(crate) use ordinary_iterable::predicate_json_value_for_execution as ordinary_predicate_json_value;
pub use ordinary_memory::{
    ORDINARY_ABI_VERSION_SOURCE_BYTES, ORDINARY_NAME_ID_SOURCE_BYTES,
    ORDINARY_QUERY_FIXED_CONTAINER_OVERHEAD_BYTES, ORDINARY_QUERY_RETAINED_ITEM_OVERHEAD_BYTES,
    OrdinaryQueryExecutionLimitError, OrdinaryQueryExecutionLimits, OrdinaryQueryMemoryLease,
    OrdinaryQueryMemoryReservation,
};
pub(crate) use ordinary_memory::{
    OrdinaryQueryCursorBinding, OrdinaryQueryCursorMemory, OrdinaryQueryCursorPolicy,
    OrdinaryQueryMemoryAdmission, ensure_response_admitted as ensure_ordinary_response_admitted,
    ensure_stored_revalidation_admitted as ensure_ordinary_stored_revalidation_admitted,
};
pub use singular_memory::SingularQueryOutputLimits;
pub(crate) use singular_memory::{
    BorrowedSingularOption, BorrowedSingularStruct, SingularQueryCurrentAllocation,
    SingularQueryRetainedVec, SingularQueryVecBuilder, own_singular_query_serialized_source,
    own_singular_query_struct, own_singular_query_value, own_singular_query_values,
    singular_query_decode_limits, singular_query_frame_limit, singular_query_limits_active,
};
use std::{
    cell::Cell,
    collections::BinaryHeap,
    num::NonZeroU64,
    ops::ControlFlow,
    sync::{Arc, Mutex, Weak},
};
/// Return the legacy boxed iterable carrier when one is present.
///
/// Canonical [`QueryWithParams`] envelopes now carry their typed components
/// directly, so merged callers must take the item-kind dispatch path.
#[inline]
fn legacy_query_box(
    _query: &iroha_data_model::query::QueryWithParams,
) -> Option<&iroha_data_model::query::QueryBox<QueryOutputBatchBox>> {
    None
}
#[inline]
fn ensure_query_registry_initialized() {
    // Initialize the global query registry once. Safe to call multiple times:
    // iroha_data_model uses `OnceLock` and ignores subsequent sets.
    use iroha_data_model as dm;
    use iroha_data_model::query as dm_query;
    dm_query::set_query_registry(dm::query_registry![
        dm_query::ErasedIterQuery<dm::domain::Domain>,
        dm_query::ErasedIterQuery<dm::account::Account>,
        dm_query::ErasedIterQuery<dm::account::AccountId>,
        dm_query::ErasedIterQuery<dm::asset::value::Asset>,
        dm_query::ErasedIterQuery<dm::asset::definition::AssetDefinition>,
        dm_query::ErasedIterQuery<dm::repo::RepoAgreement>,
        dm_query::ErasedIterQuery<dm::nft::Nft>,
        dm_query::ErasedIterQuery<dm::rwa::Rwa>,
        dm_query::ErasedIterQuery<dm::role::Role>,
        dm_query::ErasedIterQuery<dm::role::RoleId>,
        dm_query::ErasedIterQuery<dm::peer::PeerId>,
        dm_query::ErasedIterQuery<dm::trigger::TriggerId>,
        dm_query::ErasedIterQuery<dm::trigger::Trigger>,
        dm_query::ErasedIterQuery<dm_query::CommittedTransaction>,
        dm_query::ErasedIterQuery<dm::block::SignedBlock>,
        dm_query::ErasedIterQuery<dm::block::BlockHeader>,
        dm_query::ErasedIterQuery<dm::proof::ProofRecord>,
        dm_query::ErasedIterQuery<dm::oracle::FeedConfig>,
        dm_query::ErasedIterQuery<dm::events::data::oracle::FeedEventRecord>,
        dm_query::ErasedIterQuery<dm::oracle::OracleProviderStatsRecord>,
        dm_query::ErasedIterQuery<dm::oracle::OracleDispute>,
        dm_query::ErasedIterQuery<dm::oracle::OracleChangeProposal>,
        dm_query::ErasedIterQuery<dm::oracle::TwitterBindingRecord>,
        dm_query::ErasedIterQuery<dm::oracle::DefiOracleAttestation>,
        dm_query::ErasedIterQuery<dm::permission::Permission>,
        dm_query::ErasedIterQuery<dm::escrow::AssetEscrowRecord>,
        dm_query::ErasedIterQuery<dm::nexus::FeeSponsorProgram>,
        dm_query::ErasedIterQuery<dm::nexus::FeeSponsorProgramId>,
    ]);
}
/// Allows to generalize retrieving the metadata key for all the query output types
pub trait SortableQueryOutput {
    /// Type used for deterministic tie-breaking when metadata sort keys are equal.
    type TiebreakKey: Ord + NoritoSerialize + Send + Sync;
    /// Get the sorting key for the output, from metadata
    ///
    /// If the type doesn't have metadata or metadata key doesn't exist - return None
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json>;
    /// Deterministic tie-breaker key for stable ordering across equal metadata keys.
    ///
    /// Implementations should return a deterministic key that uniquely and
    /// stably identifies the item so that sorting remains stable across nodes.
    fn tiebreak_key(&self) -> Self::TiebreakKey;
    /// Measure the encoded tiebreak key without materializing it.
    ///
    /// Metered sorting calls this before [`Self::tiebreak_key`], so an
    /// attacker-sized key is rejected before any key allocation or clone.
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error>;
    /// Compare two items by their deterministic tie-break order.
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.tiebreak_key().cmp(&other.tiebreak_key())
    }
}
/// Query execution limits derived from configuration snapshots.
#[derive(Debug, Copy, Clone)]
pub struct QueryLimits {
    max_fetch_size: u64,
    count_mode: QueryCountMode,
    canonical_output_limits: Option<CanonicalQueryOutputLimits>,
    singular_output_limits: Option<SingularQueryOutputLimits>,
    ordinary_execution_limits: Option<OrdinaryQueryExecutionLimits>,
    server_memory_budget: bool,
}
/// Whether query pagination should compute exact counts or only bounded continuation metadata.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum QueryCountMode {
    /// Compute exact totals and remaining item counts.
    Exact,
    /// Avoid an exact total. Ephemeral queries stop after the requested page
    /// and `has_more`; stored cursors may additionally retain a hard-bounded
    /// immutable tail so later pages cannot observe newer state.
    Bounded,
}
/// Maximum number of raw values retained by one generic stored cursor.
///
/// Generic world-state iterators borrow an MVCC view and cannot outlive the
/// request. Retaining a bounded tail gives continuations snapshot semantics
/// without allowing one cursor to clone an unbounded state surface.
const MAX_STORED_QUERY_RETAINED_ITEMS: usize = 4_096;
/// Maximum canonical payload bytes retained by one generic stored cursor.
const MAX_STORED_QUERY_RETAINED_BYTES: u64 = 8 * 1024 * 1024;
/// Deterministic work budget for an ephemeral query.
///
/// The weighted limit prevents callers from independently exhausting the item
/// and byte ceilings from the same pool of execution units. Bytes are measured
/// without allocating an encoded buffer and include every value traversed by
/// sorting or pagination, plus the final framed response.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct QueryExecutionBudget {
    max_items: u64,
    max_bytes: u64,
    max_units: u64,
    units_per_item: u64,
    units_per_byte: u64,
}
impl QueryExecutionBudget {
    /// Build a budget from one shared weighted work limit.
    #[must_use]
    pub const fn from_weighted_limit(
        max_units: u64,
        units_per_item: u64,
        units_per_byte: u64,
    ) -> Self {
        let max_items = if units_per_item == 0 {
            u64::MAX
        } else {
            max_units / units_per_item
        };
        let max_bytes = if units_per_byte == 0 {
            u64::MAX
        } else {
            max_units / units_per_byte
        };
        Self {
            max_items,
            max_bytes,
            max_units,
            units_per_item,
            units_per_byte,
        }
    }
    /// Maximum number of charged items when no bytes are consumed.
    #[must_use]
    pub const fn max_items(self) -> u64 {
        self.max_items
    }
    /// Maximum number of charged bytes when no items are consumed.
    #[must_use]
    pub const fn max_bytes(self) -> u64 {
        self.max_bytes
    }
    pub(super) fn ensure(self, items: u64, bytes: u64) -> Result<(), Error> {
        let weighted = self
            .units_per_item
            .checked_mul(items)
            .and_then(|item_units| {
                self.units_per_byte
                    .checked_mul(bytes)
                    .and_then(|byte_units| item_units.checked_add(byte_units))
            })
            .ok_or(Error::GasBudgetExceeded)?;
        if items > self.max_items || bytes > self.max_bytes || weighted > self.max_units {
            return Err(Error::GasBudgetExceeded);
        }
        Ok(())
    }
    fn remaining_bytes(self, items: u64, bytes: u64) -> Result<u64, Error> {
        self.ensure(items, bytes)?;
        let cap_remaining = self
            .max_bytes
            .checked_sub(bytes)
            .ok_or(Error::GasBudgetExceeded)?;
        if self.units_per_byte == 0 {
            return Ok(cap_remaining);
        }
        let item_units = self
            .units_per_item
            .checked_mul(items)
            .ok_or(Error::GasBudgetExceeded)?;
        let byte_units = self
            .units_per_byte
            .checked_mul(bytes)
            .ok_or(Error::GasBudgetExceeded)?;
        let used_units = item_units
            .checked_add(byte_units)
            .ok_or(Error::GasBudgetExceeded)?;
        let units_remaining = self
            .max_units
            .checked_sub(used_units)
            .ok_or(Error::GasBudgetExceeded)?;
        Ok(cap_remaining.min(units_remaining / self.units_per_byte))
    }
}
/// Work observed while executing an ephemeral query.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct QueryExecutionStats {
    processed_items: u64,
    processed_bytes: u64,
}
impl QueryExecutionStats {
    /// Number of items charged by query execution.
    #[must_use]
    pub const fn processed_items(self) -> u64 {
        self.processed_items
    }
    /// Number of encoded bytes charged by query execution.
    ///
    /// This intentionally includes both source values traversed by the query
    /// and the final framed response: scanning/sorting and response encoding
    /// are separate pieces of deterministic work.
    #[must_use]
    pub const fn processed_bytes(self) -> u64 {
        self.processed_bytes
    }
    fn record_item<T: NoritoSerialize>(
        &mut self,
        value: &T,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        self.processed_items = self
            .processed_items
            .checked_add(1)
            .ok_or(Error::GasBudgetExceeded)?;
        self.record_value_bytes(value, budget)
    }
    fn record_skipped_value<T: NoritoSerialize>(
        &mut self,
        value: &T,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        self.processed_items = self
            .processed_items
            .checked_add(1)
            .ok_or(Error::GasBudgetExceeded)?;
        self.record_value_bytes(value, budget)
    }
    fn record_value_bytes<T: NoritoSerialize>(
        &mut self,
        value: &T,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        let Some(budget) = budget else {
            return Ok(());
        };
        let remaining = budget.remaining_bytes(self.processed_items, self.processed_bytes)?;
        let encoded = bounded_bare_encoded_len(value, remaining)?;
        self.processed_bytes = self
            .processed_bytes
            .checked_add(encoded)
            .ok_or(Error::GasBudgetExceeded)?;
        budget.ensure(self.processed_items, self.processed_bytes)
    }
    fn record_response<T: NoritoSerialize>(
        &mut self,
        value: &T,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        let Some(budget) = budget else {
            return Ok(());
        };
        let remaining = budget.remaining_bytes(self.processed_items, self.processed_bytes)?;
        let encoded = bounded_framed_encoded_len(value, remaining)?;
        self.processed_bytes = self
            .processed_bytes
            .checked_add(encoded)
            .ok_or(Error::GasBudgetExceeded)?;
        budget.ensure(self.processed_items, self.processed_bytes)
    }
    fn record_precomputed_bytes(
        &mut self,
        encoded: u64,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        let Some(budget) = budget else {
            return Ok(());
        };
        let remaining = budget.remaining_bytes(self.processed_items, self.processed_bytes)?;
        if encoded > remaining {
            return Err(Error::GasBudgetExceeded);
        }
        self.processed_bytes = self
            .processed_bytes
            .checked_add(encoded)
            .ok_or(Error::GasBudgetExceeded)?;
        budget.ensure(self.processed_items, self.processed_bytes)
    }
    fn record_preflighted_item(
        &mut self,
        encoded: u64,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        self.processed_items = self
            .processed_items
            .checked_add(1)
            .ok_or(Error::GasBudgetExceeded)?;
        self.record_precomputed_bytes(encoded, budget)
    }
}
struct BoundedLengthWriter {
    bytes: u64,
    limit: u64,
    exceeded: bool,
}
impl BoundedLengthWriter {
    const fn new(limit: u64) -> Self {
        Self {
            bytes: 0,
            limit,
            exceeded: false,
        }
    }
}
impl std::io::Write for BoundedLengthWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        let Some(next) = self.bytes.checked_add(len) else {
            self.exceeded = true;
            return Err(std::io::Error::other("query byte budget exceeded"));
        };
        if next > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::other("query byte budget exceeded"));
        }
        self.bytes = next;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn bounded_bare_encoded_len<T: NoritoSerialize>(value: &T, limit: u64) -> Result<u64, Error> {
    if let Some(exact) = value.encoded_len_exact() {
        let exact = u64::try_from(exact).unwrap_or(u64::MAX);
        if exact > limit {
            return Err(Error::GasBudgetExceeded);
        }
    }
    // Exact lengths are optimization hints, not admission certificates; only
    // a real bounded serialization pass may admit source bytes.
    let mut writer = BoundedLengthWriter::new(limit);
    let serialization = norito::core::serialize_to_writer(value, &mut writer);
    // The sink owns the authoritative limit state. A hostile custom serializer
    // can ignore a failed `write_all` and return `Ok(())`; once the sink has
    // observed an overrun, no serializer result may clear that sticky failure.
    if writer.exceeded {
        return Err(Error::GasBudgetExceeded);
    }
    serialization
        .map_err(|_| Error::Conversion("failed to measure query result encoding".to_owned()))?;
    Ok(writer.bytes)
}
fn bounded_framed_encoded_len<T: NoritoSerialize>(value: &T, limit: u64) -> Result<u64, Error> {
    let header = u64::try_from(Header::SIZE).unwrap_or(u64::MAX);
    let align = norito::core::archived_payload_align::<T>();
    let padding = if align <= 1 {
        0
    } else {
        let remainder = Header::SIZE % align;
        if remainder == 0 { 0 } else { align - remainder }
    };
    let overhead = header
        .checked_add(u64::try_from(padding).map_err(|_| Error::GasBudgetExceeded)?)
        .ok_or(Error::GasBudgetExceeded)?;
    if overhead > limit {
        return Err(Error::GasBudgetExceeded);
    }
    let payload = bounded_bare_encoded_len(value, limit - overhead)?;
    overhead
        .checked_add(payload)
        .ok_or(Error::GasBudgetExceeded)
}
fn bounded_encoded_vec_tiebreak_len<T: NoritoSerialize>(
    value: &T,
    limit: u64,
) -> Result<u64, Error> {
    // `Encode::encode(value)` is the bare archived payload. The resulting
    // `Vec<u8>` tiebreak key adds Norito's fixed u64 sequence length prefix.
    const VEC_LENGTH_PREFIX: u64 = 8;
    if limit < VEC_LENGTH_PREFIX {
        return Err(Error::GasBudgetExceeded);
    }
    let payload = bounded_bare_encoded_len(value, limit - VEC_LENGTH_PREFIX)?;
    VEC_LENGTH_PREFIX
        .checked_add(payload)
        .ok_or(Error::GasBudgetExceeded)
}
fn materialize_admitted_tiebreak_key<T: SortableQueryOutput>(
    value: &T,
    stats: &mut QueryExecutionStats,
    budget: Option<QueryExecutionBudget>,
) -> Result<T::TiebreakKey, Error> {
    if let Some(budget) = budget {
        let remaining = budget.remaining_bytes(stats.processed_items, stats.processed_bytes)?;
        let encoded = value.bounded_tiebreak_key_len(remaining)?;
        stats.record_precomputed_bytes(encoded, Some(budget))?;
    }
    Ok(value.tiebreak_key())
}
impl QueryLimits {
    /// Construct limits from a Torii configuration snapshot.
    #[must_use]
    pub fn from_torii(cfg: &ToriiActual) -> Self {
        Self::new(u64::from(cfg.app_api.max_fetch_size.get()))
    }
    /// Construct limits from a Pipeline configuration snapshot.
    #[must_use]
    pub fn from_pipeline(cfg: &PipelineActual) -> Self {
        Self::new(cfg.query_max_fetch_size)
    }
    /// Construct limits from pipeline defaults (used outside Torii contexts).
    #[must_use]
    pub fn from_defaults() -> Self {
        Self::new(pipeline_defaults::QUERY_MAX_FETCH_SIZE)
    }
    /// Construct limits from a maximum fetch size value.
    #[must_use]
    pub fn new(max_fetch_size: u64) -> Self {
        Self {
            max_fetch_size: max_fetch_size.max(1),
            count_mode: QueryCountMode::Exact,
            canonical_output_limits: None,
            singular_output_limits: None,
            ordinary_execution_limits: None,
            server_memory_budget: false,
        }
    }
    /// Return limits with a different count mode.
    #[must_use]
    pub fn with_count_mode(mut self, count_mode: QueryCountMode) -> Self {
        self.count_mode = count_mode;
        self
    }
    /// Enable bounded canonical top-K output for a server-owned ephemeral lane.
    #[must_use]
    pub fn with_canonical_output_limits(mut self, limits: CanonicalQueryOutputLimits) -> Self {
        self.canonical_output_limits = Some(limits);
        self.server_memory_budget = true;
        self
    }
    /// Enable bounded singular-output ownership for a server-owned ephemeral lane.
    #[must_use]
    pub fn with_singular_output_limits(mut self, limits: SingularQueryOutputLimits) -> Self {
        self.singular_output_limits = Some(limits);
        self.server_memory_budget = true;
        self
    }
    /// Enable the server-owned memory corridor for one ordinary Torii query.
    ///
    /// This is independent of canonical fanout and remains disabled for IVM
    /// and other in-process query callers.
    #[must_use]
    pub(crate) fn with_ordinary_execution_limits(
        mut self,
        limits: OrdinaryQueryExecutionLimits,
    ) -> Self {
        self.ordinary_execution_limits = Some(limits);
        self.server_memory_budget = true;
        self
    }
    pub(crate) fn with_server_memory_budget(mut self) -> Self {
        self.server_memory_budget = true;
        self
    }
    pub(crate) const fn ordinary_execution_limits(self) -> Option<OrdinaryQueryExecutionLimits> {
        self.ordinary_execution_limits
    }
    pub(crate) fn ordinary_cursor_policy(
        self,
        pool_generation: u64,
    ) -> Option<OrdinaryQueryCursorPolicy> {
        self.ordinary_execution_limits.map(|ordinary| {
            OrdinaryQueryCursorPolicy::new(
                ordinary,
                self.max_fetch_size,
                self.count_mode,
                pool_generation,
            )
        })
    }
}
impl Default for QueryLimits {
    fn default() -> Self {
        Self::from_defaults()
    }
}
impl SortableQueryOutput for Account {
    type TiebreakKey = AccountId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.metadata().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for AccountId {
    type TiebreakKey = Self;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.cmp(other)
    }
}
impl SortableQueryOutput for Domain {
    type TiebreakKey = DomainId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.metadata().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for AssetDefinition {
    type TiebreakKey = AssetDefinitionId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.metadata().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for Asset {
    type TiebreakKey = AssetId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for Nft {
    type TiebreakKey = iroha_data_model::nft::NftId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.content().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for Rwa {
    type TiebreakKey = iroha_data_model::rwa::RwaId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.metadata().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for Role {
    type TiebreakKey = iroha_data_model::role::RoleId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}
impl SortableQueryOutput for RoleId {
    type TiebreakKey = Self;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.cmp(other)
    }
}
impl SortableQueryOutput for CommittedTransaction {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(self)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(self, limit)
    }
}
impl SortableQueryOutput for PeerId {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(self)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(self, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::nexus::FeeSponsorProgram {
    type TiebreakKey = iroha_data_model::nexus::FeeSponsorProgramId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::nexus::FeeSponsorProgramId {
    type TiebreakKey = Self;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.cmp(other)
    }
}
impl SortableQueryOutput for Permission {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(self)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(self, limit)
    }
}
impl SortableQueryOutput for Trigger {
    type TiebreakKey = TriggerId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for TriggerId {
    type TiebreakKey = Self;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.cmp(other)
    }
}
impl SortableQueryOutput for RepoAgreement {
    type TiebreakKey = iroha_data_model::repo::RepoAgreementId;
    fn get_metadata_sorting_key(&self, key: &Name) -> Option<&Json> {
        self.collateral_leg().metadata().get(key)
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id().clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(self.id(), limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id().cmp(other.id())
    }
}
impl SortableQueryOutput for AssetEscrowRecord {
    type TiebreakKey = iroha_data_model::escrow::EscrowId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
}
trait ExecuteSingularQuery {
    fn execute(self, state: &impl StateReadOnly) -> Result<SingularQueryOutputBox, Error>;
}
impl ExecuteSingularQuery for SingularQueryBox {
    fn execute(self, state: &impl StateReadOnly) -> Result<SingularQueryOutputBox, Error> {
        match self {
            SingularQueryBox::FindExecutorDataModel(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindParameters(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAccountById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAccountByAlias(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAliasesByAccountId(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAccountRecoveryPolicyByAlias(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAccountRecoveryRequestByAlias(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindProofRecordById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindContractManifestByCodeHash(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAbiVersion(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAssetById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAssetDefinitionById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindAssetEscrowById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindTriggerById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindTwitterBindingByHash(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindOracleFeedById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindOracleDisputeById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindOracleChangeById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindOracleProviderStatsByKey(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindLatestDefiOracleAttestation(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDomainEndorsements(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDomainEndorsementPolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDomainCommittee(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDaPinIntentByTicket(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDaPinIntentByManifest(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDaPinIntentByAlias(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDaPinIntentByLaneEpochSequence(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindLaneRelayEnvelopeByRef(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindFeeSponsorProgramById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindFxCorridorPolicyRegistry(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindFxCorridorPolicyById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsProviderOwner(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPinManifest(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPinManifests(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookPolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookOrderById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookCancellationByOrderId(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookReceiptById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookTradeById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookChannelById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookStatus(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookOrders(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookReceipts(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookTrades(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookChannels(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsOrderbookEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReservePolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveProviderById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveMovementById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveAppealById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveProviders(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveMovements(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveAppeals(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReserveEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopIssuerPolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopCredentialCommitmentByDigest(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopCommitmentRootByVersion(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopRevocationPublicationByVersion(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopRevocationByNonceCommitment(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopAuditDigestBySequence(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsPopRegistryStatus(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsRepairTask(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsRepairTasks(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsRepairStatus(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsRepairEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsProofOutcome(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsProofOutcomeEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReputationJournalAuthorityPolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReputationJournalEventBySourceId(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsReputationJournalEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationPolicy(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationAppeal(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationJurorEligibility(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationCase(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationCommit(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationReveal(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationChallenge(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationOutcome(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationNoShow(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationStatus(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationSnapshot(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindSorafsModerationEvents(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDataspaceNameOwnerById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiExactPackageV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiExactReleaseV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiProviderBundleAttestationV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiResolverIndexV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiVersionsV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiMaintainersV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiArchiveLocationsV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiArchiveRetentionV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiAliasV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiAliasHistoryV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiOrderedPrefixV1(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindDomainById(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindNftById(q) => Ok(SingularQueryOutputBox::from(q.execute(state)?)),
        }
    }
}
#[allow(dead_code)]
trait ExecuteQueryBox {
    fn execute(
        self,
        state: &impl StateReadOnly,
        params: &QueryParams,
    ) -> Result<QueryOutputBatchBox, Error>;
}
/// Execute through a source-specific ordinary adapter when limits are attached.
fn execute_iterable_source<T, Q>(
    query: Q,
    predicate: CompoundPredicate<T>,
    params: &QueryParams,
    limits: QueryLimits,
    mode: ordinary_memory::OrdinaryCursorMode,
    state: &impl StateReadOnly,
) -> Result<(impl Iterator<Item = T>, QueryExecutionStats), Error>
where
    T: NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de> + Send + Sync + 'static,
    Q: ValidQuery<Item = T> + 'static,
{
    ordinary_iterable::execute(
        query,
        predicate,
        params,
        mode,
        limits.ordinary_execution_limits,
        state,
    )
}
fn encode_stored_query_revalidation_request(
    request: &QueryRequest,
    max_bytes: Option<u64>,
) -> Result<Vec<u8>, Error> {
    if let Some(max_bytes) = max_bytes {
        let max_bytes = usize::try_from(max_bytes).map_err(|_| Error::CapacityLimit)?;
        return ordinary_iterable::encode_bounded_frame(request, max_bytes);
    }
    norito::encode_canonical(request).map_err(|error| {
        Error::Conversion(format!(
            "failed to encode stored-query authorization request: {error}"
        ))
    })
}
// NOTE: This trait is currently unused. Iterable query execution of erased
// `QueryBox<QueryOutputBatchBox>` is performed in `ValidQueryRequest::execute`
// via registry-based dispatch (`iter_query_inner::<T>`), followed by
// post-processing and registration in the live-query store. If a direct
// `QueryBox::execute` path becomes necessary, this impl should be updated to
// mirror that behavior instead of returning an error.
impl ExecuteQueryBox for QueryBox<QueryOutputBatchBox> {
    fn execute(
        self,
        state: &impl StateReadOnly,
        params: &QueryParams,
    ) -> Result<QueryOutputBatchBox, Error> {
        use iroha_data_model as dm;
        fn run_dispatch<T, Q>(
            qbox: &QueryBox<QueryOutputBatchBox>,
            state: &impl StateReadOnly,
            params: &QueryParams,
            limits: QueryLimits,
        ) -> Option<Result<QueryOutputBatchBox, Error>>
        where
            T: HasProjection<SelectorMarker, AtomType = ()>
                + HasProjection<PredicateMarker>
                + NoritoSerialize
                + SortableQueryOutput
                + Send
                + Sync
                + 'static,
            <T as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<T> + Send + Sync,
            Q: super::super::ValidQuery<Item = T> + norito::codec::Decode + norito::codec::Encode,
            QueryOutputBatchBox: From<Vec<T>>,
        {
            let erased = dm::query::iter_query_inner::<T>(qbox)?;
            let concrete = match decode_iter_query_payload_exact::<Q>(erased.payload()) {
                Some(query) => query,
                None => return None,
            };
            let iter =
                match super::super::ValidQuery::execute(concrete, erased.predicate_cloned(), state)
                {
                    Ok(iter) => iter,
                    Err(err) => return Some(Err(err)),
                };
            let mut batched =
                match apply_query_postprocessing(iter, erased.selector_cloned(), params, limits) {
                    Ok(b) => b,
                    Err(err) => return Some(Err(err)),
                };
            let (tuple, _next) = match batched.next_batch(0) {
                Ok(batch) => batch,
                Err(err) => return Some(Err(err)),
            };
            let batch = tuple
                .into_iter()
                .next()
                .unwrap_or_else(|| QueryOutputBatchBox::from(Vec::<T>::new()));
            Some(Ok(batch))
        }
        let limits = QueryLimits::from_defaults();
        macro_rules! dispatch {
            ($($item:ty => $query:ty),+ $(,)?) => {{
                $(if let Some(out) = run_dispatch::<$item, $query>(&self, state, params, limits) {
                    return out;
                })+
            }};
        }
        dispatch! {
            dm::domain::Domain => dm::query::domain::prelude::FindDomainsByAccountId,
            dm::domain::Domain => dm::query::domain::prelude::FindDomains,
            dm::account::Account => dm::query::account::prelude::FindAccounts,
            dm::account::AccountId => dm::query::account::prelude::FindAccountIds,
            dm::account::Account => dm::query::account::prelude::FindAccountsWithAsset,
            dm::asset::value::Asset => dm::query::asset::prelude::FindAssets,
            dm::asset::value::Asset => dm::query::asset::prelude::FindAssetsByAccountId,
            dm::asset::definition::AssetDefinition =>
                dm::query::asset::prelude::FindAssetsDefinitions,
            dm::repo::RepoAgreement => dm::query::repo::prelude::FindRepoAgreements,
            dm::nft::Nft => dm::query::nft::prelude::FindNfts,
            dm::nft::Nft => dm::query::nft::prelude::FindNftsByAccountId,
            dm::rwa::Rwa => dm::query::rwa::prelude::FindRwas,
            dm::role::Role => dm::query::role::prelude::FindRoles,
            dm::role::RoleId => dm::query::role::prelude::FindRoleIds,
            dm::role::RoleId => dm::query::role::prelude::FindRolesByAccountId,
            dm::permission::Permission =>
                dm::query::permission::prelude::FindPermissionsByAccountId,
            dm::peer::PeerId => dm::query::peer::prelude::FindPeers,
            dm::trigger::Trigger => dm::query::trigger::prelude::FindTriggers,
            dm::trigger::TriggerId => dm::query::trigger::prelude::FindActiveTriggerIds,
            dm::block::SignedBlock => dm::query::block::prelude::FindBlocks,
            dm::block::BlockHeader => dm::query::block::prelude::FindBlockHeaders,
            dm::proof::ProofRecord => dm::query::proof::prelude::FindProofRecordsByBackend,
            dm::proof::ProofRecord => dm::query::proof::prelude::FindProofRecordsByStatus,
            dm::proof::ProofRecord => dm::query::proof::prelude::FindProofRecords,
            dm::oracle::FeedConfig => dm::query::oracle::prelude::FindOracleFeeds,
            dm::events::data::oracle::FeedEventRecord =>
                dm::query::oracle::prelude::FindOracleHistoryByFeedId,
            dm::oracle::OracleProviderStatsRecord =>
                dm::query::oracle::prelude::FindOracleProviderStatsByFeedId,
            dm::oracle::OracleDispute => dm::query::oracle::prelude::FindOracleDisputes,
            dm::oracle::OracleDispute =>
                dm::query::oracle::prelude::FindOracleDisputesByFeedId,
            dm::oracle::OracleChangeProposal => dm::query::oracle::prelude::FindOracleChanges,
            dm::oracle::TwitterBindingRecord =>
                dm::query::oracle::prelude::FindTwitterBindingsByUaid,
            dm::oracle::DefiOracleAttestation =>
                dm::query::oracle::prelude::FindDefiOracleAttestationsByKey,
            dm::query::CommittedTransaction => dm::query::transaction::prelude::FindTransactions,
            dm::escrow::AssetEscrowRecord => dm::query::escrow::prelude::FindAssetEscrows,
            dm::escrow::AssetEscrowRecord =>
                dm::query::escrow::prelude::FindAssetEscrowsBySeller,
            dm::escrow::AssetEscrowRecord =>
                dm::query::escrow::prelude::FindAssetEscrowsByBuyer,
            dm::escrow::AssetEscrowRecord =>
                dm::query::escrow::prelude::FindAssetEscrowsByStatus,
            dm::nexus::FeeSponsorProgram =>
                dm::query::nexus::prelude::FindFeeSponsorProgramsBySponsor,
            dm::nexus::FeeSponsorProgram => dm::query::nexus::prelude::FindFeeSponsorPrograms,
            dm::nexus::FeeSponsorProgramId => dm::query::nexus::prelude::FindFeeSponsorProgramIds,
        }
        Err(Error::Conversion(
            "dynamic QueryBox execution type not supported".to_string(),
        ))
    }
}
impl SortableQueryOutput for iroha_data_model::block::SignedBlock {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(self)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(self, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::block::BlockHeader {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(self)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(self, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::proof::ProofRecord {
    type TiebreakKey = iroha_data_model::proof::ProofId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
    fn tiebreak_cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::FeedConfig {
    type TiebreakKey = iroha_data_model::oracle::FeedId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.feed_id.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.feed_id, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::events::data::oracle::FeedEventRecord {
    type TiebreakKey = Vec<u8>;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        norito::codec::Encode::encode(&self.event)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_encoded_vec_tiebreak_len(&self.event, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::OracleProviderStatsRecord {
    type TiebreakKey = iroha_data_model::oracle::OracleProviderKey;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.key.clone()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.key, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::OracleDispute {
    type TiebreakKey = iroha_data_model::oracle::OracleDisputeId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::OracleChangeProposal {
    type TiebreakKey = iroha_data_model::oracle::OracleChangeId;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.id
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.id, limit)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::TwitterBindingRecord {
    type TiebreakKey = iroha_crypto::Hash;
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        self.binding_digest()
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&self.binding_digest(), limit)
    }
}
impl SortableQueryOutput for iroha_data_model::oracle::DefiOracleAttestation {
    type TiebreakKey = (iroha_data_model::oracle::DefiOracleAttestationKey, u64);
    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }
    fn tiebreak_key(&self) -> Self::TiebreakKey {
        (self.key, self.oracle_slot)
    }
    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        bounded_bare_encoded_len(&(self.key, self.oracle_slot), limit)
    }
}
/// Applies sorting and pagination to the query output and wraps it into a type-erasing batching iterator.
///
/// # Errors
///
/// Returns an error if the fetch size exceeds the configured limits.
pub fn apply_query_postprocessing<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
) -> Result<ErasedQueryIterator, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let (output, _processed_items) =
        apply_query_postprocessing_with_budget(iter, selector, params, limits, None)?;
    Ok(output)
}
fn compare_sorted_query_keys<K: Ord>(
    left_key: Option<&Json>,
    left_tiebreak: &K,
    right_key: Option<&Json>,
    right_tiebreak: &K,
    order: SortOrder,
) -> core::cmp::Ordering {
    use core::cmp::Ordering::*;
    match (left_key, right_key) {
        (None, None) => left_tiebreak.cmp(right_tiebreak),
        (None, Some(_)) => Greater,
        (Some(_), None) => Less,
        (Some(left_key), Some(right_key)) => {
            let primary = match order {
                SortOrder::Asc => left_key.cmp(right_key),
                SortOrder::Desc => right_key.cmp(left_key),
            };
            if primary == Equal {
                left_tiebreak.cmp(right_tiebreak)
            } else {
                primary
            }
        }
    }
}
fn compare_sorted_query_indices<T: SortableQueryOutput>(
    left_index: usize,
    right_index: usize,
    sort_keys: &[Option<Json>],
    tiebreak_keys: &[T::TiebreakKey],
    order: SortOrder,
) -> core::cmp::Ordering {
    compare_sorted_query_keys(
        sort_keys[left_index].as_ref(),
        &tiebreak_keys[left_index],
        sort_keys[right_index].as_ref(),
        &tiebreak_keys[right_index],
        order,
    )
}
struct EphemeralSortedEntry<T: SortableQueryOutput> {
    value: T,
    sort_key: Option<Json>,
    tiebreak_key: T::TiebreakKey,
    order: SortOrder,
}
impl<T: SortableQueryOutput> PartialEq for EphemeralSortedEntry<T> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == core::cmp::Ordering::Equal
    }
}
impl<T: SortableQueryOutput> Eq for EphemeralSortedEntry<T> {}
impl<T: SortableQueryOutput> PartialOrd for EphemeralSortedEntry<T> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: SortableQueryOutput> Ord for EphemeralSortedEntry<T> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        compare_sorted_query_keys(
            self.sort_key.as_ref(),
            &self.tiebreak_key,
            other.sort_key.as_ref(),
            &other.tiebreak_key,
            self.order,
        )
    }
}
const STREAMING_SORTED_PREFIX_LIMIT: usize = 4096;
struct ScannedTransactionPage {
    values: Vec<CommittedTransaction>,
    remaining_items: Option<u64>,
    has_more: bool,
    stats: QueryExecutionStats,
    history_cursor: Option<TransactionHistoryCursor>,
}
struct TransactionReplayCheckpoint {
    history_cursor: TransactionHistoryCursor,
    remaining_items: Option<u64>,
}
fn transaction_fetch_size(params: &QueryParams, limits: QueryLimits) -> Result<NonZeroU64, Error> {
    let fetch_size = params.fetch_size.fetch_size.unwrap_or(DEFAULT_FETCH_SIZE);
    if fetch_size.get() > limits.max_fetch_size {
        return Err(Error::FetchSizeTooBig);
    }
    Ok(fetch_size)
}
fn scan_unsorted_transaction_page(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    returned_offset: u64,
    anchor: TransactionHistoryAnchor,
    history_cursor: Option<TransactionHistoryCursor>,
    known_remaining_items: Option<u64>,
    budget_items: Option<u64>,
    execution_budget: Option<QueryExecutionBudget>,
) -> Result<ScannedTransactionPage, Error> {
    let fetch_size = transaction_fetch_size(params, limits)?;
    let remaining_limit = params
        .pagination
        .limit_value()
        .map(|limit| limit.get().saturating_sub(returned_offset));
    if remaining_limit == Some(0) {
        return Err(Error::CursorDone);
    }
    let exact = limits.count_mode == QueryCountMode::Exact;
    if known_remaining_items.is_some() && !exact {
        return Err(Error::Conversion(
            "bounded transaction scan received an exact remaining count".to_owned(),
        ));
    }
    let fetch_size = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let page_capacity = remaining_limit.map_or(fetch_size, |limit| {
        usize::try_from(limit).unwrap_or(usize::MAX).min(fetch_size)
    });
    let page_capacity = known_remaining_items.map_or(page_capacity, |remaining| {
        usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(page_capacity)
    });
    let source_offset = history_cursor
        .is_none()
        .then(|| params.pagination.offset_value())
        .unwrap_or(0);
    let scan_limit = remaining_limit;
    let limit_allows_probe = remaining_limit
        .is_none_or(|remaining| remaining > u64::try_from(page_capacity).unwrap_or(u64::MAX));
    let exact_full_scan = exact && known_remaining_items.is_none();
    let mut matched = 0_u64;
    let processed_items = Cell::new(0_u64);
    let processed_bytes = Cell::new(0_u64);
    let mut values = Vec::with_capacity(page_capacity.min(1024));
    let mut has_more = false;
    let mut next_history_cursor = None;
    visit_committed_transactions(
        state,
        filter,
        anchor,
        history_cursor,
        |projection_work| {
            let next_items = processed_items.get().saturating_add(projection_work);
            processed_items.set(next_items);
            if budget_items.is_some_and(|budget| next_items > budget) {
                return Err(Error::GasBudgetExceeded);
            }
            if let Some(budget) = execution_budget {
                budget.ensure(next_items, processed_bytes.get())?;
            }
            Ok(())
        },
        |transaction, matches, cursor_after| {
            let mut current_stats = QueryExecutionStats {
                processed_items: processed_items.get(),
                processed_bytes: processed_bytes.get(),
            };
            current_stats.record_skipped_value(&transaction, execution_budget)?;
            processed_bytes.set(current_stats.processed_bytes);
            if !matches {
                return Ok(ControlFlow::Continue(()));
            }
            let position = matched;
            matched = matched.saturating_add(1);
            let Some(after_offset) = position.checked_sub(source_offset) else {
                return Ok(ControlFlow::Continue(()));
            };
            if scan_limit.is_some_and(|limit| after_offset >= limit) {
                // Exact mode continues to validate every selected carrier even after
                // the requested pagination window is fully counted.
                return Ok(if exact_full_scan {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                });
            }
            if values.len() < page_capacity {
                values.push(transaction);
                if values.len() == page_capacity {
                    next_history_cursor = Some(cursor_after);
                }
                if values.len() == page_capacity
                    && (known_remaining_items.is_some()
                        || (!exact_full_scan && !limit_allows_probe))
                {
                    return Ok(ControlFlow::Break(()));
                }
                return Ok(ControlFlow::Continue(()));
            }
            if !exact_full_scan {
                has_more = true;
                return Ok(ControlFlow::Break(()));
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    let stats = QueryExecutionStats {
        processed_items: processed_items.get(),
        processed_bytes: processed_bytes.get(),
    };
    if let Some(known_remaining_items) = known_remaining_items {
        let returned = u64::try_from(values.len()).unwrap_or(u64::MAX);
        let expected = known_remaining_items
            .min(scan_limit.unwrap_or(u64::MAX))
            .min(u64::try_from(fetch_size).unwrap_or(u64::MAX));
        if returned != expected {
            return Err(Error::Expired);
        }
        let remaining_items = known_remaining_items.saturating_sub(returned);
        has_more = remaining_items > 0;
        Ok(ScannedTransactionPage {
            values,
            remaining_items: Some(remaining_items),
            has_more,
            stats,
            history_cursor: next_history_cursor,
        })
    } else if exact {
        let total_after_pagination = matched
            .saturating_sub(source_offset)
            .min(scan_limit.unwrap_or(u64::MAX));
        let returned = u64::try_from(values.len()).unwrap_or(u64::MAX);
        let remaining_items = total_after_pagination.saturating_sub(returned);
        has_more = remaining_items > 0;
        Ok(ScannedTransactionPage {
            values,
            remaining_items: Some(remaining_items),
            has_more,
            stats,
            history_cursor: next_history_cursor,
        })
    } else {
        Ok(ScannedTransactionPage {
            values,
            remaining_items: None,
            has_more,
            stats,
            history_cursor: next_history_cursor,
        })
    }
}
fn transaction_sorted_prefix_keep(
    params: &QueryParams,
    limits: QueryLimits,
    returned_offset: u64,
) -> Result<usize, Error> {
    let fetch_size = transaction_fetch_size(params, limits)?;
    let remaining_limit = params
        .pagination
        .limit_value()
        .map(|limit| limit.get().saturating_sub(returned_offset));
    if remaining_limit == Some(0) {
        return Err(Error::CursorDone);
    }
    let take = remaining_limit.map_or(fetch_size.get(), |limit| limit.min(fetch_size.get()));
    let keep = params
        .pagination
        .offset_value()
        .saturating_add(returned_offset)
        .saturating_add(take);
    Ok(usize::try_from(keep).unwrap_or(usize::MAX))
}
#[allow(clippy::too_many_arguments)]
fn collect_sorted_transaction_prefix(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    key: &Name,
    order: SortOrder,
    keep: usize,
    anchor: TransactionHistoryAnchor,
    budget_items: Option<u64>,
    execution_budget: Option<QueryExecutionBudget>,
) -> Result<(Vec<CommittedTransaction>, u64, QueryExecutionStats), Error> {
    if keep > STREAMING_SORTED_PREFIX_LIMIT {
        return Err(Error::GasBudgetExceeded);
    }
    let mut heap = BinaryHeap::new();
    heap.try_reserve(keep).map_err(|_| Error::CapacityLimit)?;
    let mut matched = 0_u64;
    let processed_items = Cell::new(0_u64);
    let processed_bytes = Cell::new(0_u64);
    visit_committed_transactions(
        state,
        filter,
        anchor,
        None,
        |projection_work| {
            let next_items = processed_items.get().saturating_add(projection_work);
            processed_items.set(next_items);
            if budget_items.is_some_and(|budget| next_items > budget) {
                return Err(Error::GasBudgetExceeded);
            }
            if let Some(budget) = execution_budget {
                budget.ensure(next_items, processed_bytes.get())?;
            }
            Ok(())
        },
        |value, matches, _| {
            let mut current_stats = QueryExecutionStats {
                processed_items: processed_items.get(),
                processed_bytes: processed_bytes.get(),
            };
            current_stats.record_skipped_value(&value, execution_budget)?;
            if !matches {
                processed_bytes.set(current_stats.processed_bytes);
                return Ok(ControlFlow::Continue(()));
            }
            matched = matched.saturating_add(1);
            if keep == 0 {
                processed_bytes.set(current_stats.processed_bytes);
                return Ok(ControlFlow::Continue(()));
            }
            let sort_key = value.get_metadata_sorting_key(key);
            if let Some(sort_key) = sort_key {
                current_stats.record_skipped_value(sort_key, execution_budget)?;
            }
            let tiebreak_key =
                materialize_admitted_tiebreak_key(&value, &mut current_stats, execution_budget)?;
            processed_bytes.set(current_stats.processed_bytes);
            let entry = EphemeralSortedEntry {
                sort_key: sort_key.cloned(),
                tiebreak_key,
                value,
                order,
            };
            if heap.len() < keep {
                heap.push(entry);
            } else if heap
                .peek()
                .is_some_and(|worst| entry.cmp(worst) == core::cmp::Ordering::Less)
            {
                let _ = heap.pop();
                heap.push(entry);
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    let stats = QueryExecutionStats {
        processed_items: processed_items.get(),
        processed_bytes: processed_bytes.get(),
    };
    let mut entries = heap.into_vec();
    entries.sort_unstable();
    Ok((
        entries.into_iter().map(|entry| entry.value).collect(),
        matched,
        stats,
    ))
}
fn scan_sorted_transaction_page(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    returned_offset: u64,
    anchor: TransactionHistoryAnchor,
    budget_items: Option<u64>,
    execution_budget: Option<QueryExecutionBudget>,
) -> Result<ScannedTransactionPage, Error> {
    let keep = transaction_sorted_prefix_keep(params, limits, returned_offset)?;
    let key = params
        .sorting
        .sort_by_metadata_key
        .as_ref()
        .ok_or_else(|| Error::Conversion("sorted transaction scan has no metadata key".into()))?;
    let order = params.sorting.order.unwrap_or(SortOrder::Asc);
    let (entries, matched, stats) = collect_sorted_transaction_prefix(
        state,
        filter,
        key,
        order,
        keep,
        anchor,
        budget_items,
        execution_budget,
    )?;
    let offset = params
        .pagination
        .offset_value()
        .saturating_add(returned_offset);
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let values = entries.into_iter().skip(offset).collect::<Vec<_>>();
    let total_after_pagination = matched
        .saturating_sub(params.pagination.offset_value())
        .min(
            params
                .pagination
                .limit_value()
                .map_or(u64::MAX, NonZeroU64::get),
        );
    let returned = returned_offset.saturating_add(u64::try_from(values.len()).unwrap_or(u64::MAX));
    let remaining_items = total_after_pagination.saturating_sub(returned);
    let exact = limits.count_mode == QueryCountMode::Exact;
    Ok(ScannedTransactionPage {
        values,
        remaining_items: exact.then_some(remaining_items),
        has_more: remaining_items > 0,
        stats,
        history_cursor: None,
    })
}
fn materialize_sorted_transaction_window(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    params: &QueryParams,
    anchor: TransactionHistoryAnchor,
    budget_items: Option<u64>,
) -> Result<Vec<CommittedTransaction>, Error> {
    let limit = params
        .pagination
        .limit_value()
        .ok_or(Error::GasBudgetExceeded)?;
    let offset = params.pagination.offset_value();
    let keep = offset.saturating_add(limit.get());
    let keep = usize::try_from(keep).map_err(|_| Error::GasBudgetExceeded)?;
    let key = params
        .sorting
        .sort_by_metadata_key
        .as_ref()
        .ok_or_else(|| Error::Conversion("sorted transaction scan has no metadata key".into()))?;
    let order = params.sorting.order.unwrap_or(SortOrder::Asc);
    let (prefix, _, _) = collect_sorted_transaction_prefix(
        state,
        filter,
        key,
        order,
        keep,
        anchor,
        budget_items,
        None,
    )?;
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let limit = usize::try_from(limit.get()).unwrap_or(usize::MAX);
    Ok(prefix.into_iter().skip(offset).take(limit).collect())
}
fn project_transaction_page(
    values: Vec<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    fetch_size: NonZeroU64,
) -> Result<QueryOutputBatchBoxTuple, Error> {
    let mut iter = ErasedQueryIterator::new(values.into_iter(), selector, fetch_size);
    iter.next_batch(0).map(|(batch, _)| batch)
}
fn prepare_materialized_transaction_start(
    values: Vec<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    fetch_size: NonZeroU64,
    count_mode: QueryCountMode,
) -> Result<PreparedQueryStart, Error> {
    let fetch_size_usize = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let mut values = values.into_iter();
    let first_values = values.by_ref().take(fetch_size_usize).collect::<Vec<_>>();
    let first_len = first_values.len();
    let deferred_values = values.collect::<Vec<_>>();
    let remaining = u64::try_from(deferred_values.len()).unwrap_or(u64::MAX);
    let first_batch = project_transaction_page(first_values, selector.clone(), fetch_size)?;
    let reported_remaining = (count_mode == QueryCountMode::Exact).then_some(remaining);
    if deferred_values.is_empty() {
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: reported_remaining,
            deferred_continuation: None,
        });
    }
    let first_cursor =
        NonZeroU64::new(u64::try_from(first_len).unwrap_or(u64::MAX)).ok_or_else(|| {
            Error::Conversion("materialized transaction window has an empty first page".to_owned())
        })?;
    let deferred_continuation = DeferredQueryContinuation::new(
        first_cursor,
        reported_remaining,
        move || match count_mode {
            QueryCountMode::Exact => ErasedQueryIterator::new_with_cursor(
                deferred_values.into_iter(),
                selector,
                fetch_size,
                first_cursor.get(),
            ),
            QueryCountMode::Bounded => ErasedQueryIterator::new_streaming_with_cursor(
                deferred_values.into_iter(),
                selector,
                fetch_size,
                first_cursor.get(),
            ),
        },
    );
    Ok(PreparedQueryStart {
        first_batch,
        remaining_items: reported_remaining,
        deferred_continuation: Some(deferred_continuation),
    })
}
fn validate_transaction_sorted_materialization_budget(
    params: &QueryParams,
    limits: QueryLimits,
) -> Result<(), Error> {
    let _ = transaction_fetch_size(params, limits)?;
    if params.sorting.sort_by_metadata_key.is_none() {
        return Ok(());
    }
    // Sorting requires a global scan. Require a finite, bounded prefix so a
    // client cannot turn the transaction query into history-sized retained
    // materialization. `GasBudgetExceeded` is also the public materialization-
    // budget error.
    let Some(limit) = params.pagination.limit_value() else {
        return Err(Error::GasBudgetExceeded);
    };
    let keep = params.pagination.offset_value().saturating_add(limit.get());
    if !usize::try_from(keep).is_ok_and(|keep| keep <= STREAMING_SORTED_PREFIX_LIMIT) {
        return Err(Error::GasBudgetExceeded);
    }
    Ok(())
}
fn scan_transaction_page(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    returned_offset: u64,
    anchor: TransactionHistoryAnchor,
    history_cursor: Option<TransactionHistoryCursor>,
    known_remaining_items: Option<u64>,
    budget_items: Option<u64>,
    execution_budget: Option<QueryExecutionBudget>,
) -> Result<ScannedTransactionPage, Error> {
    if params.sorting.sort_by_metadata_key.is_some() {
        if history_cursor.is_some() || known_remaining_items.is_some() {
            return Err(Error::Conversion(
                "sorted transaction scans do not accept history cursors".to_owned(),
            ));
        }
        scan_sorted_transaction_page(
            state,
            filter,
            params,
            limits,
            returned_offset,
            anchor,
            budget_items,
            execution_budget,
        )
    } else {
        scan_unsorted_transaction_page(
            state,
            filter,
            params,
            limits,
            returned_offset,
            anchor,
            history_cursor,
            known_remaining_items,
            budget_items,
            execution_budget,
        )
    }
}
#[allow(clippy::too_many_arguments)]
fn try_handle_find_transactions_stored(
    state: &impl StateReadOnly,
    filter: CompoundPredicate<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    live_query_store: &LiveQueryStoreHandle,
    authority: &AccountId,
    gas_budget: Option<u64>,
    replay_state: Option<Weak<State>>,
) -> Result<QueryOutput, Error> {
    validate_transaction_sorted_materialization_budget(params, limits)?;
    let fixed_anchor = TransactionHistoryAnchor::capture(state);
    let fetch_size = transaction_fetch_size(params, limits)?;
    if params.sorting.sort_by_metadata_key.is_some() {
        let values = materialize_sorted_transaction_window(
            state,
            &filter,
            params,
            fixed_anchor,
            gas_budget,
        )?;
        let continuation_required =
            values.len() > usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
        if continuation_required && replay_state.is_none() {
            return Err(Error::Conversion(
                "FindTransactions continuation requires replay-capable stored query state"
                    .to_owned(),
            ));
        }
        let prepared = prepare_materialized_transaction_start(
            values,
            selector,
            fetch_size,
            limits.count_mode,
        )?;
        return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
    }
    let page = scan_transaction_page(
        state,
        &filter,
        params,
        limits,
        0,
        fixed_anchor,
        None,
        None,
        gas_budget,
        None,
    )?;
    let page_len = page.values.len();
    let first_batch = project_transaction_page(page.values, selector.clone(), fetch_size)?;
    let continuation_required = page.has_more;
    if !continuation_required {
        return live_query_store.handle_iter_start_prepared(
            PreparedQueryStart {
                first_batch,
                remaining_items: page.remaining_items,
                deferred_continuation: None,
            },
            authority,
            gas_budget,
        );
    }
    let Some(replay_state) = replay_state else {
        return Err(Error::Conversion(
            "FindTransactions continuation requires replay-capable stored query state".to_owned(),
        ));
    };
    let history_cursor = page.history_cursor.ok_or_else(|| {
        Error::Conversion("transaction continuation omitted its history checkpoint".to_owned())
    })?;
    let first_cursor =
        NonZeroU64::new(u64::try_from(page_len).unwrap_or(u64::MAX)).ok_or_else(|| {
            Error::Conversion("transaction continuation has an empty first page".to_owned())
        })?;
    let params_for_replay = params.clone();
    let filter_for_replay = filter.clone();
    let selector_for_replay = selector;
    let checkpoint = Arc::new(Mutex::new(TransactionReplayCheckpoint {
        history_cursor,
        remaining_items: page.remaining_items,
    }));
    let make_next_page = Arc::new(move |cursor: u64, gas_budget: Option<u64>| {
        let state = replay_state.upgrade().ok_or(Error::Expired)?;
        let view = state.query_view();
        let mut checkpoint = checkpoint.lock().map_err(|_| {
            Error::Conversion("transaction replay checkpoint lock is poisoned".to_owned())
        })?;
        let page = scan_transaction_page(
            &view,
            &filter_for_replay,
            &params_for_replay,
            limits,
            cursor,
            fixed_anchor,
            Some(checkpoint.history_cursor),
            checkpoint.remaining_items,
            gas_budget,
            None,
        )?;
        let page_len = u64::try_from(page.values.len()).unwrap_or(u64::MAX);
        let batch = project_transaction_page(page.values, selector_for_replay.clone(), fetch_size)?;
        let next_cursor = if page.has_more {
            if page_len == 0 {
                return Err(Error::Conversion(
                    "transaction continuation made no progress".to_owned(),
                ));
            }
            Some(
                cursor
                    .checked_add(page_len)
                    .and_then(NonZeroU64::new)
                    .ok_or_else(|| {
                        Error::Conversion("transaction continuation cursor overflowed".to_owned())
                    })?,
            )
        } else {
            None
        };
        if page.has_more {
            checkpoint.history_cursor = page.history_cursor.ok_or_else(|| {
                Error::Conversion(
                    "transaction continuation omitted its next history checkpoint".to_owned(),
                )
            })?;
        }
        checkpoint.remaining_items = page.remaining_items;
        Ok((batch, page.remaining_items, next_cursor))
    });
    let paged_continuation = if let Some(remaining_items) = page.remaining_items {
        let make_next_page = Arc::clone(&make_next_page);
        PagedQueryContinuation::new_counted_budgeted(
            first_cursor,
            remaining_items,
            move |cursor, gas_budget| {
                let (batch, remaining_items, next_cursor) = make_next_page(cursor, gas_budget)?;
                let remaining_items = remaining_items.ok_or_else(|| {
                    Error::Conversion(
                        "exact transaction page omitted its remaining count".to_owned(),
                    )
                })?;
                Ok((batch, remaining_items, next_cursor))
            },
        )
    } else {
        let make_next_page = Arc::clone(&make_next_page);
        PagedQueryContinuation::new_budgeted(first_cursor, move |cursor, gas_budget| {
            let (batch, _, next_cursor) = make_next_page(cursor, gas_budget)?;
            Ok((batch, next_cursor))
        })
    };
    live_query_store.handle_iter_start_paged_prepared(
        PreparedPagedQueryStart {
            first_batch,
            paged_continuation: Some(paged_continuation),
        },
        authority,
        gas_budget,
    )
}
fn try_handle_find_transactions_ephemeral(
    state: &impl StateReadOnly,
    filter: &CompoundPredicate<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    budget: Option<QueryExecutionBudget>,
) -> Result<(QueryOutput, QueryExecutionStats), Error> {
    if limits.canonical_output_limits.is_some() {
        return Err(Error::Conversion(
            "canonical fanout rejects `FindTransactions` before source execution because a carrier materializes transaction rows before per-row admission"
                .to_owned(),
        ));
    }
    validate_transaction_sorted_materialization_budget(params, limits)?;
    let page = scan_transaction_page(
        state,
        filter,
        params,
        limits,
        0,
        TransactionHistoryAnchor::capture(state),
        None,
        None,
        budget.map(QueryExecutionBudget::max_items),
        budget,
    )?;
    let batch = project_transaction_page(
        page.values,
        selector,
        transaction_fetch_size(params, limits)?,
    )?;
    let output = match page.remaining_items {
        Some(remaining_items) => QueryOutput::new(batch, remaining_items, None),
        None => QueryOutput::new_bounded(batch, page.has_more, None),
    };
    Ok((output, page.stats))
}
#[allow(clippy::too_many_arguments)]
fn handle_find_transactions_stored(
    state: &impl StateReadOnly,
    filter: CompoundPredicate<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    live_query_store: &LiveQueryStoreHandle,
    authority: &AccountId,
    gas_budget: Option<u64>,
    replay_state: Option<Weak<State>>,
) -> Result<QueryOutput, Error> {
    try_handle_find_transactions_stored(
        state,
        filter,
        selector,
        params,
        limits,
        live_query_store,
        authority,
        gas_budget,
        replay_state,
    )
}
fn handle_find_transactions_ephemeral(
    state: &impl StateReadOnly,
    filter: CompoundPredicate<CommittedTransaction>,
    selector: SelectorTuple<CommittedTransaction>,
    params: &QueryParams,
    limits: QueryLimits,
    budget: Option<QueryExecutionBudget>,
) -> Result<(QueryOutput, QueryExecutionStats), Error> {
    try_handle_find_transactions_ephemeral(state, &filter, selector, params, limits, budget)
}
fn collect_ephemeral_sorted_prefix<I>(
    iter: I,
    key: &Name,
    order: SortOrder,
    keep: usize,
    budget: Option<QueryExecutionBudget>,
    stats: &mut QueryExecutionStats,
) -> Result<(Vec<I::Item>, u64), Error>
where
    I: Iterator,
    I::Item: SortableQueryOutput + NoritoSerialize,
{
    let mut count = 0_u64;
    if keep == 0 {
        for value in iter {
            count = count.saturating_add(1);
            stats.record_item(&value, budget)?;
        }
        return Ok((Vec::new(), count));
    }
    let (mut heap, _) = ordinary_iterable::ExactTopK::new(keep, u64::MAX)?;
    for value in iter {
        count = count.saturating_add(1);
        stats.record_item(&value, budget)?;
        let sort_key = value.get_metadata_sorting_key(key);
        if let Some(sort_key) = sort_key {
            stats.record_skipped_value(sort_key, budget)?;
        }
        let sort_key = sort_key.cloned();
        let tiebreak_key = materialize_admitted_tiebreak_key(&value, stats, budget)?;
        let entry = EphemeralSortedEntry {
            sort_key,
            tiebreak_key,
            value,
            order,
        };
        let _ = heap.retain_smallest(entry);
    }
    Ok((heap.into_sorted().map(|entry| entry.value).collect(), count))
}
fn prepare_ordinary_stored_sorted_start<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
) -> Result<PreparedQueryStart, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let key = params
        .sorting
        .sort_by_metadata_key
        .as_ref()
        .ok_or_else(|| Error::Conversion("missing stored sort key".to_owned()))?;
    let requested = params.pagination.limit_value().ok_or_else(|| {
        Error::Conversion(
            "ordinary stored sorted query requires an explicit bounded limit".to_owned(),
        )
    })?;
    let offset =
        usize::try_from(params.pagination.offset_value()).map_err(|_| Error::CapacityLimit)?;
    let requested = usize::try_from(requested.get()).map_err(|_| Error::CapacityLimit)?;
    let keep = offset.checked_add(requested).ok_or(Error::CapacityLimit)?;
    let fetch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    let fetch_size_usize = usize::try_from(fetch_size.get()).map_err(|_| Error::CapacityLimit)?;
    let order = params.sorting.order.unwrap_or(SortOrder::Asc);
    let budget = limits
        .ordinary_execution_limits
        .map(OrdinaryQueryExecutionLimits::execution_budget);
    let mut stats = QueryExecutionStats::default();
    let (values, count) =
        collect_ephemeral_sorted_prefix(iter, key, order, keep, budget, &mut stats)?;
    debug_assert_eq!(stats.processed_items(), count);
    let available = usize::try_from(count)
        .unwrap_or(usize::MAX)
        .saturating_sub(offset)
        .min(requested);
    let first_len = available.min(fetch_size_usize);
    let mut requested_values = values.into_iter().skip(offset).take(available);
    let mut first_values = Vec::new();
    first_values
        .try_reserve_exact(first_len)
        .map_err(|_| Error::CapacityLimit)?;
    first_values.extend(requested_values.by_ref().take(first_len));
    let mut deferred_values = Vec::new();
    deferred_values
        .try_reserve_exact(available.saturating_sub(first_len))
        .map_err(|_| Error::CapacityLimit)?;
    deferred_values.extend(requested_values);
    let selector_for_deferred = selector.clone();
    let mut batch_iter = ErasedQueryIterator::new(first_values.into_iter(), selector, fetch_size);
    let (first_batch, _next) = batch_iter.next_batch(0)?;
    let remaining_items = u64::try_from(deferred_values.len()).map_err(|_| Error::CapacityLimit)?;
    if deferred_values.is_empty() {
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: Some(0),
            deferred_continuation: None,
        });
    }
    let first_cursor = NonZeroU64::new(u64::try_from(first_len).map_err(|_| Error::CapacityLimit)?)
        .ok_or(Error::CapacityLimit)?;
    let deferred_continuation =
        DeferredQueryContinuation::new(first_cursor, Some(remaining_items), move || {
            ErasedQueryIterator::new_streaming_with_cursor(
                deferred_values.into_iter(),
                selector_for_deferred,
                fetch_size,
                first_cursor.get(),
            )
        });
    Ok(PreparedQueryStart {
        first_batch,
        remaining_items: Some(remaining_items),
        deferred_continuation: Some(deferred_continuation),
    })
}
#[derive(Debug, Clone)]
struct StoredSortedFastStartParams {
    key: Name,
    order: SortOrder,
    fetch_size: NonZeroU64,
    offset: usize,
    offset_u64: u64,
    limit: usize,
    keep: usize,
}
fn stored_sorted_fast_start_params(
    params: &QueryParams,
    limits: QueryLimits,
) -> Result<Option<StoredSortedFastStartParams>, Error> {
    let fetch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    if fetch_size.get() > limits.max_fetch_size {
        return Err(Error::FetchSizeTooBig);
    }
    let Some(key) = params.sorting.sort_by_metadata_key.clone() else {
        return Ok(None);
    };
    let offset_u64 = params.pagination.offset_value();
    let offset = usize::try_from(offset_u64).unwrap_or(usize::MAX);
    let limit = params.pagination.limit_value().map_or(usize::MAX, |limit| {
        usize::try_from(limit.get()).unwrap_or(usize::MAX)
    });
    let fetch_size_usize = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let keep = offset.saturating_add(limit.min(fetch_size_usize));
    if keep > STREAMING_SORTED_PREFIX_LIMIT {
        return Ok(None);
    }
    Ok(Some(StoredSortedFastStartParams {
        key,
        order: params.sorting.order.unwrap_or(SortOrder::Asc),
        fetch_size,
        offset,
        offset_u64,
        limit,
        keep,
    }))
}
fn prepare_stored_sorted_start<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    fast: StoredSortedFastStartParams,
    budget_items: Option<u64>,
) -> Result<PreparedQueryStart, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let StoredSortedFastStartParams {
        key,
        order,
        fetch_size,
        offset,
        offset_u64,
        limit,
        keep,
    } = fast;
    let mut count = 0_u64;
    let mut overflow_values = Vec::new();
    let (mut heap, _) = ordinary_iterable::ExactTopK::new(keep, u64::MAX)?;
    for value in iter {
        count = count.saturating_add(1);
        if budget_items.is_some_and(|limit| count > limit) {
            return Err(Error::GasBudgetExceeded);
        }
        if keep == 0 {
            overflow_values.push(value);
            continue;
        }
        let entry = EphemeralSortedEntry {
            sort_key: value.get_metadata_sorting_key(&key).cloned(),
            tiebreak_key: value.tiebreak_key(),
            value,
            order,
        };
        if let Some(dropped) = heap.retain_smallest(entry) {
            overflow_values.push(dropped.value);
        }
    }
    let total_after_pagination = usize::try_from(count)
        .unwrap_or(usize::MAX)
        .saturating_sub(offset)
        .min(limit);
    let batch_len =
        total_after_pagination.min(usize::try_from(fetch_size.get()).unwrap_or(usize::MAX));
    let mut first_batch_values = Vec::with_capacity(batch_len);
    let mut deferred_raw_values = Vec::with_capacity(overflow_values.len().saturating_add(offset));
    for (index, entry) in heap.into_sorted().enumerate() {
        if index < offset {
            deferred_raw_values.push(entry.value);
        } else if first_batch_values.len() < batch_len {
            first_batch_values.push(entry.value);
        } else {
            deferred_raw_values.push(entry.value);
        }
    }
    deferred_raw_values.append(&mut overflow_values);
    let selector_for_deferred = selector.clone();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, fetch_size);
    let (first_batch, _next) = batch_iter.next_batch(0)?;
    let remaining_items =
        u64::try_from(total_after_pagination.saturating_sub(batch_len)).unwrap_or(u64::MAX);
    if remaining_items == 0 {
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: Some(remaining_items),
            deferred_continuation: None,
        });
    }
    let first_cursor = NonZeroU64::new(u64::try_from(batch_len).unwrap_or(u64::MAX))
        .expect("non-empty first batch is required for continuation");
    let continuation_limit =
        NonZeroU64::new(remaining_items).expect("continuation limit must be non-zero");
    let deferred_continuation =
        DeferredQueryContinuation::new(first_cursor, Some(remaining_items), move || {
            let mut values = Vec::with_capacity(deferred_raw_values.len());
            let mut sort_keys = Vec::with_capacity(deferred_raw_values.len());
            let mut tiebreak_keys = Vec::with_capacity(deferred_raw_values.len());
            for value in deferred_raw_values {
                sort_keys.push(value.get_metadata_sorting_key(&key).cloned());
                tiebreak_keys.push(value.tiebreak_key());
                values.push(Some(value));
            }
            let pagination = iroha_data_model::query::parameters::Pagination {
                offset: offset_u64,
                limit: Some(continuation_limit),
            };
            ErasedQueryIterator::new_with_cursor(
                IncrementalSortedValues::new(
                    values,
                    sort_keys,
                    tiebreak_keys,
                    pagination,
                    fetch_size,
                    order,
                ),
                selector_for_deferred,
                fetch_size,
                first_cursor.get(),
            )
        });
    Ok(PreparedQueryStart {
        first_batch,
        remaining_items: Some(remaining_items),
        deferred_continuation: Some(deferred_continuation),
    })
}
fn prepare_stored_unsorted_bounded_start<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
) -> Result<PreparedQueryStart, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let fetch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    if fetch_size.get() > limits.max_fetch_size {
        return Err(Error::FetchSizeTooBig);
    }
    let offset = params.pagination.offset_value();
    let limit = params.pagination.limit_value().map(|limit| limit.get());
    let fetch_size_usize = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let first_take = limit.map_or(fetch_size.get(), |limit| limit.min(fetch_size.get()));
    let first_take = usize::try_from(first_take).map_err(|_| Error::CapacityLimit)?;
    let budget = limits
        .ordinary_execution_limits
        .map(OrdinaryQueryExecutionLimits::execution_budget);
    let mut stats = QueryExecutionStats::default();
    let mut iter = iter;
    let mut skipped = 0_u64;
    while skipped < offset {
        let Some(value) = iter.next() else {
            break;
        };
        stats.record_skipped_value(&value, budget)?;
        skipped = skipped.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
    }
    let mut first_batch_values = Vec::new();
    first_batch_values
        .try_reserve_exact(first_take.min(fetch_size_usize))
        .map_err(|_| Error::CapacityLimit)?;
    while first_batch_values.len() < first_take {
        let Some(value) = iter.next() else {
            break;
        };
        stats.record_item(&value, budget)?;
        first_batch_values.push(value);
    }
    let batch_len = first_batch_values.len();
    let batch_len_u64 = u64::try_from(batch_len).map_err(|_| Error::CapacityLimit)?;
    let remaining_limit = limit
        .map(|limit| limit.checked_sub(batch_len_u64).ok_or(Error::CapacityLimit))
        .transpose()?;
    if remaining_limit == Some(0) {
        drop(iter);
        let mut batch_iter =
            ErasedQueryIterator::new(first_batch_values.into_iter(), selector, fetch_size);
        let (first_batch, _next) = batch_iter.next_batch(0)?;
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: None,
            deferred_continuation: None,
        });
    }
    let requested_tail = remaining_limit.unwrap_or(u64::MAX);
    let configured_retained_items = limits.ordinary_execution_limits.map_or(
        u64::try_from(MAX_STORED_QUERY_RETAINED_ITEMS).unwrap_or(u64::MAX),
        |ordinary| ordinary.max_cursor_retained_items(),
    );
    let retained_item_limit = requested_tail.min(configured_retained_items);
    let retained_item_limit =
        usize::try_from(retained_item_limit).map_err(|_| Error::CapacityLimit)?;
    let must_detect_item_overflow =
        requested_tail > u64::try_from(retained_item_limit).map_err(|_| Error::CapacityLimit)?;
    let configured_retained_bytes = limits
        .ordinary_execution_limits
        .map_or(MAX_STORED_QUERY_RETAINED_BYTES, |ordinary| {
            ordinary.max_cursor_value_bytes()
        });
    let mut deferred_values = Vec::new();
    deferred_values
        .try_reserve_exact(retained_item_limit)
        .map_err(|_| Error::CapacityLimit)?;
    let mut retained_bytes = 0_u64;
    while deferred_values.len() < retained_item_limit {
        let Some(value) = iter.next() else {
            break;
        };
        stats.record_item(&value, budget)?;
        let remaining_bytes = configured_retained_bytes
            .checked_sub(retained_bytes)
            .ok_or(Error::CapacityLimit)?;
        let value_bytes = match bounded_bare_encoded_len(&value, remaining_bytes) {
            Ok(bytes) => bytes,
            Err(Error::GasBudgetExceeded) => return Err(Error::CapacityLimit),
            Err(error) => return Err(error),
        };
        retained_bytes = retained_bytes
            .checked_add(value_bytes)
            .ok_or(Error::CapacityLimit)?;
        deferred_values.push(value);
    }
    if must_detect_item_overflow && let Some(value) = iter.next() {
        stats.record_item(&value, budget)?;
        return Err(Error::CapacityLimit);
    }
    drop(iter);
    let selector_for_deferred = selector.clone();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, fetch_size);
    let (first_batch, _next) = batch_iter.next_batch(0)?;
    if deferred_values.is_empty() {
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: None,
            deferred_continuation: None,
        });
    }
    let first_cursor = NonZeroU64::new(batch_len_u64)
        .expect("stored bounded continuation requires a non-empty first batch");
    let deferred_continuation = DeferredQueryContinuation::new(first_cursor, None, move || {
        ErasedQueryIterator::new_streaming_with_cursor(
            deferred_values.into_iter(),
            selector_for_deferred,
            fetch_size,
            first_cursor.get(),
        )
    });
    Ok(PreparedQueryStart {
        first_batch,
        remaining_items: None,
        deferred_continuation: Some(deferred_continuation),
    })
}
#[cfg(test)]
fn collect_unsorted_bounded_page<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    returned_offset: u64,
) -> Result<(QueryOutputBatchBoxTuple, usize, bool), Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let fetch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    if fetch_size.get() > limits.max_fetch_size {
        return Err(Error::FetchSizeTooBig);
    }
    let remaining_limit = params
        .pagination
        .limit_value()
        .map(|limit| limit.get().saturating_sub(returned_offset));
    if remaining_limit == Some(0) {
        return Err(Error::CursorDone);
    }
    let source_offset = params
        .pagination
        .offset_value()
        .saturating_add(returned_offset);
    let source_offset = usize::try_from(source_offset).unwrap_or(usize::MAX);
    let fetch_size_usize = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let first_take = remaining_limit.map_or(fetch_size_usize, |limit| {
        usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(fetch_size_usize)
    });
    let mut iter = iter.skip(source_offset).peekable();
    let first_batch_values: Vec<_> = iter.by_ref().take(first_take).collect();
    let batch_len = first_batch_values.len();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, fetch_size);
    let (first_batch, _next) = batch_iter.next_batch(0)?;
    let batch_len_u64 = u64::try_from(batch_len).unwrap_or(u64::MAX);
    let limit_allows_more = remaining_limit != Some(batch_len_u64);
    let has_more = batch_len > 0 && limit_allows_more && iter.peek().is_some();
    Ok((first_batch, batch_len, has_more))
}
#[cfg(test)]
fn prepare_stored_unsorted_bounded_replay_start<I, Q>(
    iter: I,
    query: Q,
    predicate: CompoundPredicate<I::Item>,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    replay_state: Weak<State>,
) -> Result<PreparedPagedQueryStart, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
    Q: ValidQuery<Item = I::Item> + Clone + Send + Sync + 'static,
{
    let (first_batch, batch_len, has_more) =
        collect_unsorted_bounded_page(iter, selector.clone(), params, limits, 0)?;
    if !has_more {
        return Ok(PreparedPagedQueryStart {
            first_batch,
            paged_continuation: None,
        });
    }
    let first_cursor = NonZeroU64::new(u64::try_from(batch_len).unwrap_or(u64::MAX))
        .expect("stored bounded continuation requires a non-empty first batch");
    let params_for_replay = params.clone();
    let continuation = PagedQueryContinuation::new(first_cursor, move |cursor| {
        let state = replay_state.upgrade().ok_or(Error::Expired)?;
        let view = state.query_view();
        let iter = ValidQuery::execute(query.clone(), predicate.clone(), &view)?;
        let (batch, batch_len, has_more) = collect_unsorted_bounded_page(
            iter,
            selector.clone(),
            &params_for_replay,
            limits,
            cursor,
        )?;
        let next_cursor = has_more.then(|| {
            NonZeroU64::new(cursor.saturating_add(u64::try_from(batch_len).unwrap_or(u64::MAX)))
                .expect("cursor remains non-zero after a non-empty page")
        });
        Ok((batch, next_cursor))
    });
    Ok(PreparedPagedQueryStart {
        first_batch,
        paged_continuation: Some(continuation),
    })
}
fn handle_iter_start_stored<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    live_query_store: &LiveQueryStoreHandle,
    authority: &AccountId,
    gas_budget: Option<u64>,
) -> Result<QueryOutput, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    if params.sorting.sort_by_metadata_key.is_some() {
        if limits.ordinary_execution_limits.is_some() {
            let prepared = prepare_ordinary_stored_sorted_start(iter, selector, params, limits)?;
            return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
        }
        if let Some(fast) = stored_sorted_fast_start_params(params, limits)? {
            let prepared = prepare_stored_sorted_start(iter, selector, fast, None)?;
            return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
        }
    } else if limits.count_mode == QueryCountMode::Bounded {
        let prepared = prepare_stored_unsorted_bounded_start(iter, selector, params, limits)?;
        return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
    }
    let server_execution_budget = limits
        .ordinary_execution_limits
        .map(OrdinaryQueryExecutionLimits::execution_budget);
    let (batched, _) = apply_query_postprocessing_with_budget(
        iter,
        selector,
        params,
        limits,
        server_execution_budget,
    )?;
    live_query_store.handle_iter_start(batched, authority, gas_budget)
}
#[allow(clippy::too_many_arguments)]
fn handle_iter_start_stored_replayable<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    live_query_store: &LiveQueryStoreHandle,
    authority: &AccountId,
    gas_budget: Option<u64>,
    _replay_state: Option<Weak<State>>,
) -> Result<QueryOutput, Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    // A live `State` handle is not an immutable query snapshot: replaying a
    // generic continuation through it can observe later commits, and a weak
    // handle expires when the request owner drops its `Arc`. Keep generic
    // cursors snapshot-consistent by owning their deferred values. Transaction
    // history has a separate, fixed-anchor replay path in
    // `try_handle_find_transactions_stored`.
    handle_iter_start_stored(
        iter,
        selector,
        params,
        limits,
        live_query_store,
        authority,
        gas_budget,
    )
}
struct IncrementalSortedValues<T: SortableQueryOutput> {
    values: Vec<Option<T>>,
    sort_keys: Vec<Option<Json>>,
    tiebreak_keys: Vec<T::TiebreakKey>,
    order_indices: Vec<usize>,
    prepared: usize,
    next: usize,
    end: usize,
    chunk_size: usize,
    order: SortOrder,
}
impl<T: SortableQueryOutput> IncrementalSortedValues<T> {
    fn new(
        values: Vec<Option<T>>,
        sort_keys: Vec<Option<Json>>,
        tiebreak_keys: Vec<T::TiebreakKey>,
        pagination: iroha_data_model::query::parameters::Pagination,
        chunk_size: NonZeroU64,
        order: SortOrder,
    ) -> Self {
        let order_indices: Vec<_> = (0..values.len()).collect();
        let next = usize::try_from(pagination.offset_value())
            .unwrap_or(usize::MAX)
            .min(order_indices.len());
        let len = pagination
            .limit_value()
            .map_or(order_indices.len() - next, |limit| {
                usize::try_from(limit.get())
                    .unwrap_or(usize::MAX)
                    .min(order_indices.len() - next)
            });
        let end = next.saturating_add(len);
        Self {
            values,
            sort_keys,
            tiebreak_keys,
            order_indices,
            prepared: 0,
            next,
            end,
            chunk_size: usize::try_from(chunk_size.get())
                .unwrap_or(usize::MAX)
                .max(1),
            order,
        }
    }
    fn ensure_prepared(&mut self, required: usize) {
        let required = required.min(self.end).min(self.order_indices.len());
        if required <= self.prepared {
            return;
        }
        let sort_keys = &self.sort_keys;
        let tiebreak_keys = &self.tiebreak_keys;
        let order = self.order;
        let additional = required - self.prepared;
        let tail = &mut self.order_indices[self.prepared..];
        if additional < tail.len() {
            tail.select_nth_unstable_by(additional - 1, |left, right| {
                compare_sorted_query_indices::<T>(*left, *right, sort_keys, tiebreak_keys, order)
            });
        }
        tail[..additional].sort_by(|left, right| {
            compare_sorted_query_indices::<T>(*left, *right, sort_keys, tiebreak_keys, order)
        });
        self.prepared = required;
    }
}
impl<T: SortableQueryOutput> Iterator for IncrementalSortedValues<T> {
    type Item = T;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        if self.next >= self.prepared {
            self.ensure_prepared(self.next.saturating_add(self.chunk_size));
        }
        let value_index = self.order_indices[self.next];
        self.next += 1;
        Some(
            self.values[value_index]
                .take()
                .expect("sorted query item should be present"),
        )
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.end.saturating_sub(self.next);
        (remaining, Some(remaining))
    }
}
impl<T: SortableQueryOutput> ExactSizeIterator for IncrementalSortedValues<T> {
    fn len(&self) -> usize {
        self.end.saturating_sub(self.next)
    }
}
fn apply_query_postprocessing_ephemeral_with_budget<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    budget: Option<QueryExecutionBudget>,
) -> Result<(QueryOutput, QueryExecutionStats), Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    apply_query_postprocessing_ephemeral_with_budget_from_stats(
        iter,
        selector,
        params,
        limits,
        budget,
        QueryExecutionStats::default(),
    )
}
fn apply_query_postprocessing_ephemeral_with_budget_from_stats<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    budget: Option<QueryExecutionBudget>,
    mut stats: QueryExecutionStats,
) -> Result<(QueryOutput, QueryExecutionStats), Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    let batch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    let max_fetch = limits.max_fetch_size;
    if batch_size.get() > max_fetch {
        return Err(Error::FetchSizeTooBig);
    }
    if limits.canonical_output_limits.is_some() {
        return Err(Error::Conversion(
            "canonical query execution requires pre-source admission dispatch".to_owned(),
        ));
    }
    if limits.count_mode == QueryCountMode::Bounded && params.sorting.sort_by_metadata_key.is_none()
    {
        let fetch_size = usize::try_from(batch_size.get()).unwrap_or(usize::MAX);
        let offset = params.pagination.offset_value();
        let limit = params.pagination.limit_value().map(|limit| limit.get());
        if let Some(ordinary) = limits.ordinary_execution_limits {
            if offset != 0 || selector.iter().next().is_some() {
                // TODO: Add bounded selector-specific projections and an
                // offset-aware source adapter before admitting these shapes.
                return Err(Error::Conversion(
                    "ordinary iterable pagination/projection adapter is not yet complete"
                        .to_owned(),
                ));
            }
            let (source_len, exact_len) = iter.size_hint();
            if exact_len != Some(source_len) {
                return Err(Error::CapacityLimit);
            }
            let batch_len = source_len.min(fetch_size);
            let maximum = ordinary
                .max_page_items()
                .checked_mul(ordinary.max_source_item_bytes())
                .ok_or(Error::CapacityLimit)?;
            let mut values = ordinary_iterable::ExactOwnedRows::new(batch_len, maximum)?;
            let mut iter = iter;
            for _ in 0..batch_len {
                let value = iter.next().ok_or(Error::CapacityLimit)?;
                values.push(value)?;
            }
            let limit_allows_more = !limit.is_some_and(|limit| limit <= batch_size.get());
            let has_more = if limit_allows_more {
                iter.next().is_some()
            } else {
                false
            };
            drop(iter);
            let batch = ordinary_iterable::exact_one_column_batch(QueryOutputBatchBox::from(
                values.finish()?.into_vec()?,
            ))?;
            return Ok((QueryOutput::new_bounded(batch, has_more, None), stats));
        }
        let probe = limit.map_or_else(
            || fetch_size.saturating_add(1),
            |limit| {
                usize::try_from(limit)
                    .unwrap_or(usize::MAX)
                    .min(fetch_size.saturating_add(1))
            },
        );
        let mut processed = 0_u64;
        let mut skipped = 0_u64;
        let mut has_more = false;
        let mut first_batch_values = Vec::with_capacity(fetch_size.min(1024));
        let mut iter = iter;
        while skipped < offset {
            let Some(value) = iter.next() else {
                break;
            };
            stats.record_skipped_value(&value, budget)?;
            skipped = skipped.saturating_add(1);
        }
        while usize::try_from(processed).unwrap_or(usize::MAX) < probe {
            let Some(value) = iter.next() else {
                break;
            };
            processed = processed.saturating_add(1);
            stats.record_item(&value, budget)?;
            if first_batch_values.len() < fetch_size {
                first_batch_values.push(value);
            } else {
                has_more = true;
                break;
            }
        }
        drop(iter);
        let mut batch_iter =
            ErasedQueryIterator::new(first_batch_values.into_iter(), selector, batch_size);
        let (batch, _next) = batch_iter.next_batch(0)?;
        debug_assert_eq!(stats.processed_items(), processed);
        return Ok((QueryOutput::new_bounded(batch, has_more, None), stats));
    }
    if let Some(key) = params.sorting.sort_by_metadata_key.as_ref() {
        let offset = usize::try_from(params.pagination.offset_value()).unwrap_or(usize::MAX);
        let limit = params.pagination.limit_value().map_or(usize::MAX, |limit| {
            usize::try_from(limit.get()).unwrap_or(usize::MAX)
        });
        let fetch_size = usize::try_from(batch_size.get()).unwrap_or(usize::MAX);
        let order = params.sorting.order.unwrap_or(SortOrder::Asc);
        let keep = offset.saturating_add(limit.min(fetch_size));
        if keep <= STREAMING_SORTED_PREFIX_LIMIT {
            let (values, count) =
                collect_ephemeral_sorted_prefix(iter, key, order, keep, budget, &mut stats)?;
            let total_after_pagination = usize::try_from(count)
                .unwrap_or(usize::MAX)
                .saturating_sub(offset)
                .min(limit);
            let batch_len = total_after_pagination.min(fetch_size);
            let batch_values: Vec<_> = values.into_iter().skip(offset).take(batch_len).collect();
            let mut batch_iter =
                ErasedQueryIterator::new(batch_values.into_iter(), selector, batch_size);
            let (batch, _next) = batch_iter.next_batch(0)?;
            let remaining_items =
                u64::try_from(total_after_pagination.saturating_sub(batch_len)).unwrap_or(u64::MAX);
            debug_assert_eq!(stats.processed_items(), count);
            return Ok((QueryOutput::new(batch, remaining_items, None), stats));
        }
        let mut count = 0_u64;
        let mut values = Vec::new();
        let mut sort_keys = Vec::new();
        let mut tiebreak_keys = Vec::new();
        for value in iter {
            count = count.saturating_add(1);
            stats.record_item(&value, budget)?;
            let sort_key = value.get_metadata_sorting_key(key);
            if let Some(sort_key) = sort_key {
                stats.record_skipped_value(sort_key, budget)?;
            }
            sort_keys.push(sort_key.cloned());
            let tiebreak_key = materialize_admitted_tiebreak_key(&value, &mut stats, budget)?;
            tiebreak_keys.push(tiebreak_key);
            values.push(Some(value));
        }
        let total_after_pagination = values.len().saturating_sub(offset).min(limit);
        let batch_len = total_after_pagination.min(fetch_size);
        let mut order_indices: Vec<_> = (0..values.len()).collect();
        if batch_len > 0 {
            let keep = offset.saturating_add(batch_len);
            if keep < order_indices.len() {
                order_indices.select_nth_unstable_by(keep - 1, |left, right| {
                    compare_sorted_query_indices::<I::Item>(
                        *left,
                        *right,
                        &sort_keys,
                        &tiebreak_keys,
                        order,
                    )
                });
                order_indices.truncate(keep);
            }
            order_indices.sort_by(|left, right| {
                compare_sorted_query_indices::<I::Item>(
                    *left,
                    *right,
                    &sort_keys,
                    &tiebreak_keys,
                    order,
                )
            });
        }
        let batch_values: Vec<_> = order_indices
            .into_iter()
            .skip(offset)
            .take(batch_len)
            .map(|index| {
                values[index]
                    .take()
                    .expect("sorted query item should be present")
            })
            .collect();
        let mut batch_iter =
            ErasedQueryIterator::new(batch_values.into_iter(), selector, batch_size);
        let (batch, _next) = batch_iter.next_batch(0)?;
        let remaining_items =
            u64::try_from(total_after_pagination.saturating_sub(batch_len)).unwrap_or(u64::MAX);
        debug_assert_eq!(stats.processed_items(), count);
        return Ok((QueryOutput::new(batch, remaining_items, None), stats));
    }
    let fetch_size = usize::try_from(batch_size.get()).unwrap_or(usize::MAX);
    let offset = params.pagination.offset_value();
    let limit = params.pagination.limit_value().map(|limit| limit.get());
    let mut skipped = 0_u64;
    let mut count = 0_u64;
    let mut first_batch_values = Vec::with_capacity(fetch_size.min(1024));
    let mut iter = iter;
    while skipped < offset {
        let Some(value) = iter.next() else {
            break;
        };
        stats.record_skipped_value(&value, budget)?;
        skipped = skipped.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
    }
    while !limit.is_some_and(|limit| count >= limit) {
        let Some(value) = iter.next() else {
            break;
        };
        stats.record_item(&value, budget)?;
        count = count.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
        if first_batch_values.len() < fetch_size {
            first_batch_values.push(value);
        }
    }
    let batch_len = first_batch_values.len();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, batch_size);
    let (batch, _next) = batch_iter.next_batch(0)?;
    let batch_len = u64::try_from(batch_len).map_err(|_| Error::GasBudgetExceeded)?;
    let remaining_items = count
        .checked_sub(batch_len)
        .ok_or(Error::GasBudgetExceeded)?;
    debug_assert_eq!(
        stats.processed_items(),
        skipped.checked_add(count).unwrap_or(u64::MAX)
    );
    Ok((QueryOutput::new(batch, remaining_items, None), stats))
}
fn apply_query_postprocessing_with_budget<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    budget: Option<QueryExecutionBudget>,
) -> Result<(ErasedQueryIterator, u64), Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + NoritoSerialize + Send + Sync + 'static,
    <I::Item as HasProjection<SelectorMarker>>::Projection: EvaluateSelector<I::Item> + Send + Sync,
    QueryOutputBatchBox: From<Vec<I::Item>>,
{
    // Validate and pick the fetch (aka batch) size from params
    let fetch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    let max_fetch = limits.max_fetch_size;
    if fetch_size.get() > max_fetch {
        return Err(Error::FetchSizeTooBig);
    }
    // sort & paginate, erase the iterator with QueryBatchedErasedIterator
    let materialized_item_limit = limits
        .ordinary_execution_limits
        .map(OrdinaryQueryExecutionLimits::max_cursor_retained_items);
    let mut stats = QueryExecutionStats::default();
    let output = if let Some(key) = params.sorting.sort_by_metadata_key.as_ref() {
        // if sorting was requested, we need to retrieve all the results first
        let mut count = 0_u64;
        let mut values = Vec::new();
        let mut sort_keys = Vec::new();
        let mut tiebreak_keys = Vec::new();
        for value in iter {
            stats.record_item(&value, budget)?;
            count = count.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
            if materialized_item_limit.is_some_and(|limit| count > limit) {
                return Err(Error::CapacityLimit);
            }
            sort_keys.push(value.get_metadata_sorting_key(key).cloned());
            tiebreak_keys.push(value.tiebreak_key());
            values.push(Some(value));
        }
        let order = params.sorting.order.unwrap_or(SortOrder::Asc);
        ErasedQueryIterator::new(
            IncrementalSortedValues::new(
                values,
                sort_keys,
                tiebreak_keys,
                params.pagination,
                fetch_size,
                order,
            ),
            selector,
            fetch_size,
        )
    } else {
        // FP: this collect is very deliberate
        #[allow(clippy::needless_collect)]
        let mut count = 0_u64;
        let mut skipped = 0_u64;
        let offset = params.pagination.offset_value();
        let limit = params.pagination.limit_value().map(|limit| limit.get());
        let output = {
            let mut output = Vec::new();
            if let Some(materialized_item_limit) = materialized_item_limit {
                let requested = limit
                    .unwrap_or(materialized_item_limit)
                    .min(materialized_item_limit);
                let requested = usize::try_from(requested).map_err(|_| Error::CapacityLimit)?;
                output
                    .try_reserve_exact(requested)
                    .map_err(|_| Error::CapacityLimit)?;
            }
            let mut iter = iter;
            while skipped < offset {
                let Some(value) = iter.next() else {
                    break;
                };
                stats.record_skipped_value(&value, budget)?;
                skipped = skipped.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
            }
            while !limit.is_some_and(|limit| count >= limit) {
                let Some(value) = iter.next() else {
                    break;
                };
                stats.record_item(&value, budget)?;
                count = count.checked_add(1).ok_or(Error::GasBudgetExceeded)?;
                if materialized_item_limit.is_some_and(|limit| count > limit) {
                    return Err(Error::CapacityLimit);
                }
                output.push(value);
            }
            output
        };
        ErasedQueryIterator::new(output.into_iter(), selector, fetch_size)
    };
    Ok((output, stats.processed_items()))
}
fn validate_query_request_limits(
    request: &QueryRequest,
    limits: QueryLimits,
) -> Result<(), ValidationFail> {
    let max_fetch = limits.max_fetch_size;
    if let QueryRequest::Start(start) = request {
        let fetch_size = start
            .params
            .fetch_size
            .fetch_size
            .unwrap_or(DEFAULT_FETCH_SIZE);
        if fetch_size.get() > max_fetch {
            return Err(ValidationFail::QueryFailed(Error::FetchSizeTooBig));
        }
    }
    Ok(())
}
/// Validate a fresh client query without exposing a reusable execution capability.
///
/// Stored continuations must enter through [`crate::query::snapshot`], which revalidates the
/// archived `Start` request before advancing its cursor. This facade therefore accepts only
/// `Singular` and `Start` requests and returns no raw validated-query object.
///
/// # Errors
///
/// Returns an error when the request is a bare continuation, exceeds limits, or fails mandatory
/// native and executor authorization.
pub fn validate_fresh_query_for_client_world_parts(
    request: QueryRequest,
    authority: &AccountId,
    world_ro: &impl WorldReadOnly,
    latest_block: Option<BlockHeader>,
    limits: QueryLimits,
) -> Result<(), ValidationFail> {
    if matches!(request, QueryRequest::Continue(_)) {
        return Err(ValidationFail::NotPermitted(
            "bare query continuation must use the store-aware snapshot corridor".to_owned(),
        ));
    }
    ValidQueryRequest::validate_for_client_world_parts(
        request,
        authority,
        world_ro,
        latest_block,
        limits,
    )
    .map(drop)
}
/// Query Request statefully validated on the Iroha node side.
pub(crate) struct ValidQueryRequest {
    request: QueryRequest,
    limits: QueryLimits,
}
/// Lightweight trait abstraction for IVM-side query validation to decouple from `ivm::state`.
pub(crate) trait IvmQueryValidator {
    /// Account on whose behalf the query will run.
    fn authority(&self) -> &AccountId;
    /// Validate a query in the executor context.
    ///
    /// # Errors
    /// Returns [`ValidationFail`] if the query is not permitted.
    fn validate_query(
        &mut self,
        authority: &AccountId,
        query: &QueryRequest,
    ) -> Result<(), ValidationFail>;
}
include!("query/valid_query_request.rs");
#[cfg(test)]
mod tests {
    #![allow(clippy::many_single_char_names)]
    use core::time::Duration;
    use std::{borrow::Cow, num::NonZeroUsize, sync::Arc};

    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        AccountId, ChainId, DomainId, Level, NetworkId,
        isi::Log,
        query::{QueryRequest, SingularQueryBox, dsl::CompoundPredicate, prelude::FindParameters},
        transaction::TransactionBuilder,
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, gen_account_in};
    use nonzero_ext::nonzero;

    use super::*;
    use crate::{
        block::*,
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::{Execute, ValidQuery},
        state::{State, StateReadOnly, World, WorldReadOnly},
        sumeragi::network_topology::Topology,
        tx::AcceptedTransaction,
    };

    const CORE_QUERY_LOGICAL_CASE_INVENTORY: &str =
        include_str!("query_logical_case_inventory.v1.tsv");

    macro_rules! core_query_logical_case {
        ($(#[$attr:meta])* sync $id:ident, $opening_name:literal, $path:literal, $ordinal:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            $(#[$attr])*
            fn $id() {
                let _logical_case_inventory = ($opening_name, $path, $ordinal, "sync", $attr_sha, $body_sha, $assertion_sha, $assertion_count, "e42ce20b22d694ab48221b870b7539f02d8b29dbdb34cf13fbd5bf9379f3673b", "0492fca834e59e1261b237dca56cf4af7d36dff43d774708dcf1c8f6e5bcd2ec", "39f32b6d44219bf67628bffa7ecdaef241765441346fc5dcd172813299479a5e", "6764c253b2d2994d1e9c1f871dd39b3784c29345c06ad3618167ffb583c447bc", "8669142821e3504c46c2ee405dcdd7326c73aaa671022d1dac0a36f96e8add14", "3dcac4ab3d5ef63f2a89a78d9d70ecfdc3c25e6abc18503c18f82dd3783ec7b6", CORE_QUERY_LOGICAL_CASE_INVENTORY, "a3f9d6b78fbac123f3a23b45d7081eaec8ecb6d95b1c0dac3237d49a6253ad94");
                $body
            }
        };
        ($(#[$attr:meta])* async $id:ident, $opening_name:literal, $path:literal, $ordinal:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            $(#[$attr])*
            async fn $id() {
                let _logical_case_inventory = ($opening_name, $path, $ordinal, "async", $attr_sha, $body_sha, $assertion_sha, $assertion_count, "e42ce20b22d694ab48221b870b7539f02d8b29dbdb34cf13fbd5bf9379f3673b", "0492fca834e59e1261b237dca56cf4af7d36dff43d774708dcf1c8f6e5bcd2ec", "39f32b6d44219bf67628bffa7ecdaef241765441346fc5dcd172813299479a5e", "6764c253b2d2994d1e9c1f871dd39b3784c29345c06ad3618167ffb583c447bc", "8669142821e3504c46c2ee405dcdd7326c73aaa671022d1dac0a36f96e8add14", "3dcac4ab3d5ef63f2a89a78d9d70ecfdc3c25e6abc18503c18f82dd3783ec7b6", CORE_QUERY_LOGICAL_CASE_INVENTORY, "a3f9d6b78fbac123f3a23b45d7081eaec8ecb6d95b1c0dac3237d49a6253ad94");
                $body
            }
        };
    }
#[cfg(test)]
mod fetch_size_limit_tests {
    use std::io::Write;

    use iroha_config::parameters::{actual::Root as ConfigRoot, defaults::torii as torii_defaults};
    use iroha_data_model::{
        permission::Permission,
        prelude::SelectorTuple,
        query::{
            QueryWithParams,
            parameters::{FetchSize, Pagination, QueryParams, Sorting},
        },
    };
    use iroha_primitives::json::Json;
    use nonzero_ext::nonzero;
    use tempfile::NamedTempFile;

    use super::*;

    fn request_with_fetch_size(fetch_size: u64) -> QueryRequest {
        let fetch_size = std::num::NonZeroU64::new(fetch_size).expect("nonzero fetch size");
        QueryRequest::Start(QueryWithParams {
            query: (),
            query_payload: Vec::new(),
            item: iroha_data_model::query::QueryItemKind::Account,
            predicate_bytes: Vec::new(),
            selector_bytes: Vec::new(),
            params: QueryParams {
                fetch_size: FetchSize::new(Some(fetch_size)),
                ..QueryParams::default()
            },
        })
    }

    fn minimal_root_with_max_fetch(max_fetch_size: u32) -> ConfigRoot {
        let config = format!(
            r#"
chain = "00000000-0000-0000-0000-000000000000"
public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"
soranet_transport_public_key = "ed0120D9F6AEF1813164294D1D9C0662FEB9C7F7861B4DFFE385680331093DA4ABD10B"
soranet_transport_private_key = "802620134C4527B3852AE2218A8F079B301C651EAD8C7567B96BD7A9BE8DB366E46B89"
trusted_peers_pop = [
  {{ public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2", pop_hex = "8515da750f81182aaba5c22fc9f03a01e81ed85e4495a2ca6b29a71c0c8549537e31e79cddf6ff285b9e22d0d9dc17ce0f46e7d0cf78b2ef9feab50c849a1ea8e1e4f07e966f6113faa8a999317545d9f111b8e08a7273913710b43a20b19c08" }},
]

[network]
address = "addr:127.0.0.1:1337#8F78"
public_address = "addr:127.0.0.1:1337#8F78"

[torii]
address = "addr:127.0.0.1:8080#8942"
app_api_max_fetch_size = {max_fetch_size}

[genesis]
public_key = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
expected_hash = "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"

[streaming]
identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
"#
        );
        let mut file = NamedTempFile::new().expect("temp config file");
        file.write_all(config.as_bytes()).expect("write config");
        let source =
            iroha_config::base::toml::TomlSource::from_file(file.path()).expect("read config");
        ConfigRoot::from_toml_source(source).expect("load minimal config")
    }

    fn minimal_root_with_pipeline_max_fetch(max_fetch_size: u64) -> ConfigRoot {
        let config = format!(
            r#"
chain = "00000000-0000-0000-0000-000000000000"
public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"
soranet_transport_public_key = "ed0120D9F6AEF1813164294D1D9C0662FEB9C7F7861B4DFFE385680331093DA4ABD10B"
soranet_transport_private_key = "802620134C4527B3852AE2218A8F079B301C651EAD8C7567B96BD7A9BE8DB366E46B89"
trusted_peers_pop = [
  {{ public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2", pop_hex = "8515da750f81182aaba5c22fc9f03a01e81ed85e4495a2ca6b29a71c0c8549537e31e79cddf6ff285b9e22d0d9dc17ce0f46e7d0cf78b2ef9feab50c849a1ea8e1e4f07e966f6113faa8a999317545d9f111b8e08a7273913710b43a20b19c08" }},
]

[network]
address = "addr:127.0.0.1:1337#8F78"
public_address = "addr:127.0.0.1:1337#8F78"

[torii]
address = "addr:127.0.0.1:8080#8942"

[pipeline]
query_max_fetch_size = {max_fetch_size}

[genesis]
public_key = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
expected_hash = "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"

[streaming]
identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
"#
        );
        let mut file = NamedTempFile::new().expect("temp config file");
        file.write_all(config.as_bytes()).expect("write config");
        let source =
            iroha_config::base::toml::TomlSource::from_file(file.path()).expect("read config");
        ConfigRoot::from_toml_source(source).expect("load minimal config")
    }

    core_query_logical_case!(#[test] sync core_query_case_0001, "reject_fetch_size_above_max", "query.rs", 1, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "bb618bb17afad16d4601742d20e5132513db04577df2837aca115aa5bd751c08", "d9772c1256360122ac7004f4df5ea21bef6cabe2b2a679028dd22aeda6f33330", 1 => { let over = u64::from(torii_defaults::APP_API_MAX_FETCH_SIZE) .checked_add(1) .expect("nonzero add"); let request = QueryRequest::Start(QueryWithParams { query: (), query_payload: Vec::new(), item: iroha_data_model::query::QueryItemKind::Account, predicate_bytes: Vec::new(), selector_bytes: Vec::new(), params: QueryParams { fetch_size: FetchSize::new(Some( std::num::NonZeroU64::new(over).expect("nonzero fetch size"), )), ..QueryParams::default() }, }); let err = validate_query_request_limits(&request, QueryLimits::from_defaults()) .expect_err("must reject oversized fetch"); assert!(matches!( err, ValidationFail::QueryFailed(Error::FetchSizeTooBig) )); });

    core_query_logical_case!(#[test] sync core_query_case_0002, "postprocessing_rejects_fetch_size_above_limits", "query.rs", 2, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a48582ae6535cd21e6d15efbb89b401fed5c751ec34f5eed3649cf4d6c4e7723", "6bca7384597660886942708724b2325d8c9d125cfea2fd53da6f7500dd1e02d6", 1 => { let params = QueryParams { fetch_size: FetchSize::new(Some(nonzero!(2_u64))), ..QueryParams::default() }; let iter = std::iter::once(Permission::new("p".to_owned(), Json::from(false))); let err = apply_query_postprocessing( iter, SelectorTuple::default(), &params, QueryLimits::new(1), ) .expect_err("fetch size should be rejected"); assert!(matches!(err, Error::FetchSizeTooBig)); });

    core_query_logical_case!(#[test] sync core_query_case_0003, "postprocessing_reports_processed_items_for_sorted_queries", "query.rs", 3, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a1a099287213228e435d23bca1ec84b3edcc153292a0e33a8dd76879ebd06e78", "685cbfbf0f767c3ad1e36449dd939127cbe2dec3f6e3b5f058bd66f420326f01", 2 => { let key: iroha_data_model::name::Name = "rank".parse().expect("name"); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(1_u64)), 0), sorting: Sorting::by_metadata_key(key), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let items = vec![ Permission::new("p1".to_owned(), Json::from(false)), Permission::new("p2".to_owned(), Json::from(false)), Permission::new("p3".to_owned(), Json::from(false)), ]; let (iter, processed_items) = apply_query_postprocessing_with_budget( items.into_iter(), SelectorTuple::default(), &params, QueryLimits::new(10), None, ) .expect("postprocess sorted query"); assert_eq!(processed_items, 3); assert_eq!(iter.remaining(), Some(1)); });

    core_query_logical_case!(#[test] sync core_query_case_0004, "query_limits_new_clamps_to_one", "query.rs", 4, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "66040962cad54559f039985e6f8e853f1b74b89876319d8f9f553d02e503fe42", "d9772c1256360122ac7004f4df5ea21bef6cabe2b2a679028dd22aeda6f33330", 1 => { let request_ok = request_with_fetch_size(1); validate_query_request_limits(&request_ok, QueryLimits::new(0)) .expect("clamped fetch size should be accepted"); let request_over = request_with_fetch_size(2); let err = validate_query_request_limits(&request_over, QueryLimits::new(0)) .expect_err("clamped limit should reject larger fetch sizes"); assert!(matches!( err, ValidationFail::QueryFailed(Error::FetchSizeTooBig) )); });

    core_query_logical_case!(#[test] sync core_query_case_0005, "query_limits_from_torii_uses_configured_max_fetch", "query.rs", 5, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a9745bc99e2e870de584b029ae33df179ff7a7955f93d5418d9f51e311d68bbd", "d9772c1256360122ac7004f4df5ea21bef6cabe2b2a679028dd22aeda6f33330", 1 => { let root = minimal_root_with_max_fetch(3); let limits = QueryLimits::from_torii(&root.torii); let request = request_with_fetch_size(4); let err = validate_query_request_limits(&request, limits) .expect_err("configured max fetch should be enforced"); assert!(matches!( err, ValidationFail::QueryFailed(Error::FetchSizeTooBig) )); });

    core_query_logical_case!(#[test] sync core_query_case_0006, "query_limits_from_pipeline_uses_configured_max_fetch", "query.rs", 6, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "74d64b4ab8580dcba0ef36c642abc691131320c867887d8710bff082f5699e22", "d9772c1256360122ac7004f4df5ea21bef6cabe2b2a679028dd22aeda6f33330", 1 => { let root = minimal_root_with_pipeline_max_fetch(3); let limits = QueryLimits::from_pipeline(&root.pipeline); let request = request_with_fetch_size(4); let err = validate_query_request_limits(&request, limits) .expect_err("configured pipeline max fetch should be enforced"); assert!(matches!( err, ValidationFail::QueryFailed(Error::FetchSizeTooBig) )); });
}

    // Preserve the compact opening assertions while routing them through the
    // current server-only preflight API. The old helper inferred whether an
    // adapter was available; the production API now requires that premise to
    // be explicit.
    fn preflight_singular_source_materialization(
        query: &SingularQueryBox,
        state: &impl StateReadOnly,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<u64, Error> {
        let Some(budget) = budget else {
            return Ok(0);
        };
        let singular_output_lane_active = match query {
            SingularQueryBox::FindAccountByAlias(query) => crate::sns::resolve_active_account_alias(
                state.world(),
                &state.nexus().dataspace_catalog,
                query.alias(),
                state.query_ledger_time_ms(),
            )
            .is_some(),
            SingularQueryBox::FindContractManifestByCodeHash(_) => true,
            _ => false,
        };
        ordinary_memory::preflight_server_singular_source_materialization(
            query,
            state,
            budget,
            singular_output_lane_active,
        )
    }

    fn checked_keypair() -> KeyPair {
        KeyPair::try_random().expect("query fixture key generation should succeed")
    }

    fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm)
            .expect("query algorithm-specific fixture key generation should succeed")
    }

    fn grant_global_reader(world: &mut World, authority: &AccountId) {
        let permission: Permission =
            iroha_executor_data_model::permission::query::CanReadAllLedgerData.into();
        let mut permissions = world
            .account_permissions
            .view()
            .get(authority)
            .cloned()
            .unwrap_or_default();
        permissions.insert(permission);
        world
            .account_permissions
            .insert(authority.clone(), permissions);
    }

    fn with_global_reader(mut world: World, authority: &AccountId) -> World {
        grant_global_reader(&mut world, authority);
        world
    }

    fn find_transactions_request_with_filter(
        params: QueryParams,
        filter: CompoundPredicate<CommittedTransaction>,
    ) -> QueryRequest {
        QueryRequest::Start(iroha_data_model::query::QueryWithParams {
            query: (),
            query_payload: norito::codec::Encode::encode(
                &iroha_data_model::query::transaction::prelude::FindTransactions,
            ),
            item: iroha_data_model::query::QueryItemKind::CommittedTransaction,
            predicate_bytes: norito::codec::Encode::encode(&filter),
            selector_bytes: norito::codec::Encode::encode(
                &SelectorTuple::<CommittedTransaction>::default(),
            ),
            params,
        })
    }

    fn find_transactions_request(params: QueryParams) -> QueryRequest {
        find_transactions_request_with_filter(params, CompoundPredicate::PASS)
    }

    fn transactions_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<CommittedTransaction> {
        match batch.into_iter().next().expect("transaction batch") {
            QueryOutputBatchBox::CommittedTransaction(transactions) => transactions,
            other => panic!("unexpected transaction batch: {other:?}"),
        }
    }

    fn domain_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
        ValidQueryRequest {
            request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
                query: (),
                query_payload: payload,
                item: iroha_data_model::query::QueryItemKind::Domain,
                predicate_bytes: norito::codec::Encode::encode(
                    &CompoundPredicate::<iroha_data_model::domain::Domain>::PASS,
                ),
                selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
                    iroha_data_model::domain::Domain,
                >::default()),
                params: QueryParams::default(),
            }),
            limits: QueryLimits::default(),
        }
    }

    fn transaction_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
        ValidQueryRequest {
            request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
                query: (),
                query_payload: payload,
                item: iroha_data_model::query::QueryItemKind::CommittedTransaction,
                predicate_bytes: norito::codec::Encode::encode(
                    &CompoundPredicate::<CommittedTransaction>::PASS,
                ),
                selector_bytes: norito::codec::Encode::encode(
                    &SelectorTuple::<CommittedTransaction>::default(),
                ),
                params: QueryParams::default(),
            }),
            limits: QueryLimits::default(),
        }
    }

    fn block_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
        ValidQueryRequest {
            request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
                query: (),
                query_payload: payload,
                item: iroha_data_model::query::QueryItemKind::SignedBlock,
                predicate_bytes: norito::codec::Encode::encode(
                    &CompoundPredicate::<iroha_data_model::block::SignedBlock>::PASS,
                ),
                selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
                    iroha_data_model::block::SignedBlock,
                >::default()),
                params: QueryParams::default(),
            }),
            limits: QueryLimits::default(),
        }
    }

    fn role_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
        ValidQueryRequest {
            request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
                query: (),
                query_payload: payload,
                item: iroha_data_model::query::QueryItemKind::Role,
                predicate_bytes: norito::codec::Encode::encode(
                    &CompoundPredicate::<iroha_data_model::role::Role>::PASS,
                ),
                selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
                    iroha_data_model::role::Role,
                >::default()),
                params: QueryParams::default(),
            }),
            limits: QueryLimits::default(),
        }
    }

    include!("query_core_tests.rs");

    fn escrow_dispatch_fixture() -> (
        State,
        crate::query::store::LiveQueryStoreHandle,
        iroha_data_model::escrow::AssetEscrowRecord,
    ) {
        use std::collections::BTreeSet;

        use iroha_data_model::{
            asset::AssetDefinitionId,
            escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, EscrowId},
        };
        use iroha_primitives::numeric::Quantity;

        let escrow_id = EscrowId::new(Hash::new("query-dispatch-escrow"));
        let record = AssetEscrowRecord {
            id: escrow_id,
            seller: ALICE_ID.clone(),
            buyer: Some(BOB_ID.clone()),
            asset_definition: AssetDefinitionId::derive_from_components(
                DomainId::try_new("escrow-query", "universal").expect("escrow domain id"),
                "xor".parse().expect("escrow asset name"),
            ),
            amount: Quantity::from(7_u32),
            custody: ALICE_ID.clone(),
            status: AssetEscrowStatus::PaymentSent,
            kind: AssetEscrowKind::Marketplace,
            remaining_amount: Quantity::from(7_u32),
            release_authority: None,
            expires_at_ms: None,
            evidence_hashes: Vec::new(),
            conditions: Vec::new(),
            created_at_ms: 1,
            accepted_at_ms: Some(2),
            payment_sent_at_ms: Some(3),
            disputed_at_ms: None,
            closed_at_ms: None,
            resolution: None,
        };
        let mut world = World::with(
            [],
            [
                Account::new(ALICE_ID.clone()).build(&ALICE_ID),
                Account::new(BOB_ID.clone()).build(&ALICE_ID),
            ],
            [],
        );
        world.asset_escrows.insert(escrow_id, record.clone());
        world
            .asset_escrows_by_seller
            .insert(ALICE_ID.clone(), BTreeSet::from([escrow_id]));
        world
            .asset_escrows_by_buyer
            .insert(BOB_ID.clone(), BTreeSet::from([escrow_id]));
        world
            .asset_escrows_by_status
            .insert(AssetEscrowStatus::PaymentSent, BTreeSet::from([escrow_id]));

        let handle = LiveQueryStore::start_test();
        let state = State::new(world, Kura::blank_kura_for_testing(), handle.clone());
        (state, handle, record)
    }

    core_query_logical_case!(#[test] sync core_query_case_0007, "stored_dispatch_distinguishes_escrow_seller_buyer_and_status_queries", "query.rs", 7, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9e62b047b30f0d12f50584c471718c9300edb74b0f2b011a9a4b5adb5b7a85a7", "705bd4b5b267a4445260ff61923138d9c813a8905c00ab0bc52627259c2375b2", 6 => { use iroha_data_model::{ escrow::{AssetEscrowRecord, AssetEscrowStatus}, query::{ QueryItemKind, QueryOutputBatchBox, QueryWithParams, escrow::prelude::{ FindAssetEscrowsByBuyer, FindAssetEscrowsBySeller, FindAssetEscrowsByStatus, }, }, }; let (state, handle, expected) = escrow_dispatch_fixture(); let state_view = state.view(); let predicate_bytes = norito::codec::Encode::encode(&CompoundPredicate::<AssetEscrowRecord>::PASS); let selector_bytes = norito::codec::Encode::encode(&SelectorTuple::<AssetEscrowRecord>::default()); let seller_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsBySeller { seller: ALICE_ID.clone(), }), item: QueryItemKind::AssetEscrowsBySeller, predicate_bytes: predicate_bytes.clone(), selector_bytes: selector_bytes.clone(), params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(seller_output) = seller_request .execute(&handle, &state_view, &ALICE_ID) .expect("execute stored seller escrow query") else { panic!("expected stored seller iterable response") }; let (seller_batch, _seller_remaining, seller_cursor) = seller_output.into_parts(); let seller_records = match seller_batch.into_iter().next().expect("seller batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected seller batch: {other:?}"), }; assert_eq!(seller_records, vec![expected.clone()]); assert!(seller_cursor.is_none()); let buyer_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsByBuyer { buyer: BOB_ID.clone(), }), item: QueryItemKind::AssetEscrowsByBuyer, predicate_bytes: predicate_bytes.clone(), selector_bytes: selector_bytes.clone(), params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(buyer_output) = buyer_request .execute(&handle, &state_view, &ALICE_ID) .expect("execute stored buyer escrow query") else { panic!("expected stored buyer iterable response") }; let (buyer_batch, _buyer_remaining, buyer_cursor) = buyer_output.into_parts(); let buyer_records = match buyer_batch.into_iter().next().expect("buyer batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected buyer batch: {other:?}"), }; assert_eq!(buyer_records, vec![expected.clone()]); assert!(buyer_cursor.is_none()); let status_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsByStatus { status: AssetEscrowStatus::PaymentSent, }), item: QueryItemKind::AssetEscrowsByStatus, predicate_bytes, selector_bytes, params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(status_output) = status_request .execute(&handle, &state_view, &ALICE_ID) .expect("execute stored status escrow query") else { panic!("expected stored status iterable response") }; let (status_batch, _status_remaining, status_cursor) = status_output.into_parts(); let status_records = match status_batch.into_iter().next().expect("status batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected status batch: {other:?}"), }; assert_eq!(status_records, vec![expected]); assert!(status_cursor.is_none()); });

    core_query_logical_case!(#[test] sync core_query_case_0008, "ephemeral_dispatch_distinguishes_escrow_seller_buyer_and_status_queries", "query.rs", 8, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e470a3d2161029a620949885c3ae6ccee6dd12bf6406fa58a3f9d56e6449d230", "705bd4b5b267a4445260ff61923138d9c813a8905c00ab0bc52627259c2375b2", 6 => { use iroha_data_model::{ escrow::{AssetEscrowRecord, AssetEscrowStatus}, query::{ QueryItemKind, QueryOutputBatchBox, QueryWithParams, escrow::prelude::{ FindAssetEscrowsByBuyer, FindAssetEscrowsBySeller, FindAssetEscrowsByStatus, }, }, }; let (state, handle, expected) = escrow_dispatch_fixture(); let state_view = state.view(); let predicate_bytes = norito::codec::Encode::encode(&CompoundPredicate::<AssetEscrowRecord>::PASS); let selector_bytes = norito::codec::Encode::encode(&SelectorTuple::<AssetEscrowRecord>::default()); let seller_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsBySeller { seller: ALICE_ID.clone(), }), item: QueryItemKind::AssetEscrowsBySeller, predicate_bytes: predicate_bytes.clone(), selector_bytes: selector_bytes.clone(), params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(seller_output) = seller_request .execute_ephemeral(&handle, &state_view, &ALICE_ID) .expect("execute ephemeral seller escrow query") else { panic!("expected ephemeral seller iterable response") }; let (seller_batch, _seller_remaining, seller_cursor) = seller_output.into_parts(); let seller_records = match seller_batch.into_iter().next().expect("seller batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected seller batch: {other:?}"), }; assert_eq!(seller_records, vec![expected.clone()]); assert!(seller_cursor.is_none()); let buyer_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsByBuyer { buyer: BOB_ID.clone(), }), item: QueryItemKind::AssetEscrowsByBuyer, predicate_bytes: predicate_bytes.clone(), selector_bytes: selector_bytes.clone(), params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(buyer_output) = buyer_request .execute_ephemeral(&handle, &state_view, &ALICE_ID) .expect("execute ephemeral buyer escrow query") else { panic!("expected ephemeral buyer iterable response") }; let (buyer_batch, _buyer_remaining, buyer_cursor) = buyer_output.into_parts(); let buyer_records = match buyer_batch.into_iter().next().expect("buyer batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected buyer batch: {other:?}"), }; assert_eq!(buyer_records, vec![expected.clone()]); assert!(buyer_cursor.is_none()); let status_request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload: norito::codec::Encode::encode(&FindAssetEscrowsByStatus { status: AssetEscrowStatus::PaymentSent, }), item: QueryItemKind::AssetEscrowsByStatus, predicate_bytes, selector_bytes, params: QueryParams::default(), }), limits: QueryLimits::default(), }; let QueryResponse::Iterable(status_output) = status_request .execute_ephemeral(&handle, &state_view, &ALICE_ID) .expect("execute ephemeral status escrow query") else { panic!("expected ephemeral status iterable response") }; let (status_batch, _status_remaining, status_cursor) = status_output.into_parts(); let status_records = match status_batch.into_iter().next().expect("status batch") { QueryOutputBatchBox::AssetEscrowRecord(records) => records, other => panic!("unexpected status batch: {other:?}"), }; assert_eq!(status_records, vec![expected]); assert!(status_cursor.is_none()); });

    core_query_logical_case!(#[test] sync core_query_case_0009, "escrow_dispatch_rejects_noncanonical_payload_bytes", "query.rs", 9, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9ad4fbcc7bb17b647bbbb4252be3f22a8b4d035dbf19f50f5e07e6a60b8acb7c", "65f5850fe2226534715d828a71e67d909edae172abd0da3cf99f0bbd4cddf29f", 1 => { use iroha_data_model::{ escrow::AssetEscrowRecord, query::{QueryItemKind, QueryWithParams, escrow::prelude::FindAssetEscrowsBySeller}, }; let (state, handle, _) = escrow_dispatch_fixture(); let state_view = state.view(); let mut query_payload = norito::codec::Encode::encode(&FindAssetEscrowsBySeller { seller: ALICE_ID.clone(), }); query_payload.push(0); let request = ValidQueryRequest { request: QueryRequest::Start(QueryWithParams { query: (), query_payload, item: QueryItemKind::AssetEscrowsBySeller, predicate_bytes: norito::codec::Encode::encode( &CompoundPredicate::<AssetEscrowRecord>::PASS, ), selector_bytes: norito::codec::Encode::encode( &SelectorTuple::<AssetEscrowRecord>::default(), ), params: QueryParams::default(), }), limits: QueryLimits::default(), }; let error = request .execute_ephemeral(&handle, &state_view, &ALICE_ID) .expect_err("trailing escrow payload bytes must fail closed"); assert!(matches!(error, Error::Conversion(_))); });

    core_query_logical_case!(#[test] sync core_query_case_0010, "fresh_client_facade_rejects_bare_continue_before_store_lookup", "query.rs", 10, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5c97fe82bbaad90dbe844a7acfef125edccc8136efab1583c7b362fbfe386257", "e03e584d6a551bb5b485cc2c9b59ada50779b946f0826d5331d070929193e66e", 1 => { let world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []); let world_view = world.view(); let cursor = iroha_data_model::query::parameters::ForwardCursor { query: "unresolved-cursor".to_owned(), cursor: nonzero!(1_u64), gas_budget: None, }; let error = validate_fresh_query_for_client_world_parts( QueryRequest::Continue(cursor), &ALICE_ID, &world_view, None, QueryLimits::default(), ) .expect_err("a bare continuation must never enter reusable raw validation"); assert!( matches!(error, ValidationFail::NotPermitted(ref message) if message.contains("store-aware snapshot corridor")), "unexpected bare-continuation rejection: {error:?}" ); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0011, "sorting_by_metadata_key_and_fetch_size", "query.rs", 11, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "342b1cd136218121e36a545483b8277c2161e27f20dfc2cd7954a1222d687b30", "c372525a7638311ff067e9db375c8a097b1f9792d9aa8dcfd4efdba7e0c9cb02", 7 => { use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use nonzero_ext::nonzero; let mut d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID); let mut d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID); let d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); let iter = vec![d1.clone(), d2.clone(), d3.clone()].into_iter(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(iroha_data_model::query::parameters::SortOrder::Asc), }, fetch_size: FetchSize { fetch_size: Some(nonzero!(2_u64)), }, }; let selector = SelectorTuple::default(); let mut erased = apply_query_postprocessing(iter, selector, &params, QueryLimits::default()).unwrap(); let (batch, next) = erased.next_batch(0).expect("first batch"); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, d2.id); assert_eq!(v[1].id, d1.id); assert!(next.is_some()); let (batch2, next2) = erased .next_batch(next.unwrap().get()) .expect("second batch"); let mut tuple_iter2 = batch2.into_iter(); let v2 = match tuple_iter2.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id, d3.id); assert!(next2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0012, "sorting_descending_and_fetch_size", "query.rs", 12, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "fcc4fa5065059b2fcbfc94b6f9bbb07a8602fd39d4388f1c6c4793d3c3373c92", "1f5a34069719c3e32031a6b7a426beb8b830e3e1a8e22b6f28df6d6b9f392b73", 7 => { use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, SortOrder, Sorting}, }; use nonzero_ext::nonzero; let mut d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID); let mut d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID); let d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); let iter = vec![d1.clone(), d2.clone(), d3.clone()].into_iter(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize { fetch_size: Some(nonzero!(2_u64)), }, }; let selector = SelectorTuple::default(); let mut erased = apply_query_postprocessing(iter, selector, &params, QueryLimits::default()).unwrap(); let (batch, next) = erased.next_batch(0).expect("first batch"); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, d1.id); assert_eq!(v[1].id, d2.id); assert!(next.is_some()); let (batch2, next2) = erased .next_batch(next.unwrap().get()) .expect("second batch"); let mut tuple_iter2 = batch2.into_iter(); let v2 = match tuple_iter2.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id, d3.id); assert!(next2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0013, "ephemeral_sorted_query_respects_offset_and_limit", "query.rs", 13, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "34a14c3f82bd1718ded75bc93ce4c89a5334fd5866e55dd90005db8ab59482a1", "8c27ec0999eeed0a3ca2444c7646b41670e47d92cb1c622e91b1ba89b64646cf", 5 => { use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use nonzero_ext::nonzero; let mut d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID); let mut d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID); let mut d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID); let d4 = Domain::new(DomainId::try_new("d4", "universal").unwrap()).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d3.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(3))); let params = QueryParams { pagination: Pagination { offset: 1, limit: Some(nonzero!(2_u64)), }, sorting: Sorting::by_metadata_key("rank".parse().unwrap()), fetch_size: FetchSize { fetch_size: Some(nonzero!(2_u64)), }, }; let selector = SelectorTuple::<Domain>::default(); let (output, _processed_items) = apply_query_postprocessing_ephemeral_with_budget( vec![d4, d3.clone(), d1, d2.clone()].into_iter(), selector, &params, QueryLimits::default(), None, ) .expect("postprocess"); let (batch, remaining, cursor) = output.into_parts(); assert!(cursor.is_none()); assert_eq!(remaining, 0); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, d2.id); assert_eq!(v[1].id, d3.id); });

    fn domain_with_query_payload(name: &str, payload_bytes: usize, rank: u64) -> Domain {
        let mut domain =
            Domain::new(DomainId::try_new(name, "universal").expect("domain id")).build(&ALICE_ID);
        domain.metadata_mut().insert(
            "payload".parse().expect("metadata key"),
            Json::new("x".repeat(payload_bytes)),
        );
        domain
            .metadata_mut()
            .insert("rank".parse().expect("metadata key"), Json::new(rank));
        domain
    }

    core_query_logical_case!(#[test] sync core_query_case_0014, "query_budget_enforces_the_shared_item_and_byte_limit", "query.rs", 14, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cad59b1d06ff0f56f496f9109fbb837779b1d34522d48bb2d256f1f8de49e666", "c28fce719a20c1336c304fca7f9be7e92c82e3dfab1ba10076ac3848d0327679", 3 => { let value = Permission::new("query_budget".to_owned(), Json::new("small")); let bytes = bounded_bare_encoded_len(&value, u64::MAX).expect("measure permission"); let budget = QueryExecutionBudget::from_weighted_limit(bytes, bytes, 1); assert_eq!(budget.max_items(), 1); assert_eq!(budget.max_bytes(), bytes); let error = QueryExecutionStats::default() .record_item(&value, Some(budget)) .expect_err("item and byte work must share one budget"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    fn root_account_alias(label: &str) -> iroha_data_model::account::AccountAlias {
        iroha_data_model::account::AccountAlias::domainless(
            label.parse().expect("alias label"),
            iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
        )
    }

    core_query_logical_case!(#[test] sync core_query_case_0015, "singular_alias_preflight_uses_the_index_and_rejects_large_account_before_clone", "query.rs", 15, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "02141c8df8fa549ad749b50aaa982e9b37549ae8485af3364d91ef1fe01f0aa8", "bd4af9755b08e40d80b2ed6cc2fd1fa6c627a9f88e2708fdc50dec5fde685a20", 1 => { let alias = root_account_alias("budgeted-alias"); let account_id = ALICE_ID.clone(); let mut metadata = iroha_data_model::metadata::Metadata::default(); metadata.insert( "oversized".parse().expect("metadata key"), Json::new("x".repeat(128 * 1024)), ); let account = Account::new(account_id.clone()) .with_metadata(metadata) .build(&account_id); let mut world = World::with([], [account], []); let selector = crate::sns::selector_for_account_alias( &alias, &iroha_data_model::nexus::DataSpaceCatalog::default(), ) .expect("SNS selector"); let address = iroha_data_model::account::AccountAddress::from_account_id(&account_id) .expect("account address"); let lease = iroha_data_model::sns::NameRecordV1::new( selector.clone(), account_id.clone(), vec![iroha_data_model::sns::NameControllerV1::account(&address)], 0, 0, u64::MAX, u64::MAX, u64::MAX, iroha_data_model::metadata::Metadata::default(), ); world.smart_contract_state_mut_for_testing().insert( crate::sns::record_storage_key(&selector), norito::codec::Encode::encode(&lease), ); world .account_aliases .insert(alias.clone(), account_id.clone()); world.account_rekey_records.insert( alias.clone(), iroha_data_model::account::rekey::AccountRekeyRecord::new( alias.clone(), account_id.clone(), ), ); let state = State::new_for_testing( world, Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = SingularQueryBox::FindAccountByAlias( iroha_data_model::query::account::prelude::FindAccountByAlias { alias }, ); let budget = QueryExecutionBudget::from_weighted_limit(512, 0, 1); let error = preflight_singular_source_materialization(&query, &state.view(), Some(budget)) .expect_err("large indexed account must fail before materialization"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    core_query_logical_case!(#[test] sync core_query_case_0016, "singular_alias_preflight_never_falls_back_to_a_world_scan", "query.rs", 16, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cecaf632f2be4babfdc45116ad53985523e435a6314d04396fb9ddba721af15a", "65f5850fe2226534715d828a71e67d909edae172abd0da3cf99f0bbd4cddf29f", 1 => { let alias = root_account_alias("unindexed-alias"); let account_id = ALICE_ID.clone(); let account = Account::new(account_id.clone()).build(&account_id); let world = World::with([], [account], []); let (replacement_id, replacement_value) = iroha_data_model::IntoKeyValue::into_key_value( Account::new(account_id.clone()) .with_label(Some(alias.clone())) .build(&account_id), ); let mut block = world.block(); { let mut transaction = block.transaction_without_telemetry( iroha_config::parameters::actual::LaneConfig::default(), 0, ); transaction.insert_account_for_testing(replacement_id, replacement_value); transaction.apply(); } block.commit(); let state = State::new_for_testing( world, Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = SingularQueryBox::FindAccountByAlias( iroha_data_model::query::account::prelude::FindAccountByAlias { alias }, ); let error = preflight_singular_source_materialization( &query, &state.view(), Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)), ) .expect_err("unindexed aliases must fail closed without scanning accounts"); assert!(matches!(error, Error::Conversion(_))); });

    core_query_logical_case!(#[test] sync core_query_case_0017, "proof_outcome_singular_query_is_dispatched_but_metered_ivm_fails_closed", "query.rs", 17, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "43555132f34a93b6fc1162f7af34b5dd7f77d1bb06cc6109b7bbade0af9a754e", "9b49c6ca04d69a079560d514347ce915c775c047948cdb1c8c3032b96c195539", 2 => { let state = State::new_for_testing( World::default(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = || { SingularQueryBox::FindSorafsProofOutcomeEvents( iroha_data_model::query::sorafs::prelude::FindSorafsProofOutcomeEvents { expected_finalized_cursor: None, after: None, limit: 1, }, ) }; let view = state.view(); let preflight_error = preflight_singular_source_materialization( &query(), &view, Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)), ) .expect_err("metered IVM query must reject decode-heavy materialization"); assert!( matches!( &preflight_error, Error::Conversion(message) if message.contains("SoraFS proof-outcome query") ), "unexpected preflight error: {preflight_error}" ); let dispatch_error = ExecuteSingularQuery::execute(query(), &view) .expect_err("empty test state has no finalized anchor"); assert!( matches!( &dispatch_error, Error::Conversion(message) if message.contains("require at least one committed block") ), "unexpected dispatch error: {dispatch_error}" ); });

    core_query_logical_case!(#[test] sync core_query_case_0018, "reputation_journal_query_is_dispatched_but_metered_ivm_fails_closed", "query.rs", 18, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fb12ab2c3eb685debb7c2baab6fc438ef90031db089a70803ededfa35de6b8a3", "4bbe10eeebf8b2f0032dd73eb74d680b04aceef011eb93ebc17d32b56f5dfdaf", 2 => { let state = State::new_for_testing( World::default(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = || { SingularQueryBox::FindSorafsReputationJournalEvents( iroha_data_model::query::sorafs::prelude::FindSorafsReputationJournalEvents { expected_finalized_cursor: None, after: None, limit: 1, }, ) }; let view = state.view(); let preflight_error = preflight_singular_source_materialization( &query(), &view, Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)), ) .expect_err("metered IVM query must reject decode-heavy materialization"); assert!( matches!( &preflight_error, Error::Conversion(message) if message.contains("SoraFS reputation-journal query") ), "unexpected preflight error: {preflight_error}" ); let dispatch_error = ExecuteSingularQuery::execute(query(), &view) .expect_err("empty test state has no finalized anchor"); assert!( matches!( &dispatch_error, Error::Conversion(message) if message.contains("latest finalized Kura block") ), "unexpected dispatch error: {dispatch_error}" ); });

    core_query_logical_case!(#[test] sync core_query_case_0019, "proof_outcome_lookup_is_dispatched_but_metered_ivm_fails_closed", "query.rs", 19, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "610c36308818282cf198a6e5e666c2e6b2d86ab173e3ea5bdc55ceabc2ca5ec1", "9b49c6ca04d69a079560d514347ce915c775c047948cdb1c8c3032b96c195539", 2 => { let state = State::new_for_testing( World::default(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = || { SingularQueryBox::FindSorafsProofOutcome( iroha_data_model::query::sorafs::prelude::FindSorafsProofOutcome { kind: iroha_data_model::sorafs::proof_ledger::ProofOutcomeKindV1::Pdp, identity_digest: [0x51; 32], expected_finalized_cursor: None, }, ) }; let view = state.view(); let preflight_error = preflight_singular_source_materialization( &query(), &view, Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)), ) .expect_err("metered IVM lookup must reject decode-heavy materialization"); assert!( matches!( &preflight_error, Error::Conversion(message) if message.contains("SoraFS proof-outcome query") ), "unexpected preflight error: {preflight_error}" ); let dispatch_error = ExecuteSingularQuery::execute(query(), &view) .expect_err("empty test state has no finalized anchor"); assert!( matches!( &dispatch_error, Error::Conversion(message) if message.contains("require at least one committed block") ), "unexpected dispatch error: {dispatch_error}" ); });

    core_query_logical_case!(#[test] sync core_query_case_0020, "singular_manifest_preflight_rejects_large_record_before_clone", "query.rs", 20, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6a54a9c5314ec4ba7ffd059a92ad534bc22b0702ef0f678b5d8ba30df48bcbdd", "bd4af9755b08e40d80b2ed6cc2fd1fa6c627a9f88e2708fdc50dec5fde685a20", 1 => { let code_hash = Hash::new(b"large-manifest"); let manifest = iroha_data_model::smart_contract::manifest::ContractManifest { seiyaku_name: Some("x".repeat(128 * 1024)), code_hash: Some(code_hash), abi_hash: None, compiler_fingerprint: None, features_bitmap: None, access_set_hints: None, entrypoints: None, states: None, error_codes: None, kotoba: None, provenance: None, }; let mut world = World::default(); world.contract_manifests.insert(code_hash, manifest); let state = State::new_for_testing( world, Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = SingularQueryBox::FindContractManifestByCodeHash( iroha_data_model::query::smart_contract::prelude::FindContractManifestByCodeHash { code_hash, }, ); let error = preflight_singular_source_materialization( &query, &state.view(), Some(QueryExecutionBudget::from_weighted_limit(512, 0, 1)), ) .expect_err("large manifest must fail before materialization"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    core_query_logical_case!(#[test] sync core_query_case_0021, "singular_preflight_work_is_charged_and_exact_budget_passes", "query.rs", 21, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "925886e2c933e83281b6293e300b24fca683cd55e7a5b9f4621d3ed4604877c4", "ff9f8565bf150a327477ee10698d4825fdda3752cf2fbc06220b519b1d247b72", 4 => { let code_hash = Hash::new(b"metered-manifest"); let manifest = iroha_data_model::smart_contract::manifest::ContractManifest { seiyaku_name: Some("metered".repeat(32)), code_hash: Some(code_hash), abi_hash: None, compiler_fingerprint: None, features_bitmap: None, access_set_hints: None, entrypoints: None, states: None, error_codes: None, kotoba: None, provenance: None, }; let mut world = World::default(); world.contract_manifests.insert(code_hash, manifest.clone()); let state = State::new_for_testing( world, Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), ); let query = SingularQueryBox::FindContractManifestByCodeHash( iroha_data_model::query::smart_contract::prelude::FindContractManifestByCodeHash { code_hash, }, ); let output = SingularQueryOutputBox::ContractManifest(manifest.clone()); let response = QueryResponse::Singular(output.clone()); let source_bytes = bounded_bare_encoded_len(&manifest, u64::MAX).expect("measure borrowed manifest"); let output_bytes = bounded_bare_encoded_len(&output, u64::MAX).expect("measure generic output"); let response_bytes = bounded_framed_encoded_len(&response, u64::MAX).expect("measure framed response"); let exact_units = 1_u64 .saturating_add(source_bytes) .saturating_add(output_bytes) .saturating_add(response_bytes); let tight_budget = QueryExecutionBudget::from_weighted_limit( exact_units.saturating_sub(source_bytes).saturating_sub(1), 1, 1, ); let measured = preflight_singular_source_materialization(&query, &state.view(), Some(tight_budget)) .expect("borrowed source fits the initial preflight window"); assert_eq!(measured, source_bytes); let mut tight_stats = QueryExecutionStats::default(); tight_stats .record_preflighted_item(measured, Some(tight_budget)) .expect("item and preflight source fit before owned materialization"); tight_stats .record_value_bytes(&output, Some(tight_budget)) .expect("generic output still fits"); assert!(matches!( tight_stats.record_response(&response, Some(tight_budget)), Err(Error::GasBudgetExceeded) )); let exact_budget = QueryExecutionBudget::from_weighted_limit(exact_units, 1, 1); let measured = preflight_singular_source_materialization(&query, &state.view(), Some(exact_budget)) .expect("exact budget admits borrowed source"); let mut exact_stats = QueryExecutionStats::default(); exact_stats .record_preflighted_item(measured, Some(exact_budget)) .expect("charge borrowed source"); exact_stats .record_value_bytes(&output, Some(exact_budget)) .expect("charge generic output"); exact_stats .record_response(&response, Some(exact_budget)) .expect("charge framed response"); assert_eq!(exact_stats.processed_items(), 1); assert_eq!(exact_stats.processed_bytes(), exact_units - 1); });

    core_query_logical_case!(#[test] sync core_query_case_0022, "ephemeral_offset_charges_bytes_for_skipped_values", "query.rs", 22, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "90bc3ef3330bb32cce1d30947ee6db0ace9d9bb6cbe0db025b9774dfd1ae43b9", "bd4af9755b08e40d80b2ed6cc2fd1fa6c627a9f88e2708fdc50dec5fde685a20", 1 => { let oversized = domain_with_query_payload("oversized", 128 * 1024, 0); let retained = domain_with_query_payload("retained", 8, 1); let oversized_bytes = bounded_bare_encoded_len(&oversized, u64::MAX).expect("measure oversized domain"); let params = QueryParams { pagination: Pagination::new(None, 1), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), ..QueryParams::default() }; let budget = QueryExecutionBudget::from_weighted_limit(oversized_bytes.saturating_sub(1), 0, 1); let error = apply_query_postprocessing_ephemeral_with_budget( vec![oversized, retained].into_iter(), SelectorTuple::default(), &params, QueryLimits::new(2), Some(budget), ) .expect_err("an oversized skipped value must exhaust the byte budget"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    core_query_logical_case!(#[test] sync core_query_case_0023, "ephemeral_sort_rejects_oversized_values_before_retaining_them", "query.rs", 23, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "79acb363842311c96f02baa9876f0d51b472c26a7b49eb9e90767a9693249f31", "bd4af9755b08e40d80b2ed6cc2fd1fa6c627a9f88e2708fdc50dec5fde685a20", 1 => { let oversized = domain_with_query_payload("oversized-sort", 128 * 1024, 2); let small = domain_with_query_payload("small-sort", 8, 1); let oversized_bytes = bounded_bare_encoded_len(&oversized, u64::MAX).expect("measure oversized domain"); let params = QueryParams { sorting: Sorting::by_metadata_key("rank".parse().expect("sort key")), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), ..QueryParams::default() }; let budget = QueryExecutionBudget::from_weighted_limit(oversized_bytes, 1, 1); let error = apply_query_postprocessing_ephemeral_with_budget( vec![oversized, small].into_iter(), SelectorTuple::default(), &params, QueryLimits::new(2), Some(budget), ) .expect_err("sorting must meter a value before inserting it into the heap"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    #[derive(norito::derive::NoritoSerialize)]
    struct CountingTiebreakValue {
        id: u8,
    }

    static TIEBREAK_DERIVATIONS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    impl SortableQueryOutput for CountingTiebreakValue {
        type TiebreakKey = Vec<u8>;

        fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
            None
        }

        fn tiebreak_key(&self) -> Self::TiebreakKey {
            TIEBREAK_DERIVATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            vec![self.id; 16 * 1024]
        }

        fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
            let encoded = 8_u64.saturating_add(16 * 1024);
            (encoded <= limit)
                .then_some(encoded)
                .ok_or(Error::GasBudgetExceeded)
        }
    }

    core_query_logical_case!(#[test] sync core_query_case_0024, "ephemeral_sort_derives_and_charges_each_large_tiebreak_key_once", "query.rs", 24, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e8b9ccc9a24c47b86820d13c52df248d6029c1f8188b6d0b7651e057b96bcced", "7dcb9c8266cbdb1ef0586afc3ed75e0ca3732cb954cef4688fbfdb0c2f288b73", 4 => { TIEBREAK_DERIVATIONS.store(0, std::sync::atomic::Ordering::Relaxed); let mut stats = QueryExecutionStats::default(); let values = (0_u8..32).map(|id| CountingTiebreakValue { id }); let budget = QueryExecutionBudget::from_weighted_limit(2_000_000, 1, 1); let (sorted, count) = collect_ephemeral_sorted_prefix( values, &"unused".parse().expect("sort key"), SortOrder::Asc, 16, Some(budget), &mut stats, ) .expect("sort values with precomputed keys"); assert_eq!(count, 32); assert_eq!(sorted.len(), 16); assert_eq!( TIEBREAK_DERIVATIONS.load(std::sync::atomic::Ordering::Relaxed), 32, "sorting comparisons must reuse the one admitted key per item", ); assert!(stats.processed_bytes() >= 32 * 16 * 1024); });

    core_query_logical_case!(#[test] sync core_query_case_0025, "ephemeral_sort_rejects_large_tiebreak_key_before_materialization", "query.rs", 25, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a58739a24978f92f23fafa8a86a4ce8fc7061a61efa1eced0d22eddd24753e3f", "eb35f7c7c7b88d80710ba804c30c1eba7dad3bc084a6f2871520255e5c55d262", 2 => { TIEBREAK_DERIVATIONS.store(0, std::sync::atomic::Ordering::Relaxed); let value = CountingTiebreakValue { id: 7 }; let item_bytes = bounded_bare_encoded_len(&value, u64::MAX).expect("measure item"); let key_bytes = value .bounded_tiebreak_key_len(u64::MAX) .expect("measure tiebreak key"); let budget = QueryExecutionBudget::from_weighted_limit( item_bytes.saturating_add(key_bytes).saturating_sub(1), 0, 1, ); let mut stats = QueryExecutionStats::default(); stats .record_item(&value, Some(budget)) .expect("item fits before its large key"); let error = materialize_admitted_tiebreak_key(&value, &mut stats, Some(budget)) .expect_err("oversized key must fail its allocation-free preflight"); assert!(matches!(error, Error::GasBudgetExceeded)); assert_eq!( TIEBREAK_DERIVATIONS.load(std::sync::atomic::Ordering::Relaxed), 0, "rejected keys must never be constructed", ); });

    core_query_logical_case!(#[test] sync core_query_case_0026, "singular_response_is_measured_before_host_serialization", "query.rs", 26, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c807b02cc9cf517d4d20673ee41ce259cc35afe9ec72647807b927db25e18a58", "522ce08b09da0995c41b98674d20ce305b3ae3a89579c83d59f56b000c0e82bf", 2 => { let domain = domain_with_query_payload("singular-budget", 64 * 1024, 0); let output = SingularQueryOutputBox::Domain(domain); let response = QueryResponse::Singular(output.clone()); let item_bytes = bounded_bare_encoded_len(&output, u64::MAX).expect("measure singular output"); let response_bytes = bounded_framed_encoded_len(&response, u64::MAX).expect("measure query response"); assert_eq!( response_bytes, u64::try_from( norito::to_bytes(&response) .expect("encode query response") .len() ) .expect("response length fits u64"), "manual Norito framing measurement must match the canonical codec", ); let budget = QueryExecutionBudget::from_weighted_limit( item_bytes.saturating_add(response_bytes).saturating_sub(1), 0, 1, ); let mut stats = QueryExecutionStats::default(); stats .record_item(&output, Some(budget)) .expect("singular item alone fits"); let error = stats .record_response(&response, Some(budget)) .expect_err("framed response must be admitted before serialization"); assert!(matches!(error, Error::GasBudgetExceeded)); });

    core_query_logical_case!(#[test] sync core_query_case_0027, "query_budget_allows_a_legitimate_offset_page", "query.rs", 27, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "143e8b8ed860a8752271aa52a569e5702d22661a7e3c7e493aaff37ba18e06ab", "ade2d404ead55f07ca0b63ff58ceec2f701fb78c88f5a90e4c2a8aee54d6e972", 4 => { let skipped = domain_with_query_payload("skip-ok", 16, 0); let first = domain_with_query_payload("first-ok", 16, 1); let second = domain_with_query_payload("second-ok", 16, 2); let byte_budget = [&skipped, &first, &second] .into_iter() .map(|value| bounded_bare_encoded_len(value, u64::MAX).expect("measure domain")) .fold(0_u64, u64::saturating_add); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 1), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), ..QueryParams::default() }; let budget = QueryExecutionBudget::from_weighted_limit(byte_budget.saturating_add(2), 1, 1); let (output, stats) = apply_query_postprocessing_ephemeral_with_budget( vec![skipped, first.clone(), second.clone()].into_iter(), SelectorTuple::default(), &params, QueryLimits::new(3), Some(budget), ) .expect("legitimate offset page should fit its exact budget"); let iterable_response = QueryResponse::Iterable(output.clone()); assert_eq!( bounded_framed_encoded_len(&iterable_response, u64::MAX) .expect("measure iterable response"), u64::try_from( norito::to_bytes(&iterable_response) .expect("encode iterable response") .len(), ) .expect("response length fits u64"), "iterable framing measurement must match the canonical codec", ); assert_eq!(stats.processed_items(), 2); assert_eq!(stats.processed_bytes(), byte_budget); assert_eq!( domain_ids_from_batch(output.batch), vec![first.id, second.id] ); });

    #[tokio::test]
    async fn ephemeral_unsorted_query_returns_first_batch_and_remaining_without_cursor() {
        use iroha_data_model::{
            domain::Domain,
            query::parameters::{FetchSize, Pagination, QueryParams, Sorting},
        };
        use nonzero_ext::nonzero;

        let d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID);
        let d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID);
        let d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID);

        let params = QueryParams {
            pagination: Pagination::default(),
            sorting: Sorting::default(),
            fetch_size: FetchSize {
                fetch_size: Some(nonzero!(2_u64)),
            },
        };
        let selector = SelectorTuple::<Domain>::default();

        let (output, stats) = apply_query_postprocessing_ephemeral_with_budget(
            vec![d1.clone(), d2.clone(), d3].into_iter(),
            selector,
            &params,
            QueryLimits::default(),
            None,
        )
        .expect("postprocess");

        let (batch, remaining, cursor) = output.into_parts();
        assert!(cursor.is_none());
        assert_eq!(remaining, 1);
        assert_eq!(stats.processed_items(), 3);
        assert_eq!(domain_ids_from_batch(batch), vec![d1.id, d2.id]);
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0028, "ephemeral_unsorted_bounded_count_stops_after_probe_item", "query.rs", 29, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "99da8c2c7116697c568ca3a15219ed06c7d45355bf9c1f1a212334d6de7b0351", "646f26a0279961a89a8f5e8283689695a18b0e558f394c5e5ee5086efa4017fd", 6 => { use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use nonzero_ext::nonzero; let d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID); let d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID); let d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID); let d4 = Domain::new(DomainId::try_new("d4", "universal").unwrap()).build(&ALICE_ID); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize { fetch_size: Some(nonzero!(2_u64)), }, }; let selector = SelectorTuple::<Domain>::default(); let (output, stats) = apply_query_postprocessing_ephemeral_with_budget( vec![d1.clone(), d2.clone(), d3, d4].into_iter(), selector, &params, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), None, ) .expect("postprocess"); assert_eq!(output.remaining_items, None); assert!(output.has_more); let (batch, remaining_hint, cursor) = output.into_parts(); assert!(cursor.is_none()); assert_eq!(remaining_hint, 0); assert_eq!(stats.processed_items(), 3); assert_eq!(domain_ids_from_batch(batch), vec![d1.id, d2.id]); });

    #[tokio::test]
    async fn stored_unsorted_bounded_cursor_materializes_owned_tail_without_exact_count() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use iroha_data_model::{
            domain::Domain,
            query::parameters::{FetchSize, Pagination, QueryParams, Sorting},
        };
        use nonzero_ext::nonzero;

        let domains = ["d1", "d2", "d3", "d4", "d5"]
            .into_iter()
            .map(|name| Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID))
            .collect::<Vec<_>>();
        let expected_ids = domains
            .iter()
            .map(|domain| domain.id.clone())
            .collect::<Vec<_>>();
        let visited = Arc::new(AtomicUsize::new(0));
        let visited_for_iter = Arc::clone(&visited);
        let iter = domains.into_iter().inspect(move |_| {
            visited_for_iter.fetch_add(1, Ordering::SeqCst);
        });

        let params = QueryParams {
            pagination: Pagination::default(),
            sorting: Sorting::default(),
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
        };
        let prepared = prepare_stored_unsorted_bounded_start(
            iter,
            SelectorTuple::<Domain>::default(),
            &params,
            QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        )
        .expect("bounded prepared start");

        assert_eq!(
            visited.load(Ordering::SeqCst),
            expected_ids.len(),
            "stored bounded start must own the continuation tail before inserting it into the shared live query store"
        );
        assert_eq!(prepared.remaining_items, None);
        assert!(prepared.deferred_continuation.is_some());

        let handle = LiveQueryStore::start_test();
        let first = handle
            .handle_iter_start_prepared(prepared, &ALICE_ID, None)
            .expect("store prepared");
        assert_eq!(first.remaining_items, None);
        assert!(first.has_more);
        let (first_batch, first_remaining_hint, cursor) = first.into_parts();
        assert_eq!(first_remaining_hint, 0);
        assert_eq!(
            domain_ids_from_batch(first_batch),
            expected_ids[0..2].to_vec()
        );

        let second = handle
            .handle_iter_continue(cursor.expect("first cursor"), &ALICE_ID)
            .expect("second page");
        assert_eq!(second.remaining_items, None);
        assert!(second.has_more);
        let (second_batch, _, cursor) = second.into_parts();
        assert_eq!(
            domain_ids_from_batch(second_batch),
            expected_ids[2..4].to_vec()
        );

        let third = handle
            .handle_iter_continue(cursor.expect("second cursor"), &ALICE_ID)
            .expect("third page");
        assert_eq!(third.remaining_items, None);
        assert!(!third.has_more);
        let (third_batch, _, cursor) = third.into_parts();
        assert!(cursor.is_none());
        assert_eq!(
            domain_ids_from_batch(third_batch),
            expected_ids[4..5].to_vec()
        );
        assert_eq!(
            visited.load(Ordering::SeqCst),
            expected_ids.len(),
            "continuations should not revisit the source iterator"
        );
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0029, "stored_unsorted_bounded_cursor_rejects_tail_above_hard_item_bound", "query.rs", 31, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "76ae4078d991b2eb7264ac75c89539a0e85c0b1fccbd3dfdc23b697fe39b1188", "2de1b0ae7c9651c28f1c58ddbcbd04e1e807adfd2fd893013a236c847f03e771", 1 => { use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use nonzero_ext::nonzero; let domain = Domain::new(DomainId::try_new("bounded", "universal").unwrap()).build(&ALICE_ID); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let result = prepare_stored_unsorted_bounded_start( std::iter::repeat_n(domain, MAX_STORED_QUERY_RETAINED_ITEMS.saturating_add(2)), SelectorTuple::<Domain>::default(), &params, QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded), ); let error = match result { Ok(_) => panic!("a generic cursor must not retain an unbounded state tail"), Err(error) => error, }; assert_eq!(error, Error::CapacityLimit); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0030, "stored_unsorted_bounded_cursor_rejects_tail_above_hard_byte_bound", "query.rs", 32, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "047faf1184d19b88cf12520217a7f2a0a6ae8b8e9b9d57ea32894f237c783be1", "2de1b0ae7c9651c28f1c58ddbcbd04e1e807adfd2fd893013a236c847f03e771", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use nonzero_ext::nonzero; let first = domain_with_query_payload("bounded-first", 8, 0); let oversized = domain_with_query_payload( "bounded-oversized", usize::try_from(MAX_STORED_QUERY_RETAINED_BYTES) .expect("retained-byte bound fits usize") .saturating_add(1), 1, ); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let result = prepare_stored_unsorted_bounded_start( [first, oversized].into_iter(), SelectorTuple::<Domain>::default(), &params, QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded), ); let error = match result { Ok(_) => panic!("a generic cursor must not retain an oversized state tail"), Err(error) => error, }; assert_eq!(error, Error::CapacityLimit); });

    #[tokio::test]
    async fn stored_unsorted_bounded_replay_cursor_does_not_materialize_tail_on_start() {
        use std::sync::{
            Arc, Weak,
            atomic::{AtomicUsize, Ordering},
        };

        use iroha_data_model::{
            domain::Domain,
            query::{
                domain::prelude::FindDomains,
                dsl::CompoundPredicate,
                parameters::{FetchSize, Pagination, QueryParams, Sorting},
            },
        };
        use nonzero_ext::nonzero;

        let domains = ["d1", "d2", "d3", "d4", "d5"]
            .into_iter()
            .map(|name| Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID))
            .collect::<Vec<_>>();
        let expected_ids = domains
            .iter()
            .map(|domain| domain.id.clone())
            .collect::<Vec<_>>();
        let visited = Arc::new(AtomicUsize::new(0));
        let visited_for_iter = Arc::clone(&visited);
        let iter = domains.into_iter().inspect(move |_| {
            visited_for_iter.fetch_add(1, Ordering::SeqCst);
        });

        let params = QueryParams {
            pagination: Pagination::default(),
            sorting: Sorting::default(),
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
        };
        let prepared = prepare_stored_unsorted_bounded_replay_start(
            iter,
            FindDomains,
            CompoundPredicate::PASS,
            SelectorTuple::<Domain>::default(),
            &params,
            QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
            Weak::<State>::new(),
        )
        .expect("bounded replay prepared start");

        assert_eq!(
            visited.load(Ordering::SeqCst),
            3,
            "replay-backed bounded start should consume only the first batch plus a probe"
        );

        let handle = LiveQueryStore::start_test();
        let first = handle
            .handle_iter_start_paged_prepared(prepared, &ALICE_ID, None)
            .expect("store prepared");
        assert_eq!(first.remaining_items, None);
        assert!(first.has_more);
        let (first_batch, first_remaining_hint, cursor) = first.into_parts();
        assert_eq!(first_remaining_hint, 0);
        assert_eq!(
            domain_ids_from_batch(first_batch),
            expected_ids[0..2].to_vec()
        );
        assert_eq!(
            visited.load(Ordering::SeqCst),
            3,
            "storing the cursor must not force tail materialization"
        );

        let err = handle
            .handle_iter_continue(cursor.expect("first cursor"), &ALICE_ID)
            .expect_err("missing replay state expires the cursor");
        assert!(matches!(err, Error::Expired));
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0031, "stored_unsorted_bounded_replay_limit_boundary_does_not_probe_or_store_cursor", "query.rs", 34, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "f1c61d40a05812d42c93757464ac96b24bee6d032d8cc4427ca18095ee6f3417", "d1320724b3d84b0b6ee5033adbf6c2f8222ee544e8655262a1dec4eacf606d6d", 7 => { use std::sync::{ Arc, Weak, atomic::{AtomicUsize, Ordering}, }; use iroha_data_model::{ domain::Domain, query::{ domain::prelude::FindDomains, dsl::CompoundPredicate, parameters::{FetchSize, Pagination, QueryParams, Sorting}, }, }; use nonzero_ext::nonzero; let domains = ["d1", "d2", "d3", "d4", "d5"] .into_iter() .map(|name| Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID)) .collect::<Vec<_>>(); let expected_ids = domains .iter() .map(|domain| domain.id.clone()) .collect::<Vec<_>>(); let visited = Arc::new(AtomicUsize::new(0)); let visited_for_iter = Arc::clone(&visited); let iter = domains.into_iter().inspect(move |_| { visited_for_iter.fetch_add(1, Ordering::SeqCst); }); let params = QueryParams { pagination: Pagination { limit: Some(nonzero!(2_u64)), offset: 1, }, sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(5_u64))), }; let prepared = prepare_stored_unsorted_bounded_replay_start( iter, FindDomains, CompoundPredicate::PASS, SelectorTuple::<Domain>::default(), &params, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), Weak::<State>::new(), ) .expect("bounded replay prepared start"); assert_eq!( visited.load(Ordering::SeqCst), 3, "explicit limit should consume offset plus the requested rows and skip the probe" ); assert!(prepared.paged_continuation.is_none()); let handle = LiveQueryStore::start_test(); let first = handle .handle_iter_start_paged_prepared(prepared, &ALICE_ID, None) .expect("store prepared"); assert_eq!(first.remaining_items, None); assert!(!first.has_more); let (first_batch, first_remaining_hint, cursor) = first.into_parts(); assert_eq!(first_remaining_hint, 0); assert!(cursor.is_none()); assert_eq!( domain_ids_from_batch(first_batch), expected_ids[1..3].to_vec() ); });

    #[tokio::test]
    async fn collect_unsorted_bounded_page_rejects_returned_offset_at_limit_without_reading() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use iroha_data_model::{
            domain::Domain,
            query::parameters::{FetchSize, Pagination, QueryParams, Sorting},
        };
        use nonzero_ext::nonzero;

        let visited = Arc::new(AtomicUsize::new(0));
        let visited_for_iter = Arc::clone(&visited);
        let iter = ["d1", "d2", "d3"].into_iter().map(move |name| {
            visited_for_iter.fetch_add(1, Ordering::SeqCst);
            Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID)
        });
        let params = QueryParams {
            pagination: Pagination {
                limit: Some(nonzero!(2_u64)),
                offset: 0,
            },
            sorting: Sorting::default(),
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
        };

        let err = collect_unsorted_bounded_page(
            iter,
            SelectorTuple::<Domain>::default(),
            &params,
            QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
            2,
        )
        .expect_err("cursor at the limit is done");

        assert!(matches!(err, Error::CursorDone));
        assert_eq!(
            visited.load(Ordering::SeqCst),
            0,
            "limit-exhausted continuations must fail before reading source rows"
        );
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0032, "collect_unsorted_bounded_page_rejects_oversized_fetch_without_reading", "query.rs", 36, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "c1058dc1a74a07c21ce75d6729cf2ee7bb4532311c8f31fa0823fae5c5f981f0", "907f6f2af290291806e75ac0078832c0e93d636fa3d99b8969380a9f025d0b18", 2 => { use std::sync::{ Arc, atomic::{AtomicUsize, Ordering}, }; use iroha_data_model::{ domain::Domain, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use nonzero_ext::nonzero; let visited = Arc::new(AtomicUsize::new(0)); let visited_for_iter = Arc::clone(&visited); let iter = ["d1", "d2", "d3"].into_iter().map(move |name| { visited_for_iter.fetch_add(1, Ordering::SeqCst); Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID) }); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let err = collect_unsorted_bounded_page( iter, SelectorTuple::<Domain>::default(), &params, QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded), 0, ) .expect_err("oversized fetch should fail"); assert!(matches!(err, Error::FetchSizeTooBig)); assert_eq!( visited.load(Ordering::SeqCst), 0, "fetch-size abuse must fail before reading source rows" ); });

    fn domain_ids_from_batch(
        batch: iroha_data_model::query::QueryOutputBatchBoxTuple,
    ) -> Vec<DomainId> {
        let mut tuple_iter = batch.into_iter();
        match tuple_iter.next().expect("slice") {
            iroha_data_model::query::QueryOutputBatchBox::Domain(v) => {
                v.into_iter().map(|domain| domain.id).collect()
            }
            other => panic!("unexpected batch variant: {other:?}"),
        }
    }

    fn sample_sorted_domains() -> Vec<Domain> {
        let mut d1 = Domain::new(DomainId::try_new("d1", "universal").unwrap()).build(&ALICE_ID);
        let mut d2 = Domain::new(DomainId::try_new("d2", "universal").unwrap()).build(&ALICE_ID);
        let mut d3 = Domain::new(DomainId::try_new("d3", "universal").unwrap()).build(&ALICE_ID);
        let mut d4 = Domain::new(DomainId::try_new("d4", "universal").unwrap()).build(&ALICE_ID);
        let mut d5 = Domain::new(DomainId::try_new("d5", "universal").unwrap()).build(&ALICE_ID);
        let d6 = Domain::new(DomainId::try_new("d6", "universal").unwrap()).build(&ALICE_ID);

        d1.metadata_mut()
            .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));
        d2.metadata_mut()
            .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
        d3.metadata_mut()
            .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
        d4.metadata_mut()
            .insert("rank".parse().unwrap(), Json::from(norito::json!(3)));
        d5.metadata_mut()
            .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));

        vec![d6, d5, d4, d3, d2, d1]
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0033, "stored_sorted_fast_start_matches_legacy_first_batch_variants", "query.rs", 37, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "d9d0fc13023c612a9dc1be6ec3b89de3316d83357518ddec65f7b7896c1602f7", "8d34f779e1556509b0e4f831cc9325d0dc5e6d41c4c57a59c0a60f8baafb6dba", 3 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use std::num::NonZeroU64; let cases = [ (0_u64, None, 1_u64), (0_u64, None, 2_u64), (1_u64, None, 2_u64), (1_u64, Some(3_u64), 2_u64), (2_u64, Some(3_u64), 1_u64), (3_u64, Some(2_u64), 2_u64), ]; for (offset, limit, fetch_size) in cases { let params = QueryParams { pagination: Pagination { offset, limit: limit.and_then(NonZeroU64::new), }, sorting: Sorting::by_metadata_key("rank".parse().unwrap()), fetch_size: FetchSize::new(Some( NonZeroU64::new(fetch_size).expect("non-zero fetch size"), )), }; let selector = SelectorTuple::<Domain>::default(); let mut historical = apply_query_postprocessing( sample_sorted_domains().into_iter(), selector.clone(), &params, QueryLimits::default(), ) .expect("historical path"); let (legacy_first_batch, legacy_next) = historical.next_batch(0).expect("historical first"); let legacy_remaining = historical.remaining(); let fast = stored_sorted_fast_start_params(&params, QueryLimits::default()) .expect("fast path selection") .expect("fast path should be available for this test"); let prepared = prepare_stored_sorted_start( sample_sorted_domains().into_iter(), selector, fast, None, ) .expect("prepared start"); assert_eq!( domain_ids_from_batch(prepared.first_batch), domain_ids_from_batch(legacy_first_batch), "offset={offset} limit={limit:?} fetch={fetch_size}" ); assert_eq!( prepared.remaining_items, legacy_remaining, "offset={offset} limit={limit:?} fetch={fetch_size}" ); assert_eq!( prepared.deferred_continuation.is_some(), legacy_next.is_some(), "offset={offset} limit={limit:?} fetch={fetch_size}" ); } });

    core_query_logical_case!(#[tokio::test] async core_query_case_0034, "deferred_stored_start_first_continue_preserves_global_order", "query.rs", 38, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "ca9f8f1d10c2dcdfa5726d0bbb359d5b212e028ca9c00a2d00f1d055c1d8cf00", "7cf349e748b6f1f9ca8a7bdaef2291c65520f39c10fbeb0f91c5a97c73c956bf", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use nonzero_ext::nonzero; let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::by_metadata_key("rank".parse().unwrap()), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let selector = SelectorTuple::<Domain>::default(); let mut historical = apply_query_postprocessing( sample_sorted_domains().into_iter(), selector.clone(), &params, QueryLimits::default(), ) .expect("historical path"); let (_legacy_first, legacy_cursor) = historical.next_batch(0).expect("historical first"); let expected_cursor = legacy_cursor.expect("historical continuation"); let (legacy_second, _legacy_next) = historical .next_batch(expected_cursor.get()) .expect("historical second"); let expected_second_ids = domain_ids_from_batch(legacy_second); let fast = stored_sorted_fast_start_params(&params, QueryLimits::default()) .expect("fast path selection") .expect("fast path should be available"); let prepared = prepare_stored_sorted_start(sample_sorted_domains().into_iter(), selector, fast, None) .expect("prepared start"); let handle = LiveQueryStore::start_test(); let (_batch, _remaining, cursor) = handle .handle_iter_start_prepared(prepared, &ALICE_ID, None) .expect("store prepared") .into_parts(); let cursor = cursor.expect("cursor"); let next = handle .handle_iter_continue(cursor, &ALICE_ID) .expect("first continuation") .into_parts(); assert_eq!(domain_ids_from_batch(next.0), expected_second_ids); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0035, "validate_for_ivm_uses_validator", "query.rs", 39, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e0fa18d62be13f5ccfa9fec2b4a6adbd3e8c037d9729f47f9382e0e73344d968", "c337e9ec36aa6ee8743f28b2271a804c70e56e511878f1c9bbc9a44abecc26fe", 2 => { struct DummyValidator { authority: AccountId, validated: bool, } impl IvmQueryValidator for DummyValidator { fn authority(&self) -> &AccountId { &self.authority } fn validate_query( &mut self, authority: &AccountId, _query: &QueryRequest, ) -> Result<(), ValidationFail> { assert_eq!(authority, &self.authority); self.validated = true; Ok(()) } } let mut validator = DummyValidator { authority: ALICE_ID.clone(), validated: false, }; let query = QueryRequest::Singular(FindParameters.into()); ValidQueryRequest::validate_for_ivm(query, &mut validator, QueryLimits::default())?; assert!(validator.validated); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0036, "validate_for_ivm_rejects_continue", "query.rs", 40, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "263c0d74e0d156f700c76606b6396b10e3485e4eece745ff13e92d33ec489346", "ff9a3f7f37ee9a171403485eee0e696f225029a8888c1c4e1b98164d2be27401", 1 => { use iroha_data_model::query::parameters::ForwardCursor; struct DummyValidator { authority: AccountId, } impl IvmQueryValidator for DummyValidator { fn authority(&self) -> &AccountId { &self.authority } fn validate_query( &mut self, _authority: &AccountId, _query: &QueryRequest, ) -> Result<(), ValidationFail> { Ok(()) } } let mut validator = DummyValidator { authority: ALICE_ID.clone(), }; let cursor = ForwardCursor { query: "ivm-cursor".to_string(), cursor: nonzero!(1_u64), gas_budget: None, }; let request = QueryRequest::Continue(cursor); let err = match ValidQueryRequest::validate_for_ivm( request, &mut validator, QueryLimits::default(), ) { Ok(_) => panic!("IVM must reject query continuations"), Err(err) => err, }; assert!(matches!(err, ValidationFail::NotPermitted(msg) if msg.contains("Continue"))); });

    fn world_with_test_domains() -> World {
        let domain_id = DomainId::try_new("wonderland", "universal").expect("Valid");
        let domain = Domain::new(domain_id).build(&ALICE_ID);
        let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
        let asset_definition_id =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "rose".parse().unwrap(),
            );
        let asset_definition = AssetDefinition::numeric(
            asset_definition_id,
            "rose".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&ALICE_ID);
        with_global_reader(
            World::with([domain], [account], [asset_definition]),
            &ALICE_ID,
        )
    }

    #[cfg(feature = "bls")]
    fn bls_test_keypair() -> KeyPair {
        checked_keypair_with_algorithm(Algorithm::BlsNormal)
    }

    #[cfg(not(feature = "bls"))]
    fn bls_test_keypair() -> KeyPair {
        checked_keypair()
    }

    fn state_with_test_blocks_and_transactions(
        blocks: u64,
        valid_tx_per_block: usize,
        invalid_tx_per_block: usize,
    ) -> Result<State> {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new(world_with_test_domains(), kura.clone(), query_handle);
        {
            let (max_clock_drift, tx_limits) = {
                let state_view = state.world.view();
                let params = state_view.parameters();
                (params.sumeragi().max_clock_drift(), params.transaction())
            };
            let crypto_cfg = state.crypto();

            let valid_tx = {
                let ok_instruction = Log::new(iroha_logger::Level::INFO, "pass".into());
                let tx = TransactionBuilder::new(
                    state.network_id,
                    ALICE_ID.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([ok_instruction])
                .sign(ALICE_KEYPAIR.private_key());
                AcceptedTransaction::accept(
                    tx,
                    &state.network_id,
                    max_clock_drift,
                    tx_limits,
                    crypto_cfg.as_ref(),
                )?
            };
            let invalid_tx = {
                let fail_isi = Unregister::domain(DomainId::try_new("dummy", "universal").unwrap());
                let tx = TransactionBuilder::new(
                    state.network_id,
                    ALICE_ID.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([fail_isi.clone(), fail_isi])
                .sign(ALICE_KEYPAIR.private_key());
                AcceptedTransaction::accept(
                    tx,
                    &state.network_id,
                    max_clock_drift,
                    tx_limits,
                    crypto_cfg.as_ref(),
                )?
            };

            let mut transactions = vec![valid_tx; valid_tx_per_block];
            transactions.append(&mut vec![invalid_tx; invalid_tx_per_block]);

            let (peer_public_key, peer_private_key) = bls_test_keypair().into_parts();
            let peer_id = PeerId::new(peer_public_key);
            let topology = Topology::new(vec![peer_id]);
            let unverified_first_block = BlockBuilder::new(transactions.clone())
                .chain(0, state.view().latest_block().as_deref())
                .sign(&peer_private_key)
                .unpack(|_| {});
            let mut state_block = state.block(unverified_first_block.header());
            let first_block = unverified_first_block
                .validate_and_record_transactions(&mut state_block)
                .unpack(|_| {})
                .commit(&topology)
                .unpack(|_| {})
                .unwrap();

            let _events = state_block.apply(&first_block, topology.as_ref().to_owned());
            kura.store_block(first_block).expect("store first block");
            state_block.commit().unwrap();

            for _ in 1u64..blocks {
                let unverified_block = BlockBuilder::new(transactions.clone())
                    .chain(0, state.view().latest_block().as_deref())
                    .sign(&peer_private_key)
                    .unpack(|_| {});
                let mut state_block = state.block(unverified_block.header());

                let block = unverified_block
                    .validate_and_record_transactions(&mut state_block)
                    .unpack(|_| {})
                    .commit(&topology)
                    .unpack(|_| {})
                    .expect("Block is valid");

                let _events = state_block.apply(&block, topology.as_ref().to_owned());
                kura.store_block(block).expect("store block");
                state_block.commit().unwrap();
            }
        }

        Ok(state)
    }

    core_query_logical_case!(#[tokio::test] async core_query_case_0037, "iter_dispatch_sorts_and_paginates_end_to_end", "query.rs", 41, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "ccc9252eecb22efe1f966794c86bba611e0f7094ad4f6bf06f5e5544256fb47f", "d48279f856568e5887903655a2de0f34cdaf2ec439e6c9279fd62e16d3467947", 6 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; let d1_id: DomainId = DomainId::try_new("d1", "universal").unwrap(); let d2_id: DomainId = DomainId::try_new("d2", "universal").unwrap(); let d3_id: DomainId = DomainId::try_new("d3", "universal").unwrap(); let mut d1 = Domain::new(d1_id.clone()).build(&ALICE_ID); let mut d2 = Domain::new(d2_id.clone()).build(&ALICE_ID); let d3 = Domain::new(d3_id.clone()).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([d1.clone(), d2.clone(), d3.clone()], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new_with_chain(world, kura, handle.clone(), ChainId::from("chain")); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::by_metadata_key("rank".parse().unwrap()), fetch_size: FetchSize::new(nonzero_ext::nonzero!(2_u64).into()), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new( iroha_data_model::query::dsl::CompoundPredicate::<Domain>::PASS, SelectorTuple::<Domain>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _remaining, cursor) = first.into_parts(); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, d2_id); assert_eq!(v[1].id, d1_id); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, _rem2, cur2) = next.into_parts(); let mut tuple_iter2 = batch2.into_iter(); let v2 = match tuple_iter2.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id, d3_id); assert!(cur2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0038, "iter_dispatch_erased_and_canonical_parity_for_domains", "query.rs", 42, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "71e8ae9aff389993a067496bd0cc6a985dd7c9dfac5640680906e14a408b1fb0", "2f63a5739e2ca354d075f1359081559e6485b02577ce097725e1fb3c03f918a0", 1 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::{QueryParams, SortOrder, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; fn make_world() -> World { let d1_id: DomainId = DomainId::try_new("d1", "universal").unwrap(); let d2_id: DomainId = DomainId::try_new("d2", "universal").unwrap(); let d3_id: DomainId = DomainId::try_new("d3", "universal").unwrap(); let mut d1 = Domain::new(d1_id).build(&ALICE_ID); let mut d2 = Domain::new(d2_id).build(&ALICE_ID); let d3 = Domain::new(d3_id).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); World::with([d1, d2, d3], [account], []) } fn build_state(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) { let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); (state, handle) } let params = QueryParams { sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, ..Default::default() }; let (state_boxed, handle_boxed) = build_state(make_world()); let payload = norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new( CompoundPredicate::PASS, SelectorTuple::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_boxed.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(boxed_output) = boxed_req .execute(&handle_boxed, &state_boxed.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (boxed_batch, _boxed_remaining, _boxed_cursor) = boxed_output.into_parts(); let mut boxed_iter = boxed_batch.into_iter(); let boxed_domains = match boxed_iter.next().expect("slice") { QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let (state_fast, handle_fast) = build_state(make_world()); let fast_qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::domain::prelude::FindDomains, ), item: iroha_data_model::query::QueryItemKind::Domain, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(fast_qwp), &ALICE_ID, &state_fast.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(fast_output) = fast_req .execute(&handle_fast, &state_fast.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (fast_batch, _fast_remaining, _fast_cursor) = fast_output.into_parts(); let mut fast_iter = fast_batch.into_iter(); let fast_domains = match fast_iter.next().expect("slice") { QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let boxed_ids: Vec<_> = boxed_domains.into_iter().map(|d| d.id).collect(); let fast_ids: Vec<_> = fast_domains.into_iter().map(|d| d.id).collect(); assert_eq!(boxed_ids, fast_ids); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0039, "iter_dispatch_erased_and_canonical_parity_for_assets", "query.rs", 43, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "b85e318e92a5eeceb789a828c54c30d07cf0f541823db762e589874b97d83097", "b3c7b80b724b7b7e0f39f64d3e2f4749d0bfc471a6337354116517e773bed1f1", 3 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::QueryParams, }; use iroha_futures::supervisor::ShutdownSignal; fn make_world() -> (World, AssetDefinitionId, AssetId) { let domain = iroha_data_model::domain::Domain::new(DomainId::try_new("w", "universal").unwrap()) .build(&ALICE_ID); let account = iroha_data_model::account::Account::new(ALICE_ID.clone()).build(&ALICE_ID); let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ); let ad = iroha_data_model::asset::definition::AssetDefinition::numeric( ad_id.clone(), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let asset_id = AssetId::new(ad_id.clone(), ALICE_ID.clone()); let asset = iroha_data_model::asset::value::Asset::new(asset_id.clone(), 10_u32); let world = World::with_assets([domain], [account], [ad.clone()], [asset], []); (world, ad_id, asset_id) } fn build_state(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) { let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); (state, handle) } let params = QueryParams::default(); let (world_boxed, ad_id, asset_id) = make_world(); let (state_boxed, handle_boxed) = build_state(world_boxed); let payload = norito::codec::Encode::encode(&iroha_data_model::query::asset::prelude::FindAssets); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::< iroha_data_model::asset::value::Asset, >::new( CompoundPredicate::PASS, SelectorTuple::<iroha_data_model::asset::value::Asset>::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_boxed.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(boxed_output) = boxed_req .execute(&handle_boxed, &state_boxed.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (boxed_batch, _boxed_remaining, _boxed_cursor) = boxed_output.into_parts(); let mut boxed_iter = boxed_batch.into_iter(); let boxed_assets = match boxed_iter.next().expect("slice") { QueryOutputBatchBox::Asset(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let (world_fast, _ad_fast, _asset_fast) = make_world(); let (state_fast, handle_fast) = build_state(world_fast); let predicate = CompoundPredicate::<iroha_data_model::asset::value::Asset>::PASS; let fast_qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssets, ), item: iroha_data_model::query::QueryItemKind::Asset, predicate_bytes: norito::codec::Encode::encode(&predicate), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::< iroha_data_model::asset::value::Asset, >::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(fast_qwp), &ALICE_ID, &state_fast.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(fast_output) = fast_req .execute(&handle_fast, &state_fast.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (fast_batch, _fast_remaining, _fast_cursor) = fast_output.into_parts(); let mut fast_iter = fast_batch.into_iter(); let fast_assets = match fast_iter.next().expect("slice") { QueryOutputBatchBox::Asset(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let boxed_ids: Vec<_> = boxed_assets.into_iter().map(|a| a.id().clone()).collect(); let fast_ids: Vec<_> = fast_assets.into_iter().map(|a| a.id().clone()).collect(); assert_eq!(boxed_ids, fast_ids); assert_eq!(boxed_ids, vec![asset_id]); assert_eq!(ad_id, boxed_ids[0].definition().clone()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0040, "iter_dispatch_erased_and_canonical_parity_for_nfts", "query.rs", 44, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "47497a41f2ef12dba48380981965d71a436bf2fa651019b18cfd1e6a9ad91641", "2f63a5739e2ca354d075f1359081559e6485b02577ce097725e1fb3c03f918a0", 1 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::QueryParams, }; use iroha_futures::supervisor::ShutdownSignal; fn make_world() -> World { let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let n1 = Nft::new("n1$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); let n2 = Nft::new("n2$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); World::with_assets([domain], [account], [], [], [n1, n2]) } fn build_state(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) { let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); (state, handle) } let params = QueryParams::default(); let (state_boxed, handle_boxed) = build_state(make_world()); let payload = norito::codec::Encode::encode(&iroha_data_model::query::nft::prelude::FindNfts); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::< iroha_data_model::nft::Nft, >::new( CompoundPredicate::PASS, SelectorTuple::<iroha_data_model::nft::Nft>::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_boxed.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(boxed_output) = boxed_req .execute(&handle_boxed, &state_boxed.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (boxed_batch, _boxed_remaining, _boxed_cursor) = boxed_output.into_parts(); let mut boxed_iter = boxed_batch.into_iter(); let boxed_nfts = match boxed_iter.next().expect("slice") { QueryOutputBatchBox::Nft(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let (state_fast, handle_fast) = build_state(make_world()); let fast_qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::nft::prelude::FindNfts, ), item: iroha_data_model::query::QueryItemKind::Nft, predicate_bytes: norito::codec::Encode::encode( &CompoundPredicate::<iroha_data_model::nft::Nft>::PASS, ), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::< iroha_data_model::nft::Nft, >::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(fast_qwp), &ALICE_ID, &state_fast.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(fast_output) = fast_req .execute(&handle_fast, &state_fast.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (fast_batch, _fast_remaining, _fast_cursor) = fast_output.into_parts(); let mut fast_iter = fast_batch.into_iter(); let fast_nfts = match fast_iter.next().expect("slice") { QueryOutputBatchBox::Nft(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let mut boxed_ids: Vec<_> = boxed_nfts.into_iter().map(|n| n.id().clone()).collect(); let mut fast_ids: Vec<_> = fast_nfts.into_iter().map(|n| n.id().clone()).collect(); boxed_ids.sort(); fast_ids.sort(); assert_eq!(boxed_ids, fast_ids); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0041, "iter_dispatch_erased_and_canonical_parity_for_accounts", "query.rs", 45, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "c898706c1f3b709f72242d3bcd7307551b5fac220d6b74089f722342355aa498", "2c0189afdaf442cb87bad72f27409d231f1f5194b79df0b17789a0d209fc9e83", 3 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::QueryParams, }; use iroha_futures::supervisor::ShutdownSignal; fn make_world() -> World { let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let bob = Account::new(BOB_ID.clone()).build(&ALICE_ID); World::with([domain], [alice, bob], []) } fn build_state(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) { let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); (state, handle) } let params = QueryParams::default(); let (state_boxed, handle_boxed) = build_state(make_world()); let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::< iroha_data_model::account::Account, >::new( CompoundPredicate::PASS, SelectorTuple::<iroha_data_model::account::Account>::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_boxed.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(boxed_output) = boxed_req .execute(&handle_boxed, &state_boxed.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (boxed_batch, _boxed_remaining, _boxed_cursor) = boxed_output.into_parts(); let mut boxed_iter = boxed_batch.into_iter(); let boxed_accounts = match boxed_iter.next().expect("slice") { QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let (state_fast, handle_fast) = build_state(make_world()); let fast_qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::account::prelude::FindAccounts, ), item: iroha_data_model::query::QueryItemKind::Account, predicate_bytes: norito::codec::Encode::encode( &CompoundPredicate::<iroha_data_model::account::Account>::PASS, ), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::< iroha_data_model::account::Account, >::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(fast_qwp), &ALICE_ID, &state_fast.view(), QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(fast_output) = fast_req .execute(&handle_fast, &state_fast.view(), &ALICE_ID) .unwrap() else { panic!("expected iterable"); }; let (fast_batch, _fast_remaining, _fast_cursor) = fast_output.into_parts(); let mut fast_iter = fast_batch.into_iter(); let fast_accounts = match fast_iter.next().expect("slice") { QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let mut boxed_ids: Vec<_> = boxed_accounts.into_iter().map(|a| a.id().clone()).collect(); let mut fast_ids: Vec<_> = fast_accounts.into_iter().map(|a| a.id().clone()).collect(); boxed_ids.sort(); fast_ids.sort(); assert_eq!(boxed_ids, fast_ids); assert!(boxed_ids.contains(&ALICE_ID)); assert!(boxed_ids.contains(&BOB_ID)); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0042, "iter_dispatch_erased_and_canonical_parity_for_block_headers", "query.rs", 46, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "a69f041768c3f5561ce946f3ca3f66a2b77a3a4829696824bff635dc853c8003", "26bf2484983bebc4afeed8c2473ecaca1463f4ef59b063802d1aabee91d6834c", 1 => { use iroha_data_model::query::{ QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::QueryParams, }; let state = state_with_test_blocks_and_transactions(3, 1, 0)?; let handle = LiveQueryStore::start_test(); let state_view = state.view(); let params = QueryParams::default(); let payload = norito::codec::Encode::encode( &iroha_data_model::query::block::prelude::FindBlockHeaders, ); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::< iroha_data_model::block::BlockHeader, >::new( CompoundPredicate::PASS, SelectorTuple::<iroha_data_model::block::BlockHeader>::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_view, QueryLimits::default(), )?; let QueryResponse::Iterable(boxed_output) = boxed_req.execute(&handle, &state_view, &ALICE_ID)? else { panic!("expected iterable"); }; let (boxed_batch, _boxed_remaining, _boxed_cursor) = boxed_output.into_parts(); let mut boxed_iter = boxed_batch.into_iter(); let boxed_headers = match boxed_iter.next().expect("slice") { QueryOutputBatchBox::BlockHeader(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let fast_qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::block::prelude::FindBlockHeaders, ), item: iroha_data_model::query::QueryItemKind::BlockHeader, predicate_bytes: norito::codec::Encode::encode( &CompoundPredicate::<iroha_data_model::block::BlockHeader>::PASS, ), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::< iroha_data_model::block::BlockHeader, >::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(fast_qwp), &ALICE_ID, &state_view, QueryLimits::default(), )?; let QueryResponse::Iterable(fast_output) = fast_req.execute(&handle, &state_view, &ALICE_ID)? else { panic!("expected iterable"); }; let (fast_batch, _fast_remaining, _fast_cursor) = fast_output.into_parts(); let mut fast_iter = fast_batch.into_iter(); let fast_headers = match fast_iter.next().expect("slice") { QueryOutputBatchBox::BlockHeader(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; let boxed_hashes: Vec<_> = boxed_headers .iter() .map(iroha_data_model::block::Header::hash) .collect(); let fast_hashes: Vec<_> = fast_headers .iter() .map(iroha_data_model::block::Header::hash) .collect(); assert_eq!(boxed_hashes, fast_hashes); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0043, "iter_dispatch_sorts_desc_end_to_end", "query.rs", 47, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9dd7a25be09d011ea0d12a005ec242cf09d59c69ecfe68d49fa77aab3bc1d646", "182394249fcf5f19faca2c6a179f4071ef907330d00b172fa4ba0f6cdd717742", 6 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; let d1_id: DomainId = DomainId::try_new("d1", "universal").unwrap(); let d2_id: DomainId = DomainId::try_new("d2", "universal").unwrap(); let d3_id: DomainId = DomainId::try_new("d3", "universal").unwrap(); let mut d1 = Domain::new(d1_id.clone()).build(&ALICE_ID); let mut d2 = Domain::new(d2_id.clone()).build(&ALICE_ID); let d3 = Domain::new(d3_id.clone()).build(&ALICE_ID); d1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); d2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([d1.clone(), d2.clone(), d3.clone()], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new_with_chain(world, kura, handle.clone(), ChainId::from("chain")); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::new(nonzero_ext::nonzero!(2_u64).into()), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new( iroha_data_model::query::dsl::CompoundPredicate::<Domain>::PASS, SelectorTuple::<Domain>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _remaining, cursor) = first.into_parts(); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, d1_id); assert_eq!(v[1].id, d2_id); let next = handle .handle_iter_continue(cursor.expect("should continue"), &ALICE_ID) .unwrap(); let (batch2, _rem2, cur2) = next.into_parts(); let mut tuple_iter2 = batch2.into_iter(); let v2 = match tuple_iter2.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id, d3_id); assert!(cur2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0044, "iter_dispatch_nfts", "query.rs", 48, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "13c35448133e0316b6c4e42ad1163ee484b774e4899530656d127a3e7af012a4", "6229df8555adabee13161ef7683e736cda8acccdb7f6eea99c02ca49418f88c1", 3 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let n1 = Nft::new("n1$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); let n2 = Nft::new("n2$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); let world = World::with_assets([domain], [account], [], [], [n1.clone(), n2.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new_with_chain(world, kura, handle.clone(), ChainId::from("chain")); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::nft::prelude::FindNfts); let erased = iroha_data_model::query::ErasedIterQuery::<iroha_data_model::nft::Nft>::new( iroha_data_model::query::dsl::CompoundPredicate::PASS, SelectorTuple::default(), payload, ); let qbox: iroha_data_model::query::QueryBox<iroha_data_model::query::QueryOutputBatchBox> = Box::new(erased); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Nft(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert!(v.iter().any(|x| x.id() == n1.id())); assert!(v.iter().any(|x| x.id() == n2.id())); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0045, "iter_dispatch_triggers_basic", "query.rs", 49, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "6678312930c387422412898a17fc8ad26b50ca8b006e9aa67a8ec923d97f6e87", "788a88e407cd9a78c4e186c867e7b2a5b48661b58a93d8d4f39fe3ad63e87ba4", 3 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::{ events::time::{ExecutionTime, TimeEventFilter}, prelude::*, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([domain], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); { let mut block = state.world.triggers.block(); let mut tx = block.transaction(); let exec = [Log::new(iroha_logger::Level::INFO, "x".into())]; let filter = TimeEventFilter::new(ExecutionTime::PreCommit); let action = Action::new(exec, Repeats::Indefinitely, ALICE_ID.clone(), filter) .expect("trigger action fixture satisfies validation invariants"); let t1 = Trigger::new("t1".parse().unwrap(), action.clone()) .try_into() .unwrap(); let t2 = Trigger::new("t2".parse().unwrap(), action) .try_into() .unwrap(); tx.add_time_trigger(t1).unwrap(); tx.add_time_trigger(t2).unwrap(); tx.apply(); block.commit(); } let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::trigger::prelude::FindActiveTriggerIds, ); let erased = iroha_data_model::query::ErasedIterQuery::<iroha_data_model::trigger::TriggerId>::new( iroha_data_model::query::dsl::CompoundPredicate::PASS, SelectorTuple::default(), payload, ); let qbox: iroha_data_model::query::QueryBox<iroha_data_model::query::QueryOutputBatchBox> = Box::new(erased); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::TriggerId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); let ids: std::collections::BTreeSet<_> = v.into_iter().collect(); assert!(ids.contains(&"t1".parse().unwrap())); assert!(ids.contains(&"t2".parse().unwrap())); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0046, "iter_dispatch_pagination_offset_limit", "query.rs", 50, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "f2f34b1aa8f00d7f5c9870d47b0e2a5395620f300729f972271ced8085376747", "4fe802bd99aa7d38fe7423d6b86d13c2d9b0dcf6854ac45d60f702d79181d2a0", 4 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use iroha_futures::supervisor::ShutdownSignal; let a: Domain = Domain::new(DomainId::try_new("a", "universal").unwrap()).build(&ALICE_ID); let b: Domain = Domain::new(DomainId::try_new("b", "universal").unwrap()).build(&ALICE_ID); let c: Domain = Domain::new(DomainId::try_new("c", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([a.clone(), b.clone(), c.clone()], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero_ext::nonzero!(1_u64)), 1), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains); let erased = iroha_data_model::query::ErasedIterQuery::<iroha_data_model::domain::Domain>::new( iroha_data_model::query::dsl::CompoundPredicate::PASS, SelectorTuple::default(), payload, ); let qbox: iroha_data_model::query::QueryBox<iroha_data_model::query::QueryOutputBatchBox> = Box::new(erased); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, remaining, cursor) = first.into_parts(); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 1); assert_eq!(v[0].id, b.id); assert_eq!(remaining, 0); assert!(cursor.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0047, "iter_dispatch_offset_and_fetch_size_interplay", "query.rs", 51, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "b6117d675148a2c6095de217004721c67afaea9c275db86b98c603b5d0956f61", "f3c7106e7865cfe6c38f2371e4800c8c67dbb310e4aa4ed42000831824429b57", 9 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use iroha_futures::supervisor::ShutdownSignal; let a: Domain = Domain::new(DomainId::try_new("a", "universal").unwrap()).build(&ALICE_ID); let b: Domain = Domain::new(DomainId::try_new("b", "universal").unwrap()).build(&ALICE_ID); let c: Domain = Domain::new(DomainId::try_new("c", "universal").unwrap()).build(&ALICE_ID); let d: Domain = Domain::new(DomainId::try_new("d", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([a.clone(), b.clone(), c.clone(), d.clone()], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero_ext::nonzero!(3_u64)), 1), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero_ext::nonzero!(2_u64))), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new( iroha_data_model::query::dsl::CompoundPredicate::<Domain>::PASS, SelectorTuple::<Domain>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, remaining, cursor) = first.into_parts(); let mut tuple_iter = batch.into_iter(); let v = match tuple_iter.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); assert_eq!(v[0].id, b.id); assert_eq!(v[1].id, c.id); assert_eq!(remaining, 1); assert!(cursor.is_some()); let next = handle .handle_iter_continue(cursor.unwrap(), &ALICE_ID) .unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let mut tuple_iter2 = batch2.into_iter(); let v2 = match tuple_iter2.next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Domain(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id, d.id); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0048, "iter_dispatch_accounts_and_asset_definitions", "query.rs", 52, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "51b6f2a3948f0908d15da8477ba1e52922aebbf1bfe39a845714ddbdd1b15887", "4b18727d63582f15a93f616f82288fc4de032bf16025d0bfe492e58c3162645a", 2 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::{ account::Account, asset::definition::AssetDefinition, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (acc1_id, _) = iroha_test_samples::gen_account_in("w"); let (acc2_id, _) = iroha_test_samples::gen_account_in("w"); let acc1 = Account::new(acc1_id.clone()).build(&ALICE_ID); let acc2 = Account::new(acc2_id.clone()).build(&ALICE_ID); let ad1 = AssetDefinition::new( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ), "rose".to_owned(), NumericSpec::default(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let ad2 = AssetDefinition::new( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "tulip".parse().unwrap(), ), "tulip".to_owned(), NumericSpec::default(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let world = World::with( [domain], [acc1.clone(), acc2.clone()], [ad1.clone(), ad2.clone()], ); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload_acc = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox_acc: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload_acc, )); let qwp_acc = iroha_data_model::query::QueryWithParams::new(&qbox_acc, params.clone()); let request_acc = QueryRequest::Start(qwp_acc); let validated_acc = ValidQueryRequest::validate_for_client_parts( request_acc, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first_acc) = validated_acc .execute(&handle, &state_view, &ALICE_ID) .unwrap() else { panic!("expected iterable") }; let (batch_acc, _rem_acc, _cur_acc) = first_acc.into_parts(); let v_acc = match batch_acc.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v_acc.len(), 2); let payload_ad = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox_ad: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload_ad, ), ); let qwp_ad = iroha_data_model::query::QueryWithParams::new(&qbox_ad, params); let request_ad = QueryRequest::Start(qwp_ad); let validated_ad = ValidQueryRequest::validate_for_client_parts( request_ad, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first_ad) = validated_ad .execute(&handle, &state_view, &ALICE_ID) .unwrap() else { panic!("expected iterable") }; let (batch_ad, _rem_ad, _cur_ad) = first_ad.into_parts(); let v_ad = match batch_ad.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v_ad.len(), 2); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0049, "iter_dispatch_accounts_sort_desc_end_to_end", "query.rs", 53, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "53753c4eb277bd595f913a21ec2d65929b096b6bf84f01725c2d04afafd2c908", "f289b00c0a4471d490198c48c5916793b62faee5cf2e957740c30454885aef39", 4 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let (c_id, _) = iroha_test_samples::gen_account_in("w"); let a = Account::new(a_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(2))); m }) .build(&a_id); let b = Account::new(b_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(&b_id); let c = Account::new(c_id.clone()).build(&c_id); let world = World::with([w], [a.clone(), b.clone(), c.clone()], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); assert_eq!(v[0].id(), &a_id); assert_eq!(v[1].id(), &b_id); assert_eq!(v[2].id(), &c_id); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0050, "iter_dispatch_accounts_sort_ties_stable_by_id", "query.rs", 54, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9d021dafe7a074f5f004e82ef419315d638962a0c439212b05db0f348277bc74", "800ebf2344a8291f6f011f3f2bd89354468fc90870c2a1c10a13ed3075c9219c", 5 => { use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_primitives::json::Json; let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let (c_id, _) = iroha_test_samples::gen_account_in("w"); let make = |id: &AccountId| { Account::new(id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(id) }; let a = make(&a_id); let b = make(&b_id); let c = make(&c_id); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::default(), }; let selector = SelectorTuple::<Account>::default(); let mut it = apply_query_postprocessing( vec![a, b, c].into_iter(), selector, &params, QueryLimits::default(), ) .expect("postprocess"); let (batch, next) = it.next_batch(0).expect("first batch"); assert!(next.is_none()); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); let mut ids = [a_id.clone(), b_id.clone(), c_id.clone()]; ids.sort(); assert_eq!(v[0].id(), &ids[0]); assert_eq!(v[1].id(), &ids[1]); assert_eq!(v[2].id(), &ids[2]); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0051, "iter_dispatch_asset_definitions_sort_ties_stable_by_id", "query.rs", 55, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e18226c7d20575f47d205a0f50864b02c6cfc94a5a0aef1cde5c32f0c67d64fb", "800ebf2344a8291f6f011f3f2bd89354468fc90870c2a1c10a13ed3075c9219c", 5 => { use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_primitives::json::Json; let make = |name: &str| { AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), name.parse().unwrap(), ), name.to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .with_metadata({ let mut metadata = Metadata::default(); metadata.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); metadata }) .build(&ALICE_ID) }; let ad_a = make("rose"); let ad_b = make("tulip"); let ad_c = make("peony"); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::default(), }; let selector = SelectorTuple::<AssetDefinition>::default(); let mut it = apply_query_postprocessing( vec![ad_a.clone(), ad_b.clone(), ad_c.clone()].into_iter(), selector, &params, QueryLimits::default(), ) .expect("postprocess"); let (batch, next) = it.next_batch(0).expect("first batch"); assert!(next.is_none()); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); let mut ids = [ad_a.id().clone(), ad_b.id().clone(), ad_c.id().clone()]; ids.sort(); assert_eq!(v[0].id(), &ids[0]); assert_eq!(v[1].id(), &ids[1]); assert_eq!(v[2].id(), &ids[2]); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0052, "iter_dispatch_asset_definitions_sort_desc", "query.rs", 56, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "3a95a979d19339c46c709f214382a6015dfc9a8df73f4f2604444823814d2215", "3120e3f8b372d417fd72ef0b918345e67129801a1f2c764808cd71ee4ed4d3dd", 4 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "tulip".parse().unwrap(), ), "tulip".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let ad3 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "peony".parse().unwrap(), ), "peony".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); ad1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); ad2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); let world = World::with([domain], [account], [ad1.clone(), ad2.clone(), ad3.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload, ), ); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); assert_eq!(v[0].id(), ad2.id()); assert_eq!(v[1].id(), ad1.id()); assert_eq!(v[2].id(), ad3.id()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0053, "iter_dispatch_find_triggers_full", "query.rs", 57, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "63233650305c4f7a3f626e3c9849e9c62306d9c94cf5e703d194cb5b347c5e03", "788a88e407cd9a78c4e186c867e7b2a5b48661b58a93d8d4f39fe3ad63e87ba4", 3 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::{ events::time::{ExecutionTime, TimeEventFilter}, prelude::*, query::parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([domain], [account], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); { let mut block = state.world.triggers.block(); let mut tx = block.transaction(); let exec = [Log::new(iroha_logger::Level::INFO, "x".into())]; let filter = TimeEventFilter::new(ExecutionTime::PreCommit); let action = Action::new(exec, Repeats::Indefinitely, ALICE_ID.clone(), filter) .expect("trigger action fixture satisfies validation invariants"); let t1 = Trigger::new("t1".parse().unwrap(), action.clone()) .try_into() .unwrap(); let t2 = Trigger::new( "t2".parse().unwrap(), action.with_metadata(Metadata::default()), ) .try_into() .unwrap(); tx.add_time_trigger(t1).unwrap(); tx.add_time_trigger(t2).unwrap(); tx.apply(); block.commit(); } let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::trigger::prelude::FindTriggers); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Trigger>::new( iroha_data_model::query::dsl::CompoundPredicate::<Trigger>::PASS, SelectorTuple::<Trigger>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Trigger(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 2); let ids: std::collections::BTreeSet<_> = v.iter().map(|t| t.id().clone()).collect(); assert!(ids.contains(&"t1".parse().unwrap())); assert!(ids.contains(&"t2".parse().unwrap())); for tr in v { match tr.action().filter() { iroha_data_model::events::EventFilterBox::Time(_) => {} other => panic!("unexpected filter: {other:?}"), } } });

    core_query_logical_case!(#[tokio::test] async core_query_case_0054, "find_all_blocks", "query.rs", 58, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "96f237f6038ac4e1d68072b5816495585dbce78bcf4f19adb5e87c8269b0edbe", "cd4ba462456698643427834f4cf46489ecdaed6dcff5afe1c5a6f67ce6126c2f", 2 => { let num_blocks = 100; let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?; let blocks = ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &state.view())? .collect::<Vec<_>>(); assert_eq!(blocks.len() as u64, num_blocks); assert!( blocks .windows(2) .all(|wnd| wnd[0].header() >= wnd[1].header()) ); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0055, "find_all_block_headers", "query.rs", 59, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "f5ca574407dee9ed1200e1003d856d1019ad2c13bdb57027c38fe3b09f461aa5", "98be18f3c2f8dd3d9e6abe7760fa4cf91726ab1c2a96addd1c27504d0007499d", 2 => { let num_blocks = 100; let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?; let block_headers = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &state.view())? .collect::<Vec<_>>(); assert_eq!(block_headers.len() as u64, num_blocks); assert!(block_headers.windows(2).all(|wnd| wnd[0] >= wnd[1])); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0056, "find_blocks_and_headers_by_height", "query.rs", 60, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "6ea754b74617fa512924f40a8c37aa0977f94dde137e58953451fa745ed7783a", "39eee14b3d11c002e147eca69fa3ca5452c34473923b8927c95662bc9691ca51", 6 => { let state = state_with_test_blocks_and_transactions(10, 1, 1)?; let state_view = state.view(); let blocks = ValidQuery::execute( FindBlocks, CompoundPredicate::<iroha_data_model::block::SignedBlock>::build(|p| { p.equals("height", 4_u64) }), &state_view, )? .collect::<Vec<_>>(); assert_eq!(blocks.len(), 1); assert_eq!(blocks[0].header().height().get(), 4); let target_hash = blocks[0].hash(); let header_by_hash = ValidQuery::execute( FindBlockHeaders, CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| { p.equals("hash", target_hash) }), &state_view, )? .collect::<Vec<_>>(); assert_eq!(header_by_hash.len(), 1); assert_eq!(header_by_hash[0].height().get(), 4); let headers = ValidQuery::execute( FindBlockHeaders, CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| { p.in_values("height", [2_u64, 7_u64, 3_u64]) }), &state_view, )? .map(|header| header.height().get()) .collect::<Vec<_>>(); assert_eq!(headers, vec![7, 3, 2]); let missing = ValidQuery::execute( FindBlockHeaders, CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| { p.equals("height", 42_u64) }), &state_view, )? .collect::<Vec<_>>(); assert!(missing.is_empty()); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0057, "find_block_header_by_hash", "query.rs", 61, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "90aa2026e5ec64aa53a0134bed885bea6e950fc57da4a54556f7de9829cadc25", "6de4aed25f10d2a5e8e7f18c87c7fcc55812f78109ec2b3e09e920b894f4f15c", 2 => { let state = state_with_test_blocks_and_transactions(1, 1, 1)?; let state_view = state.view(); let block = state_view .all_blocks(nonzero!(1_usize)) .last() .expect("state is empty"); let mut headers = FindBlockHeaders::new() .execute(CompoundPredicate::PASS, &state_view) .expect("Query execution should not fail"); let found = headers.any(|header| header.hash() == block.hash()); assert!(found, "Query should return the block header"); let unexpected_hash = HashOf::from_untyped_unchecked(Hash::new([42])); let missing = FindBlockHeaders::new() .execute(CompoundPredicate::PASS, &state_view) .expect("Query execution should not fail") .any(|header| header.hash() == unexpected_hash); assert!(!missing, "Block header should not be found"); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0058, "start_iterable_query_for_domains", "query.rs", 62, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "c6e9b8343d98a4dab16cbd4f716a6ceec93c1c8c28787fd7692496f61b45e16d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { use iroha_data_model::query::{ ErasedIterQuery, QueryBox, QueryOutputBatchBox, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::QueryParams, }; let state = state_with_test_blocks_and_transactions(1, 1, 0)?; let state_view = state.view(); let query_handle = LiveQueryStore::start_test(); let payload = norito::codec::Encode::encode(&FindDomains); let erased: ErasedIterQuery<iroha_data_model::domain::Domain> = ErasedIterQuery::new(CompoundPredicate::PASS, SelectorTuple::default(), payload); let boxed: QueryBox<QueryOutputBatchBox> = Box::new(erased); let iter_query = QueryWithParams::new(&boxed, QueryParams::default()); let request = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(iter_query), &ALICE_ID, &state_view, QueryLimits::default(), )?; let response = request.execute(&query_handle, &state_view, &ALICE_ID)?; match response { QueryResponse::Iterable(output) => { let (_batch, _rem, _cursor) = output.into_parts(); } _ => panic!("expected iterable response"), } Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0059, "iterable_sorting_by_metadata_desc", "query.rs", 63, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "89653ee6dca59bf8953fa11bc161ef0c495935683438519d20a72137d228f8df", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { use iroha_data_model::query::{ QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::{QueryParams, Sorting}, }; let kura = Kura::blank_kura_for_testing(); let state = State::new( world_with_test_domains(), kura.clone(), LiveQueryStore::start_test(), ); let parent_block = state.view().latest_block(); let block_header = ValidBlock::new_dummy(&bls_test_keypair().into_parts().1) .as_ref() .header(); let mut state_block = state.block(block_header); let mut state_tx = state_block.transaction(); let alpha_id = DomainId::try_new("alpha", "universal").expect("valid"); Register::domain(Domain::new(alpha_id.clone())).execute(&ALICE_ID, &mut state_tx)?; let key = "rank".parse::<Name>().expect("valid"); SetKeyValue::domain( DomainId::try_new("wonderland", "universal").unwrap(), key.clone(), Json::new(1_u32), ) .execute(&ALICE_ID, &mut state_tx)?; SetKeyValue::domain(alpha_id.clone(), key.clone(), Json::new(2_u32)) .execute(&ALICE_ID, &mut state_tx)?; state_tx.apply(); let (peer_pk, _) = bls_test_keypair().into_parts(); let peer_id = PeerId::new(peer_pk); let topology = Topology::new(vec![peer_id]); let unverified_block = BlockBuilder::new(vec![dummy_accepted_transaction(state.network_id)]) .chain(0, parent_block.as_deref()) .sign(ALICE_KEYPAIR.private_key()) .unpack(|_| {}); let vcb = unverified_block .validate_and_record_transactions(&mut state_block) .unpack(|_| {}) .commit(&topology) .unpack(|_| {}) .unwrap(); let _events = state_block.apply(&vcb, topology.as_ref().to_owned()); kura.store_block(vcb).expect("store block"); state_block.commit().unwrap(); let params = QueryParams { sorting: Sorting { sort_by_metadata_key: Some(key.clone()), order: Some(iroha_data_model::query::parameters::SortOrder::Desc), }, ..Default::default() }; let iter_query = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::domain::prelude::FindDomains, ), item: iroha_data_model::query::QueryItemKind::Domain, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::default()), params, }; let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(iter_query), &ALICE_ID, &state.view(), QueryLimits::default(), )?; let resp = req.execute(&LiveQueryStore::start_test(), &state.view(), &ALICE_ID)?; let QueryResponse::Iterable(output) = resp else { panic!("expected iterable response") }; let (_batch, _rem, _cursor) = output.into_parts(); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0060, "iter_dispatch_assets_non_empty_and_contains_minted", "query.rs", 64, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "4b12d2eeccecd22ed56de6f14daf00427e1c043155c182eec709a603642368b1", "b7ee797cfde12aaa0ca75e77be1d53c032155b67b801b4fa6e85b19755e7060e", 2 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting}; use iroha_futures::supervisor::ShutdownSignal; let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap(); let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("wonderland", "universal").unwrap(), "rose".parse().unwrap(), ); let asset_id = AssetId::new(ad_id.clone(), ALICE_ID.clone()); let world = World::default(); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let header = ValidBlock::new_dummy(ALICE_KEYPAIR.private_key()) .as_ref() .header(); let mut sblock = state.block(header); let mut stx = sblock.transaction(); Register::domain(Domain::new(domain_id.clone())) .execute(&ALICE_ID, &mut stx) .expect("register domain"); Register::account(Account::new(ALICE_ID.clone())) .execute(&ALICE_ID, &mut stx) .expect("register account"); Register::asset_definition(AssetDefinition::numeric( ad_id.clone(), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&ALICE_ID, &mut stx) .expect("register asset definition"); Mint::asset_quantity(13_u32, asset_id.clone()) .execute(&ALICE_ID, &mut stx) .expect("mint asset"); stx.apply(); let _ = sblock.commit(); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::asset::prelude::FindAssets); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Asset>::new( iroha_data_model::query::dsl::CompoundPredicate::<Asset>::PASS, SelectorTuple::<Asset>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .expect("validate"); let QueryResponse::Iterable(first) = validated .execute(&handle, &state_view, &ALICE_ID) .expect("execute") else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Asset(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert!(!v.is_empty(), "expected at least one asset"); let rose = v .iter() .find(|a| a.id() == &asset_id) .expect("minted asset not found"); assert_eq!(*rose.value(), Quantity::from(13_u32)); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0061, "canonical_iter_accounts_with_asset_uses_payload", "query.rs", 65, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "61a8132ab6952c9ecb028a63bbe6016a10072a154eaf969d13939c479b24cd83", "77c707c712e81921ca96fd984ac6f4cc0c6a4f53c5b529261f072eb60f81726e", 2 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryItemKind, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::{FetchSize, Pagination, QueryParams, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap(); let (acc1_id, _) = iroha_test_samples::gen_account_in("wonderland"); let (acc2_id, _) = iroha_test_samples::gen_account_in("wonderland"); let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("wonderland", "universal").unwrap(), "rose".parse().unwrap(), ); let asset_id = AssetId::new(ad_id.clone(), acc1_id.clone()); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(World::default(), kura, handle.clone()); let header = ValidBlock::new_dummy(ALICE_KEYPAIR.private_key()) .as_ref() .header(); let mut sblock = state.block(header); let mut stx = sblock.transaction(); Register::domain(Domain::new(domain_id.clone())) .execute(&ALICE_ID, &mut stx) .expect("register domain"); Register::account(Account::new(acc1_id.clone())) .execute(&ALICE_ID, &mut stx) .expect("register account1"); Register::account(Account::new(acc2_id.clone())) .execute(&ALICE_ID, &mut stx) .expect("register account2"); Register::asset_definition(AssetDefinition::numeric( ad_id.clone(), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&ALICE_ID, &mut stx) .expect("register asset definition"); Mint::asset_quantity(1_u32, asset_id.clone()) .execute(&ALICE_ID, &mut stx) .expect("mint asset"); stx.apply(); let _ = sblock.commit(); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::default(), }; let query_payload = norito::codec::Encode::encode( &iroha_data_model::query::account::prelude::FindAccountsWithAsset::new(ad_id.clone()), ); let iter_query = QueryWithParams { query: (), query_payload, item: QueryItemKind::Account, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Account>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Account>::default()), params, }; let validated = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(iter_query), &ALICE_ID, &state_view, QueryLimits::default(), ) .expect("validate"); let QueryResponse::Iterable(first) = validated .execute(&handle, &state_view, &ALICE_ID) .expect("execute") else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 1); assert_eq!(v[0].id(), &acc1_id); });

    core_query_logical_case!(#[tokio::test] #[allow(clippy::too_many_lines)] async core_query_case_0062, "iter_dispatch_accounts_with_asset_parity_and_continue", "query.rs", 66, "90fbf20354df1716840cf291a687fd1e98824215e882569360430de84f593725", "f4ce7dee9f9b0af402b613dbeae1197beeec89831e30bbf61e1a63793e295e78", "031ebae90ecc4906ed486e9ce0bfb35a1898e1057ecac5064b7d281dc3a00b87", 3 => { use std::collections::BTreeSet; use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::{ QueryBox, QueryItemKind, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryRequest, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, parameters::{FetchSize, QueryParams, Sorting}, }; use iroha_futures::supervisor::ShutdownSignal; fn build_state_with_holdings() -> ( State, crate::query::store::LiveQueryStoreHandle, AssetDefinitionId, ) { let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap(); let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("wonderland", "universal").unwrap(), "rose".parse().unwrap(), ); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(World::default(), kura, handle.clone()); let header = ValidBlock::new_dummy(ALICE_KEYPAIR.private_key()) .as_ref() .header(); let mut sblock = state.block(header); let mut stx = sblock.transaction(); Register::domain(Domain::new(domain_id.clone())) .execute(&ALICE_ID, &mut stx) .expect("register domain"); Register::account(Account::new(ALICE_ID.clone())) .execute(&ALICE_ID, &mut stx) .expect("register ALICE"); Register::account(Account::new(BOB_ID.clone())) .execute(&ALICE_ID, &mut stx) .expect("register BOB"); Register::asset_definition(AssetDefinition::numeric( ad_id.clone(), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&ALICE_ID, &mut stx) .expect("register asset definition"); Mint::asset_quantity(5_u32, AssetId::new(ad_id.clone(), ALICE_ID.clone())) .execute(&ALICE_ID, &mut stx) .expect("mint asset for ALICE"); Mint::asset_quantity(7_u32, AssetId::new(ad_id.clone(), BOB_ID.clone())) .execute(&ALICE_ID, &mut stx) .expect("mint asset for BOB"); stx.apply(); let _ = sblock.commit(); (state, handle, ad_id) } fn drain_accounts( first_batch: iroha_data_model::query::QueryOutput, handle: &crate::query::store::LiveQueryStoreHandle, ) -> Vec<AccountId> { fn to_ids(batch: QueryOutputBatchBoxTuple) -> Vec<AccountId> { let mut iter = batch.into_iter(); let accounts = match iter.next().expect("single tuple element") { QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; accounts.into_iter().map(|acc| acc.id().clone()).collect() } let (batch, _remaining, mut cursor) = first_batch.into_parts(); let mut ids = to_ids(batch); while let Some(c) = cursor { let next = handle .handle_iter_continue(c, &ALICE_ID) .expect("continue cursor"); let (next_batch, _next_remaining, next_cursor) = next.into_parts(); ids.extend(to_ids(next_batch)); cursor = next_cursor; } ids } let params = QueryParams { sorting: Sorting::default(), pagination: Pagination::default(), fetch_size: FetchSize { fetch_size: Some(nonzero!(1_u64)), }, }; let (state_boxed, handle_boxed, ad_id) = build_state_with_holdings(); let payload = norito::codec::Encode::encode( &iroha_data_model::query::account::prelude::FindAccountsWithAsset::new(ad_id.clone()), ); let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( CompoundPredicate::PASS, SelectorTuple::default(), payload, )); let boxed_qwp = QueryWithParams::new(&qbox, params.clone()); let boxed_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(boxed_qwp), &ALICE_ID, &state_boxed.view(), QueryLimits::default(), ) .expect("validate boxed"); let QueryResponse::Iterable(first_boxed) = boxed_req .execute(&handle_boxed, &state_boxed.view(), &ALICE_ID) .expect("execute boxed") else { panic!("expected iterable response"); }; let boxed_accounts = drain_accounts(first_boxed, &handle_boxed); let (state_fast, handle_fast, ad_id_fast) = build_state_with_holdings(); let iter_query = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::account::prelude::FindAccountsWithAsset::new( ad_id_fast.clone(), ), ), item: QueryItemKind::Account, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Account>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Account>::default()), params, }; let fast_req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(iter_query), &ALICE_ID, &state_fast.view(), QueryLimits::default(), ) .expect("validate fast"); let QueryResponse::Iterable(first_fast) = fast_req .execute(&handle_fast, &state_fast.view(), &ALICE_ID) .expect("execute fast") else { panic!("expected iterable response"); }; let fast_accounts = drain_accounts(first_fast, &handle_fast); let expected: BTreeSet<_> = [ALICE_ID.clone(), BOB_ID.clone()].into_iter().collect(); let boxed_set: BTreeSet<_> = boxed_accounts.into_iter().collect(); let fast_set: BTreeSet<_> = fast_accounts.into_iter().collect(); assert_eq!(boxed_set, expected); assert_eq!(fast_set, expected); assert_eq!(boxed_set, fast_set); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0063, "find_all_transactions", "query.rs", 67, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9b37c31119d373c7bb3c35b6a98a3b459de1ea16dd1702e05db1adbd6e9a3411", "29a4675268ee6746e89a31208dcbc8b6e5e44b68a9e223625f00b121b7fd5cb0", 3 => { let num_blocks = 100; let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?; let txs = ValidQuery::execute(FindTransactions, CompoundPredicate::PASS, &state.view())? .collect::<Vec<_>>(); assert_eq!(txs.len() as u64, num_blocks * 2); assert_eq!( txs.iter().filter(|txn| txn.result().is_err()).count() as u64, num_blocks ); assert_eq!( txs.iter().filter(|txn| txn.result().is_err()).count() as u64, num_blocks ); Ok(()) });

    core_query_logical_case!(#[test] sync core_query_case_0064, "find_transactions_bounded_ephemeral_scans_only_the_page_carriers", "query.rs", 68, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5e5a66524f10abbd269d46078daf377ff492b6f0096353007e67e7c07c20b6d5", "8fc8491a921f30b46b3b778a71b18af78612f48d16bd196c416a29ba731f9af2", 5 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(3_u64))), }; let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded); let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, limits, ) .expect("validate bounded transaction query"); state_view.kura().reset_merge_query_read_counters_for_test(); let QueryResponse::Iterable(output) = validated .execute_ephemeral(&query_handle, &state_view, &ALICE_ID) .expect("execute bounded transaction query") else { panic!("expected iterable transaction output"); }; let (batch, remaining_items, has_more, cursor) = output.into_parts_with_count_mode(); assert_eq!(transactions_from_batch(batch).len(), 3); assert_eq!(remaining_items, None); assert!(has_more); assert!(cursor.is_none()); assert_eq!( state_view.kura().merge_query_read_counters_for_test(), (0, 0, 2), "three transactions plus the bounded probe touch two two-entry carriers" ); });

    core_query_logical_case!(#[test] sync core_query_case_0065, "find_transactions_bounded_replay_ignores_blocks_appended_after_start", "query.rs", 69, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "be5fd446e408fb016a8b55c9cd2bdfb66ef2f4ecb5bcad0e0499c8ae0cf56a0f", "6db4cb40a6fd886b592bc2d480a758294aa2c3029a636f549a31ba203e7a3599", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view) .expect("bounded replay baseline"); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(3_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), ) .expect("validate bounded replay query"); let QueryResponse::Iterable(first) = validated .execute_with_replay_state( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), ) .expect("start bounded replay query") else { panic!("expected iterable transaction output"); }; let mut collected = transactions_from_batch(first.batch); let mut cursor = first.continue_cursor; let latest_height = NonZeroUsize::new(state_view.height()).expect("seeded history"); let latest = state_view .kura() .get_block(latest_height) .expect("latest seeded carrier"); let (appended, entry) = crate::smartcontracts::isi::tx::tests::certified_query_carrier(&latest, 17, true); state_view .kura() .store_block_with_merge_entry(appended, &entry) .expect("append carrier after query start"); while let Some(current) = cursor { let next = query_handle .handle_iter_continue(current, &ALICE_ID) .expect("continue bounded replay query"); collected.extend(transactions_from_batch(next.batch)); cursor = next.continue_cursor; } assert_eq!(collected, expected); });

    core_query_logical_case!(#[test] sync core_query_case_0066, "find_transactions_exact_ephemeral_counts_without_complete_carrier_snapshot", "query.rs", 70, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6e3dbb636a799515cc4c4bc79b79a6bd7f413b44abec5e5e48f288512a497738", "c08a1c13ce737b4a1960456d552091fdfa52b1259f46f393394e6790f75f9b6c", 6 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(3_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Exact), ) .expect("validate exact transaction query"); state_view.kura().reset_merge_query_read_counters_for_test(); let item_budget = QueryExecutionBudget::from_weighted_limit(64, 1, 0); let (QueryResponse::Iterable(output), stats) = validated .execute_ephemeral_with_stats(&query_handle, &state_view, &ALICE_ID, Some(item_budget)) .expect("execute exact transaction query") else { panic!("expected iterable transaction output"); }; let (batch, remaining_items, has_more, cursor) = output.into_parts_with_count_mode(); assert_eq!(transactions_from_batch(batch).len(), 3); assert_eq!(remaining_items, Some(29)); assert!(has_more); assert!(cursor.is_none()); assert_eq!(stats.processed_items(), 32); assert_eq!( state_view.kura().merge_query_read_counters_for_test(), (0, 0, 16), "exact query point-resolves every carrier without materializing a carrier snapshot" ); });

    core_query_logical_case!(#[test] sync core_query_case_0067, "find_transactions_exact_budget_charges_matches_outside_pagination_window", "query.rs", 71, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5765791047225ddee3ca3864c7f78da4e0f6ab8c2dda6cf523b572dcdea21ad0", "ee9bfd147f9df45cfa38da35b9f790a33ef1e1b431a0d8f7f4bcecfa664d83e9", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact); for offset in [0, 31] { let params = QueryParams { pagination: Pagination::new(Some(nonzero!(1_u64)), offset), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, limits, ) .expect("validate budgeted exact transaction query"); let item_budget = QueryExecutionBudget::from_weighted_limit(1, 1, 0); let err = validated .execute_ephemeral_with_stats( &query_handle, &state_view, &ALICE_ID, Some(item_budget), ) .expect_err("exact full-history scan must exceed a one-item budget"); assert_eq!(err, Error::GasBudgetExceeded); } });

    core_query_logical_case!(#[test] sync core_query_case_0068, "find_transactions_false_predicate_cannot_force_uncharged_projection", "query.rs", 72, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "941bdf3b4c461a3525996431dd723850ddbed4aaa776213b316ae4699b8d046c", "289e0d0eb26c51d82cc86f54badee0888d35af6057d2bb9a46ce915de0c66eba", 2 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let false_filter = CompoundPredicate::<CommittedTransaction>::build(|prototype| { prototype.equals("field_that_does_not_exist", true) }); for (count_mode, sorting) in [ (QueryCountMode::Bounded, Sorting::default()), (QueryCountMode::Exact, Sorting::default()), ( QueryCountMode::Bounded, Sorting { sort_by_metadata_key: Some("rank".parse().expect("metadata key")), order: Some(SortOrder::Asc), }, ), ( QueryCountMode::Exact, Sorting { sort_by_metadata_key: Some("rank".parse().expect("metadata key")), order: Some(SortOrder::Desc), }, ), ] { let params = QueryParams { pagination: Pagination::new(Some(nonzero!(1_u64)), 0), sorting, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request_with_filter(params, false_filter.clone()), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(count_mode), ) .expect("validate false-predicate transaction query"); crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test(); let item_budget = QueryExecutionBudget::from_weighted_limit(1, 1, 0); let err = validated .execute_ephemeral_with_stats( &query_handle, &state_view, &ALICE_ID, Some(item_budget), ) .expect_err("eager carrier projection must be precharged before proof work"); assert_eq!(err, Error::GasBudgetExceeded); assert_eq!( crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(), 0, "insufficient gas must reject before merge Merkle proof reconstruction" ); } });

    core_query_logical_case!(#[test] sync core_query_case_0069, "find_transactions_stored_start_precharges_before_false_predicate_or_sorted_projection", "query.rs", 73, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "41dad6cfad1adbb08efa8c0df8d6e9f76e2a4218ad8b06feda826011eb47f20c", "09416f2f4128315c818521faa95bbc5932c47bdd2ab8de9b034384f47c9a06b1", 4 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let mut fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); fixture.sandbox.state.pipeline.query_stored_min_gas_units = 1; let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let false_filter = CompoundPredicate::<CommittedTransaction>::build(|prototype| { prototype.equals("field_that_does_not_exist", true) }); for (count_mode, sorting) in [ (QueryCountMode::Bounded, Sorting::default()), ( QueryCountMode::Exact, Sorting { sort_by_metadata_key: Some("rank".parse().expect("metadata key")), order: Some(SortOrder::Desc), }, ), ] { let params = QueryParams { pagination: Pagination::new(Some(nonzero!(1_u64)), 0), sorting, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request_with_filter(params, false_filter.clone()), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(count_mode), ) .expect("validate stored transaction query"); state_view.kura().reset_merge_query_read_counters_for_test(); crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test(); let err = validated .execute_with_replay_state_and_start_budget( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), Some(1), ) .expect_err("stored start must enforce its projection budget"); assert_eq!(err, Error::GasBudgetExceeded); assert_eq!( crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(), 0, "stored start must reject before merge Merkle proof reconstruction" ); assert_eq!( state_view.kura().merge_query_read_counters_for_test(), (0, 0, 0), "stored start must reject before merge sidecar resolution or decode" ); } let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), ) .expect("validate sufficiently budgeted stored transaction query"); let QueryResponse::Iterable(output) = validated .execute_with_replay_state_and_start_budget( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), Some(2), ) .expect("client budget above the server minimum covers one carrier") else { panic!("expected iterable transaction output"); }; assert_eq!( output .continue_cursor .expect("stored continuation") .gas_budget, Some(2), "the actual validated Start budget must be carried into the cursor" ); });

    core_query_logical_case!(#[test] sync core_query_case_0070, "find_transactions_stored_continue_precharges_and_underfunded_retry_does_not_advance", "query.rs", 74, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "663e77e05aaf01d27a09b64bb753399ef3de239d92315798bfe873643decfd22", "551bc362ec230ba71b8e7a0548a5551e64105c1c143e3d53dcb4bac468817880", 6 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let mut fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); fixture.sandbox.state.pipeline.query_stored_min_gas_units = 4; let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), ) .expect("validate stored transaction query"); let QueryResponse::Iterable(first) = validated .execute_with_replay_state( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), ) .expect("start budgeted stored transaction query") else { panic!("expected iterable transaction output"); }; let original_cursor = first.continue_cursor.expect("stored continuation"); assert_eq!(original_cursor.gas_budget, Some(4)); let mut underfunded = original_cursor.clone(); underfunded.gas_budget = Some(1); state_view.kura().reset_merge_query_read_counters_for_test(); crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test(); let err = query_handle .handle_iter_continue(underfunded, &ALICE_ID) .expect_err("continuation must enforce its current request budget"); assert_eq!(err, Error::GasBudgetExceeded); assert_eq!( crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(), 0, "underfunded continuation must reject before merge Merkle proof reconstruction" ); assert_eq!( state_view.kura().merge_query_read_counters_for_test(), (0, 0, 0), "underfunded continuation must reject before merge sidecar resolution or decode" ); let next = query_handle .handle_iter_continue(original_cursor, &ALICE_ID) .expect("the same cursor remains retryable with sufficient budget"); assert_eq!(transactions_from_batch(next.batch).len(), 1); assert!( crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test() > 0, "successful retry should reconstruct the selected carrier proof" ); });

    core_query_logical_case!(#[test] sync core_query_case_0071, "find_transactions_exact_stored_replay_preserves_count_cursor_and_order", "query.rs", 75, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c7b685cab4f2f95bc65598da4d3a1f44c9f4bc532b48879c79a2f17417cefed3", "7f9f76ae0ad2677395d223993aaeedc91ee21341f8ba38d8f327f77a819c7368", 6 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view) .expect("exact transaction baseline"); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(5_u64))), }; let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact); let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, limits, ) .expect("validate exact stored transaction query"); state_view.kura().reset_merge_query_read_counters_for_test(); let QueryResponse::Iterable(first) = validated .execute_with_replay_state( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), ) .expect("start exact stored transaction query") else { panic!("expected iterable transaction output"); }; assert_eq!(first.remaining_items, Some(27)); let mut collected = transactions_from_batch(first.batch); let mut cursor = first.continue_cursor; let mut expected_remaining = 27_u64; while let Some(current) = cursor { let next = query_handle .handle_iter_continue(current, &ALICE_ID) .expect("continue exact transaction query"); let page = transactions_from_batch(next.batch); expected_remaining = expected_remaining .saturating_sub(u64::try_from(page.len()).expect("page length fits u64")); assert_eq!(next.remaining_items, Some(expected_remaining)); collected.extend(page); cursor = next.continue_cursor; } assert_eq!(collected, expected); assert_eq!(expected_remaining, 0); let (_, complete_scans, indexed_lookups) = state_view.kura().merge_query_read_counters_for_test(); assert_eq!(complete_scans, 0); assert_eq!( indexed_lookups, 16 * 2, "exact replay validates every carrier once, then resumes through each carrier once" ); });

    core_query_logical_case!(#[test] sync core_query_case_0072, "find_transactions_sorted_prefix_matches_deterministic_full_order_across_pages", "query.rs", 76, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5c14687150f9b5bd4432230297b3039357654ec7587693e611a2674771f975da", "685642a98d82b6a958818879c3fe18dabadbc9c7132ca527e4366ef43456f116", 3 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let mut expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view) .expect("sorted transaction baseline"); expected.sort_unstable_by(|left, right| left.tiebreak_cmp(right)); let expected = expected.into_iter().skip(2).take(7).collect::<Vec<_>>(); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(7_u64)), 2), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().expect("metadata key")), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::new(Some(nonzero!(3_u64))), }; let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact); let ephemeral = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params.clone()), &ALICE_ID, &state_view, limits, ) .expect("validate sorted ephemeral transaction query"); let QueryResponse::Iterable(first_ephemeral) = ephemeral .execute_ephemeral(&query_handle, &state_view, &ALICE_ID) .expect("execute sorted ephemeral transaction query") else { panic!("expected sorted iterable transaction output"); }; assert_eq!(first_ephemeral.remaining_items, Some(4)); assert_eq!( transactions_from_batch(first_ephemeral.batch), expected[..3] ); let stored = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, limits, ) .expect("validate sorted stored transaction query"); let QueryResponse::Iterable(first) = stored .execute_with_replay_state( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), ) .expect("start sorted stored transaction query") else { panic!("expected sorted iterable transaction output"); }; let mut collected = transactions_from_batch(first.batch); let mut cursor = first.continue_cursor; while let Some(current) = cursor { let next = query_handle .handle_iter_continue(current, &ALICE_ID) .expect("continue sorted transaction query"); collected.extend(transactions_from_batch(next.batch)); cursor = next.continue_cursor; } assert_eq!(collected, expected); });

    core_query_logical_case!(#[test] sync core_query_case_0073, "find_transactions_exact_replay_fails_closed_on_sidecar_corruption", "query.rs", 77, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c0c3f13bafc43f656be82a502d45c51f3c145c8b52f8a145825f9a348bbf591f", "142ead4afad4101e46268b00c6a562e77565f0cc7d621c2f0619b6b9064e85e0", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let target_entry_hash = fixture.target_entry_hash; let state = Arc::new(fixture.sandbox.state); let state_view = state.view(); let query_handle = state_view.query_handle().clone(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Exact), ) .expect("validate exact replay corruption query"); let QueryResponse::Iterable(first) = validated .execute_with_replay_state( &query_handle, &state_view, &ALICE_ID, Arc::downgrade(&state), ) .expect("start exact replay corruption query") else { panic!("expected iterable transaction output"); }; let mut cursor = first.continue_cursor.expect("exact query continuation"); state .kura() .remove_merge_entry_payload_for_test(target_entry_hash); loop { match query_handle.handle_iter_continue(cursor, &ALICE_ID) { Ok(next) => { cursor = next.continue_cursor.expect( "replay must encounter selected corruption before exhausting the cursor", ); } Err(err) => { assert!(matches!(err, Error::Conversion(_))); break; } } } });

    core_query_logical_case!(#[test] sync core_query_case_0074, "find_transactions_stored_without_replay_rejects_required_continuation", "query.rs", 78, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3d675c11620ee7681709d537cbde1a286e1b843d0fa605d9d735cd8026bcb4de", "5c6459aac6e53044dcb62dac65e8e02bd723c78fde8345e1207ce98a7df32c55", 4 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params.clone()), &ALICE_ID, &state_view, limits, ) .expect("validate stored transaction query"); let err = validated .execute(&query_handle, &state_view, &ALICE_ID) .expect_err("borrowed stored execution cannot safely retain a transaction tail"); assert!(matches!(err, Error::Conversion(message) if message.contains("replay-capable"))); let terminal_params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 0), ..params }; let terminal = ValidQueryRequest::validate_for_client_parts( find_transactions_request(terminal_params), &ALICE_ID, &state_view, limits, ) .expect("validate terminal stored transaction query"); let QueryResponse::Iterable(output) = terminal .execute(&query_handle, &state_view, &ALICE_ID) .expect("one-page bounded query does not need replay state") else { panic!("expected iterable transaction output"); }; assert_eq!(transactions_from_batch(output.batch).len(), 2); assert!(!output.has_more); assert!(output.continue_cursor.is_none()); });

    core_query_logical_case!(#[test] sync core_query_case_0075, "find_transactions_bounded_defers_old_corruption_but_exact_fails", "query.rs", 79, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "316172d9e1f220361dd3c1cf69201017929c6f06c61a4cf22ab1648f38a41c76", "7d41a5634e620f608a9a86ae028ba42292eda7878c77fb6da7df7d22ec546390", 2 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); fixture .sandbox .state .kura() .remove_merge_entry_payload_for_test(fixture.unrelated_entry_hash); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting::default(), fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let bounded = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params.clone()), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Bounded), ) .expect("validate bounded query"); let QueryResponse::Iterable(output) = bounded .execute_ephemeral(&query_handle, &state_view, &ALICE_ID) .expect("bounded first page avoids corrupt oldest carrier") else { panic!("expected bounded transaction output"); }; assert_eq!(transactions_from_batch(output.batch).len(), 2); let exact = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, QueryLimits::default().with_count_mode(QueryCountMode::Exact), ) .expect("validate exact query"); let err = exact .execute_ephemeral(&query_handle, &state_view, &ALICE_ID) .expect_err("exact query must validate corrupt selected history"); assert!(matches!(err, Error::Conversion(_))); });

    core_query_logical_case!(#[test] sync core_query_case_0076, "find_transactions_rejects_unbounded_or_oversized_sorted_prefix", "query.rs", 80, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "64209026dcaac8e0f2a6f8e461135a3f4aa621d11889ea5aae7a564817a24e5f", "ee9bfd147f9df45cfa38da35b9f790a33ef1e1b431a0d8f7f4bcecfa664d83e9", 1 => { use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting}; let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture(); let state_view = fixture.sandbox.state.view(); let query_handle = state_view.query_handle().clone(); let sorted = Sorting { sort_by_metadata_key: Some("rank".parse().expect("metadata key")), order: Some(SortOrder::Asc), }; let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded); for pagination in [ Pagination::default(), Pagination::new(Some(nonzero!(4_097_u64)), 0), Pagination::new(Some(nonzero!(1_u64)), 4_096), ] { let params = QueryParams { pagination, sorting: sorted.clone(), fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let validated = ValidQueryRequest::validate_for_client_parts( find_transactions_request(params), &ALICE_ID, &state_view, limits, ) .expect("materialization budget is enforced during execution"); let err = validated .execute_ephemeral(&query_handle, &state_view, &ALICE_ID) .expect_err("unsafe sorted prefix must be rejected"); assert_eq!(err, Error::GasBudgetExceeded); } });

    core_query_logical_case!(#[tokio::test] async core_query_case_0077, "find_transactions_by_block_hash_uses_block_index", "query.rs", 81, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "85e5c98f7ffa7ae6bb836b273f10f83b76d4cfbba24c0afe5d69a09aea44c8f6", "60c5f86e680b80ab1b478c83c2ad1614fc6707f2b7d8043699ce42ba57a96b37", 4 => { let state = state_with_test_blocks_and_transactions(8, 1, 1)?; let state_view = state.view(); let block = state_view .kura() .get_block(nonzero!(4_usize)) .expect("block available"); let block_hash = block.hash(); let txs = ValidQuery::execute( FindTransactions, CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| { p.equals("block_hash", block_hash.to_string()) }), &state_view, )? .collect::<Vec<_>>(); assert_eq!(txs.len(), 2); assert!(txs.iter().all(|tx| tx.block_hash == block_hash)); assert_eq!( txs.iter().map(|tx| tx.entrypoint_hash).collect::<Vec<_>>(), block.entrypoint_hashes().rev().collect::<Vec<_>>() ); let unknown_hash = iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked( Hash::new("missing block"), ); let missing = ValidQuery::execute( FindTransactions, CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| { p.equals("block_hash", unknown_hash.to_string()) }), &state_view, )? .collect::<Vec<_>>(); assert!(missing.is_empty()); Ok(()) });

    core_query_logical_case!(#[tokio::test] async core_query_case_0078, "find_transactions_by_entrypoint_hash_uses_kura_index", "query.rs", 82, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e72f5056dfe46c2fc89023511039a445ff25142289661a731d872520610d017d", "fb380e8d618453baf0170ae05366ffac4c3ed19e794c2d13c5d53a3f7ec1f59e", 6 => { let num_blocks = 8; let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?; let state_view = state.view(); let block = state_view .kura() .get_block(nonzero!(4_usize)) .expect("block available"); let entrypoint_hash = block .entrypoint_hashes() .next() .expect("test block has transactions"); let indexed_heights = state_view .kura() .get_block_heights_by_entrypoint_hash(entrypoint_hash) .expect("test Kura transaction index is complete"); assert_eq!( indexed_heights, (1..=num_blocks) .filter_map(|height| std::num::NonZeroUsize::new(height as usize)) .collect() ); let txs = ValidQuery::execute( FindTransactions, CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| { p.equals("entrypoint_hash", entrypoint_hash.to_string()) }), &state_view, )? .collect::<Vec<_>>(); assert_eq!(txs.len() as u64, num_blocks); assert!(txs.iter().all(|tx| tx.entrypoint_hash == entrypoint_hash)); assert_eq!( txs.iter().map(|tx| tx.block_hash).collect::<Vec<_>>(), (1..=num_blocks) .rev() .map(|height| { state_view .kura() .get_block(std::num::NonZeroUsize::new(height as usize).unwrap()) .expect("block available") .hash() }) .collect::<Vec<_>>() ); let unknown_hash = iroha_crypto::HashOf::< iroha_data_model::transaction::signed::TransactionEntrypoint, >::from_untyped_unchecked(Hash::new( "missing transaction entrypoint", )); let missing = ValidQuery::execute( FindTransactions, CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| { p.equals("entrypoint_hash", unknown_hash.to_string()) }), &state_view, )? .collect::<Vec<_>>(); assert!(missing.is_empty()); state_view .kura() .prune_to_height(4) .expect("prune test blocks"); assert_eq!( state_view .kura() .get_block_heights_by_entrypoint_hash(entrypoint_hash) .expect("test Kura transaction index is complete"), (1..=4) .filter_map(|height| std::num::NonZeroUsize::new(height as usize)) .collect() ); Ok(()) });

    #[tokio::test]
    async fn find_transactions_by_authority_timestamp_and_result_use_kura_indexes() -> Result<()> {
        let num_blocks = 8;
        let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
        let state_view = state.view();
        let all_txs = ValidQuery::execute(FindTransactions, CompoundPredicate::PASS, &state_view)?
            .collect::<Vec<_>>();
        let first_tx = all_txs.first().expect("test state has transactions");
        let authority = first_tx
            .entrypoint
            .authority_opt()
            .expect("test transaction has authority")
            .clone();
        let timestamp_ms = first_tx
            .entrypoint
            .creation_time_ms()
            .expect("test transaction has timestamp");

        assert_eq!(
            state_view
                .kura()
                .get_block_heights_by_transaction_authority(&authority)
                .expect("test Kura transaction index is complete")
                .len() as u64,
            num_blocks
        );
        assert_eq!(
            state_view
                .kura()
                .get_block_heights_by_transaction_timestamp_ms(timestamp_ms)
                .expect("test Kura transaction index is complete")
                .len() as u64,
            num_blocks
        );
        assert_eq!(
            state_view
                .kura()
                .get_block_heights_by_transaction_result_status(false)
                .expect("test Kura transaction index is complete")
                .len() as u64,
            num_blocks
        );

        let by_authority = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
                p.equals("authority", authority.to_string())
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        let expected_by_authority = all_txs
            .iter()
            .filter(|tx| tx.entrypoint.authority_opt() == Some(&authority))
            .count();
        assert_eq!(by_authority.len(), expected_by_authority);
        assert!(
            by_authority
                .iter()
                .all(|tx| tx.entrypoint.authority_opt() == Some(&authority))
        );

        let by_timestamp = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
                p.equals("timestamp_ms", timestamp_ms)
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        let expected_by_timestamp = all_txs
            .iter()
            .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
            .count();
        assert_eq!(by_timestamp.len(), expected_by_timestamp);
        assert!(
            by_timestamp
                .iter()
                .all(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
        );

        let failed = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
                p.equals("result_ok", false)
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert_eq!(failed.len() as u64, num_blocks);
        assert!(failed.iter().all(|tx| tx.result.as_ref().is_err()));

        let missing_authority = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
                p.equals("authority", BOB_ID.to_string())
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert!(missing_authority.is_empty());

        let contradictory_authority = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
                p.equals("authority", authority.to_string())
                    .equals("authority", BOB_ID.to_string())
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert!(contradictory_authority.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn find_transactions_by_filter_timestamp_range_uses_kura_index() -> Result<()> {
        let num_blocks = 8;
        let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
        let state_view = state.view();
        let all_txs = ValidQuery::execute(FindTransactions, CompoundPredicate::PASS, &state_view)?
            .collect::<Vec<_>>();
        let first_tx = all_txs.first().expect("test state has transactions");
        let timestamp_ms = first_tx
            .entrypoint
            .creation_time_ms()
            .expect("test transaction has timestamp");
        let result_ok = first_tx.result.as_ref().is_ok();

        let expected_heights = all_txs
            .iter()
            .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
            .filter_map(|tx| state_view.kura().get_block_height_by_hash(tx.block_hash))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            state_view
                .kura()
                .get_block_heights_by_transaction_timestamp_range(
                    Some(timestamp_ms),
                    Some(timestamp_ms)
                )
                .expect("test Kura transaction index is complete"),
            expected_heights
        );

        let by_timestamp_range = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
                iroha_data_model::query::CommittedTxFilters {
                    ts_ge: Some(timestamp_ms),
                    ts_le: Some(timestamp_ms),
                    ..Default::default()
                },
            ),
            &state_view,
        )?
        .collect::<Vec<_>>();
        let expected_by_range = all_txs
            .iter()
            .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
            .count();
        assert_eq!(by_timestamp_range.len(), expected_by_range);
        assert!(
            by_timestamp_range
                .iter()
                .all(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
        );

        let by_timestamp_and_result = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
                iroha_data_model::query::CommittedTxFilters {
                    ts_ge: Some(timestamp_ms),
                    ts_le: Some(timestamp_ms),
                    result_ok: Some(result_ok),
                    ..Default::default()
                },
            ),
            &state_view,
        )?
        .collect::<Vec<_>>();
        let expected_by_timestamp_and_result = all_txs
            .iter()
            .filter(|tx| {
                tx.entrypoint.creation_time_ms() == Some(timestamp_ms)
                    && tx.result.as_ref().is_ok() == result_ok
            })
            .count();
        assert_eq!(
            by_timestamp_and_result.len(),
            expected_by_timestamp_and_result
        );
        assert!(by_timestamp_and_result.iter().all(|tx| {
            tx.entrypoint.creation_time_ms() == Some(timestamp_ms)
                && tx.result.as_ref().is_ok() == result_ok
        }));

        let impossible_lower_bound = timestamp_ms + 1;
        assert!(
            state_view
                .kura()
                .get_block_heights_by_transaction_timestamp_range(
                    Some(impossible_lower_bound),
                    Some(timestamp_ms)
                )
                .expect("test Kura transaction index is complete")
                .is_empty()
        );
        let impossible_range = ValidQuery::execute(
            FindTransactions,
            CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
                iroha_data_model::query::CommittedTxFilters {
                    ts_ge: Some(impossible_lower_bound),
                    ts_le: Some(timestamp_ms),
                    ..Default::default()
                },
            ),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert!(impossible_range.is_empty());

        assert_eq!(expected_heights.len() as u64, num_blocks);

        Ok(())
    }

    #[tokio::test]
    async fn find_proof_records_intersects_backend_and_status_indexes() -> Result<()> {
        fn proof_record(
            backend: &str,
            proof_byte: u8,
            status: iroha_data_model::proof::ProofStatus,
        ) -> iroha_data_model::proof::ProofRecord {
            iroha_data_model::proof::ProofRecord {
                id: iroha_data_model::proof::ProofId {
                    backend: backend.into(),
                    proof_hash: [proof_byte; 32],
                },
                vk_ref: None,
                vk_commitment: None,
                status,
                verified_at_height: Some(1),
                bridge: None,
            }
        }

        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let mut state = State::new_for_testing(World::default(), kura, query_handle);
        let target = proof_record(
            "halo2/test",
            1,
            iroha_data_model::proof::ProofStatus::Verified,
        );
        let same_backend_wrong_status = proof_record(
            "halo2/test",
            2,
            iroha_data_model::proof::ProofStatus::Rejected,
        );
        let wrong_backend_same_status = proof_record(
            "stark/test",
            3,
            iroha_data_model::proof::ProofStatus::Verified,
        );
        let mut proof_status_index = std::collections::BTreeMap::<
            iroha_data_model::proof::ProofStatus,
            std::collections::BTreeSet<iroha_data_model::proof::ProofId>,
        >::new();
        for record in [
            target.clone(),
            same_backend_wrong_status.clone(),
            wrong_backend_same_status.clone(),
        ] {
            state.world.proofs.insert(record.id.clone(), record.clone());
            proof_status_index
                .entry(record.status)
                .or_default()
                .insert(record.id);
        }
        for (status, proof_ids) in proof_status_index {
            state.world.proofs_by_status.insert(status, proof_ids);
        }

        let state_view = state.view();
        assert_eq!(
            state_view
                .world()
                .proofs_by_backend_iter("halo2/test")
                .count(),
            2,
            "fixture should populate the backend range used by the query planner",
        );

        let matching = ValidQuery::execute(
            iroha_data_model::query::proof::prelude::FindProofRecords,
            CompoundPredicate::<iroha_data_model::proof::ProofRecord>::build(|p| {
                p.equals("backend", "halo2/test")
                    .equals("status", iroha_data_model::proof::ProofStatus::Verified)
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert_eq!(matching, vec![target.clone()]);

        let backend_only = ValidQuery::execute(
            iroha_data_model::query::proof::prelude::FindProofRecordsByBackend {
                backend: "halo2/test".into(),
            },
            CompoundPredicate::<iroha_data_model::proof::ProofRecord>::PASS,
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert_eq!(
            backend_only,
            vec![target.clone(), same_backend_wrong_status.clone()],
            "backend-specific proof query must not leak records from another backend",
        );

        let missing_backend = ValidQuery::execute(
            iroha_data_model::query::proof::prelude::FindProofRecordsByBackend {
                backend: "missing/backend".into(),
            },
            CompoundPredicate::<iroha_data_model::proof::ProofRecord>::PASS,
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert!(missing_backend.is_empty());

        let contradictory_backend = ValidQuery::execute(
            iroha_data_model::query::proof::prelude::FindProofRecords,
            CompoundPredicate::<iroha_data_model::proof::ProofRecord>::build(|p| {
                p.equals("backend", "halo2/test")
                    .equals("backend", "stark/test")
            }),
            &state_view,
        )?
        .collect::<Vec<_>>();
        assert!(contradictory_backend.is_empty());

        Ok(())
    }

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0079, "iter_dispatch_domains_ids_only_projection", "query.rs", 86, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "2791a66ae8edb4dea6e0531f16b9f2901fdc11841186a5084d4c92f07f053000", "eae187b2101c8ff14a0dcbba9e9b432209cfb5dd6ccec66b605248d9e38b5088", 3 => { use iroha_data_model::query::{ self, QueryItemKind, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }; let d1: Domain = Domain::new(DomainId::try_new("w1", "universal").unwrap()).build(&ALICE_ID); let d2: Domain = Domain::new(DomainId::try_new("w2", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let world = World::with([d1.clone(), d2.clone()], [account], []); let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::domain::prelude::FindDomains, ), item: QueryItemKind::Domain, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::ids_only()), params: query::parameters::QueryParams::default(), }; let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::DomainId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == d1.id())); assert!(ids.iter().any(|id| id == d2.id())); });

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0080, "iter_dispatch_accounts_ids_only_projection", "query.rs", 87, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "6a0aaf89bc9ae0f88fcf0adba9d86220b85c8f97161efc0dc1442198ab64f16a", "eb10300ecee8749bc4877e9821e77a63585a0e8c58bb6189736dcd8323da2090", 3 => { use iroha_data_model::query::{ self, QueryItemKind, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let a = Account::new(a_id.clone()).build(&a_id); let b = Account::new(b_id.clone()).build(&b_id); let world = World::with([w], [a.clone(), b.clone()], []); let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::account::prelude::FindAccounts, ), item: QueryItemKind::Account, predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Account>::PASS), selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Account>::ids_only()), params: query::parameters::QueryParams::default(), }; let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::AccountId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == &a_id)); assert!(ids.iter().any(|id| id == &b_id)); });

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0081, "iter_dispatch_asset_definitions_ids_only_projection", "query.rs", 88, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "9701105e9a648c48ddc12d981eab0f1376c88b47c0c6988f3e16268a7b29a2ff", "5645cd486d873eeeb5c278d25d0d15c68ff958f428b0c3cc4187faaeca856619", 3 => { use iroha_data_model::query::{ self, QueryItemKind, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "tulip".parse().unwrap(), ), "tulip".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let world = World::with([domain], [account], [ad1.clone(), ad2.clone()]); let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwp = QueryWithParams { query: (), query_payload: norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ), item: QueryItemKind::AssetDefinition, predicate_bytes: norito::codec::Encode::encode( &CompoundPredicate::<AssetDefinition>::PASS, ), selector_bytes: norito::codec::Encode::encode( &SelectorTuple::<AssetDefinition>::ids_only(), ), params: query::parameters::QueryParams::default(), }; let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::AssetDefinitionId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == ad1.id())); assert!(ids.iter().any(|id| id == ad2.id())); });

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0082, "iter_dispatch_nfts_ids_only_projection", "query.rs", 89, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "363e255400bd93b085777811bf469d81a80ca0851dfbd161b23807a19de67a98", "e76287fa50f0c9c326edb5c014d6889fe8ced01fb25002bcea060cae4ef33e2f", 3 => { use iroha_data_model::query::{ self, QueryBox, QueryWithFilter, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let nft1 = Nft::new("n1$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); let nft2 = Nft::new("n2$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID); let world = World::with_assets([domain], [account], [], [], [nft1.clone(), nft2.clone()]); let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwf: QueryWithFilter<_> = QueryWithFilter::new( (), CompoundPredicate::PASS, SelectorTuple::<Nft>::ids_only(), ); let qbox: QueryBox<query::QueryOutputBatchBox> = qwf.into(); let qwp = QueryWithParams::new(&qbox, query::parameters::QueryParams::default()); let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::NftId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == nft1.id())); assert!(ids.iter().any(|id| id == nft2.id())); });

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0083, "iter_dispatch_roles_ids_only_projection", "query.rs", 90, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "d8ad1df4ad9df346703ff48c38115ddaa9df6486e1389b97dbc1195663a1f1ef", "1730cf9c12212c882742f40ac6dbc43086fd8fe55e0bb769e7125ff037133af5", 3 => { use iroha_data_model::query::{ self, QueryBox, QueryWithFilter, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let role1 = Role::new("r1".parse().unwrap(), ALICE_ID.clone()).build(&ALICE_ID); let role2 = Role::new("r2".parse().unwrap(), ALICE_ID.clone()).build(&ALICE_ID); let world = { let mut w = World::with( [domain], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], [], ); let mut block = w.block(); block.roles.insert(role1.id().clone(), role1.clone()); block.roles.insert(role2.id().clone(), role2.clone()); block.commit(); w }; let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwf: QueryWithFilter<_> = QueryWithFilter::new( (), CompoundPredicate::PASS, SelectorTuple::<Role>::ids_only(), ); let qbox: QueryBox<query::QueryOutputBatchBox> = qwf.into(); let qwp = QueryWithParams::new(&qbox, query::parameters::QueryParams::default()); let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::RoleId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == role1.id())); assert!(ids.iter().any(|id| id == role2.id())); });

    core_query_logical_case!(#[cfg(feature = "ids_projection")] #[tokio::test] async core_query_case_0084, "iter_dispatch_triggers_ids_only_projection", "query.rs", 91, "fe9d895aa8749a9274f7f17a455d0bb61b831622f5966b5e9329f8a49e45ead2", "c841309438289c62fbc9717b19bfce077426b748212d40ba97a1a11cdbe9b2a8", "817c15f799b193da9cbb33d97c145e5c19a384bb983d22f12911680bbdd2c2c5", 3 => { use iroha_data_model::{ events::time::{ExecutionTime, TimeEventFilter}, query::{ self, QueryBox, QueryWithFilter, QueryWithParams, dsl::{CompoundPredicate, SelectorTuple}, }, }; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut world = World::with([domain], [account], []); { let mut block = world.triggers.block(); let mut tx = block.transaction(); let action = Action::new( [Log::new(iroha_logger::Level::INFO, "x".into())], Repeats::Indefinitely, ALICE_ID.clone(), TimeEventFilter::new(ExecutionTime::PreCommit), ) .expect("trigger action fixture satisfies validation invariants"); let t1 = Trigger::new("t1".parse().unwrap(), action.clone()) .try_into() .unwrap(); let t2 = Trigger::new("t2".parse().unwrap(), action) .try_into() .unwrap(); tx.add_time_trigger(t1).unwrap(); tx.add_time_trigger(t2).unwrap(); tx.apply(); block.commit(); } let kura = Kura::blank_kura_for_testing(); let query_handle = LiveQueryStore::start_test(); let state = State::new(world, kura, query_handle.clone()); let state_view = state.view(); let qwf: QueryWithFilter<_> = QueryWithFilter::new( (), CompoundPredicate::PASS, SelectorTuple::<Trigger>::ids_only(), ); let qbox: QueryBox<query::QueryOutputBatchBox> = qwf.into(); let qwp = QueryWithParams::new(&qbox, query::parameters::QueryParams::default()); let req = ValidQueryRequest::validate_for_client_parts( QueryRequest::Start(qwp), &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = req.execute(&query_handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let ids = match batch.into_iter().next().expect("slice") { query::QueryOutputBatchBox::TriggerId(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(ids.len(), 2); assert!(ids.iter().any(|id| id == &"t1".parse().unwrap())); assert!(ids.iter().any(|id| id == &"t2".parse().unwrap())); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0085, "iter_dispatch_asset_definitions_sort_asc", "query.rs", 92, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "441683be2f658d46c61b98cc1dbe51fbfef404af93fbb7e15768ddb4c3c9b42c", "277066be556604fc8ec692daaca61bf6231bedc9eca33bc84f257bcfa9d90530", 4 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "tulip".parse().unwrap(), ), "tulip".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let ad3 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "peony".parse().unwrap(), ), "peony".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); ad1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); ad2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); let world = World::with([domain], [account], [ad1.clone(), ad2.clone(), ad3.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload, ), ); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); assert_eq!(v[0].id(), ad1.id()); assert_eq!(v[1].id(), ad2.id()); assert_eq!(v[2].id(), ad3.id()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0086, "iter_dispatch_accounts_sort_asc_end_to_end", "query.rs", 93, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e5747cd9afdf227b4e927df820456af09d373919273445030159c3e7714a356f", "e5cccd7a50518ee42c40c3402b1354489ae97108a27fc80e1d4bb1ca674363a5", 4 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let (c_id, _) = iroha_test_samples::gen_account_in("w"); let a = Account::new(a_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(2))); m }) .build(&a_id); let b = Account::new(b_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(&b_id); let c = Account::new(c_id.clone()).build(&c_id); let world = World::with([w], [a.clone(), b.clone(), c.clone()], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::default(), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch, _rem, _cur) = first.into_parts(); let v = match batch.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v.len(), 3); assert_eq!(v[0].id(), &b_id); assert_eq!(v[1].id(), &a_id); assert_eq!(v[2].id(), &c_id); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0087, "iter_dispatch_accounts_sort_desc_batched", "query.rs", 94, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "f7ff9a982dffb8be496155cd8d7302aac1eb30e3dbd77cdb2534792264317795", "16027c15b9489e3734f2748e74c6219bda0b3d6a6d3056d93aee3826978447bd", 8 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; use nonzero_ext::nonzero; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let (c_id, _) = iroha_test_samples::gen_account_in("w"); let a = Account::new(a_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(2))); m }) .build(&a_id); let b = Account::new(b_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(&b_id); let c = Account::new(c_id.clone()).build(&c_id); let world = World::with([w], [a.clone(), b.clone(), c.clone()], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 2); assert_eq!(v1[0].id(), &a_id); assert_eq!(v1[1].id(), &b_id); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), &c_id); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0088, "iter_dispatch_asset_definitions_sort_desc_batched", "query.rs", 95, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "01596839c35c40be3ba52345ca50cf5e910ad3cd29b1432c850d82c757315aab", "f10bf43d3d3b5d5a23dd28282b52d1739cf457753652cf4cc0c43fcf3b01cbc3", 8 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use nonzero_ext::nonzero; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "rose".parse().unwrap(), ), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "tulip".parse().unwrap(), ), "tulip".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let ad3 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "peony".parse().unwrap(), ), "peony".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); ad1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); ad2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); let world = World::with([domain], [account], [ad1.clone(), ad2.clone(), ad3.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::default(), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::new(Some(nonzero!(2_u64))), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload, ), ); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 2); assert_eq!(v1[0].id(), ad2.id()); assert_eq!(v1[1].id(), ad1.id()); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), ad3.id()); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0089, "iter_dispatch_asset_definitions_offset_and_fetch_size_interplay_asc", "query.rs", 96, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "76521369346c56043dc37e721e5918104bc5e1eb301a9d2f458bbbe318317fd3", "de896c61d19a9b57ea70384fde2209eb349091356441c32eed54359e1bdbdbb7", 7 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; use nonzero_ext::nonzero; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut ad0 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a0".parse().unwrap(), ), "a0".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a1".parse().unwrap(), ), "a1".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a2".parse().unwrap(), ), "a2".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); ad0.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(0))); ad1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); ad2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); let world = World::with([domain], [account], [ad0.clone(), ad1.clone(), ad2.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 1), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload, ), ); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 1); assert_eq!(v1[0].id(), ad1.id()); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), ad2.id()); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0090, "iter_dispatch_asset_definitions_offset_and_fetch_size_interplay_desc", "query.rs", 97, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "ac940f78873997bf6954f68948c96c0ca4516b998b7c6126b55416645ef24a9f", "3d6ef4b38c037f5c0947336612cddc42576d657d2cac0009631da5e499664410", 7 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; use nonzero_ext::nonzero; let domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID); let mut ad0 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a0".parse().unwrap(), ), "a0".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad1 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a1".parse().unwrap(), ), "a1".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); let mut ad2 = AssetDefinition::numeric( iroha_data_model::asset::AssetDefinitionId::derive_from_components( DomainId::try_new("w", "universal").unwrap(), "a2".parse().unwrap(), ), "a2".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&ALICE_ID); ad0.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(0))); ad1.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(1))); ad2.metadata_mut() .insert("rank".parse().unwrap(), Json::from(norito::json!(2))); let world = World::with([domain], [account], [ad0.clone(), ad1.clone(), ad2.clone()]); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 1), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let payload = norito::codec::Encode::encode( &iroha_data_model::query::asset::prelude::FindAssetsDefinitions, ); let qbox: iroha_data_model::query::QueryBox<_> = Box::new( iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new( iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS, SelectorTuple::<AssetDefinition>::default(), payload, ), ); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 1); assert_eq!(v1[0].id(), ad1.id()); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), ad0.id()); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0091, "iter_dispatch_accounts_offset_and_fetch_size_interplay", "query.rs", 98, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "e0a892a6dd4b382d873ce182cc0fb31816347c7645c750b2403ed1cf1220a01c", "304c89e928b76706173419d76d6308f7204801363098e0448794b2006c08b419", 7 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; use nonzero_ext::nonzero; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a_id, _) = iroha_test_samples::gen_account_in("w"); let (b_id, _) = iroha_test_samples::gen_account_in("w"); let (c_id, _) = iroha_test_samples::gen_account_in("w"); let a = Account::new(a_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(0))); m }) .build(&a_id); let b = Account::new(b_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(&b_id); let c = Account::new(c_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(2))); m }) .build(&c_id); let world = World::with([w], [a.clone(), b.clone(), c.clone()], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 1), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Asc), }, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 1); assert_eq!(v1[0].id(), &b_id); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), &c_id); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    core_query_logical_case!(#[tokio::test] async core_query_case_0092, "iter_dispatch_accounts_offset_and_fetch_size_interplay_desc", "query.rs", 99, "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "1d9daf689af29286b3b6050ef0a2befbc4ba5472c68879e4f2cda7121833c7de", "d5befff7b577f6622cd5f8190f466cc1541dbc19debd1c9fa673d212b9a5eb61", 7 => { use iroha_config::parameters::actual::LiveQueryStore as StoreCfg; use iroha_data_model::query::parameters::{ FetchSize, Pagination, QueryParams, SortOrder, Sorting, }; use iroha_futures::supervisor::ShutdownSignal; use iroha_primitives::json::Json; use nonzero_ext::nonzero; let w: Domain = Domain::new(DomainId::try_new("w", "universal").unwrap()).build(&ALICE_ID); let (a0_id, _) = iroha_test_samples::gen_account_in("w"); let (a1_id, _) = iroha_test_samples::gen_account_in("w"); let (a2_id, _) = iroha_test_samples::gen_account_in("w"); let a0 = Account::new(a0_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(0))); m }) .build(&a0_id); let a1 = Account::new(a1_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(1))); m }) .build(&a1_id); let a2 = Account::new(a2_id.clone()) .with_metadata({ let mut m = Metadata::default(); m.insert("rank".parse().unwrap(), Json::from(norito::json!(2))); m }) .build(&a2_id); let world = World::with([w], [a0.clone(), a1.clone(), a2.clone()], []); let kura = Kura::blank_kura_for_testing(); let store = std::sync::Arc::new(LiveQueryStore::from_config( StoreCfg::default(), ShutdownSignal::new(), )); let handle = crate::query::store::LiveQueryStoreHandle::new(store); let state = State::new(world, kura, handle.clone()); let state_view = state.view(); let params = QueryParams { pagination: Pagination::new(Some(nonzero!(2_u64)), 1), sorting: Sorting { sort_by_metadata_key: Some("rank".parse().unwrap()), order: Some(SortOrder::Desc), }, fetch_size: FetchSize::new(Some(nonzero!(1_u64))), }; let payload = norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts); let qbox: iroha_data_model::query::QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new( iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS, SelectorTuple::<Account>::default(), payload, )); let qwp = iroha_data_model::query::QueryWithParams::new(&qbox, params); let request = QueryRequest::Start(qwp); let validated = ValidQueryRequest::validate_for_client_parts( request, &ALICE_ID, &state_view, QueryLimits::default(), ) .unwrap(); let QueryResponse::Iterable(first) = validated.execute(&handle, &state_view, &ALICE_ID).unwrap() else { panic!("expected iterable") }; let (batch1, remaining, cursor) = first.into_parts(); let v1 = match batch1.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v1.len(), 1); assert_eq!(v1[0].id(), &a1_id); assert_eq!(remaining, 1); let cursor = cursor.expect("should continue"); let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap(); let (batch2, remaining2, cursor2) = next.into_parts(); let v2 = match batch2.into_iter().next().expect("slice") { iroha_data_model::query::QueryOutputBatchBox::Account(v) => v, other => panic!("unexpected batch variant: {other:?}"), }; assert_eq!(v2.len(), 1); assert_eq!(v2[0].id(), &a0_id); assert_eq!(remaining2, 0); assert!(cursor2.is_none()); });

    include!("query_find_transaction_test.rs");
}
