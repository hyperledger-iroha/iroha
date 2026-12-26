//! Paid sessions from the first handshake frame to the settlement artifact, with a client and a
//! backend that speak the wire protocol over in-memory and loopback streams.

use std::{fs, os::unix::fs::MetadataExt as _, path::Path, sync::Arc, time::Duration};

use iroha_data_model::soranet::{
    vpn::{
        VPN_DEFAULT_TUNNEL_MTU_BYTES, VpnCellClassV1, VpnCellV1, VpnHelperTicketError,
        VpnHelperTicketV1, VpnPaddedCellV1, VpnSessionReceiptV1,
    },
    vpn_packet::VpnPacketStreamDecoder,
    vpn_session::{
        VPN_SESSION_ATTACH_CONTROL_MAGIC, VPN_SESSION_CLOSE_CONTROL_MAGIC,
        VpnCircuitEndV1 as CircuitEnd, VpnSessionMessageError, VpnSessionOpenV1, VpnSessionTermsV1,
    },
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream},
    net::{UnixListener, UnixStream},
    sync::{Mutex, mpsc},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

use super::{
    super::{
        HandshakeError, RelayRuntime, RelayTransportTrust,
        strict_mux::serve_vpn_lane,
        tests::{strict_test_identity, test_quic_pair},
    },
    service::{CHECKPOINT_INTERVAL, VpnCircuit, VpnOpenError, VpnService},
    stream::{OpenStreamError, VpnTunnelIo},
    test_support::{
        ISSUER_SEED, METERING_SEED, RELAY_SEED, TICKET_LIFETIME_MS, client_cell,
        create_private_directory, framed, key, now_ms, relay_id, socket_directory, ticket,
        ticket_of, trust, voucher_envelope, voucher_payload, wire,
    },
};
use crate::{
    config::VpnConfig, dos::AttemptContext, metrics::Metrics, vpn::VpnOverlay,
    vpn_settlement::VpnSettlementArtifact,
};

const MTU: usize = VPN_DEFAULT_TUNNEL_MTU_BYTES as usize;
/// Longest wait for something that must happen. The machine may be very busy.
const SOON: Duration = Duration::from_secs(60);
const GENEROUS: (u64, u64, u64) = (200_000, 200_000, 30_000);

fn write_private(path: &Path, text: &str) {
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .expect("private fixture file");
}

/// One relay whose durable state survives restarts of the service.
struct Relay {
    directory: TempDir,
    config: VpnConfig,
    metrics: Arc<Metrics>,
    service: Arc<VpnService>,
    backend_streams: mpsc::UnboundedReceiver<UnixStream>,
    /// Aborts the backend when it is dropped.
    backend: JoinSet<()>,
}

impl Relay {
    fn start() -> Self {
        Self::start_with(|_| {})
    }

    fn start_with(change: impl FnOnce(&mut VpnConfig)) -> Self {
        let directory = socket_directory();
        let path = |name: &str| directory.path().join(name);
        let issuer = key(ISSUER_SEED);
        let (_, issuer_bytes) = issuer.public_key().try_to_bytes().expect("issuer key");
        write_private(&path("issuer"), &hex::encode(issuer_bytes));
        write_private(&path("secret"), &"42".repeat(32));
        create_private_directory(&path("spool"));
        let listener = UnixListener::bind(path("backend")).expect("backend socket");
        fs::set_permissions(
            path("backend"),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .expect("backend socket mode");
        let owner = fs::metadata(path("backend")).expect("backend socket owner");
        let mut config = VpnConfig {
            enabled: true,
            helper_ticket_issuer_public_key_path: Some(path("issuer")),
            helper_ticket_replay_store_path: path("spent.norito"),
            backend_endpoint: Some(format!("unix:{}", path("backend").display())),
            backend_expected_uid: Some(owner.uid()),
            backend_expected_gid: Some(owner.gid()),
            backend_bootstrap_secret_path: Some(path("secret")),
            receipt_spool_dir: Some(path("spool")),
            usage_voucher_max_age_ms: 30_000,
            ..VpnConfig::default()
        };
        change(&mut config);
        let metrics = Arc::new(Metrics::new());
        let service = Self::service(&config, &metrics, now_ms());
        let (sender, backend_streams) = mpsc::unbounded_channel();
        let mut backend = JoinSet::new();
        backend.spawn(run_backend(listener, sender));
        Self {
            directory,
            config,
            metrics,
            service,
            backend_streams,
            backend,
        }
    }

    fn service(config: &VpnConfig, metrics: &Arc<Metrics>, now_ms: u64) -> Arc<VpnService> {
        let overlay = VpnOverlay::try_from_config(config.clone()).expect("VPN configuration");
        VpnService::open_at(
            Arc::new(overlay),
            Arc::clone(metrics),
            relay_id(),
            Arc::new(key(RELAY_SEED)),
            now_ms,
        )
        .expect("open the paid-session service")
    }

    /// Start again from the files alone. Every circuit must be gone.
    fn restart(self) -> Self {
        self.restart_at(now_ms())
    }

    fn restart_at(self, now_ms: u64) -> Self {
        let Self {
            directory,
            config,
            metrics,
            service,
            backend_streams,
            backend,
        } = self;
        assert_eq!(Arc::strong_count(&service), 1, "a circuit is still alive");
        drop(service);
        let service = Self::service(&config, &metrics, now_ms);
        Self {
            directory,
            config,
            metrics,
            service,
            backend_streams,
            backend,
        }
    }

    async fn backend_stream(&mut self) -> UnixStream {
        timeout(SOON, self.backend_streams.recv())
            .await
            .expect("the relay contacts the backend")
            .expect("backend is running")
    }

    fn artifacts(&self) -> Vec<VpnSessionReceiptV1> {
        let mut receipts = Vec::new();
        for entry in fs::read_dir(self.directory.path().join("spool")).expect("spool") {
            let path = entry.expect("spool entry").path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let bytes = fs::read(&path).expect("artifact");
                let (_, evidence) = VpnSettlementArtifact::from_json(&bytes).expect("valid");
                receipts.push(evidence.receipt.receipt);
            }
        }
        receipts
    }

    /// Inode of the only live record.
    fn live_record(&self) -> u64 {
        let mut records = fs::read_dir(self.directory.path().join("spool"))
            .expect("spool")
            .map(|entry| entry.expect("spool entry"))
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".wal"));
        let record = records.next().expect("a live record");
        assert!(records.next().is_none(), "more than one live record");
        record.metadata().expect("live record").ino()
    }

    fn live_records(&self) -> usize {
        fs::read_dir(self.directory.path().join("spool"))
            .expect("spool")
            .filter(|entry| {
                let name = entry.as_ref().expect("spool entry").file_name();
                name.to_string_lossy().ends_with(".wal")
            })
            .count()
    }

    /// Open a circuit up to the point where the QUIC handshake has finished.
    async fn open(
        &self,
        ticket: &VpnHelperTicketV1,
        attempt: u64,
    ) -> Result<(Circuit, Client), VpnOpenError> {
        self.handshake(&Hello::new(ticket, attempt), ticket).await
    }

    async fn handshake(
        &self,
        hello: &Hello,
        ticket: &VpnHelperTicketV1,
    ) -> Result<(Circuit, Client), VpnOpenError> {
        let mut pending = self
            .service
            .verify_open_at(&hello.frame, &trust(u64::MAX), now_ms())
            .await?;
        pending.verify_client_hello(&hello.client_hello_hash)?;
        let mut circuit = pending.into_circuit();
        let (relay_io, client_io) = tokio::io::duplex(64 * 1_024);
        let task = tokio::spawn(async move {
            let end = circuit.serve(VpnTunnelIo::Strict(relay_io)).await;
            circuit.finish().await;
            end
        });
        Ok((Circuit(task), Client::new(client_io, ticket)))
    }

    /// Open a circuit, attach it and pay for its start.
    async fn connect(
        &mut self,
        ticket: &VpnHelperTicketV1,
        attempt: u64,
        voucher_sequence: u64,
        (ingress, egress, active_ms): (u64, u64, u64),
    ) -> (Circuit, Client, VpnSessionTermsV1, UnixStream) {
        let (circuit, mut client) = self.open(ticket, attempt).await.expect("open circuit");
        let terms = client.attach().await;
        client
            .pay(voucher_sequence, ingress, egress, active_ms)
            .await;
        let backend = self.backend_stream().await;
        (circuit, client, terms, backend)
    }
}

/// Accept every bootstrap and hand the stream to the test.
async fn run_backend(listener: UnixListener, streams: mpsc::UnboundedSender<UnixStream>) {
    loop {
        let (mut stream, _) = listener.accept().await.expect("backend accept");
        let mut header = [0_u8; 10];
        stream
            .read_exact(&mut header)
            .await
            .expect("bootstrap header");
        assert_eq!(&header[..8], b"SVPNBE1\0");
        let mut body = vec![0_u8; usize::from(u16::from_be_bytes([header[8], header[9]]))];
        stream.read_exact(&mut body).await.expect("bootstrap body");
        stream.write_all(&[1, 0, 0]).await.expect("ready status");
        if streams.send(stream).is_err() {
            return;
        }
    }
}

/// The two handshake values that a network observer could record and replay.
struct Hello {
    frame: Vec<u8>,
    client_hello_hash: [u8; 32],
}

impl Hello {
    fn new(ticket: &VpnHelperTicketV1, attempt: u64) -> Self {
        Self::signed(ticket, attempt, now_ms(), METERING_SEED)
    }

    fn signed(ticket: &VpnHelperTicketV1, attempt: u64, issued_at_ms: u64, seed: u8) -> Self {
        let client_hello_hash = *blake3::hash(&attempt.to_be_bytes()).as_bytes();
        let frame = VpnSessionOpenV1::try_sign(
            ticket.to_bytes(key(ISSUER_SEED).private_key()).as_ref(),
            attempt,
            issued_at_ms,
            &client_hello_hash,
            key(seed).private_key(),
        )
        .expect("session-open request")
        .to_frame()
        .to_vec();
        Self {
            frame,
            client_hello_hash,
        }
    }
}

/// A circuit that is being served.
struct Circuit(JoinHandle<CircuitEnd>);

impl Circuit {
    /// Reason with which the relay ended the circuit, after its usage was saved.
    async fn ended(self) -> CircuitEnd {
        timeout(SOON, self.0)
            .await
            .expect("the circuit ends")
            .expect("circuit task")
    }

    /// Which of the two reasons applies depends on how fast the machine is.
    async fn ended_unattached(self) {
        let end = self.ended().await;
        assert!(
            matches!(end, CircuitEnd::Superseded | CircuitEnd::NotAttached),
            "{end}"
        );
    }
}

struct Client {
    stream: DuplexStream,
    ticket: VpnHelperTicketV1,
    sequence: u64,
    packets: VpnPacketStreamDecoder,
}

impl Client {
    fn new(stream: DuplexStream, ticket: &VpnHelperTicketV1) -> Self {
        Self {
            stream,
            ticket: ticket.clone(),
            sequence: 0,
            packets: VpnPacketStreamDecoder::new(MTU),
        }
    }

    async fn send(&mut self, class: VpnCellClassV1, payload: &[u8]) {
        let frame = client_cell(&self.ticket, self.sequence, class, payload);
        self.sequence += 1;
        self.stream
            .write_all(VpnPaddedCellV1::as_ref(&frame))
            .await
            .expect("send cell");
    }

    /// Next cell from the relay, or `None` at the end of the stream.
    async fn receive(&mut self) -> Option<VpnCellV1> {
        let mut frame = VpnPaddedCellV1::zeroed();
        let read = timeout(SOON, self.stream.read_exact(frame.as_mut()))
            .await
            .expect("the relay answers");
        read.ok()?;
        Some(frame.parse().expect("relay cell"))
    }

    async fn attach(&mut self) -> VpnSessionTermsV1 {
        self.send(VpnCellClassV1::Control, VPN_SESSION_ATTACH_CONTROL_MAGIC)
            .await;
        let cell = self.receive().await.expect("session terms");
        assert_eq!(cell.header.class, VpnCellClassV1::Control);
        let terms = VpnSessionTermsV1::from_control_payload(&cell.payload).expect("terms");
        terms.verify(&self.ticket).expect("authorized usage");
        terms
    }

    async fn pay(&mut self, sequence: u64, ingress: u64, egress: u64, active_ms: u64) {
        let envelope = voucher_envelope(
            &self.ticket,
            METERING_SEED,
            sequence,
            ingress,
            egress,
            active_ms,
        );
        self.send(VpnCellClassV1::Control, &voucher_payload(&envelope))
            .await;
    }

    async fn send_packet(&mut self, length: usize) {
        for chunk in framed(length).chunks(VpnCellV1::max_payload_len()) {
            self.send(VpnCellClassV1::Data, chunk).await;
        }
    }

    /// Length of the next packet from the relay, or `None` at the end of the stream.
    async fn receive_packet(&mut self) -> Option<usize> {
        loop {
            if let Some(packet) = self.packets.next_packet().expect("packet stream") {
                let length = packet.packet().len();
                assert_eq!(packet.framed(), framed(length));
                return Some(length);
            }
            let cell = self.receive().await?;
            assert_eq!(cell.header.class, VpnCellClassV1::Data);
            self.packets.push(&cell.payload);
        }
    }

    async fn close(&mut self) {
        self.send(VpnCellClassV1::Control, VPN_SESSION_CLOSE_CONTROL_MAGIC)
            .await;
    }
}

async fn receive_at_backend(backend: &mut UnixStream, length: usize) {
    let mut packet = vec![0_u8; 2 + length];
    timeout(SOON, backend.read_exact(&mut packet))
        .await
        .expect("packet reaches the backend")
        .expect("backend stream");
    assert_eq!(packet, framed(length));
}

async fn send_from_backend(backend: &mut UnixStream, length: usize) {
    backend
        .write_all(&framed(length))
        .await
        .expect("backend packet");
}

#[tokio::test]
async fn packets_up_to_the_tunnel_mtu_cross_in_both_directions_and_larger_ones_are_refused() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    let lengths = [20, 980, 981, 983, MTU];
    for length in lengths {
        client.send_packet(length).await;
        receive_at_backend(&mut backend, length).await;
        send_from_backend(&mut backend, length).await;
        assert_eq!(client.receive_packet().await, Some(length));
    }
    let oversized = &framed(MTU + 1)[..VpnCellV1::max_payload_len()];
    client.send(VpnCellClassV1::Data, oversized).await;
    assert_eq!(circuit.ended().await, CircuitEnd::ProtocolViolation);

    let (circuit, mut client, terms, mut backend) = relay.connect(&ticket, 2, 2, GENEROUS).await;
    let bytes = u64::try_from(lengths.iter().sum::<usize>()).expect("bytes");
    assert_eq!(terms.used_ingress_bytes, bytes);
    assert_eq!(terms.used_egress_bytes, bytes);
    send_from_backend(&mut backend, MTU + 1).await;
    assert_eq!(client.receive_packet().await, None);
    assert_eq!(circuit.ended().await, CircuitEnd::ProtocolViolation);
}

#[tokio::test]
async fn a_circuit_admitted_before_the_settlement_is_refused_after_it() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    client.send_packet(300).await;
    receive_at_backend(&mut backend, 300).await;
    drop(client);
    assert_eq!(circuit.ended().await, CircuitEnd::StreamEnded);

    // The test takes the place of the first circuit, whose end is about to settle the session.
    let session = relay
        .service
        .session(&ticket.session_id)
        .expect("resumable session");
    let seat = session.seat_to_serve().await.expect("free seat");
    let (circuit, mut client) = relay.open(&ticket, 2).await.expect("open circuit");
    client
        .send(VpnCellClassV1::Control, VPN_SESSION_ATTACH_CONTROL_MAGIC)
        .await;
    client.pay(2, 200_000, 200_000, 30_000).await;
    client.send_packet(700).await;
    let mut attempt = session.attempt.subscribe();
    timeout(SOON, attempt.wait_for(|attempt| *attempt == 2))
        .await
        .expect("the second circuit is admitted")
        .expect("session");
    relay.service.settle(seat).await;

    assert!(client.receive().await.is_none(), "no terms and no service");
    assert_eq!(circuit.ended().await, CircuitEnd::TicketRefused);
    assert!(
        relay.backend_streams.try_recv().is_err(),
        "the backend is not contacted"
    );
    let used = session.meter.ledger().terms(tokio::time::Instant::now());
    assert_eq!((used.used_ingress_bytes, used.used_egress_bytes), (300, 0));
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!((receipt.ingress_bytes, receipt.egress_bytes), (300, 0));
    assert_eq!(relay.live_records(), 0);
}

#[tokio::test]
async fn saving_a_settled_session_ends_its_circuit() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, client, _, _backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    drop(client);
    circuit.ended().await;
    let session = relay
        .service
        .session(&ticket.session_id)
        .expect("resumable session");
    let seat = session.seat_to_serve().await.expect("free seat");
    relay.service.settle(seat).await;
    // Nothing was used since the last checkpoint, so there is nothing to write.
    tokio::time::pause();
    let error = timeout(2 * CHECKPOINT_INTERVAL, relay.service.keep_saved(&session))
        .await
        .expect("the checkpoint reports the settlement");
    assert_eq!(error.circuit_end(), CircuitEnd::TicketRefused);
}

#[tokio::test]
async fn a_resumed_session_settles_the_usage_of_all_its_circuits_once() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, terms, mut backend) = relay.connect(&ticket, 7, 1, GENEROUS).await;
    assert_eq!((terms.used_ingress_bytes, terms.used_egress_bytes), (0, 0));
    client.send_packet(300).await;
    receive_at_backend(&mut backend, 300).await;
    send_from_backend(&mut backend, 500).await;
    assert_eq!(client.receive_packet().await, Some(500));
    drop(client);
    assert_eq!(circuit.ended().await, CircuitEnd::StreamEnded);
    assert!(
        relay.artifacts().is_empty(),
        "a lost circuit settles nothing"
    );

    // The usage also survives a restart of the relay.
    let mut relay = relay.restart();
    let (circuit, mut client, terms, mut backend) = relay.connect(&ticket, 8, 2, GENEROUS).await;
    assert_eq!(
        (terms.used_ingress_bytes, terms.used_egress_bytes),
        (300, 500)
    );
    assert_eq!(terms.newest_voucher.expect("voucher").body.sequence, 1);
    send_from_backend(&mut backend, 40).await;
    assert_eq!(client.receive_packet().await, Some(40));
    client.close().await;
    assert_eq!(circuit.ended().await, CircuitEnd::Closed);

    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!((receipt.ingress_bytes, receipt.egress_bytes), (300, 540));
    assert_eq!(receipt.highest_voucher_sequence, 2);
    assert!(receipt.started_at_ms >= ticket.valid_after_ms);
    assert_eq!(relay.live_records(), 0);
    assert_eq!(relay.metrics.snapshot().vpn_sessions, 1);
    assert!(matches!(
        relay.open(&ticket, 9).await,
        Err(VpnOpenError::Ticket(VpnHelperTicketError::Replayed))
    ));
}

#[tokio::test]
async fn a_newer_circuit_takes_the_session_over_from_a_lingering_one() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (old, mut old_client, _, mut old_backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    old_client.send_packet(100).await;
    receive_at_backend(&mut old_backend, 100).await;
    // The old connection is still open, as after a change of the client's network.
    let (circuit, mut client, terms, mut backend) = relay.connect(&ticket, 2, 2, GENEROUS).await;
    assert_eq!(old.ended().await, CircuitEnd::Superseded);
    assert_eq!(terms.used_ingress_bytes, 100);
    let mut rest = Vec::new();
    timeout(SOON, old_backend.read_to_end(&mut rest))
        .await
        .expect("the old backend stream ends")
        .expect("backend stream");
    assert!(rest.is_empty());
    client.send_packet(60).await;
    receive_at_backend(&mut backend, 60).await;
    client.close().await;
    assert_eq!(circuit.ended().await, CircuitEnd::Closed);
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.ingress_bytes, 160);
}

#[tokio::test]
async fn replaying_a_captured_handshake_changes_nothing() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    // The attacker has the frames of an attempt that never attached, but not the circuit keys.
    let captured = Hello::new(&ticket, 5);
    let mut held: Vec<(Circuit, Client)> = Vec::new();
    for _ in 0..50 {
        match relay.handshake(&captured, &ticket).await {
            Ok(circuit) => {
                assert!(
                    held.iter().all(|(circuit, _)| circuit.0.is_finished()),
                    "a ticket holds one unattached circuit at a time"
                );
                held.push(circuit);
            }
            Err(VpnOpenError::StaleAttempt) => {}
            Err(error) => panic!("unexpected refusal: {error}"),
        }
    }
    assert_eq!(relay.live_records(), 0, "the ticket stays unspent");

    // The payer connects at once and displaces the replayed circuit.
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 6, 1, GENEROUS).await;
    let (replayed, _io) = held.pop().expect("replayed circuit");
    replayed.ended_unattached().await;
    for attempt in [&captured, &Hello::new(&ticket, 6)] {
        assert!(matches!(
            relay.handshake(attempt, &ticket).await,
            Err(VpnOpenError::StaleAttempt)
        ));
    }
    // Frames of a newer attempt that was recorded before it attached do not disturb the session.
    let newer = Hello::new(&ticket, 9);
    let (replayed, io) = relay.handshake(&newer, &ticket).await.expect("pending");
    client.send_packet(70).await;
    receive_at_backend(&mut backend, 70).await;
    // Another customer still gets service.
    let other = ticket_of([0x5b; 16], now_ms());
    let (other_circuit, other_client, _, _other_backend) =
        relay.connect(&other, 1, 1, GENEROUS).await;
    drop((io, other_client));
    replayed.ended_unattached().await;
    assert_eq!(other_circuit.ended().await, CircuitEnd::StreamEnded);

    client.send_packet(80).await;
    receive_at_backend(&mut backend, 80).await;
    drop(client);
    circuit.ended().await;
    let mut relay = relay.restart();
    // Attempt 7 is above the stored 6 and would be refused if a replay had stored 9.
    let (circuit, client, terms, _backend) = relay.connect(&ticket, 7, 2, GENEROUS).await;
    assert_eq!(terms.used_ingress_bytes, 150);
    drop(client);
    circuit.ended().await;
}

#[tokio::test]
async fn open_requests_are_refused_unless_every_bound_value_matches() {
    let relay = Relay::start();
    let opened = now_ms();
    let ticket = ticket(opened);
    let refusal = async |hello: &Hello| {
        relay
            .handshake(hello, &ticket)
            .await
            .err()
            .expect("the request must be refused")
    };
    assert!(matches!(
        refusal(&Hello::signed(&ticket, 1, opened, METERING_SEED + 1)).await,
        VpnOpenError::Message(VpnSessionMessageError::Signature)
    ));
    let mut other_hello = Hello::new(&ticket, 1);
    other_hello.client_hello_hash[0] ^= 1;
    assert!(matches!(
        refusal(&other_hello).await,
        VpnOpenError::Message(VpnSessionMessageError::Signature)
    ));
    for issued_at_ms in [opened - 60_000, opened + 60_000] {
        assert!(matches!(
            refusal(&Hello::signed(&ticket, 1, issued_at_ms, METERING_SEED)).await,
            VpnOpenError::ClockSkew(_)
        ));
    }
    let mut foreign = ticket.clone();
    foreign.relay_id = [9; 32];
    assert!(matches!(
        refusal(&Hello::new(&foreign, 1)).await,
        VpnOpenError::Ticket(VpnHelperTicketError::InvalidRelay)
    ));
    assert!(matches!(
        refusal(&Hello::new(
            &ticket_of([1; 16], opened - TICKET_LIFETIME_MS),
            1
        ))
        .await,
        VpnOpenError::Ticket(VpnHelperTicketError::Expired { .. })
    ));
    assert!(matches!(
        refusal(&Hello::new(&ticket_of([1; 16], opened + 60_000), 1)).await,
        VpnOpenError::NotYetValid
    ));
    for extra_ms in [1, 3_600_000] {
        let long = VpnHelperTicketV1 {
            expires_at_ms: ticket.expires_at_ms + extra_ms,
            ..ticket.clone()
        };
        assert!(matches!(
            refusal(&Hello::new(&long, 1)).await,
            VpnOpenError::Lifetime
        ));
    }
    let untrusted = relay
        .service
        .verify_open_at(
            &Hello::new(&ticket, 1).frame,
            &trust(ticket.expires_at_ms - 1),
            opened,
        )
        .await;
    assert!(matches!(untrusted.err(), Some(VpnOpenError::OutlivesTrust)));
    relay
        .service
        .verify_open_at(
            &Hello::new(&ticket, 1).frame,
            &trust(ticket.expires_at_ms),
            opened,
        )
        .await
        .expect("the ticket may end together with the trust");
    let unknown = relay
        .service
        .verify_open(&Hello::new(&ticket, 1).frame, None)
        .await;
    assert!(matches!(unknown.err(), Some(VpnOpenError::NoTrust)));
    assert_eq!(relay.live_records(), 0);
    assert!(
        relay.open(&ticket, 1).await.is_ok(),
        "no refusal spent the ticket"
    );
}

#[test]
fn the_handshake_binding_matches_its_wire_vector_and_covers_the_trust() {
    let ticket = wire("ticket");
    let binding = |trust: &RelayTransportTrust, commit: u8| {
        trust
            .vpn_pins(&[0x55; 32], &[commit; 32])
            .handshake_binding(&ticket)
    };
    let trust = trust(0);
    let expected = binding(&trust, 0x03);
    assert_eq!(expected.as_slice(), wire("handshake_binding"));
    assert_ne!(binding(&trust, 0x04), expected);
    let changes: [fn(&mut RelayTransportTrust); 6] = [
        |trust| trust.quic_multiaddr.push('x'),
        |trust| trust.tls_server_name.push('x'),
        |trust| trust.relay_mldsa65_public_key[0] ^= 1,
        |trust| trust.tls_spki_sha256[0] ^= 1,
        |trust| trust.relay_certificate_sha256[0] ^= 1,
        |trust| trust.directory_snapshot_digest[0] ^= 1,
    ];
    for change in changes {
        let mut changed = (*trust).clone();
        change(&mut changed);
        assert_ne!(binding(&changed, 0x03), expected);
    }
}

/// Send a session-open frame over QUIC, without a client hello. When it has arrived, run the
/// handshake of the relay together with `meanwhile`.
async fn handshake_over_quic(
    relay: &Relay,
    frame: &[u8],
    meanwhile: impl Future<Output = ()>,
) -> (HandshakeError, AttemptContext) {
    let runtime = strict_test_identity([7; 32]);
    let mut context = runtime.circuit_context();
    context.vpn = Some(Arc::clone(&relay.service));
    context.transport_trust = Some(Arc::new(RelayTransportTrust {
        tls_server_name: "relay.test".to_owned(),
        ..(*trust(u64::MAX)).clone()
    }));
    let dialer = quinn::Endpoint::client(([127, 0, 0, 1], 0).into()).expect("client endpoint");
    let transport = RelayRuntime::quic_transport_config(false);
    let (_server, _dialer, connection, client) = test_quic_pair(dialer, false, transport).await;
    let attempt = RelayRuntime::begin_validated_handshake(&context, connection.remote_address())
        .expect("an attempt within the quota");

    let (mut send, _recv) = client.open_bi().await.expect("handshake stream");
    let length = u16::try_from(frame.len()).expect("frame length");
    send.write_all(&length.to_be_bytes()).await.expect("length");
    send.write_all(frame).await.expect("session-open frame");
    send.finish().expect("no client hello follows");
    send.stopped().await.expect("the relay has the frame");
    let handshake = RelayRuntime::perform_handshake(&connection, &context, &attempt);
    let (refused, ()) = tokio::join!(handshake, meanwhile);
    let error = refused.err().expect("the client hello is missing");
    (error, attempt)
}

/// The client has not even sent its hello, so the relay did no work for the bearer of the ticket.
#[tokio::test]
async fn a_refused_request_ends_the_handshake_before_the_client_hello() {
    let relay = Relay::start();
    let expired = ticket(now_ms() - 2 * TICKET_LIFETIME_MS);
    let frame = Hello::new(&expired, 1).frame;
    let (error, _) = handshake_over_quic(&relay, &frame, async {}).await;
    assert!(matches!(
        error,
        HandshakeError::Vpn(error) if error.circuit_end() == CircuitEnd::Expired
    ));
}

/// Otherwise a slow disk of the relay would earn a paying client the penalty for slow clients.
#[tokio::test]
async fn the_client_does_not_pay_for_a_busy_ledger() {
    const BUSY: Duration = Duration::from_millis(400);
    let relay = Relay::start();
    let frame = Hello::new(&ticket(now_ms()), 1).frame;
    let busy = relay.service.store.occupy_for_test();
    let (error, attempt) = handshake_over_quic(&relay, &frame, async {
        tokio::time::sleep(BUSY).await;
        drop(busy);
    })
    .await;
    assert!(!matches!(error, HandshakeError::Vpn(_)), "{error}");
    let counted = attempt.relay_work_time();
    assert!(counted >= BUSY / 4, "{counted:?}");
}

#[tokio::test]
async fn a_client_clock_within_the_allowance_opens_a_ticket_that_is_not_valid_yet() {
    let relay = Relay::start();
    let ahead = now_ms() + 4_000;
    let ticket = ticket(ahead);
    let hello = Hello::signed(&ticket, 1, ahead, METERING_SEED);
    let (_circuit, mut client) = relay
        .handshake(&hello, &ticket)
        .await
        .expect("a clock 4 s ahead is accepted");
    client.attach().await;
}

#[tokio::test]
async fn missing_credit_pauses_the_backend_and_the_next_voucher_continues() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) =
        relay.connect(&ticket, 1, 1, (1_000, 1_000, 30_000)).await;
    for length in [600, 400, 500] {
        send_from_backend(&mut backend, length).await;
    }
    assert_eq!(client.receive_packet().await, Some(600));
    assert_eq!(client.receive_packet().await, Some(400));
    assert!(
        timeout(Duration::from_millis(300), client.stream.read_u8())
            .await
            .is_err(),
        "unpaid packets must wait"
    );
    client.pay(2, 1_000, 1_500, 30_000).await;
    assert_eq!(client.receive_packet().await, Some(500));
    drop(client);
    assert_eq!(circuit.ended().await, CircuitEnd::StreamEnded);
}

#[tokio::test]
async fn a_client_that_stops_paying_loses_the_circuit_but_not_the_session() {
    let mut relay = Relay::start_with(|config| config.usage_voucher_max_age_ms = 2_000);
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, _backend) =
        relay.connect(&ticket, 1, 1, (1_000, 1_000, 1_000)).await;
    let started = std::time::Instant::now();
    assert_eq!(client.receive_packet().await, None);
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "no grace period"
    );
    assert_eq!(circuit.ended().await, CircuitEnd::CreditExhausted);
    let (circuit, client, terms, _backend) =
        relay.connect(&ticket, 2, 2, (1_000, 1_000, 3_000)).await;
    assert_eq!(terms.used_active_ms, 1_000, "unpaid time is not charged");
    drop(client);
    circuit.ended().await;
}

#[tokio::test]
async fn sessions_outlast_the_former_limit_of_256_vouchers() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    for sequence in 2..=300 {
        client.pay(sequence, 200_000, 200_000, 30_000).await;
    }
    client.send_packet(90).await;
    receive_at_backend(&mut backend, 90).await;
    client.close().await;
    assert_eq!(circuit.ended().await, CircuitEnd::Closed);
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.highest_voucher_sequence, 300);
}

#[tokio::test]
async fn a_backend_whose_folder_has_gone_ends_the_circuit() {
    let relay = Relay::start_with(|config| {
        let spool = config.receipt_spool_dir.as_ref().expect("spool");
        let folder = spool.with_file_name("run");
        create_private_directory(&folder);
        config.backend_endpoint = Some(format!("unix:{}", folder.join("backend").display()));
    });
    fs::remove_dir(relay.directory.path().join("run")).expect("remove the folder");
    let ticket = ticket(now_ms());
    let (circuit, mut client) = relay.open(&ticket, 1).await.expect("open");
    client.attach().await;
    client.pay(1, 1_000, 1_000, 30_000).await;
    assert_eq!(circuit.ended().await, CircuitEnd::BackendUnavailable);
}

#[tokio::test]
async fn a_silent_backend_ends_the_circuit_after_the_start_limit() {
    let mut relay = Relay::start();
    // Replace the accepting backend by one that never answers.
    relay.backend.abort_all();
    let path = relay.directory.path().join("backend");
    fs::remove_file(&path).expect("remove socket");
    let _silent = UnixListener::bind(&path).expect("silent backend");
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("socket mode");
    let ticket = ticket(now_ms());
    let (circuit, mut client) = relay.open(&ticket, 1).await.expect("open");
    client.attach().await;
    client.pay(1, 1_000, 1_000, 30_000).await;
    tokio::time::pause();
    let paid = tokio::time::Instant::now();
    assert_eq!(circuit.ended().await, CircuitEnd::BackendUnavailable);
    assert!(
        paid.elapsed() > Duration::from_secs(10),
        "a backend may first have to remove the previous tunnel of the client"
    );
    tokio::time::resume();
    let terms = {
        let (_circuit, mut client) = relay.open(&ticket, 2).await.expect("still resumable");
        client.attach().await
    };
    assert_eq!(terms.used_active_ms, 0, "waiting for the backend is free");
    // The accepted voucher remains settleable, and it earns nothing.
    timeout(SOON, async {
        while relay.artifacts().is_empty() {
            relay.service.settle_finished(ticket.expires_at_ms).await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the session settles");
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(
        (
            receipt.ingress_bytes,
            receipt.egress_bytes,
            receipt.uptime_secs
        ),
        (0, 0, 0)
    );
    assert!(receipt.earned_fee.is_zero());
}

#[tokio::test]
async fn a_service_starts_only_with_its_own_identity_and_a_complete_configuration() {
    let relay = Relay::start();
    let Relay {
        directory: _directory,
        config,
        metrics,
        service,
        ..
    } = relay;
    drop(service);
    let open = |config: &VpnConfig, relay_id: [u8; 32], identity: u8| {
        VpnOverlay::try_from_config(config.clone())
            .map_err(|error| error.to_string())
            .and_then(|overlay| {
                VpnService::open_at(
                    Arc::new(overlay),
                    Arc::clone(&metrics),
                    relay_id,
                    Arc::new(key(identity)),
                    now_ms(),
                )
            })
            .map(drop)
    };
    let foreign = open(&config, relay_id(), RELAY_SEED + 1).expect_err("another identity");
    assert!(foreign.contains("identity"), "{foreign}");
    let changes: [fn(&mut VpnConfig); 5] = [
        |config| config.helper_ticket_issuer_public_key_path = None,
        |config| config.backend_bootstrap_secret_path = None,
        |config| config.backend_expected_uid = None,
        |config| config.backend_expected_gid = None,
        |config| config.receipt_spool_dir = None,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut incomplete = config.clone();
        change(&mut incomplete);
        assert!(
            open(&incomplete, relay_id(), RELAY_SEED).is_err(),
            "change {index}"
        );
    }
    open(&config, relay_id(), RELAY_SEED).expect("no refusal left the state locked");
}

#[tokio::test]
async fn an_abandoned_session_settles_when_its_ticket_expires() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    client.send_packet(120).await;
    receive_at_backend(&mut backend, 120).await;
    let expired = ticket.expires_at_ms;
    relay.service.settle_finished(expired).await;
    assert!(
        relay.artifacts().is_empty(),
        "a circuit that is still served settles itself"
    );
    drop(client);
    circuit.ended().await;
    relay.service.settle_finished(expired - 1).await;
    assert!(relay.artifacts().is_empty(), "the client may still return");
    relay.service.settle_finished(expired).await;
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.ingress_bytes, 120);
    relay.service.settle_finished(expired).await;
    assert_eq!(relay.live_records(), 0);
    assert!(relay.open(&ticket, 2).await.is_err());
}

#[tokio::test]
async fn startup_settles_what_expired_while_the_relay_was_down() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, mut backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    client.send_packet(33).await;
    receive_at_backend(&mut backend, 33).await;
    drop(client);
    circuit.ended().await;
    let unpaid = ticket_of([0x5b; 16], now_ms());
    let (circuit, mut client) = relay.open(&unpaid, 1).await.expect("open");
    client.attach().await;
    drop(client);
    circuit.ended().await;
    assert_eq!(relay.live_records(), 2);

    let relay = relay.restart_at(unpaid.expires_at_ms);
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.ingress_bytes, 33);
    assert_eq!(relay.live_records(), 0, "an unpaid session leaves nothing");
}

#[tokio::test]
async fn a_failure_before_the_durable_record_leaves_the_ticket_unspent() {
    let relay = Relay::start();
    let ticket = ticket(now_ms());
    relay.service.store.poison_for_test();
    let (circuit, mut client) = relay.open(&ticket, 1).await.expect("open");
    client
        .send(VpnCellClassV1::Control, VPN_SESSION_ATTACH_CONTROL_MAGIC)
        .await;
    assert_eq!(circuit.ended().await, CircuitEnd::StorageUnavailable);
    drop(client);
    let mut relay = relay.restart();
    let (circuit, client, ..) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    drop(client);
    circuit.ended().await;
}

/// `specs/soranet_vpn.md` promises this bound to operators.
#[tokio::test(start_paused = true)]
async fn a_crash_forgets_at_most_one_checkpoint_interval() {
    let relay = Relay::start();
    let ticket = ticket(now_ms());
    let mut pending = relay
        .service
        .verify_open_at(&Hello::new(&ticket, 1).frame, &trust(u64::MAX), now_ms())
        .await
        .expect("open request");
    pending
        .verify_client_hello(&Hello::new(&ticket, 1).client_hello_hash)
        .expect("signed request");
    let session = relay.service.commit(&pending).await.expect("admission");
    let meter = &session.meter;
    let start = tokio::time::Instant::now();
    let service = async {
        let _running = {
            meter
                .accept(&voucher_envelope(
                    &ticket,
                    METERING_SEED,
                    0,
                    1_000,
                    1_000,
                    30_000,
                ))
                .expect("voucher");
            meter.start()
        };
        relay.service.keep_saved(&session).await
    };
    // The process dies after 27 s of service, without any chance to clean up.
    assert!(
        timeout(Duration::from_millis(27_000), service)
            .await
            .is_err()
    );
    let served = u64::try_from(start.elapsed().as_millis()).expect("elapsed");
    assert_eq!(served, 27_000);
    drop((session, pending));
    let relay = relay.restart();
    let (_circuit, mut client) = relay.open(&ticket, 2).await.expect("resume");
    let recorded = client.attach().await.used_active_ms;
    let interval = u64::try_from(CHECKPOINT_INTERVAL.as_millis()).expect("interval");
    assert!(
        recorded <= served && served - recorded <= interval,
        "{recorded}"
    );
}

#[tokio::test]
async fn cancelling_a_circuit_stops_its_meter_and_keeps_its_usage() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let hello = Hello::new(&ticket, 1);
    let mut pending = relay
        .service
        .verify_open_at(&hello.frame, &trust(u64::MAX), now_ms())
        .await
        .expect("open request");
    pending
        .verify_client_hello(&hello.client_hello_hash)
        .expect("signed request");
    let mut circuit: VpnCircuit = pending.into_circuit();
    let (relay_io, client_io) = tokio::io::duplex(64 * 1_024);
    let mut client = Client::new(client_io, &ticket);
    {
        let serve = circuit.serve(VpnTunnelIo::Strict(relay_io));
        let traffic = async {
            client.attach().await;
            client.pay(1, 1_000, 1_000, 30_000).await;
            let mut backend = relay.backend_stream().await;
            client.send_packet(44).await;
            receive_at_backend(&mut backend, 44).await;
        };
        tokio::select! {
            end = serve => panic!("ended early: {end}"),
            () = traffic => {}
        }
    }
    circuit.finish().await;
    circuit.finish().await;
    drop(circuit);
    let (_circuit, mut client) = relay.open(&ticket, 2).await.expect("resume");
    let terms = client.attach().await;
    assert_eq!(terms.used_ingress_bytes, 44);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (_circuit, mut client) = relay.open(&ticket, 3).await.expect("resume again");
    assert_eq!(client.attach().await.used_active_ms, terms.used_active_ms);
}

#[tokio::test]
async fn an_idle_tunnel_carries_cover_cells_that_cost_nothing() {
    let mut relay = Relay::start_with(|config| {
        config.cover.enabled = true;
        config.cover.heartbeat_ms = 20;
        config.cover.max_jitter_millis = 5;
    });
    let ticket = ticket(now_ms());
    let (circuit, mut client, _, _backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    for _ in 0..3 {
        let cell = client.receive().await.expect("cover cell");
        assert_eq!(cell.header.class, VpnCellClassV1::Cover);
    }
    client.close().await;
    circuit.ended().await;
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.egress_bytes, 0);
}

#[tokio::test]
async fn the_first_cell_must_attach_and_the_second_must_pay() {
    let relay = Relay::start();
    let ticket = ticket(now_ms());
    let (circuit, mut client) = relay.open(&ticket, 1).await.expect("open");
    client.pay(1, 1_000, 1_000, 1_000).await;
    assert_eq!(circuit.ended().await, CircuitEnd::NotAttached);
    assert_eq!(relay.live_records(), 0);
    let (circuit, mut client) = relay.open(&ticket, 2).await.expect("open");
    client.attach().await;
    client.send_packet(40).await;
    assert_eq!(circuit.ended().await, CircuitEnd::ProtocolViolation);
}

/// A RESET of the client drops the handler of its VPN lane, and the circuit goes on.
#[tokio::test]
async fn a_reset_vpn_lane_saves_its_usage_once_and_frees_the_session_while_its_circuit_lives() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let hello = Hello::new(&ticket, 1);
    let mut pending = relay
        .service
        .verify_open_at(&hello.frame, &trust(u64::MAX), now_ms())
        .await
        .expect("open request");
    pending
        .verify_client_hello(&hello.client_hello_hash)
        .expect("signed request");
    let circuit = Arc::new(Mutex::new(pending.into_circuit()));
    let (relay_io, client_io) = tokio::io::duplex(64 * 1_024);
    let lane = tokio::spawn(serve_vpn_lane(Arc::clone(&circuit), relay_io));
    let mut client = Client::new(client_io, &ticket);
    client.attach().await;
    client.pay(1, 1_000, 1_000, 30_000).await;
    let mut backend = relay.backend_stream().await;
    client.send_packet(44).await;
    receive_at_backend(&mut backend, 44).await;
    timeout(SOON, async {
        while circuit_usage(&relay, &ticket) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the packet is charged");
    // Every write replaces the record, so its inode tells how often it was written.
    let admitted = relay.live_record();
    lane.abort();
    assert!(lane.await.expect_err("cancelled").is_cancelled());

    // The end of the circuit waits for the lane, and then has nothing left to save.
    let mut ended = timeout(SOON, circuit.lock())
        .await
        .expect("the lane saves its usage");
    let saved = relay.live_record();
    assert_ne!(saved, admitted, "the usage of the lane was not saved");
    assert!(ended.finish().await);
    assert_eq!(relay.live_record(), saved, "the usage was saved twice");

    // The session is free although its first circuit still exists.
    let (second, mut client) = relay.open(&ticket, 2).await.expect("resume");
    assert_eq!(client.attach().await.used_ingress_bytes, 44);
    drop(client);
    second.ended().await;
    drop(ended);
}

/// Without `finish`, a dropped circuit still stops its meter and frees its session.
#[tokio::test]
async fn a_circuit_dropped_without_finish_loses_nothing() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let serve_and_drop = async |relay: &mut Relay, attempt: u64, voucher: u64| {
        let hello = Hello::new(&ticket, attempt);
        let mut pending = relay
            .service
            .verify_open_at(&hello.frame, &trust(u64::MAX), now_ms())
            .await
            .expect("open request");
        pending
            .verify_client_hello(&hello.client_hello_hash)
            .expect("signed request");
        let mut circuit = pending.into_circuit();
        let (relay_io, client_io) = tokio::io::duplex(64 * 1_024);
        let mut client = Client::new(client_io, &ticket);
        let used = {
            let serve = circuit.serve(VpnTunnelIo::Strict(relay_io));
            let traffic = async {
                let terms = client.attach().await;
                client.pay(voucher, 200_000, 200_000, 30_000).await;
                let mut backend = relay.backend_stream().await;
                client.send_packet(50).await;
                receive_at_backend(&mut backend, 50).await;
                // The packet is charged right after it was written.
                while circuit_usage(relay, &ticket) == terms.used_ingress_bytes {
                    tokio::task::yield_now().await;
                }
                terms.used_ingress_bytes
            };
            tokio::select! {
                end = serve => panic!("ended early: {end}"),
                used = traffic => used,
            }
        };
        drop(circuit);
        used
    };
    // The seat is free at once, and the next circuit continues from the unsaved usage.
    assert_eq!(serve_and_drop(&mut relay, 1, 1).await, 0);
    assert_eq!(serve_and_drop(&mut relay, 2, 2).await, 50);
    // An orderly stop saves it.
    relay.service.shutdown().await;
    let mut relay = relay.restart();
    assert_eq!(serve_and_drop(&mut relay, 3, 3).await, 100);
    // So does the settlement at expiry.
    relay.service.settle_finished(ticket.expires_at_ms).await;
    let [receipt] = relay.artifacts().try_into().expect("one settlement");
    assert_eq!(receipt.ingress_bytes, 150);
}

fn circuit_usage(relay: &Relay, ticket: &VpnHelperTicketV1) -> u64 {
    let session = relay
        .service
        .session(&ticket.session_id)
        .expect("open session");
    let ledger = session.meter.ledger();
    ledger.usage(tokio::time::Instant::now()).ingress_bytes
}

#[tokio::test]
async fn a_handshake_that_ends_early_releases_its_attempt_and_spends_nothing() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let claim = async |hello: &Hello| {
        let mut pending = relay
            .service
            .verify_open_at(&hello.frame, &trust(u64::MAX), now_ms())
            .await?;
        pending.verify_client_hello(&hello.client_hello_hash)?;
        Ok::<_, VpnOpenError>(pending)
    };
    let hello = Hello::new(&ticket, 4);
    let held = claim(&hello).await.expect("first handshake");
    assert!(matches!(
        claim(&hello).await.err(),
        Some(VpnOpenError::StaleAttempt)
    ));
    let task = tokio::spawn(async move {
        let _held = held;
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;
    task.abort();
    assert!(task.await.expect_err("cancelled").is_cancelled());
    let older = claim(&hello).await.expect("the attempt is free again");
    let newer = claim(&Hello::new(&ticket, 5))
        .await
        .expect("newer handshake");
    drop(older);
    assert!(
        matches!(claim(&hello).await.err(), Some(VpnOpenError::StaleAttempt)),
        "an older handshake does not release the claim of a newer one"
    );
    drop(newer);
    assert_eq!(relay.live_records(), 0);
    let (circuit, client, ..) = relay.connect(&ticket, 4, 1, GENEROUS).await;
    drop(client);
    circuit.ended().await;
}

#[tokio::test]
async fn a_circuit_that_arrives_during_the_admission_of_its_session_waits_for_it() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let _first = relay.connect(&ticket, 1, 1, GENEROUS).await;
    let complete = relay
        .service
        .reopen_admission_for_test(ticket.session_id)
        .await;
    let (hello, trust) = (Hello::new(&ticket, 2), trust(u64::MAX));
    let second = relay.service.verify_open_at(&hello.frame, &trust, now_ms());
    tokio::pin!(second);
    assert!(
        timeout(Duration::from_millis(200), &mut second)
            .await
            .is_err(),
        "the ticket is spent, but its session is still being admitted"
    );
    complete();
    drop(second.await.expect("the session can be resumed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_circuits_of_one_ticket_open_one_session() {
    const LAST: u64 = 8;
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    let mut circuits = Vec::new();
    for attempt in 1..=LAST {
        let (circuit, mut client) = relay.open(&ticket, attempt).await.expect("open circuit");
        // The older circuit gives way now or after it was admitted.
        let _ = timeout(SOON, async {
            let cell = client_cell(
                &client.ticket,
                0,
                VpnCellClassV1::Control,
                VPN_SESSION_ATTACH_CONTROL_MAGIC,
            );
            client
                .stream
                .write_all(VpnPaddedCellV1::as_ref(&cell))
                .await
        })
        .await
        .expect("the relay reads or ends the circuit");
        client.sequence = 1;
        circuits.push((circuit, client));
    }
    let (newest, mut client) = circuits.pop().expect("newest circuit");
    for (circuit, _client) in circuits {
        let end = circuit.ended().await;
        assert!(
            matches!(
                end,
                CircuitEnd::Superseded | CircuitEnd::NotAttached | CircuitEnd::StaleAttempt
            ),
            "{end}"
        );
    }
    let terms = client.receive().await.expect("session terms");
    assert_eq!(terms.header.class, VpnCellClassV1::Control);
    client.pay(1, 200_000, 200_000, 30_000).await;
    let mut backend = relay.backend_stream().await;
    client.send_packet(64).await;
    receive_at_backend(&mut backend, 64).await;
    assert!(
        relay.backend_streams.try_recv().is_err(),
        "only one circuit is served"
    );
    assert_eq!(relay.metrics.snapshot().vpn_sessions, 1);
    assert_eq!(relay.live_records(), 1);
    client.close().await;
    assert_eq!(newest.ended().await, CircuitEnd::Closed);
    assert_eq!(relay.artifacts().len(), 1);
}

#[tokio::test]
async fn a_failed_record_ends_the_service_and_admits_nobody_else() {
    let mut relay = Relay::start();
    let ticket = ticket(now_ms());
    // A backend that goes away would end the circuit before the record does.
    let (circuit, client, _, _backend) = relay.connect(&ticket, 1, 1, GENEROUS).await;
    relay.service.store.poison_for_test();
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    assert_eq!(circuit.ended().await, CircuitEnd::StorageUnavailable);
    assert!(started.elapsed() < 2 * CHECKPOINT_INTERVAL);
    tokio::time::resume();
    drop(client);
    let other = ticket_of([0x5b; 16], now_ms());
    for (ticket, attempt) in [(&ticket, 2), (&other, 1)] {
        let (circuit, mut client) = relay.open(ticket, attempt).await.expect("open circuit");
        client
            .send(VpnCellClassV1::Control, VPN_SESSION_ATTACH_CONTROL_MAGIC)
            .await;
        assert_eq!(circuit.ended().await, CircuitEnd::StorageUnavailable);
    }
    assert!(
        relay.artifacts().is_empty(),
        "a restart recovers the record"
    );
}

/// The disk write for one customer must not refuse another one.
#[tokio::test]
async fn a_ticket_waits_while_the_ledger_is_busy() {
    let relay = Relay::start();
    let ticket = ticket(now_ms());
    let busy = relay.service.store.occupy_for_test();
    let (opened, ()) = tokio::join!(relay.open(&ticket, 1), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(busy);
    });
    let (_circuit, mut client) = opened.expect("the ticket is valid");
    client.attach().await;
}

/// The reason in a close frame is chosen by the client.
#[tokio::test]
async fn text_that_a_client_chooses_reaches_no_log() {
    const TEXT: &str = "chosen by the client";
    let transport = RelayRuntime::quic_transport_config(false);
    let dialer = quinn::Endpoint::client(([127, 0, 0, 1], 0).into()).expect("client endpoint");
    let (_server, _dialer, connection, client) = test_quic_pair(dialer, false, transport).await;
    client.close(7_u32.into(), TEXT.as_bytes());
    let error = timeout(SOON, connection.accept_bi())
        .await
        .expect("the close arrives")
        .expect_err("the client opened no stream");
    let raw = error.to_string();
    assert!(raw.contains(TEXT), "the test sends the text: {raw}");
    let logged = OpenStreamError::from(error).to_string();
    assert!(!logged.contains(TEXT), "{logged}");
    assert!(logged.contains("code 7"), "{logged}");
}
