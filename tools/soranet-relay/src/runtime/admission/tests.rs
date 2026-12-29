use super::*;
use crate::{
    capability::{KemAdvertisement, KemId},
    config::CongestionConfig,
    runtime::{
        shutdown::Circuits,
        tests::{
            compliance_log_in, compliance_records, secure_test_tempdir, strict_test_identity,
            strict_test_quic_pair, test_quic_endpoints, validated_attempt,
        },
    },
};
use futures_util::FutureExt as _;
use iroha_crypto::SessionKey;
use std::{any::Any, pin::pin};

/// Longer than any test should take, so only a hang reaches it.
const HANG: Duration = Duration::from_secs(120);
/// The shortest pause between two handshakes of one client. Zero would select the default.
const COOLDOWN: Duration = Duration::from_millis(1);

/// One client of a relay that has room for a single circuit.
struct Scene {
    context: CircuitContext,
    connection: Connection,
    client: Connection,
    congestion: CongestionController,
    pending: Arc<preauth::PendingHandshakes>,
    remote: SocketAddr,
    log: PathBuf,
    /// Dropping these closes the endpoints and removes the files.
    _held: Box<dyn Any>,
}
impl Scene {
    async fn new() -> Self {
        let (server, dialer, connection, client) = strict_test_quic_pair().await;
        let mut context = strict_test_identity([7; 32]).circuit_context();
        let directory = secure_test_tempdir();
        let (compliance, log) = compliance_log_in(directory.path());
        let congestion = CongestionController::new(CongestionConfig {
            max_circuits_per_client: 1,
            max_active_circuits: 1,
            handshake_cooldown_millis: 1,
        });
        context.compliance = Some(compliance);
        context.congestion = Some(congestion.clone());
        context.registry = Arc::new(CircuitRegistry::new(1, 1, Arc::clone(&context.metrics)));
        Self {
            context,
            remote: connection.remote_address(),
            connection,
            client,
            congestion,
            pending: preauth::PendingHandshakes::new(1),
            log,
            _held: Box::new((server, dialer, directory)),
        }
    }

    /// Admit a client that has completed the handshake.
    async fn admit(&self) -> Result<LiveCircuit, NotAdmitted> {
        let reservation = self.congestion.reserve(self.remote, Instant::now());
        RelayRuntime::admit_circuit(
            &self.connection,
            &self.context,
            self.remote,
            self.pending.acquire(self.remote).expect("a pending slot"),
            Some(reservation.expect("a free congestion slot")),
            outcome(),
            25,
        )
        .await
    }

    /// Ask for a congestion slot when the pause after the last handshake is over.
    fn congestion_slot(&self) -> Result<Reservation, CongestionError> {
        self.congestion
            .reserve(self.remote, Instant::now() + COOLDOWN)
    }

    /// The relay has kept nothing of the attempt.
    fn assert_released(&self) {
        assert_eq!(self.context.registry.active_len(), 0);
        let slot = self.congestion_slot();
        slot.expect("the congestion slot is free again");
        let slot = self.pending.acquire(self.remote);
        assert!(slot.is_some(), "the pending slot is free again");
    }

    async fn records(&self, event: &str) -> Vec<norito::json::Value> {
        let log = self.context.compliance.as_ref().expect("compliance log");
        assert_eq!(log.flush(HANG).await, 0);
        compliance_records(&self.log, event)
    }

    async fn close_of_the_relay(&self) -> Vec<u8> {
        match timeout(HANG, self.client.closed()).await.expect("closed") {
            quinn::ConnectionError::ApplicationClosed(close) => close.reason.to_vec(),
            other => panic!("the relay did not close the connection: {other}"),
        }
    }
}

fn negotiated() -> NegotiatedCapabilities {
    NegotiatedCapabilities {
        kem: KemAdvertisement {
            id: KemId::MlKem768,
            required: true,
        },
        signatures: Vec::new(),
        padding: 1_024,
        descriptor_commit: None,
        grease: Vec::new(),
        constant_rate: None,
    }
}

fn outcome() -> HandshakeOutcome {
    HandshakeOutcome {
        negotiated: negotiated(),
        session: SessionSecrets {
            session_key: SessionKey::new(vec![9; 32]),
            transcript_hash: [7; 32],
            handshake_suite: HandshakeSuite::Nk3PqForwardSecure,
            strict_constant_rate: false,
            padding_cell_bytes: Some(1024),
            warnings: Vec::new(),
            telemetry_payload: None,
        },
        handshake_bytes: 1,
        puzzle_verify_micros: None,
        vpn: None,
    }
}

#[tokio::test]
async fn an_admitted_circuit_has_its_record_and_counts_once() {
    let scene = Scene::new().await;
    let circuit = scene.admit().await.ok().expect("a circuit");
    assert_eq!(scene.context.registry.active_len(), 1);
    let counted = scene.context.metrics.snapshot();
    assert_eq!(counted.success, 1);
    assert!(
        counted.downgrade_counts.is_empty(),
        "a circuit with NK3, the stronger suite, is no downgrade"
    );
    assert_eq!(scene.records("handshake_accepted").await.len(), 1);
    let refused = scene.congestion_slot().err();
    assert!(
        matches!(
            refused,
            Some(CongestionError::GlobalCircuitCapacity { limit: 1 })
        ),
        "the circuit holds the only congestion slot: {refused:?}"
    );
    assert!(
        scene.pending.acquire(scene.remote).is_some(),
        "a circuit is no pending handshake"
    );
    drop(circuit);
    scene.assert_released();
    assert_eq!(scene.records("circuit_closed").await.len(), 1);
}

#[tokio::test]
async fn a_circuit_without_a_durable_record_is_refused() {
    let mut scene = Scene::new().await;
    scene.context.compliance = Some(Arc::new(ComplianceLogger::on_a_broken_disk()));
    let Err(NotAdmitted::Failure { close, .. }) = scene.admit().await else {
        panic!("the relay served a circuit that is not in its log");
    };
    assert_eq!(close, b"relay unavailable");
    scene.assert_released();
    assert_eq!(scene.context.metrics.snapshot().success, 0);
}

#[tokio::test]
async fn a_full_relay_keeps_nothing_of_the_client_it_refuses() {
    let scene = Scene::new().await;
    let only = scene.context.registry.admit(scene.remote, &negotiated());
    let only = only.expect("the only place");
    let Err(NotAdmitted::Limit(refusal)) = scene.admit().await else {
        panic!("the relay admitted more circuits than it has places");
    };
    assert_eq!(refusal.close, b"capacity exceeded");
    drop(only);
    scene.assert_released();
    assert!(scene.records("handshake_accepted").await.is_empty());
    assert_eq!(scene.context.metrics.snapshot().success, 0);
}

#[tokio::test]
async fn a_stopping_relay_leaves_a_handshake_at_once() {
    let scene = Scene::new().await;
    let circuits = Circuits::new();
    let signal = circuits.signal();
    circuits.drain(Duration::ZERO).await;
    let context = &scene.context;
    let attempt =
        RelayRuntime::begin_validated_handshake(context, scene.remote).expect("within the quota");
    let circuit = RelayRuntime::establish_circuit(
        scene.connection.clone(),
        context,
        scene.remote,
        scene.pending.acquire(scene.remote).expect("a pending slot"),
        &attempt,
        &signal,
    );
    let circuit = timeout(HANG, circuit).await.expect("does not wait");
    assert!(circuit.is_none());
    assert_eq!(scene.close_of_the_relay().await, STOPPING);
    scene.assert_released();
    assert_eq!(
        scene.context.metrics.snapshot().failure,
        0,
        "the client did nothing wrong"
    );
}

#[tokio::test]
async fn a_failed_handshake_is_accounted_for_and_closed_without_a_reason() {
    let scene = Scene::new().await;
    let circuits = Circuits::new();
    let signal = circuits.signal();
    let context = &scene.context;
    // The relay stops reading at the first thing that is wrong with this client.
    let (mut send, _receive) = scene.client.open_bi().await.expect("handshake stream");
    send.write_all(&[0, 3, 1, 2, 3]).await.expect("send");
    let attempt =
        RelayRuntime::begin_validated_handshake(context, scene.remote).expect("within the quota");
    let circuit = RelayRuntime::establish_circuit(
        scene.connection.clone(),
        context,
        scene.remote,
        scene.pending.acquire(scene.remote).expect("a pending slot"),
        &attempt,
        &signal,
    );
    assert!(timeout(HANG, circuit).await.expect("ends").is_none());
    assert_eq!(scene.close_of_the_relay().await, HANDSHAKE_FAILURE);
    scene.assert_released();
    assert_eq!(scene.context.metrics.snapshot().failure, 1);
    assert_eq!(scene.records("handshake_rejected").await.len(), 1);
}

#[test]
fn a_client_learns_only_that_its_handshake_failed() {
    for (error, kind, relay_fault) in [
        (
            HandshakeError::Timeout("client hello"),
            RejectReason::Timeout,
            false,
        ),
        (
            HandshakeError::Pow(pow::Error::Replay),
            RejectReason::Pow,
            false,
        ),
        (
            HandshakeError::Puzzle(puzzle::Error::UnsupportedVersion(9)),
            RejectReason::Pow,
            false,
        ),
        (
            HandshakeError::Token(TokenPolicyError::Unavailable),
            RejectReason::Other,
            true,
        ),
        (
            HandshakeError::Token(TokenPolicyError::Revoked),
            RejectReason::Other,
            false,
        ),
        (
            HandshakeError::ReplayStore("injected failure".to_owned()),
            RejectReason::Other,
            true,
        ),
        (
            HandshakeError::FrameTooLarge(70_000),
            RejectReason::Other,
            false,
        ),
        (
            HandshakeError::TransportTrustExpired,
            RejectReason::Other,
            true,
        ),
    ] {
        let failure = Failure::from(&error);
        assert_eq!(failure.kind, kind, "{error}");
        assert_eq!(failure.close, HANDSHAKE_FAILURE, "{error}");
        assert_eq!(failure.relay_fault, relay_fault, "{error}");
        assert_eq!(failure.pow.is_some(), kind == RejectReason::Pow, "{error}");
        assert!(!failure.reason.is_empty(), "the operator learns more");
    }
}

/// The critical alert on this counter is how an operator learns that nobody can connect.
#[tokio::test]
async fn only_a_fault_of_the_relay_raises_the_alert_counter() {
    let scene = Scene::new().await;
    let context = &scene.context;
    let attempt =
        RelayRuntime::begin_validated_handshake(context, scene.remote).expect("within the quota");
    for (error, faults) in [
        (HandshakeError::Pow(pow::Error::Replay), 0),
        (HandshakeError::ReplayStore("unreadable".to_owned()), 1),
        (HandshakeError::Token(TokenPolicyError::Unavailable), 2),
    ] {
        context.handshake_failed(scene.remote, &attempt, &Failure::from(&error));
        let counted = context.metrics.lifecycle().snapshot().admission_faults;
        assert_eq!(counted, faults, "{error}");
    }
    assert_eq!(context.metrics.snapshot().failure, 3);
}

#[test]
fn text_that_a_client_chooses_reaches_no_log() {
    use quinn::ConnectionError as Error;
    let text = Bytes::from_static(b"text of the client");
    let application = Error::ApplicationClosed(quinn::ApplicationClose {
        error_code: 7u32.into(),
        reason: text.clone(),
    });
    let transport = Error::ConnectionClosed(quinn::ConnectionClose {
        error_code: quinn::TransportErrorCode::PROTOCOL_VIOLATION,
        frame_type: None,
        reason: text,
    });
    for (error, named) in [(application, "code 7"), (transport, "protocol compliance")] {
        assert!(error.to_string().contains("text of the client"));
        let failure = Failure::from(&HandshakeError::Connection(error));
        assert!(!failure.reason.contains("text"), "{}", failure.reason);
        assert!(failure.reason.contains(named), "{}", failure.reason);
    }
}

#[test]
fn a_downgrade_names_its_warnings_to_the_operator() {
    let downgrade = |warnings| Failure::from(&HandshakeError::Downgrade { warnings });
    let plain = downgrade(Vec::new());
    assert_eq!(plain.kind, RejectReason::Downgrade);
    assert_eq!(plain.reason, "downgrade");
    let warning = |message: &str| CapabilityWarning {
        capability_type: 1,
        message: message.to_owned(),
    };
    let warned = downgrade(vec![warning("first"), warning("second")]);
    assert_eq!(warned.reason, "downgrade: first; second");
    assert_eq!(warned.warnings, ["first", "second"]);
    assert_eq!(warned.close, plain.close, "the client learns no warning");
}

#[test]
fn a_refusal_tells_the_client_no_limit_of_the_relay() {
    let refusals = [
        Refusal::from(CongestionError::GlobalCircuitCapacity { limit: 77 }),
        Refusal::from(CongestionError::TooManyCircuits { limit: 77 }),
        Refusal::from(CongestionError::HandshakeCooldown {
            cooldown_millis: 77,
            observed_gap_millis: 5,
        }),
        Refusal::from(CircuitAdmissionError::ConstantRateNeighborCap { limit: 77 }),
        Refusal::from(CircuitAdmissionError::CircuitCapacity { limit: 77 }),
    ];
    for refusal in refusals {
        assert!(refusal.reason.contains("77"), "{}", refusal.reason);
        let told = String::from_utf8_lossy(refusal.close);
        assert!(!told.contains("77"), "{told}");
        assert!(refusal.category.starts_with("throttle."));
        let paced = refusal.scope == ThrottleScope::Cooldown;
        assert_eq!(refusal.audit.is_some(), paced, "{}", refusal.reason);
    }
}

/// The TLS handshake of a client can end in the moment in which the relay begins to stop.
#[tokio::test]
async fn a_client_that_connects_while_the_relay_stops_learns_why() {
    let dialer = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("client");
    let transport = RelayRuntime::quic_transport_config(true);
    let (server, dialer) = test_quic_endpoints(dialer, true, transport);
    let relay = server.local_addr().expect("relay address");
    let client = tokio::spawn(dialer.connect(relay, "relay.test").expect("valid client"));
    let incoming = validated_attempt(&server).await;
    let pending = preauth::PendingHandshakes::new(1);
    let slot = pending.acquire(incoming.remote_address());
    let circuits = Circuits::new();
    let mut attempt = pin!(RelayRuntime::handle_incoming(
        incoming,
        strict_test_identity([7; 32]).circuit_context(),
        slot.expect("a pending slot"),
        circuits.signal(),
    ));
    // The relay accepts the client and does not look again before the stop. Its endpoint
    // completes the handshake meanwhile.
    assert!(attempt.as_mut().now_or_never().is_none());
    let client = timeout(HANG, client).await.expect("an answer");
    let client = client.expect("client task").expect("client QUIC handshake");
    let confirmed = async {
        while client.stats().frame_rx.handshake_done == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    timeout(HANG, confirmed).await.expect("the handshake ends");
    circuits.drain(Duration::ZERO).await;
    timeout(HANG, attempt).await.expect("the attempt ends");
    match timeout(HANG, client.closed()).await.expect("closed") {
        quinn::ConnectionError::ApplicationClosed(close) => {
            assert_eq!(&close.reason[..], STOPPING);
        }
        other => panic!("the relay did not close the connection: {other}"),
    }
}
