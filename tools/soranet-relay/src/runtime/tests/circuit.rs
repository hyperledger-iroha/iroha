//! A certified relay and the members that dial it, for tests over real QUIC circuits.
//!
//! [`Identity`] writes the files of a complete production configuration: TLS key, relay
//! certificate and authenticated guard directory. The relay runs the shipping constructor and
//! accept loop on 127.0.0.1. A [`Member`] solves the admission puzzle and completes the circuit
//! handshake, as a client does.
use crate::{
    config::RelayConfig,
    error::RelayError,
    exit::RouteOpenFrame,
    metrics::Metrics,
    runtime::{
        RecordReader, RecordWriter, RelayRuntime, loopback::LoopbackRelay, record_stream_context,
        tests::COMPLIANCE_KEY,
    },
};
use ed25519_dalek::SigningKey;
use iroha_crypto::{
    Algorithm, PublicKey,
    soranet::{
        certificate::{
            RelayCapabilityFlagsV1, RelayCertificateV2, RelayEndpointV2, RelayRolesV2,
            leaf_certificate_spki_sha256,
        },
        directory::{
            GUARD_DIRECTORY_VERSION_V2, GuardDirectoryIssuerV1, GuardDirectoryRelayEntryV2,
            GuardDirectorySnapshotV2, compute_issuer_fingerprint, compute_snapshot_digest,
        },
        handshake::{
            DEFAULT_CLIENT_CAPABILITIES, HandshakeSuite, HarnessError, MAX_HANDSHAKE_FRAME_LEN,
            RelayAuthenticationVerifierV1, RuntimeParams, SORANET_QUIC_ALPN, build_client_hello,
            client_handle_relay_hello, read_relay_capabilities, update_suite_list,
        },
        pow::derive_admission_transcript,
        puzzle::{ChallengeBinding, Parameters, mint_ticket},
        record::{RecordEndpoint, RecordLayer},
    },
};
use quinn::{
    AsyncUdpSocket, Connection, ConnectionError, Endpoint, ReadError, ReadToEndError, RecvStream,
    SendStream, StreamId, TransportConfig, WriteError,
};
use rustls::pki_types::CertificateDer;
use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const RELAY_KEY: [u8; 32] = [3; 32];
/// TLS name of every relay that [`Identity`] certifies.
pub(in crate::runtime) const RELAY_NAME: &str = "relay.test";
/// Descriptor commitment of every relay that [`Identity`] certifies.
pub(in crate::runtime) const DESCRIPTOR: [u8; 32] = [0xAB; 32];
const DIRECTORY_HASH: [u8; 32] = [0x66; 32];
const EXIT_ROLE: u8 = 4;
const SUITES: [HandshakeSuite; 2] = [
    HandshakeSuite::Nk3PqForwardSecure,
    HandshakeSuite::Nk2Hybrid,
];
const PUZZLE_DIFFICULTY: u8 = 1;
const PUZZLE_MAX_SKEW: Duration = Duration::from_secs(300);
const PUZZLE_MIN_TTL: Duration = Duration::from_secs(30);
const PUZZLE_TTL: Duration = Duration::from_secs(120);

/// Ed25519 identity of every relay that [`Identity`] certifies.
pub(in crate::runtime) fn relay_id() -> [u8; 32] {
    SigningKey::from_bytes(&RELAY_KEY)
        .verifying_key()
        .to_bytes()
}

fn write_private(path: &Path, bytes: &[u8]) {
    #[cfg(windows)]
    drop(iroha_fs::RetainedFile::create_new_private(path).expect("create private file"));
    std::fs::write(path, bytes).expect("write private file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("protect private file");
    }
}

/// Cost of one admission puzzle attempt.
///
/// At the lowest difficulty half of all solutions pass by chance, so a member that solves a
/// puzzle of another cost than the relay's is not always refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) struct Puzzle {
    pub(in crate::runtime) memory_kib: NonZeroU32,
    pub(in crate::runtime) time_cost: NonZeroU32,
}

/// The files of one certified exit relay, and what members know about it.
pub(in crate::runtime) struct Identity {
    tls_certificate: CertificateDer<'static>,
    verifier: RelayAuthenticationVerifierV1,
    config: PathBuf,
}
impl Identity {
    /// Certify a relay for the next day and write its files into `directory`, which must be
    /// owner-private.
    ///
    /// The compliance log is `compliance.jsonl` in the same directory. Members must solve a
    /// `puzzle` of this cost and the lowest difficulty.
    pub(in crate::runtime) fn create(
        directory: &Path,
        capabilities: RelayCapabilityFlagsV1,
        puzzle: Puzzle,
    ) -> Self {
        let path = |name: &str| {
            let path = directory.join(name);
            path.to_str().expect("UTF-8 test path").to_owned()
        };
        let file = |name: &str, bytes: &[u8]| {
            write_private(&directory.join(name), bytes);
            path(name)
        };
        let tls = rcgen::generate_simple_self_signed(vec![RELAY_NAME.to_owned()])
            .expect("relay TLS certificate");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("current time")
            .as_secs();
        let now = i64::try_from(now).expect("current time");
        let (valid_after, valid_until) = (now - 3_600, now + 86_400);
        let mldsa = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65).expect("relay ML-DSA key");
        let issuer = SigningKey::from_bytes(&[0x99; 32]);
        let issuer_mldsa =
            generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65).expect("issuer ML-DSA key");
        let issuer_public = issuer.verifying_key().to_bytes();
        let issuer_fingerprint =
            compute_issuer_fingerprint(&issuer_public, issuer_mldsa.public_key())
                .expect("issuer fingerprint");
        let bundle = RelayCertificateV2 {
            relay_id: relay_id(),
            identity_ed25519: relay_id(),
            identity_mldsa65: mldsa.public_key().to_vec(),
            descriptor_commit: DESCRIPTOR,
            roles: RelayRolesV2 {
                entry: false,
                middle: false,
                exit: true,
            },
            guard_weight: 1,
            bandwidth_bytes_per_sec: 1_000_000,
            reputation_weight: 1,
            endpoints: vec![RelayEndpointV2 {
                quic_multiaddr: format!("/dns/{RELAY_NAME}/udp/443/quic"),
                tls_server_name: RELAY_NAME.to_owned(),
                tls_spki_sha256: leaf_certificate_spki_sha256(tls.cert.der()).expect("leaf key"),
                priority: 0,
                tags: vec!["test".to_owned()],
            }],
            capability_flags: capabilities,
            handshake_suites: SUITES.to_vec(),
            published_at: valid_after,
            valid_after,
            valid_until,
            directory_hash: DIRECTORY_HASH,
            issuer_fingerprint,
        }
        .issue(&issuer, issuer_mldsa.secret_key())
        .expect("relay certificate")
        .try_to_cbor()
        .expect("encode relay certificate");
        let snapshot = GuardDirectorySnapshotV2 {
            version: GUARD_DIRECTORY_VERSION_V2,
            directory_hash: DIRECTORY_HASH,
            published_at_unix: valid_after,
            valid_after_unix: valid_after,
            valid_until_unix: valid_until,
            issuers: vec![GuardDirectoryIssuerV1 {
                fingerprint: issuer_fingerprint,
                ed25519_public: issuer_public,
                mldsa65_public: issuer_mldsa.public_key().to_vec(),
            }],
            relays: vec![GuardDirectoryRelayEntryV2 {
                certificate: bundle.clone(),
            }],
        }
        .to_bytes()
        .expect("encode guard directory");
        let manifest = norito::json!({
            "version": 1,
            "identity": {
                "ed25519_private_key_hex": (hex::encode(RELAY_KEY)),
                "mldsa65_private_key_hex": (hex::encode(mldsa.secret_key())),
            },
        });
        let manifest = norito::json::to_json(&manifest).expect("relay manifest");
        let config = norito::json!({
            "mode": "Exit",
            "listen": "127.0.0.1:0",
            "tls": {
                "certificate_path": (file("relay.pem", tls.cert.pem().as_bytes())),
                "private_key_path": (file("relay.key", tls.signing_key.serialize_pem().as_bytes())),
            },
            "handshake": {
                "descriptor_manifest_path": (file("manifest.json", manifest.as_bytes())),
                "certificate": {
                    "bundle_path": (file("relay.cbor", &bundle)),
                    "issuer_ed25519_hex": (hex::encode(issuer_public)),
                    "issuer_mldsa_hex": (hex::encode(issuer_mldsa.public_key())),
                },
            },
            "guard_directory": {
                "snapshot_path": (file("directory.norito", &snapshot)),
                "expected_snapshot_digest_hex": (hex::encode(compute_snapshot_digest(&snapshot))),
            },
            "pow": {
                "difficulty": PUZZLE_DIFFICULTY,
                "max_future_skew_secs": (PUZZLE_MAX_SKEW.as_secs()),
                "min_ticket_ttl_secs": (PUZZLE_MIN_TTL.as_secs()),
                "revocation_store_path": (path("tickets.norito")),
                "puzzle": {
                    "memory_kib": (puzzle.memory_kib.get()),
                    "time_cost": (puzzle.time_cost.get()),
                    "lanes": 1,
                },
                "quotas": { "per_remote_burst": 10_000 },
            },
            "congestion": { "max_circuits_per_client": 64, "handshake_cooldown_millis": 1 },
            "compliance": {
                "enable": true,
                "log_path": (path("compliance.jsonl")),
                "hash_salt_path": (file("compliance.key", hex::encode(COMPLIANCE_KEY).as_bytes())),
            },
        });
        let config = norito::json::to_json(&config).expect("relay configuration");
        let named = |algorithm, bytes: &[u8]| {
            PublicKey::from_bytes(algorithm, bytes).expect("relay identity")
        };
        Self {
            tls_certificate: tls.cert.der().clone(),
            verifier: RelayAuthenticationVerifierV1::try_new(
                named(Algorithm::Ed25519, &relay_id()),
                named(Algorithm::MlDsa, mldsa.public_key()),
                iroha_crypto::sha256(&bundle),
            )
            .expect("relay verifier"),
            config: PathBuf::from(file("relay.json", config.as_bytes())),
        }
    }

    /// Start the relay on a free port of 127.0.0.1. `edit` changes its configuration first.
    ///
    /// The relay starts again from the same files once the previous one has stopped.
    pub(in crate::runtime) fn serve(
        &self,
        edit: impl FnOnce(&mut RelayConfig),
    ) -> Result<(LoopbackRelay, Arc<Metrics>), RelayError> {
        self.serve_through(edit, |socket| socket)
    }

    /// Start the relay like [`Self::serve`], with `wrap` around its UDP socket.
    pub(in crate::runtime) fn serve_through(
        &self,
        edit: impl FnOnce(&mut RelayConfig),
        wrap: impl FnOnce(Arc<dyn AsyncUdpSocket>) -> Arc<dyn AsyncUdpSocket>,
    ) -> Result<(LoopbackRelay, Arc<Metrics>), RelayError> {
        let mut config = RelayConfig::load(&self.config)?;
        edit(&mut config);
        let runtime = RelayRuntime::new(config)?;
        let metrics = Arc::clone(&runtime.metrics);
        Ok((runtime.serve_loopback_through(wrap)?, metrics))
    }

    /// QUIC settings of a client that trusts this relay's TLS key alone.
    pub(in crate::runtime) fn client_config(
        &self,
        transport: TransportConfig,
    ) -> quinn::ClientConfig {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(self.tls_certificate.clone())
            .expect("trust the relay's key");
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).expect("QUIC TLS");
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config.transport_config(Arc::new(transport));
        config
    }
}

/// Capabilities that a member offers, and those that it expects of the relay.
struct Capabilities {
    client: Vec<u8>,
    relay: Vec<u8>,
}
impl Capabilities {
    fn of_member() -> Self {
        Self {
            client: update_suite_list(&DEFAULT_CLIENT_CAPABILITIES, &SUITES, true)
                .expect("client suites"),
            relay: read_relay_capabilities(DESCRIPTOR, EXIT_ROLE, &SUITES)
                .expect("relay capabilities"),
        }
    }

    fn parameters(&self) -> RuntimeParams<'_> {
        RuntimeParams {
            descriptor_commit: &DESCRIPTOR,
            client_capabilities: &self.client,
            relay_capabilities: &self.relay,
            tls_server_name: RELAY_NAME,
            ..RuntimeParams::soranet_defaults()
        }
    }
}

/// A fresh hello that the relay accepts, for a client that goes no further.
pub(in crate::runtime) fn client_hello() -> Vec<u8> {
    let member = Capabilities::of_member();
    let (hello, _state) =
        build_client_hello(&member.parameters(), &mut rand::rngs::SysRng).expect("a client hello");
    hello
}

/// The puzzle that a relay of this cost sets.
pub(in crate::runtime) fn puzzle_parameters(puzzle: Puzzle) -> Parameters {
    Parameters::try_new(
        puzzle.memory_kib,
        puzzle.time_cost,
        NonZeroU32::MIN,
        PUZZLE_DIFFICULTY,
        PUZZLE_MAX_SKEW,
        PUZZLE_MIN_TTL,
    )
    .expect("puzzle parameters")
}

/// Why a member has no circuit.
#[derive(Debug, thiserror::Error)]
pub(in crate::runtime) enum DialError {
    #[error("the system refused a member socket: {0}")]
    Socket(#[from] io::Error),
    /// The connection ended. A relay that refuses the member leaves its close code here,
    /// whichever step of the handshake noticed it.
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    /// The relay stopped reading the handshake.
    #[error(transparent)]
    Write(WriteError),
    /// The relay reset its answer, or sent too much.
    #[error(transparent)]
    Read(ReadToEndError),
    #[error("the relay's answer is not one handshake frame")]
    Frame,
    #[error(transparent)]
    Handshake(#[from] HarnessError),
}
impl From<WriteError> for DialError {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::ConnectionLost(error) => Self::Connection(error),
            error => Self::Write(error),
        }
    }
}
impl From<ReadToEndError> for DialError {
    fn from(error: ReadToEndError) -> Self {
        match error {
            ReadToEndError::Read(ReadError::ConnectionLost(error)) => Self::Connection(error),
            error => Self::Read(error),
        }
    }
}

/// One circuit of a member.
pub(in crate::runtime) struct Member {
    _endpoint: Endpoint,
    pub(in crate::runtime) connection: Connection,
    records: RecordLayer,
    pub(in crate::runtime) transcript_hash: [u8; 32],
}
/// One stream of a circuit. The record layer protects both directions.
pub(in crate::runtime) struct MemberStream {
    pub(in crate::runtime) id: StreamId,
    pub(in crate::runtime) send: RecordWriter<SendStream>,
    pub(in crate::runtime) receive: RecordReader<RecvStream>,
}
impl Member {
    /// Solve the relay's puzzle, dial it and complete the circuit handshake.
    ///
    /// The member has a socket of its own. The caller bounds the whole attempt in time.
    ///
    /// # Errors
    /// Reports a relay that refuses the member. An invalid `transport` is a mistake in the test
    /// and panics.
    pub(in crate::runtime) async fn connect(
        identity: &Identity,
        address: SocketAddr,
        puzzle: Puzzle,
        transport: TransportConfig,
    ) -> Result<Self, DialError> {
        let endpoint = Endpoint::client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        Self::connect_from(endpoint, identity, address, puzzle, transport).await
    }

    /// Do the same from `endpoint`, which other members may share.
    ///
    /// # Errors
    /// As [`Self::connect`].
    pub(in crate::runtime) async fn connect_from(
        endpoint: Endpoint,
        identity: &Identity,
        address: SocketAddr,
        puzzle: Puzzle,
        transport: TransportConfig,
    ) -> Result<Self, DialError> {
        let member = Capabilities::of_member();
        let parameters = member.parameters();
        let (hello, state) = build_client_hello(&parameters, &mut rand::rngs::SysRng)?;
        let admission = solve(puzzle, derive_admission_transcript(&hello)).await;

        let connection = endpoint
            .connect_with(identity.client_config(transport), address, RELAY_NAME)
            .expect("valid QUIC client")
            .await?;
        let (mut send, mut receive) = connection.open_bi().await?;
        for frame in [&admission, &hello] {
            let length = u16::try_from(frame.len()).expect("handshake frame length");
            send.write_all(&length.to_be_bytes()).await?;
            send.write_all(frame).await?;
        }
        // It fails only on a lost connection, which the answer reports.
        let _ = send.finish();
        let answer = receive.read_to_end(2 + MAX_HANDSHAKE_FRAME_LEN).await?;
        let answer = match answer.split_first_chunk() {
            Some((length, frame)) if usize::from(u16::from_be_bytes(*length)) == frame.len() => {
                frame
            }
            _ => return Err(DialError::Frame),
        };
        let session = client_handle_relay_hello(state, answer, &identity.verifier, &parameters)?;
        Ok(Self {
            _endpoint: endpoint,
            connection,
            records: RecordLayer::new(session.session_key, RecordEndpoint::Client)
                .expect("record layer"),
            transcript_hash: session.transcript_hash,
        })
    }

    /// Open the next stream of the circuit.
    ///
    /// # Errors
    /// Reports a circuit that has ended.
    pub(in crate::runtime) async fn open(&self) -> Result<MemberStream, ConnectionError> {
        let (send, receive) = self.connection.open_bi().await?;
        let id = send.id();
        let protection = self
            .records
            .stream(record_stream_context(id))
            .expect("stream keys");
        Ok(MemberStream {
            id,
            send: RecordWriter::new(send, protection.sealer),
            receive: RecordReader::new(receive, protection.opener),
        })
    }
}
/// Mint the admission ticket for one client hello.
async fn solve(puzzle: Puzzle, transcript: [u8; 32]) -> Vec<u8> {
    let parameters = puzzle_parameters(puzzle);
    // The search must not hold up the other members of the same executor.
    tokio::task::spawn_blocking(move || {
        mint_ticket(
            &parameters,
            &ChallengeBinding::new(&DESCRIPTOR, &relay_id(), &transcript),
            PUZZLE_TTL,
            &mut rand::rngs::SysRng,
        )
        .expect("solve the relay's puzzle")
        .to_vec()
    })
    .await
    .expect("puzzle task")
}

#[test]
fn every_client_hello_is_fresh() {
    assert_ne!(client_hello(), client_hello());
}

#[tokio::test]
async fn a_refused_member_gets_the_close_of_the_relay() {
    use iroha_crypto::soranet::certificate::CapabilityToggle::Disabled;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let directory = super::secure_test_tempdir();
    let puzzle = Puzzle {
        memory_kib: NonZeroU32::new(4 * 1_024).expect("nonzero"),
        time_cost: NonZeroU32::MIN,
    };
    let capabilities = RelayCapabilityFlagsV1::new(Disabled, Disabled, Disabled, Disabled);
    let identity = Identity::create(directory.path(), capabilities, puzzle);
    let (relay, _metrics) = identity
        .serve(|config| {
            let limits = config.congestion.as_mut().expect("congestion limits");
            limits.max_circuits_per_client = 1;
        })
        .expect("relay");
    let connect = || {
        let member = Member::connect(
            &identity,
            relay.address(),
            puzzle,
            TransportConfig::default(),
        );
        tokio::time::timeout(Duration::from_secs(120), member)
    };
    let idle = relay.alive_tasks();
    let member = connect().await.expect("an answer").expect("a circuit");
    assert!(
        relay.alive_tasks() > idle,
        "tasks of the relay serve the circuit"
    );
    // The reset of a stream without a route shows that the circuit has its place, and that the
    // handshake no longer counts as pending.
    let mut stream = member.open().await.expect("a stream");
    let route = [0; RouteOpenFrame::length()];
    stream.send.write_all(&route).await.expect("write");
    stream.send.flush().await.expect("flush");
    let answer = tokio::time::timeout(Duration::from_secs(120), stream.receive.read_u8());
    answer
        .await
        .expect("an answer")
        .expect_err("no such route exists");
    match connect().await.expect("an answer").map(|_| ()) {
        Err(DialError::Connection(ConnectionError::ApplicationClosed(close))) => {
            assert_eq!(&close.reason[..], b"capacity exceeded");
        }
        other => panic!("the relay did not refuse: {other:?}"),
    }
    member.open().await.expect("the first circuit is alive");
}
