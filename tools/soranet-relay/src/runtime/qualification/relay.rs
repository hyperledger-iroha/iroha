//! The shipping accept loop under floods, crowds behind one address, churn and shutdown.
//!
//! The relay runs with its production limits. Its admission puzzle has the
//! production cost for the relay. Only the difficulty is lower, which spares
//! the clients work and saves the relay none. Relay and clients share this
//! process, so the clients also compete with the relay for the processor.

use super::{
    networks::Networks,
    observe::{percentiles, resident_kib},
};
use crate::{
    config::{CongestionConfig, QuotaConfig, RelayConfig},
    metrics::Metrics,
    runtime::{
        loopback::LoopbackRelay,
        tests::{
            circuit::{
                DESCRIPTOR, DialError, Identity, Member, Puzzle, RELAY_NAME, client_hello,
                puzzle_parameters, relay_id,
            },
            secure_test_tempdir,
        },
    },
};
use iroha_crypto::soranet::{
    certificate::{CapabilityToggle::Disabled, RelayCapabilityFlagsV1},
    pow::derive_admission_transcript,
    puzzle::{self, ChallengeBinding, MIN_MEMORY_KIB},
};
use norito::{
    json,
    json::{Map, Value},
};
use quinn::{ConnectionError, TransportConfig};
use std::{
    any::Any,
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt as _, task::JoinSet, time::timeout};

/// Longer than any deadline of the relay, so only a relay that hangs reaches it.
const DIAL_LIMIT: Duration = Duration::from_secs(45);
/// Pending handshakes that one client network may hold with the default limits.
const NETWORK_SHARE: u16 = 8;

const PRODUCTION: Puzzle = Puzzle {
    memory_kib: NonZeroU32::new(64 * 1_024).unwrap(),
    time_cost: NonZeroU32::new(2).unwrap(),
};
/// For scenarios that measure something other than the cost of admission.
const CHEAP: Puzzle = Puzzle {
    memory_kib: NonZeroU32::new(MIN_MEMORY_KIB).unwrap(),
    time_cost: NonZeroU32::MIN,
};

fn production_limits(config: &mut RelayConfig) {
    config.pow.as_mut().unwrap().quotas = QuotaConfig::default();
    config.congestion = Some(CongestionConfig::default());
}

/// Admit any number of attempts, so that a scenario can open many circuits quickly.
fn no_rate_limits(config: &mut RelayConfig) {
    // Zero turns the burst accounting off.
    config.pow.as_mut().unwrap().quotas.per_remote_burst = 0;
    config.congestion = Some(CongestionConfig {
        handshake_cooldown_millis: 1,
        ..CongestionConfig::default()
    });
}

/// A certified relay and the means to reach it from many networks.
struct Stage {
    identity: Identity,
    networks: Networks,
    puzzle: Puzzle,
    _directory: Box<dyn Any + Send + Sync>,
}

/// One start of the relay of a [`Stage`].
struct Serving {
    relay: LoopbackRelay,
    metrics: Arc<Metrics>,
}

impl Stage {
    fn new(puzzle: Puzzle) -> Arc<Self> {
        let directory = secure_test_tempdir();
        let capabilities = RelayCapabilityFlagsV1::new(Disabled, Disabled, Disabled, Disabled);
        Arc::new(Self {
            identity: Identity::create(directory.path(), capabilities, puzzle),
            networks: Networks::default(),
            puzzle,
            _directory: Box::new(directory),
        })
    }

    fn serve(&self, limits: impl FnOnce(&mut RelayConfig)) -> Serving {
        let networks = self.networks.clone();
        let (relay, metrics) = self
            .identity
            .serve_through(limits, move |socket| networks.wrap(socket))
            .expect("the relay starts");
        Serving { relay, metrics }
    }

    /// Open a circuit from `network`, or name the reason for the refusal.
    async fn join(&self, relay: SocketAddr, network: IpAddr) -> Result<Member, String> {
        let endpoint = self
            .networks
            .endpoint(network)
            .map_err(|_| "no client socket".to_owned())?;
        let transport = TransportConfig::default();
        let dial = Member::connect_from(endpoint, &self.identity, relay, self.puzzle, transport);
        match timeout(DIAL_LIMIT, dial).await {
            Ok(joined) => joined.map_err(|error| refusal(&error)),
            Err(_) => Err("no answer".to_owned()),
        }
    }
}

fn refusal(error: &DialError) -> String {
    match error {
        DialError::Connection(ConnectionError::ApplicationClosed(close)) => {
            String::from_utf8_lossy(&close.reason).into_owned()
        }
        DialError::Connection(ConnectionError::ConnectionClosed(_)) => {
            "connection refused".to_owned()
        }
        DialError::Connection(ConnectionError::TimedOut) => "connection timed out".to_owned(),
        error => error.to_string(),
    }
}

/// How a group of attempts ended.
#[derive(Default)]
struct Tally {
    admitted: Vec<Duration>,
    refused: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, outcome: Result<Duration, String>) {
        match outcome {
            Ok(latency) => self.admitted.push(latency),
            Err(reason) => *self.refused.entry(reason).or_default() += 1,
        }
    }

    fn report(&self) -> Value {
        let refused: u64 = self.refused.values().sum();
        let reasons: Map = self
            .refused
            .iter()
            .map(|(reason, count)| (reason.clone(), Value::from(*count)))
            .collect();
        json!({
            "attempts": (self.admitted.len() as u64 + refused),
            "admitted": (self.admitted.len() as u64),
            "refused": reasons,
            "latency": (percentiles(&self.admitted)),
        })
    }
}

/// Honest clients, each from a network of its own, at a steady rate.
async fn honest_clients(
    stage: &Arc<Stage>,
    relay: SocketAddr,
    group: u8,
    duration: Duration,
) -> Tally {
    const ARRIVAL: Duration = Duration::from_millis(500);
    let mut arrivals = tokio::time::interval(ARRIVAL);
    let mut clients = JoinSet::new();
    let start = Instant::now();
    let mut number = 0_u16;
    while start.elapsed() < duration {
        arrivals.tick().await;
        let [high, low] = number.to_be_bytes();
        let network = Ipv4Addr::new(10, group, high, low).into();
        let stage = Arc::clone(stage);
        clients.spawn(async move {
            let start = Instant::now();
            stage.join(relay, network).await.map(|_| start.elapsed())
        });
        number += 1;
    }
    let mut tally = Tally::default();
    for outcome in clients.join_all().await {
        tally.add(outcome);
    }
    tally
}

/// What an attacker sends once the relay has validated its address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attack {
    /// Start a handshake and then stay silent.
    Stall,
    /// Send frames that are no ticket.
    Garbage,
    /// Send a well-formed ticket with a wrong solution. The relay must run the
    /// whole puzzle to refuse it, and the attacker can send it again and again.
    WrongSolution,
}

/// A ticket that only the puzzle itself can refute, and its client hello.
fn wrong_request(puzzle: Puzzle) -> Vec<u8> {
    let hello = client_hello();
    let transcript = derive_admission_transcript(&hello);
    let relay = relay_id();
    let binding = ChallengeBinding::new(&DESCRIPTOR, &relay, &transcript);
    let ticket = loop {
        // The solution of a cheaper puzzle is as good as a random one.
        let ticket = puzzle::mint_ticket(
            &puzzle_parameters(CHEAP),
            &binding,
            Duration::from_secs(120),
            &mut rand::rngs::SysRng,
        )
        .unwrap();
        if puzzle::verify(&ticket, &binding, &puzzle_parameters(puzzle)).is_err() {
            break ticket.to_vec();
        }
    };
    framed([ticket, hello])
}

fn framed(frames: [Vec<u8>; 2]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.extend_from_slice(&u16::try_from(frame.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(&frame);
    }
    bytes
}

/// Repeat one attack from one of the attacker's connections until `end`.
///
/// Returns the attempts and how many of them got a relay's answer.
async fn attack(
    stage: Arc<Stage>,
    relay: SocketAddr,
    network: IpAddr,
    kind: Attack,
    end: Instant,
) -> (u64, u64) {
    /// Tickets live for two minutes. A new one costs the attacker very little.
    const RENEWAL: Duration = Duration::from_secs(60);
    let endpoint = stage.networks.endpoint(network).unwrap();
    let (mut attempts, mut answered) = (0, 0);
    let mut request = Vec::new();
    let mut renewed: Option<Instant> = None;
    while Instant::now() < end {
        if renewed.is_none_or(|at| at.elapsed() > RENEWAL) {
            renewed = Some(Instant::now());
            request = match kind {
                Attack::Stall => vec![0],
                Attack::Garbage => framed([vec![0xA5; 74], vec![0x5A; 1_024]]),
                Attack::WrongSolution => {
                    let puzzle = stage.puzzle;
                    tokio::task::spawn_blocking(move || wrong_request(puzzle))
                        .await
                        .unwrap()
                }
            };
        }
        attempts += 1;
        let once = async {
            let config = stage.identity.client_config(TransportConfig::default());
            let connection = endpoint
                .connect_with(config, relay, RELAY_NAME)
                .unwrap()
                .await
                .ok()?;
            let (mut send, mut receive) = connection.open_bi().await.ok()?;
            send.write_all(&request).await.ok()?;
            // Hold the connection for as long as the relay allows.
            receive.read_to_end(usize::from(u16::MAX)).await.ok()
        };
        let answer = tokio::time::timeout_at(end.into(), once).await;
        answered += u64::from(matches!(answer, Ok(Some(answer)) if !answer.is_empty()));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    endpoint.close(0_u32.into(), b"");
    (attempts, answered)
}

/// Counters that show which limit refused the work.
fn limits_report(metrics: &Metrics) -> Value {
    let seen = metrics.snapshot();
    json!({
        "admitted": (seen.success),
        "failed": (seen.failure),
        "no_free_slot": (seen.capacity_reject),
        "over_quota": (seen.throttled_remote_quota),
        "in_cooldown": (seen.throttled_cooldown),
    })
}

/// Honest clients join while six other networks attack the admission.
///
/// Together the attackers ask for 48 of the 64 pending slots.
pub(super) async fn flood(duration: Duration) -> Value {
    const NETWORKS_PER_ATTACK: u8 = 2;
    let stage = Stage::new(PRODUCTION);
    let serving = stage.serve(production_limits);
    let relay = serving.relay.address();
    let established = stage
        .join(relay, Ipv4Addr::new(10, 9, 0, 1).into())
        .await
        .expect("a circuit from before the attack");
    let quiet = honest_clients(&stage, relay, 1, duration / 2).await;

    let end = Instant::now() + duration / 2;
    let mut attackers = JoinSet::new();
    let kinds = [Attack::Stall, Attack::Garbage, Attack::WrongSolution];
    for (group, kind) in (0_u8..).zip(kinds) {
        for number in 0..NETWORKS_PER_ATTACK {
            let network = Ipv4Addr::new(192, 0, 2, 16 * group + number).into();
            for _ in 0..NETWORK_SHARE {
                attackers.spawn(attack(Arc::clone(&stage), relay, network, kind, end));
            }
        }
    }
    let flooded = honest_clients(&stage, relay, 2, duration / 2).await;
    let (mut attempts, mut answered) = (0, 0);
    for (tried, got) in attackers.join_all().await {
        attempts += tried;
        answered += got;
    }
    let survived = established.connection.close_reason().is_none();
    let limits = limits_report(&serving.metrics);
    drop(established);
    serving.relay.stop().await;
    json!({
        "scenario": "relay-flood",
        "quiet": (quiet.report()),
        "flooded": (flooded.report()),
        "attack": { "attempts": attempts, "answered": answered },
        "established_circuit_survived": survived,
        "limits": limits,
    })
}

/// Crowds of two sizes join at once, each behind one address or in one IPv6
/// network, while other clients join from networks of their own.
pub(super) async fn crowd() -> Value {
    const OTHERS: u8 = 8;
    let mut crowds = Vec::new();
    for size in [16_u16, 48] {
        for ipv6 in [false, true] {
            let stage = Stage::new(CHEAP);
            let serving = stage.serve(production_limits);
            let relay = serving.relay.address();
            let member = |number: u16| -> IpAddr {
                if ipv6 {
                    [0x2001, 0xdb8, 1, 2, 0, 0, 0, number].into()
                } else {
                    [198, 51, 100, 1].into()
                }
            };
            let mut joining = JoinSet::new();
            let own = (0..OTHERS).map(|number| (true, IpAddr::from([10, 3, 0, number])));
            let shared = (0..size).map(|number| (false, member(number)));
            for (own_network, network) in shared.chain(own) {
                let stage = Arc::clone(&stage);
                joining.spawn(async move {
                    let start = Instant::now();
                    let joined = stage.join(relay, network).await;
                    (own_network, start.elapsed(), joined)
                });
            }
            let (mut crowd, mut others) = (Tally::default(), Tally::default());
            // Admitted circuits stay open until everybody has an answer.
            let mut open = Vec::new();
            for (own_network, latency, joined) in joining.join_all().await {
                let tally = if own_network { &mut others } else { &mut crowd };
                tally.add(joined.map(|member| {
                    open.push(member);
                    latency
                }));
            }
            drop(open);
            serving.relay.stop().await;
            crowds.push(json!({
                "size": (u64::from(size)),
                "ipv6": ipv6,
                "crowd": (crowd.report()),
                "others": (others.report()),
            }));
        }
    }
    json!({
        "scenario": "relay-crowd",
        "network_share": (u64::from(NETWORK_SHARE)),
        "crowds": crowds,
    })
}

/// Open circuits and abandon them in several ways, then look for what is left.
pub(super) async fn churn(duration: Duration) -> Value {
    let stage = Stage::new(CHEAP);
    let serving = stage.serve(no_rate_limits);
    let relay = serving.relay.address();
    let batch = || async {
        let mut batch = JoinSet::new();
        for worker in 0..8 {
            let stage = Arc::clone(&stage);
            batch.spawn(async move { abandon(&stage, relay, worker).await });
        }
        let opened = batch.join_all().await;
        opened.into_iter().map(u64::from).sum::<u64>()
    };
    // The allocator keeps the memory of the most puzzles that were ever computed at once.
    // Reach that level first. Whatever grows afterwards grows with the number of circuits.
    for _ in 0..8 {
        batch().await;
    }
    let idle = |limit: usize| {
        let relay = &serving.relay;
        async move {
            timeout(Duration::from_secs(20), async {
                while relay.alive_tasks() > limit {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .is_ok()
        }
    };
    // The accept loop, Quinn's endpoint driver and the uptime recorder remain.
    const RELAY_TASKS: usize = 3;
    let settled = idle(RELAY_TASKS).await;
    let (tasks, memory) = (serving.relay.alive_tasks(), resident_kib());
    let start = Instant::now();
    let mut circuits = 0_u64;
    while start.elapsed() < duration {
        circuits += batch().await;
    }
    let released = settled && idle(tasks).await;
    let tasks_end = serving.relay.alive_tasks();
    let memory_end = resident_kib();
    // The network that opened every circuit gets its whole share again.
    let mut again = Vec::new();
    for _ in 0..NETWORK_SHARE {
        again.extend(stage.join(relay, churn_network(0)).await.ok());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let share = again.len() as u64;
    drop(again);
    serving.relay.stop().await;
    json!({
        "scenario": "relay-churn",
        "circuits": circuits,
        "tasks_released": released,
        "tasks": { "before": (tasks as u64), "end": (tasks_end as u64) },
        "resident_kib": { "before": memory, "end": memory_end },
        "share_after": share,
        "network_share": (u64::from(NETWORK_SHARE)),
    })
}

fn churn_network(worker: u8) -> IpAddr {
    [10, 4, 0, worker].into()
}

/// Open one circuit with a stream and leave it in one of three ways.
async fn abandon(stage: &Stage, relay: SocketAddr, worker: u8) -> bool {
    let Ok(member) = stage.join(relay, churn_network(worker)).await else {
        return false;
    };
    let left = match worker % 3 {
        // In the middle of the first record.
        0 => leave_partial_record(&member).await,
        // After a reset, with the circuit still open for a moment.
        1 => {
            let reset = reset_stream(&member).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            reset
        }
        // While the relay answers a record that opens no known route.
        _ => send_unknown_route(&member).await,
    };
    member.connection.close(0_u32.into(), b"");
    left.is_some()
}

async fn leave_partial_record(member: &Member) -> Option<()> {
    let (mut send, _receive) = member.connection.open_bi().await.ok()?;
    send.write_all(b"SNR1").await.ok()
}

async fn reset_stream(member: &Member) -> Option<()> {
    let (mut send, _receive) = member.connection.open_bi().await.ok()?;
    send.write_all(b"SNR1").await.ok()?;
    send.reset(1_u32.into()).ok()
}

async fn send_unknown_route(member: &Member) -> Option<()> {
    let mut stream = member.open().await.ok()?;
    stream.send.write_all(&[0xFF; 64]).await.ok()?;
    stream.send.flush().await.ok()
}

/// Stop a relay with open circuits, then start it again from the same files.
pub(super) async fn shutdown() -> Value {
    let stage = Stage::new(CHEAP);
    let serving = stage.serve(no_rate_limits);
    let relay = serving.relay.address();
    let mut members = Vec::new();
    for number in 0..16_u8 {
        let joined = stage.join(relay, [10, 5, 0, number].into()).await;
        members.push(joined.expect("a circuit before the shutdown"));
    }
    // Half of the circuits have work in progress.
    let mut streams = Vec::new();
    for member in members.iter().step_by(2) {
        streams.push(member.open().await.expect("a stream before the shutdown"));
    }
    let start = Instant::now();
    serving.relay.stop().await;
    let stopped = start.elapsed();
    let mut told = 0_u64;
    for member in &members {
        let closed = timeout(Duration::from_secs(2), member.connection.closed()).await;
        told += u64::from(matches!(closed, Ok(ConnectionError::ApplicationClosed(_))));
    }
    drop(streams);

    let serving = stage.serve(no_rate_limits);
    let relay = serving.relay.address();
    let restarted = stage.join(relay, [10, 5, 0, 1].into()).await.is_ok();
    serving.relay.stop().await;
    json!({
        "scenario": "relay-shutdown",
        "circuits": (members.len() as u64),
        "told": told,
        "stopped_ms": (u64::try_from(stopped.as_millis()).unwrap()),
        "serves_again": restarted,
    })
}
