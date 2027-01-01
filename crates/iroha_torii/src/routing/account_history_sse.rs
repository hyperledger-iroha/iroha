//! `GET /v1/accounts/{account_id}/history/sse`: live account-history movements.
//!
//! Every height published after the stream is admitted is projected by the same
//! row producer that serves `/v1/accounts/{account_id}/history`, under the
//! caller's current dataspace visibility, so a streamed row is exactly the row
//! a later history page returns for that position. Rows are emitted oldest
//! first as `event: movement` frames. The stream is live-only: a client opens
//! it and, once it is open, reads the first history page and deduplicates by
//! row `id`; together the two leave no gap. On a global root every route reads
//! the same World under the caller's visibility, so the admitting node answers
//! the stream itself.
use super::{
    collection_sources::{CollectionTarget, account_history_rows_between, collection_limits},
    *,
};
use iroha_torii_shared::list_query::{FilterExpr, ListQuery};

/// `stream_error` payload codes this stream may end with, besides the shared
/// authorization and lag codes.
const STREAM_HISTORY_UNAVAILABLE: &str = "stream_history_unavailable";

/// A validated account-history stream subscription.
#[derive(Debug, Clone)]
pub struct AccountHistorySseRequest {
    account: AccountId,
    filter: Option<FilterExpr>,
    allowed_definition: Option<AssetDefinitionId>,
}

impl AccountHistorySseRequest {
    /// Validate one subscription: the path account, and a query string that may
    /// carry only `filter` (the account-history collection grammar). Account
    /// literals inside the filter are canonicalised exactly as for history
    /// pages, and the filter is admitted by the same collection plan.
    ///
    /// # Errors
    /// Rejects an unknown account literal, any page, order, projection,
    /// aggregate or total control, and a filter the history collection rejects.
    pub fn new(
        state: &CoreState,
        account_literal: &str,
        mut query: ListQuery,
        allowed_definition: Option<AssetDefinitionId>,
        telemetry: &MaybeTelemetry,
    ) -> Result<Self> {
        let (account, canonical) = parse_account_path_segment_with_state(
            state,
            account_literal,
            telemetry,
            ENDPOINT_ACCOUNTS_HISTORY_SSE,
        )?;
        reject_non_filter_controls(&query)?;
        let target = CollectionTarget::AccountHistory(canonical);
        super::collection_sources::canonicalize_collection_query(
            state, &target, &mut query, telemetry,
        )?;
        crate::collections::prepare(target.spec(), target.scope(), &query, &collection_limits())?;
        Ok(Self {
            account,
            filter: query.filter,
            allowed_definition,
        })
    }
}

/// Streams accept only the row filter: positions come from applied blocks and
/// every row is delivered once, so page, order and projection controls have no
/// meaning here.
fn reject_non_filter_controls(query: &ListQuery) -> Result<()> {
    let rejected = if query.limit.is_some() {
        Some("limit")
    } else if query.cursor.is_some() {
        Some("cursor")
    } else if !query.sort.is_empty() {
        Some("sort")
    } else if query.select.is_some() {
        Some("select")
    } else if query.aggregate.is_some() {
        Some("aggregate")
    } else if query.include_total {
        Some("include_total")
    } else {
        None
    };
    match rejected {
        Some(parameter) => Err(crate::collections::CollectionError::new(
            "invalid_query",
            parameter,
            format!("account-history streams accept only `filter`; remove `{parameter}`"),
        )
        .into()),
        None => Ok(()),
    }
}

struct AccountHistorySseState<F> {
    source: Arc<CoreState>,
    authorization: crate::stream_read_authorization::ToriiStreamReadAuthorization,
    request: Arc<AccountHistorySseRequest>,
    acquire: Arc<F>,
    pending: VecDeque<norito::json::Map>,
    next_height: Option<u64>,
    maximum_backlog: u64,
    authorization_interval: tokio::time::Interval,
    terminal: bool,
}

/// GET /`v1/accounts/{account_id}/history/sse` – live account-history movements.
///
/// The stream follows the canonical successors of the committed State visible at
/// admission, waking on State publication like the Explorer streams. Every
/// published height is projected once with the history row producer, under the
/// reader's current visibility and a fresh query-memory owner, and matching rows
/// are sent oldest first as `event: movement` frames. Authorization is rechecked
/// before every frame, from a decision refreshed whenever a block commits and
/// at least once per authorization interval. A stream waits while the node has no
/// query memory for its read; a backlog beyond the history
/// serving limit, a revoked authorization or an unreadable height ends the
/// stream with a terminal `stream_error`.
pub fn handle_v1_account_history_sse(
    source: Arc<CoreState>,
    visibility: ToriiDataspaceReadContext,
    request: AccountHistorySseRequest,
    app: crate::SharedAppState,
) -> Sse<impl futures::Stream<Item = Result<SseEvent, Infallible>>> {
    account_history_stream(
        source,
        visibility,
        request,
        app_query_limits().max_fetch_size,
        move || {
            let app = Arc::clone(&app);
            Box::pin(async move {
                crate::history_producer::HistoryProducerOwner::stream_read(&app).await
            })
        },
    )
}

fn account_history_stream<F>(
    source: Arc<CoreState>,
    visibility: ToriiDataspaceReadContext,
    request: AccountHistorySseRequest,
    maximum_backlog: u64,
    acquire: F,
) -> Sse<impl futures::Stream<Item = Result<SseEvent, Infallible>>>
where
    F: Fn() -> futures::future::BoxFuture<
            'static,
            Result<crate::history_producer::HistoryProducerOwner>,
        > + Send
        + Sync
        + 'static,
{
    // Rows at or below the height published at admission belong to history
    // pages; the stream owns every later height.
    let next_height = u64::try_from(source.committed_height())
        .ok()
        .and_then(|admitted| admitted.checked_add(1));
    let mut authorization_interval = tokio::time::interval(STREAM_AUTHORIZATION_CHECK_INTERVAL);
    authorization_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let stream = stream::unfold(
        AccountHistorySseState {
            source,
            authorization: crate::stream_read_authorization::ToriiStreamReadAuthorization::new(
                visibility,
            ),
            request: Arc::new(request),
            acquire: Arc::new(acquire),
            pending: VecDeque::new(),
            next_height,
            maximum_backlog: maximum_backlog.max(1),
            authorization_interval,
            terminal: false,
        },
        |mut state| async move {
            use crate::stream_read_authorization::StreamAuthorization as _;
            if state.terminal {
                return None;
            }
            loop {
                if !state.authorization.authorization_is_current() {
                    state.pending.clear();
                    state.terminal = true;
                    return Some((Ok(stream_authorization_revoked_event()), state));
                }
                if let Some(row) = state.pending.pop_front() {
                    let event = match norito::json::to_json(&norito::json::Value::Object(row)) {
                        Ok(json) => SseEvent::default().event("movement").data(json),
                        Err(error) => {
                            iroha_logger::error!(%error, "failed to encode account-history SSE row");
                            state.pending.clear();
                            state.terminal = true;
                            stream_error_event(
                                "stream_encode_error",
                                "The server could not encode an account-history movement.",
                                None,
                            )
                        }
                    };
                    return Some((Ok(event), state));
                }
                let Some(first) = state.next_height else {
                    state.terminal = true;
                    return Some((Ok(history_unavailable_event()), state));
                };
                let source = Arc::clone(&state.source);
                let committed = source.wait_for_committed_height(first);
                tokio::pin!(committed);
                tokio::select! {
                    () = &mut committed => {
                        let last = u64::try_from(source.committed_height()).unwrap_or(u64::MAX);
                        if last.saturating_sub(first) >= state.maximum_backlog {
                            state.terminal = true;
                            return Some((
                                Ok(stream_error_event(
                                    "stream_lagged",
                                    "The account-history stream exceeded its bounded canonical backlog and cannot replay it.",
                                    None,
                                )),
                                state,
                            ));
                        }
                        let current = state.authorization.visibility().clone();
                        let request = Arc::clone(&state.request);
                        let worker_source = Arc::clone(&source);
                        let read = read_in_turn(Arc::clone(&state.acquire), move || {
                            project_heights(&worker_source, &current, &request, first, last)
                        });
                        let read = detached_stream_read(
                            &mut state.authorization,
                            &mut state.authorization_interval,
                            read,
                        );
                        match read.await {
                            Some(Ok(rows)) => {
                                state.pending.extend(rows);
                                state.next_height = last.checked_add(1);
                            }
                            Some(Err(error)) => {
                                iroha_logger::warn!(%error, first, last, "account-history stream read failed");
                                state.terminal = true;
                                return Some((Ok(history_unavailable_event()), state));
                            }
                            None => {
                                state.terminal = true;
                                return Some((Ok(stream_authorization_revoked_event()), state));
                            }
                        }
                    }
                    _ = state.authorization_interval.tick() => {
                        if !state.authorization.revalidate() {
                            state.pending.clear();
                            state.terminal = true;
                            return Some((Ok(stream_authorization_revoked_event()), state));
                        }
                    }
                }
            }
        },
    );
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("heartbeat"),
    )
}

/// Account-history streams that wait for query memory or read at the same time.
///
/// Every stream wakes for the same block. The ones without a turn wait in the order in which
/// they ask, and hold neither query memory nor a place in the admission queue of the requests.
const STREAM_READ_CONCURRENCY: usize = 4;
static STREAM_READ_TURNS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(STREAM_READ_CONCURRENCY);

/// Take a turn, wait for query memory and run `read` on a blocking thread.
///
/// A busy node delays the read: a stream that is refused memory leaves its turn to the others and
/// asks again. The turn lives as long as the physical read.
async fn read_in_turn<F, T>(
    acquire: Arc<F>,
    read: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T>
where
    F: Fn() -> futures::future::BoxFuture<
            'static,
            Result<crate::history_producer::HistoryProducerOwner>,
        > + Send
        + Sync,
    T: Send + 'static,
{
    let (owner, turn) = loop {
        let turn = STREAM_READ_TURNS
            .acquire()
            .await
            .map_err(|_| crate::native_projection_response::capacity())?;
        if let Ok(owner) = acquire().await {
            break (owner, turn);
        }
        // The pause keeps the turn, which bounds how often all refused streams ask together.
        tokio::time::sleep(STREAM_READ_RETRY).await;
    };
    let worker = crate::panic_recovery::spawn_blocking_recoverable(move || {
        let _turn = turn;
        owner.scope(read)
    });
    crate::panic_recovery::join_recoverable(worker)
        .await
        .map_err(|error| conversion_error(error.to_string()))?
}

fn history_unavailable_event() -> SseEvent {
    stream_error_event(
        STREAM_HISTORY_UNAVAILABLE,
        "Canonical account history is unavailable or exceeds its serving limits.",
        None,
    )
}

/// Rows of the subscribed account committed at `first..=last`, oldest first,
/// under the reader's visibility at projection time.
fn project_heights(
    state: &Arc<CoreState>,
    visibility: &DataspaceReadVisibility,
    request: &AccountHistorySseRequest,
    first: u64,
    last: u64,
) -> Result<Vec<norito::json::Map>> {
    if !visibility.allows_account(&state.world_view(), &request.account) {
        return Ok(Vec::new());
    }
    account_history_rows_between(
        state,
        &request.account,
        request.filter.as_ref(),
        request.allowed_definition.as_ref(),
        visibility,
        first..=last,
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use http_body_util::BodyExt as _;
    use iroha_core::{
        smartcontracts::Execute as _,
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        tx::AcceptedTransaction,
    };
    use iroha_crypto::Algorithm;
    use iroha_data_model::prelude as dm;
    use iroha_torii_shared::list_query::field;

    struct Fixture {
        chain: CertifiedTestChain,
        state: Arc<CoreState>,
        keys: iroha_crypto::KeyPair,
        alice: dm::AccountId,
    }

    fn fixture(seed: u8) -> Fixture {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::default(), 1))
            .expect("fixture genesis");
        let state = Arc::clone(chain.state());
        let keys = checked_routing_fixture_keypair(seed, Algorithm::Ed25519, "history stream key");
        let alice = dm::AccountId::new(keys.public_key().clone());
        {
            let latest = state.view().latest_block_hash();
            let mut block = state.block(iroha_data_model::block::BlockHeader::new(
                core::num::NonZeroU64::new(chain.height() + 1).unwrap(),
                latest,
                None,
                1_000,
                0,
            ));
            let mut tx = block.transaction();
            dm::Register::account(dm::Account::new(alice.account().clone()))
                .execute(alice.account(), &mut tx)
                .ok();
            tx.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("seed fixture account");
        }
        Fixture {
            chain,
            state,
            keys,
            alice,
        }
    }

    impl Fixture {
        /// Commit one block with two account movements and return its height.
        fn commit_movements(&mut self, millis: u64) -> u64 {
            let mut builder = dm::TransactionBuilder::new(
                *self.state.network_id_ref(),
                self.alice.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            );
            builder.set_creation_time(core::time::Duration::from_millis(millis));
            let signed = builder
                .with_instructions::<dm::InstructionBox>([
                    dm::SetKeyValue::account(
                        self.alice.clone(),
                        format!("first{millis}").parse().unwrap(),
                        "one",
                    )
                    .into(),
                    dm::SetKeyValue::account(
                        self.alice.clone(),
                        format!("second{millis}").parse().unwrap(),
                        "two",
                    )
                    .into(),
                ])
                .sign(self.keys.private_key());
            crate::test_utils::commit_native_accepted_inputs(
                &mut self.chain,
                &[AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(
                    signed,
                ))],
            );
            self.chain.height()
        }

        fn request(&self, query: ListQuery) -> Result<AccountHistorySseRequest> {
            AccountHistorySseRequest::new(
                self.state.as_ref(),
                &self.alice.to_string(),
                query,
                None,
                &MaybeTelemetry::for_tests(),
            )
        }

        fn stream(
            &self,
            query: ListQuery,
            visibility: ToriiDataspaceReadContext,
            maximum_backlog: u64,
        ) -> axum::body::Body {
            account_history_stream(
                Arc::clone(&self.state),
                visibility,
                self.request(query).expect("valid subscription"),
                maximum_backlog,
                || {
                    Box::pin(async {
                        Ok(crate::history_producer::HistoryProducerOwner::for_test())
                    })
                },
            )
            .into_response()
            .into_body()
        }
    }

    /// Read SSE frames until `count` named events arrive; heartbeats are skipped.
    pub(in crate::routing) async fn read_events(
        body: &mut axum::body::Body,
        count: usize,
    ) -> Vec<(String, String)> {
        let mut buffered = String::new();
        let mut out = Vec::new();
        while out.len() < count {
            let frame = tokio::time::timeout(crate::test_utils::HANG_LIMIT, body.frame())
                .await
                .expect("stream frame before timeout")
                .expect("stream still open")
                .expect("frame");
            let Ok(data) = frame.into_data() else {
                continue;
            };
            buffered.push_str(std::str::from_utf8(&data).expect("utf-8 SSE"));
            while let Some(end) = buffered.find("\n\n") {
                let block: String = buffered.drain(..end + 2).collect();
                let mut name = None;
                let mut payload = None;
                for line in block.lines() {
                    if let Some(value) = line.strip_prefix("event: ") {
                        name = Some(value.to_owned());
                    } else if let Some(value) = line.strip_prefix("data: ") {
                        payload = Some(value.to_owned());
                    }
                }
                if let (Some(name), Some(payload)) = (name, payload) {
                    out.push((name, payload));
                }
            }
        }
        out
    }

    /// Collect event names for `window`; used to prove that nothing is emitted.
    async fn read_for(body: &mut axum::body::Body, window: Duration) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + window;
        let mut names = Vec::new();
        while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, body.frame()).await {
            let Ok(data) = frame.into_data() else {
                continue;
            };
            for line in std::str::from_utf8(&data).expect("utf-8 SSE").lines() {
                if let Some(name) = line.strip_prefix("event: ") {
                    names.push(name.to_owned());
                }
            }
        }
        names
    }

    /// Poll `bodies` until `done`, however long this machine takes. None may emit an event
    /// meanwhile, and a stream that ends says why in one.
    async fn quiet_until(
        bodies: &mut [&mut axum::body::Body],
        done: impl Fn() -> bool + Send + Sync,
    ) {
        let poll = async {
            while !done() {
                let polls = bodies
                    .iter_mut()
                    .map(|body| read_for(body, Duration::from_millis(20)));
                for names in futures::future::join_all(polls).await {
                    assert!(names.is_empty(), "{names:?}");
                }
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(crate::test_utils::HANG_LIMIT, poll)
            .await
            .expect("the streams make progress");
    }

    fn rows(events: &[(String, String)]) -> Vec<norito::json::Value> {
        assert!(
            events.iter().all(|(name, _)| name == "movement"),
            "{events:?}"
        );
        events
            .iter()
            .map(|(_, data)| norito::json::from_str(data).expect("JSON row"))
            .collect()
    }

    fn coordinate(row: &norito::json::Value) -> (u64, u64, u64) {
        (
            row["block_height"].as_u64().unwrap(),
            row["block_index"].as_u64().unwrap(),
            row["movement_index"].as_u64().unwrap(),
        )
    }

    #[tokio::test]
    async fn heights_published_after_admission_stream_history_rows_oldest_first() {
        let mut fixture = fixture(0xD1);
        let before = fixture.commit_movements(1_500);
        let mut body = fixture.stream(
            ListQuery::new(),
            ToriiDataspaceReadContext::all_for_tests(),
            64,
        );
        let first = fixture.commit_movements(2_000);
        let second = fixture.commit_movements(3_000);
        let streamed = rows(&read_events(&mut body, 4).await);
        let coordinates: Vec<_> = streamed.iter().map(coordinate).collect();
        assert!(
            coordinates.windows(2).all(|pair| pair[0] < pair[1]),
            "{coordinates:?}"
        );
        assert_eq!(
            coordinates.iter().map(|c| c.0).collect::<Vec<_>>(),
            vec![first, first, second, second],
            "rows of height {before}, published before admission, belong to history pages"
        );
        // Every streamed row is exactly the row a history page returns.
        let page = super::super::collection_sources::execute_collection_local(
            None,
            &fixture.state,
            &CollectionTarget::AccountHistory(fixture.alice.to_string()),
            ListQuery::new().filter(field("block_height").gte(first)),
            &MaybeTelemetry::for_tests(),
            &DataspaceReadVisibility::all_for_tests(),
        )
        .await
        .expect("history page");
        let mut expected: Vec<norito::json::Value> = page
            .items
            .into_iter()
            .map(norito::json::Value::Object)
            .collect();
        expected.reverse();
        assert_eq!(streamed, expected);
    }

    #[tokio::test]
    async fn filters_narrow_the_stream_like_history_pages() {
        let mut fixture = fixture(0xD2);
        let mut body = fixture.stream(
            ListQuery::new().filter(field("movement_index").eq(1_u64)),
            ToriiDataspaceReadContext::all_for_tests(),
            64,
        );
        let first = fixture.commit_movements(2_000);
        let second = fixture.commit_movements(3_000);
        let streamed = rows(&read_events(&mut body, 2).await);
        assert_eq!(
            streamed.iter().map(coordinate).collect::<Vec<_>>(),
            vec![(first, 0, 1), (second, 0, 1)]
        );
    }

    #[tokio::test]
    async fn rows_the_reader_cannot_see_are_never_streamed() {
        let mut fixture = fixture(0xD5);
        // The same scope that hides these rows from history pages.
        let hidden = ToriiDataspaceReadContext {
            app: crate::mk_app_state_for_tests(),
            caller: None,
            admitted_visibility: DataspaceReadVisibility::default(),
            fixed_visibility: Some(DataspaceReadVisibility::default()),
        };
        let mut body = fixture.stream(ListQuery::new(), hidden, 64);
        let height = fixture.commit_movements(2_000);
        let page = super::super::collection_sources::execute_collection_local(
            None,
            &fixture.state,
            &CollectionTarget::AccountHistory(fixture.alice.to_string()),
            ListQuery::new().filter(field("block_height").eq(height)),
            &MaybeTelemetry::for_tests(),
            &DataspaceReadVisibility::default(),
        )
        .await
        .expect("hidden history page");
        assert!(page.items.is_empty(), "history hides these rows too");
        let names = read_for(&mut body, Duration::from_millis(400)).await;
        assert!(!names.iter().any(|name| name == "movement"), "{names:?}");
    }

    #[tokio::test]
    async fn a_backlog_beyond_the_bound_ends_with_a_terminal_error() {
        let mut fixture = fixture(0xD3);
        let mut body = fixture.stream(
            ListQuery::new(),
            ToriiDataspaceReadContext::all_for_tests(),
            1,
        );
        fixture.commit_movements(2_000);
        fixture.commit_movements(3_000);
        let streamed = read_events(&mut body, 1).await;
        assert_eq!(streamed[0].0, "stream_error");
        assert!(
            streamed[0].1.contains("\"stream_lagged\""),
            "{}",
            streamed[0].1
        );
        let terminal = tokio::time::timeout(crate::test_utils::HANG_LIMIT, body.frame())
            .await
            .expect("a terminal stream ends");
        assert!(terminal.is_none());
    }

    /// All streams wake for the same block. Without turns they would all enter the admission
    /// queue of the requests, and the ones that found it full would end.
    #[tokio::test]
    async fn streams_take_turns_before_they_wait_for_query_memory() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut fixture = fixture(0xD8);
        let memory = Arc::new(tokio::sync::Semaphore::new(0));
        let waiting = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let mut streams = (0..STREAM_READ_CONCURRENCY + 2)
            .map(|_| {
                let (memory, waiting, most) =
                    (Arc::clone(&memory), Arc::clone(&waiting), Arc::clone(&most));
                account_history_stream(
                    Arc::clone(&fixture.state),
                    ToriiDataspaceReadContext::all_for_tests(),
                    fixture
                        .request(ListQuery::new())
                        .expect("valid subscription"),
                    64,
                    move || {
                        let (memory, waiting, most) =
                            (Arc::clone(&memory), Arc::clone(&waiting), Arc::clone(&most));
                        Box::pin(async move {
                            most.fetch_max(
                                waiting.fetch_add(1, Ordering::SeqCst) + 1,
                                Ordering::SeqCst,
                            );
                            drop(memory.acquire().await.expect("open test memory"));
                            waiting.fetch_sub(1, Ordering::SeqCst);
                            Ok(crate::history_producer::HistoryProducerOwner::for_test())
                        })
                    },
                )
                .into_response()
                .into_body()
            })
            .collect::<Vec<_>>();
        let height = fixture.commit_movements(2_000);
        let release = async {
            while waiting.load(Ordering::SeqCst) < STREAM_READ_CONCURRENCY {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            memory.add_permits(1);
        };
        let reads = futures::future::join_all(streams.iter_mut().map(|body| read_events(body, 2)));
        let (streamed, ()) = tokio::join!(reads, release);
        for events in &streamed {
            assert!(
                rows(events).iter().all(|row| coordinate(row).0 == height),
                "{events:?}"
            );
        }
        assert_eq!(most.load(Ordering::SeqCst), STREAM_READ_CONCURRENCY);
    }

    type OwnerFuture =
        futures::future::BoxFuture<'static, Result<crate::history_producer::HistoryProducerOwner>>;

    /// One working set of query memory.
    const WORKING_SET: usize = 48 * 1024 * 1024;

    /// What became of one stream's requests for query memory.
    #[derive(Default)]
    struct Requests {
        refused: std::sync::atomic::AtomicUsize,
        granted: std::sync::atomic::AtomicUsize,
    }

    impl Requests {
        fn refused(&self) -> usize {
            self.refused.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn granted(&self) -> usize {
            self.granted.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// A pool that holds one working set, and the permit that keeps it full.
    fn full_pool() -> (
        crate::ByteWeightedMemoryPool,
        tokio::sync::OwnedSemaphorePermit,
    ) {
        let pool = crate::ByteWeightedMemoryPool::new(WORKING_SET).expect("one working set");
        let busy = pool
            .try_acquire_parts([u64::try_from(WORKING_SET).expect("working set")])
            .expect("free pool");
        (pool, busy)
    }

    /// Query-memory owners of one working set each from `pool`.
    fn owners_from(
        pool: &crate::ByteWeightedMemoryPool,
        requests: &Arc<Requests>,
    ) -> impl Fn() -> OwnerFuture + Send + Sync + 'static + use<> {
        use std::sync::atomic::Ordering;
        let pool = pool.clone();
        let requests = Arc::clone(requests);
        let credit = u64::try_from(WORKING_SET).expect("working set");
        move || {
            let owner = pool.try_acquire_parts([credit]).map_or_else(
                || {
                    requests.refused.fetch_add(1, Ordering::SeqCst);
                    Err(crate::native_projection_response::capacity())
                },
                |permit| {
                    requests.granted.fetch_add(1, Ordering::SeqCst);
                    let reservation = crate::QueryFanoutMemoryReservation::from_admitted_fanout(
                        permit,
                        crate::QueryFanoutMemoryEnvelope::for_body_admission(WORKING_SET)
                            .expect("envelope"),
                        pool.generation(),
                    )
                    .expect("admitted owner");
                    crate::history_producer::HistoryProducerOwner::from_reservation(&reservation)
                },
            );
            Box::pin(async move { owner })
        }
    }

    /// A stream of every movement whose query memory comes from `acquire`.
    fn stream_with_owners(
        fixture: &Fixture,
        visibility: ToriiDataspaceReadContext,
        acquire: impl Fn() -> OwnerFuture + Send + Sync + 'static,
    ) -> axum::body::Body {
        account_history_stream(
            Arc::clone(&fixture.state),
            visibility,
            fixture.request(ListQuery::new()).expect("subscription"),
            64,
            acquire,
        )
        .into_response()
        .into_body()
    }

    /// A pool that stayed full for one wait used to end every stream with a block to read.
    #[tokio::test]
    async fn streams_outlast_a_full_pool_and_then_read_the_block() {
        let mut fixture = fixture(0xD7);
        let (pool, busy) = full_pool();
        let requests: [Arc<Requests>; 2] = std::array::from_fn(|_| Arc::default());
        let mut bodies = requests.each_ref().map(|requests| {
            stream_with_owners(
                &fixture,
                ToriiDataspaceReadContext::all_for_tests(),
                owners_from(&pool, requests),
            )
        });
        fixture.commit_movements(2_000);
        quiet_until(&mut bodies.each_mut(), || {
            requests.iter().all(|stream| stream.refused() > 2)
        })
        .await;
        drop(busy);
        for body in &mut bodies {
            assert_eq!(rows(&read_events(body, 2).await).len(), 2);
        }
        assert_eq!(
            requests.each_ref().map(|stream| stream.granted()),
            [1; 2],
            "each stream read the block once"
        );
    }

    /// A client that takes no data stops the polling of its body. While the wait was part of the
    /// body, such clients kept their turns and shut the other streams out.
    #[tokio::test]
    async fn clients_that_take_no_data_keep_no_turn() {
        let mut fixture = fixture(0xD9);
        let (pool, busy) = full_pool();
        let requests: [Arc<Requests>; STREAM_READ_CONCURRENCY] =
            std::array::from_fn(|_| Arc::default());
        let open = |requests: &Arc<Requests>| {
            stream_with_owners(
                &fixture,
                ToriiDataspaceReadContext::all_for_tests(),
                owners_from(&pool, requests),
            )
        };
        let live = Arc::<Requests>::default();
        let mut stalled = requests.each_ref().map(open);
        let mut body = open(&live);
        fixture.commit_movements(2_000);
        // Every stream had a turn and waits for memory; then nobody polls these bodies again.
        quiet_until(&mut stalled.each_mut(), || {
            requests.iter().all(|stream| stream.refused() > 0)
        })
        .await;
        drop(busy);
        assert_eq!(rows(&read_events(&mut body, 2).await).len(), 2);
        drop(stalled);
    }

    /// A stream reader with one grant for a restricted data space, and the revocation of it.
    pub(in crate::routing) fn revocable_reader(
        seed: u8,
    ) -> (ToriiDataspaceReadContext, impl FnOnce() + Send + 'static) {
        use crate::tests_runtime_handlers as runtime;
        let reader = dm::AccountId::new(
            checked_routing_fixture_keypair(seed, Algorithm::Ed25519, "revoked stream reader")
                .public_key()
                .clone(),
        );
        let grant = iroha_data_model::permission::Permission::from(
            iroha_executor_data_model::permission::query::CanReadRestrictedDataspace {
                dataspace: DataSpaceId::new(10),
            },
        );
        let mut world = runtime::world_with_account(&reader);
        world
            .account_permissions_mut_for_testing()
            .insert(reader.clone(), BTreeSet::from([grant.clone()]));
        let mut app = runtime::mk_app_state_for_tests_with_world_and_nexus(
            world,
            runtime::private_ingress_nexus_for_test(),
        );
        runtime::configure_private_ingress_routes_for_test(&mut app);
        let context = crate::ToriiAccountReadVisibility::Signed(reader.clone())
            .into_dataspace_context(Arc::clone(&app));
        assert!(context.authorization_is_current());
        assert!(
            context
                .current_visibility()
                .allows_dataspace(DataSpaceId::new(10))
        );
        let revoke = move || {
            let height = app
                .state
                .latest_block_header_fast()
                .map_or(1, |header| header.height().get() + 1);
            let mut block = app.state.block(iroha_data_model::block::BlockHeader::new(
                core::num::NonZeroU64::new(height).unwrap(),
                None,
                None,
                0,
                0,
            ));
            let mut tx = block.transaction();
            assert!(
                tx.world_mut_for_testing()
                    .remove_account_permission(&reader, &grant)
            );
            tx.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("commit the revocation");
        };
        (context, revoke)
    }

    pub(in crate::routing) async fn assert_ends_with_the_revocation(mut body: axum::body::Body) {
        let ended = read_events(&mut body, 1).await;
        assert_eq!(ended[0].0, "stream_error");
        assert!(
            ended[0].1.contains("\"stream_authorization_revoked\""),
            "{}",
            ended[0].1
        );
        assert!(body.frame().await.is_none(), "nothing follows");
    }

    /// The wait for memory must not outlive the authorization of the reader.
    #[tokio::test]
    async fn an_account_history_stream_ends_when_its_grant_is_revoked_while_the_read_waits() {
        let mut fixture = fixture(0xDD);
        let (context, revoke) = revocable_reader(0xDE);
        let revoke = std::sync::Mutex::new(Some(revoke));
        let body = stream_with_owners(&fixture, context, move || {
            if let Some(revoke) = revoke.lock().expect("one revocation").take() {
                revoke();
            }
            Box::pin(async { Err(crate::native_projection_response::capacity()) })
        });
        fixture.commit_movements(2_000);
        assert_ends_with_the_revocation(body).await;
    }

    /// A stream that waits for memory still ends when its client goes away.
    #[tokio::test]
    async fn a_dropped_stream_stops_waiting_for_memory() {
        let mut fixture = fixture(0xDA);
        let (pool, _busy) = full_pool();
        let requests = Arc::<Requests>::default();
        let mut body = stream_with_owners(
            &fixture,
            ToriiDataspaceReadContext::all_for_tests(),
            owners_from(&pool, &requests),
        );
        fixture.commit_movements(2_000);
        quiet_until(&mut [&mut body], || requests.refused() > 0).await;
        drop(body);
        tokio::task::yield_now().await;
        let before = requests.refused();
        tokio::time::sleep(STREAM_READ_RETRY * 5).await;
        assert_eq!(requests.refused(), before);
    }

    #[test]
    fn subscriptions_accept_only_a_valid_history_filter() {
        let fixture = fixture(0xD4);
        fixture
            .request(ListQuery::new().filter(field("direction").eq("incoming")))
            .expect("history filter");
        for (query, parameter) in [
            (ListQuery::new().limit(5), "limit"),
            (ListQuery::new().cursor("opaque".to_owned()), "cursor"),
        ] {
            let err = fixture
                .request(query)
                .expect_err("page controls are rejected");
            assert!(
                matches!(&err, Error::CollectionQuery(err) if err.code == "invalid_query" && err.control == parameter),
                "{err:?}"
            );
        }
        let err = fixture
            .request(ListQuery::new().filter(field("no_such_field").eq(1_u64)))
            .expect_err("unknown fields are rejected");
        assert!(
            matches!(&err, Error::CollectionQuery(err) if err.code != "invalid_query"),
            "{err:?}"
        );
        assert!(
            AccountHistorySseRequest::new(
                fixture.state.as_ref(),
                "not-an-account",
                ListQuery::new(),
                None,
                &MaybeTelemetry::for_tests(),
            )
            .is_err(),
            "unknown account literals are rejected"
        );
    }
}
