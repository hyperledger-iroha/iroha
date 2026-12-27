//! Fixed per-request cost of Torii's complete production router.
//!
//! Every request crosses the layer stack that `Torii::start` serves (route matching,
//! request id, matched-route metadata, tracing, metrics, typed-error boundary, panic
//! boundary, CORS preflight guard, pre-authentication gate, API token, response-format
//! negotiation, route timeout and the per-route layers). Diagnostic probes measure
//! that shared overhead. `pipeline_miss` also measures a local transaction status
//! lookup for a hash absent from the signed genesis fixture.
//!
//! `TORII_HTTP_STACK_MODE` selects what the binary does:
//! - unset or `criterion`: Criterion benchmarks of one in-process request per probe.
//! - `mcp`: sequential stateless MCP POSTs through the in-process router (select methods with
//!   `TORII_HTTP_STACK_PROBES`). `mcp_socket` runs the health tool over loopback HTTP/1.1 by
//!   default. Select `tools/list` for a catalog page. Run one probe per process to measure its
//!   first request on a fresh fixture.
//! - `profile`: sequential and parallel in-process loops reporting wall time, process CPU
//!   time, retired instructions, CPU cycles and heap allocations per request.
//! - `socket`: the real accept loop over loopback TCP with warmed keep-alive connections.
//!   Request totals include all responses. Latency statistics include only the expected
//!   HTTP status, with other replies counted separately in `unexpected_status`.
//!   Typed State-busy and deadline refusals during status warmup are reported
//!   separately. Every phase must still return the expected status.
//!   Selecting both `livez` and `metrics` also measures one liveness client while the
//!   other connections scrape Prometheus, to expose HTTP worker starvation.
//!   For /livez, /status, /metrics and mixed liveness, `latency_attribution` compares
//!   counts above matching thresholds on the socket and inside HTTP middleware.
//!   The server interval includes pre-authentication through response construction.
//!   It excludes outer layers, recording metrics, socket delivery and client scheduling.
//!   Counts are aggregate distributions, not paired timings of individual requests.
//! - `dump`: canonical responses for a fixed request matrix, for byte comparison of two
//!   builds.
//!
//! Run one routed MCP probe with
//! `TORII_HTTP_STACK_MODE=mcp TORII_HTTP_STACK_PROBES=tools/call cargo bench -p iroha_torii --bench torii_http_stack --features test-fixtures`.
//!
//! Tuning (all optional): `TORII_HTTP_STACK_PROBES` (comma-separated probe names),
//! `TORII_HTTP_STACK_SECONDS` (positive whole seconds per phase, default 3),
//! `TORII_HTTP_STACK_THREADS` (server worker threads, default 8),
//! `TORII_HTTP_STACK_CONNECTIONS` (socket connections or parallel tasks, default 32) and
//! `TORII_HTTP_STACK_CLIENT_NODELAY` (`0` keeps Nagle on the client sockets).
#![allow(
    clippy::cast_precision_loss,
    reason = "Benchmark summaries divide approximate floating-point sample counts."
)]
use axum::{
    Router,
    body::Body,
    http::{Method, Request},
};
use criterion::Criterion;
use http_body_util::BodyExt as _;
use iroha_config::parameters::{actual::TelemetryProfile, defaults};
use iroha_core::{
    kiso::KisoHandle,
    query::store::LiveQueryStore,
    queue::Queue,
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    telemetry as core_telemetry,
};
use iroha_futures::supervisor::{Child, ShutdownSignal};
use iroha_telemetry::metrics::Metrics;
use iroha_torii::{
    MaybeTelemetry, OnlinePeersProvider, TestApiRouterRuntime, Torii, ToriiRuntimeDeps,
    profile_stats::{p999_label, summarize_profile},
    test_utils,
};
use iroha_torii_shared::status::StatusFailureReason;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::BTreeMap,
    net::SocketAddr,
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};
use tower::ServiceExt as _;

#[path = "torii_http_stack/attribution.rs"]
mod attribution;

#[path = "torii_http_stack/mcp.rs"]
mod mcp;

#[path = "../src/build_identity_test_fixture.rs"]
mod build_identity_test_fixture;

/// System allocator that counts allocations only while a counting pass asks for it.
struct CountingAllocator;
static COUNT_ALLOCATIONS: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

fn note_allocation(size: usize) {
    if COUNT_ALLOCATIONS.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(u64::try_from(size).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

// SAFETY: every operation forwards its exact pointer and layout to the system allocator;
// the counters are plain atomics and never touch the allocation.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_allocation(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract for `layout`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_allocation(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract for `layout`.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_allocation(new_size);
        // SAFETY: the caller passes a live allocation of `layout` from this allocator.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller passes a live allocation of `layout` from this allocator.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// User plus system CPU time consumed by this process so far.
#[allow(unsafe_code)]
fn process_cpu_time() -> Duration {
    fn timeval(value: libc::timeval) -> Duration {
        Duration::from_secs(u64::try_from(value.tv_sec).unwrap_or(0))
            + Duration::from_micros(u64::try_from(value.tv_usec).unwrap_or(0))
    }
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `getrusage` writes exactly one `rusage` through the valid pointer.
    let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    assert_eq!(status, 0, "getrusage(RUSAGE_SELF) failed");
    // SAFETY: a zero status means the kernel initialized the whole structure.
    let usage = unsafe { usage.assume_init() };
    timeval(usage.ru_utime) + timeval(usage.ru_stime)
}

/// Instructions retired and CPU cycles consumed by this process so far.
///
/// Both come from the kernel's per-process accounting, so they do not depend on how
/// often the machine preempts the benchmark; platforms without it report zeros.
#[allow(unsafe_code)]
fn process_instructions_and_cycles() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: flavor `RUSAGE_INFO_V4` writes exactly one `rusage_info_v4` through
        // the valid pointer, for this process.
        let status = unsafe {
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V4,
                info.as_mut_ptr().cast(),
            )
        };
        if status != 0 {
            return (0, 0);
        }
        // SAFETY: a zero status means the kernel initialized the whole structure.
        let info = unsafe { info.assume_init() };
        (info.ri_instructions, info.ri_cycles)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (0, 0)
    }
}

/// Process-wide resource counters at one instant.
#[derive(Clone, Copy)]
struct Counters {
    cpu: Duration,
    instructions: u64,
    cycles: u64,
}

impl Counters {
    fn now() -> Self {
        let (instructions, cycles) = process_instructions_and_cycles();
        Self {
            cpu: process_cpu_time(),
            instructions,
            cycles,
        }
    }

    /// What the process consumed since `earlier`.
    fn since(self, earlier: Self) -> Self {
        Self {
            cpu: self.cpu.saturating_sub(earlier.cpu),
            instructions: self.instructions.saturating_sub(earlier.instructions),
            cycles: self.cycles.saturating_sub(earlier.cycles),
        }
    }
}

/// One request shape sent through the router.
#[derive(Clone, Copy)]
struct Probe {
    name: &'static str,
    method: &'static str,
    path: &'static str,
    headers: &'static [(&'static str, &'static str)],
    body: &'static str,
    /// Whether two builds must return the same body bytes for this request.
    stable_body: bool,
}

const fn get(name: &'static str, path: &'static str, stable_body: bool) -> Probe {
    Probe {
        name,
        method: "GET",
        path,
        headers: &[("accept", "*/*")],
        body: "",
        stable_body,
    }
}

/// Requests used by the load modes, including common monitor and client polling paths.
const LOAD_PROBES: &[Probe] = &[
    get("livez", "/livez", true),
    get("health", "/health", true),
    get("api_version", "/v1/api/version", true),
    get("status", "/status", false),
    Probe {
        headers: &[(
            "accept",
            "application/json, application/x-norito;q=0.5, */*;q=0.1",
        )],
        ..get("status_weighted", "/status", false)
    },
    get(
        "pipeline_miss",
        "/v1/pipeline/transactions/status?hash=1111111111111111111111111111111111111111111111111111111111111111&scope=local",
        true,
    ),
    get("metrics", "/metrics", false),
    get("not_found", "/v1/no/such/route", true),
];

/// Request matrix of the `dump` mode: success, negotiation, method, path, CORS,
/// authentication and body-limit outcomes of the global layers.
const DUMP_PROBES: &[Probe] = &[
    get("livez", "/livez", true),
    Probe {
        name: "livez_no_accept",
        method: "GET",
        path: "/livez",
        headers: &[],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_head",
        method: "HEAD",
        path: "/livez",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_head_unacceptable",
        method: "HEAD",
        path: "/livez",
        headers: &[("accept", "text/csv")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "not_found_head",
        method: "HEAD",
        path: "/v1/no/such/route",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_head_double_slash",
        method: "HEAD",
        path: "//livez",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_post",
        method: "POST",
        path: "/livez",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_post_norito",
        method: "POST",
        path: "/livez",
        headers: &[("accept", "application/x-norito")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_connect",
        method: "CONNECT",
        path: "/livez",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_request_id",
        method: "GET",
        path: "/livez",
        headers: &[("accept", "*/*"), ("x-request-id", "bench-request-1")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_two_accepts",
        method: "GET",
        path: "/livez",
        headers: &[("accept", "application/json"), ("accept", "text/plain")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_json_only",
        method: "GET",
        path: "/livez",
        headers: &[("accept", "application/json")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_unacceptable",
        method: "GET",
        path: "/livez",
        headers: &[("accept", "text/csv")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_two_content_types",
        method: "GET",
        path: "/livez",
        headers: &[
            ("accept", "*/*"),
            ("content-type", "application/json"),
            ("content-type", "text/plain"),
        ],
        body: "",
        stable_body: true,
    },
    get("livez_trailing_slash", "/livez/", true),
    get("livez_double_slash", "//livez", true),
    get("livez_dot_segment", "/v1/../livez", true),
    get("livez_encoded_separator", "/v1%2Flivez", true),
    Probe {
        name: "livez_preflight",
        method: "OPTIONS",
        path: "/livez",
        headers: &[
            ("origin", "https://bench.example"),
            ("access-control-request-method", "GET"),
        ],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_options",
        method: "OPTIONS",
        path: "/livez",
        headers: &[("accept", "*/*")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "livez_cors_origin",
        method: "GET",
        path: "/livez",
        headers: &[("accept", "*/*"), ("origin", "https://bench.example")],
        body: "",
        stable_body: true,
    },
    get("health", "/health", true),
    Probe {
        name: "health_norito",
        method: "GET",
        path: "/health",
        headers: &[("accept", "application/x-norito")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "health_api_token",
        method: "GET",
        path: "/health",
        headers: &[("accept", "*/*"), ("x-api-token", "bench-token")],
        body: "",
        stable_body: true,
    },
    get("readyz", "/readyz", true),
    get("api_version", "/v1/api/version", true),
    get("status", "/status", false),
    Probe {
        name: "status_norito",
        method: "GET",
        path: "/status",
        headers: &[("accept", "application/x-norito")],
        body: "",
        stable_body: false,
    },
    get("status_blocks", "/status/blocks", true),
    get("status_peers", "/status/peers", true),
    get("metrics", "/metrics", false),
    get("peers_unauthenticated", "/v1/peers", true),
    get("configuration_unauthenticated", "/v1/configuration", true),
    get("not_found", "/v1/no/such/route", true),
    Probe {
        name: "not_found_norito",
        method: "GET",
        path: "/v1/no/such/route",
        headers: &[("accept", "application/x-norito")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "not_found_unacceptable",
        method: "GET",
        path: "/v1/no/such/route",
        headers: &[("accept", "text/csv")],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "not_found_preflight",
        method: "OPTIONS",
        path: "/v1/no/such/route",
        headers: &[
            ("origin", "https://bench.example"),
            ("access-control-request-method", "POST"),
        ],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "query_empty_body",
        method: "POST",
        path: "/query",
        headers: &[
            ("accept", "application/x-norito"),
            ("content-type", "application/x-norito"),
        ],
        body: "",
        stable_body: true,
    },
    Probe {
        name: "query_garbage_body",
        method: "POST",
        path: "/query",
        headers: &[("accept", "*/*"), ("content-type", "application/x-norito")],
        body: "not a signed query",
        stable_body: true,
    },
    Probe {
        name: "transaction_garbage_body",
        method: "POST",
        path: "/transaction",
        headers: &[("accept", "*/*"), ("content-type", "application/x-norito")],
        body: "not a transaction",
        stable_body: true,
    },
    Probe {
        name: "accounts_query_empty_object",
        method: "POST",
        path: "/v1/accounts/query",
        headers: &[("accept", "*/*"), ("content-type", "application/json")],
        body: "{}",
        stable_body: true,
    },
    Probe {
        name: "accounts_query_bad_json",
        method: "POST",
        path: "/v1/accounts/query",
        headers: &[("accept", "*/*"), ("content-type", "application/json")],
        body: "{",
        stable_body: true,
    },
    get("accounts_list", "/v1/accounts", true),
    get("openapi", "/openapi.json", true),
    get("schema", "/schema", true),
    get("parameters", "/v1/parameters", true),
    get("time_now", "/v1/time/now", false),
    get("mcp_get", "/v1/mcp", true),
];

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn selected_probes(all: &'static [Probe]) -> Vec<Probe> {
    let Ok(filter) = std::env::var("TORII_HTTP_STACK_PROBES") else {
        return all.to_vec();
    };
    let names: Vec<&str> = filter.split(',').map(str::trim).collect();
    all.iter()
        .copied()
        .filter(|probe| names.contains(&probe.name))
        .collect()
}

fn measured_duration() -> Duration {
    let seconds = match std::env::var("TORII_HTTP_STACK_SECONDS") {
        Ok(value) => value
            .parse::<std::num::NonZeroU64>()
            .expect("TORII_HTTP_STACK_SECONDS must be a positive whole number")
            .get(),
        Err(std::env::VarError::NotPresent) => 3,
        Err(error) => panic!("invalid TORII_HTTP_STACK_SECONDS: {error}"),
    };
    let duration = Duration::from_secs(seconds);
    assert!(
        Instant::now().checked_add(duration).is_some(),
        "TORII_HTTP_STACK_SECONDS exceeds the clock range"
    );
    duration
}

fn in_process_request(probe: &Probe) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::from_bytes(probe.method.as_bytes()).expect("probe method"))
        .uri(probe.path)
        .header("host", "127.0.0.1");
    for (name, value) in probe.headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Body::from(probe.body))
        .expect("build probe request")
}

fn socket_request(probe: &Probe) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut head = format!(
        "{} {} HTTP/1.1\r\nhost: 127.0.0.1\r\nuser-agent: torii-http-stack-bench\r\n",
        probe.method, probe.path
    );
    for (name, value) in probe.headers {
        write!(head, "{name}: {value}\r\n").expect("write header");
    }
    if !probe.body.is_empty() {
        write!(head, "content-length: {}\r\n", probe.body.len()).expect("write length");
    }
    head.push_str("\r\n");
    let mut request = head.into_bytes();
    request.extend_from_slice(probe.body.as_bytes());
    request
}

/// Owners that must outlive every request sent to the router under test.
struct Fixture {
    torii: Option<Torii>,
    metrics: Arc<Metrics>,
    _chain: CertifiedTestChain,
    _data_dir: test_utils::TestDataDirGuard,
    _kiso_child: Child,
    _telemetry_child: Child,
    _peers: tokio::sync::watch::Sender<iroha_p2p::OnlinePeers>,
}

/// Build Torii over an applied signed genesis with the shipping pre-authentication
/// defaults and live metrics, so the per-request path matches a default node.
fn build_fixture(address: Option<SocketAddr>) -> Fixture {
    let data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.preauth_max_connections = defaults::torii::PREAUTH_MAX_CONNECTIONS;
    cfg.torii.preauth_max_connections_per_ip = defaults::torii::PREAUTH_MAX_CONNECTIONS_PER_IP;
    cfg.torii.preauth_rate_per_ip_per_sec =
        defaults::torii::PREAUTH_RATE_PER_IP_PER_SEC.and_then(NonZeroU32::new);
    cfg.torii.preauth_burst_per_ip =
        defaults::torii::PREAUTH_BURST_PER_IP.and_then(NonZeroU32::new);
    cfg.torii.preauth_temp_ban = Some(defaults::torii::PREAUTH_BAN_DURATION);
    if matches!(
        std::env::var("TORII_HTTP_STACK_MODE").as_deref(),
        Ok("mcp" | "mcp_socket")
    ) {
        // Include the deployed admission paths in both in-process and loopback timings.
        cfg.torii.mcp.enabled = true;
        cfg.torii.query_rate_per_authority_per_sec =
            defaults::torii::QUERY_RATE_PER_AUTHORITY_PER_SEC.and_then(NonZeroU32::new);
        cfg.torii.query_burst_per_authority =
            defaults::torii::QUERY_BURST_PER_AUTHORITY.and_then(NonZeroU32::new);
        cfg.torii.mcp.max_tools_per_list = 16;
    }
    if let Some(address) = address {
        cfg.torii.address = iroha_config::base::WithOrigin::inline(address.into());
    }
    let time_ms = u64::try_from(
        iroha_primitives::time::TimeSource::new_system()
            .get_unix_time()
            .as_millis(),
    )
    .expect("fixture time fits");
    if std::env::var("TORII_HTTP_STACK_MODE").as_deref() == Ok("dump") {
        // The genesis authority appears in both account pages. Keep its
        // identity stable across dumps without changing the node key type.
        cfg.common.key_pair = iroha_crypto::KeyPair::try_from_seed(
            b"torii-http-stack-dump-genesis-v1".to_vec(),
            cfg.common.key_pair.public_key().algorithm(),
        )
        .expect("deterministic dump fixture key");
    }
    let mut chain_config = TestChainConfig::new(World::default(), time_ms);
    chain_config.chain_id = cfg.common.chain.clone();
    chain_config.genesis_key = cfg.common.key_pair.clone();
    let chain = CertifiedTestChain::start(chain_config).expect("original signed fixture genesis");
    cfg.genesis.expected_hash = chain.genesis().hash();
    cfg.genesis.public_key = cfg.common.key_pair.public_key().clone();
    let (kiso, kiso_child) = KisoHandle::start(cfg.clone());
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(1).0;
    let queue = Arc::new(Queue::from_config(
        iroha_config::parameters::actual::Queue::default(),
        events.clone(),
    ));
    let (peers_tx, peers_rx) = tokio::sync::watch::channel(<_>::default());
    let local_peer_id = chain.validators()[0].0.clone();
    let metrics = Arc::new(Metrics::default());
    let (telemetry, telemetry_child) = core_telemetry::start(
        Arc::clone(&metrics),
        chain.state().clone(),
        chain.kura().clone(),
        queue.clone(),
        (peers_rx.clone(), local_peer_id.clone()),
        iroha_primitives::time::TimeSource::new_system(),
        true,
    )
    .expect("benchmark telemetry resource registration");
    let telemetry = MaybeTelemetry::from_profile(Some(telemetry), TelemetryProfile::Full);
    let torii = Torii::new_with_handle(
        cfg.common.chain.clone(),
        chain.network_id(),
        kiso,
        cfg.torii.clone(),
        queue,
        events,
        LiveQueryStore::start_test(),
        chain.kura().clone(),
        chain.state().clone(),
        cfg.common.key_pair.clone(),
        OnlinePeersProvider::new(peers_rx),
        None,
        test_utils::with_private_settlement_test_signers(
            ToriiRuntimeDeps::new(build_identity_test_fixture::build_identity(), telemetry),
            &test_utils::private_settlement_test_node_key(),
        ),
    )
    .expect("valid Torii benchmark fixture")
    .with_local_peer_id(local_peer_id);
    Fixture {
        torii: Some(torii),
        metrics,
        _chain: chain,
        _data_dir: data_dir,
        _kiso_child: kiso_child,
        _telemetry_child: telemetry_child,
        _peers: peers_tx,
    }
}

/// The complete router served in process, with the owners it borrows from.
struct InProcess {
    router: Router,
    runtime: TestApiRouterRuntime,
    _torii: Torii,
    _fixture: Fixture,
}

fn build_in_process() -> InProcess {
    let mut fixture = build_fixture(None);
    let torii = fixture.torii.take().expect("fixture owns Torii");
    let runtime = torii
        .api_router_for_tests()
        .expect("benchmark Torii router initializes");
    InProcess {
        router: runtime.router(),
        runtime,
        _torii: torii,
        _fixture: fixture,
    }
}

/// Send one request in process and return its status and collected body length.
async fn send_in_process(router: Router, probe: &Probe) -> (u16, usize) {
    let response = router
        .oneshot(in_process_request(probe))
        .await
        .expect("router is infallible");
    let status = response.status().as_u16();
    if probe.name == "pipeline_miss" {
        assert_eq!(status, 404, "expected a local transaction status miss");
    }
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect probe response")
        .to_bytes();
    (status, body.len())
}

fn worker_threads() -> usize {
    env_usize("TORII_HTTP_STACK_THREADS", 8).max(1)
}

fn multi_thread_runtime(threads: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(threads)
        .build()
        .expect("tokio runtime")
}

fn run_criterion() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let in_process = runtime.block_on(async { build_in_process() });
    let mut criterion = Criterion::default().configure_from_args();
    {
        let mut group = criterion.benchmark_group("torii_http_stack_in_process");
        for probe in selected_probes(LOAD_PROBES) {
            let router = in_process.router.clone();
            let (expected_status, _) = runtime.block_on(send_in_process(router.clone(), &probe));
            group.bench_function(probe.name, |bencher| {
                bencher.iter(|| {
                    let (status, length) =
                        runtime.block_on(send_in_process(router.clone(), &probe));
                    assert_eq!(status, expected_status, "probe status changed under load");
                    std::hint::black_box(length)
                });
            });
        }
        group.finish();
    }
    criterion.final_summary();
    runtime.block_on(in_process.runtime.shutdown());
}

/// Sequential in-process requests on the calling task until `deadline`; returns the
/// requests sent and how many of them did not answer `expected_status` (a route with
/// its own admission bound, such as `/status`, sheds part of a parallel load).
async fn in_process_worker(
    router: Router,
    probe: Probe,
    expected_status: u16,
    deadline: Instant,
) -> (u64, u64) {
    let mut requests = 0_u64;
    let mut unexpected = 0_u64;
    while Instant::now() < deadline {
        // Check the clock once per small batch so it does not dominate cheap handlers.
        for _ in 0..16 {
            let (status, _) = send_in_process(router.clone(), &probe).await;
            unexpected += u64::from(status != expected_status);
            requests += 1;
        }
    }
    (requests, unexpected)
}

/// One measured phase: `requests` answered, `unexpected` of them with another status
/// than the probe's, and what the whole process consumed meanwhile.
struct Phase {
    concurrency: usize,
    requests: u64,
    unexpected: u64,
    wall: Duration,
    used: Counters,
}

fn report_phase(mode: &str, probe: &Probe, status: u16, phase: &Phase) {
    let requests_f = phase.requests as f64;
    eprintln!(
        "torii_http_stack mode={mode} probe={} status={status} concurrency={} requests={} unexpected_status={} wall_ms={:.1} throughput_per_sec={:.0} wall_us_per_request={:.3} cpu_us_per_request={:.3} instructions_per_request={:.0} cycles_per_request={:.0}",
        probe.name,
        phase.concurrency,
        phase.requests,
        phase.unexpected,
        phase.wall.as_secs_f64() * 1e3,
        requests_f / phase.wall.as_secs_f64(),
        phase.wall.as_secs_f64() * 1e6 / requests_f,
        phase.used.cpu.as_secs_f64() * 1e6 / requests_f,
        phase.used.instructions as f64 / requests_f,
        phase.used.cycles as f64 / requests_f,
    );
}

fn run_profile() {
    const ALLOCATION_SAMPLE_REQUESTS: u64 = 2_000;
    let threads = worker_threads();
    let tasks = env_usize("TORII_HTTP_STACK_CONNECTIONS", 32).max(1);
    let runtime = multi_thread_runtime(threads);
    let in_process = runtime.block_on(async { build_in_process() });
    let duration = measured_duration();
    for probe in selected_probes(LOAD_PROBES) {
        let router = in_process.router.clone();
        let (status, body_length) = runtime.block_on(send_in_process(router.clone(), &probe));
        // Warm caches, lazily registered metric children and rate-limit buckets.
        runtime.block_on(async {
            for _ in 0..2_000 {
                send_in_process(router.clone(), &probe).await;
            }
        });
        // Allocation pass: one task, counters enabled only around the requests.
        let (allocations, bytes) = runtime.block_on(async {
            let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
            let bytes_before = ALLOCATED_BYTES.load(Ordering::Relaxed);
            COUNT_ALLOCATIONS.store(true, Ordering::Relaxed);
            for _ in 0..ALLOCATION_SAMPLE_REQUESTS {
                send_in_process(router.clone(), &probe).await;
            }
            COUNT_ALLOCATIONS.store(false, Ordering::Relaxed);
            (
                ALLOCATIONS.load(Ordering::Relaxed) - allocations_before,
                ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes_before,
            )
        });
        eprintln!(
            "torii_http_stack mode=allocations probe={} status={status} body_bytes={body_length} allocations_per_request={:.1} allocated_bytes_per_request={:.0}",
            probe.name,
            allocations as f64 / ALLOCATION_SAMPLE_REQUESTS as f64,
            bytes as f64 / ALLOCATION_SAMPLE_REQUESTS as f64,
        );
        for concurrency in [1, tasks] {
            let before = Counters::now();
            let started = Instant::now();
            let deadline = started + duration;
            let (requests, unexpected) = runtime.block_on(async {
                let workers: Vec<_> = (0..concurrency)
                    .map(|_| {
                        tokio::spawn(in_process_worker(router.clone(), probe, status, deadline))
                    })
                    .collect();
                let (mut requests, mut unexpected) = (0_u64, 0_u64);
                for worker in workers {
                    let (sent, other) = worker.await.expect("in-process worker");
                    requests += sent;
                    unexpected += other;
                }
                (requests, unexpected)
            });
            let phase = Phase {
                concurrency,
                requests,
                unexpected,
                wall: started.elapsed(),
                used: Counters::now().since(before),
            };
            assert!(
                concurrency > 1 || unexpected == 0,
                "a sequential probe must keep its status"
            );
            report_phase("in_process", &probe, status, &phase);
        }
    }
    runtime.block_on(in_process.runtime.shutdown());
}

/// How the body of one HTTP/1.1 response is delimited.
enum BodyFraming {
    /// `content-length` bytes follow the head.
    Length(usize),
    /// `transfer-encoding: chunked` (a body without an exact size).
    Chunked,
}

/// Status line code and body framing of one HTTP/1.1 response head.
fn parse_response_head(head: &[u8]) -> (u16, BodyFraming) {
    let text = std::str::from_utf8(head).expect("response head is ASCII");
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .expect("response status line");
    let mut framing = None;
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        if name.eq_ignore_ascii_case("content-length") {
            let length = value.trim().parse().expect("numeric content-length");
            framing = Some(BodyFraming::Length(length));
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.trim().eq_ignore_ascii_case("chunked")
        {
            framing = Some(BodyFraming::Chunked);
        }
    }
    (
        status,
        framing.expect("benchmark responses carry content-length or chunked framing"),
    )
}

/// Length of the complete chunked body at the start of `body`, or `None` while more
/// bytes are needed. The server sends no trailers.
fn complete_chunked_length(body: &[u8]) -> Option<usize> {
    let mut offset = 0;
    loop {
        let line_end = offset + body[offset..].windows(2).position(|pair| pair == b"\r\n")?;
        let size_text = std::str::from_utf8(&body[offset..line_end]).expect("ASCII chunk size");
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16).expect("hexadecimal chunk size");
        // The chunk data and its CRLF; for the last chunk, the CRLF that ends the body.
        let end = line_end + 2 + size + 2;
        if body.len() < end {
            return None;
        }
        if size == 0 {
            return Some(end);
        }
        offset = end;
    }
}

/// Read exactly one response from `stream`, reusing `buffer`; returns the status and the
/// body length on the wire.
async fn read_socket_response(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> (u16, usize) {
    buffer.clear();
    let (status, head_length, framing) = loop {
        let read = stream.read_buf(buffer).await.expect("read response");
        assert!(read > 0, "server closed the benchmark connection");
        // Only the last three previous bytes can start a delimiter spanning reads.
        let start = (buffer.len() - read).saturating_sub(3);
        if let Some(offset) = buffer[start..]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            let position = start + offset;
            let (status, framing) = parse_response_head(&buffer[..position]);
            break (status, position + 4, framing);
        }
    };
    let body_length = match framing {
        BodyFraming::Length(length) => {
            while buffer.len() < head_length + length {
                let read = stream.read_buf(buffer).await.expect("read response body");
                assert!(read > 0, "server closed the benchmark connection mid-body");
            }
            length
        }
        BodyFraming::Chunked => loop {
            if let Some(length) = complete_chunked_length(&buffer[head_length..]) {
                break length;
            }
            let read = stream.read_buf(buffer).await.expect("read response body");
            assert!(read > 0, "server closed the benchmark connection mid-body");
        },
    };
    assert_eq!(
        buffer.len(),
        head_length + body_length,
        "unexpected bytes after one response"
    );
    (status, body_length)
}

async fn connect(address: SocketAddr, nodelay: bool) -> TcpStream {
    let stream = TcpStream::connect(address)
        .await
        .expect("connect to benchmark Torii");
    stream.set_nodelay(nodelay).expect("configure TCP_NODELAY");
    stream
}

/// Keep the stream and receive buffer from warmup. Count rejected requests without
/// mixing their latencies into the distribution for the expected response.
async fn socket_worker(
    mut stream: TcpStream,
    mut buffer: Vec<u8>,
    request: Arc<Vec<u8>>,
    expected_status: u16,
    deadline: Instant,
) -> (Vec<Duration>, BTreeMap<(u16, &'static str), u64>) {
    let mut latencies = Vec::with_capacity(1 << 16);
    let mut unexpected = BTreeMap::new();
    loop {
        let started = Instant::now();
        stream.write_all(&request).await.expect("write request");
        let (status, length) = read_socket_response(&mut stream, &mut buffer).await;
        let finished = Instant::now();
        if status == expected_status {
            latencies.push(finished.duration_since(started));
        } else {
            // Decode only refusals. A deadline and a busy State have different
            // causes, even though they share an HTTP status.
            let reason = if status == 503 {
                norito::json::from_slice::<iroha_torii_shared::ErrorEnvelope>(
                    &buffer[buffer.len() - length..],
                )
                .ok()
                .and_then(|error| StatusFailureReason::from_code(error.code()))
                .map_or("other", StatusFailureReason::code)
            } else {
                "other"
            };
            *unexpected.entry((status, reason)).or_default() += 1;
        }
        if finished >= deadline {
            break;
        }
    }
    (latencies, unexpected)
}

/// Pause after each socket phase so closed connections release their admission permits.
const PHASE_SETTLE: Duration = Duration::from_millis(300);
/// Requests sent by the connection-per-request phase; bounded to stay clear of
/// ephemeral-port exhaustion from `TIME_WAIT` sockets.
const NEW_CONNECTION_REQUESTS: usize = 2_000;
/// Concurrent connect/request/close loops in the connection-per-request phase.
const NEW_CONNECTION_CONCURRENCY: usize = 4;

/// Measure liveness on its own connection during sustained scrapes. Keep the
/// total number of sockets within the configured phase size.
async fn liveness_during_scrapes(
    address: SocketAddr,
    nodelay: bool,
    connections: usize,
    duration: Duration,
    metrics_request: &Arc<Vec<u8>>,
    metrics: &Metrics,
) {
    let livez = Arc::new(socket_request(&get("livez", "/livez", true)));
    let mut clients = Vec::with_capacity(connections);
    for index in 0..connections {
        let request = Arc::clone(if index == 0 { &livez } else { metrics_request });
        let mut stream = connect(address, nodelay).await;
        let mut buffer = Vec::with_capacity(64 * 1024);
        stream.write_all(&request).await.expect("warm mixed socket");
        assert_eq!(read_socket_response(&mut stream, &mut buffer).await.0, 200);
        clients.push((stream, buffer, request));
    }
    let window = attribution::Window::start(&metrics.torii_http_request_duration_seconds, "/livez");
    let start = Instant::now();
    let deadline = start + duration;
    let mut workers: Vec<_> = clients
        .into_iter()
        .map(|(stream, buffer, request)| {
            tokio::spawn(socket_worker(stream, buffer, request, 200, deadline))
        })
        .collect();
    let (mut latencies, unexpected) = workers.swap_remove(0).await.expect("liveness client");
    let elapsed = start.elapsed();
    assert!(
        unexpected.is_empty(),
        "liveness failed while scraping metrics: {unexpected:?}"
    );
    let mut scrapes = 0;
    for worker in workers {
        let (samples, rejected) = worker.await.expect("metrics client");
        assert!(
            rejected.is_empty(),
            "unexpected scrape response: {rejected:?}"
        );
        scrapes += samples.len();
    }
    let summary = summarize_profile(&mut latencies, 1, 1, elapsed);
    eprintln!(
        "torii_http_stack mode=mixed_latency probe=livez concurrency={connections} requests={} scrapes={scrapes} p50_us={:.1} p95_us={:.1} p99_us={:.1} p999_us={} max_us={:.1}",
        latencies.len(),
        summary.p50_us,
        summary.p95_us,
        summary.p99_us,
        p999_label(summary.p999_us),
        summary.max_us,
    );
    window.report("mixed", "livez", connections, &latencies, 0);
}

/// Connection setup cost: every request opens a fresh TCP connection, so the accept
/// loop, listener admission, per-connection task and HTTP/1 state are all paid each time.
fn run_new_connection_phase(
    client_runtime: &tokio::runtime::Runtime,
    address: SocketAddr,
    nodelay: bool,
    request: &Arc<Vec<u8>>,
    expected_status: u16,
) {
    let per_worker = NEW_CONNECTION_REQUESTS / NEW_CONNECTION_CONCURRENCY;
    let before = Counters::now();
    let started = Instant::now();
    let mut latencies = client_runtime.block_on(async {
        let workers: Vec<_> = (0..NEW_CONNECTION_CONCURRENCY)
            .map(|_| {
                let request = Arc::clone(request);
                tokio::spawn(async move {
                    let mut buffer = Vec::with_capacity(4 * 1024);
                    let mut latencies = Vec::with_capacity(per_worker);
                    for _ in 0..per_worker {
                        let begun = Instant::now();
                        let mut stream = connect(address, nodelay).await;
                        stream.write_all(&request).await.expect("write request");
                        let (status, _) = read_socket_response(&mut stream, &mut buffer).await;
                        assert_eq!(status, expected_status, "probe status changed under load");
                        drop(stream);
                        latencies.push(begun.elapsed());
                    }
                    latencies
                })
            })
            .collect();
        let mut latencies = Vec::new();
        for worker in workers {
            latencies.extend(worker.await.expect("new-connection worker"));
        }
        latencies
    });
    let wall = started.elapsed();
    let phase = Phase {
        concurrency: NEW_CONNECTION_CONCURRENCY,
        requests: u64::try_from(latencies.len()).expect("sample count fits"),
        unexpected: 0,
        wall,
        used: Counters::now().since(before),
    };
    let probe = Probe {
        name: "livez_new_connection",
        ..LOAD_PROBES[0]
    };
    report_phase("socket_new_connection", &probe, expected_status, &phase);
    let summary = summarize_profile(&mut latencies, 0, NEW_CONNECTION_CONCURRENCY, wall);
    eprintln!(
        "torii_http_stack mode=socket_new_connection_latency probe=livez_new_connection avg_us={:.1} p50_us={:.1} p95_us={:.1} p99_us={:.1} p999_us={} max_us={:.1}",
        summary.avg_us,
        summary.p50_us,
        summary.p95_us,
        summary.p99_us,
        p999_label(summary.p999_us),
        summary.max_us,
    );
    std::thread::sleep(PHASE_SETTLE);
}

fn run_socket(mcp_mode: bool) {
    let duration = measured_duration();
    let probes = if mcp_mode {
        Vec::new()
    } else {
        let probes = selected_probes(LOAD_PROBES);
        assert!(!probes.is_empty(), "no matching TORII_HTTP_STACK_PROBES");
        probes
    };
    let threads = worker_threads();
    let connections = env_usize("TORII_HTTP_STACK_CONNECTIONS", 32).max(1);
    let nodelay = env_usize("TORII_HTTP_STACK_CLIENT_NODELAY", 1) != 0;
    let server_runtime = multi_thread_runtime(threads);
    let client_runtime = multi_thread_runtime(4);
    let listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("bind benchmark listener");
    let address = listener.local_addr().expect("benchmark listener address");
    let mut fixture = server_runtime.block_on(async { build_fixture(Some(address)) });
    let torii = fixture.torii.take().expect("fixture owns Torii");
    let shutdown = ShutdownSignal::new();
    let server = server_runtime.spawn({
        let shutdown = shutdown.clone();
        async move { Box::pin(torii.start(shutdown, Some(listener))).await }
    });
    if mcp_mode {
        client_runtime.block_on(mcp::run_socket(address));
    }
    let measure_interference = connections > 1 && probes.iter().any(|probe| probe.name == "livez");
    for probe in probes {
        let request = Arc::new(socket_request(&probe));
        // A transient admission failure must never become the expected response.
        let status = match probe.name {
            "livez" | "health" | "api_version" | "status" | "status_weighted" | "metrics" => 200,
            "pipeline_miss" | "not_found" => 404,
            name => panic!("missing expected HTTP status for {name}"),
        };
        for (phase_index, concurrency) in [1, connections].into_iter().enumerate() {
            // Warm shared caches on the first stream and exercise every subsequent
            // connection once before starting the common deadline. Prepare them on
            // the caller so a failed connection cannot strand workers at a barrier.
            let warmups = if phase_index == 0 { 500 } else { 1 };
            let mut sockets = Vec::with_capacity(concurrency);
            let mut body_length = None;
            let mut busy_warmups = 0;
            let mut expired_warmups = 0;
            client_runtime.block_on(async {
                for _ in 0..concurrency {
                    let mut stream = connect(address, nodelay).await;
                    let mut buffer = Vec::with_capacity(64 * 1024);
                    for _ in 0..warmups {
                        stream.write_all(&request).await.expect("write request");
                        let (actual, length) = read_socket_response(&mut stream, &mut buffer).await;
                        let body = &buffer[buffer.len() - length..];
                        // Never infer a healthy status from a transient refusal.
                        if matches!(probe.name, "status" | "status_weighted") && actual == 503 {
                            let error: iroha_torii_shared::ErrorEnvelope =
                                norito::json::from_slice(body).expect("JSON status refusal");
                            match StatusFailureReason::from_code(error.code()) {
                                Some(StatusFailureReason::StateBusy) => busy_warmups += 1,
                                Some(StatusFailureReason::DeadlineElapsed) => expired_warmups += 1,
                                _ => panic!("unexpected status refusal: {}", error.code()),
                            }
                            continue;
                        }
                        assert_eq!(
                            actual,
                            status,
                            "unexpected {} warmup status, body = {}",
                            probe.name,
                            String::from_utf8_lossy(body)
                        );
                        body_length = Some(length);
                    }
                    // An unmounted route also returns 404. Validate the typed error
                    // once outside the timed loop so it cannot pass for a lookup.
                    if phase_index == 0 && probe.name == "pipeline_miss" {
                        let error: iroha_torii_shared::ErrorEnvelope = norito::json::from_slice(
                            &buffer[buffer.len() - body_length.unwrap()..],
                        )
                        .expect("JSON transaction status error");
                        assert_eq!(
                            error.code(),
                            iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE
                        );
                    }
                    sockets.push((stream, buffer));
                }
            });
            if busy_warmups != 0 || expired_warmups != 0 {
                eprintln!(
                    "torii_http_stack mode=warmup probe={} concurrency={concurrency} requests={} status_state_busy={busy_warmups} status_deadline_elapsed={expired_warmups}",
                    probe.name,
                    warmups * concurrency,
                );
            }
            let body_length = body_length.expect("no successful warmup responses");
            let window = matches!(probe.path, "/livez" | "/status" | "/metrics").then(|| {
                attribution::Window::start(
                    &fixture.metrics.torii_http_request_duration_seconds,
                    probe.path,
                )
            });
            let before = Counters::now();
            let started = Instant::now();
            let deadline = started + duration;
            let (mut latencies, refusals) = client_runtime.block_on(async {
                let workers: Vec<_> = sockets
                    .into_iter()
                    .map(|(stream, buffer)| {
                        tokio::spawn(socket_worker(
                            stream,
                            buffer,
                            Arc::clone(&request),
                            status,
                            deadline,
                        ))
                    })
                    .collect();
                let mut latencies = Vec::new();
                let mut unexpected = BTreeMap::new();
                for worker in workers {
                    let (measured, other) = worker.await.expect("socket worker");
                    latencies.extend(measured);
                    for (reason, count) in other {
                        *unexpected.entry(reason).or_insert(0_u64) += count;
                    }
                }
                (latencies, unexpected)
            });
            let wall = started.elapsed();
            let unexpected = refusals.values().sum::<u64>();
            let phase = Phase {
                concurrency,
                requests: u64::try_from(latencies.len()).expect("sample count fits") + unexpected,
                unexpected,
                wall,
                used: Counters::now().since(before),
            };
            report_phase("socket", &probe, status, &phase);
            for ((actual, reason), count) in refusals {
                eprintln!(
                    "torii_http_stack mode=refusal probe={} concurrency={concurrency} status={actual} reason={reason} count={count}",
                    probe.name,
                );
            }
            assert!(
                !latencies.is_empty(),
                "no {} responses with HTTP status {status} at concurrency {concurrency}",
                probe.name
            );
            let summary =
                summarize_profile(&mut latencies, warmups * concurrency, concurrency, wall);
            eprintln!(
                "torii_http_stack mode=socket_latency probe={} body_bytes={body_length} concurrency={concurrency} avg_us={:.1} p50_us={:.1} p95_us={:.1} p99_us={:.1} p999_us={} max_us={:.1}",
                probe.name,
                summary.avg_us,
                summary.p50_us,
                summary.p95_us,
                summary.p99_us,
                p999_label(summary.p999_us),
                summary.max_us,
            );
            if let Some(window) = window {
                window.report("socket", probe.name, concurrency, &latencies, unexpected);
            }
            // Let the listener retire the closed connections so the next phase stays
            // inside the default per-IP connection admission bound.
            std::thread::sleep(PHASE_SETTLE);
        }
        if probe.name == "livez" {
            run_new_connection_phase(&client_runtime, address, nodelay, &request, status);
        } else if measure_interference && probe.name == "metrics" {
            client_runtime.block_on(liveness_during_scrapes(
                address,
                nodelay,
                connections,
                duration,
                &request,
                &fixture.metrics,
            ));
            std::thread::sleep(PHASE_SETTLE);
        }
    }
    shutdown.send();
    server_runtime
        .block_on(server)
        .expect("Torii server task joins")
        .expect("Torii server stops cleanly");
    drop(fixture);
}

fn run_dump() {
    let runtime = multi_thread_runtime(2);
    let in_process = runtime.block_on(async { build_in_process() });
    for probe in selected_probes(DUMP_PROBES) {
        let supplied_request_id = probe
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("x-request-id"));
        let response = runtime
            .block_on(
                in_process
                    .router
                    .clone()
                    .oneshot(in_process_request(&probe)),
            )
            .expect("router is infallible");
        let (parts, body) = response.into_parts();
        let body = runtime
            .block_on(body.collect())
            .expect("collect probe response")
            .to_bytes();
        let mut headers: Vec<String> = parts
            .headers
            .iter()
            .map(|(name, value)| {
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                if name.as_str() == "x-request-id" && !supplied_request_id {
                    format!("{name}: <generated, {} bytes>", value.len())
                } else if name.as_str() == "content-length" && !probe.stable_body {
                    format!("{name}: <varies>")
                } else {
                    format!("{name}: {value}")
                }
            })
            .collect();
        headers.sort();
        println!("== {} {} {}", probe.name, probe.method, probe.path);
        println!("status: {}", parts.status.as_u16());
        for header in headers {
            println!("{header}");
        }
        if probe.stable_body {
            println!(
                "body: {} bytes blake3={} text={:?}",
                body.len(),
                blake3::hash(&body).to_hex(),
                String::from_utf8_lossy(&body[..body.len().min(240)]),
            );
        } else {
            println!("body: <varies>");
        }
    }
    runtime.block_on(in_process.runtime.shutdown());
}

/// Entry point for the benchmark binary.
fn main() {
    match std::env::var("TORII_HTTP_STACK_MODE").as_deref() {
        Ok("profile") => run_profile(),
        Ok("mcp") => mcp::run(),
        Ok("socket") => run_socket(false),
        Ok("mcp_socket") => run_socket(true),
        Ok("dump") => run_dump(),
        Ok("criterion") | Err(_) => run_criterion(),
        Ok(other) => panic!("unknown TORII_HTTP_STACK_MODE `{other}`"),
    }
}
