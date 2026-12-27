//! A certified exit relay and its VPN backend on this host, and the path that leads to them.
use std::{
    fs,
    future::{Future, pending},
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::fs::{PermissionsExt as _, chown},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ed25519_dalek::SigningKey;
use iroha_crypto::{
    Algorithm, KeyPair,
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
    },
};
use iroha_data_model::soranet::{
    vpn::{
        VPN_DEFAULT_TUNNEL_MTU_BYTES, VpnExitClassV1, VpnHelperTicketV1, VpnSessionReceiptV1,
        VpnTariffV1, derive_vpn_session_address_plan_v1,
    },
    vpn_packet::VpnClientAddressesV1,
};
use iroha_primitives::numeric::{Numeric, Quantity};
use norito::json;
use sora_vpn_backend::{
    admission::BootstrapAuthenticator,
    error::BackendError,
    session::{SessionRuntimeConfig, SessionServer, TunnelHost},
};
use sora_vpn_helper::{
    payment::{CreditCaps, Payer},
    quic::{QuicConnector, RelayPins},
    session::Session,
    tunnel::CircuitError,
};
use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os};
use soranet_relay::{
    config::{RelayConfig, VpnConfig},
    runtime::{RelayRuntime, loopback::LoopbackRelay},
    vpn_settlement::{
        VPN_SETTLEMENT_ARTIFACT_PREFIX_V1, VPN_SETTLEMENT_ARTIFACT_SUFFIX_V1,
        VpnSettlementArtifact, read_settlement_instruction,
    },
};
use tokio::{
    net::{UdpSocket, UnixListener, UnixStream},
    sync::{Mutex, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

/// Limit for a step that other processes on the machine may delay.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);
/// Lifetime of a ticket whose expiry no test waits for.
pub(crate) const LONG: Duration = Duration::from_secs(600);
/// Largest packet of the tunnel.
pub(crate) const MTU: u16 = VPN_DEFAULT_TUNNEL_MTU_BYTES;

const RELAY_NAME: &str = "relay.test";
const RELAY_ENDPOINT: &str = "/dns/relay.test/udp/443/quic";
const RELAY_KEY: [u8; 32] = [3; 32];
const DESCRIPTOR: [u8; 32] = [0xAB; 32];
const DIRECTORY_HASH: [u8; 32] = [0x66; 32];
const TICKET_ISSUER_SEED: [u8; 32] = [0x70; 32];
const METERING_SEED: [u8; 32] = [0x66; 32];
const BACKEND_SECRET: [u8; 32] = [0x42; 32];

type Clock = fn() -> u64;
pub(crate) type TestConnector = QuicConnector<Clock>;
pub(crate) type TestSession = Session<TestConnector, Clock>;

pub(crate) fn now_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time after 1970");
    u64::try_from(now.as_millis()).expect("milliseconds")
}

/// Wait for something that must happen soon.
pub(crate) async fn soon<T>(what: &str, event: impl Future<Output = T>) -> T {
    timeout(PATIENCE, event)
        .await
        .unwrap_or_else(|_| panic!("{what} takes too long"))
}

/// The end of a tunnel interface that a test uses in place of the operating system.
pub(crate) struct Host {
    to_tunnel: mpsc::UnboundedSender<Vec<u8>>,
    from_tunnel: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Host {
    pub(crate) fn send(&self, packet: Vec<u8>) {
        self.to_tunnel.send(packet).expect("tunnel interface");
    }

    pub(crate) async fn receive(&mut self) -> Vec<u8> {
        soon("a packet from the tunnel", self.from_tunnel.recv())
            .await
            .expect("tunnel interface")
    }

    pub(crate) fn assert_silent(&mut self) {
        assert!(
            self.from_tunnel.try_recv().is_err(),
            "nobody sent this packet"
        );
    }
}

/// The end of a tunnel interface that the helper or the backend holds.
#[derive(Clone)]
pub(crate) struct Tun {
    from_host: Arc<Mutex<mpsc::UnboundedReceiver<Vec<u8>>>>,
    to_host: mpsc::UnboundedSender<Vec<u8>>,
}

pub(crate) fn tun() -> (Tun, Host) {
    let (to_tunnel, from_host) = mpsc::unbounded_channel();
    let (to_host, from_tunnel) = mpsc::unbounded_channel();
    let device = Tun {
        from_host: Arc::new(Mutex::new(from_host)),
        to_host,
    };
    (
        device,
        Host {
            to_tunnel,
            from_tunnel,
        },
    )
}

impl Tun {
    async fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(packet) = self.from_host.lock().await.recv().await else {
            return pending().await;
        };
        buffer[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }

    fn write(&self, packet: &[u8]) -> io::Result<usize> {
        self.to_host
            .send(packet.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(packet.len())
    }
}

impl sora_vpn_helper::tunnel::PacketDevice for Tun {
    async fn recv(&self, packet: &mut [u8]) -> io::Result<usize> {
        self.read(packet).await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        self.write(packet)
    }
}

impl sora_vpn_backend::tun::PacketDevice for Tun {
    async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.read(buffer).await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        self.write(packet)
    }
}

/// Interfaces of the exit host.
#[derive(Debug, Default)]
pub(crate) struct Interfaces {
    /// How many the backend has created.
    pub(crate) created: usize,
    current: Option<String>,
}

/// Creates the interfaces of the backend without the kernel and without host commands.
struct ExitHost {
    device: Tun,
    interfaces: watch::Sender<Interfaces>,
}

impl TunnelHost for ExitHost {
    type Device = Tun;
    type Attachment = ();

    fn attach(
        &self,
        session: &SessionRuntimeConfig,
        _may_continue: &dyn Fn() -> bool,
    ) -> Result<(Tun, ()), BackendError> {
        assert_eq!(session.mtu, MTU);
        // The kernel refuses a second interface of the same name in the same way.
        let created = self.interfaces.send_if_modified(|interfaces| {
            let free = interfaces.current.is_none();
            if free {
                interfaces.current = Some(session.interface_name.clone());
                interfaces.created += 1;
            }
            free
        });
        if created {
            Ok((self.device.clone(), ()))
        } else {
            Err(BackendError::State("the interface exists".to_owned()))
        }
    }

    fn detach(&self, _device: Tun, (): ()) -> Result<(), BackendError> {
        self.interfaces.send_modify(|interfaces| {
            interfaces.current = None;
        });
        Ok(())
    }
}

/// A private directory with every file of the relay and the backend.
struct Files {
    root: tempfile::TempDir,
}

impl Files {
    fn new(gid: u32) -> Self {
        // A socket path has little room, and a trusted one has no symbolic link.
        let parent = fs::canonicalize(std::env::temp_dir()).expect("temporary directory");
        let root = tempfile::Builder::new()
            .prefix("vpn-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .expect("private directory");
        // On macOS a new file takes the group of its directory.
        chown(root.path(), None, Some(gid)).expect("group of the test");
        Self { root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_str().expect("UTF-8 path").to_owned()
    }

    fn write(&self, name: &str, contents: &[u8]) -> String {
        let path = self.path(name);
        fs::write(&path, contents).expect("file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("private file");
        self.text(name)
    }

    fn directory(&self, name: &str) -> String {
        let path = self.path(name);
        fs::create_dir(&path).expect("directory");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("private directory");
        self.text(name)
    }
}

fn public_bytes(key: &KeyPair) -> Vec<u8> {
    key.public_key()
        .try_to_bytes()
        .expect("fixture key")
        .1
        .to_vec()
}

fn ed25519(seed: [u8; 32]) -> KeyPair {
    KeyPair::try_from_seed(seed.to_vec(), Algorithm::Ed25519).expect("fixture key")
}

/// Certify the relay for the next hour with the suites that the `directory` program certifies.
/// Returns what clients pin, and the settings that name the files.
fn certify(files: &Files) -> (RelayPins, json::Value) {
    let tls = rcgen::generate_simple_self_signed(vec![RELAY_NAME.to_owned()]).expect("TLS key");
    let tls_spki_sha256 = leaf_certificate_spki_sha256(tls.cert.der()).expect("TLS pin");
    let now = i64::try_from(now_ms() / 1_000).expect("time");
    let (valid_after, valid_until) = (now - 60, now + 3_600);
    let relay_id = SigningKey::from_bytes(&RELAY_KEY)
        .verifying_key()
        .to_bytes();
    let mldsa = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65).expect("relay key");
    let issuer = SigningKey::from_bytes(&[0x99; 32]);
    let issuer_mldsa = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65).expect("issuer key");
    let issuer_public = issuer.verifying_key().to_bytes();
    let issuer_fingerprint = compute_issuer_fingerprint(&issuer_public, issuer_mldsa.public_key())
        .expect("issuer fingerprint");
    let bundle = RelayCertificateV2 {
        relay_id,
        identity_ed25519: relay_id,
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
            quic_multiaddr: RELAY_ENDPOINT.to_owned(),
            tls_server_name: RELAY_NAME.to_owned(),
            tls_spki_sha256,
            priority: 0,
            tags: vec!["vpn".to_owned()],
        }],
        capability_flags: RelayCapabilityFlagsV1::new(
            CapabilityToggle::Disabled,
            CapabilityToggle::Enabled,
            CapabilityToggle::Disabled,
            CapabilityToggle::Disabled,
        ),
        handshake_suites: vec![
            HandshakeSuite::Nk3PqForwardSecure,
            HandshakeSuite::Nk2Hybrid,
        ],
        published_at: valid_after,
        valid_after,
        valid_until,
        directory_hash: DIRECTORY_HASH,
        issuer_fingerprint,
    }
    .issue(&issuer, issuer_mldsa.secret_key())
    .and_then(|bundle| bundle.try_to_cbor())
    .expect("relay certificate");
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
    .expect("directory snapshot");
    let directory_snapshot_digest = compute_snapshot_digest(&snapshot);
    let manifest = norito::json!({
        "version": 1,
        "identity": {
            "ed25519_private_key_hex": (hex::encode(RELAY_KEY)),
            "mldsa65_private_key_hex": (hex::encode(mldsa.secret_key())),
        },
    });
    let manifest = json::to_json(&manifest).expect("relay manifest");
    let config = norito::json!({
        "mode": "Exit",
        "listen": "127.0.0.1:0",
        "tls": {
            "certificate_path": (files.write("relay.pem", tls.cert.pem().as_bytes())),
            "private_key_path": (files.write("relay.key", tls.signing_key.serialize_pem().as_bytes())),
        },
        "handshake": {
            "descriptor_manifest_path": (files.write("manifest.json", manifest.as_bytes())),
            "certificate": {
                "bundle_path": (files.write("relay.cbor", &bundle)),
                "issuer_ed25519_hex": (hex::encode(issuer_public)),
                "issuer_mldsa_hex": (hex::encode(issuer_mldsa.public_key())),
            },
        },
        "guard_directory": {
            "snapshot_path": (files.write("directory.norito", &snapshot)),
            "expected_snapshot_digest_hex": (hex::encode(directory_snapshot_digest)),
        },
        "pow": { "revocation_store_path": (files.text("admissions")) },
        "congestion": { "max_circuits_per_client": 64, "handshake_cooldown_millis": 1 },
        "shutdown": { "drain_timeout_millis": 0 },
    });
    let pins = RelayPins {
        endpoint: RELAY_ENDPOINT.to_owned(),
        relay_id,
        mldsa65_public_key: mldsa.public_key().to_vec(),
        descriptor_commit: DESCRIPTOR,
        tls_spki_sha256,
        certificate_sha256: iroha_crypto::sha256(&bundle),
        directory_snapshot_digest,
        tls_server_name: RELAY_NAME.to_owned(),
    };
    (pins, config)
}

/// Serve sessions of the relay as the backend daemon does, on interfaces in memory.
fn serve_backend(files: &Files) -> (JoinHandle<()>, Host, watch::Receiver<Interfaces>) {
    let secret = files.write("backend-secret", hex::encode(BACKEND_SECRET).as_bytes());
    let replays = files.directory("backend-replays");
    let authenticator =
        BootstrapAuthenticator::open(Path::new(&secret), Path::new(&replays)).expect("backend");
    let (device, internet) = tun();
    let (interfaces, created) = watch::channel(Interfaces::default());
    let host = ExitHost { device, interfaces };
    let server = Arc::new(SessionServer::new(
        host,
        authenticator,
        "svpn".to_owned(),
        MTU,
    ));
    let socket = files.path("backend");
    let listener = UnixListener::bind(&socket).expect("backend socket");
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o660)).expect("backend socket");
    let serving = tokio::spawn(async move {
        let mut sessions = JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.expect("relay connection");
            let server = Arc::clone(&server);
            sessions.spawn(async move {
                if let Err(error) = server.serve(stream).await {
                    eprintln!("backend session: {error}");
                }
            });
        }
    });
    (serving, internet, created)
}

/// The exit relay, its backend and the Internet behind it.
pub(crate) struct Site {
    files: Files,
    pins: RelayPins,
    relay: Option<LoopbackRelay>,
    backend: JoinHandle<()>,
    pub(crate) internet: Host,
    pub(crate) interfaces: watch::Receiver<Interfaces>,
}

impl Site {
    /// Start both programs with the same bootstrap secret.
    pub(crate) async fn start() -> Self {
        Self::start_with_relay_secret(BACKEND_SECRET).await
    }

    pub(crate) async fn start_with_relay_secret(secret: [u8; 32]) -> Self {
        let (own, _peer) = UnixStream::pair().expect("socket pair");
        let own = own.peer_cred().expect("own credentials");
        let files = Files::new(own.gid());
        let (backend, internet, interfaces) = serve_backend(&files);
        let (pins, mut config) = certify(&files);
        let issuer = hex::encode(public_bytes(&ed25519(TICKET_ISSUER_SEED)));
        let vpn = norito::json!({
            "enabled": true,
            "helper_ticket_issuer_public_key_path": (files.write("ticket-issuer", issuer.as_bytes())),
            "helper_ticket_replay_store_path": (files.text("ticket-replays")),
            "backend_endpoint": (format!("unix:{}", files.text("backend"))),
            "backend_expected_uid": (own.uid()),
            "backend_expected_gid": (own.gid()),
            "backend_bootstrap_secret_path": (files.write("relay-secret", hex::encode(secret).as_bytes())),
            "receipt_spool_dir": (files.directory("settlements")),
        });
        config
            .as_object_mut()
            .expect("relay settings")
            .insert("vpn".to_owned(), vpn);
        let config = json::to_json(&config).expect("relay settings");
        files.write("relay.json", config.as_bytes());
        let mut site = Self {
            files,
            pins,
            relay: None,
            backend,
            internet,
            interfaces,
        };
        site.start_relay();
        site
    }

    /// Start the relay from its files, which hold what an earlier one has recorded.
    pub(crate) fn start_relay(&mut self) {
        let config = RelayConfig::load(self.files.path("relay.json")).expect("relay configuration");
        let relay = RelayRuntime::new(config)
            .and_then(RelayRuntime::serve_loopback)
            .expect("relay");
        self.relay = Some(relay);
    }

    /// End the relay in order, as the daemon does.
    pub(crate) async fn stop_relay(&mut self) {
        let relay = self.relay.take().expect("running relay");
        soon("the end of the relay", relay.stop()).await;
    }

    pub(crate) fn relay_address(&self) -> SocketAddr {
        self.relay.as_ref().expect("running relay").address()
    }

    /// Wait until the backend has created this many interfaces since its start.
    pub(crate) async fn interface(&mut self, number: usize) {
        let created = self.interfaces.wait_for(|all| all.created >= number);
        soon("a session at the backend", created)
            .await
            .expect("running backend");
    }

    pub(crate) fn interfaces_created(&self) -> usize {
        self.interfaces.borrow().created
    }

    /// Ticket of a paid session, as Torii issues it after the payment.
    pub(crate) fn ticket(&self, lifetime: Duration) -> Ticket {
        let nanos = |value: u64| {
            Quantity::from_canonical_numeric(Numeric::new(value, 9)).expect("fixture quantity")
        };
        let session_id = [0x5A; 16];
        let addresses = derive_vpn_session_address_plan_v1(session_id);
        let valid_after_ms = now_ms();
        let ticket = VpnHelperTicketV1 {
            session_id,
            quote_id: [0x11; 32],
            lease_id: [0x5B; 32],
            account_hash: [0x22; 32],
            relay_id: self.pins.relay_id,
            payment_tx_hash: [0x44; 32],
            metering_public_key: ed25519(METERING_SEED).public_key().clone(),
            tariff: VpnTariffV1 {
                lease_fee: nanos(10_000_000),
                active_fee_per_minute: nanos(3_180),
                ingress_fee_per_mib: nanos(1_000_000),
                egress_fee_per_mib: nanos(2_000_000),
            },
            client_ipv4_address: addresses.client_ipv4_address,
            client_ipv6_address: addresses.client_ipv6_address,
            network_policy_hash: [0x55; 32],
            // Not the usual class, so that a receipt with a fixed one is noticed.
            exit_class: VpnExitClassV1::HighSecurity,
            valid_after_ms,
            expires_at_ms: valid_after_ms
                + u64::try_from(lifetime.as_millis()).expect("milliseconds"),
        };
        let frame = ticket
            .try_to_bytes(ed25519(TICKET_ISSUER_SEED).private_key())
            .expect("signed ticket");
        Ticket {
            frame: Zeroizing::new(frame.as_ref().to_vec()),
            ticket,
        }
    }

    pub(crate) fn connector(&self, address: SocketAddr) -> TestConnector {
        QuicConnector::loopback(self.pins.clone(), address, now_ms as Clock).expect("connector")
    }

    /// Open a session as a freshly started helper does.
    pub(crate) async fn open(
        &self,
        address: SocketAddr,
        ticket: &Ticket,
        caps: CreditCaps,
    ) -> Result<TestSession, CircuitError> {
        let session = Session::open(
            self.connector(address),
            ticket.payer(caps),
            VpnConfig::default().padding_budget_ms,
            now_ms as Clock,
        );
        soon("the first circuit", session).await
    }

    /// Names of the records of the relay's settlement directory with this beginning.
    fn records(&self, prefix: &str) -> Vec<String> {
        fs::read_dir(self.files.path("settlements"))
            .expect("settlement directory")
            .map(|entry| entry.expect("entry").file_name())
            .map(|name| name.into_string().expect("UTF-8 name"))
            .filter(|name| name.starts_with(prefix))
            .collect()
    }

    /// Wait until the relay has written the settlement of its session.
    pub(crate) async fn settled(&self) {
        soon("the settlement", async {
            while self.records(VPN_SETTLEMENT_ARTIFACT_PREFIX_V1).is_empty() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }

    /// Stop everything and return the receipt of the only settlement, as an operator uses it.
    pub(crate) async fn settlement(mut self, ticket: &Ticket) -> VpnSessionReceiptV1 {
        self.settled().await;
        self.stop_relay().await;
        self.backend.abort();
        let artifacts = self.records(VPN_SETTLEMENT_ARTIFACT_PREFIX_V1);
        let [name] = artifacts.as_slice() else {
            panic!("one session, several settlements: {artifacts:?}");
        };
        assert!(name.ends_with(VPN_SETTLEMENT_ARTIFACT_SUFFIX_V1), "{name}");
        let live = self.records(".vpn-settlement-live-");
        assert!(live.is_empty(), "records of a settled session: {live:?}");

        let path = self.files.path("settlements").join(name);
        let bytes = fs::read(&path).expect("settlement");
        let (_, evidence) = VpnSettlementArtifact::from_json(&bytes).expect("signed evidence");
        assert_eq!(evidence.lease_id, ticket.ticket.lease_id);
        let receipt = evidence.receipt.receipt.clone();

        // The evidence is so new that a block could still be older. The tool's own tests show what
        // it does later.
        let tool = Command::new(env!("CARGO_BIN_EXE_soranet_vpn_settlement"))
            .arg("--artifact")
            .arg(&path)
            .output()
            .expect("settlement tool");
        let refusal = String::from_utf8_lossy(&tool.stderr);
        assert!(!tool.status.success() && tool.stdout.is_empty());
        assert!(refusal.contains("try again in"), "{refusal}");
        let instructions = vec![evidence.into_instruction()];
        assert_eq!(
            read_settlement_instruction(&path).expect("settlement instruction"),
            json::to_json(&instructions).expect("instructions")
        );

        // Consensus refuses a receipt that disagrees with the lease in any of these values.
        let ticket = &ticket.ticket;
        assert_eq!(
            (receipt.session_id, receipt.quote_id, receipt.relay_id),
            (ticket.session_id, ticket.quote_id, ticket.relay_id)
        );
        assert_eq!(
            (receipt.payment_tx_hash, receipt.account_hash),
            (ticket.payment_tx_hash, ticket.account_hash)
        );
        assert_eq!(receipt.exit_class, ticket.exit_class);
        assert!(receipt.started_at_ms >= ticket.valid_after_ms);
        assert!(receipt.ended_at_ms <= ticket.expires_at_ms);
        let fee = ticket.tariff.fee_for_usage(
            receipt.ingress_bytes,
            receipt.egress_bytes,
            active_ms(&receipt),
        );
        assert_eq!(receipt.earned_fee, fee.expect("fee"));
        receipt
    }
}

/// Service time that a receipt charges.
pub(crate) fn active_ms(receipt: &VpnSessionReceiptV1) -> u64 {
    receipt.ended_at_ms - receipt.started_at_ms
}

/// A paid ticket and the key that signs its vouchers.
pub(crate) struct Ticket {
    ticket: VpnHelperTicketV1,
    frame: Zeroizing<Vec<u8>>,
}

impl Ticket {
    /// Paying side of a client that has just started.
    pub(crate) fn payer(&self, caps: CreditCaps) -> Payer {
        Payer::new(
            &METERING_SEED,
            self.ticket.clone(),
            self.frame.clone(),
            caps,
        )
        .expect("metering key")
    }

    pub(crate) fn session_id(&self) -> [u8; 16] {
        self.ticket.session_id
    }

    pub(crate) fn addresses(&self) -> VpnClientAddressesV1 {
        VpnClientAddressesV1 {
            ipv4: Ipv4Addr::from(self.ticket.client_ipv4_address),
            ipv6: Ipv6Addr::from(self.ticket.client_ipv6_address),
        }
    }
}

/// UDP path between one client and a relay. It can lose everything, and lead elsewhere.
pub(crate) struct UdpPath {
    pub(crate) address: SocketAddr,
    target: watch::Sender<Option<SocketAddr>>,
}

impl UdpPath {
    pub(crate) async fn to(relay: SocketAddr) -> Self {
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let client_side = UdpSocket::bind(local).await.expect("path");
        let relay_side = UdpSocket::bind(local).await.expect("path");
        let address = client_side.local_addr().expect("address");
        let (target, relay) = watch::channel(Some(relay));
        tokio::spawn(async move {
            let (mut up, mut down) = (vec![0; 65_536], vec![0; 65_536]);
            let mut client = None;
            // The path ends with its handle.
            while relay.has_changed().is_ok() {
                tokio::select! {
                    received = client_side.recv_from(&mut up) => {
                        let Ok((length, from)) = received else { continue };
                        client = Some(from);
                        let target = *relay.borrow();
                        if let Some(target) = target {
                            let _ = relay_side.send_to(&up[..length], target).await;
                        }
                    }
                    received = relay_side.recv_from(&mut down) => {
                        let Ok((length, from)) = received else { continue };
                        let open = *relay.borrow() == Some(from);
                        if let Some(client) = client.filter(|_| open) {
                            let _ = client_side.send_to(&down[..length], client).await;
                        }
                    }
                }
            }
        });
        Self { address, target }
    }

    /// Lose every datagram from now on.
    pub(crate) fn block(&self) {
        self.target.send_replace(None);
    }

    /// Lead to this relay from now on.
    pub(crate) fn lead_to(&self, relay: SocketAddr) {
        self.target.send_replace(Some(relay));
    }
}

/// An IPv4 packet of exactly `length` bytes that carries `number`.
pub(crate) fn packet(from: Ipv4Addr, to: Ipv4Addr, length: u16, number: u32) -> Vec<u8> {
    let mut packet = vec![0; usize::from(length)];
    packet[0] = 0x45;
    packet[2..4].copy_from_slice(&length.to_be_bytes());
    // Fragments are refused, so real systems set "don't fragment" too.
    packet[6] = 0x40;
    packet[8] = 64;
    packet[9] = 17;
    packet[12..16].copy_from_slice(&from.octets());
    packet[16..20].copy_from_slice(&to.octets());
    packet[20..24].copy_from_slice(&number.to_be_bytes());
    let sum: u32 = packet[..20]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u32::from(u16::from_be_bytes(*word)))
        .sum();
    let folded = (sum & 0xFFFF) + (sum >> 16);
    let folded = (folded & 0xFFFF) + (folded >> 16);
    let checksum = !u16::try_from(folded).expect("16 bits");
    packet[10..12].copy_from_slice(&checksum.to_be_bytes());
    packet
}

/// The router solicitation that a Linux kernel sends on its own on every new interface.
pub(crate) fn router_solicitation() -> Vec<u8> {
    let from: Ipv6Addr = "fe80::1".parse().expect("address");
    let to: Ipv6Addr = "ff02::2".parse().expect("address");
    let mut packet = vec![0; 48];
    packet[0] = 0x60;
    packet[4..6].copy_from_slice(&8_u16.to_be_bytes());
    packet[6] = 58;
    packet[7] = 255;
    packet[8..24].copy_from_slice(&from.octets());
    packet[24..40].copy_from_slice(&to.octets());
    packet[40] = 133;
    packet
}
