//! Sustained strict circuits between two real QUIC endpoints.
//!
//! Both sides run the relay's transport configuration, record layer, 5 ms
//! timer loop, repair and receive pacing. The relay side serves each lane
//! through its production bridge. The peer is the same driver with client
//! keys, because no shipping client implements strict mode.

use super::{
    link::{LinkProfile, TapSocket},
    observe::{Observation, distribution_distance, percentiles, resident_kib},
};
use crate::{
    runtime::{strict_lane::StrictLanes, strict_transport::tests::quic::authenticated_records, *},
    udp_socket,
};
use norito::{json, json::Value};
use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, Ordering},
};

const TICK: Duration = Duration::from_millis(5);
const LANE: u64 = 7;
/// Quinn first drains its handshake traffic.
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Load {
    /// Cover only, except for the empty lane state.
    Idle,
    /// Offer more than the schedule can carry in both directions.
    Saturated,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Scenario {
    pub(super) name: &'static str,
    pub(super) to_relay: LinkProfile,
    pub(super) to_client: LinkProfile,
    pub(super) load: Load,
    /// Busy threads per logical CPU.
    pub(super) pressure: usize,
}

struct Side {
    endpoint: Endpoint,
    socket: Arc<TapSocket>,
    connection: Connection,
    metrics: Arc<Metrics>,
    driver: JoinHandle<()>,
}

pub(super) struct Session {
    relay: Side,
    client: Side,
    relay_mux: Option<StrictMuxTransport>,
    client_mux: Option<StrictMuxTransport>,
}

impl Session {
    /// Open a circuit over a path with these faults in each direction.
    pub(super) async fn open(to_relay: LinkProfile, to_client: LinkProfile, seed: u64) -> Self {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()]).unwrap();
        let key = PrivateKeyDer::try_from(signing_key.serialize_der()).unwrap();
        let server_config =
            RelayRuntime::server_config(vec![cert.der().clone()], key, true).unwrap();
        let loopback: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let relay_socket = TapSocket::bind(loopback, to_client, seed).unwrap();
        let client_socket = TapSocket::bind(loopback, to_relay, seed ^ u64::MAX).unwrap();
        let runtime = || Arc::new(quinn::TokioRuntime);
        let relay = Endpoint::new_with_abstract_socket(
            Default::default(),
            Some(server_config),
            relay_socket.clone(),
            runtime(),
        )
        .unwrap();
        let mut client = Endpoint::new_with_abstract_socket(
            Default::default(),
            None,
            client_socket.clone(),
            runtime(),
        )
        .unwrap();

        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config.transport_config(RelayRuntime::quic_transport_config(true));
        client.set_default_client_config(config);

        let dial = client
            .connect(relay.local_addr().unwrap(), "relay.test")
            .unwrap();
        let accept = async {
            loop {
                let incoming = relay.accept().await.unwrap();
                if let Some(valid) = RelayRuntime::require_validated_quic_address(incoming) {
                    return valid.accept().unwrap().await.unwrap();
                }
            }
        };
        let (client_connection, relay_connection) = tokio::join!(dial, accept);
        let client_connection = client_connection.unwrap();
        let (client_keys, relay_keys, _) =
            authenticated_records(&client_connection, &relay_connection);
        let core = crate::constant_rate::profile_by_name("core").unwrap();
        assert_eq!(milliseconds_to_duration(core.tick_millis), TICK);
        let start = |connection: &Connection, keys: &RecordLayer| {
            let metrics = Arc::new(Metrics::new());
            let (driver, mux) = spawn_strict_constant_rate_transport(
                connection.clone(),
                core,
                Arc::clone(&metrics),
                keys,
            )
            .expect("production transport configuration carries strict cells");
            (metrics, driver, mux)
        };
        let (client_metrics, client_driver, client_mux) = start(&client_connection, &client_keys);
        let (relay_metrics, relay_driver, relay_mux) = start(&relay_connection, &relay_keys);
        Self {
            relay: Side {
                endpoint: relay,
                socket: relay_socket,
                connection: relay_connection,
                metrics: relay_metrics,
                driver: relay_driver,
            },
            client: Side {
                endpoint: client,
                socket: client_socket,
                connection: client_connection,
                metrics: client_metrics,
                driver: client_driver,
            },
            relay_mux: Some(relay_mux),
            client_mux: Some(client_mux),
        }
    }

    async fn close(self) -> [Counters; 2] {
        for side in [&self.client, &self.relay] {
            side.connection.close(0u32.into(), b"finished");
            side.endpoint.close(0u32.into(), b"finished");
        }
        let finish = |side: Side| async move {
            timeout(Duration::from_secs(5), side.driver)
                .await
                .expect("the driver stops with its connection")
                .unwrap();
            let snapshot = side.metrics.snapshot();
            Counters {
                repairs: snapshot.constant_rate_repairs,
                late_slots: snapshot.constant_rate_late_slots,
                blocked_slots: snapshot.constant_rate_blocked_slots,
                closures: snapshot.constant_rate_closures,
            }
        };
        [finish(self.client).await, finish(self.relay).await]
    }
}

struct Counters {
    repairs: u64,
    late_slots: u64,
    blocked_slots: u64,
    closures: std::collections::BTreeMap<&'static str, u64>,
}

/// Serve lanes with the production workers and return each request unchanged.
async fn echo(mux: StrictMuxTransport, connection: Connection) {
    let StrictMuxTransport {
        outbound,
        mut inbound,
        maximum_lanes,
    } = mux;
    let mut lanes = StrictLanes::new(outbound, maximum_lanes);
    while let Ok(Some(delivery)) = lanes.next(&mut inbound).await {
        if delivery.frame.flags.is_open() {
            let key = (delivery.frame.channel, delivery.frame.lane_id);
            lanes
                .open(key, delivery.frame.class, |io| async move {
                    let (mut read, mut write) = tokio::io::split(io);
                    tokio::io::copy(&mut read, &mut write).await?;
                    write.shutdown().await
                })
                .expect("the harness opens one lane");
        }
        if lanes.route(delivery).is_err() {
            connection.close(1u32.into(), b"lane routing failed");
            break;
        }
    }
    lanes.shutdown().await;
}

const MESSAGE_BYTES: usize = CONSTANT_RATE_MAX_PAYLOAD_BYTES;

fn message(epoch: Instant, sequence: u64) -> Vec<u8> {
    let mut bytes = vec![0x5a; MESSAGE_BYTES];
    bytes[..8].copy_from_slice(&sequence.to_be_bytes());
    let sent = u64::try_from(epoch.elapsed().as_nanos()).unwrap();
    bytes[8..16].copy_from_slice(&sent.to_be_bytes());
    bytes
}

#[derive(Default)]
struct Delivered {
    messages: u64,
    round_trips: Vec<Duration>,
}

/// Send timestamped messages and check that the echo is complete and ordered.
async fn exchange(mut mux: StrictMuxTransport, until: Instant) -> Delivered {
    let epoch = Instant::now();
    let outbound = mux.outbound.clone();
    let send = async move {
        let mut sequence = 0;
        while Instant::now() < until {
            let flags = if sequence == 0 { MuxFlags::OPEN } else { 0 };
            let frame = MuxFrame::new(
                MuxChannel::Vpn,
                AuthenticatedCellClass::Interactive,
                LANE,
                MuxFlags::new(flags).unwrap(),
                message(epoch, sequence),
            )
            .unwrap();
            if outbound.send(frame).await.is_err() {
                return;
            }
            sequence += 1;
        }
    };
    let receive = async {
        let mut delivered = Delivered::default();
        let mut partial = Vec::new();
        while let Ok(Some(delivery)) = tokio::time::timeout_at(
            (until + Duration::from_millis(500)).into(),
            mux.inbound.recv(),
        )
        .await
        {
            assert_eq!(delivery.frame.lane_id, LANE);
            partial.extend_from_slice(&delivery.frame.payload);
            while partial.len() >= MESSAGE_BYTES {
                let rest = partial.split_off(MESSAGE_BYTES);
                let sequence = u64::from_be_bytes(partial[..8].try_into().unwrap());
                assert_eq!(
                    sequence, delivered.messages,
                    "lost, repeated or reordered payload"
                );
                let sent = u64::from_be_bytes(partial[8..16].try_into().unwrap());
                delivered
                    .round_trips
                    .push(epoch.elapsed().saturating_sub(Duration::from_nanos(sent)));
                delivered.messages += 1;
                partial = rest;
            }
        }
        delivered
    };
    tokio::join!(send, receive).1
}

/// Keep every CPU busy for as long as the value lives.
struct Pressure(Arc<AtomicBool>);

impl Pressure {
    fn start(threads_per_cpu: usize) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        for _ in 0..cpus * threads_per_cpu {
            let running = Arc::clone(&running);
            std::thread::spawn(move || {
                while running.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        Self(running)
    }
}

impl Drop for Pressure {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Wait for the end of the traffic. Also return why and when the circuit ended, if that was before
/// `until`.
async fn observe_end<T>(
    traffic: impl Future<Output = T>,
    closed: impl Future<Output = String>,
    from: Instant,
    until: Instant,
) -> (T, Option<(String, Duration)>) {
    tokio::pin!(traffic, closed);
    tokio::select! {
        delivered = &mut traffic => {
            // The lanes end with their circuit, and that can show before the connection closes.
            let early = Instant::now() < until;
            let failure = if early {
                let reason = timeout(Duration::from_secs(5), closed).await;
                Some((reason.unwrap_or_else(|_| "only the lanes ended".to_owned()), from.elapsed()))
            } else {
                None
            };
            (delivered, failure)
        }
        reason = &mut closed => {
            let ended = from.elapsed();
            (traffic.await, Some((reason, ended)))
        }
    }
}

#[tokio::test]
async fn a_circuit_whose_lanes_end_first_has_not_survived() {
    let from = Instant::now();
    let closed = async {
        tokio::task::yield_now().await;
        "closed".to_owned()
    };
    let until = from + Duration::from_secs(60);
    let ((), failure) = observe_end(async {}, closed, from, until).await;
    assert_eq!(failure.expect("an early end").0, "closed");
    let ((), failure) = observe_end(async {}, std::future::pending(), from, from).await;
    assert!(failure.is_none(), "the traffic took its whole time");
}

/// Outcome of one run, with the raw observations for comparisons between runs.
pub(super) struct Outcome {
    pub(super) report: Value,
    observed: [Observation; 2],
}

pub(super) async fn run(scenario: Scenario, duration: Duration, seed: u64) -> Outcome {
    let before = resident_kib();
    let mut session = Session::open(scenario.to_relay, scenario.to_client, seed).await;
    let relay_mux = session.relay_mux.take().unwrap();
    let client_mux = session.client_mux.take().unwrap();
    let server = tokio::spawn(echo(relay_mux, session.relay.connection.clone()));
    tokio::time::sleep(SETTLE).await;
    let settled = session.client.connection.close_reason().is_none();

    let pressure = (scenario.pressure != 0).then(|| Pressure::start(scenario.pressure));
    let from = session.client.socket.restart();
    session.relay.socket.restart();
    let until = from + duration;
    let traffic = async {
        match scenario.load {
            Load::Saturated => exchange(client_mux, until).await,
            Load::Idle => {
                tokio::time::sleep_until(until.into()).await;
                drop(client_mux);
                Delivered::default()
            }
        }
    };
    let closed = async { session.client.connection.closed().await.to_string() };
    let (delivered, failure) = observe_end(traffic, closed, from, until).await;
    drop(pressure);
    let ended = failure
        .as_ref()
        .map_or(until, |(_, elapsed)| from + *elapsed)
        .min(until);
    let peak = resident_kib();
    let paths = [&session.client, &session.relay].map(|side| {
        let stats = side.connection.stats();
        let (departures, faults) = side.socket.observed();
        let seen = Observation::new(&departures, from, ended);
        (seen, faults, stats.path)
    });
    let sides = session.close().await;
    timeout(Duration::from_secs(5), server)
        .await
        .expect("lane workers stop with their circuit")
        .unwrap();

    let seconds = (ended - from).as_secs_f64();
    let mut observed = Vec::new();
    let mut directions = Vec::new();
    for ((seen, faults, path), side) in paths.into_iter().zip(sides) {
        directions.push(json!({
            "observed": (seen.report(TICK)),
            "cells_per_second": (seen.cells as f64 / seconds.max(0.001)),
            "repairs": (side.repairs),
            "late_slots": (side.late_slots),
            "blocked_slots": (side.blocked_slots),
            "closures": (side.closures.into_iter().map(|(name, count)| (name.to_owned(), Value::from(count))).collect::<norito::json::Map>()),
            "path": {
                "offered": (faults.offered),
                "lost": (faults.lost),
                "queue_dropped": (faults.queue_dropped),
                "too_large": (faults.too_large),
                "duplicated": (faults.duplicated),
                "quic_window_bytes": (path.cwnd),
                "quic_lost_packets": (path.lost_packets),
                "quic_congestion_events": (path.congestion_events),
                "quic_mtu": (u64::from(path.current_mtu)),
            },
        }));
        observed.push(seen);
    }
    let bits = delivered.messages as f64 * MESSAGE_BYTES as f64 * 8.0;
    let to_client = directions.pop().unwrap();
    let to_relay = directions.pop().unwrap();
    let report = json!({
        "scenario": (scenario.name),
        "seed": seed,
        "requested_seconds": (duration.as_secs_f64()),
        "observed_seconds": seconds,
        "settled": settled,
        "survived": (failure.is_none() && settled),
        "client_close_reason": (failure.map_or(String::new(), |(reason, _)| reason)),
        "echoed_messages": (delivered.messages),
        "echo_bits_per_second": (bits / seconds.max(0.001)),
        "round_trip": (percentiles(&delivered.round_trips)),
        "resident_kib": { "before": before, "end": peak },
        "to_relay": to_relay,
        "to_client": to_client,
    });
    let Ok(observed) = observed.try_into() else {
        unreachable!("one observation for each direction")
    };
    Outcome { report, observed }
}

/// Compare what an observer sees of two circuits.
fn visible_difference(left: &Outcome, right: &Outcome) -> Value {
    let compare = |direction: usize| {
        let (left, right) = (&left.observed[direction], &right.observed[direction]);
        let small = |seen: &Observation| seen.small as f64 / seen.cells.max(1) as f64;
        json!({
            "samples": (left.intervals.len().min(right.intervals.len()) as u64),
            "interval_distance": (distribution_distance(&left.intervals, &right.intervals)),
            "size_distance": (distribution_distance(&left.sizes, &right.sizes)),
            "acknowledgements_per_cell": [(small(left)), (small(right))],
        })
    };
    json!({ "to_relay": (compare(0)), "to_client": (compare(1)) })
}

/// Measure whether payload shows on the wire. Two idle circuits give the
/// difference that the host alone produces.
pub(super) async fn payload_visibility(duration: Duration, seed: u64) -> Value {
    let link = LinkProfile::CLEAR;
    let circuit = |load| {
        let scenario = Scenario {
            name: "payload-visibility",
            to_relay: link,
            to_client: link,
            load,
            pressure: 0,
        };
        run(scenario, duration, seed)
    };
    // Together, so that a change of host load reaches all three alike.
    let (idle, control, saturated) = tokio::join!(
        circuit(Load::Idle),
        circuit(Load::Idle),
        circuit(Load::Saturated)
    );
    let survived = [&idle, &control, &saturated]
        .iter()
        .all(|outcome| outcome.report["survived"].as_bool() == Some(true));
    json!({
        "scenario": "payload-visibility",
        "survived": survived,
        "idle_against_saturated": (visible_difference(&idle, &saturated)),
        "idle_against_idle": (visible_difference(&idle, &control)),
    })
}

/// Measure the timer that paces the schedule without any transport, and what the system grants to
/// the socket of a listener.
pub(super) async fn host_timer(duration: Duration) -> Value {
    let listener = udp_socket::bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let granted = udp_socket::receive_buffer(&listener).unwrap();
    let start = Instant::now();
    let mut clock = SlotClock::new(TICK, TokioInstant::now());
    let mut wakes: Vec<Instant> = Vec::new();
    let mut missed = 0;
    while start.elapsed() < duration {
        tokio::time::sleep_until(clock.next_slot()).await;
        missed += u64::from(clock.claim(TokioInstant::now()));
        wakes.push(Instant::now());
    }
    let intervals: Vec<_> = wakes.windows(2).map(|pair| pair[1] - pair[0]).collect();
    json!({
        "scenario": "host-timer",
        "missed_slots": missed,
        "interval": (percentiles(&intervals)),
        "receive_buffer_bytes": {
            "granted": (granted as u64),
            "wanted": (udp_socket::BUFFER_BYTES as u64),
        },
    })
}

/// Run `circuits` saturated circuits at once.
pub(super) async fn concurrent(circuits: u64, duration: Duration, seed: u64) -> Value {
    let link = LinkProfile::delayed(25);
    let mut running = JoinSet::new();
    for circuit in 0..circuits {
        let scenario = Scenario {
            name: "concurrent",
            to_relay: link,
            to_client: link,
            load: Load::Saturated,
            pressure: 0,
        };
        running.spawn(run(scenario, duration, seed + circuit));
    }
    let reports: Vec<Value> = running
        .join_all()
        .await
        .into_iter()
        .map(|outcome| outcome.report)
        .collect();
    json!({ "scenario": "concurrent", "circuits": reports })
}

/// Open, use and drop circuits, then check that their tasks are gone.
pub(super) async fn churn(duration: Duration, seed: u64) -> Value {
    let runtime = tokio::runtime::Handle::current();
    let start = Instant::now();
    // The first circuit fills lazily created state.
    drop_circuit(seed, true).await;
    let (tasks, memory) = (runtime.metrics().num_alive_tasks(), resident_kib());
    let mut circuits = 0_u64;
    while start.elapsed() < duration {
        circuits += 1;
        drop_circuit(seed + circuits, circuits.is_multiple_of(2)).await;
    }
    let settled = timeout(Duration::from_secs(5), async {
        while runtime.metrics().num_alive_tasks() > tasks {
            tokio::time::sleep(TICK).await;
        }
    })
    .await
    .is_ok();
    json!({
        "scenario": "churn",
        "circuits": circuits,
        "tasks_released": settled,
        "tasks": { "before": (tasks as u64), "end": (runtime.metrics().num_alive_tasks() as u64) },
        "resident_kib": { "before": memory, "end": (resident_kib()) },
    })
}

/// Abandon a circuit in the middle of an exchange, from either side.
async fn drop_circuit(seed: u64, relay_closes: bool) {
    let mut session = Session::open(LinkProfile::CLEAR, LinkProfile::CLEAR, seed).await;
    let relay_mux = session.relay_mux.take().unwrap();
    let client_mux = session.client_mux.take().unwrap();
    let server = tokio::spawn(echo(relay_mux, session.relay.connection.clone()));
    let until = Instant::now() + 10 * TICK;
    let closing = if relay_closes {
        &session.relay.connection
    } else {
        &session.client.connection
    };
    tokio::join!(exchange(client_mux, until), async {
        tokio::time::sleep_until((until - TICK).into()).await;
        closing.close(0u32.into(), b"abandoned");
    });
    session.close().await;
    timeout(Duration::from_secs(5), server)
        .await
        .expect("lane workers stop with their circuit")
        .unwrap();
}
