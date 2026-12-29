//! A relay reduced to its side of the wire contract, over real QUIC.
use crate::{
    client::{
        RelayAdmission, RelayTarget,
        circuit::{Exit, Writer},
        route::Records,
        strict,
    },
    tests::hub::{Link, TestHub},
};
use iroha_crypto::{
    Algorithm, KeyPair, PublicKey,
    soranet::{
        certificate::{
            CapabilityToggle, RelayCapabilityFlagsV1, RelayCertificateBundleV2,
            RelayCertificateSignaturesV2, RelayCertificateV2, RelayEndpointV2, RelayRolesV2,
            leaf_certificate_spki_sha256,
        },
        directory::AuthenticatedGuardDirectoryRelayV2,
        handshake::{
            HandshakeSuite, RelayAuthenticationSignerV1, RuntimeParams, SORANET_QUIC_ALPN,
            SessionSecrets, inspect_client_hello, process_client_hello, read_relay_capabilities,
            require_strict_constant_rate,
        },
        pow::{Ticket, derive_admission_transcript},
        puzzle::{self, ChallengeBinding},
        record::{RecordEndpoint, RecordLayer},
    },
};
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KaigiCircuitBindingV1, KaigiHubFrameV1 as Frame, KaigiRouteCloseV1 as Close,
        KaigiRouteOpenV1, KaigiRoutePathV1, KaigiRouteRecordKindV1 as Kind,
    },
};
use quinn::{
    Connection, Endpoint, RecvStream, ServerConfig, TransportConfig, VarInt,
    crypto::rustls::QuicServerConfig,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::{
    net::SocketAddr,
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{io::AsyncReadExt as _, sync::Notify};

const TLS_NAME: &str = "relay.test";

/// The cheapest puzzle the protocol admits.
pub(crate) fn puzzle_parameters() -> puzzle::Parameters {
    puzzle::Parameters::try_new(
        NonZeroU32::new(puzzle::MIN_MEMORY_KIB).expect("memory"),
        NonZeroU32::MIN,
        NonZeroU32::MIN,
        1,
        Duration::from_secs(300),
        Duration::from_secs(30),
    )
    .expect("puzzle parameters")
}

/// What the relay does with an exit stream once its circuit stands.
#[derive(Clone)]
pub(crate) enum Behaviour {
    /// Verify the credential and connect the member to the hub.
    Bridge(Arc<TestHub>),
    /// A strict Core circuit instead of a stream.
    Strict(Arc<TestHub>),
    /// Answer a strict offer with the signed best-effort profile.
    Downgrade,
    /// Send a malformed padding DATAGRAM on a stream circuit.
    InvalidPadding,
    /// Deliver a terminal record with a corrupted signature.
    CorruptClose(Arc<TestHub>),
    /// As `Bridge`, but read nothing from the joined member until notified.
    BridgeLater(Arc<TestHub>, Arc<Notify>),
    /// Refuse every credential with this code.
    Refuse(Close),
    /// Accept, and answer in place of the hub.
    PoseAsHub,
    /// Accept the stream and stay silent.
    Stall,
}

/// Keys and directory entry of one relay.
pub(crate) struct TestRelay {
    identity: Arc<KeyPair>,
    mldsa: Arc<KeyPair>,
    tls: CertificateDer<'static>,
    tls_key: PrivateKeyDer<'static>,
    directory: AuthenticatedGuardDirectoryRelayV2,
}

impl TestRelay {
    pub(crate) fn identity() -> Self {
        let identity = Arc::new(KeyPair::random_with_algorithm(Algorithm::Ed25519));
        let mldsa = Arc::new(KeyPair::random_with_algorithm(Algorithm::MlDsa));
        let certified =
            rcgen::generate_simple_self_signed(vec![TLS_NAME.to_owned()]).expect("certificate");
        let tls = certified.cert.der().clone();
        let raw = |key: &PublicKey| key.to_bytes().1.to_vec();
        let relay_id: RelayId = raw(identity.public_key()).try_into().expect("Ed25519 key");
        let certificate = RelayCertificateV2 {
            relay_id,
            identity_ed25519: relay_id,
            identity_mldsa65: raw(mldsa.public_key()),
            descriptor_commit: [0xAB; 32],
            roles: RelayRolesV2 {
                entry: true,
                middle: false,
                exit: true,
            },
            guard_weight: 1,
            bandwidth_bytes_per_sec: 1_000_000,
            reputation_weight: 1,
            endpoints: vec![RelayEndpointV2 {
                quic_multiaddr: "/dns/relay.test/udp/443/quic".to_owned(),
                tls_server_name: TLS_NAME.to_owned(),
                tls_spki_sha256: leaf_certificate_spki_sha256(&tls).expect("SPKI"),
                priority: 0,
                tags: vec!["kaigi".to_owned()],
            }],
            capability_flags: RelayCapabilityFlagsV1::new(
                CapabilityToggle::Enabled,
                CapabilityToggle::Enabled,
                CapabilityToggle::Disabled,
                CapabilityToggle::Enabled,
            ),
            handshake_suites: vec![
                HandshakeSuite::Nk3PqForwardSecure,
                HandshakeSuite::Nk2Hybrid,
            ],
            published_at: 1,
            valid_after: 1,
            valid_until: i64::MAX,
            directory_hash: [0x66; 32],
            issuer_fingerprint: [0x77; 32],
        };
        Self {
            identity,
            mldsa,
            tls,
            tls_key: PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into()),
            directory: AuthenticatedGuardDirectoryRelayV2 {
                snapshot_valid_until_unix: i64::MAX,
                relay: RelayCertificateBundleV2 {
                    certificate,
                    // The directory reader has checked these before this crate sees the entry.
                    signatures: RelayCertificateSignaturesV2 {
                        ed25519: [1; 64],
                        mldsa65: vec![1; 3_309],
                    },
                },
            },
        }
    }

    pub(crate) const fn relay_id(&self) -> &RelayId {
        &self.directory.relay.certificate.relay_id
    }

    pub(crate) fn directory(&self) -> AuthenticatedGuardDirectoryRelayV2 {
        self.directory.clone()
    }

    /// Listen on loopback and serve every circuit in the same way.
    pub(crate) fn serve(self, behaviour: Behaviour) -> RunningRelay {
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_no_client_auth()
        .with_single_cert(vec![self.tls.clone()], self.tls_key.clone_key())
        .expect("TLS identity");
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        let crypto = QuicServerConfig::try_from(tls).expect("QUIC TLS");
        let mut config = ServerConfig::with_crypto(Arc::new(crypto));
        let mut transport = TransportConfig::default();
        // As the real relay: the exit stream waits for the end of the handshake stream.
        transport
            .max_concurrent_bidi_streams(VarInt::from_u32(1))
            .stream_receive_window(VarInt::from_u32(256 * 1_024));
        if matches!(&behaviour, Behaviour::Strict(_)) {
            strict::configure(&mut transport);
        }
        config.transport_config(Arc::new(transport));
        let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().expect("address"))
            .expect("QUIC endpoint");
        let address = endpoint.local_addr().expect("address");
        let circuits = Arc::new(AtomicUsize::new(0));
        let relay = Arc::new(self);
        tokio::spawn({
            let (endpoint, circuits, relay) =
                (endpoint.clone(), Arc::clone(&circuits), Arc::clone(&relay));
            async move {
                while let Some(incoming) = endpoint.accept().await {
                    let (relay, behaviour) = (Arc::clone(&relay), behaviour.clone());
                    circuits.fetch_add(1, Ordering::Relaxed);
                    tokio::spawn(async move {
                        if let Ok(connection) = incoming.await {
                            // What this relay still holds goes with the connection, which is the
                            // worst case for a member that closes it.
                            let circuit = async {
                                let _ = relay.circuit(&connection, behaviour).await;
                                std::future::pending::<()>().await;
                            };
                            tokio::select! {
                                biased;
                                _ = connection.closed() => {}
                                () = circuit => {}
                            }
                        }
                    });
                }
            }
        });
        RunningRelay {
            relay,
            endpoint,
            address,
            circuits,
        }
    }

    /// The circuit handshake. Nothing means that the member did not earn or finish it.
    async fn handshake(
        &self,
        connection: &Connection,
        behaviour: &Behaviour,
    ) -> Option<SessionSecrets> {
        let (mut send, mut receive) = connection.accept_bi().await.ok()?;
        let ticket = read_frame(&mut receive).await?;
        let hello = read_frame(&mut receive).await?;
        let certificate = &self.directory.relay.certificate;
        puzzle::verify(
            &Ticket::parse(&ticket).ok()?,
            &ChallengeBinding::new(
                &certificate.descriptor_commit,
                &certificate.relay_id,
                &derive_admission_transcript(&hello),
            ),
            &puzzle_parameters(),
        )
        .ok()?;
        let signer = RelayAuthenticationSignerV1::try_new(
            Arc::clone(&self.identity),
            Arc::clone(&self.mldsa),
            iroha_crypto::sha256(self.directory.relay.try_to_cbor().expect("bundle")),
        )
        .expect("relay identity");
        let client = inspect_client_hello(&hello).ok()?;
        let capabilities = read_relay_capabilities(
            certificate.descriptor_commit,
            4,
            &certificate.handshake_suites,
        )
        .expect("capabilities");
        let capabilities = match behaviour {
            Behaviour::Strict(_) => {
                require_strict_constant_rate(&capabilities).expect("strict profile")
            }
            Behaviour::Downgrade => {
                let mut bytes =
                    require_strict_constant_rate(&capabilities).expect("strict profile");
                // TLV 0x0203, four bytes: version, mode, and little-endian cell size.
                let index = bytes
                    .windows(8)
                    .position(|tlv| tlv == [2, 3, 0, 4, 1, 1, 0, 4])
                    .unwrap();
                bytes[index + 5] = 0;
                bytes
            }
            _ => capabilities,
        };
        let parameters = RuntimeParams {
            descriptor_commit: &certificate.descriptor_commit,
            client_capabilities: client.client_capabilities(),
            relay_capabilities: &capabilities,
            tls_server_name: TLS_NAME,
            ..RuntimeParams::soranet_defaults()
        };
        let (answer, session) =
            process_client_hello(&hello, &parameters, &signer, &mut rand::rngs::SysRng).ok()?;
        let length = u16::try_from(answer.len()).expect("length").to_be_bytes();
        send.write_all(&length).await.ok()?;
        send.write_all(&answer).await.ok()?;
        send.finish().ok()?;
        receive.read_to_end(0).await.ok()?;
        Some(session)
    }

    async fn circuit(&self, connection: &Connection, behaviour: Behaviour) -> Option<()> {
        let strict = matches!(&behaviour, Behaviour::Strict(_));
        let session = self.handshake(connection, &behaviour).await?;
        let layer = RecordLayer::new(session.session_key, RecordEndpoint::Relay).ok()?;
        assert_eq!(strict, session.strict_constant_rate);
        let Exit {
            binding,
            mut reader,
            writer,
        } = if strict {
            let (io, _task) = strict::start(connection.clone(), &layer).ok()?;
            Exit::strict(session.transcript_hash, io)
        } else {
            let (send, receive) = connection.accept_bi().await.ok()?;
            let exit = Exit::stream(session.transcript_hash, &layer, send, receive).ok()?;
            assert_eq!(
                exit.binding.path,
                KaigiRoutePathV1::Stream(4),
                "the first exit stream"
            );
            exit
        };
        let mut member = MemberStream { writer };
        let mut route = [0; 34];
        reader.read_exact(&mut route).await.ok()?;
        assert_eq!(route[..2], [2, 0]);
        let mut records = Records::new(reader);
        let (Kind::Open, body) = records.next().await.ok()? else {
            panic!("a route starts with its credential");
        };
        let open = KaigiRouteOpenV1::decode_wire(&body).expect("open");
        assert_eq!(route[2..], open.grant.body.channel_id);
        let corrupt_close = matches!(&behaviour, Behaviour::CorruptClose(_));
        match behaviour {
            Behaviour::Bridge(hub) | Behaviour::Strict(hub) | Behaviour::CorruptClose(hub) => {
                self.bridge(&hub, &open, &binding, records, member, None, corrupt_close)
                    .await
            }
            Behaviour::BridgeLater(hub, resume) => {
                self.bridge(&hub, &open, &binding, records, member, Some(resume), false)
                    .await
            }
            Behaviour::Refuse(code) => member.close(code).await,
            Behaviour::PoseAsHub => {
                let accepted = open.ticket.body.session_id;
                member.record(Kind::Accepted, &accepted).await?;
                let hello = Frame::hello(&open.ticket, [7; 32], self.identity.private_key())
                    .and_then(|hello| hello.encode_wire())
                    .expect("hello");
                member.record(Kind::Frame, &hello).await?;
                records.next().await.ok().map(drop)
            }
            Behaviour::InvalidPadding => {
                connection.send_datagram(vec![0x5a; 1024].into()).ok()?;
                records.next().await.ok().map(drop)
            }
            Behaviour::Downgrade => panic!("a strict circuit opened an ordinary exit stream"),
            Behaviour::Stall => records.next().await.ok().map(drop),
        }
    }

    async fn bridge(
        &self,
        hub: &TestHub,
        open: &KaigiRouteOpenV1,
        binding: &KaigiCircuitBindingV1,
        mut records: Records,
        mut member: MemberStream,
        mut resume: Option<Arc<Notify>>,
        corrupt_close: bool,
    ) -> Option<()> {
        let verify = |open: &KaigiRouteOpenV1, renews: Option<&Digest32>| {
            let now_ms = *hub.time.borrow();
            open.verify(
                hub.identity.public_key(),
                self.relay_id(),
                binding,
                renews,
                now_ms,
            )
        };
        if verify(open, None).is_err() {
            return member.close(Close::Refused).await;
        }
        let relay = self.identity.private_key();
        let mut link: Link = hub.dial().await;
        link.request(&open.grant, &open.ticket, relay).await;
        let mut session_id = open.ticket.body.session_id;
        let mut frames = 0;
        loop {
            // The member's proof is its first frame. After it, a test can hold the member back.
            let held = frames > 0 && resume.is_some();
            let resumed = resume.clone();
            tokio::select! {
                () = async {
                    if let Some(resumed) = resumed {
                        resumed.notified().await;
                    }
                }, if held => {
                    resume = None;
                }
                record = records.next(), if !held => {
                    let Ok((kind, body)) = record else {
                        return None;
                    };
                    if kind == Kind::Open {
                        let open = KaigiRouteOpenV1::decode_wire(&body).expect("renewal");
                        if verify(&open, Some(&session_id)).is_err() {
                            return member.close(Close::Refused).await;
                        }
                        link.request(&open.grant, &open.ticket, relay).await;
                    } else {
                        frames += usize::from(kind == Kind::Frame);
                        link.send(kind, &body).await;
                    }
                }
                record = link.next() => match record {
                    Some((Kind::HubNonce, body)) => {
                        link.nonce = body.try_into().expect("nonce");
                    }
                    Some((Kind::Revocation, _)) => {}
                    Some((Kind::HubClose, mut body)) => {
                        if corrupt_close {
                            *body.last_mut()? ^= 1;
                        }
                        member.record(Kind::HubClose, &body).await?;
                        return member.writer.finish().await.ok();
                    }
                    Some((Kind::Close, body)) => {
                        return member.close(Close::from_u8(body[0]).expect("code")).await;
                    }
                    Some((kind, body)) => {
                        if kind == Kind::Accepted {
                            session_id = body.as_slice().try_into().expect("session");
                        }
                        member.record(kind, &body).await?;
                    }
                    None => return member.close(Close::Unavailable).await,
                }
            }
        }
    }
}

async fn read_frame(receive: &mut RecvStream) -> Option<Vec<u8>> {
    let mut length = [0; 2];
    receive.read_exact(&mut length).await.ok()?;
    let mut frame = vec![0; usize::from(u16::from_be_bytes(length))];
    receive.read_exact(&mut frame).await.ok()?;
    Some(frame)
}

struct MemberStream {
    writer: Writer,
}

impl MemberStream {
    async fn record(&mut self, kind: Kind, body: &[u8]) -> Option<()> {
        let header = kind.header(body.len()).expect("body length");
        self.writer
            .write_now(&[header.as_slice(), body].concat())
            .await
            .ok()
    }

    async fn close(&mut self, code: Close) -> Option<()> {
        self.record(Kind::Close, &[code as u8]).await?;
        self.writer.finish().await.ok()
    }
}

pub(crate) struct RunningRelay {
    pub(crate) relay: Arc<TestRelay>,
    pub(crate) address: SocketAddr,
    endpoint: Endpoint,
    circuits: Arc<AtomicUsize>,
}

impl RunningRelay {
    /// What a member's directory says about this relay, with its loopback address.
    pub(crate) fn target(&self) -> RelayTarget {
        self.target_from(&self.relay.directory())
    }

    /// Another directory entry for the same address.
    pub(crate) fn target_from(
        &self,
        directory: &AuthenticatedGuardDirectoryRelayV2,
    ) -> RelayTarget {
        RelayTarget::new(directory, RelayAdmission::Puzzle(puzzle_parameters()))
            .expect("Kaigi exit")
            .with_address(self.address)
    }

    /// QUIC connections that members started.
    pub(crate) fn circuits(&self) -> usize {
        self.circuits.load(Ordering::Relaxed)
    }

    /// Cut every circuit and stop listening.
    pub(crate) fn fail(&self) {
        self.endpoint.close(VarInt::from_u32(1), b"");
    }
}
