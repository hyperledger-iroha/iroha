//! Authenticated QUIC circuits to the relay that a ticket names.

use std::{
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use iroha_crypto::{
    Algorithm, PublicKey,
    soranet::{
        certificate::leaf_certificate_spki_sha256,
        handshake::{
            DEFAULT_CLIENT_CAPABILITIES, HandshakeSuite, HarnessError,
            RelayAuthenticationVerifierV1, RuntimeParams, SORANET_QUIC_ALPN, SessionSecrets,
            build_client_hello, client_handle_relay_hello, read_relay_capabilities,
            update_suite_list,
        },
        pow::derive_admission_transcript,
        record::{RecordEndpoint, RecordLayer, RecordStreamContext, RecordStreamKind},
    },
};
use iroha_data_model::soranet::vpn_session::{VpnCircuitEndV1, VpnRelayPinsV1};
use quinn::{
    ClientConfig, Connection, ConnectionError, Dir, Endpoint, IdleTimeout, RecvStream, SendStream,
    Side, StreamId, TransportConfig, VarInt, crypto::rustls::QuicClientConfig,
};
use rand::{SeedableRng as _, rngs::StdRng};
use rustls::{
    RootCertStore,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::CertificateDer,
};
use tokio::time::timeout;

use crate::{
    payment::Payer,
    session::{ConnectedIo, Connector},
    soranet_record_io::{RecordReader, RecordWriter},
    tunnel::{CircuitError, CircuitIo},
};

/// Why [`QuicConnector::shipping`] opens no socket.
pub const QUIC_DEPENDENCY_BLOCK_REASON: &str = "Sora VPN helper QUIC is unavailable pending transport requalification of locked quinn-proto; dependency memory and panic fixes alone do not establish authenticated transport, resource, or interoperability qualification";

const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
/// Wait for the close frame that explains a broken handshake.
const REASON_LIMIT: Duration = Duration::from_secs(1);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Largest frame of the handshake that the relay sends.
const MAX_RELAY_HELLO_BYTES: usize = 16 * 1_024;
/// Room for a few of the relay's padding and cover datagrams. Nobody reads them: Quinn discards the
/// oldest. One that does not fit would end the connection, so the room must exceed the largest
/// datagram of a path.
const DISCARDED_DATAGRAM_BYTES: usize = 4 * 1_024;
/// Handshake suites in the order that relay certificates list them. Either side refuses a circuit
/// whose suite is not the first choice of both.
const SUITES: [HandshakeSuite; 2] = [
    HandshakeSuite::Nk3PqForwardSecure,
    HandshakeSuite::Nk2Hybrid,
];
/// `snnet.role` of an exit.
const EXIT_ROLE: u8 = 0x04;

/// The relay that the helper ticket and the directory name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPins {
    /// Signed QUIC multiaddress.
    pub endpoint: String,
    /// Ed25519 identity.
    pub relay_id: [u8; 32],
    /// ML-DSA-65 identity.
    pub mldsa65_public_key: Vec<u8>,
    /// Commitment to the relay descriptor.
    pub descriptor_commit: [u8; 32],
    /// SHA-256 of the TLS subject public key info.
    pub tls_spki_sha256: [u8; 32],
    /// SHA-256 of the relay certificate bundle.
    pub certificate_sha256: [u8; 32],
    /// Digest of the directory snapshot that lists the relay.
    pub directory_snapshot_digest: [u8; 32],
    /// TLS server name.
    pub tls_server_name: String,
}

impl RelayPins {
    /// Value that both ends mix into the circuit handshake.
    #[must_use]
    pub fn handshake_binding(&self, ticket_frame: &[u8]) -> [u8; 32] {
        VpnRelayPinsV1 {
            endpoint: &self.endpoint,
            relay_id: &self.relay_id,
            mldsa65_public_key: &self.mldsa65_public_key,
            descriptor_commit: &self.descriptor_commit,
            tls_spki_sha256: &self.tls_spki_sha256,
            certificate_sha256: &self.certificate_sha256,
            directory_snapshot_digest: &self.directory_snapshot_digest,
            tls_server_name: &self.tls_server_name,
            alpn: SORANET_QUIC_ALPN,
        }
        .handshake_binding(ticket_frame)
    }
}

/// Opens circuits to one relay at one address, which was resolved once for the whole session.
pub struct QuicConnector<N> {
    endpoint: Endpoint,
    address: SocketAddr,
    pins: RelayPins,
    relay: RelayAuthenticationVerifierV1,
    client_capabilities: Vec<u8>,
    relay_capabilities: Vec<u8>,
    now_ms: N,
}

impl<N: Fn() -> u64> QuicConnector<N> {
    /// Connector of the shipped program.
    ///
    /// # Errors
    /// Always fails until the QUIC implementation is qualified. No socket exists then.
    pub fn shipping(pins: RelayPins, address: SocketAddr, now_ms: N) -> Result<Self, CircuitError> {
        ensure_qualified_transport()?;
        Self::open(pins, address, now_ms)
    }

    /// Connector for tests that reach a relay on this host.
    ///
    /// # Errors
    /// Fails for any other address, and when the pins or the socket are unusable.
    #[cfg(any(test, feature = "loopback-testing"))]
    pub fn loopback(pins: RelayPins, address: SocketAddr, now_ms: N) -> Result<Self, CircuitError> {
        if !address.ip().is_loopback() {
            return Err(connect_error("only a loopback address may be used"));
        }
        Self::open(pins, address, now_ms)
    }

    fn open(pins: RelayPins, address: SocketAddr, now_ms: N) -> Result<Self, CircuitError> {
        let ed25519 =
            PublicKey::from_bytes(Algorithm::Ed25519, &pins.relay_id).map_err(connect_error)?;
        let mldsa65 = PublicKey::from_bytes(Algorithm::MlDsa, &pins.mldsa65_public_key)
            .map_err(connect_error)?;
        let relay =
            RelayAuthenticationVerifierV1::try_new(ed25519, mldsa65, pins.certificate_sha256)
                .map_err(connect_error)?;
        let (client_capabilities, relay_capabilities) =
            capabilities(pins.descriptor_commit).map_err(connect_error)?;
        let any: IpAddr = match address {
            SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        let mut endpoint = Endpoint::client(SocketAddr::new(any, 0)).map_err(connect_error)?;
        endpoint.set_default_client_config(client_config(pins.tls_spki_sha256)?);
        Ok(Self {
            endpoint,
            address,
            pins,
            relay,
            client_capabilities,
            relay_capabilities,
            now_ms,
        })
    }

    /// Prove the identity of the relay, submit the ticket and open the tunnel stream.
    async fn handshake(
        &self,
        connection: &Connection,
        payer: &mut Payer,
    ) -> Result<(RecordWriter<SendStream>, RecordReader<RecvStream>), HandshakeError> {
        ensure_soranet_alpn(connection).map_err(HandshakeError::Refused)?;
        let refused = |error: &dyn std::fmt::Display| HandshakeError::Refused(error.to_string());
        let binding = self.pins.handshake_binding(payer.ticket_frame());
        let params = RuntimeParams {
            descriptor_commit: &self.pins.descriptor_commit,
            client_capabilities: &self.client_capabilities,
            relay_capabilities: &self.relay_capabilities,
            kem_id: 1,
            sig_id: 1,
            transport_alpn: SORANET_QUIC_ALPN,
            tls_server_name: &self.pins.tls_server_name,
            resume_hash: Some(&binding),
        };
        let mut rng =
            StdRng::try_from_rng(&mut rand::rngs::SysRng).map_err(|error| refused(&error))?;
        let (client_hello, state) =
            build_client_hello(&params, &mut rng).map_err(|error| refused(&error))?;
        let open = payer
            .open(&derive_admission_transcript(&client_hello), (self.now_ms)())
            .map_err(|error| refused(&error))?;

        let (mut send, mut recv) = connection.open_bi().await?;
        write_frame(&mut send, &open).await?;
        write_frame(&mut send, &client_hello).await?;
        let relay_hello = read_frame(&mut recv).await?;
        let SessionSecrets { session_key, .. } =
            client_handle_relay_hello(state, &relay_hello, &self.relay, &params)
                .map_err(|error| refused(&error))?;
        send.finish().map_err(|error| refused(&error))?;

        let records = RecordLayer::new(session_key, RecordEndpoint::Client)
            .map_err(|error| refused(&error))?;
        let (send, recv) = connection.open_bi().await?;
        let keys = records
            .stream(record_stream_context(send.id()))
            .map_err(|error| refused(&error))?;
        Ok((
            RecordWriter::new(send, keys.sealer),
            RecordReader::new(recv, keys.opener),
        ))
    }
}

/// What the client offers, and what it expects of an exit with this descriptor.
fn capabilities(descriptor_commit: [u8; 32]) -> Result<(Vec<u8>, Vec<u8>), HarnessError> {
    Ok((
        update_suite_list(&DEFAULT_CLIENT_CAPABILITIES, &SUITES, true)?,
        read_relay_capabilities(descriptor_commit, EXIT_ROLE, &SUITES)?,
    ))
}

/// End of a circuit as the close frame of the relay tells it.
pub type RelayClosed = Pin<Box<dyn Future<Output = Option<VpnCircuitEndV1>> + Send>>;

impl<N: Fn() -> u64> Connector for QuicConnector<N> {
    type Reader = RecordReader<RecvStream>;
    type Writer = RecordWriter<SendStream>;
    type Ended = RelayClosed;

    async fn connect(&mut self, payer: &mut Payer) -> Result<ConnectedIo<Self>, CircuitError> {
        let connecting = self
            .endpoint
            .connect(self.address, &self.pins.tls_server_name)
            .map_err(connect_error)?;
        let connection = timeout(CONNECT_LIMIT, connecting)
            .await
            .map_err(|_| connect_error("the relay did not answer in time"))?
            .map_err(|error| connection_ended(&error))?;
        let handshake = timeout(HANDSHAKE_LIMIT, self.handshake(&connection, payer))
            .await
            .unwrap_or_else(|_| {
                Err(HandshakeError::Refused(
                    "the relay did not finish the handshake in time".to_owned(),
                ))
            });
        match handshake {
            Ok((writer, reader)) => Ok(CircuitIo {
                reader,
                writer,
                ended: Box::pin(async move { circuit_end(&connection.closed().await) }),
            }),
            Err(HandshakeError::Refused(reason)) => {
                connection.close(0_u32.into(), b"handshake failed");
                Err(CircuitError::Connect(reason))
            }
            Err(HandshakeError::Connection(error)) => Err(connection_ended(&error)),
            Err(HandshakeError::Stream(error)) => {
                match timeout(REASON_LIMIT, connection.closed()).await {
                    Ok(closed) => Err(connection_ended(&closed)),
                    Err(_) => Err(connect_error(error)),
                }
            }
        }
    }
}

enum HandshakeError {
    /// The connection ended.
    Connection(ConnectionError),
    /// The stream broke. The relay may have sent the reason in its close frame.
    Stream(io::Error),
    /// This side gave up.
    Refused(String),
}

impl From<ConnectionError> for HandshakeError {
    fn from(error: ConnectionError) -> Self {
        Self::Connection(error)
    }
}

impl From<io::Error> for HandshakeError {
    fn from(error: io::Error) -> Self {
        Self::Stream(error)
    }
}

fn connect_error(error: impl ToString) -> CircuitError {
    CircuitError::Connect(error.to_string())
}

/// Say whether [`QuicConnector::shipping`] can work at all, before anything else is prepared.
///
/// # Errors
/// Always fails until the QUIC implementation is qualified.
pub fn ensure_qualified_transport() -> Result<(), CircuitError> {
    Err(connect_error(QUIC_DEPENDENCY_BLOCK_REASON))
}

/// Describe how the relay or the network ended a connection.
///
/// The relay chooses the text of its own close. A root process writes the result to its state file
/// and to the terminal, so only the reasons of this protocol are taken from it.
fn connection_ended(error: &ConnectionError) -> CircuitError {
    if let Some(end) = circuit_end(error) {
        return CircuitError::Ended(end);
    }
    match error {
        ConnectionError::ApplicationClosed(close) => {
            connect_error(format!("closed by the relay (code {})", close.error_code))
        }
        ConnectionError::ConnectionClosed(close) => {
            connect_error(format!("closed by the relay: {}", close.error_code))
        }
        _ => connect_error(error),
    }
}

fn circuit_end(error: &ConnectionError) -> Option<VpnCircuitEndV1> {
    match error {
        ConnectionError::ApplicationClosed(close) => VpnCircuitEndV1::from_reason(&close.reason),
        _ => None,
    }
}

async fn read_frame(recv: &mut RecvStream) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;
    let length = usize::from(recv.read_u16().await?);
    if length > MAX_RELAY_HELLO_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut frame = vec![0; length];
    AsyncReadExt::read_exact(recv, &mut frame).await?;
    Ok(frame)
}

async fn write_frame(send: &mut SendStream, frame: &[u8]) -> io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let length = u16::try_from(frame.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    send.write_u16(length).await?;
    AsyncWriteExt::write_all(send, frame).await
}

fn record_stream_context(stream: StreamId) -> RecordStreamContext {
    let initiator = match stream.initiator() {
        Side::Client => RecordEndpoint::Client,
        Side::Server => RecordEndpoint::Relay,
    };
    let kind = match stream.dir() {
        Dir::Bi => RecordStreamKind::Bidirectional,
        Dir::Uni => RecordStreamKind::Unidirectional,
    };
    RecordStreamContext::new(initiator, kind, stream.index())
}

fn client_config(relay_tls_spki_sha256: [u8; 32]) -> Result<ClientConfig, CircuitError> {
    let tls = Arc::new(tls_client_config(relay_tls_spki_sha256));
    let crypto = QuicClientConfig::try_from(tls).map_err(connect_error)?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    let mut transport = TransportConfig::default();
    transport
        .max_concurrent_uni_streams(VarInt::from_u32(8))
        .max_concurrent_bidi_streams(VarInt::from_u32(8))
        .datagram_receive_buffer_size(Some(DISCARDED_DATAGRAM_BYTES))
        .datagram_send_buffer_size(0)
        .keep_alive_interval(Some(KEEPALIVE_INTERVAL))
        .max_idle_timeout(Some(
            IdleTimeout::try_from(IDLE_TIMEOUT).map_err(connect_error)?,
        ));
    config.transport_config(Arc::new(transport));
    Ok(config)
}

fn tls_client_config(relay_tls_spki_sha256: [u8; 32]) -> rustls::ClientConfig {
    let verifier: Arc<dyn ServerCertVerifier> = Arc::new(PinnedSpkiVerifier {
        relay_tls_spki_sha256,
    });
    // Match Quinn's AWS-LC provider without consulting a process-wide default.
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("AWS-LC supports the default TLS protocol versions")
    .dangerous()
    .with_custom_certificate_verifier(verifier)
    .with_no_client_auth();
    // The ticket is submitted after the QUIC setup. Replayable early data must not pass it.
    tls.enable_early_data = false;
    tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
    tls
}

fn ensure_soranet_alpn(connection: &Connection) -> Result<(), String> {
    let handshake = connection
        .handshake_data()
        .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
        .ok_or("the relay connection has no TLS handshake data")?;
    validate_soranet_alpn(handshake.protocol.as_deref())
}

fn validate_soranet_alpn(protocol: Option<&[u8]>) -> Result<(), String> {
    if protocol == Some(SORANET_QUIC_ALPN) {
        Ok(())
    } else {
        Err("relay TLS did not negotiate the exact SoraNet QUIC ALPN".to_owned())
    }
}

#[derive(Debug)]
struct PinnedSpkiVerifier {
    relay_tls_spki_sha256: [u8; 32],
}

impl ServerCertVerifier for PinnedSpkiVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        verify_relay_tls_spki_pin(end_entity.as_ref(), &self.relay_tls_spki_sha256)?;
        verifier_of(end_entity)?.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verifier_of(cert)?.verify_tls12_signature(message, cert, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verifier_of(cert)?.verify_tls13_signature(message, cert, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        use rustls::SignatureScheme;
        vec![
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ED25519,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PKCS1_SHA256,
        ]
    }
}

fn verify_relay_tls_spki_pin(certificate: &[u8], expected: &[u8; 32]) -> Result<(), rustls::Error> {
    let digest = leaf_certificate_spki_sha256(certificate).map_err(|error| {
        rustls::Error::General(format!("invalid relay leaf certificate: {error}"))
    })?;
    if digest == *expected {
        Ok(())
    } else {
        Err(rustls::Error::General(
            "relay TLS SPKI pin mismatch".to_owned(),
        ))
    }
}

/// Verifier that trusts exactly this certificate.
fn verifier_of(
    certificate: &CertificateDer<'_>,
) -> Result<Arc<WebPkiServerVerifier>, rustls::Error> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(certificate.as_ref().to_vec()))?;
    WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
    )
    .build()
    .map_err(|error| rustls::Error::General(format!("TLS verifier config error: {error}")))
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{
        KeyPair,
        soranet::handshake::{RelayAuthenticationSignerV1, process_client_hello},
    };

    use super::*;
    use crate::test_support::{key, wire};

    /// Relay of the wire vectors.
    fn pins() -> RelayPins {
        RelayPins {
            endpoint: "/ip4/1.1.1.1/udp/443/quic".to_owned(),
            relay_id: [0x55; 32],
            mldsa65_public_key: vec![2; 1_952],
            descriptor_commit: [3; 32],
            tls_spki_sha256: [4; 32],
            certificate_sha256: [5; 32],
            directory_snapshot_digest: [6; 32],
            tls_server_name: "relay.example".to_owned(),
        }
    }

    /// Ed25519 and ML-DSA-65 identity of the relay.
    fn identities() -> (KeyPair, KeyPair) {
        let mldsa65 =
            KeyPair::try_from_seed(vec![0x45; 32], Algorithm::MlDsa).expect("relay identity");
        (key(0x44), mldsa65)
    }

    /// Pins with usable identities.
    fn valid_pins() -> RelayPins {
        let bytes = |key: &KeyPair| key.public_key().try_to_bytes().expect("key").1.to_vec();
        let (ed25519, mldsa65) = identities();
        RelayPins {
            relay_id: bytes(&ed25519).try_into().expect("32 bytes"),
            mldsa65_public_key: bytes(&mldsa65),
            ..pins()
        }
    }

    #[test]
    fn the_handshake_binding_matches_its_wire_vector() {
        assert_eq!(
            pins().handshake_binding(&wire("ticket")).as_slice(),
            wire("handshake_binding")
        );
    }

    #[test]
    fn the_shipping_connector_stays_closed() {
        let address = "203.0.114.1:443".parse().expect("address");
        let error = QuicConnector::shipping(valid_pins(), address, || 0)
            .err()
            .expect("the transport is not qualified");
        assert!(error.to_string().contains(QUIC_DEPENDENCY_BLOCK_REASON));
        assert!(QUIC_DEPENDENCY_BLOCK_REASON.contains("locked quinn-proto;"));
        assert!(ensure_qualified_transport().is_err());
    }

    #[tokio::test]
    async fn the_test_connector_reaches_only_this_host() {
        for address in ["203.0.114.1:443", "10.0.0.1:443", "[2001:db8::1]:443"] {
            let address = address.parse().expect("address");
            assert!(QuicConnector::loopback(valid_pins(), address, || 0).is_err());
        }
        let local = "127.0.0.1:443".parse().expect("address");
        QuicConnector::loopback(valid_pins(), local, || 0).expect("loopback connector");
        assert!(
            QuicConnector::loopback(pins(), local, || 0).is_err(),
            "unusable keys"
        );
    }

    #[test]
    fn the_helper_does_not_request_the_gated_strict_mode() {
        let (client, relay) = capabilities([3; 32]).expect("capabilities");
        for vector in [client, relay] {
            let parsed = iroha_crypto::soranet::handshake::parse_capabilities(&vector)
                .expect("canonical capability vector");
            assert!(parsed.iter().all(|capability| capability.ty != 0x0203));
        }
    }

    #[test]
    fn a_relay_with_the_certified_suites_completes_the_handshake() {
        let pins = valid_pins();
        let (ed25519, mldsa65) = identities();
        let (ed25519, mldsa65) = (Arc::new(ed25519), Arc::new(mldsa65));
        let signer = RelayAuthenticationSignerV1::try_new(
            Arc::clone(&ed25519),
            Arc::clone(&mldsa65),
            pins.certificate_sha256,
        )
        .expect("relay signer");
        let verifier = RelayAuthenticationVerifierV1::try_new(
            ed25519.public_key().clone(),
            mldsa65.public_key().clone(),
            pins.certificate_sha256,
        )
        .expect("relay keys");
        let (client, expected) = capabilities(pins.descriptor_commit).expect("capabilities");
        let params = RuntimeParams {
            descriptor_commit: &pins.descriptor_commit,
            client_capabilities: &client,
            relay_capabilities: &expected,
            tls_server_name: &pins.tls_server_name,
            ..RuntimeParams::soranet_defaults()
        };
        for certified in [SUITES.as_slice(), &[HandshakeSuite::Nk3PqForwardSecure]] {
            let advertised = read_relay_capabilities(pins.descriptor_commit, EXIT_ROLE, certified)
                .expect("relay capabilities");
            let at_relay = RuntimeParams {
                relay_capabilities: &advertised,
                ..params.clone()
            };
            let mut rng = StdRng::seed_from_u64(1);
            let (hello, state) = build_client_hello(&params, &mut rng).expect("hello");
            let (answer, relay) =
                process_client_hello(&hello, &at_relay, &signer, &mut rng).expect("answer");
            let client =
                client_handle_relay_hello(state, &answer, &verifier, &params).expect("session");
            assert_eq!(client.transcript_hash, relay.transcript_hash);
            assert_eq!(client.handshake_suite, HandshakeSuite::Nk3PqForwardSecure);
        }
    }

    #[test]
    fn early_data_is_disabled_and_the_exact_protocol_is_required() {
        let tls = tls_client_config([0x55; 32]);
        assert_eq!(tls.alpn_protocols, vec![SORANET_QUIC_ALPN.to_vec()]);
        assert!(!tls.enable_early_data);
        validate_soranet_alpn(Some(SORANET_QUIC_ALPN)).expect("the canonical protocol");
        for protocol in [None, Some(b"".as_slice()), Some(b"h3".as_slice())] {
            assert!(validate_soranet_alpn(protocol).is_err());
        }
    }

    #[test]
    fn the_tls_pin_accepts_only_the_signed_public_key() {
        let certificate =
            include_bytes!("../../../certs/google_attestation_root_ecdsa.der").as_slice();
        assert!(
            verifier_of(&CertificateDer::from(certificate))
                .expect("a verifier although several providers are enabled")
                .supported_verify_schemes()
                .contains(&rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
        );
        let mut digest = leaf_certificate_spki_sha256(certificate).expect("fixture");
        verify_relay_tls_spki_pin(certificate, &digest).expect("the signed key");
        digest[0] ^= 1;
        assert!(verify_relay_tls_spki_pin(certificate, &digest).is_err());
    }

    /// Two endpoints on this host, connected with the client configuration of the helper.
    async fn connected() -> (Endpoint, Endpoint, Connection, Connection) {
        let certified =
            rcgen::generate_simple_self_signed(vec!["relay.example".to_owned()]).expect("cert");
        let certificate = certified.cert.der().clone();
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der())
                .into(),
        )
        .expect("server certificate");
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).expect("server crypto");
        let any = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0);
        let relay = Endpoint::server(quinn::ServerConfig::with_crypto(Arc::new(crypto)), any)
            .expect("relay socket");
        let mut client = Endpoint::client(any).expect("client socket");
        let pin = leaf_certificate_spki_sha256(&certificate).expect("pin");
        client.set_default_client_config(client_config(pin).expect("client configuration"));
        let connecting = client
            .connect(relay.local_addr().expect("address"), "relay.example")
            .expect("connect");
        let (relay_side, client_side) = tokio::join!(
            async { relay.accept().await.expect("incoming").await },
            connecting
        );
        (
            relay,
            client,
            relay_side.expect("relay connection"),
            client_side.expect("client connection"),
        )
    }

    #[tokio::test]
    async fn padding_datagrams_of_any_size_are_accepted_and_discarded() {
        let (_relay_endpoint, _client_endpoint, relay, client) = connected().await;
        let largest = relay
            .max_datagram_size()
            .expect("the client accepts datagrams");
        for size in [1, 512, 1_024, largest] {
            for _ in 0..64 {
                relay
                    .send_datagram_wait(vec![0_u8; size].into())
                    .await
                    .expect("send");
            }
        }
        // A stream that follows them proves that the client kept its connection.
        let mut send = relay.open_uni().await.expect("stream");
        send.write_all(b"alive").await.expect("write");
        send.finish().expect("finish");
        let mut recv = client.accept_uni().await.expect("stream");
        assert_eq!(recv.read_to_end(16).await.expect("read"), b"alive");
    }

    #[tokio::test]
    async fn the_close_frame_names_the_end_of_the_circuit() {
        for (reason, expected) in [
            (
                VpnCircuitEndV1::Closed.reason(),
                Some(VpnCircuitEndV1::Closed),
            ),
            ("something else", None),
        ] {
            let (_relay_endpoint, _client_endpoint, relay, client) = connected().await;
            relay.close(0_u32.into(), reason.as_bytes());
            assert_eq!(circuit_end(&client.closed().await), expected);
        }
    }

    #[tokio::test]
    async fn text_that_the_relay_chooses_reaches_no_message() {
        const TEXT: &str = "chosen by the relay";
        let (_relay_endpoint, _client_endpoint, relay, client) = connected().await;
        let (mut send, mut recv) = client.open_bi().await.expect("stream");
        relay.close(7_u32.into(), TEXT.as_bytes());
        let closed = client.closed().await;
        assert!(closed.to_string().contains(TEXT), "the test sends the text");
        let message = connection_ended(&closed).to_string();
        assert!(!message.contains(TEXT), "{message}");
        assert!(message.contains("code 7"), "{message}");
        // Errors of the streams go to the same places.
        let write = write_frame(&mut send, b"x").await.expect_err("closed");
        let read = read_frame(&mut recv).await.expect_err("closed");
        for error in [write, read] {
            assert!(!error.to_string().contains(TEXT), "{error}");
        }
    }
}
