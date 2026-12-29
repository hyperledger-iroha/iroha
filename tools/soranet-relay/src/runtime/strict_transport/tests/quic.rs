//! Real loopback QUIC with logical slot times, so a slow host cannot change
//! what a test observes.

use super::*;
use crate::runtime::tests::{strict_test_quic_pair, strict_test_quic_pair_with_client};
use iroha_crypto::{
    PublicKey,
    soranet::handshake::{
        DEFAULT_CLIENT_CAPABILITIES, RelayAuthenticationVerifierV1, build_client_hello,
        client_handle_relay_hello,
    },
};

mod loss;
mod mux;

struct WirePeer {
    connection: Connection,
    state: Peer,
    metrics: Metrics,
}

impl WirePeer {
    fn new(connection: Connection, records: &RecordLayer, epoch: TokioInstant, source: u8) -> Self {
        ensure_strict_datagram_available(&connection).unwrap();
        let mut state = Peer::with_records(records, epoch);
        state.fill(source);
        Self {
            connection,
            state,
            metrics: Metrics::new(),
        }
    }

    fn send(&mut self, slot: u32, at: TokioInstant) -> TickKind {
        self.state.offer();
        let sent = self
            .state
            .sender
            .send_slot(&self.connection, &self.metrics, at)
            .unwrap();
        let Slot::Sent(kind) = sent else {
            panic!("slot {slot} was blocked")
        };
        if kind == TickKind::Repair {
            self.state.repairs.push(slot);
        }
        kind
    }

    async fn read(&self, slot: u32) -> Cell {
        let wire = self.connection.read_datagram().await.unwrap();
        assert_eq!(wire.len(), CONSTANT_RATE_CELL_BYTES);
        assert_eq!(&wire[4..8], b"SNR1");
        assert_eq!(&wire[8..16], &u64::from(slot).to_be_bytes());
        wire.as_ref().try_into().unwrap()
    }

    fn check_wire(&self, sent: u64, received: u64) {
        let stats = self.connection.stats();
        assert_eq!((stats.frame_tx.stream, stats.frame_rx.stream), (0, 0));
        assert_eq!(stats.frame_tx.datagram, sent);
        assert_eq!(stats.frame_rx.datagram, received);
        let counted = self.metrics.snapshot();
        assert_eq!(
            counted.constant_rate_repairs,
            self.state.repairs.len() as u64
        );
        assert_eq!(
            counted.constant_rate_payload_cells
                + counted.constant_rate_repairs
                + counted.constant_rate_cover_cells,
            sent
        );
    }
}

// Quinn verifies the exact loopback leaf and TLS name on the real socket.
// Generate two independent record halves with the real hybrid crypto engine
// locally. This is a component fixture, with no admission or listener override.
pub(in crate::runtime) fn authenticated_records(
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
    let runtime = crate::runtime::tests::strict_test_identity(pin);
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
    assert!(client.strict_constant_rate && server.strict_constant_rate);
    // Matching cryptographic capabilities still cannot activate production.
    assert!(matches!(
        preflight_client_hello(&request, &server_caps),
        Err(HandshakeError::StrictConstantRateUnavailable)
    ));
    let mut isolated = runtime.circuit_context();
    isolated.server_caps = Arc::new(server_caps);
    assert!(matches!(
        isolated.preflight(&request),
        Err(HandshakeError::StrictConstantRateUnavailable)
    ));
    isolated.strict_kaigi_loopback = true;
    assert!(isolated.preflight(&request).unwrap().strict_requested);
    assert!(validate_shipping_quinn_dependency().is_err());
    (
        RecordLayer::new(client.session_key, RecordEndpoint::Client).unwrap(),
        RecordLayer::new(server.session_key, RecordEndpoint::Relay).unwrap(),
        runtime
            .circuit_context()
            .monitor_resources(server.transcript_hash),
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
    fn new((server, dialer, relay, client): (Endpoint, Endpoint, Connection, Connection)) -> Self {
        let (client_keys, relay_keys, _) = authenticated_records(&client, &relay);
        let epoch = TokioInstant::now();
        Self {
            server,
            dialer,
            client: WirePeer::new(client, &client_keys, epoch, 1),
            relay: WirePeer::new(relay, &relay_keys, epoch, 2),
            epoch,
        }
    }

    /// Carry one cell in each direction over the socket. The caller decides
    /// which of the two then reaches its receiver.
    async fn exchange(&mut self, slot: u32) -> [(Cell, TickKind); 2] {
        let at = self.epoch + TICK * slot;
        let up = self.client.send(slot, at);
        let down = self.relay.send(slot, at);
        let (to_relay, to_client) = tokio::join!(self.relay.read(slot), self.client.read(slot));
        [(to_relay, up), (to_client, down)]
    }

    async fn finish(self) {
        for endpoint in [&self.server, &self.dialer] {
            endpoint.close(0u32.into(), b"finished");
        }
        tokio::join!(self.server.wait_idle(), self.dialer.wait_idle());
    }
}

#[tokio::test]
async fn quic_carries_one_cell_per_slot_and_no_stream_bytes() {
    timeout(Duration::from_secs(60), async {
        let mut session = Session::new(strict_test_quic_pair().await);
        let mut forward = Link::new(2..8);
        let mut reverse = Link::new(11..12);
        for slot in 0..200 {
            let [up, down] = session.exchange(slot).await;
            let now = session.epoch + TICK * slot;
            forward.deliver(&mut session.relay.state, up, slot, now);
            reverse.deliver(&mut session.client.state, down, slot, now);
        }
        session.relay.state.check_complete(1);
        session.client.state.check_complete(2);
        session.client.check_wire(200, 200);
        session.relay.check_wire(200, 200);
        session.finish().await;
    })
    .await
    .expect("bounded duplex QUIC exchange");
}

#[tokio::test]
async fn a_late_sender_skips_slots_and_gives_up_at_the_silence_deadline() {
    const GRACE: u32 = STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS;
    timeout(Duration::from_secs(60), async {
        let mut session = Session::new(strict_test_quic_pair().await);
        let epoch = session.epoch;
        let relay = &mut session.relay;
        relay.send(0, epoch);
        // Quinn sends the first cell while this task waits. Until then the next slot is blocked.
        session.client.read(0).await;
        // Slots 1 to 149 passed. One cell leaves, never a burst.
        relay.send(1, epoch + TICK * 150);
        assert_eq!(relay.metrics.snapshot().constant_rate_late_slots, 149);
        let late = epoch + TICK * (150 + GRACE + 1);
        let error = relay
            .state
            .sender
            .send_slot(&relay.connection, &relay.metrics, late)
            .unwrap_err();
        assert_eq!(error.reason(), "send_stalled");
        session.client.read(1).await;
        relay.check_wire(2, 0);
        session.finish().await;
    })
    .await
    .expect("bounded late sender");
}

/// Run the production timer loops against each other or against silence.
async fn supervised(client_runs: bool) -> (Closures, quinn::ConnectionError) {
    let (server, dialer, relay, client) = strict_test_quic_pair().await;
    let (client_keys, relay_keys, _) = authenticated_records(&client, &relay);
    let profile = crate::constant_rate::profile_by_name("core").unwrap();
    let spawn = |connection: &Connection, keys: &RecordLayer| {
        let metrics = Arc::new(Metrics::new());
        let (task, mux) = spawn_strict_constant_rate_transport(
            connection.clone(),
            profile,
            Arc::clone(&metrics),
            keys,
        )
        .unwrap();
        (metrics, task, mux)
    };
    let (metrics, task, mut mux) = spawn(&relay, &relay_keys);
    let peer = client_runs.then(|| spawn(&client, &client_keys));
    if let Some((_, _, peer)) = &peer {
        let request = frame(CLASSES[0], MuxFlags::OPEN | MuxFlags::FIN, b"request");
        peer.outbound.send(request.clone()).await.unwrap();
        assert_eq!(mux.inbound.recv().await.unwrap().frame, request);
        client.close(0u32.into(), b"done");
    }
    // The transport ends its consumers together with the connection.
    assert!(mux.inbound.recv().await.is_none());
    let reason = client.closed().await;
    task.await.unwrap();
    for endpoint in [&server, &dialer] {
        endpoint.close(0u32.into(), b"finished");
    }
    (metrics.snapshot().constant_rate_closures, reason)
}

type Closures = std::collections::BTreeMap<&'static str, u64>;

#[tokio::test]
async fn the_timer_loops_deliver_a_request_and_stop_with_the_connection() {
    let (closures, _) = timeout(Duration::from_secs(60), supervised(true))
        .await
        .expect("bounded strict circuit");
    assert_eq!(closures, [("closed", 1)].into());
}

#[tokio::test]
async fn a_silent_peer_is_closed_with_the_strict_code() {
    let (closures, reason) = timeout(Duration::from_secs(60), supervised(false))
        .await
        .expect("bounded silence deadline");
    assert_eq!(closures, [("peer_silent", 1)].into());
    assert!(matches!(
        reason,
        quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE)
    ));
}
