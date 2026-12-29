//! Query functionality. The common error type is also defined here,
//! alongside functions for converting them into HTTP responses.

use std::{
    cell::Cell,
    collections::BinaryHeap,
    num::NonZeroU64,
    ops::ControlFlow,
    sync::{Arc, Mutex, Weak},
};

use eyre::Result;
use iroha_config::parameters::{
    actual::{Pipeline as PipelineActual, Torii as ToriiActual},
    defaults::pipeline as pipeline_defaults,
};
use iroha_data_model::{
    escrow::{AnonymousAssetEscrowRecord, AssetEscrowRecord},
    prelude::*,
    query::{
        CommittedTransaction, QueryBox, QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple,
        QueryRequest, QueryResponse, SingularQueryBox, SingularQueryOutputBox,
        dsl::{CompoundPredicate, EvaluateSelector, HasProjection, SelectorMarker},
        error::QueryExecutionFail as Error,
        parameters::{DEFAULT_FETCH_SIZE, QueryParams, SortOrder},
    },
};
use mv::storage::StorageReadOnly as _;
use norito::core::{Header, NoritoSerialize};

use crate::{
    prelude::ValidSingularQuery,
    query::{
        cursor::ErasedQueryIterator,
        pagination::Paginate as _,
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

#[inline]
fn ensure_query_registry_initialized() {
    // Initialize the global query registry once. Safe to call multiple times:
    // iroha_data_model uses `OnceLock` and ignores subsequent sets.
    use iroha_data_model as dm;
    use iroha_data_model::query as dm_query;
    dm_query::set_query_registry(dm::query_registry![
        dm_query::ErasedIterQuery<dm::domain::Domain>,
        dm_query::ErasedIterQuery<dm::account::Account>,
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
        dm_query::ErasedIterQuery<dm::escrow::AssetEscrowRecord>,
        dm_query::ErasedIterQuery<dm::escrow::AnonymousAssetEscrowRecord>,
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

    fn ensure(self, items: u64, bytes: u64) -> Result<(), Error> {
        let weighted = self
            .units_per_item
            .saturating_mul(items)
            .saturating_add(self.units_per_byte.saturating_mul(bytes));
        if items > self.max_items || bytes > self.max_bytes || weighted > self.max_units {
            return Err(Error::GasBudgetExceeded);
        }
        Ok(())
    }

    fn remaining_bytes(self, items: u64, bytes: u64) -> Result<u64, Error> {
        self.ensure(items, bytes)?;
        let cap_remaining = self.max_bytes.saturating_sub(bytes);
        if self.units_per_byte == 0 {
            return Ok(cap_remaining);
        }
        let item_units = self.units_per_item.saturating_mul(items);
        let byte_units = self.units_per_byte.saturating_mul(bytes);
        let units_remaining = self
            .max_units
            .saturating_sub(item_units.saturating_add(byte_units));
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
        self.processed_items = self.processed_items.saturating_add(1);
        self.record_value_bytes(value, budget)
    }

    fn record_skipped_value<T: NoritoSerialize>(
        &mut self,
        value: &T,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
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
        self.processed_bytes = self.processed_bytes.saturating_add(encoded);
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
        self.processed_bytes = self.processed_bytes.saturating_add(encoded);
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
        self.processed_bytes = self.processed_bytes.saturating_add(encoded);
        budget.ensure(self.processed_items, self.processed_bytes)
    }

    fn record_preflighted_item(
        &mut self,
        encoded: u64,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(), Error> {
        self.processed_items = self.processed_items.saturating_add(1);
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
        return (exact <= limit)
            .then_some(exact)
            .ok_or(Error::GasBudgetExceeded);
    }

    let mut writer = BoundedLengthWriter::new(limit);
    if norito::core::serialize_to_writer(value, &mut writer).is_err() {
        return if writer.exceeded {
            Err(Error::GasBudgetExceeded)
        } else {
            Err(Error::Conversion(
                "failed to measure query result encoding".to_owned(),
            ))
        };
    }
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
    let overhead = header.saturating_add(u64::try_from(padding).unwrap_or(u64::MAX));
    if overhead > limit {
        return Err(Error::GasBudgetExceeded);
    }
    bounded_bare_encoded_len(value, limit - overhead)
        .map(|payload| overhead.saturating_add(payload))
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
    Ok(VEC_LENGTH_PREFIX.saturating_add(payload))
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
        }
    }

    /// Return limits with a different count mode.
    #[must_use]
    pub fn with_count_mode(mut self, count_mode: QueryCountMode) -> Self {
        self.count_mode = count_mode;
        self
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

impl SortableQueryOutput for AnonymousAssetEscrowRecord {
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

fn preflight_singular_source_materialization(
    query: &SingularQueryBox,
    state: &impl StateReadOnly,
    budget: Option<QueryExecutionBudget>,
) -> Result<u64, Error> {
    let Some(budget) = budget else {
        return Ok(0);
    };
    let limit = budget.remaining_bytes(1, 0)?;
    let world = state.world();

    fn charge<T: NoritoSerialize>(value: &T, remaining: &mut u64) -> Result<(), Error> {
        let bytes = bounded_bare_encoded_len(value, *remaining)?;
        *remaining = (*remaining).saturating_sub(bytes);
        Ok(())
    }

    fn reject_unbounded(name: &str) -> Error {
        Error::Conversion(format!(
            "IVM singular query `{name}` has no bounded materialization adapter"
        ))
    }

    let mut remaining = limit;

    // These entity queries otherwise clone arbitrarily large metadata/content
    // before the generic output enum can be measured. Measure the borrowed
    // state value first, so the only owned materialization is already bounded.
    // The match is deliberately exhaustive: a new singular variant cannot enter
    // metered IVM execution until it supplies either a borrowed preflight or an
    // explicitly fixed-size result. Synthesized/decode-heavy legacy singulars
    // fail closed instead of allocating first and checking later.
    match query {
        SingularQueryBox::FindExecutorDataModel(_) => {
            let model = world.executor_data_model();
            if model.permissions().is_empty() {
                return Err(reject_unbounded("FindExecutorDataModel fallback"));
            }
            charge(model, &mut remaining)?;
        }
        SingularQueryBox::FindParameters(_) => charge(world.parameters(), &mut remaining)?,
        SingularQueryBox::FindAccountById(query) => {
            if let Ok(account) = world.account(query.account_id()) {
                charge(account.value().as_ref(), &mut remaining)?;
            }
        }
        SingularQueryBox::FindAccountByAlias(query) => {
            let now_ms = state.latest_block().map_or(0, |block| {
                u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
            });
            let account_id = crate::sns::resolve_active_account_alias(
                world,
                &state.nexus().dataspace_catalog,
                query.alias(),
                now_ms,
            )
            .ok_or_else(|| reject_unbounded("FindAccountByAlias without indexed binding"))?;
            if let Ok(account) = world.account(&account_id) {
                charge(account.value().as_ref(), &mut remaining)?;
            }
        }
        SingularQueryBox::FindAliasesByAccountId(_) => {
            return Err(reject_unbounded("FindAliasesByAccountId"));
        }
        SingularQueryBox::FindAccountRecoveryPolicyByAlias(query) => {
            if let Some(policy) = world.account_recovery_policies().get(query.alias()) {
                charge(policy, &mut remaining)?;
            }
        }
        SingularQueryBox::FindAccountRecoveryRequestByAlias(query) => {
            if let Some(request) = world.account_recovery_requests().get(query.alias()) {
                charge(request, &mut remaining)?;
            }
        }
        SingularQueryBox::FindProofRecordById(query) => {
            if let Some(record) = world.proofs().get(&query.id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindContractManifestByCodeHash(query) => {
            if let Some(manifest) = world.contract_manifests().get(&query.code_hash) {
                charge(manifest, &mut remaining)?;
            }
        }
        SingularQueryBox::FindAbiVersion(_) => {}
        SingularQueryBox::FindAssetById(query) => {
            if let Ok(asset) = world.asset(query.asset_id()) {
                charge(asset.value().as_ref(), &mut remaining)?;
            }
        }
        SingularQueryBox::FindDomainById(query) => {
            if let Ok(domain) = world.domain(query.domain_id()) {
                charge(domain, &mut remaining)?;
            }
        }
        SingularQueryBox::FindAssetDefinitionById(query) => {
            if let Some(definition) = world.asset_definitions().get(query.asset_definition_id()) {
                charge(definition, &mut remaining)?;
            }
        }
        SingularQueryBox::FindAssetEscrowById(query) => {
            if let Some(record) = world.asset_escrows().get(&query.escrow_id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindAnonymousAssetEscrowById(query) => {
            if let Some(record) = world.anonymous_asset_escrows().get(&query.escrow_id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindTriggerById(_) => {
            return Err(reject_unbounded("FindTriggerById"));
        }
        SingularQueryBox::FindTwitterBindingByHash(query) => {
            if let Some(record) = world.twitter_bindings().get(&query.binding_hash.digest) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindOracleFeedById(query) => {
            if let Some(record) = world.oracle_feeds().get(&query.feed_id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindOracleDisputeById(query) => {
            if let Some(record) = world.oracle_disputes().get(&query.dispute_id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindOracleChangeById(query) => {
            if let Some(record) = world.oracle_changes().get(&query.change_id) {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindOracleProviderStatsByKey(_) => {}
        SingularQueryBox::FindLatestDefiOracleAttestation(query) => {
            if let Some(record) = world
                .defi_oracle_attestations()
                .get(&query.key)
                .and_then(|records| records.last())
            {
                charge(record, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDomainEndorsements(query) => {
            if let Some(hashes) = world.domain_endorsements_by_domain().get(&query.domain_id) {
                charge(hashes, &mut remaining)?;
                for hash in hashes {
                    if let Some(record) = world.domain_endorsements().get(hash) {
                        charge(record, &mut remaining)?;
                    }
                }
            }
        }
        SingularQueryBox::FindDomainEndorsementPolicy(query) => {
            if let Some(policy) = world.domain_endorsement_policies().get(&query.domain_id) {
                charge(policy, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDomainCommittee(query) => {
            if let Some(committee) = world.domain_committees().get(&query.committee_id) {
                charge(committee, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDaPinIntentByTicket(query) => {
            if let Some(intent) = world.da_pin_intents_by_ticket().get(&query.storage_ticket) {
                charge(intent, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDaPinIntentByManifest(query) => {
            if let Some(ticket) = world.da_pin_intents_by_manifest().get(&query.manifest_hash)
                && let Some(intent) = world.da_pin_intents_by_ticket().get(ticket)
            {
                charge(intent, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDaPinIntentByAlias(query) => {
            if let Some(ticket) = world.da_pin_intents_by_alias().get(&query.alias)
                && let Some(intent) = world.da_pin_intents_by_ticket().get(ticket)
            {
                charge(intent, &mut remaining)?;
            }
        }
        SingularQueryBox::FindDaPinIntentByLaneEpochSequence(query) => {
            if let Some(ticket) = world.da_pin_intents_by_lane_epoch().get(&(
                query.lane_id,
                query.epoch,
                query.sequence,
            )) && let Some(intent) = world.da_pin_intents_by_ticket().get(ticket)
            {
                charge(intent, &mut remaining)?;
            }
        }
        SingularQueryBox::FindLaneRelayEnvelopeByRef(_) => {
            return Err(reject_unbounded("FindLaneRelayEnvelopeByRef"));
        }
        SingularQueryBox::FindFeeSponsorProgramById(query) => {
            if let Some(policy) = world.fee_sponsor_programs().get(&query.id) {
                charge(policy, &mut remaining)?;
            }
        }
        SingularQueryBox::FindFxCorridorPolicyRegistry(_) => {
            return Err(reject_unbounded("FindFxCorridorPolicyRegistry"));
        }
        SingularQueryBox::FindFxCorridorPolicyById(_) => {
            return Err(reject_unbounded("FindFxCorridorPolicyById"));
        }
        SingularQueryBox::FindSorafsProviderOwner(query) => {
            if let Some(owner) = world.provider_owners().get(&query.provider_id) {
                charge(owner, &mut remaining)?;
            }
        }
        SingularQueryBox::FindSorafsPinManifest(query) => {
            if let Some(manifest) = world.pin_manifests().get(&query.digest) {
                charge(manifest, &mut remaining)?;
            }
        }
        SingularQueryBox::FindSorafsOrderbookPolicy(_)
        | SingularQueryBox::FindSorafsOrderbookOrderById(_)
        | SingularQueryBox::FindSorafsOrderbookCancellationByOrderId(_)
        | SingularQueryBox::FindSorafsOrderbookReceiptById(_)
        | SingularQueryBox::FindSorafsOrderbookTradeById(_)
        | SingularQueryBox::FindSorafsOrderbookChannelById(_)
        | SingularQueryBox::FindSorafsOrderbookStatus(_)
        | SingularQueryBox::FindSorafsOrderbookOrders(_)
        | SingularQueryBox::FindSorafsOrderbookReceipts(_)
        | SingularQueryBox::FindSorafsOrderbookTrades(_)
        | SingularQueryBox::FindSorafsOrderbookChannels(_)
        | SingularQueryBox::FindSorafsOrderbookEvents(_) => {
            return Err(reject_unbounded("SoraFS orderbook query"));
        }
        SingularQueryBox::FindSorafsReservePolicy(_)
        | SingularQueryBox::FindSorafsReserveProviderById(_)
        | SingularQueryBox::FindSorafsReserveMovementById(_)
        | SingularQueryBox::FindSorafsReserveAppealById(_)
        | SingularQueryBox::FindSorafsReserveProviders(_)
        | SingularQueryBox::FindSorafsReserveMovements(_)
        | SingularQueryBox::FindSorafsReserveAppeals(_)
        | SingularQueryBox::FindSorafsReserveEvents(_) => {
            return Err(reject_unbounded("SoraFS reserve query"));
        }
        SingularQueryBox::FindSorafsPopIssuerPolicy(_)
        | SingularQueryBox::FindSorafsPopCredentialCommitmentByDigest(_)
        | SingularQueryBox::FindSorafsPopCommitmentRootByVersion(_)
        | SingularQueryBox::FindSorafsPopRevocationPublicationByVersion(_)
        | SingularQueryBox::FindSorafsPopRevocationByNonceCommitment(_)
        | SingularQueryBox::FindSorafsPopAuditDigestBySequence(_)
        | SingularQueryBox::FindSorafsPopRegistryStatus(_) => {
            return Err(reject_unbounded("SoraFS PoP registry query"));
        }
        SingularQueryBox::FindSorafsRepairTask(_)
        | SingularQueryBox::FindSorafsRepairTasks(_)
        | SingularQueryBox::FindSorafsRepairStatus(_)
        | SingularQueryBox::FindSorafsRepairEvents(_) => {
            return Err(reject_unbounded("SoraFS repair query"));
        }
        SingularQueryBox::FindSorafsProofOutcome(_)
        | SingularQueryBox::FindSorafsProofOutcomeEvents(_) => {
            return Err(reject_unbounded("SoraFS proof-outcome query"));
        }
        SingularQueryBox::FindSorafsReputationJournalAuthorityPolicy(_)
        | SingularQueryBox::FindSorafsReputationJournalEventBySourceId(_)
        | SingularQueryBox::FindSorafsReputationJournalEvents(_) => {
            return Err(reject_unbounded("SoraFS reputation-journal query"));
        }
        SingularQueryBox::FindSorafsModerationPolicy(_)
        | SingularQueryBox::FindSorafsModerationAppeal(_)
        | SingularQueryBox::FindSorafsModerationJurorEligibility(_)
        | SingularQueryBox::FindSorafsModerationCase(_)
        | SingularQueryBox::FindSorafsModerationCommit(_)
        | SingularQueryBox::FindSorafsModerationReveal(_)
        | SingularQueryBox::FindSorafsModerationChallenge(_)
        | SingularQueryBox::FindSorafsModerationOutcome(_)
        | SingularQueryBox::FindSorafsModerationNoShow(_)
        | SingularQueryBox::FindSorafsModerationStatus(_)
        | SingularQueryBox::FindSorafsModerationSnapshot(_)
        | SingularQueryBox::FindSorafsModerationEvents(_) => {
            return Err(reject_unbounded("SoraFS moderation query"));
        }
        SingularQueryBox::FindDataspaceNameOwnerById(_) => {
            return Err(reject_unbounded("FindDataspaceNameOwnerById"));
        }
        SingularQueryBox::FindMusubiReleaseByRef(_) => {
            return Err(reject_unbounded("FindMusubiReleaseByRef"));
        }
        SingularQueryBox::FindMusubiPackageVersions(_) => {
            return Err(reject_unbounded("FindMusubiPackageVersions"));
        }
        SingularQueryBox::FindMusubiPackageReleases(_) => {
            return Err(reject_unbounded("FindMusubiPackageReleases"));
        }
        SingularQueryBox::SearchMusubiPackages(_) => {
            return Err(reject_unbounded("SearchMusubiPackages"));
        }
        SingularQueryBox::FindMusubiShortAliasByName(_) => {
            return Err(reject_unbounded("FindMusubiShortAliasByName"));
        }
        SingularQueryBox::FindNftById(query) => {
            if let Ok(nft) = world.nft(query.nft_id()) {
                charge(nft.value().as_ref(), &mut remaining)?;
            }
        }
    }
    Ok(limit.saturating_sub(remaining))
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
            SingularQueryBox::FindAnonymousAssetEscrowById(q) => {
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
            SingularQueryBox::FindMusubiReleaseByRef(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiPackageVersions(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiPackageReleases(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::SearchMusubiPackages(q) => {
                Ok(SingularQueryOutputBox::from(q.execute(state)?))
            }
            SingularQueryBox::FindMusubiShortAliasByName(q) => {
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

/// Decode an erased iterable-query payload only when it is the canonical encoding of `Q`.
///
/// Norito unit structs decode from any byte slice, so decode success alone is not enough to
/// distinguish a legitimate unit query from a malformed or parameterized query payload.
fn decode_iter_query_payload_exact<Q>(payload: &[u8]) -> Option<Q>
where
    Q: norito::codec::Decode + norito::codec::Encode,
{
    let mut input = payload;
    let query = Q::decode(&mut input).ok()?;
    (norito::codec::Encode::encode(&query) == payload).then_some(query)
}

fn encode_stored_query_revalidation_request(request: &QueryRequest) -> Result<Vec<u8>, Error> {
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
            dm::domain::Domain => dm::query::domain::prelude::FindDomains,
            dm::account::Account => dm::query::account::prelude::FindAccounts,
            dm::asset::value::Asset => dm::query::asset::prelude::FindAssets,
            dm::asset::definition::AssetDefinition =>
                dm::query::asset::prelude::FindAssetsDefinitions,
            dm::repo::RepoAgreement => dm::query::repo::prelude::FindRepoAgreements,
            dm::nft::Nft => dm::query::nft::prelude::FindNfts,
            dm::rwa::Rwa => dm::query::rwa::prelude::FindRwas,
            dm::role::Role => dm::query::role::prelude::FindRoles,
            dm::role::RoleId => dm::query::role::prelude::FindRoleIds,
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
            dm::oracle::OracleChangeProposal => dm::query::oracle::prelude::FindOracleChanges,
            dm::oracle::TwitterBindingRecord =>
                dm::query::oracle::prelude::FindTwitterBindingsByUaid,
            dm::oracle::DefiOracleAttestation =>
                dm::query::oracle::prelude::FindDefiOracleAttestationsByKey,
            dm::query::CommittedTransaction => dm::query::transaction::prelude::FindTransactions,
            dm::escrow::AssetEscrowRecord => dm::query::escrow::prelude::FindAssetEscrows,
            dm::escrow::AnonymousAssetEscrowRecord =>
                dm::query::escrow::prelude::FindAnonymousAssetEscrows,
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
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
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
    let mut heap = BinaryHeap::with_capacity(keep);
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

    let mut heap = BinaryHeap::with_capacity(keep);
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

        if heap.len() < keep {
            heap.push(entry);
            continue;
        }

        let should_replace = heap
            .peek()
            .is_some_and(|worst| entry.cmp(worst) == core::cmp::Ordering::Less);
        if should_replace {
            let _ = heap.pop();
            heap.push(entry);
        }
    }

    let mut entries = heap.into_vec();
    entries.sort_unstable();
    Ok((
        entries.into_iter().map(|entry| entry.value).collect(),
        count,
    ))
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
    let mut heap = BinaryHeap::with_capacity(keep);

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

        if heap.len() < keep {
            heap.push(entry);
            continue;
        }

        let should_replace = heap
            .peek()
            .is_some_and(|worst| entry.cmp(worst) == core::cmp::Ordering::Less);
        if should_replace {
            let dropped = heap
                .pop()
                .expect("heap contains an item when replacement is requested");
            overflow_values.push(dropped.value);
            heap.push(entry);
        } else {
            overflow_values.push(entry.value);
        }
    }

    let total_after_pagination = usize::try_from(count)
        .unwrap_or(usize::MAX)
        .saturating_sub(offset)
        .min(limit);
    let batch_len =
        total_after_pagination.min(usize::try_from(fetch_size.get()).unwrap_or(usize::MAX));

    let mut prefix_entries = heap.into_vec();
    prefix_entries.sort_unstable();

    let mut first_batch_values = Vec::with_capacity(batch_len);
    let mut deferred_raw_values = Vec::with_capacity(overflow_values.len().saturating_add(offset));
    for (index, entry) in prefix_entries.into_iter().enumerate() {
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

    let offset = usize::try_from(params.pagination.offset_value()).unwrap_or(usize::MAX);
    let limit = params
        .pagination
        .limit_value()
        .map(|limit| usize::try_from(limit.get()).unwrap_or(usize::MAX));
    let fetch_size_usize = usize::try_from(fetch_size.get()).unwrap_or(usize::MAX);
    let first_take = limit.map_or(fetch_size_usize, |limit| limit.min(fetch_size_usize));
    let mut iter = iter.skip(offset).peekable();
    let first_batch_values: Vec<_> = iter.by_ref().take(first_take).collect();
    let batch_len = first_batch_values.len();
    let selector_for_deferred = selector.clone();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, fetch_size);
    let (first_batch, _next) = batch_iter.next_batch(0)?;

    let remaining_limit = limit.map(|limit| limit.saturating_sub(batch_len));
    let has_more = remaining_limit != Some(0) && iter.peek().is_some();
    if !has_more {
        return Ok(PreparedQueryStart {
            first_batch,
            remaining_items: None,
            deferred_continuation: None,
        });
    }

    let first_cursor = NonZeroU64::new(u64::try_from(batch_len).unwrap_or(u64::MAX))
        .expect("stored bounded continuation requires a non-empty first batch");
    let requested_tail = remaining_limit.unwrap_or(usize::MAX);
    let retained_item_limit = requested_tail.min(MAX_STORED_QUERY_RETAINED_ITEMS);
    let must_detect_item_overflow = requested_tail > retained_item_limit;
    let mut deferred_values = Vec::with_capacity(retained_item_limit.min(1_024));
    let mut retained_bytes = 0_u64;
    while deferred_values.len() < retained_item_limit {
        let Some(value) = iter.next() else {
            break;
        };
        let remaining_bytes = MAX_STORED_QUERY_RETAINED_BYTES.saturating_sub(retained_bytes);
        let value_bytes = match bounded_bare_encoded_len(&value, remaining_bytes) {
            Ok(bytes) => bytes,
            Err(Error::GasBudgetExceeded) => return Err(Error::CapacityLimit),
            Err(error) => return Err(error),
        };
        retained_bytes = retained_bytes.saturating_add(value_bytes);
        deferred_values.push(value);
    }
    if must_detect_item_overflow && iter.next().is_some() {
        return Err(Error::CapacityLimit);
    }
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
        if let Some(fast) = stored_sorted_fast_start_params(params, limits)? {
            let prepared = prepare_stored_sorted_start(iter, selector, fast, None)?;
            return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
        }
    } else if limits.count_mode == QueryCountMode::Bounded {
        let prepared = prepare_stored_unsorted_bounded_start(iter, selector, params, limits)?;
        return live_query_store.handle_iter_start_prepared(prepared, authority, gas_budget);
    }

    let batched = apply_query_postprocessing(iter, selector, params, limits)?;
    live_query_store.handle_iter_start(batched, authority, gas_budget)
}

#[allow(clippy::too_many_arguments)]
fn handle_iter_start_stored_replayable<I, Q>(
    iter: I,
    _query: Q,
    _predicate: CompoundPredicate<I::Item>,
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
    Q: ValidQuery<Item = I::Item> + Clone + Send + Sync + 'static,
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
    let batch_size = params
        .fetch_size
        .fetch_size
        .unwrap_or(iroha_data_model::query::parameters::DEFAULT_FETCH_SIZE);
    let max_fetch = limits.max_fetch_size;
    if batch_size.get() > max_fetch {
        return Err(Error::FetchSizeTooBig);
    }
    let mut stats = QueryExecutionStats::default();

    if limits.count_mode == QueryCountMode::Bounded && params.sorting.sort_by_metadata_key.is_none()
    {
        let fetch_size = usize::try_from(batch_size.get()).unwrap_or(usize::MAX);
        let offset = params.pagination.offset_value();
        let limit = params.pagination.limit_value().map(|limit| limit.get());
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
        skipped = skipped.saturating_add(1);
    }
    while !limit.is_some_and(|limit| count >= limit) {
        let Some(value) = iter.next() else {
            break;
        };
        count = count.saturating_add(1);
        stats.record_item(&value, budget)?;
        if first_batch_values.len() < fetch_size {
            first_batch_values.push(value);
        }
    }

    let batch_len = first_batch_values.len();
    let mut batch_iter =
        ErasedQueryIterator::new(first_batch_values.into_iter(), selector, batch_size);
    let (batch, _next) = batch_iter.next_batch(0)?;
    let remaining_items = count.saturating_sub(u64::try_from(batch_len).unwrap_or(u64::MAX));
    debug_assert_eq!(stats.processed_items(), count);
    Ok((QueryOutput::new(batch, remaining_items, None), stats))
}

fn apply_query_postprocessing_with_budget<I>(
    iter: I,
    selector: SelectorTuple<I::Item>,
    params: &QueryParams,
    limits: QueryLimits,
    budget_items: Option<u64>,
) -> Result<(ErasedQueryIterator, u64), Error>
where
    I: Iterator<Item: SortableQueryOutput>,
    I::Item: HasProjection<SelectorMarker, AtomType = ()> + Send + Sync + 'static,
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
    let (output, processed_items) = if let Some(key) = params.sorting.sort_by_metadata_key.as_ref()
    {
        // if sorting was requested, we need to retrieve all the results first
        let mut count = 0_u64;
        let mut values = Vec::new();
        let mut sort_keys = Vec::new();
        let mut tiebreak_keys = Vec::new();
        for value in iter {
            count = count.saturating_add(1);
            if budget_items.is_some_and(|limit| count > limit) {
                return Err(Error::GasBudgetExceeded);
            }
            sort_keys.push(value.get_metadata_sorting_key(key).cloned());
            tiebreak_keys.push(value.tiebreak_key());
            values.push(Some(value));
        }
        let order = params.sorting.order.unwrap_or(SortOrder::Asc);

        (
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
            ),
            count,
        )
    } else {
        // FP: this collect is very deliberate
        #[allow(clippy::needless_collect)]
        let mut count = 0_u64;
        let output = {
            let mut output = Vec::new();
            for value in iter.paginate(params.pagination) {
                count = count.saturating_add(1);
                if budget_items.is_some_and(|limit| count > limit) {
                    return Err(Error::GasBudgetExceeded);
                }
                output.push(value);
            }
            output
        };

        (
            ErasedQueryIterator::new(output.into_iter(), selector, fetch_size),
            count,
        )
    };

    Ok((output, processed_items))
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
            #[cfg(not(feature = "fast_dsl"))]
            query: QueryBox::from(iroha_data_model::query::account::prelude::FindAccounts),
            #[cfg(feature = "fast_dsl")]
            query: (),
            #[cfg(feature = "fast_dsl")]
            query_payload: Vec::new(),
            #[cfg(feature = "fast_dsl")]
            item: iroha_data_model::query::QueryItemKind::Account,
            #[cfg(feature = "fast_dsl")]
            predicate_bytes: Vec::new(),
            #[cfg(feature = "fast_dsl")]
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

    #[test]
    fn reject_fetch_size_above_max() {
        let over = u64::from(torii_defaults::APP_API_MAX_FETCH_SIZE)
            .checked_add(1)
            .expect("nonzero add");
        let request = QueryRequest::Start(QueryWithParams {
            #[cfg(not(feature = "fast_dsl"))]
            query: QueryBox::from(iroha_data_model::query::account::prelude::FindAccounts),
            #[cfg(feature = "fast_dsl")]
            query: (),
            #[cfg(feature = "fast_dsl")]
            query_payload: Vec::new(),
            #[cfg(feature = "fast_dsl")]
            item: iroha_data_model::query::QueryItemKind::Account,
            #[cfg(feature = "fast_dsl")]
            predicate_bytes: Vec::new(),
            #[cfg(feature = "fast_dsl")]
            selector_bytes: Vec::new(),
            params: QueryParams {
                fetch_size: FetchSize::new(Some(
                    std::num::NonZeroU64::new(over).expect("nonzero fetch size"),
                )),
                ..QueryParams::default()
            },
        });

        let err = validate_query_request_limits(&request, QueryLimits::from_defaults())
            .expect_err("must reject oversized fetch");
        assert!(matches!(
            err,
            ValidationFail::QueryFailed(Error::FetchSizeTooBig)
        ));
    }

    #[test]
    fn postprocessing_rejects_fetch_size_above_limits() {
        let params = QueryParams {
            fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
            ..QueryParams::default()
        };
        let iter = std::iter::once(Permission::new("p".to_owned(), Json::from(false)));
        let err = apply_query_postprocessing(
            iter,
            SelectorTuple::default(),
            &params,
            QueryLimits::new(1),
        )
        .expect_err("fetch size should be rejected");
        assert!(matches!(err, Error::FetchSizeTooBig));
    }

    #[test]
    fn postprocessing_reports_processed_items_for_sorted_queries() {
        let key: iroha_data_model::name::Name = "rank".parse().expect("name");
        let params = QueryParams {
            pagination: Pagination::new(Some(nonzero!(1_u64)), 0),
            sorting: Sorting::by_metadata_key(key),
            fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        };
        let items = vec![
            Permission::new("p1".to_owned(), Json::from(false)),
            Permission::new("p2".to_owned(), Json::from(false)),
            Permission::new("p3".to_owned(), Json::from(false)),
        ];

        let (iter, processed_items) = apply_query_postprocessing_with_budget(
            items.into_iter(),
            SelectorTuple::default(),
            &params,
            QueryLimits::new(10),
            None,
        )
        .expect("postprocess sorted query");

        assert_eq!(processed_items, 3);
        assert_eq!(iter.remaining(), Some(1));
    }

    #[test]
    fn query_limits_new_clamps_to_one() {
        let request_ok = request_with_fetch_size(1);
        validate_query_request_limits(&request_ok, QueryLimits::new(0))
            .expect("clamped fetch size should be accepted");

        let request_over = request_with_fetch_size(2);
        let err = validate_query_request_limits(&request_over, QueryLimits::new(0))
            .expect_err("clamped limit should reject larger fetch sizes");
        assert!(matches!(
            err,
            ValidationFail::QueryFailed(Error::FetchSizeTooBig)
        ));
    }

    #[test]
    fn query_limits_from_torii_uses_configured_max_fetch() {
        let root = minimal_root_with_max_fetch(3);
        let limits = QueryLimits::from_torii(&root.torii);

        let request = request_with_fetch_size(4);
        let err = validate_query_request_limits(&request, limits)
            .expect_err("configured max fetch should be enforced");
        assert!(matches!(
            err,
            ValidationFail::QueryFailed(Error::FetchSizeTooBig)
        ));
    }

    #[test]
    fn query_limits_from_pipeline_uses_configured_max_fetch() {
        let root = minimal_root_with_pipeline_max_fetch(3);
        let limits = QueryLimits::from_pipeline(&root.pipeline);

        let request = request_with_fetch_size(4);
        let err = validate_query_request_limits(&request, limits)
            .expect_err("configured pipeline max fetch should be enforced");
        assert!(matches!(
            err,
            ValidationFail::QueryFailed(Error::FetchSizeTooBig)
        ));
    }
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

enum QueryExecution {
    Stored {
        replay_state: Option<Weak<State>>,
        start_budget: Option<u64>,
    },
    Ephemeral {
        budget: Option<QueryExecutionBudget>,
    },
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

impl ValidQueryRequest {
    /// Validate a query for an API client by calling the executor.
    ///
    /// # Errors
    ///
    /// Returns an error if the query validation fails or request limits are exceeded.
    pub(crate) fn validate_for_client_parts(
        request: QueryRequest,
        authority: &AccountId,
        state_ro: &impl StateReadOnly,
        limits: QueryLimits,
    ) -> Result<Self, ValidationFail> {
        let latest_block = state_ro.latest_block().map(|block| block.header());
        Self::validate_for_client_world_parts(
            request,
            authority,
            state_ro.world(),
            latest_block,
            limits,
        )
    }

    /// Validate a query for an API client using world-state and latest committed block header.
    ///
    /// # Errors
    ///
    /// Returns an error if the query validation fails or request limits are exceeded.
    pub(crate) fn validate_for_client_world_parts(
        request: QueryRequest,
        authority: &AccountId,
        world_ro: &impl WorldReadOnly,
        latest_block: Option<BlockHeader>,
        limits: QueryLimits,
    ) -> Result<Self, ValidationFail> {
        ensure_query_registry_initialized();
        validate_query_request_limits(&request, limits)?;
        world_ro.executor().validate_query_with_world_parts(
            world_ro,
            latest_block,
            authority,
            &request,
        )?;
        Ok(Self { request, limits })
    }

    /// Validate a query for an IVM program.
    ///
    /// NOTE: The previous API used `ivm::state` types directly which are no longer exposed.
    /// This shim keeps the public surface while decoupling from IVM internals.
    /// Provide a state object that can validate a query via this trait.
    ///
    /// # Errors
    /// Returns a validation error if the request is rejected by the IVM validator.
    pub(crate) fn validate_for_ivm(
        query: QueryRequest,
        state: &mut impl IvmQueryValidator,
        limits: QueryLimits,
    ) -> Result<Self, ValidationFail> {
        ensure_query_registry_initialized();
        if matches!(&query, QueryRequest::Continue(_)) {
            return Err(ValidationFail::NotPermitted(
                "QueryRequest::Continue is not supported in IVM".to_string(),
            ));
        }
        validate_query_request_limits(&query, limits)?;
        let authority = state.authority().clone();
        state.validate_query(&authority, &query)?;
        Ok(Self {
            request: query,
            limits,
        })
    }

    /// Execute a validated query request.
    ///
    /// # Errors
    ///
    /// Returns an error if the query execution fails.
    pub(crate) fn execute(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
    ) -> Result<QueryResponse, Error> {
        self.execute_stored_and_bind_revalidation(live_query_store, state, authority, None, None)
    }

    /// Execute a validated query request with an optional state handle for
    /// bounded stored cursors that can replay one continuation page at a time.
    ///
    /// # Errors
    ///
    /// Returns an error if the query execution fails.
    #[cfg(test)]
    pub(crate) fn execute_with_replay_state(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
        replay_state: Weak<State>,
    ) -> Result<QueryResponse, Error> {
        self.execute_stored_and_bind_revalidation(
            live_query_store,
            state,
            authority,
            Some(replay_state),
            None,
        )
    }

    /// Execute a validated stored query with an owning replay state and the
    /// client-provided budget for the initial `Start` request.
    ///
    /// # Errors
    ///
    /// Returns an error if query execution or budgeted projection fails.
    pub(crate) fn execute_with_replay_state_and_start_budget(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
        replay_state: Weak<State>,
        stored_start_budget: Option<u64>,
    ) -> Result<QueryResponse, Error> {
        self.execute_stored_and_bind_revalidation(
            live_query_store,
            state,
            authority,
            Some(replay_state),
            stored_start_budget,
        )
    }

    fn execute_stored_and_bind_revalidation(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
        replay_state: Option<Weak<State>>,
        stored_start_budget: Option<u64>,
    ) -> Result<QueryResponse, Error> {
        let revalidation_archive = matches!(&self.request, QueryRequest::Start(_))
            .then(|| encode_stored_query_revalidation_request(&self.request))
            .transpose()?;
        let (response, _) = self.execute_inner_with_stats(
            live_query_store,
            state,
            authority,
            QueryExecution::Stored {
                replay_state,
                start_budget: stored_start_budget,
            },
        )?;

        if let (
            Some(archive),
            QueryResponse::Iterable(QueryOutput {
                continue_cursor: Some(cursor),
                ..
            }),
        ) = (revalidation_archive, &response)
            && let Err(error) =
                live_query_store.bind_revalidation_request(cursor, authority, archive)
        {
            live_query_store.drop_query(&cursor.query);
            return Err(error);
        }

        Ok(response)
    }

    #[allow(clippy::too_many_lines)] // not much we can do, we _need_ to list all the box types here
    fn execute_inner_with_stats(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
        execution: QueryExecution,
    ) -> Result<(QueryResponse, QueryExecutionStats), Error> {
        let Self { request, limits } = self;
        match request {
            QueryRequest::Singular(singular_query) => {
                let QueryExecution::Ephemeral { budget } = execution else {
                    let output = singular_query.execute(state)?;
                    return Ok((
                        QueryResponse::Singular(output),
                        QueryExecutionStats::default(),
                    ));
                };
                let source_bytes =
                    preflight_singular_source_materialization(&singular_query, state, budget)?;
                let mut stats = QueryExecutionStats::default();
                stats.record_preflighted_item(source_bytes, budget)?;
                let output = singular_query.execute(state)?;
                stats.record_value_bytes(&output, budget)?;
                Ok((QueryResponse::Singular(output), stats))
            }
            QueryRequest::Start(iter_query) => {
                use iroha_data_model::query;

                fn try_decode_query<Q>(
                    erased: &query::ErasedIterQuery<
                        impl HasProjection<PredicateMarker>
                        + HasProjection<SelectorMarker, AtomType = ()>
                        + Send
                        + Sync,
                    >,
                ) -> Option<Q>
                where
                    Q: norito::codec::Decode + norito::codec::Encode,
                {
                    decode_iter_query_payload_exact(erased.payload())
                }

                #[allow(clippy::too_many_arguments)]
                fn execute_decoded<T, Q>(
                    concrete: Q,
                    predicate: CompoundPredicate<T>,
                    selector: SelectorTuple<T>,
                    params: &QueryParams,
                    limits: QueryLimits,
                    state: &impl StateReadOnly,
                    live_query_store: &LiveQueryStoreHandle,
                    authority: &AccountId,
                    gas_budget: Option<u64>,
                    execution: &QueryExecution,
                ) -> Result<(QueryResponse, QueryExecutionStats), Error>
                where
                    T: HasProjection<SelectorMarker, AtomType = ()>
                        + HasProjection<PredicateMarker>
                        + SortableQueryOutput
                        + NoritoSerialize
                        + Send
                        + Sync
                        + 'static,
                    <T as HasProjection<SelectorMarker>>::Projection:
                        EvaluateSelector<T> + Send + Sync,
                    Q: ValidQuery<Item = T> + Clone + Send + Sync + 'static,
                    QueryOutputBatchBox: From<Vec<T>>,
                {
                    let (output, stats) = match execution {
                        QueryExecution::Stored { replay_state, .. } => {
                            let iter =
                                ValidQuery::execute(concrete.clone(), predicate.clone(), state)?;
                            let output = handle_iter_start_stored_replayable(
                                iter,
                                concrete,
                                predicate,
                                selector,
                                params,
                                limits,
                                live_query_store,
                                authority,
                                gas_budget,
                                replay_state.clone(),
                            )?;
                            (output, QueryExecutionStats::default())
                        }
                        QueryExecution::Ephemeral { budget } => {
                            let iter = ValidQuery::execute(concrete, predicate, state)?;
                            apply_query_postprocessing_ephemeral_with_budget(
                                iter, selector, params, limits, *budget,
                            )?
                        }
                    };
                    Ok((QueryResponse::Iterable(output), stats))
                }

                #[allow(clippy::too_many_arguments)]
                fn run_dispatch<T, Q, F>(
                    qbox: &query::QueryBox<query::QueryOutputBatchBox>,
                    params: &query::parameters::QueryParams,
                    limits: QueryLimits,
                    state: &impl StateReadOnly,
                    live_query_store: &LiveQueryStoreHandle,
                    authority: &AccountId,
                    gas_budget: Option<u64>,
                    execution: &QueryExecution,
                    decode: F,
                ) -> Result<Option<(QueryResponse, QueryExecutionStats)>, Error>
                where
                    T: Send + Sync + 'static,
                    Q: super::super::ValidQuery<Item = T> + Clone + Send + Sync + 'static,
                    T: HasProjection<SelectorMarker, AtomType = ()>
                        + HasProjection<PredicateMarker>
                        + crate::smartcontracts::isi::query::SortableQueryOutput
                        + NoritoSerialize
                        + Send
                        + Sync
                        + 'static,
                    <T as HasProjection<SelectorMarker>>::Projection:
                        EvaluateSelector<T> + Send + Sync,
                    query::QueryOutputBatchBox: From<Vec<T>>,
                    F: Fn(&query::ErasedIterQuery<T>) -> Option<Q>,
                {
                    if let Some(erased) = query::iter_query_inner::<T>(qbox) {
                        let Some(concrete) = decode(erased) else {
                            return Ok(None);
                        };
                        let predicate = erased.predicate_cloned();
                        let selector = erased.selector_cloned();
                        return execute_decoded(
                            concrete,
                            predicate,
                            selector,
                            params,
                            limits,
                            state,
                            live_query_store,
                            authority,
                            gas_budget,
                            execution,
                        )
                        .map(Some);
                    }
                    Ok(None)
                }

                let params = &iter_query.params;
                let stored_cursor_budget = match &execution {
                    QueryExecution::Stored { start_budget, .. } => {
                        let min = state.pipeline().query_stored_min_gas_units;
                        (*start_budget).or_else(|| (min > 0).then_some(min))
                    }
                    QueryExecution::Ephemeral { .. } => None,
                };
                // Fast-DSL path: when the boxed query payload is not present, reconstruct
                // from item kind and encoded predicate/selector.
                if iter_query.query_box().is_none() {
                    {
                        use iroha_data_model::query::QueryItemKind;
                        // Helpers to decode bytes into concrete predicate/selector
                        fn dec<T: norito::codec::Decode>(bytes: &[u8]) -> Result<T, Error> {
                            let mut cursor = std::io::Cursor::new(bytes);
                            norito::codec::Decode::decode(&mut cursor).map_err(|_| {
                                Error::Conversion(
                                    "failed to decode query predicate/selector".into(),
                                )
                            })
                        }
                        macro_rules! run_payload_or_default {
                            ($itemty:ty, $find:ty) => {{
                                run_payload_or_default!(
                                    @run $itemty,
                                    $find,
                                    "malformed payload for unit iterable query"
                                )
                            }};
                            (require_payload $itemty:ty, $find:ty) => {{
                                run_payload_or_default!(
                                    @run $itemty,
                                    $find,
                                    "missing or malformed parameterized iterable query payload"
                                )
                            }};
                            (@run $itemty:ty, $find:ty, $error:literal) => {{
                                let pred: iroha_data_model::query::dsl::CompoundPredicate<$itemty> =
                                    dec(&iter_query.predicate_bytes)?;
                                let sel: iroha_data_model::query::dsl::SelectorTuple<$itemty> =
                                    dec(&iter_query.selector_bytes)?;
                                let concrete: $find = decode_iter_query_payload_exact(
                                    &iter_query.query_payload,
                                )
                                .ok_or_else(|| Error::Conversion($error.into()))?;
                                return execute_decoded(
                                    concrete,
                                    pred,
                                    sel,
                                    params,
                                    limits,
                                    state,
                                    live_query_store,
                                    authority,
                                    stored_cursor_budget,
                                    &execution,
                                );
                            }};
                        }
                        match iter_query.item {
                            QueryItemKind::Domain => {
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(
                                        require_payload iroha_data_model::domain::Domain,
                                        iroha_data_model::query::domain::prelude::FindDomainsByAccountId
                                    )
                                }
                                run_payload_or_default!(
                                    iroha_data_model::domain::Domain,
                                    iroha_data_model::query::domain::prelude::FindDomains
                                )
                            }
                            QueryItemKind::Account => {
                                // Prefer parameterized query when payload is present; otherwise default.
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(require_payload iroha_data_model::account::Account, iroha_data_model::query::account::prelude::FindAccountsWithAsset)
                                }
                                run_payload_or_default!(
                                    iroha_data_model::account::Account,
                                    iroha_data_model::query::account::prelude::FindAccounts
                                )
                            }
                            QueryItemKind::AccountId => run_payload_or_default!(
                                iroha_data_model::account::AccountId,
                                iroha_data_model::query::account::prelude::FindAccountIds
                            ),
                            QueryItemKind::Asset => {
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(
                                        require_payload iroha_data_model::asset::value::Asset,
                                        iroha_data_model::query::asset::prelude::FindAssetsByAccountId
                                    )
                                }
                                run_payload_or_default!(
                                    iroha_data_model::asset::value::Asset,
                                    iroha_data_model::query::asset::prelude::FindAssets
                                )
                            }
                            QueryItemKind::AssetDefinition => run_payload_or_default!(
                                iroha_data_model::asset::definition::AssetDefinition,
                                iroha_data_model::query::asset::prelude::FindAssetsDefinitions
                            ),
                            QueryItemKind::RepoAgreement => run_payload_or_default!(
                                iroha_data_model::repo::RepoAgreement,
                                iroha_data_model::query::repo::prelude::FindRepoAgreements
                            ),
                            QueryItemKind::Nft => {
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(
                                        require_payload iroha_data_model::nft::Nft,
                                        iroha_data_model::query::nft::prelude::FindNftsByAccountId
                                    )
                                }
                                run_payload_or_default!(
                                    iroha_data_model::nft::Nft,
                                    iroha_data_model::query::nft::prelude::FindNfts
                                )
                            }
                            QueryItemKind::Rwa => run_payload_or_default!(
                                iroha_data_model::rwa::Rwa,
                                iroha_data_model::query::rwa::prelude::FindRwas
                            ),
                            QueryItemKind::Role => run_payload_or_default!(
                                iroha_data_model::role::Role,
                                iroha_data_model::query::role::prelude::FindRoles
                            ),
                            QueryItemKind::RoleId => {
                                // If payload present, it's a parameterized FindRolesByAccountId; otherwise use FindRoleIds.
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(require_payload iroha_data_model::role::RoleId, iroha_data_model::query::role::prelude::FindRolesByAccountId)
                                }
                                run_payload_or_default!(
                                    iroha_data_model::role::RoleId,
                                    iroha_data_model::query::role::prelude::FindRoleIds
                                )
                            }
                            QueryItemKind::PeerId => run_payload_or_default!(
                                iroha_data_model::peer::PeerId,
                                iroha_data_model::query::peer::prelude::FindPeers
                            ),
                            QueryItemKind::TriggerId => run_payload_or_default!(
                                iroha_data_model::trigger::TriggerId,
                                iroha_data_model::query::trigger::prelude::FindActiveTriggerIds
                            ),
                            QueryItemKind::Trigger => run_payload_or_default!(
                                iroha_data_model::trigger::Trigger,
                                iroha_data_model::query::trigger::prelude::FindTriggers
                            ),
                            QueryItemKind::CommittedTransaction => {
                                decode_iter_query_payload_exact::<
                                    iroha_data_model::query::transaction::prelude::FindTransactions,
                                >(&iter_query.query_payload)
                                .ok_or_else(|| {
                                    Error::Conversion(
                                        "malformed payload for unit iterable query".into(),
                                    )
                                })?;
                                let pred = dec::<CompoundPredicate<CommittedTransaction>>(
                                    &iter_query.predicate_bytes,
                                )?;
                                let sel = dec::<SelectorTuple<CommittedTransaction>>(
                                    &iter_query.selector_bytes,
                                )?;
                                let (output, stats) = match &execution {
                                    QueryExecution::Stored { replay_state, .. } => (
                                        handle_find_transactions_stored(
                                            state,
                                            pred,
                                            sel,
                                            params,
                                            limits,
                                            live_query_store,
                                            authority,
                                            stored_cursor_budget,
                                            replay_state.clone(),
                                        )?,
                                        QueryExecutionStats::default(),
                                    ),
                                    QueryExecution::Ephemeral { budget } => {
                                        handle_find_transactions_ephemeral(
                                            state, pred, sel, params, limits, *budget,
                                        )?
                                    }
                                };
                                return Ok((QueryResponse::Iterable(output), stats));
                            }
                            QueryItemKind::SignedBlock => run_payload_or_default!(
                                iroha_data_model::block::SignedBlock,
                                iroha_data_model::query::block::prelude::FindBlocks
                            ),
                            QueryItemKind::BlockHeader => run_payload_or_default!(
                                iroha_data_model::block::BlockHeader,
                                iroha_data_model::query::block::prelude::FindBlockHeaders
                            ),
                            QueryItemKind::ProofRecord => {
                                let pred = dec::<
                                    iroha_data_model::query::dsl::CompoundPredicate<
                                        iroha_data_model::proof::ProofRecord,
                                    >,
                                >(
                                    &iter_query.predicate_bytes
                                )?;
                                let sel = dec::<
                                    iroha_data_model::query::dsl::SelectorTuple<
                                        iroha_data_model::proof::ProofRecord,
                                    >,
                                >(
                                    &iter_query.selector_bytes
                                )?;
                                macro_rules! try_proof_query {
                                    ($find:ty) => {{
                                        if let Some(concrete) = decode_iter_query_payload_exact::<
                                            $find,
                                        >(&iter_query.query_payload)
                                        {
                                            return execute_decoded(
                                                concrete,
                                                pred.clone(),
                                                sel.clone(),
                                                params,
                                                limits,
                                                state,
                                                live_query_store,
                                                authority,
                                                stored_cursor_budget,
                                                &execution,
                                            );
                                        }
                                    }};
                                }
                                if !iter_query.query_payload.is_empty() {
                                    try_proof_query!(
                                        iroha_data_model::query::proof::prelude::FindProofRecordsByBackend
                                    );
                                    try_proof_query!(
                                        iroha_data_model::query::proof::prelude::FindProofRecordsByStatus
                                    );
                                    return Err(Error::Conversion(
                                        "failed to decode proof query payload".into(),
                                    ));
                                }
                                let concrete =
                                    iroha_data_model::query::proof::prelude::FindProofRecords;
                                return execute_decoded(
                                    concrete,
                                    pred,
                                    sel,
                                    params,
                                    limits,
                                    state,
                                    live_query_store,
                                    authority,
                                    stored_cursor_budget,
                                    &execution,
                                );
                            }
                            QueryItemKind::AssetEscrowRecord => run_payload_or_default!(
                                iroha_data_model::escrow::AssetEscrowRecord,
                                iroha_data_model::query::escrow::prelude::FindAssetEscrows
                            ),
                            QueryItemKind::AnonymousAssetEscrowRecord => {
                                run_payload_or_default!(
                                    iroha_data_model::escrow::AnonymousAssetEscrowRecord,
                                    iroha_data_model::query::escrow::prelude::FindAnonymousAssetEscrows
                                )
                            }
                            QueryItemKind::OracleFeedConfig => run_payload_or_default!(
                                iroha_data_model::oracle::FeedConfig,
                                iroha_data_model::query::oracle::prelude::FindOracleFeeds
                            ),
                            QueryItemKind::OracleFeedEventRecord => {
                                run_payload_or_default!(require_payload iroha_data_model::events::data::oracle::FeedEventRecord, iroha_data_model::query::oracle::prelude::FindOracleHistoryByFeedId)
                            }
                            QueryItemKind::OracleProviderStatsRecord => {
                                run_payload_or_default!(require_payload iroha_data_model::oracle::OracleProviderStatsRecord, iroha_data_model::query::oracle::prelude::FindOracleProviderStatsByFeedId)
                            }
                            QueryItemKind::OracleDispute => {
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(
                                        require_payload iroha_data_model::oracle::OracleDispute,
                                        iroha_data_model::query::oracle::prelude::FindOracleDisputesByFeedId
                                    )
                                }
                                run_payload_or_default!(
                                    iroha_data_model::oracle::OracleDispute,
                                    iroha_data_model::query::oracle::prelude::FindOracleDisputes
                                )
                            }
                            QueryItemKind::OracleChangeProposal => run_payload_or_default!(
                                iroha_data_model::oracle::OracleChangeProposal,
                                iroha_data_model::query::oracle::prelude::FindOracleChanges
                            ),
                            QueryItemKind::TwitterBindingRecord => {
                                run_payload_or_default!(require_payload iroha_data_model::oracle::TwitterBindingRecord, iroha_data_model::query::oracle::prelude::FindTwitterBindingsByUaid)
                            }
                            QueryItemKind::DefiOracleAttestation => {
                                run_payload_or_default!(require_payload iroha_data_model::oracle::DefiOracleAttestation, iroha_data_model::query::oracle::prelude::FindDefiOracleAttestationsByKey)
                            }
                            QueryItemKind::Permission => {
                                run_payload_or_default!(require_payload iroha_data_model::permission::Permission, iroha_data_model::query::permission::prelude::FindPermissionsByAccountId)
                            }
                            QueryItemKind::FeeSponsorProgram => {
                                if !iter_query.query_payload.is_empty() {
                                    run_payload_or_default!(require_payload iroha_data_model::nexus::FeeSponsorProgram, iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramsBySponsor)
                                }
                                run_payload_or_default!(
                                    iroha_data_model::nexus::FeeSponsorProgram,
                                    iroha_data_model::query::nexus::prelude::FindFeeSponsorPrograms
                                )
                            }
                            QueryItemKind::FeeSponsorProgramId => run_payload_or_default!(
                                iroha_data_model::nexus::FeeSponsorProgramId,
                                iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramIds
                            ),
                        }
                    }
                    #[cfg(any())]
                    {
                        // unreachable: iroha_core is built with std; fast_dsl iterable path requires std in data_model.
                        return Err(Error::Conversion(
                            "fast_dsl iterable path requires std".into(),
                        ));
                    }
                }
                let qbox = iter_query.query_box().ok_or_else(|| {
                    Error::Conversion(
                        "boxed iterable query is missing after item-kind dispatch".into(),
                    )
                })?;

                // Try dispatch for all supported iterable queries, keyed by their item type.
                // For item types that have multiple concrete query variants (e.g., Account),
                // attempt decodes in priority order.
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::domain::Domain,
                    iroha_data_model::query::domain::prelude::FindDomainsByAccountId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::domain::prelude::FindDomainsByAccountId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::domain::Domain,
                    iroha_data_model::query::domain::prelude::FindDomains,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::domain::prelude::FindDomains>(e)
                    },
                )? {
                    return Ok(resp);
                }
                // Accounts: support both `FindAccounts` and `FindAccountsWithAsset`
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::account::Account,
                    iroha_data_model::query::account::prelude::FindAccounts,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::account::prelude::FindAccounts>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::account::Account,
                    iroha_data_model::query::account::prelude::FindAccountsWithAsset,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::account::prelude::FindAccountsWithAsset,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::asset::value::Asset,
                    iroha_data_model::query::asset::prelude::FindAssetsByAccountId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::asset::prelude::FindAssetsByAccountId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::asset::value::Asset,
                    iroha_data_model::query::asset::prelude::FindAssets,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::asset::prelude::FindAssets>(e),
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::asset::definition::AssetDefinition,
                    iroha_data_model::query::asset::prelude::FindAssetsDefinitions,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::asset::prelude::FindAssetsDefinitions,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::repo::RepoAgreement,
                    iroha_data_model::query::repo::prelude::FindRepoAgreements,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::repo::prelude::FindRepoAgreements>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::nft::Nft,
                    iroha_data_model::query::nft::prelude::FindNftsByAccountId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::nft::prelude::FindNftsByAccountId>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::nft::Nft,
                    iroha_data_model::query::nft::prelude::FindNfts,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::nft::prelude::FindNfts>(e),
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::role::Role,
                    iroha_data_model::query::role::prelude::FindRoles,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::role::prelude::FindRoles>(e),
                )? {
                    return Ok(resp);
                }
                // RoleId: support both `FindRoleIds` and `FindRolesByAccountId`.
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::role::RoleId,
                    iroha_data_model::query::role::prelude::FindRoleIds,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::role::prelude::FindRoleIds>(e),
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::role::RoleId,
                    iroha_data_model::query::role::prelude::FindRolesByAccountId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::role::prelude::FindRolesByAccountId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::proof::ProofRecord,
                    iroha_data_model::query::proof::prelude::FindProofRecordsByBackend,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::proof::prelude::FindProofRecordsByBackend,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::proof::ProofRecord,
                    iroha_data_model::query::proof::prelude::FindProofRecordsByStatus,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::proof::prelude::FindProofRecordsByStatus,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::proof::ProofRecord,
                    iroha_data_model::query::proof::prelude::FindProofRecords,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::proof::prelude::FindProofRecords>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::peer::PeerId,
                    iroha_data_model::query::peer::prelude::FindPeers,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::peer::prelude::FindPeers>(e),
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::trigger::TriggerId,
                    iroha_data_model::query::trigger::prelude::FindActiveTriggerIds,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::trigger::prelude::FindActiveTriggerIds,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::trigger::Trigger,
                    iroha_data_model::query::trigger::prelude::FindTriggers,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::trigger::prelude::FindTriggers>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(erased) = query::iter_query_inner::<CommittedTransaction>(qbox) {
                    if decode_iter_query_payload_exact::<
                        iroha_data_model::query::transaction::prelude::FindTransactions,
                    >(erased.payload())
                    .is_none()
                    {
                        return Err(Error::Conversion(
                            "malformed payload for transaction iterable query".into(),
                        ));
                    }
                    let predicate = erased.predicate_cloned();
                    let selector = erased.selector_cloned();
                    let (output, stats) = match &execution {
                        QueryExecution::Stored { replay_state, .. } => (
                            handle_find_transactions_stored(
                                state,
                                predicate,
                                selector,
                                params,
                                limits,
                                live_query_store,
                                authority,
                                stored_cursor_budget,
                                replay_state.clone(),
                            )?,
                            QueryExecutionStats::default(),
                        ),
                        QueryExecution::Ephemeral { budget } => handle_find_transactions_ephemeral(
                            state, predicate, selector, params, limits, *budget,
                        )?,
                    };
                    return Ok((QueryResponse::Iterable(output), stats));
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::block::SignedBlock,
                    iroha_data_model::query::block::prelude::FindBlocks,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| try_decode_query::<iroha_data_model::query::block::prelude::FindBlocks>(e),
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::block::BlockHeader,
                    iroha_data_model::query::block::prelude::FindBlockHeaders,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::block::prelude::FindBlockHeaders>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::FeedConfig,
                    iroha_data_model::query::oracle::prelude::FindOracleFeeds,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<iroha_data_model::query::oracle::prelude::FindOracleFeeds>(
                            e,
                        )
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::events::data::oracle::FeedEventRecord,
                    iroha_data_model::query::oracle::prelude::FindOracleHistoryByFeedId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindOracleHistoryByFeedId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::OracleProviderStatsRecord,
                    iroha_data_model::query::oracle::prelude::FindOracleProviderStatsByFeedId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindOracleProviderStatsByFeedId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::OracleDispute,
                    iroha_data_model::query::oracle::prelude::FindOracleDisputesByFeedId,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindOracleDisputesByFeedId,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::OracleDispute,
                    iroha_data_model::query::oracle::prelude::FindOracleDisputes,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindOracleDisputes,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::OracleChangeProposal,
                    iroha_data_model::query::oracle::prelude::FindOracleChanges,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindOracleChanges,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::TwitterBindingRecord,
                    iroha_data_model::query::oracle::prelude::FindTwitterBindingsByUaid,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindTwitterBindingsByUaid,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }
                if let Some(resp) = run_dispatch::<
                    iroha_data_model::oracle::DefiOracleAttestation,
                    iroha_data_model::query::oracle::prelude::FindDefiOracleAttestationsByKey,
                    _,
                >(
                    qbox,
                    params,
                    limits,
                    state,
                    live_query_store,
                    authority,
                    stored_cursor_budget,
                    &execution,
                    |e| {
                        try_decode_query::<
                            iroha_data_model::query::oracle::prelude::FindDefiOracleAttestationsByKey,
                        >(e)
                    },
                )? {
                    return Ok(resp);
                }

                Err(Error::Conversion(
                    "unsupported iterable query type".to_string(),
                ))
            }
            QueryRequest::Continue(cursor) => match execution {
                QueryExecution::Stored { .. } => Ok((
                    QueryResponse::Iterable(
                        live_query_store.handle_iter_continue(cursor, authority)?,
                    ),
                    QueryExecutionStats::default(),
                )),
                QueryExecution::Ephemeral { .. } => Err(Error::Conversion(
                    "ephemeral execution does not support continuation".into(),
                )),
            },
        }
    }

    /// Execute a validated query request using an ephemeral iterator for iterable queries.
    ///
    /// Iterable queries return only the first batch and do not allocate a
    /// reusable cursor in the [`LiveQueryStore`]. Suitable for snapshot-bound
    /// contexts where queries must not outlive the captured view.
    ///
    /// # Errors
    /// Returns an error if the query execution fails.
    pub(crate) fn execute_ephemeral(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
    ) -> Result<QueryResponse, Error> {
        self.execute_ephemeral_with_stats(live_query_store, state, authority, None)
            .map(|(response, _)| response)
    }

    pub(crate) fn execute_ephemeral_with_stats(
        self,
        live_query_store: &LiveQueryStoreHandle,
        state: &impl StateReadOnly,
        authority: &AccountId,
        budget: Option<QueryExecutionBudget>,
    ) -> Result<(QueryResponse, QueryExecutionStats), Error> {
        let (response, mut stats) = self.execute_inner_with_stats(
            live_query_store,
            state,
            authority,
            QueryExecution::Ephemeral { budget },
        )?;
        stats.record_response(&response, budget)?;
        Ok((response, stats))
    }
}

#[cfg(test)]
mod tests;
