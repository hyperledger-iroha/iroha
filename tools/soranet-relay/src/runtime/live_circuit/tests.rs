use super::*;
use crate::{
    capability::{KemAdvertisement, KemId},
    config::CongestionConfig,
    runtime::{
        measurement::tests::{Claim, framed, incentive_log_in},
        shutdown::{Circuits, DrainReport},
        tests::{
            compliance_log_in, compliance_records, secure_test_tempdir, strict_test_identity,
            test_quic_pair,
        },
    },
};
use iroha_crypto::SessionKey;
use std::{any::Any, fs, future::Future};
use tokio::{sync::oneshot, time::sleep};

/// Longer than any test should take, so only a hang reaches it.
const HANG: Duration = Duration::from_secs(120);
/// Long enough to notice what must not happen.
const SHORT: Duration = Duration::from_millis(50);

/// Both ends of a circuit that the relay has accepted and does not serve yet.
struct Scene {
    circuit: LiveCircuit,
    client: Connection,
    records: RecordLayer,
    relay: Relay,
}
/// What the relay keeps after the circuit is gone.
struct Relay {
    resources: MonitorCircuitResources,
    congestion: CongestionController,
    remote: SocketAddr,
    log: PathBuf,
    /// Dropping these closes the endpoints and removes the files.
    _held: Box<dyn Any + Send>,
}

async fn connected() -> (Connection, Connection, (Endpoint, Endpoint)) {
    let dialer = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("client endpoint");
    let transport = RelayRuntime::quic_transport_config(false);
    let (server, dialer, relay, client) = test_quic_pair(dialer, false, transport).await;
    (relay, client, (server, dialer))
}

/// The place of one more circuit in the relay with these `resources`.
pub(in crate::runtime) fn place(
    remote: SocketAddr,
    lease: Option<CongestionLease>,
    resources: &MonitorCircuitResources,
) -> Place {
    let negotiated = NegotiatedCapabilities {
        kem: KemAdvertisement {
            id: KemId::MlKem768,
            required: true,
        },
        signatures: Vec::new(),
        padding: 1_024,
        descriptor_commit: None,
        grease: Vec::new(),
        constant_rate: None,
    };
    let registration = resources.registry.admit(remote, &negotiated);
    let registration = registration.expect("a free place");
    Place::new(registration, lease, remote, resources.clone())
}

/// Set up a circuit. `edit` changes what its relay offers first.
async fn scene(edit: impl FnOnce(&mut MonitorCircuitResources)) -> Scene {
    let (connection, client, endpoints) = connected().await;
    let runtime = strict_test_identity([7; 32]);
    let directory = secure_test_tempdir();
    let (compliance, log) = compliance_log_in(directory.path());
    let mut resources = runtime.circuit_context().monitor_resources([7; 32]);
    resources.compliance = Some(compliance);
    edit(&mut resources);

    let remote = connection.remote_address();
    let congestion = CongestionController::new(CongestionConfig {
        max_circuits_per_client: 1,
        max_active_circuits: 1,
        // Zero would select the default of 200 ms.
        handshake_cooldown_millis: 1,
    });
    let lease = congestion
        .reserve(remote, Instant::now())
        .expect("a free slot")
        .into_lease();
    let layer = |end| RecordLayer::new(SessionKey::new(vec![9; 32]), end).expect("record layer");
    Scene {
        circuit: LiveCircuit {
            connection,
            transport: Transport::Streams(Cover::padding(1_024, Duration::from_millis(20), None)),
            record_layer: Arc::new(layer(RecordEndpoint::Relay)),
            vpn: None,
            place: place(remote, Some(lease), &resources),
        },
        client,
        records: layer(RecordEndpoint::Client),
        relay: Relay {
            resources,
            congestion,
            remote,
            log,
            _held: Box::new((endpoints, directory)),
        },
    }
}

impl Relay {
    /// The relay has no trace of the circuit, except the record that states `reason`.
    async fn assert_released(&self, reason: &str) {
        assert_eq!(self.resources.registry.active_len(), 0);
        // The slot and not the cooldown between two handshakes decides here.
        let later = Instant::now() + Duration::from_secs(1);
        let slot = self.congestion.reserve(self.remote, later);
        slot.expect("the congestion slot is free again");
        let ended = self.records("circuit_closed").await;
        let [ended] = ended.as_slice() else {
            panic!("one end of one circuit, got {ended:?}");
        };
        assert_eq!(ended["reason"].as_str(), Some(reason));
        assert_eq!(ended["active_circuits"].as_u64(), Some(0));
        assert!(ended["lifetime_millis"].as_u64().is_some());
    }

    async fn records(&self, event: &str) -> Vec<norito::json::Value> {
        let log = self.resources.compliance.as_ref().expect("compliance log");
        assert_eq!(log.flush(HANG).await, 0);
        compliance_records(&self.log, event)
    }
}

/// The error code and the text with which the relay closed the connection.
async fn closed_by_relay(client: &Connection) -> (u64, Vec<u8>) {
    match timeout(HANG, client.closed())
        .await
        .expect("a closed circuit")
    {
        quinn::ConnectionError::ApplicationClosed(close) => {
            (close.error_code.into_inner(), close.reason.to_vec())
        }
        other => panic!("the relay did not close the circuit: {other}"),
    }
}

async fn until(what: &str, reached: impl AsyncFn() -> bool) {
    let waiting = async {
        while !reached().await {
            sleep(Duration::from_millis(2)).await;
        }
    };
    timeout(HANG, waiting).await.expect(what);
}

/// Whether `event` has already happened.
async fn already(event: impl Future<Output = ()>) -> bool {
    timeout(Duration::ZERO, event).await.is_ok()
}

#[tokio::test]
async fn a_circuit_ends_with_its_connection() {
    let Scene {
        circuit,
        client,
        relay,
        ..
    } = scene(|_| {}).await;
    let circuits = Circuits::new();
    let served = tokio::spawn(circuit.serve(circuits.signal()));
    let stream = timeout(HANG, client.open_uni()).await.expect("credit");
    stream.expect("the relay serves the circuit");
    client.close(7u32.into(), b"text of the client");
    timeout(HANG, served)
        .await
        .expect("ends")
        .expect("no panic");
    relay.assert_released("closed_by_client").await;
    let log = fs::read_to_string(&relay.log).expect("compliance log");
    assert!(!log.contains("text of the client"));
}

#[tokio::test]
async fn a_cancelled_circuit_still_gives_back_its_place() {
    let Scene {
        circuit,
        client,
        relay,
        ..
    } = scene(|_| {}).await;
    let circuits = Circuits::new();
    let served = tokio::spawn(circuit.serve(circuits.signal()));
    let stream = timeout(HANG, client.open_uni()).await.expect("credit");
    stream.expect("the relay serves the circuit");
    assert_eq!(relay.resources.registry.active_len(), 1);
    served.abort();
    assert!(served.await.expect_err("aborted").is_cancelled());
    relay.assert_released("cancelled").await;
}

#[tokio::test]
async fn a_circuit_that_never_starts_gives_back_its_place() {
    let Scene { circuit, relay, .. } = scene(|_| {}).await;
    drop(circuit);
    relay.assert_released("cancelled").await;
}

#[tokio::test]
async fn an_idle_circuit_does_not_delay_the_relay() {
    let Scene {
        circuit,
        client,
        relay,
        ..
    } = scene(|_| {}).await;
    let mut circuits = Circuits::new();
    circuits.spawn(circuit.serve(circuits.signal()));
    let stream = timeout(HANG, client.open_uni()).await.expect("credit");
    stream.expect("the relay serves the circuit");
    assert_eq!(
        circuits.drain(HANG).await,
        DrainReport {
            open: 1,
            late: 0,
            abandoned: 0
        }
    );
    assert_eq!(
        closed_by_relay(&client).await,
        (0, admission::STOPPING.to_vec())
    );
    relay.assert_released("relay_shutdown").await;
}

#[tokio::test]
async fn a_drain_completes_the_measurement_frame_that_has_begun() {
    let snapshots = secure_test_tempdir();
    let incentives = incentive_log_in(snapshots.path());
    let Scene {
        circuit,
        client,
        records,
        relay,
    } = scene(|resources| resources.incentives = Some(incentives)).await;
    let performance = Arc::clone(&relay.resources.performance);
    let measured = async || {
        let summaries = performance.lock().await.summaries();
        summaries
            .iter()
            .map(|summary| summary.measurement_ids.len())
            .sum::<usize>()
    };
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("current time")
        .as_secs()
        / 3_600;
    let proof = |measurement| {
        let claim = Claim {
            relay_id: relay.resources.relay_id,
            epoch: u32::try_from(epoch).expect("current epoch"),
            measurement,
            ..Claim::default()
        };
        framed(&claim.encode())
    };

    let mut circuits = Circuits::new();
    let signal = circuits.signal();
    circuits.spawn(circuit.serve(circuits.signal()));
    let stream = timeout(HANG, client.open_uni()).await.expect("credit");
    let stream = stream.expect("a measurement stream");
    let keys = records
        .stream(record_stream_context(stream.id()))
        .expect("stream keys");
    let mut stream = RecordWriter::new(stream, keys.sealer);
    let second = proof(2);
    let (begun, rest) = second.split_at(second.len() / 2);
    // One record carries both, so the relay has the first half of the second frame as soon as it
    // has counted the first one.
    let record = [&proof(1), begun].concat();
    stream.write_all(&record).await.expect("first record");
    stream.flush().await.expect("first record");
    until("the first proof counts", async || measured().await == 1).await;

    let drain = tokio::spawn(circuits.drain(HANG));
    signal.draining().await;
    stream.write_all(rest).await.expect("second record");
    stream.flush().await.expect("second record");
    assert_eq!(
        drain.await.expect("drain"),
        DrainReport {
            open: 1,
            late: 0,
            abandoned: 0
        }
    );
    assert_eq!(measured().await, 2, "the frame that had begun counts");
    assert_eq!(
        closed_by_relay(&client).await,
        (0, admission::STOPPING.to_vec())
    );
    relay.assert_released("relay_shutdown").await;
}

#[tokio::test]
async fn a_drain_completes_the_exit_streams_that_are_open() {
    let Scene {
        circuit,
        client,
        records,
        relay,
    } = scene(|_| {}).await;
    let mut circuits = Circuits::new();
    let signal = circuits.signal();
    circuits.spawn(circuit.serve(circuits.signal()));
    let open = async || {
        let (send, receive) = timeout(HANG, client.open_bi())
            .await
            .expect("credit")
            .expect("an exit stream");
        let keys = records
            .stream(record_stream_context(send.id()))
            .expect("stream keys");
        (RecordWriter::new(send, keys.sealer), receive)
    };
    let mut request = [1; RouteOpenFrame::length()];
    (request[0], request[1]) = (ExitStreamTag::KaigiStream.as_u8(), 0);
    let (begun, rest) = request.split_at(10);
    let (mut slow, _slow_answer) = open().await;
    slow.write_all(begun).await.expect("half a request");
    slow.flush().await.expect("half a request");
    // The relay accepts streams in order. It has the slow one once it has answered the next.
    let (mut next, mut answer) = open().await;
    next.write_all(&request).await.expect("a whole request");
    next.flush().await.expect("a whole request");
    let refused = timeout(HANG, answer.read_to_end(1)).await.expect("answer");
    refused.expect_err("this relay has no such route");

    let drain = tokio::spawn(circuits.drain(HANG));
    signal.draining().await;
    slow.write_all(rest).await.expect("the rest of the request");
    slow.flush().await.expect("the rest of the request");
    assert_eq!(
        drain.await.expect("drain"),
        DrainReport {
            open: 1,
            late: 0,
            abandoned: 0
        }
    );
    assert_eq!(
        relay.records("exit_route_rejected").await.len(),
        2,
        "the relay answered both requests"
    );
    relay.assert_released("relay_shutdown").await;
}

#[tokio::test]
async fn a_drain_waits_for_work_until_its_time_is_over() {
    let (connection, _client, _endpoints) = connected().await;
    let mut circuits = Circuits::new();
    let signal = circuits.signal();
    let (release, released) = oneshot::channel::<()>();
    circuits.spawn(async move {
        let _ = released.await;
    });
    let (mut idle, mut busy, mut tunnel) = (JoinSet::new(), JoinSet::new(), JoinSet::new());
    busy.spawn(std::future::pending());
    tunnel.spawn(std::future::pending());
    let serving = ended(&connection, &mut idle, false, &signal);
    assert!(
        timeout(SHORT, serving).await.is_err(),
        "a circuit without work stays open"
    );

    // The time for work lasts until the only circuit of this relay is released.
    let drain = tokio::spawn(circuits.drain(HANG));
    for (work, is_tunnel) in [(&mut idle, false), (&mut tunnel, true)] {
        let end = ended(&connection, work, is_tunnel, &signal);
        assert_eq!(timeout(HANG, end).await.expect("ends"), End::Shutdown);
    }
    let end = ended(&connection, &mut busy, false, &signal);
    tokio::pin!(end);
    assert!(timeout(SHORT, &mut end).await.is_err(), "work goes on");
    assert!(!already(signal.closing()).await);
    release.send(()).expect("the circuit waits");
    assert_eq!(timeout(HANG, end).await.expect("ends"), End::Shutdown);
    assert!(already(signal.closing()).await);
    drain.await.expect("drain");
}

#[tokio::test]
async fn work_that_panics_ends_the_circuit() {
    let (connection, _client, _endpoints) = connected().await;
    let circuits = Circuits::new();
    let mut work = JoinSet::new();
    work.spawn(std::future::pending());
    work.spawn(async { panic!("injected circuit failure") });
    let signal = circuits.signal();
    let end = ended(&connection, &mut work, false, &signal);
    let end = timeout(HANG, end).await.expect("ends");
    assert_eq!(end, End::TaskFailed);
    assert_eq!(end.close(), Some((0, &b"circuit failure"[..])));
}

#[tokio::test(start_paused = true)]
async fn work_that_ignores_the_close_is_cancelled() {
    let held = Arc::new(());
    let guard = Arc::clone(&held);
    let mut work = JoinSet::new();
    work.spawn(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    join(work).await;
    assert_eq!(Arc::strong_count(&held), 1, "nothing runs any more");
}

#[test]
fn the_log_names_every_end_with_a_code_of_the_relay() {
    use quinn::ConnectionError as Error;
    let closed = Error::ApplicationClosed(quinn::ApplicationClose {
        error_code: 0u32.into(),
        reason: Bytes::from_static(b"text of the client"),
    });
    for (end, reason) in [
        (End::Connection(closed), "closed_by_client"),
        (End::Connection(Error::LocallyClosed), "closed_by_relay"),
        (End::Connection(Error::TimedOut), "timed_out"),
        (End::Connection(Error::Reset), "reset"),
        (End::Connection(Error::VersionMismatch), "transport_error"),
        (End::Shutdown, "relay_shutdown"),
        (End::TransportUnavailable, "transport_unavailable"),
        (End::TaskFailed, "task_failed"),
    ] {
        assert_eq!(end.reason(), reason);
        let relay_closes = !matches!(end, End::Connection(_));
        assert_eq!(end.close().is_some(), relay_closes, "{reason}");
    }
}
