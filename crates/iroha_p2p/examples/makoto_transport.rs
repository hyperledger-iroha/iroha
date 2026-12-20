//! Drive the real Rust `iroha_p2p` network actor against the Makoto transport.
//!
//! Build it as an example of the pinned `iroha_p2p` crate (see `check.py`).
//!
//! `makoto_transport keys DIR RUST_PORT MAKOTO_PORT` writes the deterministic test
//! identities, the network, the admission policy, both identity tails and the exact
//! relay frames each side sends.
//! `makoto_transport run DIR RUST_PORT MAKOTO_PORT serve|dial SECONDS IDLE_MS` runs the
//! network actor: `serve` only accepts the Makoto peer, `dial` also dials it. It posts a
//! note to the Makoto peer each second while it is online and prints one line per event.
use std::{
    collections::HashSet,
    io::Write as _,
    num::{NonZeroU32, NonZeroUsize},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

use iroha_config::parameters::{
    actual::{LaneProfile, Network, RelayMode, SoranetHandshake, SoranetPrivacy, SoranetVpn},
    defaults::network as network_defaults,
};
use iroha_config_base::WithOrigin;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{NetworkId, block::BlockHeader};
use iroha_futures::supervisor::ShutdownSignal;
use iroha_model_base::peer::PeerId;
use iroha_p2p::{
    NetworkHandle, P2pIdentityKeys, RelayRole,
    network::message::{ClassifyTopic, Post, Priority, Topic, UpdatePeers, UpdateTopology},
    peer::identity_profile_tail,
};
use iroha_primitives::addr::SocketAddr as IrohaSocketAddr;
use norito::{
    codec::{Decode, Encode},
    core as ncore,
};

static REPLAY: OnceLock<PathBuf> = OnceLock::new();
fn replay_dir() -> PathBuf {
    REPLAY.get().expect("replay directory").clone()
}

/// The application payload of the differential tests.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_p2p::conformance::makoto_transport::Note")]
#[derive(Clone, Debug, Decode, Encode, PartialEq, Eq)]
struct Note(Vec<u8>);
impl ClassifyTopic for Note {
    fn inbound_topic(payload: &[u8], flags: u8) -> Result<Option<Topic>, norito::core::Error> {
        norito::core::validate_header_flags(flags)?;
        if payload.is_empty() {
            return Err(norito::core::Error::LengthMismatch);
        }
        Ok(Some(Topic::Other))
    }
    fn topic(&self) -> Topic {
        Topic::Other
    }
}
impl<'a> norito::core::DecodeFromSlice<'a> for Note {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        norito::core::decode_field_canonical::<Self>(bytes)
    }
}

/// Field-for-field mirror of the crate's private `RelayTarget`.
#[derive(Clone, Debug, Encode, Decode)]
enum Target {
    #[allow(dead_code)]
    Broadcast,
    Direct(PeerId),
}
/// Field-for-field mirror of the crate's private `RelayMessage<Note>`, under its
/// schema name, so that the bytes equal what the network actor writes and reads.
#[derive(Clone, Debug, Encode, Decode)]
struct Relay {
    origin: PeerId,
    target: Target,
    ttl: u8,
    origin_signature: Vec<u8>,
    payload: Note,
}
impl norito::NoritoSchema for Relay {
    fn nominal_name() -> String {
        norito::schema::identity::generic_name(
            "iroha_p2p::network::RelayMessage",
            &[<Note as norito::NoritoSchema>::nominal_name()],
        )
    }
}

fn keys() -> (KeyPair, KeyPair, KeyPair) {
    let bls = |s: u8| KeyPair::try_from_seed(vec![s; 32], Algorithm::BlsNormal).unwrap();
    let rust = bls(0xd1);
    let makoto = bls(0xd2);
    let transport = KeyPair::try_from_seed(vec![0xd3; 32], Algorithm::Ed25519).unwrap();
    (rust, makoto, transport)
}
fn network_id() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        b"makoto-transport",
    )))
}
fn addr(port: u16) -> IrohaSocketAddr {
    format!("127.0.0.1:{port}").parse().unwrap()
}
fn frame(origin: &PeerId, target: &PeerId, text: &[u8]) -> Vec<u8> {
    ncore::to_bytes(&Relay {
        origin: origin.clone(),
        target: Target::Direct(target.clone()),
        ttl: network_defaults::RELAY_TTL,
        origin_signature: Vec::new(),
        payload: Note(text.to_vec()),
    })
    .unwrap()
}
fn write_keys(dir: &Path, rust_port: u16, makoto_port: u16) {
    let (rust, makoto, _) = keys();
    let write = |name: &str, b: &[u8]| std::fs::write(dir.join(name), b).unwrap();
    write("rust.pub", &rust.public_key().to_bytes().1);
    write("makoto.pub", &makoto.public_key().to_bytes().1);
    write("makoto.secret", &makoto.private_key().to_bytes().1);
    write("rust.secret", &rust.private_key().to_bytes().1);
    write("network", network_id().as_bytes());
    let config = test_network_config(addr(rust_port), addr(rust_port), Duration::from_secs(4),
        low_cost_test_soranet_handshake(), network_defaults::TRUST_GOSSIP);
    let tail = |port| identity_profile_tail(addr(port), RelayRole::Disabled, None, None, None,
        config.trust_gossip, config.quic_enabled);
    write("rust.tail", &tail(rust_port));
    write("makoto.tail", &tail(makoto_port));
    let pow = &config.soranet_handshake.pow;
    let policy = format!(
        "{} {} {} {} {} {} {}\n",
        pow.puzzle.memory_kib, pow.puzzle.time_cost, pow.puzzle.lanes, pow.difficulty,
        pow.ticket_ttl.as_secs(), pow.min_ticket_ttl.as_secs(), pow.max_future_skew.as_secs()
    );
    write("policy", policy.as_bytes());
    let rust_id = PeerId::new(rust.public_key().clone());
    let makoto_id = PeerId::new(makoto.public_key().clone());
    write("from_rust.bin", &frame(&rust_id, &makoto_id, b"from rust"));
    write("from_makoto.bin", &frame(&makoto_id, &rust_id, b"from makoto"));
}

fn say(line: String) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

async fn run(dir: &Path, rust_port: u16, makoto_port: u16, dial: bool, seconds: u64, idle_ms: u64) {
    let (rust, makoto, transport) = keys();
    let makoto_id = PeerId::new(makoto.public_key().clone());
    let config = test_network_config(addr(rust_port), addr(rust_port),
        Duration::from_millis(idle_ms), low_cost_test_soranet_handshake(),
        network_defaults::TRUST_GOSSIP);
    let identity = P2pIdentityKeys::new(rust, transport).unwrap();
    let shutdown = ShutdownSignal::new();
    let (network, _child) = NetworkHandle::<Note>::start(identity, config, network_id(), None,
        None, shutdown.clone()).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    network.subscribe_to_peers_messages(tx).map_err(|_| ()).unwrap();
    network.update_topology(UpdateTopology(HashSet::from([makoto_id.clone()])));
    if dial {
        network.update_peers_addresses(UpdatePeers(vec![(makoto_id.clone(), addr(makoto_port))]));
    }
    say(format!("ready {rust_port}"));
    let expected = std::fs::read(dir.join("from_makoto.bin")).unwrap();
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut online = network.online_peers(|set| set.len());
    let mut sent = 0u64;
    let mut received = 0u64;
    let mut sessions = 0u64;
    if online > 0 {
        sessions += 1;
    }
    let mut tick = tokio::time::interval(Duration::from_millis(1000));
    while Instant::now() < end {
        tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break };
                let from = message.peer.id() == &makoto_id;
                let bytes = ncore::to_bytes(&Relay {
                    origin: makoto_id.clone(),
                    target: Target::Direct(PeerId::new(keys().0.public_key().clone())),
                    ttl: network_defaults::RELAY_TTL,
                    origin_signature: Vec::new(),
                    payload: message.payload.clone(),
                }).unwrap();
                received += 1;
                say(format!("received from_makoto={} exact={} payload={}", from,
                    bytes == expected, String::from_utf8_lossy(&message.payload.0)));
            }
            _ = tick.tick() => {
                let now = network.online_peers(|set| set.len());
                if now != online {
                    if now > online {
                        sessions += 1;
                    }
                    say(format!("online {now}"));
                    online = now;
                }
                if online > 0 {
                    network.post(Post {
                        data: Note(b"from rust".to_vec()),
                        peer_id: makoto_id.clone(),
                        priority: Priority::High,
                    });
                    sent += 1;
                }
            }
        }
    }
    say(format!("summary sessions={sessions} sent={sent} received={received} online={online}"));
    shutdown.send();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&args[2]);
    let rust_port: u16 = args[3].parse().unwrap();
    let makoto_port: u16 = args[4].parse().unwrap();
    REPLAY.set(dir.join("rust-replay")).unwrap();
    std::fs::create_dir_all(replay_dir()).unwrap();
    let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
    match args[1].as_str() {
        "keys" => write_keys(&dir, rust_port, makoto_port),
        "run" => {
            let dial = args[5] == "dial";
            let seconds: u64 = args[6].parse().unwrap();
            let idle_ms: u64 = args[7].parse().unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let _logger = iroha_logger::test_logger();
                run(&dir, rust_port, makoto_port, dial, seconds, idle_ms).await;
            });
        }
        other => panic!("unknown mode {other}"),
    }
}

fn low_cost_test_soranet_handshake() -> SoranetHandshake {
    let mut handshake = SoranetHandshake::default();
    handshake.pow.difficulty = 1;
    handshake.pow.puzzle.memory_kib =
        NonZeroU32::new(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB)
            .expect("minimum puzzle memory is non-zero");
    handshake.pow.puzzle.time_cost = NonZeroU32::new(1).unwrap();
    handshake.pow.puzzle.lanes = NonZeroU32::new(1).unwrap();
    handshake
}
fn test_network_config(
    address: IrohaSocketAddr,
    public_address: IrohaSocketAddr,
    idle_timeout: Duration,
    mut soranet_handshake: SoranetHandshake,
    trust_gossip: bool,
) -> Network {
    soranet_handshake.pow.revocation_store_path = replay_dir()
        .join("revocations.norito")
        .to_string_lossy()
        .into_owned()
        .into();
    Network {
        address: WithOrigin::inline(address),
        public_address: WithOrigin::inline(public_address),
        relay_mode: RelayMode::Disabled,
        relay_hub_addresses: Vec::new(),
        relay_ttl: network_defaults::RELAY_TTL,
        soranet_handshake,
        soranet_privacy: SoranetPrivacy::default(),
        soranet_vpn: SoranetVpn::default(),
        lane_profile: LaneProfile::Core,
        require_sm_handshake_match: true,
        require_sm_openssl_preview_match: true,
        idle_timeout,
        preauth_timeout: network_defaults::PREAUTH_TIMEOUT,
        preauth_max_connections_per_ip: network_defaults::PREAUTH_MAX_CONNECTIONS_PER_IP,
        reply_writer_flush_timeout: network_defaults::REPLY_WRITER_FLUSH_TIMEOUT,
        connect_startup_delay: network_defaults::CONNECT_STARTUP_DELAY,
        dial_timeout: network_defaults::DIAL_TIMEOUT,
        deferred_send_ttl: Duration::from_millis(network_defaults::DEFERRED_SEND_TTL_MS),
        deferred_send_max_per_peer: network_defaults::DEFERRED_SEND_MAX_PER_PEER,
        deferred_send_max_bytes_per_peer: network_defaults::DEFERRED_SEND_MAX_BYTES_PER_PEER,
        deferred_send_max_bytes_total: network_defaults::DEFERRED_SEND_MAX_BYTES_TOTAL,
        peer_gossip_period: network_defaults::PEER_GOSSIP_PERIOD,
        peer_gossip_max_period: network_defaults::PEER_GOSSIP_PERIOD,
        trust_decay_half_life: network_defaults::TRUST_DECAY_HALF_LIFE,
        trust_penalty_bad_gossip: network_defaults::TRUST_PENALTY_BAD_GOSSIP,
        trust_penalty_unknown_peer: network_defaults::TRUST_PENALTY_UNKNOWN_PEER,
        trust_min_score: network_defaults::TRUST_MIN_SCORE,
        trust_gossip,
        p2p_proxy: None,
        p2p_proxy_required: false,
        p2p_no_proxy: Vec::new(),
        outbound_dial_allow_cidrs: Vec::new(),
        outbound_dial_deny_cidrs: Vec::new(),
        outbound_dial_allow_dns_suffixes: Vec::new(),
        outbound_dial_deny_dns_suffixes: Vec::new(),
        p2p_proxy_tls_verify: true,
        p2p_proxy_tls_pinned_cert_der_base64: None,
        happy_eyeballs_stagger: Duration::from_millis(100),
        addr_ipv6_first: false,
        dns_refresh_interval: None,
        dns_refresh_ttl: None,
        quic_enabled: false,
        quic_datagrams_enabled: network_defaults::QUIC_DATAGRAMS_ENABLED,
        quic_datagram_max_payload_bytes: network_defaults::QUIC_DATAGRAM_MAX_PAYLOAD_BYTES.get(),
        quic_datagram_receive_buffer_bytes: network_defaults::QUIC_DATAGRAM_RECEIVE_BUFFER_BYTES
            .get(),
        quic_datagram_send_buffer_bytes: network_defaults::QUIC_DATAGRAM_SEND_BUFFER_BYTES.get(),
        p2p_queue_cap_high: NonZeroUsize::new(8192).expect("non-zero"),
        p2p_queue_cap_low: NonZeroUsize::new(32_768).expect("non-zero"),
        p2p_post_queue_cap: NonZeroUsize::new(2048).expect("non-zero"),
        p2p_outbound_frame_queue_max_high_bytes:
            network_defaults::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_BYTES,
        p2p_outbound_frame_queue_max_low_bytes:
            network_defaults::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_BYTES,
        p2p_outbound_frame_queue_max_high_frames:
            network_defaults::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_FRAMES,
        p2p_outbound_frame_queue_max_low_frames:
            network_defaults::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_FRAMES,
        p2p_subscriber_queue_cap: network_defaults::P2P_SUBSCRIBER_QUEUE_CAP,
        consensus_ingress_rate_per_sec: network_defaults::CONSENSUS_INGRESS_RATE_PER_SEC,
        consensus_ingress_burst: network_defaults::CONSENSUS_INGRESS_BURST,
        consensus_ingress_bytes_per_sec: network_defaults::CONSENSUS_INGRESS_BYTES_PER_SEC,
        consensus_ingress_bytes_burst: network_defaults::CONSENSUS_INGRESS_BYTES_BURST,
        consensus_ingress_critical_rate_per_sec:
            network_defaults::CONSENSUS_INGRESS_CRITICAL_RATE_PER_SEC,
        consensus_ingress_critical_burst: network_defaults::CONSENSUS_INGRESS_CRITICAL_BURST,
        consensus_ingress_critical_bytes_per_sec:
            network_defaults::CONSENSUS_INGRESS_CRITICAL_BYTES_PER_SEC,
        consensus_ingress_critical_bytes_burst:
            network_defaults::CONSENSUS_INGRESS_CRITICAL_BYTES_BURST,
        consensus_ingress_penalty_threshold: network_defaults::CONSENSUS_INGRESS_PENALTY_THRESHOLD,
        consensus_ingress_penalty_window: Duration::from_millis(
            network_defaults::CONSENSUS_INGRESS_PENALTY_WINDOW_MS,
        ),
        consensus_ingress_penalty_cooldown: Duration::from_millis(
            network_defaults::CONSENSUS_INGRESS_PENALTY_COOLDOWN_MS,
        ),
        max_incoming: None,
        max_total_connections: None,
        accept_rate_per_ip_per_sec: None,
        accept_burst_per_ip: None,
        max_accept_buckets: network_defaults::MAX_ACCEPT_BUCKETS,
        accept_bucket_idle: network_defaults::ACCEPT_BUCKET_IDLE,
        accept_prefix_v4_bits: network_defaults::ACCEPT_PREFIX_V4_BITS,
        accept_prefix_v6_bits: network_defaults::ACCEPT_PREFIX_V6_BITS,
        accept_rate_per_prefix_per_sec: None,
        accept_burst_per_prefix: None,
        low_priority_rate_per_sec: None,
        low_priority_burst: None,
        low_priority_bytes_per_sec: None,
        low_priority_bytes_burst: None,
        allowlist_only: false,
        allow_keys: Vec::new(),
        deny_keys: Vec::new(),
        allow_cidrs: Vec::new(),
        deny_cidrs: Vec::new(),
        disconnect_on_post_overflow: true,
        max_frame_bytes: 1_048_576 + network_defaults::DEFAULT_AEAD_FRAME_OVERHEAD_BYTES,
        tcp_nodelay: true,
        tcp_keepalive: None,
        max_frame_bytes_consensus: 262_144,
        max_frame_bytes_control: 262_144,
        max_frame_bytes_block_sync: 1_048_576,
        max_frame_bytes_tx_gossip: 262_144,
        max_frame_bytes_peer_gossip: 131_072,
        max_frame_bytes_health: 65_536,
        max_frame_bytes_connect:
            iroha_config::parameters::defaults::network::MAX_FRAME_BYTES_CONNECT.get(),
        max_frame_bytes_other: 262_144,
        quic_max_idle_timeout: None,
    }
}
