//! Criterion benchmarks for Torii streaming fan-out.
//!
//! The fixture is a certified test chain with blocks of real signed
//! transactions and the events their commits published. The benchmarks then
//! measure what one committed block costs per subscriber:
//!
//! - `stream_blocks/live_fanout/N`: `N` block-stream WebSocket subscribers on
//!   loopback sockets wait at the tip; every iteration commits one block of
//!   signed transactions and ends when the last subscriber has its frame.
//!   `stream_blocks/live_commit_only` is the same commit without subscribers,
//!   and `stream_blocks/catchup` streams the fixture chain to one client.
//! - `stream_events/ws_fanout/N`: `N` event-stream WebSocket subscribers with
//!   a mix of filters receive the events of a burst of committed blocks; the
//!   measured time ends when the last subscriber has its last frame.
//! - `stream_events/sse_fanout/N`: the same burst through `N` SSE responses,
//!   consumed in process; `stream_events/sse_scoped_fanout/N` gives every
//!   SSE reader the production data space scope resolution of a global reader.
//! - `stream_events/scope_per_block`: the data space scope resolution one
//!   event subscriber performs per block.
//! - `stream_webhook/ingest_*`: the webhook ingest worker's cost per burst.
//! - `stream_encode/*`: the Norito frame encodes the streams perform.
//!
//! Besides Criterion's wall-clock estimate every socket benchmark prints one
//! `stream_fanout usage` line with process CPU time and allocations per
//! iteration (client side included; it is identical between builds). The
//! live block rounds also print the delay from the end of the commit until
//! the last subscriber has its frame.
//!
//! Run:
//! `cargo bench -p iroha_torii --features app_api,bench --bench stream_fanout`
//!
//! `STREAM_BENCH_SUBSCRIBERS=1,64` overrides the subscriber counts.
//!
//! `STREAM_BENCH_MODE` replaces the Criterion run after the fixture is built:
//! - `webhook_profile`: fixed work through the webhook ingest entry point
//!   (`STREAM_BENCH_WEBHOOK_ROUNDS` bursts, default 200, after a tenth as many
//!   warm-up bursts), reported per event with process CPU time, retired
//!   instructions and cycles (macOS) and allocations, without registrations
//!   and with one registration whose filter takes no fixture event.
//! - `webhook_dump`: the deliveries one burst queues for one unfiltered and one
//!   non-matching registration, printed without the per-run delivery id,
//!   registration generation and attempt time, for byte comparison of two
//!   builds.
#![cfg(feature = "app_api")]
// The counting allocator and the `getrusage`/`setrlimit` probes need `unsafe`.
#![allow(unsafe_code)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    net::SocketAddr,
    num::NonZeroU64,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{Router, extract::ws::WebSocketUpgrade, routing::get};
use criterion::{BenchmarkId, Criterion};
use http_body_util::BodyExt as _;
use iroha_core::{
    EventsSender,
    kura::Kura,
    state::{State, World},
    sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Level, Registrable as _,
    account::{Account, AccountId},
    block::stream::{BlockMessageSend, BlockSubscriptionRequest},
    events::{
        pipeline::{BlockEventFilter, PipelineEventBox, TransactionEvent, TransactionEventFilter},
        prelude::*,
    },
    isi::{InstructionBox, Log, SetKeyValue},
    prelude::Json,
    transaction::SignedTransaction,
};
use iroha_sumeragi::types::ControlWitness;
use iroha_torii::stream_bench_support;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
};

/// Accounts in the fixture genesis; a block recipe signs with the first
/// `Recipe::accounts` of them.
const ACCOUNTS: usize = 64;
/// Loaded blocks committed after genesis.
const LOADED_BLOCKS: usize = 12;
/// Blocks whose events form one event burst.
const BURST_BLOCKS: usize = 2;
/// Capacity of the event channel, as the node's default `events_buffer_capacity`.
const EVENTS_CAPACITY: usize = 10_000;
/// WebSocket message timeout, as the node's default.
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a benchmark round may take before it is reported as stuck.
const ROUND_TIMEOUT: Duration = Duration::from_secs(120);

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

/// System allocator that counts allocations for the usage lines.
struct CountingAllocator;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

// SAFETY: every operation forwards its exact pointer and layout to `System`;
// the counters are plain atomics and never allocate.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc` for `layout`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed` for `layout`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` and `layout` come from this allocator's `System` allocation.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        // SAFETY: `pointer` and `layout` come from this allocator's `System` allocation.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

/// User plus system CPU time consumed by this process so far.
fn process_cpu_time() -> Duration {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `getrusage` writes one `rusage` through the valid pointer.
    let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    assert_eq!(status, 0, "getrusage");
    // SAFETY: a successful `getrusage` initialized the value.
    let usage = unsafe { usage.assume_init() };
    let time = |value: libc::timeval| {
        Duration::new(
            u64::try_from(value.tv_sec).unwrap_or(0),
            u32::try_from(value.tv_usec).unwrap_or(0) * 1_000,
        )
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}

/// Let the benchmark hold a thousand sockets.
fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes one `rlimit` through the valid pointer.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
        return;
    }
    let wanted = 16_384.min(limit.rlim_max);
    if limit.rlim_cur < wanted {
        limit.rlim_cur = wanted;
        // SAFETY: `setrlimit` reads one valid `rlimit`; failure leaves the limit unchanged.
        let _ = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
    }
}

/// Wall time, CPU time and allocations accumulated over measured rounds.
#[derive(Default)]
struct Usage {
    rounds: u64,
    wall: Duration,
    /// Part of `wall` after the measured work's own trigger returned.
    after_trigger: Duration,
    cpu: Duration,
    allocations: u64,
    allocated_bytes: u64,
}

impl Usage {
    fn report(&self, name: &str) {
        if self.rounds == 0 {
            return;
        }
        let rounds = u32::try_from(self.rounds).unwrap_or(u32::MAX);
        eprintln!(
            "stream_fanout usage {name}: rounds={} wall/round={:?} after_trigger/round={:?} cpu/round={:?} allocations/round={} allocated_bytes/round={}",
            self.rounds,
            self.wall / rounds,
            self.after_trigger / rounds,
            self.cpu / rounds,
            self.allocations / self.rounds,
            self.allocated_bytes / self.rounds,
        );
    }
}

/// One measured round.
struct Probe {
    started: Instant,
    cpu: Duration,
    allocations: u64,
    allocated_bytes: u64,
}

impl Probe {
    fn start() -> Self {
        Self {
            cpu: process_cpu_time(),
            allocations: ALLOCATIONS.load(Ordering::Relaxed),
            allocated_bytes: ALLOCATED_BYTES.load(Ordering::Relaxed),
            started: Instant::now(),
        }
    }

    fn stop(self, usage: &mut Usage, triggered: Instant) -> Duration {
        let wall = self.started.elapsed();
        usage.rounds += 1;
        usage.wall += wall;
        usage.after_trigger += triggered.elapsed();
        usage.cpu += process_cpu_time().saturating_sub(self.cpu);
        usage.allocations += ALLOCATIONS.load(Ordering::Relaxed) - self.allocations;
        usage.allocated_bytes += ALLOCATED_BYTES.load(Ordering::Relaxed) - self.allocated_bytes;
        wall
    }
}

/// How the transactions of one fixture block are made.
#[derive(Clone, Copy, Debug)]
struct Recipe {
    /// Signed transactions in the block.
    transactions: usize,
    /// Accounts signing the block's transactions in rotation.
    accounts: usize,
    /// Whether every second transaction writes account metadata instead of logging.
    metadata: bool,
    /// Milliseconds between the committed tip's time and the transactions' creation time.
    created_after_tip_ms: u64,
}

const fn recipe(transactions: usize, metadata: bool, created_after_tip_ms: u64) -> Recipe {
    Recipe {
        transactions,
        accounts: 8,
        metadata,
        created_after_tip_ms,
    }
}

/// Block recipes tried in order; the first the chain executes is used. Set
/// `STREAM_BENCH_LOG` to see why the chain refuses one.
const RECIPES: [Recipe; 9] = [
    recipe(64, true, 1),
    recipe(64, true, 0),
    recipe(64, false, 0),
    recipe(16, true, 0),
    recipe(16, false, 0),
    recipe(4, false, 0),
    recipe(2, false, 0),
    recipe(1, true, 0),
    recipe(1, false, 0),
];

/// The chain every benchmark streams from.
struct Fixture {
    /// Owns the executor that keeps `state` and `kura` live.
    chain: CertifiedTestChain,
    keys: Vec<KeyPair>,
    kura: Arc<Kura>,
    state: Arc<State>,
    /// Committed height once the fixture blocks are loaded.
    loaded_tip: u64,
    /// Blocks committed so far after genesis.
    committed_blocks: u64,
    /// How fixture blocks are made.
    recipe: Recipe,
    /// Events published by each loaded block, in publication order.
    block_events: Vec<Vec<EventBox>>,
}

impl Fixture {
    fn build() -> Self {
        let keys: Vec<KeyPair> = (0..ACCOUNTS)
            .map(|index| {
                KeyPair::from_seed(
                    vec![0x40 + u8::try_from(index).expect("few accounts"); 32],
                    Algorithm::Ed25519,
                )
            })
            .collect();
        let accounts = keys.iter().map(|key| {
            let id = AccountId::new(key.public_key().clone());
            Account::new(id.clone()).build(&id)
        });
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(
            World::with([], accounts, []),
            1_710_000_000_000,
        ))
        .expect("stream benchmark genesis");
        chain.take_events().expect("genesis events");
        let mut fixture = Self {
            kura: Arc::clone(chain.kura()),
            state: Arc::clone(chain.state()),
            loaded_tip: 0,
            committed_blocks: 0,
            recipe: RECIPES[0],
            block_events: Vec::with_capacity(LOADED_BLOCKS),
            keys,
            chain,
        };
        let mut applied = None;
        let mut refusals = Vec::new();
        for recipe in RECIPES {
            fixture.recipe = recipe;
            match fixture.try_commit(fixture.sign_block()) {
                Ok(count) => {
                    applied = Some(count);
                    break;
                }
                Err(error) => {
                    refusals.push(format!("{recipe:?}: {error}"));
                    // A refused proposal may publish its rejection notice.
                    fixture.chain.take_events().expect("refusal events");
                }
            }
        }
        for refusal in &refusals {
            eprintln!("stream_fanout fixture: refused block recipe {refusal}");
        }
        let mut applied = applied.expect("one fixture block recipe executes");
        eprintln!("stream_fanout fixture: block recipe {:?}", fixture.recipe);
        let events = fixture.chain.take_events().expect("block events");
        fixture.block_events.push(events);
        for _ in 1..LOADED_BLOCKS {
            let transactions = fixture.sign_block();
            applied += fixture.commit(transactions);
            let events = fixture.chain.take_events().expect("block events");
            fixture.block_events.push(events);
        }
        fixture.loaded_tip = fixture.chain.height();
        fixture.describe(applied);
        fixture
    }

    /// Sign the transactions of the next block after the committed tip, as
    /// the recipe says: logs, or half logs and half account metadata writes.
    fn sign_block(&self) -> Vec<SignedTransaction> {
        let block = self.committed_blocks;
        let created_ms = self
            .chain
            .committed(self.chain.height())
            .block()
            .header()
            .creation_time_ms
            + self.recipe.created_after_tip_ms;
        (0..self.recipe.transactions)
            .map(|index| {
                let key = &self.keys[index % self.recipe.accounts];
                let author = AccountId::new(key.public_key().clone());
                let instruction: InstructionBox = if !self.recipe.metadata || index % 2 == 0 {
                    Log::new(Level::INFO, format!("stream benchmark {block}/{index}")).into()
                } else {
                    SetKeyValue::account(
                        author,
                        format!("stream_bench_{index}")
                            .parse()
                            .expect("metadata key"),
                        Json::new(format!("block {block}")),
                    )
                    .into()
                };
                self.chain.sign(key, [instruction], created_ms)
            })
            .collect()
    }

    /// Commit one block and return how many of its transactions applied.
    fn commit(&mut self, transactions: Vec<SignedTransaction>) -> usize {
        self.try_commit(transactions)
            .unwrap_or_else(|error| panic!("fixture block executes: {error}"))
    }

    /// Execute, certify and publish one block of `transactions`, returning how
    /// many of them applied; a refused block leaves the chain unchanged.
    fn try_commit(&mut self, transactions: Vec<SignedTransaction>) -> Result<usize, String> {
        let submitted = u32::try_from(transactions.len()).expect("few transactions");
        let proposal = self.chain.proposal(None, transactions);
        let committed = self
            .chain
            .begin_proposal(proposal, ControlWitness::default())?
            .publish(Signers::Quorum)?;
        self.committed_blocks += 1;
        Ok((0..submitted)
            .filter(|index| {
                committed
                    .block()
                    .network_execution_output_at(*index)
                    .is_some_and(|(_, output)| output.result().is_ok())
            })
            .count())
    }

    fn describe(&self, applied: usize) {
        let budget = self.state.ivm_execution_budget();
        let tip = self
            .kura
            .get_block(self.height(self.loaded_tip), &budget)
            .expect("tip block read")
            .expect("tip block");
        let frame = norito::to_bytes(&BlockMessageSend(tip.clone())).expect("tip frame");
        let burst = self.burst();
        let (mut transactions, mut blocks, mut data, mut other) = (0, 0, 0, 0);
        for event in single_events(&burst) {
            match event {
                EventBox::Pipeline(PipelineEventBox::Transaction(_)) => transactions += 1,
                EventBox::Pipeline(PipelineEventBox::Block(_)) => blocks += 1,
                EventBox::Data(_) => data += 1,
                _ => other += 1,
            }
        }
        eprintln!(
            "stream_fanout fixture: tip={} loaded_blocks={LOADED_BLOCKS} transactions/block={} applied={applied} tip_entrypoints={} tip_frame_bytes={} burst_blocks={BURST_BLOCKS} burst_events={} (transaction={transactions} block={blocks} data={data} other={other})",
            self.loaded_tip,
            self.recipe.transactions,
            tip.external_entrypoint_count(),
            frame.len(),
            burst.len(),
        );
    }

    fn height(&self, height: u64) -> std::num::NonZeroUsize {
        std::num::NonZeroUsize::new(usize::try_from(height).expect("height fits")).expect("height")
    }

    /// The events of the last `BURST_BLOCKS` blocks, as the node published them.
    fn burst(&self) -> Vec<EventBox> {
        self.block_events[self.block_events.len() - BURST_BLOCKS..]
            .iter()
            .flatten()
            .cloned()
            .collect()
    }
}

/// The frames a stream splits `events` into: batches are delivered one event at a time.
fn single_events(events: &[EventBox]) -> Vec<EventBox> {
    events
        .iter()
        .flat_map(|event| match event {
            EventBox::PipelineBatch(batch) => {
                batch.iter().cloned().map(EventBox::Pipeline).collect()
            }
            other => vec![other.clone()],
        })
        .collect()
}

/// Minimal WebSocket client: it performs the opening handshake, sends masked
/// binary frames and counts the server's unmasked frames without decoding
/// their payloads, so client CPU stays small next to the server's.
struct WsClient {
    stream: TcpStream,
    buffer: Vec<u8>,
    start: usize,
}

impl WsClient {
    async fn connect(address: SocketAddr, path: &str) -> Self {
        let stream = TcpStream::connect(address).await.expect("connect");
        // Reset on close so thousands of benchmark connections leave no
        // sockets waiting in TIME_WAIT.
        socket2::SockRef::from(&stream)
            .set_linger(Some(Duration::ZERO))
            .expect("linger");
        let mut client = Self {
            stream,
            buffer: Vec::with_capacity(128 * 1024),
            start: 0,
        };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        client
            .stream
            .write_all(request.as_bytes())
            .await
            .expect("handshake request");
        loop {
            if let Some(end) = client
                .buffer
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                assert!(
                    client.buffer.starts_with(b"HTTP/1.1 101"),
                    "unexpected handshake response: {}",
                    String::from_utf8_lossy(&client.buffer[..end])
                );
                client.start = end + 4;
                return client;
            }
            client.fill().await;
        }
    }

    async fn fill(&mut self) {
        if self.start > 0 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        self.buffer.reserve(64 * 1024);
        let read = self
            .stream
            .read_buf(&mut self.buffer)
            .await
            .expect("socket read");
        assert!(read != 0, "server closed the connection");
    }

    async fn send_binary(&mut self, payload: &[u8]) {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x82);
        let length = payload.len();
        if length < 126 {
            frame.push(0x80 | u8::try_from(length).expect("short"));
        } else if let Ok(medium) = u16::try_from(length) {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&medium.to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&u64::try_from(length).expect("long").to_be_bytes());
        }
        // A zero masking key satisfies the protocol and leaves the payload as is.
        frame.extend_from_slice(&[0; 4]);
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame).await.expect("socket write");
    }

    /// The opcode and payload range of the next complete frame.
    async fn next_frame(&mut self) -> (u8, Range<usize>) {
        loop {
            let available = &self.buffer[self.start..];
            if available.len() >= 2 {
                assert_eq!(available[1] & 0x80, 0, "server frames are unmasked");
                let (header, payload) = match available[1] & 0x7F {
                    126 if available.len() >= 4 => (
                        4,
                        usize::from(u16::from_be_bytes([available[2], available[3]])),
                    ),
                    127 if available.len() >= 10 => (
                        10,
                        usize::try_from(u64::from_be_bytes(
                            available[2..10].try_into().expect("eight bytes"),
                        ))
                        .expect("frame fits"),
                    ),
                    126 | 127 => (0, 0),
                    short => (2, usize::from(short)),
                };
                if header != 0 && available.len() >= header + payload {
                    let opcode = available[0] & 0x0F;
                    let begin = self.start + header;
                    self.start = begin + payload;
                    return (opcode, begin..self.start);
                }
            }
            self.fill().await;
        }
    }

    /// Read until `frames` further binary frames arrived; returns their payloads
    /// when `capture` is set.
    async fn read_binary_frames(&mut self, frames: usize, capture: bool) -> Vec<Vec<u8>> {
        let mut captured = Vec::new();
        let mut received = 0;
        while received < frames {
            let (opcode, payload) = self.next_frame().await;
            match opcode {
                0x2 => {
                    received += 1;
                    if capture {
                        captured.push(self.buffer[payload].to_vec());
                    }
                }
                0x8 => panic!(
                    "server closed the stream: {}",
                    String::from_utf8_lossy(&self.buffer[payload])
                ),
                _ => {}
            }
        }
        captured
    }
}

async fn connect_all(address: SocketAddr, path: &'static str, count: usize) -> Vec<WsClient> {
    let mut clients = Vec::with_capacity(count);
    while clients.len() < count {
        let batch = (count - clients.len()).min(32);
        clients.extend(
            futures::future::join_all((0..batch).map(|_| WsClient::connect(address, path))).await,
        );
    }
    clients
}

/// Start the benchmark server: the production stream implementations behind
/// plain upgrade routes.
async fn serve(fixture: &Fixture, events: &EventsSender) -> SocketAddr {
    let kura = Arc::clone(&fixture.kura);
    let state = Arc::clone(&fixture.state);
    let events = events.clone();
    let router = Router::new()
        .route(
            "/blocks",
            get(move |upgrade: WebSocketUpgrade| {
                let kura = Arc::clone(&kura);
                let state = Arc::clone(&state);
                async move {
                    upgrade.on_upgrade(move |socket| async move {
                        let _ =
                            stream_bench_support::blocks_ws(kura, state, socket, MESSAGE_TIMEOUT)
                                .await;
                    })
                }
            }),
        )
        .route(
            "/events",
            get(move |upgrade: WebSocketUpgrade| {
                // Subscribe before the upgrade, as the node does.
                let receiver = events.subscribe();
                async move {
                    upgrade.on_upgrade(move |socket| async move {
                        let _ = stream_bench_support::events_ws(receiver, socket, MESSAGE_TIMEOUT)
                            .await;
                    })
                }
            }),
        );
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind benchmark listener");
    let address = listener.local_addr().expect("listener address");
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("benchmark server");
    });
    address
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(8)
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn subscriber_counts() -> Vec<usize> {
    std::env::var("STREAM_BENCH_SUBSCRIBERS").map_or_else(
        |_| vec![1, 64, 512],
        |raw| {
            raw.split(',')
                .map(|count| count.trim().parse().expect("subscriber count"))
                .collect()
        },
    )
}

/// One connected stream subscriber: its reader task counts frames on request.
struct Subscriber {
    commands: mpsc::UnboundedSender<(usize, oneshot::Sender<()>)>,
    /// Frames the subscriber receives from one round.
    frames_per_round: usize,
}

impl Subscriber {
    /// Hand `client` to a task that reads the requested number of binary frames.
    fn spawn(mut client: WsClient, frames_per_round: usize) -> Self {
        let (commands, mut pending) = mpsc::unbounded_channel::<(usize, oneshot::Sender<()>)>();
        tokio::spawn(async move {
            while let Some((frames, done)) = pending.recv().await {
                client.read_binary_frames(frames, false).await;
                let _ = done.send(());
            }
        });
        Self {
            commands,
            frames_per_round,
        }
    }

    /// Ask the reader for one round of frames; the receiver resolves when it has them.
    fn expect_round(&self) -> oneshot::Receiver<()> {
        let (done, wait) = oneshot::channel();
        self.commands
            .send((self.frames_per_round, done))
            .expect("subscriber task");
        wait
    }
}

async fn finish_round(waits: Vec<oneshot::Receiver<()>>) {
    for wait in waits {
        tokio::time::timeout(ROUND_TIMEOUT, wait)
            .await
            .expect("subscribers finish the round")
            .expect("subscriber task");
    }
}

/// Connect `subscribers` block streams that wait for the height after the tip.
async fn subscribe_blocks(address: SocketAddr, subscribers: usize, tip: u64) -> Vec<Subscriber> {
    let request = norito::encode_canonical(&BlockSubscriptionRequest::new(
        NonZeroU64::new(tip + 1).expect("height"),
    ))
    .expect("block subscription");
    let mut subscribed = Vec::with_capacity(subscribers);
    for mut client in connect_all(address, "/blocks", subscribers).await {
        client.send_binary(&request).await;
        subscribed.push(Subscriber::spawn(client, 1));
    }
    // Let every stream read its subscription and park on the next height.
    tokio::time::sleep(Duration::from_millis(200)).await;
    subscribed
}

/// Commit one block and wait until every subscriber has its frame. Signing the
/// block's transactions is not measured; executing and certifying it is.
fn live_blocks_round(
    runtime: &tokio::runtime::Runtime,
    fixture: &mut Fixture,
    subscribers: &[Subscriber],
    usage: &mut Usage,
) -> Duration {
    let transactions = fixture.sign_block();
    let probe = Probe::start();
    let waits = subscribers.iter().map(Subscriber::expect_round).collect();
    fixture.commit(transactions);
    let committed = Instant::now();
    runtime.block_on(finish_round(waits));
    let elapsed = probe.stop(usage, committed);
    // The fixture's own event receiver must not lag behind its commits.
    let _ = fixture.chain.take_events();
    elapsed
}

/// One client subscribes at genesis and reads `blocks` frames.
async fn catchup_round(address: SocketAddr, blocks: usize, usage: &mut Usage) -> Duration {
    let mut client = WsClient::connect(address, "/blocks").await;
    let request = norito::encode_canonical(&BlockSubscriptionRequest::new(NonZeroU64::MIN))
        .expect("block subscription");
    let probe = Probe::start();
    client.send_binary(&request).await;
    let subscribed = Instant::now();
    tokio::time::timeout(ROUND_TIMEOUT, client.read_binary_frames(blocks, false))
        .await
        .expect("catch-up finishes");
    let elapsed = probe.stop(usage, subscribed);
    drop(client);
    // Let the server observe the reset outside the next measured round.
    tokio::time::sleep(Duration::from_millis(5)).await;
    elapsed
}

/// Digest of a frame sequence, printed so runs of different builds can be compared.
fn frames_digest<T: AsRef<[u8]>>(frames: &[T]) -> String {
    let mut hasher = blake3::Hasher::new();
    for frame in frames {
        let frame = frame.as_ref();
        hasher.update(
            &u64::try_from(frame.len())
                .expect("frame fits")
                .to_le_bytes(),
        );
        hasher.update(frame);
    }
    hasher.finalize().to_hex()[..16].to_owned()
}

/// Report whether `frames` are exactly `expected`; a mismatch aborts the run.
fn check_frames(name: &str, frames: &[Vec<u8>], expected: &[Vec<u8>]) {
    let first_mismatch = frames
        .iter()
        .zip(expected)
        .position(|(frame, expected)| frame != expected);
    assert!(
        frames.len() == expected.len() && first_mismatch.is_none(),
        "stream_fanout verify {name}: MISMATCH (frames={} expected={} first_mismatch={first_mismatch:?})",
        frames.len(),
        expected.len(),
    );
    eprintln!(
        "stream_fanout verify {name}: ok frames={} digest={}",
        frames.len(),
        frames_digest(frames)
    );
}

/// The block-stream frame of the committed block at `height`, encoded directly.
fn expected_block_frame(fixture: &Fixture, height: u64) -> Vec<u8> {
    let budget = fixture.state.ivm_execution_budget();
    let block = fixture
        .kura
        .get_block(fixture.height(height), &budget)
        .expect("block read")
        .expect("committed block");
    norito::to_bytes(&BlockMessageSend(block)).expect("block frame")
}

/// A catching-up client and live subscribers receive exactly the directly
/// encoded frames of the stored blocks.
fn verify_block_frames(
    runtime: &tokio::runtime::Runtime,
    address: SocketAddr,
    fixture: &mut Fixture,
) {
    let tip = fixture.chain.height();
    let frames = runtime.block_on(async {
        let mut client = WsClient::connect(address, "/blocks").await;
        let request = norito::encode_canonical(&BlockSubscriptionRequest::new(NonZeroU64::MIN))
            .expect("block subscription");
        client.send_binary(&request).await;
        tokio::time::timeout(
            ROUND_TIMEOUT,
            client.read_binary_frames(usize::try_from(tip).expect("tip fits"), true),
        )
        .await
        .expect("catch-up verification finishes")
    });
    let expected: Vec<_> = (1..=tip)
        .map(|height| expected_block_frame(fixture, height))
        .collect();
    check_frames("blocks/catchup", &frames, &expected);

    let mut clients = runtime.block_on(async {
        let request = norito::encode_canonical(&BlockSubscriptionRequest::new(
            NonZeroU64::new(tip + 1).expect("height"),
        ))
        .expect("block subscription");
        let mut clients = connect_all(address, "/blocks", 3).await;
        for client in &mut clients {
            client.send_binary(&request).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        clients
    });
    let transactions = fixture.sign_block();
    fixture.commit(transactions);
    let _ = fixture.chain.take_events();
    let frames: Vec<Vec<u8>> = runtime.block_on(async {
        let mut frames = Vec::new();
        for client in &mut clients {
            frames.extend(
                tokio::time::timeout(ROUND_TIMEOUT, client.read_binary_frames(1, true))
                    .await
                    .expect("live verification finishes"),
            );
        }
        frames
    });
    let expected = vec![expected_block_frame(fixture, tip + 1); frames.len()];
    check_frames("blocks/live", &frames, &expected);
}

/// Every filter mix receives exactly the directly encoded frames of the
/// events it selects, in publication order.
fn verify_event_frames(
    runtime: &tokio::runtime::Runtime,
    address: SocketAddr,
    events: &EventsSender,
    burst: &[EventBox],
) {
    let mixes = filter_mixes(burst);
    let mut clients = runtime.block_on(connect_all(address, "/events", mixes.len()));
    runtime.block_on(async {
        for (client, filters) in clients.iter_mut().zip(&mixes) {
            let request = norito::encode_canonical(&EventSubscriptionRequest::new(filters.clone()))
                .expect("event subscription");
            client.send_binary(&request).await;
        }
    });
    for event in burst {
        let _ = events.send(event.clone());
    }
    for (index, (client, filters)) in clients.iter_mut().zip(&mixes).enumerate() {
        let expected: Vec<Vec<u8>> = single_events(burst)
            .into_iter()
            .filter(|event| filters.iter().any(|filter| filter.matches(event)))
            .map(|event| norito::to_bytes(&EventMessage(event)).expect("event frame"))
            .collect();
        let frames = runtime.block_on(async {
            tokio::time::timeout(
                ROUND_TIMEOUT,
                client.read_binary_frames(expected.len(), true),
            )
            .await
            .expect("event verification finishes")
        });
        check_frames(&format!("events/ws/mix{index}"), &frames, &expected);
    }
}

/// One SSE reader (scoped as a global reader when `scoped`) receives exactly
/// one `data:` frame with the event JSON per published event.
fn verify_sse_frames(
    runtime: &tokio::runtime::Runtime,
    fixture: &Fixture,
    burst: &[EventBox],
    scoped: bool,
) {
    let events: EventsSender = tokio::sync::broadcast::channel(EVENTS_CAPACITY).0;
    let scope = scoped.then(|| {
        (
            Arc::clone(&fixture.kura),
            fixture.state.ivm_execution_budget(),
        )
    });
    // The response's keep-alive timer must be created inside the runtime.
    let mut body = {
        let _runtime_context = runtime.enter();
        stream_bench_support::events_sse(&events, None, scope)
            .expect("event stream response")
            .into_body()
    };
    for event in burst {
        let _ = events.send(event.clone());
    }
    let expected: Vec<Vec<u8>> = single_events(burst)
        .iter()
        .map(|event| {
            let json = norito::json::to_json(&iroha_torii::event_to_json_value(event))
                .expect("event JSON");
            format!("data: {json}\n\n").into_bytes()
        })
        .collect();
    let frames = runtime.block_on(async {
        let mut frames = Vec::new();
        while frames.len() < expected.len() {
            let frame = tokio::time::timeout(ROUND_TIMEOUT, body.frame())
                .await
                .expect("SSE verification finishes")
                .expect("event stream stays open")
                .expect("event stream frame");
            if let Some(data) = frame.data_ref()
                && data.starts_with(b"data:")
            {
                frames.push(data.to_vec());
            }
        }
        frames
    });
    let name = if scoped {
        "events/sse_scoped"
    } else {
        "events/sse"
    };
    check_frames(name, &frames, &expected);
}

fn bench_blocks(c: &mut Criterion, fixture: &mut Fixture) {
    let runtime = runtime();
    let events: EventsSender = tokio::sync::broadcast::channel(EVENTS_CAPACITY).0;
    let address = runtime.block_on(serve(fixture, &events));
    verify_block_frames(&runtime, address, fixture);
    let mut group = c.benchmark_group("stream_blocks");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(5));

    let mut usage = Usage::default();
    let loaded_blocks = usize::try_from(fixture.loaded_tip).expect("tip fits");
    group.bench_function("catchup", |b| {
        b.iter_custom(|iterations| {
            let mut total = Duration::ZERO;
            for _ in 0..iterations {
                total += runtime.block_on(catchup_round(address, loaded_blocks, &mut usage));
            }
            total
        });
    });
    usage.report(&format!(
        "stream_blocks/catchup (blocks/round={loaded_blocks})"
    ));

    let mut usage = Usage::default();
    group.bench_function("live_commit_only", |b| {
        b.iter_custom(|iterations| {
            let mut total = Duration::ZERO;
            for _ in 0..iterations {
                total += live_blocks_round(&runtime, fixture, &[], &mut usage);
            }
            total
        });
    });
    usage.report("stream_blocks/live_commit_only");

    for subscribers in subscriber_counts() {
        let subscribed = runtime.block_on(subscribe_blocks(
            address,
            subscribers,
            fixture.chain.height(),
        ));
        let mut usage = Usage::default();
        group.bench_with_input(
            BenchmarkId::new("live_fanout", subscribers),
            &subscribers,
            |b, _| {
                b.iter_custom(|iterations| {
                    let mut total = Duration::ZERO;
                    for _ in 0..iterations {
                        total += live_blocks_round(&runtime, fixture, &subscribed, &mut usage);
                    }
                    total
                });
            },
        );
        usage.report(&format!("stream_blocks/live_fanout/{subscribers}"));
        drop(subscribed);
        // The timer must be created inside the runtime.
        runtime.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    }
    group.finish();
}

/// The filter mixes subscribers use, in rotation.
fn filter_mixes(burst: &[EventBox]) -> Vec<Vec<EventFilterBox>> {
    let one_transaction = single_events(burst)
        .into_iter()
        .find_map(|event| match event {
            EventBox::Pipeline(PipelineEventBox::Transaction(event)) => Some(*event.hash()),
            _ => None,
        })
        .expect("the burst carries a transaction event");
    vec![
        // An explorer: every pipeline event.
        vec![
            TransactionEventFilter::default().into(),
            BlockEventFilter::default().into(),
        ],
        // A wallet waiting for one transaction.
        vec![
            TransactionEventFilter::default()
                .for_hash(one_transaction)
                .into(),
        ],
        // An indexer: every data event.
        vec![EventFilterBox::Data(DataEventFilter::Any)],
        // A block follower.
        vec![BlockEventFilter::default().into()],
    ]
}

fn frames_selected(filters: &[EventFilterBox], burst: &[EventBox]) -> usize {
    single_events(burst)
        .iter()
        .filter(|event| filters.iter().any(|filter| filter.matches(event)))
        .count()
}

async fn subscribe_events(
    address: SocketAddr,
    subscribers: usize,
    burst: &[EventBox],
) -> Vec<Subscriber> {
    let mixes = filter_mixes(burst);
    let clients = connect_all(address, "/events", subscribers).await;
    let mut subscribed = Vec::with_capacity(subscribers);
    for (index, mut client) in clients.into_iter().enumerate() {
        let filters = mixes[index % mixes.len()].clone();
        let frames_per_round = frames_selected(&filters, burst);
        let request = norito::encode_canonical(&EventSubscriptionRequest::new(filters))
            .expect("event subscription");
        client.send_binary(&request).await;
        subscribed.push(Subscriber::spawn(client, frames_per_round));
    }
    subscribed
}

/// Publish `burst` and wait until every subscriber has its last frame.
async fn events_round(
    events: &EventsSender,
    subscribers: &[Subscriber],
    burst: &[EventBox],
    usage: &mut Usage,
) -> Duration {
    let probe = Probe::start();
    let waits = subscribers.iter().map(Subscriber::expect_round).collect();
    for event in burst {
        let _ = events.send(event.clone());
    }
    let published = Instant::now();
    finish_round(waits).await;
    probe.stop(usage, published)
}

fn bench_events_ws(c: &mut Criterion, fixture: &Fixture) {
    let runtime = runtime();
    let events: EventsSender = tokio::sync::broadcast::channel(EVENTS_CAPACITY).0;
    let address = runtime.block_on(serve(fixture, &events));
    let burst = fixture.burst();
    verify_event_frames(&runtime, address, &events, &burst);
    let mut group = c.benchmark_group("stream_events");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(5));
    for subscribers in subscriber_counts() {
        let subscribed = runtime.block_on(subscribe_events(address, subscribers, &burst));
        let frames: usize = subscribed
            .iter()
            .map(|subscriber| subscriber.frames_per_round)
            .sum();
        let mut usage = Usage::default();
        group.bench_with_input(
            BenchmarkId::new("ws_fanout", subscribers),
            &subscribers,
            |b, _| {
                b.iter_custom(|iterations| {
                    let mut total = Duration::ZERO;
                    for _ in 0..iterations {
                        total += runtime.block_on(events_round(
                            &events,
                            &subscribed,
                            &burst,
                            &mut usage,
                        ));
                    }
                    total
                });
            },
        );
        usage.report(&format!(
            "stream_events/ws_fanout/{subscribers} (frames/round={frames})"
        ));
        drop(subscribed);
        // The timer must be created inside the runtime.
        runtime.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    }
    group.finish();
}

fn bench_events_sse(c: &mut Criterion, fixture: &Fixture, scoped: bool) {
    let name = if scoped {
        "sse_scoped_fanout"
    } else {
        "sse_fanout"
    };
    let runtime = runtime();
    let events: EventsSender = tokio::sync::broadcast::channel(EVENTS_CAPACITY).0;
    let burst = fixture.burst();
    verify_sse_frames(&runtime, fixture, &burst, scoped);
    let frames_per_round = single_events(&burst).len();
    let mut group = c.benchmark_group("stream_events");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(5));
    for subscribers in subscriber_counts() {
        let subscribed: Vec<Subscriber> = runtime.block_on(async {
            (0..subscribers)
                .map(|_| {
                    let scope = scoped.then(|| {
                        (
                            Arc::clone(&fixture.kura),
                            fixture.state.ivm_execution_budget(),
                        )
                    });
                    let mut body = stream_bench_support::events_sse(&events, None, scope)
                        .expect("event stream response")
                        .into_body();
                    let (commands, mut pending) =
                        mpsc::unbounded_channel::<(usize, oneshot::Sender<()>)>();
                    tokio::spawn(async move {
                        while let Some((frames, done)) = pending.recv().await {
                            let mut received = 0;
                            while received < frames {
                                let frame = body
                                    .frame()
                                    .await
                                    .expect("event stream stays open")
                                    .expect("event stream frame");
                                if frame
                                    .data_ref()
                                    .is_some_and(|data| data.starts_with(b"data:"))
                                {
                                    received += 1;
                                }
                            }
                            let _ = done.send(());
                        }
                    });
                    Subscriber {
                        commands,
                        frames_per_round,
                    }
                })
                .collect()
        });
        let mut usage = Usage::default();
        group.bench_with_input(BenchmarkId::new(name, subscribers), &subscribers, |b, _| {
            b.iter_custom(|iterations| {
                let mut total = Duration::ZERO;
                for _ in 0..iterations {
                    total +=
                        runtime.block_on(events_round(&events, &subscribed, &burst, &mut usage));
                }
                total
            });
        });
        usage.report(&format!(
            "stream_events/{name}/{subscribers} (frames/round={})",
            frames_per_round * subscribers
        ));
        drop(subscribed);
        // The timer must be created inside the runtime.
        runtime.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    }
    group.finish();
}

fn bench_event_scope(c: &mut Criterion, fixture: &Fixture) {
    let budget = fixture.state.ivm_execution_budget();
    let transactions: Vec<TransactionEvent> = fixture
        .block_events
        .last()
        .map(Vec::as_slice)
        .map(single_events)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|event| match event {
            EventBox::Pipeline(PipelineEventBox::Transaction(event))
                if event.block_height().is_some() =>
            {
                Some(event)
            }
            _ => None,
        })
        .collect();
    eprintln!(
        "stream_fanout fixture: scope_per_block resolves {} committed transaction events",
        transactions.len()
    );
    c.bench_function("stream_events/scope_per_block", |b| {
        b.iter(|| {
            stream_bench_support::transaction_event_scopes(
                &fixture.kura,
                &budget,
                std::hint::black_box(&transactions),
            )
            .expect("event scopes")
        });
    });
}

fn bench_encode(c: &mut Criterion, fixture: &Fixture) {
    let budget = fixture.state.ivm_execution_budget();
    let tip = fixture
        .kura
        .get_block(fixture.height(fixture.loaded_tip), &budget)
        .expect("tip block read")
        .expect("tip block");
    c.bench_function("stream_encode/block_frame", |b| {
        b.iter(|| norito::to_bytes(&BlockMessageSend(tip.clone())).expect("block frame"));
    });
    c.bench_function("stream_encode/kura_get_block", |b| {
        b.iter(|| {
            fixture
                .kura
                .get_block(fixture.height(fixture.loaded_tip), &budget)
                .expect("tip block read")
        });
    });
    let frames = single_events(&fixture.burst());
    c.bench_function("stream_encode/event_frames_burst", |b| {
        b.iter(|| {
            let mut bytes = 0;
            for event in &frames {
                bytes += norito::to_bytes(&EventMessage(event.clone()))
                    .expect("event frame")
                    .len();
            }
            bytes
        });
    });
}

fn bench_webhook_ingest(c: &mut Criterion, fixture: &Fixture) {
    let directory = tempfile::tempdir().expect("webhook benchmark directory");
    let path = directory
        .path()
        .canonicalize()
        .expect("canonical webhook benchmark directory");
    if let Err(error) = stream_bench_support::init_webhook_storage(path) {
        eprintln!("stream_fanout: skipping webhook ingest ({error})");
        return;
    }
    let burst = fixture.burst();
    c.bench_function("stream_webhook/ingest_burst_no_webhooks", |b| {
        b.iter(|| {
            for event in &burst {
                stream_bench_support::ingest_webhook_event(event);
            }
        });
    });
    let status = runtime().block_on(stream_bench_support::register_webhook(
        "http://example.com/hook",
        Some(iroha_torii::filter::FilterExpr::Eq(
            iroha_torii::filter::FieldPath("tx_status".to_owned()),
            norito::json::Value::from("Expired"),
        )),
    ));
    if !status.is_success() {
        eprintln!("stream_fanout: skipping filtered webhook ingest (registration: {status})");
        return;
    }
    c.bench_function("stream_webhook/ingest_burst_one_unmatched_webhook", |b| {
        b.iter(|| {
            for event in &burst {
                stream_bench_support::ingest_webhook_event(event);
            }
        });
    });
}

/// Instructions retired and CPU cycles consumed by this process so far.
///
/// Both come from the kernel's per-process accounting, so they do not depend on
/// how often the machine preempts the benchmark; other platforms report zeros.
fn process_instructions_and_cycles() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: flavor `RUSAGE_INFO_V4` writes exactly one `rusage_info_v4`
        // through the valid pointer, for this process.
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

/// Point the webhook store at a fresh directory and return it with its canonical path.
fn webhook_storage() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = tempfile::tempdir().expect("webhook benchmark directory");
    let path = directory
        .path()
        .canonicalize()
        .expect("canonical webhook benchmark directory");
    stream_bench_support::init_webhook_storage(path.clone()).expect("webhook storage");
    (directory, path)
}

/// Register one webhook and require the registration to succeed.
fn require_webhook(url: &str, filter: Option<iroha_torii::filter::FilterExpr>) {
    let status = runtime().block_on(stream_bench_support::register_webhook(url, filter));
    assert!(status.is_success(), "webhook registration {url}: {status}");
}

/// A filter that no fixture event satisfies.
fn expired_transactions_filter() -> iroha_torii::filter::FilterExpr {
    iroha_torii::filter::FilterExpr::Eq(
        iroha_torii::filter::FieldPath("tx_status".to_owned()),
        norito::json::Value::from("Expired"),
    )
}

/// Queued delivery files under the webhook store at `path`.
fn queued_deliveries(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let queue = path.join("queue");
    let Ok(entries) = std::fs::read_dir(&queue) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .map(|entry| entry.expect("queue entry").path())
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
}

/// `total / events` as the mean the report line prints.
#[expect(
    clippy::cast_precision_loss,
    reason = "Report means divide approximate counts."
)]
fn mean_per_event(total: u128, events: u64) -> f64 {
    total as f64 / events as f64
}

/// One fixed-work case of the `webhook_profile` mode.
fn webhook_profile_case(name: &str, burst: &[EventBox], rounds: u64) {
    for _ in 0..rounds.div_ceil(10) {
        for event in burst {
            stream_bench_support::ingest_webhook_event(event);
        }
    }
    let (instructions, cycles) = process_instructions_and_cycles();
    let probe = Probe::start();
    for _ in 0..rounds {
        for event in burst {
            stream_bench_support::ingest_webhook_event(event);
        }
    }
    let mut usage = Usage::default();
    let wall = probe.stop(&mut usage, Instant::now());
    let (instructions_after, cycles_after) = process_instructions_and_cycles();
    let events = rounds * u64::try_from(burst.len()).expect("burst length fits");
    let per_event = |value: u64| mean_per_event(u128::from(value), events);
    eprintln!(
        "stream_fanout webhook_profile case={name} events={events} cpu_ns_per_event={:.0} instructions_per_event={:.0} cycles_per_event={:.0} allocations_per_event={:.1} allocated_bytes_per_event={:.0} wall_ns_per_event={:.0}",
        mean_per_event(usage.cpu.as_nanos(), events),
        per_event(instructions_after - instructions),
        per_event(cycles_after - cycles),
        per_event(usage.allocations),
        per_event(usage.allocated_bytes),
        mean_per_event(wall.as_nanos(), events),
    );
}

/// `STREAM_BENCH_MODE=webhook_profile` (see the crate documentation).
fn webhook_profile(fixture: &Fixture) {
    let rounds = std::env::var("STREAM_BENCH_WEBHOOK_ROUNDS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(200_u64);
    let (_directory, path) = webhook_storage();
    let burst = fixture.burst();
    webhook_profile_case("no_webhooks", &burst, rounds);
    require_webhook(
        "http://example.com/hook",
        Some(expired_transactions_filter()),
    );
    webhook_profile_case("one_unmatched_webhook", &burst, rounds);
    assert!(
        queued_deliveries(&path).is_empty(),
        "no registration takes a fixture event"
    );
}

/// `STREAM_BENCH_MODE=webhook_dump` (see the crate documentation).
fn webhook_dump(fixture: &Fixture) {
    let (_directory, path) = webhook_storage();
    require_webhook("http://example.com/all", None);
    require_webhook(
        "http://example.com/expired",
        Some(expired_transactions_filter()),
    );
    let burst = fixture.burst();
    println!("burst_events={}", burst.len());
    for event in &burst {
        stream_bench_support::ingest_webhook_event(event);
    }
    let mut lines = Vec::new();
    for file in queued_deliveries(&path) {
        let bytes = std::fs::read(&file).expect("read queued delivery");
        let value: norito::json::Value =
            norito::json::from_slice(&bytes).expect("queued delivery JSON");
        let norito::json::Value::Object(fields) = value else {
            panic!("queued delivery is not an object");
        };
        let mut kept: Vec<String> = fields
            .iter()
            .filter(|(key, _)| {
                !matches!(
                    key.as_str(),
                    "id" | "webhook_generation" | "next_attempt_ms"
                )
            })
            .map(|(key, value)| {
                let text = norito::json::to_json(value).expect("delivery field JSON");
                if text.len() > 96 {
                    format!(
                        "{key}=<{} bytes blake3={}>",
                        text.len(),
                        blake3::hash(text.as_bytes()).to_hex()
                    )
                } else {
                    format!("{key}={text}")
                }
            })
            .collect();
        kept.sort();
        lines.push(kept.join(" "));
    }
    lines.sort();
    println!("queued_deliveries={}", lines.len());
    for line in lines {
        println!("{line}");
    }
}

fn main() {
    // The node's own log explains a refused fixture block (`TEST_LOG_LEVEL` selects the level).
    // Its actor task needs a runtime that lives as long as the benchmark.
    let _log_runtime = std::env::var_os("STREAM_BENCH_LOG").map(|_| {
        let log_runtime = runtime();
        log_runtime.block_on(async {
            iroha_logger::test_logger();
        });
        log_runtime
    });
    raise_open_file_limit();
    let mut fixture = Fixture::build();
    match std::env::var("STREAM_BENCH_MODE").as_deref() {
        Err(_) | Ok("criterion") => {}
        Ok("webhook_profile") => return webhook_profile(&fixture),
        Ok("webhook_dump") => return webhook_dump(&fixture),
        Ok(other) => panic!("unknown STREAM_BENCH_MODE `{other}`"),
    }
    let mut criterion = Criterion::default().configure_from_args();
    bench_encode(&mut criterion, &fixture);
    bench_event_scope(&mut criterion, &fixture);
    bench_events_ws(&mut criterion, &fixture);
    bench_events_sse(&mut criterion, &fixture, false);
    bench_events_sse(&mut criterion, &fixture, true);
    bench_webhook_ingest(&mut criterion, &fixture);
    // Last: the live rounds extend the chain.
    bench_blocks(&mut criterion, &mut fixture);
    criterion.final_summary();
}
