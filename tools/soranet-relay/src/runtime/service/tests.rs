use super::*;
use crate::runtime::{
    loopback::LoopbackRelay,
    tests::{
        circuit::{Identity, Member, Puzzle, RELAY_NAME},
        compliance_records, secure_test_tempdir, strict_test_identity,
    },
};
use iroha_crypto::soranet::certificate::{CapabilityToggle::Disabled, RelayCapabilityFlagsV1};
#[cfg(unix)]
use rustix::process::{Signal, getpid, kill_process};
use std::num::NonZeroU32;
use tokio::sync::oneshot;

#[test]
fn kaigi_qualification_never_dials_a_name_or_nonlocal_address() {
    assert!(local_kaigi_hub("wss://127.0.0.1:9200/"));
    for url in [
        "ws://127.0.0.1:9000/",
        "wss://127.0.0.1:0/",
        "wss://localhost:9000/",
        "wss://127.0.0.1.example:9000/",
        "wss://127.0.0.1@192.0.2.1:9000/",
        "wss://192.0.2.1:9000/",
    ] {
        assert!(!local_kaigi_hub(url), "{url}");
    }
}

#[tokio::test]
async fn kaigi_qualification_rejects_other_listeners_before_binding() {
    let mut config = strict_test_identity([7; 32]).config;
    config.mode = RelayMode::Exit;
    config.exit_routing.kaigi_stream = Some(config::KaigiStreamRoutingConfig {
        hubs: vec![config::KaigiHubConfig {
            ws_url: "wss://127.0.0.1:8111/".to_owned(),
            public_key_hex: "00".repeat(32),
            trust_anchor_path: Some("hub.crt".into()),
        }],
        ..Default::default()
    });
    for (listen, admin) in [("0.0.0.0:0", None), ("127.0.0.1:0", Some("127.0.0.1:0"))] {
        config.listen = listen.to_owned();
        config.admin_listen = admin.map(str::to_owned);
        for strict in [false, true] {
            let result =
                RelayRuntime::run_kaigi_loopback(config.clone(), strict, |_| panic!("bound!"))
                    .await;
            assert!(
                matches!(result, Err(RelayError::Config(ConfigError::Routing(message))) if message.contains("qualification"))
            );
        }
    }
}

/// Longer than any test should take, so only a hang reaches it.
const HANG: Duration = Duration::from_secs(180);
const PUZZLE: Puzzle = Puzzle {
    memory_kib: NonZeroU32::new(4 * 1_024).expect("nonzero"),
    time_cost: NonZeroU32::MIN,
};

#[cfg(unix)]
#[tokio::test]
async fn sigterm_stops_the_relay() {
    let stopped = shutdown_signal();
    tokio::pin!(stopped);
    // The first poll installs the handler, without which the signal would end this process.
    let early = timeout(Duration::from_millis(20), &mut stopped).await;
    assert!(early.is_err(), "nobody has stopped the relay");
    // Not with the `kill` program: a child process shares every open file and socket while it
    // starts. The tests that run beside this one would find their ports and locks still taken.
    kill_process(getpid(), Signal::TERM).expect("send the signal");
    let stopped = timeout(HANG, stopped).await.expect("stops");
    stopped.expect("a working signal handler");
}

fn endpoint_of(relay: &RelayRuntime) -> Endpoint {
    let address = SocketAddr::from(([127, 0, 0, 1], 0));
    Endpoint::server(relay.server_config.clone(), address).expect("relay endpoint")
}

fn relay_with_admin(address: SocketAddr) -> RelayRuntime {
    let mut relay = strict_test_identity([7; 32]);
    relay.config.admin_listen = Some(address.to_string());
    relay.admin_authorization = Some(Arc::new(AdminAuthorization {
        token_hash: blake3::hash(b"unused"),
    }));
    relay
}

/// Send one request and return the status line.
async fn ask_admin(address: SocketAddr) -> io::Result<String> {
    let mut stream = TcpStream::connect(address).await?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: relay\r\n\r\n")
        .await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    Ok(answer.lines().next().unwrap_or_default().to_owned())
}

#[tokio::test]
async fn a_taken_admin_address_is_fatal() {
    let taken = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let address = taken.local_addr().expect("address");
    let relay = relay_with_admin(address);
    match relay.bind_admin().await {
        Err(RelayError::Io(error)) => {
            assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
            assert!(error.to_string().contains("admin listener"), "{error}");
        }
        other => panic!("the relay would run without its admin listener: {other:?}"),
    }
    drop(taken);
    let listener = relay.bind_admin().await.expect("the address is free");
    let listener = listener.expect("an admin listener is configured");
    assert_eq!(listener.local_addr().expect("address"), address);
    let without = strict_test_identity([7; 32]);
    assert!(without.bind_admin().await.expect("no error").is_none());
}

#[tokio::test]
async fn the_admin_listener_serves_until_the_relay_has_ended() {
    let relay = relay_with_admin(SocketAddr::from(([127, 0, 0, 1], 0)));
    let admin = relay.bind_admin().await.expect("free port");
    let address = admin.as_ref().expect("admin listener").local_addr();
    let address = address.expect("address");
    let endpoint = endpoint_of(&relay);
    let (stop, stopped) = oneshot::channel::<()>();
    let served = tokio::spawn(async move {
        let stopped = async { stopped.await.map_err(io::Error::other) };
        relay.serve(endpoint, admin, stopped).await
    });
    let answer = timeout(HANG, ask_admin(address)).await.expect("answer");
    assert_eq!(answer.expect("answer"), "HTTP/1.1 401 Unauthorized");
    stop.send(()).expect("the relay serves");
    let ended = timeout(HANG, served).await.expect("ends");
    ended.expect("no panic").expect("an orderly end");
    TcpListener::bind(address)
        .await
        .expect("nothing listens there any more");
}

#[tokio::test]
async fn a_relay_that_cannot_serve_ends_in_order_with_an_error() {
    let relay = strict_test_identity([7; 32]);
    let performance = Arc::clone(&relay.performance);
    let endpoint = endpoint_of(&relay);
    endpoint.close(0u32.into(), b"lost");
    let ended = relay.serve(endpoint, None, std::future::pending());
    let ended = timeout(HANG, ended).await.expect("ends");
    assert!(matches!(ended, Err(RelayError::Quic(_))), "{ended:?}");
    assert_eq!(
        Arc::strong_count(&performance),
        2,
        "the uptime task has ended"
    );

    let relay = strict_test_identity([7; 32]);
    let endpoint = endpoint_of(&relay);
    let failed = async { Err(io::Error::other("no signal handler")) };
    let ended = timeout(HANG, relay.serve(endpoint, None, failed)).await;
    let ended = ended.expect("ends");
    assert!(matches!(ended, Err(RelayError::Io(_))), "{ended:?}");
}

#[tokio::test]
async fn private_reads_drain_together_with_the_circuits() {
    let relay = strict_test_identity([7; 32]);
    let endpoint = endpoint_of(&relay);
    let (told, drains) = oneshot::channel();
    let (finish, finished) = oneshot::channel::<()>();
    let reads = PrivateReads::stand_in(|mut stopping| async move {
        stopping.wait_for(|stop| *stop).await.expect("an owner");
        told.send(()).expect("the test listens");
        finished.await.expect("the last read ends");
    });
    let (stop, stopped) = oneshot::channel::<()>();
    let served = tokio::spawn(async move {
        let stopped = async { stopped.await.map_err(io::Error::other) };
        relay
            .serve_with_reads(endpoint, None, Some(reads), stopped)
            .await
    });
    stop.send(()).expect("the relay serves");
    timeout(HANG, drains).await.expect("told").expect("told");
    assert!(!served.is_finished(), "a private read is still open");
    finish.send(()).expect("the read is open");
    let ended = timeout(HANG, served).await.expect("ends");
    ended.expect("no panic").expect("an orderly end");
}

#[tokio::test]
async fn a_relay_does_not_go_on_without_its_private_reads() {
    let relay = strict_test_identity([7; 32]);
    let endpoint = endpoint_of(&relay);
    let reads = PrivateReads::stand_in(|_| async {});
    let ended = relay.serve_with_reads(endpoint, None, Some(reads), std::future::pending());
    match timeout(HANG, ended).await.expect("ends") {
        Err(RelayError::Io(error)) => {
            assert!(error.to_string().contains("private-read"), "{error}");
        }
        other => panic!("the relay went on: {other:?}"),
    }
}

#[test]
fn the_supervisor_waits_for_the_longest_orderly_end() {
    use crate::runtime::shutdown::{CANCEL_DEADLINE, CLOSE_DEADLINE};
    let circuits = config::ShutdownConfig::default().drain_timeout() + CLOSE_DEADLINE;
    let records = SETTLEMENT_DEADLINE + UPTIME_DEADLINE + FAREWELL_DEADLINE + FLUSH_DEADLINE;
    // The circuits, the expiry sweep of the paid sessions and the admin listener.
    let longest = circuits + records + 3 * CANCEL_DEADLINE;
    let seconds = |file: &str, key: &str| {
        let line = file.lines().find_map(|line| line.trim().strip_prefix(key));
        let value = line.expect(key).trim().trim_end_matches('s');
        Duration::from_secs(value.parse().expect(key))
    };
    for limit in [
        seconds(
            include_str!("../../../deploy/systemd/soranet-relay.service"),
            "TimeoutStopSec=",
        ),
        seconds(
            include_str!("../../../deploy/kubernetes/soranet-relay.yaml"),
            "terminationGracePeriodSeconds:",
        ),
    ] {
        assert!(limit > longest, "{limit:?} cuts off {longest:?}");
    }
}

/// A certified relay that serves, and the directory with its files.
fn serving(
    directory: &Path,
    edit: impl FnOnce(&mut RelayConfig),
) -> (Identity, LoopbackRelay, Arc<Metrics>) {
    let capabilities = RelayCapabilityFlagsV1::new(Disabled, Disabled, Disabled, Disabled);
    let identity = Identity::create(directory, capabilities, PUZZLE);
    let (relay, metrics) = identity.serve(edit).expect("relay");
    (identity, relay, metrics)
}

/// The text with which the relay closed the connection.
async fn close_of_the_relay(connection: &Connection) -> Vec<u8> {
    match timeout(HANG, connection.closed()).await.expect("closed") {
        quinn::ConnectionError::ApplicationClosed(close) => close.reason.to_vec(),
        other => panic!("the relay did not close the connection: {other}"),
    }
}

#[tokio::test]
async fn a_relay_that_stops_records_the_end_of_every_circuit() {
    let directory = secure_test_tempdir();
    let (identity, relay, metrics) = serving(directory.path(), |_| {});
    let mut members = Vec::new();
    for _ in 0..2 {
        let transport = TransportConfig::default();
        let member = Member::connect(&identity, relay.address(), PUZZLE, transport);
        let member = timeout(HANG, member).await.expect("an answer");
        members.push(member.expect("a circuit"));
    }
    // A member is done with its handshake before the relay has admitted the circuit.
    let admitted = async {
        while metrics.snapshot().success < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(HANG, admitted).await.expect("two circuits");
    timeout(HANG, relay.stop()).await.expect("the relay ends");
    // Nothing of the relay is left that could still write.
    let log = directory.path().join("compliance.jsonl");
    assert_eq!(compliance_records(&log, "handshake_accepted").len(), 2);
    let ended = compliance_records(&log, "circuit_closed");
    assert_eq!(ended.len(), 2);
    for record in ended {
        assert_eq!(record["reason"].as_str(), Some("relay_shutdown"));
    }
    for member in &members {
        assert_eq!(
            close_of_the_relay(&member.connection).await,
            admission::STOPPING
        );
    }
    // The durable stores are free for the next relay.
    let (relay, _metrics) = identity.serve(|_| {}).expect("the relay starts again");
    timeout(HANG, relay.stop()).await.expect("the relay ends");
}

#[tokio::test]
async fn a_relay_that_stops_does_not_wait_for_a_silent_client() {
    let directory = secure_test_tempdir();
    let (identity, relay, metrics) = serving(directory.path(), |_| {});
    let endpoint = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("client");
    let config = identity.client_config(TransportConfig::default());
    let connecting = endpoint
        .connect_with(config, relay.address(), RELAY_NAME)
        .expect("valid client");
    let silent = timeout(HANG, connecting).await.expect("an answer");
    let silent = silent.expect("a connection without a circuit");
    timeout(HANG, relay.stop()).await.expect("the relay ends");
    match timeout(HANG, silent.closed()).await.expect("closed") {
        quinn::ConnectionError::ApplicationClosed(close) => {
            assert_eq!(&close.reason[..], admission::STOPPING);
        }
        // QUIC withholds the text while the last TLS message of the client is not confirmed.
        quinn::ConnectionError::ConnectionClosed(close) => {
            let code = quinn::TransportErrorCode::APPLICATION_ERROR;
            assert_eq!(close.error_code, code);
        }
        other => panic!("the relay did not close the connection: {other}"),
    }
    let late = metrics.lifecycle().snapshot().late_circuits;
    assert_eq!(late, 0, "the attempt leaves at once");
}
