//! Two relays, one hub and the tap between them.
use futures::{SinkExt as _, StreamExt as _};
use iroha_crypto::{
    Algorithm, KeyPair, PrivateKey,
    soranet::{
        certificate::{
            CapabilityToggle, RelayCapabilityFlagsV1, RelayCertificateV2, RelayEndpointV2,
            RelayRolesV2, leaf_certificate_spki_sha256,
        },
        directory::{
            GUARD_DIRECTORY_VERSION_V2, GuardDirectoryIssuerV1, GuardDirectoryRelayEntryV2,
            GuardDirectorySnapshotV2, compute_issuer_fingerprint, compute_snapshot_digest,
        },
        handshake::HandshakeSuite,
        puzzle,
    },
};
use iroha_data_model::soranet::kaigi_route::{
    KaigiHubFrameV1 as Frame, KaigiHubOpenV1, KaigiRouteRecordKindV1 as Kind,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_kaigi_route::{
    client::{RelayAdmission, RelayTarget},
    hub::HubIdentity,
};
use norito::json;
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
};
use std::{
    fs,
    net::SocketAddr,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::TempDir;
use tokio::{
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_tungstenite::{accept_async, client_async, tungstenite::Message};

const RELAY_NAME: &str = "relay.test";
const PUZZLE_SKEW_SECS: u64 = 300;
const PUZZLE_TTL_SECS: u64 = 30;

pub(crate) fn now_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time after 1970");
    u64::try_from(now.as_millis()).expect("milliseconds")
}

/// One private directory with every file of the relays and the hub.
struct Files {
    root: TempDir,
}

impl Files {
    fn new() -> Self {
        let parent = fs::canonicalize(std::env::temp_dir()).expect("temporary directory");
        let mut builder = tempfile::Builder::new();
        builder.prefix("kaigi-end-to-end-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let root = builder.tempdir_in(parent).expect("private directory");
        Self { root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn json(&self, name: &str) -> String {
        json::to_json(self.path(name).to_str().expect("UTF-8 path")).expect("path")
    }

    fn write(&self, name: &str, contents: &[u8]) {
        PrivateDirectory::open(self.root.path())
            .and_then(|directory| directory.write_atomic(name, contents, PublishMode::Replace))
            .expect("write fixture");
    }
}

/// A self-signed certificate in both forms.
struct Certificate {
    der: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    pem: String,
    key_pem: String,
}

impl Certificate {
    fn new(name: &str) -> Self {
        let certified =
            rcgen::generate_simple_self_signed(vec![name.to_owned()]).expect("certificate");
        Self {
            der: certified.cert.der().clone(),
            key: PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into()),
            pem: certified.cert.pem(),
            key_pem: certified.signing_key.serialize_pem(),
        }
    }
}

fn raw_private(key: &PrivateKey) -> Vec<u8> {
    key.to_bytes().1
}

fn raw_public(key: &KeyPair) -> Vec<u8> {
    key.public_key().to_bytes().1.to_vec()
}

fn random(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm).expect("random key")
}

/// Certifies relays and publishes them in one directory snapshot.
struct Directory {
    ed25519: ed25519_dalek::SigningKey,
    mldsa: KeyPair,
    fingerprint: [u8; 32],
    now: i64,
}

impl Directory {
    fn new() -> Self {
        let seed = raw_private(random(Algorithm::Ed25519).private_key());
        let ed25519 = ed25519_dalek::SigningKey::from_bytes(
            seed.as_slice().try_into().expect("Ed25519 seed"),
        );
        let mldsa = random(Algorithm::MlDsa);
        let fingerprint =
            compute_issuer_fingerprint(&ed25519.verifying_key().to_bytes(), &raw_public(&mldsa))
                .expect("issuer fingerprint");
        Self {
            ed25519,
            mldsa,
            fingerprint,
            now: i64::try_from(now_ms() / 1_000).expect("time"),
        }
    }

    /// Write one relay's identity, certificates and hub anchor. Returns its identity and bundle.
    fn certify(&self, files: &Files, relay: usize) -> ([u8; 32], Vec<u8>) {
        let (identity, mldsa) = (random(Algorithm::Ed25519), random(Algorithm::MlDsa));
        let tls = Certificate::new(RELAY_NAME);
        let relay_id: [u8; 32] = raw_public(&identity).try_into().expect("Ed25519 key");
        let bundle = RelayCertificateV2 {
            relay_id,
            identity_ed25519: relay_id,
            identity_mldsa65: raw_public(&mldsa),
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
                tls_server_name: RELAY_NAME.to_owned(),
                tls_spki_sha256: leaf_certificate_spki_sha256(&tls.der).expect("SPKI"),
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
            published_at: self.now - 60,
            valid_after: self.now - 60,
            valid_until: self.now + 3_600,
            directory_hash: [0x44; 32],
            issuer_fingerprint: self.fingerprint,
        }
        .issue(&self.ed25519, &raw_private(self.mldsa.private_key()))
        .and_then(|bundle| bundle.try_to_cbor())
        .expect("relay certificate");
        let manifest = format!(
            r#"{{"version":1,"identity":{{"ed25519_private_key_hex":"{}","mldsa65_private_key_hex":"{}"}}}}"#,
            hex::encode(raw_private(identity.private_key())),
            hex::encode(raw_private(mldsa.private_key())),
        );
        files.write(&format!("relay-{relay}.manifest"), manifest.as_bytes());
        files.write(&format!("relay-{relay}.bundle"), &bundle);
        files.write(&format!("relay-{relay}.crt"), tls.pem.as_bytes());
        files.write(&format!("relay-{relay}.tls"), tls.key_pem.as_bytes());
        (relay_id, bundle)
    }

    fn snapshot(&self, bundles: &[Vec<u8>]) -> Vec<u8> {
        GuardDirectorySnapshotV2 {
            version: GUARD_DIRECTORY_VERSION_V2,
            directory_hash: [0x44; 32],
            published_at_unix: self.now - 60,
            valid_after_unix: self.now - 60,
            valid_until_unix: self.now + 3_600,
            issuers: vec![GuardDirectoryIssuerV1 {
                fingerprint: self.fingerprint,
                ed25519_public: self.ed25519.verifying_key().to_bytes(),
                mldsa65_public: raw_public(&self.mldsa),
            }],
            relays: bundles
                .iter()
                .map(|bundle| GuardDirectoryRelayEntryV2 {
                    certificate: bundle.clone(),
                })
                .collect(),
        }
        .to_bytes()
        .expect("directory snapshot")
    }

    fn relay_json(&self, files: &Files, relay: usize, hub: &HubIdentity, tap: &Tap) -> String {
        let digest = compute_snapshot_digest(&fs::read(files.path("directory")).expect("snapshot"));
        let path = |suffix: &str| files.json(&format!("relay-{relay}.{suffix}"));
        format!(
            r#"{{
                "mode": "Exit",
                "listen": "127.0.0.1:0",
                "tls": {{ "certificate_path": {crt}, "private_key_path": {tls} }},
                "pow": {{
                    "difficulty": 1,
                    "max_future_skew_secs": {PUZZLE_SKEW_SECS},
                    "min_ticket_ttl_secs": {PUZZLE_TTL_SECS},
                    "revocation_store_path": {admissions},
                    "puzzle": {{ "memory_kib": {memory}, "time_cost": 1, "lanes": 1 }}
                }},
                "congestion": {{ "max_circuits_per_client": 64, "handshake_cooldown_millis": 1 }},
                "compliance": {{ "enable": true, "log_path": {log}, "hash_salt_path": {salt} }},
                "handshake": {{
                    "descriptor_manifest_path": {manifest},
                    "certificate": {{
                        "bundle_path": {bundle},
                        "issuer_ed25519_hex": "{issuer_ed25519}",
                        "issuer_mldsa_hex": "{issuer_mldsa}"
                    }}
                }},
                "guard_directory": {{
                    "snapshot_path": {snapshot},
                    "expected_snapshot_digest_hex": "{digest}"
                }},
                "exit_routing": {{
                    "kaigi_stream": {{
                        "hubs": [{{
                            "public_key_hex": "{hub}",
                            "ws_url": "wss://{address}/",
                            "trust_anchor_path": {anchor}
                        }}],
                        "replay_store_path": {replays},
                        "revocation_store_path": {revocations}
                    }}
                }}
            }}"#,
            crt = path("crt"),
            tls = path("tls"),
            admissions = path("admissions"),
            memory = puzzle::MIN_MEMORY_KIB,
            log = path("compliance.log"),
            salt = files.json("salt"),
            manifest = path("manifest"),
            bundle = path("bundle"),
            issuer_ed25519 = hex::encode(self.ed25519.verifying_key().to_bytes()),
            issuer_mldsa = hex::encode(raw_public(&self.mldsa)),
            snapshot = files.json("directory"),
            digest = hex::encode(digest),
            hub = hex::encode(hub.public_key()),
            address = tap.address,
            anchor = files.json("hub.crt"),
            replays = path("replays"),
            revocations = path("revocations"),
        )
    }
}

/// A hub-confirmed seat paired with the opening ticket on that same connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinedRoute {
    pub(crate) label: u32,
    pub(crate) relay_id: [u8; 32],
    /// Zero-based index of the original `HubOpen` in `Fixture::messages`.
    pub(crate) opened_at: usize,
}

#[derive(Default)]
struct Capture {
    messages: Vec<Vec<u8>>,
    joins: Vec<JoinedRoute>,
}

impl Capture {
    fn uplink(&mut self, opening: &OnceLock<usize>, bytes: &[u8]) {
        // A renewal on the same socket is another HubOpen. Never move the first offset.
        if bytes.first() == Some(&(Kind::HubOpen as u8)) {
            let _ = opening.set(self.messages.len());
        }
        self.messages.push(bytes.to_vec());
    }

    fn downlink(&mut self, pending: &mut Option<&OnceLock<usize>>, bytes: &[u8]) {
        // Look only until Joined. The tap never needs to decode media or renewal traffic here.
        if let Some(&opened_at) = pending.and_then(OnceLock::get)
            && bytes.first() == Some(&(Kind::Frame as u8))
            && let Ok(Frame::Joined { label, .. }) = Frame::decode_wire(&bytes[1..])
        {
            *pending = None;
            if let Ok(open) = KaigiHubOpenV1::decode_wire(&self.messages[opened_at][1..])
                && open.ticket.body.renews.is_none()
            {
                self.joins.push(JoinedRoute {
                    label,
                    relay_id: open.ticket.body.relay_id,
                    opened_at,
                });
            }
        }
        self.messages.push(bytes.to_vec());
    }
}

/// Copies messages between relays and the hub, and keeps them.
struct Tap {
    address: SocketAddr,
    hub: Mutex<Option<SocketAddr>>,
    capture: Mutex<Capture>,
    server: TlsAcceptor,
    client: TlsConnector,
}

impl Tap {
    async fn start(certificate: &Certificate) -> (Arc<Self>, JoinHandle<()>) {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der.clone()], certificate.key.clone_key())
            .expect("tap certificate");
        let mut roots = RootCertStore::empty();
        roots.add(certificate.der.clone()).expect("root");
        let client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_root_certificates(roots)
            .with_no_client_auth();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("tap");
        let tap = Arc::new(Self {
            address: listener.local_addr().expect("address"),
            hub: Mutex::new(None),
            capture: Mutex::default(),
            server: TlsAcceptor::from(Arc::new(server)),
            client: TlsConnector::from(Arc::new(client)),
        });
        let task = tokio::spawn({
            let tap = Arc::clone(&tap);
            async move {
                let mut connections = JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let Ok((relay, _)) = accepted else { break };
                            let tap = Arc::clone(&tap);
                            connections.spawn(async move { tap.copy(relay).await });
                        }
                        _ = connections.join_next(), if !connections.is_empty() => {}
                    }
                }
            }
        });
        (tap, task)
    }

    /// Copy one connection until either end goes away. Nothing means that an end was not there.
    async fn copy(&self, relay: TcpStream) -> Option<()> {
        let address = (*self.hub.lock().expect("hub address"))?;
        let relay = accept_async(self.server.accept(relay).await.ok()?)
            .await
            .ok()?;
        let name = ServerName::from(address.ip());
        let hub = TcpStream::connect(address).await.ok()?;
        let hub = self.client.connect(name, hub).await.ok()?;
        let (hub, _) = client_async(format!("wss://{address}/"), hub).await.ok()?;
        let (mut to_relay, mut from_relay) = relay.split();
        let (mut to_hub, mut from_hub) = hub.split();
        let opening = OnceLock::new();
        let up = async {
            while let Some(Ok(message)) = from_relay.next().await {
                if let Message::Binary(bytes) = &message {
                    self.capture
                        .lock()
                        .expect("capture")
                        .uplink(&opening, bytes);
                }
                to_hub.send(message).await.ok()?;
            }
            to_hub.close().await.ok()
        };
        let down = async {
            let mut pending = Some(&opening);
            while let Some(Ok(message)) = from_hub.next().await {
                if let Message::Binary(bytes) = &message {
                    self.capture
                        .lock()
                        .expect("capture")
                        .downlink(&mut pending, bytes);
                }
                to_relay.send(message).await.ok()?;
            }
            to_relay.close().await.ok()
        };
        // A closing hub still delivers its last record, and a closing relay needs no answer.
        tokio::select! {
            _ = up => {}
            _ = down => {}
        }
        Some(())
    }
}

/// Shared route fixture. Service owners start either tasks or separate executables from these files.
pub(crate) struct Fixture {
    files: Files,
    snapshot: Vec<u8>,
    relay_ids: Vec<[u8; 32]>,
    tap: Arc<Tap>,
    listener: JoinHandle<()>,
    pub(crate) identity: HubIdentity,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Fixture {
    pub(crate) async fn prepare() -> Self {
        let files = Files::new();
        let certificate = Certificate::new("127.0.0.1");
        files.write("hub.crt", certificate.pem.as_bytes());
        files.write("hub.tls", certificate.key_pem.as_bytes());
        files.write(
            "salt",
            hex::encode(raw_public(&random(Algorithm::Ed25519))).as_bytes(),
        );
        let identity = HubIdentity::create(&files.path("hub.key")).expect("hub identity");
        let hub_json = format!(
            r#"{{
                "listen": "127.0.0.1:0",
                "tls_certificate_path": {},
                "tls_private_key_path": {},
                "identity_path": {},
                "state_dir": {}
            }}"#,
            files.json("hub.crt"),
            files.json("hub.tls"),
            files.json("hub.key"),
            files.json("hub-state"),
        );
        files.write("hub.json", hub_json.as_bytes());
        let (tap, listener) = Tap::start(&certificate).await;

        let directory = Directory::new();
        let (relay_ids, bundles): (Vec<_>, Vec<_>) =
            (0..2).map(|relay| directory.certify(&files, relay)).unzip();
        let snapshot = directory.snapshot(&bundles);
        files.write("directory", &snapshot);

        for relay in 0..2 {
            let json = directory.relay_json(&files, relay, &identity, &tap);
            files.write(&format!("relay-{relay}.json"), json.as_bytes());
        }
        Self {
            files,
            snapshot,
            relay_ids,
            tap,
            listener,
            identity,
        }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.files.path(name)
    }

    pub(crate) fn direct_to(&self, address: Option<SocketAddr>) {
        *self.tap.hub.lock().expect("hub address") = address;
    }

    /// What a member learns about a relay from the authenticated directory.
    pub(crate) fn target(&self, relay: usize, address: SocketAddr) -> RelayTarget {
        let entry = GuardDirectorySnapshotV2::authenticate_relay_bytes_at(
            &self.snapshot,
            compute_snapshot_digest(&self.snapshot),
            self.relay_ids[relay],
            i64::try_from(now_ms() / 1_000).expect("time"),
        )
        .expect("directory entry");
        let parameters = puzzle::Parameters::try_new(
            NonZeroU32::new(puzzle::MIN_MEMORY_KIB).expect("memory"),
            NonZeroU32::MIN,
            NonZeroU32::MIN,
            1,
            Duration::from_secs(PUZZLE_SKEW_SECS),
            Duration::from_secs(PUZZLE_TTL_SECS),
        )
        .expect("puzzle");
        RelayTarget::new(&entry, RelayAdmission::Puzzle(parameters))
            .expect("Kaigi exit")
            .with_address(address)
    }

    /// Every message that a relay and the hub exchanged.
    pub(crate) fn messages(&self) -> Vec<Vec<u8>> {
        self.tap.capture.lock().expect("capture").messages.clone()
    }

    /// The next message offset, without copying any captured payloads.
    pub(crate) fn message_count(&self) -> usize {
        self.tap.capture.lock().expect("capture").messages.len()
    }

    /// Successful joins in the order the hub sent them through the tap.
    pub(crate) fn joins(&self) -> Vec<JoinedRoute> {
        self.tap.capture.lock().expect("capture").joins.clone()
    }

    /// Complete inner frames in both directions, preserving the class and session label.
    pub(crate) fn frames(&self) -> Vec<Frame> {
        self.messages()
            .iter()
            .filter_map(|message| message.split_first())
            .filter(|(kind, _)| **kind == Kind::Frame as u8)
            .map(|(_, body)| Frame::decode_wire(body).expect("hub frame"))
            .collect()
    }

    /// Every file that the relays and the hub wrote or read, by name.
    pub(crate) fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn collect(directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in fs::read_dir(directory).expect("directory") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    collect(&path, files);
                } else {
                    let contents = fs::read(&path).expect("file");
                    files.push((path, contents));
                }
            }
        }
        let mut files = Vec::new();
        collect(self.files.root.path(), &mut files);
        files
    }
}

#[tokio::test]
async fn joins_pair_only_with_initial_opens_on_the_same_socket() {
    use iroha_data_model::soranet::kaigi_route::{
        KaigiRouteTicketBodyV1, KaigiRouteTicketV1, route_public_key,
    };
    use iroha_kaigi_route::hub::GrantTerms;

    let fixture = Fixture::prepare().await;
    let issuer = random(Algorithm::Ed25519);
    let public = |key: &KeyPair| route_public_key(key.private_key()).expect("public key");
    let grant = fixture
        .identity
        .grant(
            &public(&issuer),
            GrantTerms {
                max_sessions: 3,
                max_session_bytes: 1 << 20,
                lifetime: Duration::from_secs(60),
            },
            1,
        )
        .expect("grant");
    let open = |relay: &KeyPair, id: u8, renews| {
        let relay_id = public(relay);
        let body = KaigiRouteTicketBodyV1 {
            channel_id: grant.body.channel_id,
            relay_id,
            route_id: grant.route_id(&relay_id).expect("route"),
            session_id: [id; 32],
            renews,
            holder_public_key: public(&random(Algorithm::Ed25519)),
            generation: 1,
            may_broadcast: true,
            max_bytes: grant.body.max_session_bytes,
            valid_after_ms: 1,
            open_before_ms: 1000,
            expires_at_ms: 60_000,
        };
        let ticket = KaigiRouteTicketV1::sign(body, &grant, issuer.private_key()).expect("ticket");
        let request = KaigiHubOpenV1::sign(grant.clone(), ticket, &[id; 32], relay.private_key())
            .expect("opening");
        let mut message = vec![Kind::HubOpen as u8];
        message.extend(request.encode_wire().expect("open bytes"));
        message
    };
    let joined = |label| {
        let mut message = vec![Kind::Frame as u8];
        message.extend(
            Frame::Joined {
                label,
                peers: vec![],
            }
            .encode_wire()
            .expect("join bytes"),
        );
        message
    };
    let first = random(Algorithm::Ed25519);
    let second = random(Algorithm::Ed25519);
    let a = OnceLock::new();
    let b = OnceLock::new();
    let mut a_pending = Some(&a);
    let mut b_pending = Some(&b);
    let capture = &fixture.tap.capture;
    capture
        .lock()
        .expect("capture")
        .uplink(&a, &open(&first, 1, None));
    let cutoff = fixture.message_count();
    {
        let mut trace = capture.lock().expect("capture");
        trace.uplink(&b, &open(&second, 2, None));
        // A third connection opens but never joins. The other two finish out of order.
        trace.uplink(&OnceLock::new(), &open(&first, 3, None));
        trace.downlink(&mut b_pending, &joined(21));
        let renewal = open(&second, 4, Some([2; 32]));
        trace.uplink(&b, &renewal);
        trace.downlink(&mut a_pending, &joined(22));
        // Neither a second Joined nor a renewal passed off as an opening supplies evidence.
        trace.downlink(&mut b_pending, &joined(23));
        let invalid = OnceLock::new();
        trace.uplink(&invalid, &renewal);
        trace.downlink(&mut Some(&invalid), &joined(24));
    }
    assert_eq!(cutoff, 1);
    assert_eq!(
        fixture.joins(),
        [
            JoinedRoute {
                label: 21,
                relay_id: public(&second),
                opened_at: cutoff
            },
            JoinedRoute {
                label: 22,
                relay_id: public(&first),
                opened_at: 0
            },
        ]
    );
    assert_eq!(fixture.message_count(), 9);
    assert_eq!(fixture.messages().len(), 9);
    assert_eq!(fixture.frames().len(), 4);
}
