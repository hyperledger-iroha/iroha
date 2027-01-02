//! One authenticated `SoraNet` circuit and its protected exit stream.
use super::{RouteError, relay::RelayTarget, strict};
use iroha_crypto::soranet::{
    certificate::leaf_certificate_spki_sha256,
    handshake::{
        ClientState, MAX_HANDSHAKE_FRAME_LEN, SORANET_QUIC_ALPN, build_client_hello,
        client_handle_relay_hello,
    },
    record::{RecordEndpoint, RecordLayer, RecordStreamContext, RecordStreamKind},
};
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KAIGI_ROUTE_FRAME_BLOCK_BYTES_V1, KAIGI_ROUTE_FRAME_MAX_BYTES_V1, KaigiCircuitBindingV1,
        KaigiRoutePathV1,
    },
};
use quinn::{
    ClientConfig, Connection, Endpoint, NoneTokenStore, RecvStream, SendStream, TransportConfig,
    VarInt,
    crypto::rustls::{HandshakeData, QuicClientConfig},
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_name,
    },
    crypto::{WebPkiSupportedAlgorithms, aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::ParsedCertificate,
};
use std::{
    fmt, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, DuplexStream, WriteHalf},
    task::JoinHandle,
};

iroha_crypto::define_soranet_record_io_adapters!(record_io);

pub(super) type Reader = Box<dyn AsyncRead + Unpin + Send>;
pub(super) enum Writer {
    Stream(Box<record_io::RecordWriter<SendStream>>),
    Strict(WriteHalf<DuplexStream>),
}
impl Writer {
    pub(super) async fn write_now(&mut self, bytes: &[u8]) -> io::Result<()> {
        let writer: &mut (dyn AsyncWrite + Send + Unpin) = match self {
            Self::Stream(stream) => stream.as_mut(),
            Self::Strict(stream) => stream,
        };
        writer.write_all(bytes).await?;
        writer.flush().await
    }

    pub(super) async fn finish(&mut self) -> io::Result<()> {
        match self {
            Self::Stream(stream) => {
                stream.shutdown().await?;
                let _ = stream.get_ref().stopped().await.map_err(io::Error::other)?;
                Ok(())
            }
            Self::Strict(stream) => stream.shutdown().await,
        }
    }
}

enum Transport {
    Streams(RecordLayer),
    Strict(DuplexStream),
}

// Four typical cover cells, independent of any size selected in the handshake.
const PADDING_BUFFER: usize = 4 * KAIGI_ROUTE_FRAME_BLOCK_BYTES_V1;
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// What a relay can send ahead of the member. It bounds the media that is already old when the
/// member reads it.
const RECEIVE_WINDOW_BYTES: u32 = 1_024 * 1_024;
/// What waits in the QUIC stack for the relay. Beyond it, sending waits.
const SEND_WINDOW_BYTES: u64 = 512 * 1_024;

/// A circuit to a relay that has proved its identity.
pub(super) struct Circuit {
    connection: Connection,
    // Its socket serves this circuit only, so that two circuits share no port or connection ID.
    _endpoint: Endpoint,
    transport: Option<Transport>,
    datagrams: JoinHandle<()>,
    transcript_hash: Digest32,
}

/// One protected exit stream, and what a credential for it must name.
pub(super) struct Exit {
    pub(super) binding: KaigiCircuitBindingV1,
    pub(super) reader: Reader,
    pub(super) writer: Writer,
}

impl Exit {
    pub(super) fn stream(
        transcript_hash: Digest32,
        records: &RecordLayer,
        send: SendStream,
        receive: RecvStream,
    ) -> Result<Self, RouteError> {
        let stream = send.id();
        let protection = records
            .stream(RecordStreamContext::new(
                RecordEndpoint::Client,
                RecordStreamKind::Bidirectional,
                stream.index(),
            ))
            .map_err(|error| failed(&error))?;
        Ok(Self {
            binding: KaigiCircuitBindingV1 {
                transcript_hash,
                path: KaigiRoutePathV1::Stream(VarInt::from(stream).into_inner()),
            },
            reader: Box::new(record_io::RecordReader::new(receive, protection.opener)),
            writer: Writer::Stream(Box::new(record_io::RecordWriter::new(
                send,
                protection.sealer,
            ))),
        })
    }

    pub(super) fn strict(transcript_hash: Digest32, io: DuplexStream) -> Self {
        let (reader, writer) = tokio::io::split(io);
        Self {
            binding: KaigiCircuitBindingV1 {
                transcript_hash,
                path: KaigiRoutePathV1::StrictExit(strict::LANE),
            },
            reader: Box::new(reader),
            writer: Writer::Strict(writer),
        }
    }
}

impl Drop for Circuit {
    fn drop(&mut self) {
        self.close();
    }
}

/// A prepared first message with the credential that commits to it. The relay has seen neither.
pub(super) struct Admitted<'a> {
    relay: &'a RelayTarget,
    hello: Vec<u8>,
    state: ClientState,
    credential: Vec<u8>,
}

impl<'a> Admitted<'a> {
    pub(super) async fn earn(relay: &'a RelayTarget) -> Result<Self, RouteError> {
        let (hello, state) = build_client_hello(&relay.handshake(), &mut rand::rngs::SysRng)
            .map_err(|error| failed(&error))?;
        let credential = relay.admission(&hello).await?;
        Ok(Self {
            relay,
            hello,
            state,
            credential,
        })
    }
}

fn failed(error: &dyn fmt::Display) -> RouteError {
    RouteError::Circuit(error.to_string())
}

impl Circuit {
    /// End the circuit now. Anything still queued is lost.
    pub(super) fn close(&self) {
        self.connection.close(VarInt::from_u32(0), b"");
        self.datagrams.abort();
    }

    /// Whether the connection still stood a moment ago.
    pub(super) fn is_open(&self) -> bool {
        self.connection.close_reason().is_none()
    }

    /// Dial the relay and authenticate it.
    pub(super) async fn open(admitted: Admitted<'_>) -> Result<Self, RouteError> {
        let Admitted {
            relay,
            hello,
            state,
            credential,
        } = admitted;
        let address = relay.resolve().await?;
        let any = match address {
            SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        let endpoint = Endpoint::client(SocketAddr::new(any, 0))?;
        let connection = endpoint
            .connect_with(
                client_config(relay.endpoint().tls_spki_sha256, relay.strict)?,
                address,
                &relay.endpoint().tls_server_name,
            )
            .map_err(|error| failed(&error))?
            .await
            .map_err(|error| failed(&error))?;
        let protocol = connection
            .handshake_data()
            .and_then(|data| data.downcast::<HandshakeData>().ok())
            .and_then(|data| data.protocol);
        if protocol.as_deref() != Some(SORANET_QUIC_ALPN) {
            return Err(failed(&"the relay did not negotiate the SoraNet protocol"));
        }

        let (mut send, mut receive) = connection.open_bi().await.map_err(|error| failed(&error))?;
        write_frame(&mut send, &credential).await?;
        write_frame(&mut send, &hello).await?;
        send.finish().map_err(|error| failed(&error))?;
        let answer = read_only_frame(&mut receive).await?;
        let session =
            client_handle_relay_hello(state, &answer, &relay.identity, &relay.handshake())
                .map_err(|error| failed(&error))?;

        if session.strict_constant_rate != relay.strict {
            return Err(failed(
                &"the signed relay transport profile differs from the request",
            ));
        }
        let records = RecordLayer::new(session.session_key, RecordEndpoint::Client)
            .map_err(|error| failed(&error))?;
        let (transport, datagrams) = if relay.strict {
            let (io, task) = strict::start(connection.clone(), &records)?;
            (Transport::Strict(io), task)
        } else {
            let size = usize::from(session.padding_cell_bytes.unwrap_or(0));
            if size > PADDING_BUFFER {
                return Err(RouteError::Protocol(
                    "the signed padding size exceeds the receive buffer",
                ));
            }
            (
                Transport::Streams(records),
                tokio::spawn(padding(connection.clone(), size)),
            )
        };
        Ok(Self {
            connection,
            _endpoint: endpoint,
            transport: Some(transport),
            datagrams,
            transcript_hash: session.transcript_hash,
        })
    }

    /// Open an exit stream. The relay admits it once it has seen the handshake stream end.
    pub(super) async fn exit(&mut self) -> Result<Exit, RouteError> {
        match self.transport.take() {
            Some(Transport::Streams(records)) => {
                let (send, receive) = self
                    .connection
                    .open_bi()
                    .await
                    .map_err(|error| failed(&error))?;
                Exit::stream(self.transcript_hash, &records, send, receive)
            }
            Some(Transport::Strict(io)) => Ok(Exit::strict(self.transcript_hash, io)),
            None => Err(RouteError::Protocol("this circuit already carried a route")),
        }
    }
}

/// Ordinary Kaigi only accepts the agreed padding cells on the DATAGRAM channel.
async fn padding(connection: Connection, size: usize) {
    while let Ok(cell) = connection.read_datagram().await {
        if size == 0 || cell.len() != size || cell.iter().any(|&byte| byte != 0) {
            connection.close(1u32.into(), b"invalid padding");
            return;
        }
    }
}

async fn write_frame(send: &mut SendStream, frame: &[u8]) -> Result<(), RouteError> {
    let length = u16::try_from(frame.len())
        .map_err(|_| failed(&"a handshake message is too long"))?
        .to_be_bytes();
    for bytes in [length.as_slice(), frame] {
        send.write_all(bytes)
            .await
            .map_err(|error| failed(&error))?;
    }
    Ok(())
}

/// Read one length-prefixed message and the end of its stream.
async fn read_only_frame(receive: &mut RecvStream) -> Result<Vec<u8>, RouteError> {
    let bytes = receive
        .read_to_end(2 + MAX_HANDSHAKE_FRAME_LEN)
        .await
        .map_err(|error| failed(&error))?;
    match bytes.split_first_chunk() {
        Some((length, frame)) if usize::from(u16::from_be_bytes(*length)) == frame.len() => {
            Ok(frame.to_vec())
        }
        _ => Err(failed(&"the relay's handshake message is malformed")),
    }
}

fn client_config(spki_sha256: [u8; 32], strict: bool) -> Result<ClientConfig, RouteError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let verifier = PinnedRelay {
        spki_sha256,
        algorithms: provider.signature_verification_algorithms,
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| failed(&error))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
    // Early data can be replayed, and a resumed session would link two circuits of one member.
    tls.enable_early_data = false;
    tls.resumption = rustls::client::Resumption::disabled();
    let crypto = QuicClientConfig::try_from(tls).map_err(|error| failed(&error))?;

    let mut transport = TransportConfig::default();
    transport
        .allow_spin(false)
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .datagram_receive_buffer_size(Some(PADDING_BUFFER))
        .datagram_send_buffer_size(0)
        .stream_receive_window(VarInt::from_u32(RECEIVE_WINDOW_BYTES))
        .receive_window(VarInt::from_u32(RECEIVE_WINDOW_BYTES))
        .send_window(SEND_WINDOW_BYTES)
        .keep_alive_interval((!strict).then_some(KEEP_ALIVE))
        .max_idle_timeout(Some(
            IDLE_TIMEOUT.try_into().map_err(|error| failed(&error))?,
        ));
    if strict {
        strict::configure(&mut transport);
    }
    let mut config = ClientConfig::new(Arc::new(crypto));
    config
        .token_store(Arc::new(NoneTokenStore))
        .transport_config(Arc::new(transport));
    Ok(config)
}

/// Accepts exactly the TLS key that the guard directory certifies for the dialled endpoint.
///
/// The directory is the authority here. A public certificate authority would add nothing to it.
#[derive(Debug)]
struct PinnedRelay {
    spki_sha256: [u8; 32],
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedRelay {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if leaf_certificate_spki_sha256(end_entity).ok() != Some(self.spki_sha256) {
            return Err(rustls::Error::General(
                "the relay's TLS key is not the one in the guard directory".to_owned(),
            ));
        }
        verify_server_name(&ParsedCertificate::try_from(end_entity)?, server_name)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // QUIC has no TLS 1.2.
        Err(rustls::PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig.into())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

// The peer cannot make the member hold more than one longest frame per window.
const _: () = assert!(KAIGI_ROUTE_FRAME_MAX_BYTES_V1 < RECEIVE_WINDOW_BYTES as usize);

#[cfg(test)]
mod tests {
    use super::*;

    impl Circuit {
        /// Observe the lifetime of the datagram worker without retaining the circuit.
        pub(in crate::client) fn datagram_worker(&self) -> tokio::task::AbortHandle {
            self.datagrams.abort_handle()
        }
    }

    #[tokio::test]
    async fn protected_route_resumes_partial_reads_and_flushes_or_reports_interruption() {
        use crate::client::route::Records;
        use futures::FutureExt as _;
        use iroha_crypto::SessionKey;
        use iroha_data_model::soranet::kaigi_route::{
            KaigiHubFrameV1, KaigiRouteCloseV1, KaigiRouteRecordKindV1 as Kind,
        };

        let relay = RecordLayer::new(SessionKey::new(vec![31; 32]), RecordEndpoint::Relay).unwrap();
        let client =
            RecordLayer::new(SessionKey::new(vec![31; 32]), RecordEndpoint::Client).unwrap();
        let body = KaigiHubFrameV1::PeerJoined { label: 7 }
            .encode_wire()
            .unwrap();
        let mut wire = Kind::Frame.header(body.len()).unwrap().to_vec();
        wire.extend_from_slice(&body);
        for (index, interrupt) in [(0, false), (1, true)] {
            let context = RecordStreamContext::new(
                RecordEndpoint::Client,
                RecordStreamKind::Bidirectional,
                index,
            );
            let (out, input) = tokio::io::duplex(64);
            let mut sender =
                record_io::RecordWriter::new(out, relay.stream(context).unwrap().sealer);
            let stream =
                record_io::RecordReader::new(input, client.stream(context).unwrap().opener);
            let mut records = Records::new(Box::new(stream));

            // Stop first in the route header, then in its body, each time after a
            // complete authenticated record. Cancelling next must keep both cursors.
            for segment in [&wire[..2], &wire[2..8]] {
                sender.write_all(segment).await.unwrap();
                crate::tests::soon(sender.flush()).await.unwrap();
                assert!(records.next().now_or_never().is_none());
            }
            // The padded tail exceeds the pipe. Cancel both ends in the middle
            // of one protected record, without submitting its plaintext twice.
            sender.write_all(&wire[8..]).await.unwrap();
            assert!(sender.flush().now_or_never().is_none());
            assert!(records.next().now_or_never().is_none());
            if interrupt {
                drop(sender);
                assert!(matches!(
                    crate::tests::soon(records.next()).await,
                    Err(RouteError::Closed(KaigiRouteCloseV1::Unavailable))
                ));
            } else {
                let (sent, received) =
                    crate::tests::soon(async { tokio::join!(sender.shutdown(), records.next()) })
                        .await;
                sent.unwrap();
                assert_eq!(received.unwrap(), (Kind::Frame, body.clone()));
                assert!(matches!(
                    crate::tests::soon(records.next()).await,
                    Err(RouteError::Closed(KaigiRouteCloseV1::Unavailable))
                ));
            }
        }
    }

    #[test]
    fn only_the_pinned_key_under_its_name_is_accepted() {
        let certified =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()]).expect("certificate");
        let leaf = certified.cert.der();
        let check = |spki_sha256, name: &'static str| {
            PinnedRelay {
                spki_sha256,
                algorithms: aws_lc_rs::default_provider().signature_verification_algorithms,
            }
            .verify_server_cert(
                leaf,
                &[],
                &ServerName::try_from(name).expect("name"),
                &[],
                UnixTime::now(),
            )
        };
        let pin = leaf_certificate_spki_sha256(leaf).expect("SPKI");
        check(pin, "relay.test").expect("pinned key and name");
        check(pin, "other.test").expect_err("another name");
        check([1; 32], "relay.test").expect_err("another key");
    }
}
