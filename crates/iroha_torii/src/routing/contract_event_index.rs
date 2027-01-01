//! A private, resumable walk over authenticated execution carriers.
//!
//! A request pays for one bounded walk. Only complete blocks can advance its cursor,
//! and only a complete prefix is visible to a reader. A newer tip can extend the
//! finished prefix without restarting an older walk on a chain that keeps growing.
use std::sync::{Mutex, Weak};

use super::*;
use crate::history_producer::HistoryProducerOwner;
use iroha_data_model::query::error::QueryExecutionFail;

pub(super) static INDEX: LazyLock<EventCache> = LazyLock::new(EventCache::default);

#[derive(Default)]
pub(super) struct EventCache {
    published: RwLock<Option<(Weak<CoreState>, Arc<ContractEventIndex>)>>,
    // Serialize builders only. Do not hold the publication lock over Kura reads.
    building: Mutex<Option<Build>>,
}

struct Build {
    owner: Weak<CoreState>,
    target: ContractEventIndexCacheKey,
    base: Arc<ContractEventIndex>,
    retained_bytes: usize,
    first: usize,
    next: usize,
    // Newest block first, newest emission in each block first.
    reversed: Vec<ContractEventProjection>,
}

fn retryable(error: &Error) -> bool {
    matches!(
        error,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            QueryExecutionFail::CapacityLimit | QueryExecutionFail::GasBudgetExceeded
        ))
    )
}

/// Typed payload atoms are decoded before JSON projection and can exhaust
/// the same page allowance. Preserve the local refusal for a new attempt.
pub(super) fn payload_error(error: ivm::value_record::EntrypointReturnDecodeError) -> Error {
    use iroha_core::execution_attempt::ExecutionAttemptError;
    match contract_return_attempt::classify(error) {
        ExecutionAttemptError::Deferred(reason) => {
            crate::canonical_history::query_attempt_error(ExecutionAttemptError::Deferred(reason))
        }
        ExecutionAttemptError::Rejected(error) => {
            conversion_error(format!("committed contract emission is malformed: {error}"))
        }
    }
}

/// JSON projection runs inside the same cumulative decoder as the page.
/// A page that exhausts it between two events can resume at the last whole
/// block. Structural and per-value failures remain terminal conversion errors.
pub(super) fn projection_error(error: norito::json::Error) -> Error {
    use norito::core::DecodeResourceError;
    let message = error.to_string();
    match error.into_core_error().decode_resource_error() {
        Some(
            DecodeResourceError::TotalAllocationExceeded { .. }
            | DecodeResourceError::TotalElementsExceeded { .. },
        ) => {
            if let Ok(Some(owner)) = HistoryProducerOwner::current_if_admitted() {
                owner.note_owner_limit_refused();
            }
            history_query_error(QueryExecutionFail::CapacityLimit)
        }
        _ => conversion_error(message),
    }
}

const EVENT_ROWS: &str = "retained contract events";

// A process-wide index spans many independently admitted pages. Page limits
// still bound source work and responses. Neither limit is a chain lifetime.
const MAX_INDEX_ROWS: u64 = 65_536;
const INDEX_BYTES: usize = 256 * 1024 * 1024;
const EVENT_BYTES: &str = "retained contract event bytes";

/// Conservative retention charges, independent of allocator layout. Charge
/// both JSON trees, the numeric projection, index keys and postings. Arcs
/// shared with an authenticated binding do not duplicate the record.
struct Retention(usize);

impl Retention {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_add(bytes)
            .filter(|n| *n <= INDEX_BYTES)
            .ok_or(Error::HistoryReadExceedsBudget {
                resource: EVENT_BYTES,
                required: INDEX_BYTES as u64 + 1,
                limit: INDEX_BYTES as u64,
            })?;
        Ok(())
    }

    fn map_keys(&mut self, map: &Map) -> Result<()> {
        // A singleton object still allocates a root node with spare slots.
        if !map.is_empty() {
            self.charge(1024)?;
        }
        for key in map.keys() {
            self.charge(192usize.saturating_add(key.capacity()))?;
        }
        Ok(())
    }

    fn value(&mut self, root: &Value) -> Result<()> {
        // Walk nested values iteratively, including objects inside arrays.
        let mut pending = vec![root];
        while let Some(value) = pending.pop() {
            match value {
                Value::String(text) => self.charge(text.capacity())?,
                Value::Array(values) => {
                    self.charge(values.capacity().saturating_mul(size_of::<Value>()))?;
                    pending.extend(values);
                }
                Value::Object(fields) => {
                    self.map_keys(fields)?;
                    pending.extend(fields.values());
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn event(&mut self, row: &ContractEventProjection) -> Result<()> {
        // Record, binding, shared ownership, item slots and fixed postings.
        self.charge(2048)?;
        let binding = row.bound_scope()?;
        for text in [
            &row.event_id,
            &row.block_hash_hex,
            &row.execution_hash_hex,
            &binding.execution_hash_hex,
        ] {
            self.charge(text.capacity())?;
        }
        for text in [&row.contract_address, &row.event_kind, &row.provenance]
            .into_iter()
            .chain(row.authority.iter())
            .chain(row.participants.iter())
            .chain(row.asset_ids.iter())
        {
            self.charge(160usize.saturating_add(text.capacity().saturating_mul(2)))?;
        }
        self.charge(
            row.participants
                .capacity()
                .saturating_add(row.asset_ids.capacity())
                .saturating_mul(size_of::<String>()),
        )?;
        if let ContractEmissionSource::Route(Some(route)) = &binding.scope.source {
            self.charge(route.len().saturating_mul(64))?;
        }
        if let Some(payment) = &row.fee_payment {
            let bytes =
                norito::to_bytes(payment).map_err(|err| conversion_error(err.to_string()))?;
            self.charge(bytes.len().saturating_mul(4))?;
        }
        self.value(&row.emission)?;
        if let Some(payload) = &row.payload {
            self.value(payload)?;
        }
        self.map_keys(&row.numeric_fields)?;
        for value in row.numeric_fields.values() {
            self.value(value)?;
        }
        Ok(())
    }
}

// Page exhaustion can be resumed. A complete index cannot fit when it has
// already reached the configured retention cap. Report only a lower bound.
fn check_index_rows(retained: usize, additional: usize, limit: u64) -> Result<()> {
    if retained
        .checked_add(additional)
        .and_then(|n| u64::try_from(n).ok())
        .is_some_and(|n| n <= limit)
    {
        return Ok(());
    }
    Err(Error::HistoryReadExceedsBudget {
        resource: EVENT_ROWS,
        required: limit.saturating_add(1),
        limit,
    })
}

fn canonical(state: &CoreState, key: &ContractEventIndexCacheKey) -> bool {
    key.first_readable == state.kura().first_readable_height().get()
        && key.committed_height <= state.committed_height()
        && (key.committed_height == 0 || key.tip_block_hash.is_some())
        && committed_block_hash_string_at_height(state, key.committed_height) == key.tip_block_hash
}

impl Build {
    fn new(
        state: &Arc<CoreState>,
        target: ContractEventIndexCacheKey,
        base: Arc<ContractEventIndex>,
    ) -> Self {
        let first = target
            .first_readable
            .max(base.cache_key.committed_height.saturating_add(1));
        Self {
            owner: Arc::downgrade(state),
            next: target.committed_height,
            first,
            retained_bytes: base.retained_bytes,
            base,
            target,
            reversed: Vec::new(),
        }
    }

    fn valid(&self, state: &Arc<CoreState>) -> bool {
        self.owner.as_ptr() == Arc::as_ptr(state)
            && canonical(state, &self.target)
            && (self.base.cache_key.committed_height == 0 || canonical(state, &self.base.cache_key))
    }

    fn walk(&mut self, state: &CoreState, budget: &mut HistoryReadBudget) -> Result<()> {
        let maximum = MAX_INDEX_ROWS;
        while self.next >= self.first {
            let height = NonZeroUsize::new(self.next).ok_or_else(history_capacity_error)?;
            let block = budget.read(state, height)?;
            // An admission failure or invalid emission must not retain a partial block.
            let mut rows = Vec::new();
            let retained = self.base.items.len().saturating_add(self.reversed.len());
            let additional = block.execution_outputs().iter().fold(0usize, |n, output| {
                n.saturating_add(output.result().contract_events().len())
            });
            check_index_rows(retained, additional, maximum)?;
            let mut retention = Retention(self.retained_bytes);
            project_contract_block(
                &block,
                self.next,
                maximum,
                &mut rows,
                |block, _, _, mut row| {
                    bind_contract_event_scope(&mut row, block)?;
                    retention.event(&row)?;
                    Ok(row)
                },
            )?;
            self.retained_bytes = retention.0;
            self.reversed.extend(rows.into_iter().rev());
            self.next -= 1;
        }
        Ok(())
    }

    fn finish(self) -> ContractEventIndex {
        // The published Arc was removed at the start of the extension. Clone the
        // old rows only if an active reader still needs its earlier snapshot.
        let mut index = Arc::unwrap_or_clone(self.base);
        for row in self.reversed.into_iter().rev() {
            append_contract_event_projection(&mut index, row);
        }
        index.retained_bytes = self.retained_bytes;
        index.cache_key = self.target;
        index
    }
}

impl EventCache {
    pub(super) fn cached(
        &self,
        state: &Arc<CoreState>,
        key: &ContractEventIndexCacheKey,
    ) -> Result<Option<Arc<ContractEventIndex>>> {
        let published = self
            .published
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some((owner, index)) = published.as_ref() else {
            return Ok(None);
        };
        if owner.as_ptr() != Arc::as_ptr(state) || &index.cache_key != key {
            return Ok(None);
        }
        let index = Arc::clone(index);
        drop(published);
        // The hash or adopted floor can change between key capture and lookup.
        if !canonical(state, key) {
            return Ok(None);
        }
        check_index_rows(index.items.len(), 0, MAX_INDEX_ROWS)?;
        Ok(Some(index))
    }

    pub(super) fn snapshot(
        &self,
        state: &Arc<CoreState>,
        key: ContractEventIndexCacheKey,
    ) -> Result<Arc<ContractEventIndex>> {
        if let Some(index) = self.cached(state, &key)? {
            return Ok(index);
        }
        let mut pending = self
            .building
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Another caller may have done the entire walk while we waited.
        let target = contract_event_index_cache_key(state);
        if let Some(index) = self.cached(state, &target)? {
            return Ok(index);
        }
        self.advance(state, target, &mut pending, &mut HistoryReadBudget::new())
    }

    fn advance(
        &self,
        state: &Arc<CoreState>,
        target: ContractEventIndexCacheKey,
        pending: &mut Option<Build>,
        budget: &mut HistoryReadBudget,
    ) -> Result<Arc<ContractEventIndex>> {
        history_cache_anchor(target.committed_height, target.tip_block_hash.as_deref())?;
        let mut build = pending
            .take()
            .filter(|build| build.valid(state))
            .unwrap_or_else(|| {
                let previous = self
                    .published
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                let base = previous
                    .filter(|(owner, index)| {
                        owner.as_ptr() == Arc::as_ptr(state) && canonical(state, &index.cache_key)
                    })
                    .map(|(_, index)| index)
                    .unwrap_or_default();
                Build::new(state, target.clone(), base)
            });
        let result = build.walk(state, budget);
        if !build.valid(state) {
            return Err(conversion_error(
                "canonical event history changed during projection".into(),
            ));
        }
        if let Err(error) = result {
            // Keep the last complete block private on a retention refusal too.
            // No worker retries that refusal while the same prefix is retained.
            if retryable(&error)
                || matches!(&error, Error::HistoryReadExceedsBudget { resource, .. } if matches!(*resource, EVENT_ROWS | EVENT_BYTES))
            {
                *pending = Some(build);
            }
            return Err(error);
        }
        let index = Arc::new(build.finish());
        check_index_rows(index.items.len(), 0, MAX_INDEX_ROWS)?;
        if !canonical(state, &index.cache_key) {
            return Err(conversion_error(
                "canonical event history changed before publication".into(),
            ));
        }
        *self
            .published
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((Arc::downgrade(state), Arc::clone(&index)));
        if index.cache_key != target {
            // The captured prefix finished while the tip advanced. It is a valid
            // base, but it cannot answer a request for the newer snapshot.
            return Err(history_query_error(QueryExecutionFail::CapacityLimit));
        }
        Ok(index)
    }
}

/// Continue a refused cold walk outside the HTTP request. Each page has its own
/// fail-fast admission. Never renew the original request's cumulative allowance.
/// One worker serves the whole process, and a page without progress stops it.
pub(crate) fn resume_event_index(app: &crate::SharedAppState, error: &Error) {
    static WORKER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if !retryable(error) {
        return;
    }
    let Ok(permit) = WORKER.try_acquire() else {
        return;
    };
    let app = Arc::downgrade(app);
    tokio::spawn(async move {
        let _worker = permit;
        let mut busy = 0u32;
        loop {
            // Let the requesting handler release its reservation first.
            tokio::time::sleep(std::time::Duration::from_millis(25 << busy)).await;
            let Some(app) = app.upgrade() else { break };
            let worker = crate::panic_recovery::spawn_blocking_recoverable(move || {
                INDEX.background_page(&app)
            });
            match crate::panic_recovery::join_recoverable(worker).await {
                Ok(Page::Progress) => busy = 0,
                Ok(Page::Busy) if busy < 5 => busy += 1,
                _ => break,
            }
        }
    });
}

#[derive(Debug, PartialEq, Eq)]
enum Page {
    Progress,
    Busy,
    Stop,
}

impl EventCache {
    fn background_page(&self, app: &crate::SharedAppState) -> Page {
        let state = &app.state;
        if state.emergency_fast_startup_enabled() {
            return Page::Stop;
        }
        let Ok(mut pending) = self.building.try_lock() else {
            return Page::Busy;
        };
        let Some(build) = pending.as_ref() else {
            return Page::Stop;
        };
        if !build.valid(state) {
            return Page::Stop;
        }
        let before = build.next;
        let target = build.target.clone();
        let Ok(owner) = HistoryProducerOwner::background_read(app) else {
            return Page::Busy;
        };
        let result = owner
            .scope(|| self.advance(state, target, &mut pending, &mut HistoryReadBudget::new()));
        if result.as_ref().is_err_and(retryable)
            && pending.as_ref().is_some_and(|build| build.next < before)
        {
            Page::Progress
        } else {
            Page::Stop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::sumeragi::certified_chain::AdoptedTairaStore;

    #[test]
    fn contract_event_index_retention_refusal_is_permanent_and_does_not_reveal_counts() {
        check_index_rows(1, 1, 2).unwrap();
        let error = check_index_rows(2, 100, 2).unwrap_err();
        assert!(!retryable(&error));
        assert!(matches!(
            error,
            Error::HistoryReadExceedsBudget {
                resource: EVENT_ROWS,
                required: 3,
                limit: 2
            }
        ));
        assert!(check_index_rows(usize::MAX, 1, 2).is_err());
    }

    #[tokio::test]
    async fn contract_event_index_survives_more_than_one_fetch_page() {
        let (store, _) = AdoptedTairaStore::with_history();
        let state = store.state();
        let key = contract_event_index_cache_key(state);
        let cache = EventCache::default();
        let first = HistoryProducerOwner::for_test()
            .scope(|| cache.snapshot(state, key.clone()))
            .unwrap();
        assert_eq!(first.items.len(), 1);
        assert!(first.retained_bytes > size_of::<ContractEventRecord>());
        let mut next = Build::new(state, key.clone(), Arc::default());
        let mut retention = Retention(next.retained_bytes);
        // Seed a full page of authenticated projections. The carrier walk
        // must still admit the real emission at height five as row 501.
        for _ in 0..500 {
            let row = first.items[0].clone();
            retention.event(&row).unwrap();
            next.reversed.push(row);
        }
        next.retained_bytes = retention.0;
        let mut pending = Some(next);
        let mut budget = HistoryReadBudget::new();
        let before = budget.work_left;
        let full = HistoryProducerOwner::for_test()
            .scope(|| cache.advance(state, key.clone(), &mut pending, &mut budget))
            .unwrap();
        assert!(budget.work_left < before);
        assert_eq!(full.items.len(), 501);
        assert_eq!(full.retained_bytes, retention.0 + first.retained_bytes);
        assert_eq!(full.by_event_kind[&first.items[0].event_kind].len(), 501);
        assert!(Arc::ptr_eq(
            &cache.cached(state, &key).unwrap().unwrap(),
            &full
        ));
        assert_eq!(first.items.len(), 1);
    }

    #[test]
    fn contract_event_index_charges_nested_payloads_and_rejects_overflow() {
        let mut cost = Retention(0);
        let mut object = Map::new();
        object.insert("data".to_owned(), Value::String("x".repeat(4096)));
        cost.value(&Value::Array(vec![Value::Object(object)]))
            .unwrap();
        assert!(cost.0 >= 4096 + 1024);
        cost.charge(INDEX_BYTES - cost.0).unwrap();
        let error = cost.charge(usize::MAX).unwrap_err();
        assert!(!retryable(&error));
        assert!(matches!(
            error,
            Error::HistoryReadExceedsBudget {
                resource: EVENT_BYTES,
                ..
            }
        ));
        assert_eq!(cost.0, INDEX_BYTES);
        assert!(check_index_rows(MAX_INDEX_ROWS as usize, 1, MAX_INDEX_ROWS).is_err());
    }

    #[test]
    fn contract_event_index_retries_deferred_payloads_but_rejects_malformed_records() {
        use ivm::value_record::EntrypointReturnDecodeError;
        use ivm_abi::error::VmDeferral;

        let refusal = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
            || {
                norito::core::classify_decode_attempt(|| {
                    norito::core::reserve_decode_allocation(11)
                })
            },
        )
        .unwrap_err()
        .into_local_refusal()
        .unwrap();
        let reason = ivm::VMError::Deferred(VmDeferral::DecodeDeferred(refusal));
        let deferred = EntrypointReturnDecodeError::ExecutionDeferred {
            word_index: 0,
            reason: ivm::VMError::metered(17, reason),
        };
        let owner = HistoryProducerOwner::for_test();
        let error = owner.scope(|| payload_error(deferred));
        assert!(retryable(&error));
        assert!(matches!(
            payload_error(EntrypointReturnDecodeError::SchemaBinding),
            Error::Query(iroha_data_model::ValidationFail::QueryFailed(
                QueryExecutionFail::Conversion(_)
            ))
        ));
    }

    #[test]
    fn contract_event_index_retries_cumulative_projection_limits_only() {
        let owner = HistoryProducerOwner::for_test();
        for cause in [
            norito::core::Error::TotalAllocationExceeded {
                attempted: 5,
                limit: 4,
            },
            norito::core::Error::TotalElementsExceeded {
                attempted: 5,
                limit: 4,
            },
        ] {
            let error =
                owner.scope(|| projection_error(norito::json::Error::from_decode_resource(cause)));
            assert!(retryable(&error));
        }
        let malformed = norito::json::parse_value("{").unwrap_err();
        assert!(!retryable(&projection_error(malformed)));
    }

    fn work_for(state: &CoreState, height: usize) -> u64 {
        let mut budget = HistoryReadBudget::new();
        let start = budget.work_left;
        HistoryProducerOwner::for_test().scope(|| {
            budget
                .read(state, NonZeroUsize::new(height).unwrap())
                .unwrap();
        });
        start - budget.work_left
    }

    #[tokio::test]
    async fn contract_event_index_resumes_without_exposing_partial_rows() {
        // The adopted chain starts at 4. Only 5 carries a contract emission.
        let (store, history) = AdoptedTairaStore::with_history();
        let state = store.state();
        let cache = EventCache::default();
        let key = contract_event_index_cache_key(state);
        let costs = [6, 5, 4].map(|h| work_for(state, h));
        store.kura().reset_canonical_query_reads_for_test();
        let page = |work| {
            let mut budget = HistoryReadBudget::new();
            budget.work_left = work;
            HistoryProducerOwner::for_test().scope(|| {
                cache.advance(
                    state,
                    key.clone(),
                    &mut cache.building.lock().unwrap(),
                    &mut budget,
                )
            })
        };
        for (work, next, rows) in [(costs[0], 5, 0), (costs[1], 4, 1)] {
            assert!(page(work).is_err());
            assert!(cache.cached(state, &key).unwrap().is_none());
            let guard = cache.building.lock().unwrap();
            let progress = guard.as_ref().unwrap();
            assert_eq!((progress.next, progress.reversed.len()), (next, rows));
        }
        let complete = page(costs[2]).unwrap();
        assert!(cache.building.lock().unwrap().is_none());
        assert_eq!(complete.items.len(), 1);
        assert_eq!(complete.items[0].block_height, 5);
        assert_eq!(complete.by_authority[&history.sender.to_string()], [0]);
        let cold = store.kura().canonical_query_reads_for_test();
        store.kura().reset_canonical_query_reads_for_test();
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let warm = cache.snapshot(state, key.clone()).unwrap();
            assert!(Arc::ptr_eq(&complete, &warm));
        }
        assert_eq!(store.kura().canonical_query_reads_for_test(), (0, 0));
        eprintln!(
            "event index three pages: {cold:?} source reads/bytes; 100 warm hits: {:?}, zero carrier reads",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn contract_event_index_rejects_changed_tip_floor_and_foreign_state() {
        let (store, _) = AdoptedTairaStore::with_history();
        let state = store.state();
        let key = contract_event_index_cache_key(state);
        let cache = EventCache::default();
        let index = HistoryProducerOwner::for_test()
            .scope(|| cache.snapshot(state, key.clone()))
            .unwrap();
        let mut changed = key.clone();
        changed.first_readable += 1;
        assert!(!canonical(state, &changed));
        assert!(cache.cached(state, &changed).unwrap().is_none());
        changed = key.clone();
        changed.tip_block_hash = Some("different".into());
        assert!(!canonical(state, &changed));
        assert!(cache.cached(state, &changed).unwrap().is_none());
        let (other, _) = AdoptedTairaStore::with_history();
        assert!(cache.cached(other.state(), &key).unwrap().is_none());
        let build = Build::new(state, key.clone(), Arc::clone(&index));
        assert!(!build.valid(other.state()));
        assert!(build.valid(state));
        assert_eq!(build.first, key.committed_height + 1);
        assert!(!retryable(&conversion_error("bad payload".into())));
    }

    #[tokio::test]
    async fn contract_event_index_extends_a_pending_prefix_after_tip_advances() {
        let (store, _) = AdoptedTairaStore::with_history();
        let state = store.state();
        let cache = EventCache::default();
        let tip = contract_event_index_cache_key(state);
        let prefix = ContractEventIndexCacheKey {
            first_readable: tip.first_readable,
            committed_height: 5,
            tip_block_hash: committed_block_hash_string_at_height(state, 5),
        };
        // The first request captured height five. The next caller already sees six.
        *cache.building.lock().unwrap() = Some(Build::new(state, prefix.clone(), Arc::default()));
        let result = HistoryProducerOwner::for_test().scope(|| cache.snapshot(state, tip.clone()));
        assert!(result.as_ref().is_err_and(retryable));
        assert!(cache.cached(state, &tip).unwrap().is_none());
        let old = cache.cached(state, &prefix).unwrap().unwrap();
        assert_eq!(old.items.len(), 1);
        store.kura().reset_canonical_query_reads_for_test();
        let complete = HistoryProducerOwner::for_test()
            .scope(|| cache.snapshot(state, tip.clone()))
            .unwrap();
        assert_eq!(store.kura().canonical_query_reads_for_test().0, 1);
        assert_eq!(complete.cache_key, tip);
        assert_eq!(old.cache_key, prefix);
        assert_eq!(complete.items.len(), 1);
        assert_eq!(complete.items[0].event_id, old.items[0].event_id);
        assert_eq!(complete.by_authority, old.by_authority);
    }

    #[tokio::test]
    async fn contract_event_index_background_admission_completes_a_refused_walk() {
        let (store, _) = AdoptedTairaStore::with_history();
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let unique = Arc::get_mut(&mut app).expect("unique fixture");
        unique.state = Arc::clone(store.state());
        unique.kura = Arc::clone(store.kura());
        let state = &app.state;
        let key = contract_event_index_cache_key(state);
        let cache = EventCache::default();
        // A physically exhausted owner cannot start the walk. The worker may
        // never inherit it, or mint fresh credit while it is installed.
        let owner = HistoryProducerOwner::for_test();
        let burn = owner.allocation_limit_for_test() - 1;
        owner
            .scope(|| norito::core::reserve_decode_allocation(burn))
            .unwrap();
        owner.physical_scope(|| {
            assert!(cache.snapshot(state, key.clone()).is_err());
            assert_eq!(cache.background_page(&app), Page::Busy);
        });
        assert!(cache.cached(state, &key).unwrap().is_none());
        assert_eq!(cache.background_page(&app), Page::Stop);
        let index = cache
            .cached(state, &key)
            .unwrap()
            .expect("worker completed");
        assert_eq!(index.items.len(), 1);
        assert_eq!(cache.background_page(&app), Page::Stop);
    }
}
