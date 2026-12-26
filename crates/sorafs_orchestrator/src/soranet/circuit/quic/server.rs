//! Inbound half of the private-read transport. The relay binds the socket and
//! decides whom to admit. This module opens nothing.
use super::*;
use crate::soranet::{RelayId, governance::DirectoryChain};
use iroha_crypto::soranet::certificate::{PRIVATE_READ_ENDPOINT_TAG, leaf_certificate_spki_sha256};
use quinn::{
    Incoming, NoneTokenLog, ServerConfig, ValidationTokenConfig, crypto::rustls::QuicServerConfig,
    rustls::pki_types::PrivateKeyDer,
};
use std::time::Duration;

// Handshakes that the relay has not taken from the endpoint yet.
const MAX_INCOMING: usize = 64;
const INCOMING_BYTES: u64 = 64 * 1024;

/// TLS identity of a private-read listener with its QUIC settings: one ordered
/// stream per connection, no early data, resumption, reusable tokens, datagrams or migration.
pub struct ReadIdentity {
    config: ServerConfig,
    spki: [u8; 32],
}
impl ReadIdentity {
    /// Use a certificate chain, leaf first, and its private key.
    ///
    /// # Errors
    /// Refuses an empty chain and a key that does not match the leaf.
    pub fn new(
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> io::Result<Self> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let leaf = chain.first().ok_or_else(invalid)?;
        let spki = leaf_certificate_spki_sha256(leaf).map_err(|_| invalid())?;
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| invalid())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|_| invalid())?;
        tls.alpn_protocols = vec![PRIVATE_READ_ALPN.to_vec()];
        tls.max_early_data_size = 0;
        tls.send_tls13_tickets = 0;
        let crypto = QuicServerConfig::try_from(tls).map_err(|_| invalid())?;
        // A token that a reader can reuse would replace the proof of its address for two weeks.
        let mut tokens = ValidationTokenConfig::default();
        tokens.sent(0).log(Arc::new(NoneTokenLog));
        let mut config = ServerConfig::with_crypto(Arc::new(crypto));
        config
            .validation_token_config(tokens)
            .transport_config(transport(1)?)
            .max_incoming(MAX_INCOMING)
            .incoming_buffer_size(INCOMING_BYTES)
            .incoming_buffer_size_total(INCOMING_BYTES * MAX_INCOMING as u64)
            // Peer quotas are keyed to the address that was validated.
            .migration(false);
        Ok(Self { config, spki })
    }

    /// Settings for the endpoint that the caller binds.
    pub fn server_config(&self) -> ServerConfig {
        self.config.clone()
    }

    /// Whether the directory sends readers of relay `id` to this TLS key. Any
    /// other certified endpoint of the relay belongs to a different service.
    pub fn is_certified_by(&self, chain: &DirectoryChain, id: &RelayId) -> bool {
        chain
            .directory()
            .entries()
            .iter()
            .filter(|relay| relay.relay_id == *id)
            .filter_map(|relay| relay.certificate())
            .flat_map(|bundle| &bundle.certificate.endpoints)
            .any(|endpoint| {
                endpoint.tls_spki_sha256 == self.spki
                    && endpoint
                        .tags
                        .iter()
                        .any(|tag| tag == PRIVATE_READ_ENDPOINT_TAG)
            })
    }
}

/// Complete one admitted connection's TLS handshake and accept its only stream.
///
/// The connection closes when the stream drops, with code 0 after a complete
/// exchange and code 1 otherwise. Neither says more than that.
///
/// # Errors
/// Refuses another ALPN or stream, and a peer that needs longer than `patience`.
pub async fn accept(incoming: Incoming, patience: Duration) -> io::Result<ReadStream> {
    let start = Instant::now();
    let deadline = ReadDeadline::new(u64::MAX, start + MAX_LIFETIME)?;
    timeout_at(start + patience.min(MAX_LIFETIME), async {
        let connecting = incoming.accept().map_err(|_| denied())?;
        let transport = ReadConnection::new(connecting.await.map_err(|_| denied())?);
        let connection = &transport.connection;
        let handshake = connection
            .handshake_data()
            .and_then(|value| value.downcast::<HandshakeData>().ok())
            .ok_or_else(denied)?;
        if handshake.protocol.as_deref() != Some(PRIVATE_READ_ALPN) {
            return Err(denied());
        }
        let streams = connection.accept_bi().await.map_err(|_| denied())?;
        ReadStream::new(transport, streams, deadline, None)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::{
        super::loopback::{ANSWER, Listener, outbound, target},
        *,
    };
    use iroha_crypto::soranet::handshake::SORANET_QUIC_ALPN;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    const PATIENCE: Duration = Duration::from_secs(20);

    // The production identity in place of the fixture's hand-written settings.
    fn listener() -> Listener {
        let entry = Listener::new(1);
        let identity = entry.leaf.identity();
        assert_eq!(identity.spki, entry.leaf.pin);
        entry
            .socket
            .set_server_config(Some(identity.server_config()));
        entry
    }

    #[test]
    fn an_identity_needs_a_leaf_and_its_own_key() {
        let [one, two] = std::array::from_fn(|_| {
            let rcgen::CertifiedKey { cert, signing_key } =
                rcgen::generate_simple_self_signed(vec!["relay.example".to_owned()]).unwrap();
            let key = PrivateKeyDer::try_from(signing_key.serialize_der()).unwrap();
            (cert.der().clone(), key)
        });
        assert!(ReadIdentity::new(vec![], one.1.clone_key()).is_err());
        assert!(ReadIdentity::new(vec![one.0.clone()], two.1).is_err());
        assert!(ReadIdentity::new(vec![one.0], one.1).is_ok());
    }

    #[tokio::test]
    async fn both_ends_report_only_whether_the_exchange_completed() {
        tokio::time::timeout(Duration::from_secs(60), async {
            for complete in [true, false] {
                let entry = listener();
                let connector = entry.leaf.connector(&outbound());
                // The peer learns of a stream with its first bytes.
                let ask = async {
                    let mut client = entry.dial(&connector, target(&entry)).await.unwrap();
                    client.write_all(b"question").await.unwrap();
                    client
                };
                let (mut client, mut server) = tokio::join!(ask, async {
                    let incoming = entry.socket.accept().await.unwrap();
                    accept(incoming, PATIENCE).await.unwrap()
                });
                let ends = [&client, &server].map(|end| end.transport.connection.clone());
                let request = async {
                    let sent = client.shutdown().await;
                    let mut answer = Vec::new();
                    let received = client.read_to_end(&mut answer).await;
                    drop(client);
                    if complete {
                        sent.unwrap();
                        received.unwrap();
                        assert_eq!(answer, b"answer");
                    } else {
                        received.unwrap_err();
                    }
                };
                let reply = async {
                    let mut question = Vec::new();
                    server.read_to_end(&mut question).await.unwrap();
                    assert_eq!(question, b"question");
                    if complete {
                        server.write_all(b"answer").await.unwrap();
                        // Returns only when the peer has the complete answer.
                        server.shutdown().await.unwrap();
                    }
                    drop(server);
                };
                tokio::join!(request, reply);
                // Either end may close first. Both use the same code.
                for connection in ends {
                    match connection.closed().await {
                        ConnectionError::LocallyClosed => {}
                        ConnectionError::ApplicationClosed(close) => {
                            assert_eq!(close.error_code.into_inner(), u64::from(!complete));
                            assert!(close.reason.is_empty());
                        }
                        other => panic!("not an application close: {other:?}"),
                    }
                }
            }
        })
        .await
        .expect("a transport end did not close");
    }

    #[tokio::test]
    async fn a_silent_peer_and_another_protocol_get_no_stream() {
        tokio::time::timeout(Duration::from_secs(60), async {
            let entry = listener();
            let connector = entry.leaf.connector(&outbound());
            // The client opens its stream without writing, which sends nothing.
            let (client, refused) = tokio::join!(entry.dial(&connector, target(&entry)), async {
                let incoming = entry.socket.accept().await.unwrap();
                accept(incoming, Duration::from_secs(5)).await
            });
            assert_eq!(refused.err().unwrap().kind(), io::ErrorKind::TimedOut);
            let client = client.unwrap();
            assert!(matches!(
                client.transport.connection.closed().await,
                ConnectionError::ApplicationClosed(close)
                    if close.error_code == 1u32.into() && close.reason.is_empty()
            ));

            // The general relay protocol ends inside the TLS handshake.
            let client = outbound();
            let general = entry.leaf.client_config(SORANET_QUIC_ALPN);
            let port = entry.socket.local_addr().unwrap().port();
            let address = SocketAddr::new(ANSWER.into(), port);
            let dial = client.connect_with(general, address, &entry.name).unwrap();
            let (dialed, accepted) = tokio::join!(dial, async {
                let incoming = entry.socket.accept().await.unwrap();
                accept(incoming, PATIENCE).await
            });
            assert!(dialed.is_err());
            assert_eq!(
                accepted.err().unwrap().kind(),
                io::ErrorKind::PermissionDenied
            );
        })
        .await
        .expect("a refused peer was not closed");
    }
}
