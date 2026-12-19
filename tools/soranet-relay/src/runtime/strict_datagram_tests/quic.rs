//! Real loopback transport, logical slot times and receiver-side fault delivery.

use super::*;
use iroha_crypto::soranet::handshake::{
    DEFAULT_CLIENT_CAPABILITIES, RelayAuthenticationVerifierV1, build_client_hello,
    client_handle_relay_hello,
};

mod loss;
mod mux;

struct WirePeer {
    connection: Connection,
    state: Peer,
    metrics: Metrics,
    expected: AuthenticatedFixedRateScheduler,
}

impl WirePeer {
    fn new(connection: Connection, records: RecordLayer, epoch: TokioInstant, source: u8) -> Self {
        ensure_strict_datagram_available(&connection).unwrap();
        let mut state = Peer::with_records(&records, epoch);
        state.fill(source);
        // This independent queue drains once per *new* transition. Repairs
        // must not change class selection, lane order or payload equality.
        let mut expected = AuthenticatedFixedRateScheduler::new(48, 3);
        Peer::populate(&mut expected, source);
        Self {
            connection,
            state,
            metrics: Metrics::new(),
            expected,
        }
    }

    fn send(&mut self, slot: u32, at: TokioInstant) -> TickKind {
        let kind = self
            .state
            .sender
            .send_slot(&self.connection, &self.metrics, at, || at)
            .unwrap();
        match kind {
            TickKind::Data => self.state.sent.push(self.expected.next_frame()),
            TickKind::Repair => self.state.repairs.push(slot),
            TickKind::Cover => {}
        }
        assert_eq!(
            self.state.sender.scheduler.queue_depths(),
            self.expected.queue_depths()
        );
        kind
    }

    async fn read(&self, slot: u32) -> Cell {
        let wire = self.connection.read_datagram().await.unwrap();
        assert_eq!(wire.len(), CONSTANT_RATE_CELL_BYTES);
        assert_eq!(&wire[4..8], b"SNR1");
        assert_eq!(&wire[8..16], &u64::from(slot).to_be_bytes());
        wire.as_ref().try_into().unwrap()
    }

    fn check_wire(&self, slots: u64, received: u64) {
        let stats = self.connection.stats();
        assert_eq!(stats.frame_tx.stream, 0);
        assert_eq!(stats.frame_rx.stream, 0);
        assert_eq!(stats.frame_tx.datagram, slots);
        assert_eq!(stats.frame_rx.datagram, received);
        assert_eq!(self.state.sender.total_sent, slots);
        let payload = self.state.sent.len() + self.state.repairs.len();
        assert_eq!(self.state.sender.cover_sent, slots - payload as u64);
    }
}

// Quinn verifies the exact loopback leaf and TLS name on the real socket.
// Generate two independent record halves with the real hybrid crypto engine
// locally. This is a component fixture, with no admission or listener override.
fn authenticated_records(
    client: &Connection,
    relay: &Connection,
) -> (RecordLayer, RecordLayer, MonitorCircuitResources) {
    preauth::check_transport(relay, "relay.test").unwrap();
    let leaves = client
        .peer_identity()
        .unwrap()
        .downcast::<Vec<CertificateDer<'static>>>()
        .unwrap();
    assert_eq!(leaves.len(), 1);
    let pin = leaf_certificate_spki_sha256(leaves[0].as_ref()).unwrap();
    let runtime = super::super::tests::strict_test_identity(pin);
    let bundle = &runtime.certificate_bundle;
    let cert = &bundle.certificate;
    assert_eq!(cert.endpoints[0].tls_spki_sha256, pin);
    assert_eq!(cert.endpoints[0].tls_server_name, "relay.test");
    let verifier = RelayAuthenticationVerifierV1::try_new(
        PublicKey::from_bytes(Algorithm::Ed25519, &cert.identity_ed25519).unwrap(),
        PublicKey::from_bytes(Algorithm::MlDsa, &cert.identity_mldsa65).unwrap(),
        iroha_crypto::sha256(bundle.try_to_cbor().unwrap()),
    )
    .unwrap();

    let strict = capability::ConstantRateCapability {
        version: 1,
        mode: ConstantRateMode::Strict,
        cell_bytes: CONSTANT_RATE_CELL_BYTES as u16,
    };
    let strict_bytes = strict.encode_value();
    let mut client_caps = DEFAULT_CLIENT_CAPABILITIES.to_vec();
    for (ty, value) in [
        (
            capability::TYPE_TRANSCRIPT_COMMIT,
            cert.descriptor_commit.as_slice(),
        ),
        (capability::TYPE_CONSTANT_RATE, strict_bytes.as_slice()),
    ] {
        client_caps.extend_from_slice(&ty.to_be_bytes());
        client_caps.extend_from_slice(&(value.len() as u16).to_be_bytes());
        client_caps.extend_from_slice(value);
    }
    let suites = &cert.handshake_suites;
    let client_caps = update_suite_list(&client_caps, suites, true).unwrap();
    let mut server_caps = runtime.server_caps.as_ref().clone();
    server_caps.constant_rate = Some(strict);
    let agreed = negotiate_capabilities(
        &parse_client_advertisement(&client_caps).unwrap(),
        &server_caps,
    )
    .unwrap();
    assert_eq!(agreed.constant_rate, Some(strict));
    let advert = encode_relay_advertisement(&agreed, server_caps.role_bits).unwrap();
    let relay_caps = update_suite_list(&advert, suites, true).unwrap();
    let params = NoiseRuntimeParams {
        descriptor_commit: &cert.descriptor_commit,
        client_capabilities: &client_caps,
        relay_capabilities: &relay_caps,
        tls_server_name: &cert.endpoints[0].tls_server_name,
        ..NoiseRuntimeParams::soranet_defaults()
    };
    let mut rng = StdRng::try_from_rng(&mut rand::rngs::SysRng).unwrap();
    let (request, client_state) = build_client_hello(&params, &mut rng).unwrap();
    let (response, server) = process_client_hello(
        &request,
        &params,
        &runtime.relay_authentication_signer,
        &mut rng,
    )
    .unwrap();
    let client = client_handle_relay_hello(client_state, &response, &verifier, &params).unwrap();
    assert_eq!(client.transcript_hash, server.transcript_hash);
    // Matching cryptographic capabilities still cannot activate production.
    assert!(matches!(
        preflight_client_hello(&request, &server_caps),
        Err(HandshakeError::StrictConstantRateUnavailable)
    ));
    assert!(validate_shipping_quinn_dependency().is_err());
    (
        RecordLayer::new(client.session_key, RecordEndpoint::Client).unwrap(),
        RecordLayer::new(server.session_key, RecordEndpoint::Relay).unwrap(),
        runtime.circuit_context().monitor_resources(),
    )
}

struct Session {
    server: Endpoint,
    dialer: Endpoint,
    client: WirePeer,
    relay: WirePeer,
    epoch: TokioInstant,
}

impl Session {
    async fn open() -> Self {
        Self::from_pair(super::super::tests::strict_test_quic_pair().await)
    }

    fn from_pair(
        (server, dialer, relay, client): (Endpoint, Endpoint, Connection, Connection),
    ) -> Self {
        let (client_keys, relay_keys, _) = authenticated_records(&client, &relay);
        let epoch = TokioInstant::now();
        Self {
            server,
            dialer,
            client: WirePeer::new(client, client_keys, epoch, 1),
            relay: WirePeer::new(relay, relay_keys, epoch, 2),
            epoch,
        }
    }

    // Exactly one outstanding cell per direction. The socket transports both
    // original cells before the test link delays, drops or replays either one.
    async fn exchange(&mut self, slot: u32) -> ((Cell, TickKind), (Cell, TickKind)) {
        let at = self.epoch + TICK * slot;
        let up = self.client.send(slot, at);
        let down = self.relay.send(slot, at);
        let (to_relay, to_client) = tokio::join!(self.relay.read(slot), self.client.read(slot));
        ((to_relay, up), (to_client, down))
    }

    async fn finish(self) {
        self.server.close(0u32.into(), b"finished");
        self.dialer.close(0u32.into(), b"finished");
        tokio::join!(self.server.wait_idle(), self.dialer.wait_idle());
    }
}

#[tokio::test]
async fn strict_quic_duplex_recovers_bursts_reordering_and_asymmetric_ack_loss() {
    timeout(Duration::from_secs(30), async {
        let mut session = Session::open().await;
        let mut forward = Link::default();
        let mut reverse = Link::default();
        for slot in 0..320 {
            let ((up, up_kind), (down, down_kind)) = session.exchange(slot).await;
            let now = session.epoch + TICK * slot;
            if slot == 108 {
                assert_eq!(up_kind, TickKind::Data); // lost ACK embedded in a payload
            } else {
                forward.deliver(&mut session.relay.state, up, slot, now, 2..8);
            }
            if (99..=101).contains(&slot) {
                assert_eq!(down_kind, TickKind::Cover); // lost ACKs repeated on cover
            } else {
                reverse.deliver(&mut session.client.state, down, slot, now, 11..12);
            }
            if slot == 97 {
                assert_eq!(session.relay.state.delivered.len(), 2);
            }
            if slot == 107 {
                assert_eq!(
                    session.client.state.delivered.len(),
                    11 + CONSTANT_RATE_DELIVERY_WINDOW
                );
            }
        }
        assert_eq!(
            session.client.state.repairs,
            [50, 98, 103, 105, 107, 109, 111, 156]
        );
        assert_eq!(session.relay.state.repairs, [59, 107]);
        session.client.state.check_delivery(&session.relay.state);
        session.relay.state.check_delivery(&session.client.state);
        session.client.check_wire(320, 320);
        session.relay.check_wire(320, 320);
        session.finish().await;
    })
    .await
    .expect("bounded duplex QUIC exchange");
}

// Both halves of the real supervisor participate. There is no inbound packet
// outstanding, so no wall-clock race decides which side terminates the link.
async fn terminal_slot(
    session: &mut Session,
    slot: u32,
    seal_duration: Duration,
) -> StrictConstantRateRuntimeError {
    let at = session.epoch + TICK * slot;
    let relay = &mut session.relay;
    let connection = &relay.connection;
    let send = async {
        let mut times = [at, at + seal_duration].into_iter();
        relay
            .state
            .sender
            .send_slot(connection, &relay.metrics, at, || times.next().unwrap())?;
        Ok(())
    };
    let receive = async {
        let datagram = connection.read_datagram().await?;
        relay.state.receiver.receive(&datagram, at)
    };
    let failure = supervise_strict_datagrams(connection, send, receive)
        .await
        .unwrap_err();
    assert!(matches!(
        session.client.connection.closed().await,
        quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE)
    ));
    let count = u64::from(slot);
    relay.check_wire(count, count);
    session.client.check_wire(count, count);
    failure
}

#[tokio::test]
async fn strict_quic_permanent_loss_closes_both_directions_at_the_repair_limit() {
    timeout(Duration::from_secs(30), async {
        let mut session = Session::open().await;
        for slot in 0..240 {
            let ((up, _), (down, kind)) = session.exchange(slot).await;
            let now = session.epoch + TICK * slot;
            session.relay.state.receive(&up, now);
            if slot != 0 && kind != TickKind::Repair {
                session.client.state.receive(&down, now);
            }
            assert!(session.client.state.delivered.is_empty());
        }
        session.relay.state.check_delivery(&session.client.state);
        assert_eq!(session.relay.state.repairs, [48, 96, 144, 192]);
        assert_eq!(
            session.relay.state.sent.len(),
            CONSTANT_RATE_DELIVERY_WINDOW
        );
        assert!(matches!(
            terminal_slot(&mut session, 240, Duration::ZERO).await,
            StrictConstantRateRuntimeError::Protocol(ConstantRateError::RepairExhausted)
        ));
        session.finish().await;
    })
    .await
    .expect("bounded QUIC repair exhaustion");
}

#[tokio::test]
async fn strict_quic_overrun_while_sealing_closes_before_any_transmission() {
    timeout(Duration::from_secs(30), async {
        let mut session = Session::open().await;
        assert!(matches!(
            terminal_slot(&mut session, 0, TICK).await,
            StrictConstantRateRuntimeError::TickMissed { lateness } if lateness == TICK
        ));
        session.finish().await;
    })
    .await
    .expect("bounded QUIC sealing overrun");
}
