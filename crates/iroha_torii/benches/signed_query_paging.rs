//! Measures stored signed-query Starts and continuation pages through the public HTTP router.
//! Each wave uses independent authorities and real cursors over a populated, immutable World.
//! Client signing and response decoding are outside the measured interval.
//! Separate groups isolate the per-request stages of a signed continuation: versioned decode,
//! canonical ingress encoding, signature verification, admission (freshness, signature and
//! replay nonce), replay-cache insertion, stored-Start revalidation and response encoding.
use axum::{
    Router,
    body::{Body, Bytes, HttpBody as _},
    http::{Request, StatusCode, header},
};
use criterion::{BenchmarkId, Criterion, Throughput};
use http_body_util::BodyExt as _;
use iroha_config::parameters::actual::NoritoRpcStage;
use iroha_core::{
    kiso::KisoHandle,
    query::store::{LiveQueryStore, LiveQueryStoreHandle},
    queue::Queue,
    state::{State, World, WorldReadOnly as _},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId, Registrable as _,
    account::{Account, AccountId},
    isi::Grant,
    query::{
        ErasedIterQuery, QueryBox, QueryOutputBatchBox, QueryRequest, QueryResponse,
        QueryWithParams, SignedQuery,
        account::FindAccountIds,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::{FetchSize, ForwardCursor, Pagination, QueryParams},
    },
};
use iroha_executor_data_model::permission::query::CanReadAllLedgerData;
use iroha_futures::supervisor::Supervisor;
use iroha_torii::{
    MaybeTelemetry, OnlinePeersProvider, SignedQueryAdmission, TestApiRouterRuntime, Torii,
    ToriiRuntimeDeps, test_utils,
};
use iroha_torii_shared::route_catalog;
use iroha_version::codec::EncodeVersioned as _;
use mv::storage::StorageReadOnly as _;
use norito::codec::Encode as _;
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::task::JoinSet;
use tower::ServiceExt as _;

#[path = "../src/build_identity_test_fixture.rs"]
mod build_identity_test_fixture;

// The production replay cache, compiled from its source so insertion can be timed alone.
#[allow(
    dead_code,
    unused_imports,
    reason = "the stage benchmark exercises only digest insertion; without libtest the \
              module's unit tests compile to an empty module"
)]
#[path = "../src/bounded_replay_cache.rs"]
mod bounded_replay_cache;

/// Interval clock selected by `TORII_PAGING_BENCH_CLOCK` (`wall`, the default, or `cpu`).
///
/// On macOS and Linux, CPU mode uses the calling thread's CPU time for synchronous stages and
/// the whole process's CPU time for HTTP waves.
mod clock {
    use std::{
        sync::OnceLock,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy)]
    enum Mode {
        Wall,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Cpu,
    }

    fn mode() -> Mode {
        static MODE: OnceLock<Mode> = OnceLock::new();
        *MODE.get_or_init(
            || match std::env::var("TORII_PAGING_BENCH_CLOCK").as_deref() {
                Err(_) | Ok("wall") => Mode::Wall,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Ok("cpu") => Mode::Cpu,
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                Ok("cpu") => panic!("CPU clock measurements require macOS or Linux"),
                Ok(other) => panic!("unknown TORII_PAGING_BENCH_CLOCK {other:?}"),
            },
        )
    }

    fn wall() -> Duration {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        ORIGIN.get_or_init(Instant::now).elapsed()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[allow(
        unsafe_code,
        reason = "reads a POSIX CPU-time clock into a local timespec"
    )]
    fn cpu(id: libc::clockid_t) -> Duration {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a valid, exclusively borrowed timespec for the whole call.
        let status = unsafe { libc::clock_gettime(id, &mut now) };
        assert_eq!(status, 0, "read the CPU-time clock");
        Duration::new(
            u64::try_from(now.tv_sec).expect("nonnegative CPU seconds"),
            u32::try_from(now.tv_nsec).expect("CPU nanoseconds below one second"),
        )
    }

    /// Timestamp for an interval run entirely on the calling thread.
    pub(super) fn thread() -> Duration {
        match mode() {
            Mode::Wall => wall(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Mode::Cpu => cpu(libc::CLOCK_THREAD_CPUTIME_ID),
        }
    }

    /// Timestamp for an interval whose work spans runtime worker and blocking threads.
    pub(super) fn process() -> Duration {
        match mode() {
            Mode::Wall => wall(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Mode::Cpu => cpu(libc::CLOCK_PROCESS_CPUTIME_ID),
        }
    }
}

const WORLD_ACCOUNTS: usize = 2_048;
const CLIENTS: usize = 8;
const ROWS: usize = 128;
const PAGE: usize = 8;
const MIME: &str = "application/x-norito";

struct Fixture {
    state: Arc<State>,
    network: NetworkId,
    runtime: TestApiRouterRuntime,
    store: LiveQueryStoreHandle,
    clients: Vec<KeyPair>,
    expected: Vec<AccountId>,
    query: QueryWithParams,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("Unix clock")
        .as_millis()
        .try_into()
        .expect("clock fits u64")
}

impl Fixture {
    fn new(store: LiveQueryStoreHandle) -> Self {
        let mut clients = Vec::with_capacity(CLIENTS);
        let mut accounts = Vec::with_capacity(WORLD_ACCOUNTS);
        for index in 0..WORLD_ACCOUNTS {
            let mut seed = vec![0xb7; 32];
            seed[24..].copy_from_slice(&u64::try_from(index).unwrap().to_be_bytes());
            let key = KeyPair::try_from_seed(seed, Algorithm::Ed25519).expect("fixture key");
            let id = AccountId::new(key.public_key().clone());
            accounts.push(Account::new(id.clone()).build(&id));
            if index < CLIENTS {
                clients.push(key);
            }
        }
        let mut cfg = test_utils::mk_minimal_root_cfg();
        cfg.torii.transport.norito_rpc.stage = NoritoRpcStage::Ga;
        // Many unique legitimate requests share a single validity window during Criterion runs.
        cfg.torii.app_api.request_signature_replay_cache_capacity =
            NonZeroUsize::new(1_048_576).unwrap();
        let mut config = TestChainConfig::new(World::with([], accounts, []), now_ms());
        config.chain_id = cfg.common.chain.clone();
        cfg.genesis.public_key = config.genesis_key.public_key().clone();
        for key in &clients {
            config.genesis_instructions.push(
                Grant::account_permission(
                    CanReadAllLedgerData,
                    AccountId::new(key.public_key().clone()),
                )
                .into(),
            );
        }
        let chain = CertifiedTestChain::start(config).expect("authenticated benchmark genesis");
        cfg.genesis.expected_hash = chain.genesis().hash();
        let events = tokio::sync::broadcast::channel(1).0;
        let (_peer_tx, peer_rx) = tokio::sync::watch::channel(Default::default());
        let torii = Torii::new_with_handle(
            cfg.common.chain.clone(),
            chain.network_id(),
            KisoHandle::mock(&cfg),
            cfg.torii.clone(),
            Arc::new(Queue::from_config(Default::default(), events.clone())),
            events,
            store.clone(),
            chain.kura().clone(),
            chain.state().clone(),
            cfg.common.key_pair.clone(),
            OnlinePeersProvider::new(peer_rx),
            None,
            test_utils::with_private_settlement_test_signers(
                ToriiRuntimeDeps::new(
                    build_identity_test_fixture::build_identity(),
                    MaybeTelemetry::disabled(),
                ),
                &test_utils::private_settlement_test_node_key(),
            ),
        )
        .expect("Torii configured for benchmark")
        .with_local_peer_id(chain.validators()[0].0.clone());
        let runtime = torii.api_router_for_tests().expect("public HTTP router");
        let expected = chain
            .state()
            .world_view()
            .accounts()
            .iter()
            .take(ROWS)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), ROWS);
        let erased: QueryBox<QueryOutputBatchBox> = Box::new(ErasedIterQuery::<AccountId>::new(
            CompoundPredicate::PASS,
            SelectorTuple::default(),
            FindAccountIds.encode(),
        ));
        let query = QueryWithParams::new(
            &erased,
            QueryParams {
                pagination: Pagination::new(NonZeroU64::new(ROWS.try_into().unwrap()), 0),
                fetch_size: FetchSize::new(NonZeroU64::new(PAGE.try_into().unwrap())),
                ..QueryParams::default()
            },
        )
        .expect("canonical FindAccountIds");
        Self {
            state: Arc::clone(chain.state()),
            network: chain.network_id(),
            runtime,
            store,
            clients,
            expected,
            query,
        }
    }
}

fn signed_request(network: NetworkId, key: &KeyPair, query: QueryRequest) -> Request<Body> {
    static NONCE: AtomicU64 = AtomicU64::new(1);
    let mut nonce = [0; 32];
    nonce[24..].copy_from_slice(&NONCE.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    let signed = query
        .with_authority(
            network,
            AccountId::new(key.public_key().clone()),
            now_ms(),
            NonZeroU64::new(100_000).unwrap(),
            nonce,
        )
        .sign(key);
    Request::post(format!(
        "{}?cursor_mode=stored&count_mode=bounded",
        route_catalog::pipeline::QUERY.path()
    ))
    .header(header::CONTENT_TYPE, MIME)
    .header(header::ACCEPT, MIME)
    .body(Body::from(signed.encode_versioned()))
    .expect("HTTP request")
}

async fn page_wave(router: &Router, requests: Vec<Request<Body>>) -> (Duration, Vec<Bytes>) {
    let mut tasks = JoinSet::new();
    let mut pages = vec![Bytes::new(); requests.len()];
    let start = clock::process();
    for (index, request) in requests.into_iter().enumerate() {
        let router = router.clone();
        tasks.spawn(async move {
            let response = router
                .oneshot(request)
                .await
                .expect("in-process HTTP route");
            let status = response.status();
            if status == StatusCode::OK {
                assert_eq!(response.headers()[header::CONTENT_TYPE], MIME);
            }
            let body = response
                .into_body()
                .collect()
                .await
                .expect("read HTTP body")
                .to_bytes();
            assert_eq!(status, StatusCode::OK, "signed query failed: {body:?}");
            (index, body)
        });
    }
    while let Some(result) = tasks.join_next().await {
        let (index, body) = result.expect("page request completed");
        pages[index] = body;
    }
    (clock::process().saturating_sub(start), pages)
}

async fn measure_walk(
    fixture: &Fixture,
    clients: usize,
    starts_only: bool,
    report_wire: bool,
) -> Duration {
    let router = fixture.runtime.router();
    let mut cursors: Vec<Option<ForwardCursor>> = (0..clients).map(|_| None).collect();
    let mut measured = Duration::ZERO;
    for offset in (0..ROWS).step_by(PAGE) {
        let requests: Vec<_> = fixture.clients[..clients]
            .iter()
            .zip(&mut cursors)
            .map(|(key, cursor)| {
                let query = if offset == 0 {
                    QueryRequest::Start(fixture.query.clone())
                } else {
                    QueryRequest::Continue(cursor.take().expect("previous batch returned a cursor"))
                };
                signed_request(fixture.network, key, query)
            })
            .collect();
        let request_bytes = report_wire.then(|| {
            requests
                .iter()
                .map(|request| {
                    request
                        .body()
                        .size_hint()
                        .exact()
                        .expect("encoded body length")
                })
                .sum::<u64>()
        });
        let (elapsed, pages) = page_wave(&router, requests).await;
        if let Some(request_bytes) = request_bytes {
            let response_bytes: usize = pages.iter().map(Bytes::len).sum();
            println!(
                "clients={clients} offset={offset} request_bytes={request_bytes} response_bytes={response_bytes}"
            );
        }
        if starts_only || offset != 0 {
            measured += elapsed;
        }
        for (body, cursor) in pages.into_iter().zip(&mut cursors) {
            let response = norito::decode_from_bytes(&body).expect("decode public Norito response");
            if report_wire {
                assert_eq!(
                    norito::encode_canonical(&response).unwrap().as_slice(),
                    body.as_ref()
                );
            }
            let QueryResponse::Iterable(output) = response else {
                panic!("FindAccountIds must return an iterable");
            };
            let [QueryOutputBatchBox::AccountId(ids)] = output.batch.columns() else {
                panic!("FindAccountIds must return one column of account IDs");
            };
            assert_eq!(ids.as_slice(), &fixture.expected[offset..offset + PAGE]);
            assert_eq!(output.has_more, offset + PAGE < ROWS);
            assert_eq!(output.continue_cursor.is_some(), output.has_more);
            assert_eq!(output.remaining_items, None);
            if let Some(next) = &output.continue_cursor {
                assert_eq!(next.cursor.get(), u64::try_from(offset + PAGE).unwrap());
                assert_eq!(next.gas_budget, None);
            }
            *cursor = output.continue_cursor;
        }
        if starts_only {
            for cursor in cursors.iter().flatten() {
                fixture.store.drop_query(&cursor.query);
            }
            break;
        }
    }
    measured
}

// This cfg is passed only to the benchmark crate with cargo rustc. Production timing
// builds contain neither the observer nor a replacement global allocator.
#[allow(
    unexpected_cfgs,
    reason = "torii_paging_alloc_counts is a benchmark-local rustc cfg"
)]
mod allocation_counts {
    #[cfg(torii_paging_alloc_counts)]
    mod enabled {
        use std::{
            alloc::{GlobalAlloc, Layout, System},
            cell::Cell,
        };

        #[derive(Default, Clone, Copy)]
        pub(super) struct Counts {
            pub(super) allocs: u64,
            pub(super) reallocs: u64,
            pub(super) requested_bytes: u64,
        }

        thread_local! {
            static COUNTS: Cell<Option<Counts>> = const { Cell::new(None) };
        }

        fn record(size: usize, realloc: bool) {
            let _ = COUNTS.try_with(|slot| {
                if let Some(mut counts) = slot.get() {
                    counts.allocs = counts.allocs.saturating_add(u64::from(!realloc));
                    counts.reallocs = counts.reallocs.saturating_add(u64::from(realloc));
                    counts.requested_bytes = counts.requested_bytes.saturating_add(size as u64);
                    slot.set(Some(counts));
                }
            });
        }

        struct Observed;
        #[global_allocator]
        static ALLOCATOR: Observed = Observed;

        // SAFETY: this forwards every allocator operation with its original arguments to System.
        // The non-allocating, drop-free thread-local counter only observes successful requests.
        #[allow(
            unsafe_code,
            reason = "this opt-in bench observes standard allocator calls"
        )]
        unsafe impl GlobalAlloc for Observed {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                let ptr = unsafe { System.alloc(layout) };
                if !ptr.is_null() {
                    record(layout.size(), false);
                }
                ptr
            }
            unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
                let ptr = unsafe { System.alloc_zeroed(layout) };
                if !ptr.is_null() {
                    record(layout.size(), false);
                }
                ptr
            }
            unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
                let ptr = unsafe { System.realloc(ptr, layout, new_size) };
                if !ptr.is_null() {
                    record(new_size, true);
                }
                ptr
            }
            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                unsafe { System.dealloc(ptr, layout) };
            }
        }

        pub(super) fn observe(work: impl FnOnce()) -> Counts {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    COUNTS.with(|slot| slot.set(None));
                }
            }

            let _reset = Reset;
            COUNTS.with(|slot| assert!(slot.replace(Some(Counts::default())).is_none()));
            work();
            COUNTS.with(|slot| slot.get().unwrap())
        }
    }

    pub(super) fn report(name: &str, bytes: usize, work: impl FnOnce()) {
        #[cfg(torii_paging_alloc_counts)]
        {
            let counts = enabled::observe(work);
            println!(
                "stage={name} input_bytes={bytes} allocs={} reallocs={} requested_bytes={}",
                counts.allocs, counts.reallocs, counts.requested_bytes
            );
        }
        #[cfg(not(torii_paging_alloc_counts))]
        {
            let _ = (name, bytes, work);
        }
    }
}

#[derive(Clone, Copy)]
enum ArchiveStage {
    Binding,
    Revalidate,
    Decode,
    Encode,
    Verify,
}

impl ArchiveStage {
    fn label(self) -> &'static str {
        match self {
            Self::Binding => "binding",
            Self::Revalidate => "revalidate",
            Self::Decode => "decode",
            Self::Encode => "encode",
            Self::Verify => "verify",
        }
    }
}

// Every lookup uses the ID, authority and decode limits of a cursor opened by the real router.
// The lookup is deliberately non-consuming. Refresh the fixture by opening a new cursor outside
// the timer for long Criterion runs, leaving real cursor expiry enabled.
fn measure_archive(
    rt: &tokio::runtime::Runtime,
    fixture: &Fixture,
    stage: ArchiveStage,
    mut iterations: u64,
    report_allocations: bool,
) -> Duration {
    let key = &fixture.clients[0];
    let authority = AccountId::new(key.public_key().clone());
    let start = QueryRequest::Start(fixture.query.clone());
    let archive = norito::to_bytes(&start).expect("canonical Start archive");
    let mut elapsed = Duration::ZERO;
    let mut first_cursor = true;
    while iterations != 0 {
        let request = signed_request(
            fixture.network,
            key,
            QueryRequest::Start(fixture.query.clone()),
        );
        let (_, pages) = rt.block_on(page_wave(&fixture.runtime.router(), vec![request]));
        let QueryResponse::Iterable(output) = norito::decode_from_bytes(&pages[0]).unwrap() else {
            panic!("expected iterable Start");
        };
        let cursor = output.continue_cursor.expect("live Start cursor");
        let limits = fixture
            .store
            .ordinary_cursor_execution_limits(&cursor, &authority)
            .unwrap();
        let max_archive = limits.max_revalidation_archive_bytes();
        let decode_limits = limits.revalidation_decode_limits();
        let restored = fixture
            .store
            .ordinary_revalidation_request_bounded(&cursor, &authority, max_archive, decode_limits)
            .expect("archived Start passes its own origin policy");
        assert_eq!(norito::to_bytes(&restored).unwrap(), archive);
        let operation = || match stage {
            ArchiveStage::Binding => {
                std::hint::black_box(
                    fixture
                        .store
                        .ordinary_cursor_execution_limits(&cursor, &authority)
                        .unwrap(),
                );
            }
            ArchiveStage::Revalidate => {
                std::hint::black_box(
                    fixture
                        .store
                        .ordinary_revalidation_request_bounded(
                            &cursor,
                            &authority,
                            max_archive,
                            decode_limits,
                        )
                        .unwrap(),
                );
            }
            ArchiveStage::Decode => {
                std::hint::black_box(
                    norito::decode_from_bytes_with_limits::<QueryRequest>(&archive, decode_limits)
                        .unwrap(),
                );
            }
            ArchiveStage::Encode => {
                let _flags =
                    norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
                std::hint::black_box(
                    norito::core::to_bytes_bounded(&restored, max_archive.try_into().unwrap())
                        .unwrap(),
                );
            }
            ArchiveStage::Verify => {
                norito::verify_exact_canonical_frame(std::hint::black_box(&restored), &archive)
                    .unwrap();
            }
        };
        if report_allocations && first_cursor {
            allocation_counts::report(stage.label(), archive.len(), operation);
            if matches!(stage, ArchiveStage::Binding) {
                use iroha_data_model::query::SignedQuery;
                use iroha_version::codec::DecodeVersioned as _;

                for (label, query) in [
                    (
                        "decode_versioned_start",
                        QueryRequest::Start(fixture.query.clone()),
                    ),
                    (
                        "decode_versioned_continue",
                        QueryRequest::Continue(cursor.clone()),
                    ),
                ] {
                    let body = signed_request(fixture.network, key, query).into_body();
                    let wire = rt.block_on(body.collect()).unwrap().to_bytes();
                    let decode = || {
                        std::hint::black_box(SignedQuery::decode_all_versioned(&wire).unwrap());
                    };
                    decode();
                    allocation_counts::report(label, wire.len(), decode);
                }
            }
        }
        first_cursor = false;
        let opened = Instant::now();
        loop {
            let chunk = iterations.min(64);
            let begin = clock::thread();
            for _ in 0..chunk {
                operation();
            }
            elapsed += clock::thread().saturating_sub(begin);
            iterations -= chunk;
            if iterations == 0 || opened.elapsed() >= Duration::from_secs(1) {
                break;
            }
        }
        fixture.store.drop_query(&cursor.query);
    }
    elapsed
}

/// Mirror of Torii's private `encode_versioned_norito_bounded` ingress step: one counted
/// serialization, an exact reservation, the version byte and a second serialization.
fn ingress_canonical_mirror(signed: &SignedQuery, max_bytes: usize) -> Vec<u8> {
    let payload = norito::codec::encode_adaptive_into(signed, &mut std::io::sink())
        .expect("count the signed query");
    let encoded = payload.checked_add(1).expect("versioned frame length");
    assert!(
        encoded <= max_bytes,
        "fixture fits the canonical ingress ceiling"
    );
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(encoded)
        .expect("reserve the canonical frame");
    bytes.push(iroha_version::Version::version(signed));
    let written =
        norito::codec::encode_adaptive_into(signed, &mut bytes).expect("encode the signed query");
    assert_eq!(written, payload);
    bytes
}

fn signed_query(network: NetworkId, key: &KeyPair, query: QueryRequest) -> SignedQuery {
    static NONCE: AtomicU64 = AtomicU64::new(1 << 40);
    let mut nonce = [0; 32];
    nonce[24..].copy_from_slice(&NONCE.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    query
        .with_authority(
            network,
            AccountId::new(key.public_key().clone()),
            now_ms(),
            NonZeroU64::new(100_000).unwrap(),
            nonce,
        )
        .sign(key)
}

// Fresh signatures for every timed operation keep signature-verification caches cold, so each
// sample measures a first verification as a new client request does.
fn fresh_continues(fixture: &Fixture, cursor: &ForwardCursor, count: u64) -> Vec<SignedQuery> {
    (0..count)
        .map(|_| {
            signed_query(
                fixture.network,
                &fixture.clients[0],
                QueryRequest::Continue(cursor.clone()),
            )
        })
        .collect()
}

fn admission_for(network: NetworkId) -> SignedQueryAdmission {
    let cfg = test_utils::mk_minimal_root_cfg();
    SignedQueryAdmission::new(
        network,
        cfg.torii.app_api.request_signature_max_clock_skew,
        cfg.torii.app_api.request_signature_nonce_ttl,
        NonZeroUsize::new(1 << 22).unwrap(),
    )
    .expect("default signed-query admission")
}

/// Time the CPU stages of one signed continuation request outside the HTTP router.
fn bench_request_stages(
    criterion: &mut Criterion,
    rt: &tokio::runtime::Runtime,
    fixture: &Fixture,
) {
    use iroha_version::codec::DecodeVersioned as _;

    let key = &fixture.clients[0];
    let request = signed_request(
        fixture.network,
        key,
        QueryRequest::Start(fixture.query.clone()),
    );
    let (_, pages) = rt.block_on(page_wave(&fixture.runtime.router(), vec![request]));
    let page_body = pages[0].clone();
    let page: QueryResponse = norito::decode_from_bytes(&page_body).expect("Start page");
    let QueryResponse::Iterable(output) = &page else {
        panic!("expected iterable Start");
    };
    let cursor = output.continue_cursor.clone().expect("live Start cursor");
    let signed = signed_query(fixture.network, key, QueryRequest::Continue(cursor.clone()));
    let wire = signed.encode_versioned();
    assert_eq!(ingress_canonical_mirror(&signed, wire.len()), wire);
    let ceiling = 1 << 20;
    assert_eq!(
        norito::core::to_bytes_bounded(&page, ceiling).unwrap(),
        page_body.as_ref(),
        "response encoding reproduces the HTTP body"
    );
    let mut group = criterion.benchmark_group("torii_signed_query_stage");
    group.throughput(Throughput::Elements(1));
    group.bench_function("decode_versioned_continue", |b| {
        b.iter_custom(|iterations| {
            let start = clock::thread();
            for _ in 0..iterations {
                std::hint::black_box(
                    SignedQuery::decode_all_versioned(std::hint::black_box(&wire)).unwrap(),
                );
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.bench_function("ingress_canonical_continue", |b| {
        b.iter_custom(|iterations| {
            let start = clock::thread();
            for _ in 0..iterations {
                std::hint::black_box(ingress_canonical_mirror(
                    std::hint::black_box(&signed),
                    wire.len(),
                ));
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.bench_function("signature_continue", |b| {
        b.iter_custom(|iterations| {
            let fresh = fresh_continues(fixture, &cursor, iterations);
            let start = clock::thread();
            for query in &fresh {
                query.verify_signature().unwrap();
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.bench_function("admission_continue", |b| {
        b.iter_custom(|iterations| {
            let admission = admission_for(fixture.network);
            let fresh = fresh_continues(fixture, &cursor, iterations);
            let start = clock::thread();
            for query in fresh {
                std::hint::black_box(
                    iroha_torii::verify_signed_query_request_for_bench(
                        query,
                        &admission,
                        &fixture.state,
                    )
                    .unwrap(),
                );
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.bench_function("replay_insert", |b| {
        b.iter_custom(|iterations| {
            let cache = bounded_replay_cache::ReplayCache::new(
                Duration::from_secs(300),
                NonZeroUsize::new(1 << 22).unwrap(),
            );
            let digests: Vec<_> = (0..iterations)
                .map(|index| iroha_crypto::Hash::new(index.to_le_bytes()))
                .collect();
            let start = clock::thread();
            for digest in digests {
                cache.check_and_insert_digest(digest).unwrap();
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.bench_function("response_norito_page", |b| {
        b.iter_custom(|iterations| {
            let start = clock::thread();
            for _ in 0..iterations {
                std::hint::black_box(
                    norito::core::to_bytes_bounded(std::hint::black_box(&page), ceiling).unwrap(),
                );
            }
            clock::thread().saturating_sub(start)
        });
    });
    group.finish();
    fixture.store.drop_query(&cursor.query);
}

/// Runs the single-client and concurrent start/continue groups.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let test_mode = std::env::args().any(|arg| arg == "--test");
    let repeats = std::env::var("TORII_PAGING_BENCH_REPEATS").map_or(1, |value| {
        assert!(
            test_mode,
            "fixed repetitions require a filtered --test invocation"
        );
        value
            .parse::<NonZeroU64>()
            .expect("positive repetitions")
            .get()
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let _data = test_utils::TestDataDirGuard::new();
    let mut supervisor = Supervisor::new();
    let shutdown = supervisor.shutdown_signal();
    let (fixture, store_task) = {
        let _runtime = rt.enter();
        let (store, child) =
            LiveQueryStore::from_config(Default::default(), shutdown.clone()).start();
        supervisor.monitor(child);
        let task = tokio::spawn(supervisor.start());
        (Fixture::new(store), task)
    };
    let mut group = criterion.benchmark_group("torii_signed_query_paging");
    for clients in [1, CLIENTS] {
        for (phase, starts_only, pages) in
            [("start", true, 1), ("continue", false, ROWS / PAGE - 1)]
        {
            group.throughput(Throughput::Elements((clients * pages).try_into().unwrap()));
            group.bench_function(BenchmarkId::new(phase, clients), |b| {
                b.iter_custom(|iterations| {
                    rt.block_on(async {
                        let mut elapsed = Duration::ZERO;
                        for walk in 0..iterations.checked_mul(repeats).unwrap() {
                            elapsed += measure_walk(
                                &fixture,
                                clients,
                                starts_only,
                                test_mode && walk == 0,
                            )
                            .await;
                        }
                        elapsed
                    })
                });
            });
        }
    }
    group.finish();
    criterion.bench_function("torii_signed_query_state/query_view", |b| {
        b.iter_custom(|iterations| {
            let start = clock::thread();
            for _ in 0..iterations.checked_mul(repeats).unwrap() {
                drop(std::hint::black_box(fixture.state.query_view()));
            }
            clock::thread().saturating_sub(start)
        });
    });
    let mut group = criterion.benchmark_group("torii_signed_query_archive");
    group.throughput(Throughput::Elements(1));
    for stage in [
        ArchiveStage::Binding,
        ArchiveStage::Revalidate,
        ArchiveStage::Decode,
        ArchiveStage::Encode,
        ArchiveStage::Verify,
    ] {
        group.bench_function(stage.label(), |b| {
            b.iter_custom(|iterations| {
                measure_archive(
                    &rt,
                    &fixture,
                    stage,
                    iterations.checked_mul(repeats).unwrap(),
                    test_mode,
                )
            });
        });
    }
    group.finish();
    bench_request_stages(&mut criterion, &rt, &fixture);
    rt.block_on(async {
        fixture.runtime.shutdown().await;
        shutdown.send();
        store_task
            .await
            .expect("query store supervisor")
            .expect("query store shut down");
    });
    criterion.final_summary();
}
