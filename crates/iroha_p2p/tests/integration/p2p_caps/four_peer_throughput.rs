//! Opt-in end-to-end throughput measurement over six authenticated TCP/TLS connections.

use super::*;
use iroha_config::parameters::defaults::network::{self as defaults, TRANSACTION_GOSSIP_MAX_SIZE};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    AssetDefinitionId, AssetId,
    account::AccountId,
    isi::Transfer,
    transaction::{FeePaymentIntent, TransactionBuilder, TransactionEntrypoint},
};
use iroha_futures::supervisor::Supervisor;
use iroha_model_base::domain::DomainId;
use iroha_p2p::{P2pIdentityKeys, peer::message::PeerMessage};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{num::NonZeroU16, time::Instant};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::mpsc,
};

const PEERS: usize = 4;
const PAYLOAD_BYTES: usize = 256 * 1024;
const WARMUP_ROUNDS: usize = 2;
const TIMED_ROUNDS: usize = 32;
const WAN_DEPTH: usize = 8;

fn benchmark_identity(index: usize) -> P2pIdentityKeys {
    let key = |role: &str, algorithm| {
        KeyPair::from_seed(
            format!("iroha:p2p:four-peer-benchmark:{index}:{role}").into_bytes(),
            algorithm,
        )
    };
    P2pIdentityKeys::new(
        key("node", Algorithm::BlsNormal),
        key("transport", Algorithm::Ed25519),
    )
    .expect("benchmark identities must have the required algorithms")
}

#[test]
fn benchmark_peers_keep_distinct_identities_across_runs() {
    let mut nodes = HashSet::new();
    let mut transports = HashSet::new();
    for index in 0..PEERS {
        let first = benchmark_identity(index);
        let next = benchmark_identity(index);
        assert_eq!(first.node().public_key(), next.node().public_key());
        assert_eq!(
            first.soranet_transport().public_key(),
            next.soranet_transport().public_key()
        );
        assert!(nodes.insert(first.node().public_key().clone()));
        assert!(transports.insert(first.soranet_transport().public_key().clone()));
    }
}

/// A depth-one window waits for all twelve subscriber deliveries each round.
/// A larger window posts that many rounds before draining the subscribers.
#[expect(
    clippy::needless_collect,
    reason = "lazy iteration would include input allocation and tagging in delivery time"
)]
async fn deliver_rounds(
    networks: &[NetworkHandle<BigMsg>],
    peers: &[Peer],
    inboxes: &mut [mpsc::Receiver<PeerMessage<BigMsg>>],
    template: &[u8],
    rounds: std::ops::Range<usize>,
    depth: usize,
) -> Duration {
    // Allocate and tag all application inputs before starting the clock.
    let batches: Vec<_> = rounds
        .clone()
        .map(|round| {
            let mut posts = Vec::with_capacity(PEERS * (PEERS - 1));
            for source in 0..PEERS {
                for (target, peer) in peers.iter().enumerate() {
                    if source == target {
                        continue;
                    }
                    let mut data = template.to_vec();
                    let tag = (round * PEERS + source) * PEERS + target;
                    data[..8].copy_from_slice(&u64::try_from(tag).unwrap().to_le_bytes());
                    posts.push((
                        source,
                        Post {
                            data: BigMsg { topic: 3, data },
                            peer_id: peer.id().clone(),
                            priority: Priority::Low,
                        },
                    ));
                }
            }
            posts
        })
        .collect();
    let mut batches = batches.into_iter();
    let end = rounds.end;
    let started = Instant::now();
    for first in rounds.step_by(depth) {
        let count = depth.min(end - first);
        for posts in batches.by_ref().take(count) {
            for (source, post) in posts {
                networks[source]
                    .post_best_effort_recoverable(post)
                    .expect("every offered frame must enter the network actor");
            }
        }
        for (target, inbox) in inboxes.iter_mut().enumerate() {
            // Independent links may interleave. Each source must still deliver
            // the exact FIFO sequence once to its intended destination.
            let mut next = [first; PEERS];
            for _ in 0..count * (PEERS - 1) {
                let msg = inbox.recv().await.expect("subscriber must remain online");
                let data = &msg.payload.data;
                assert_eq!(msg.payload.topic(), Topic::TxGossip);
                assert_eq!(data.len(), template.len());
                let tag =
                    usize::try_from(u64::from_le_bytes(data[..8].try_into().unwrap())).unwrap();
                let source = tag / PEERS % PEERS;
                assert_ne!(source, target, "unexpected self-delivery");
                assert!(next[source] < first + count, "extra delivery");
                assert_eq!(tag / (PEERS * PEERS), next[source]);
                assert_eq!(tag % PEERS, target);
                assert_eq!(msg.peer.id(), peers[source].id());
                assert_eq!(msg.authenticated_via(), peers[source].id());
                assert!(data[8..] == template[8..], "payload corruption");
                next[source] += 1;
            }
        }
    }
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual four-peer TLS throughput benchmark"]
async fn four_peer_tls_goodput() {
    measure_four_peer_mesh(TIMED_ROUNDS, TIMED_ROUNDS).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual four-peer TLS streaming memory and throughput benchmark"]
async fn four_peer_tls_streaming_goodput() {
    measure_four_peer_mesh(TIMED_ROUNDS, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual four-peer sustained TLS throughput benchmark (1.5 GiB)"]
async fn four_peer_tls_sustained_goodput() {
    measure_four_peer_mesh(512, 1).await;
}

/// One fixed-size subscriber input. The offsets describe complete canonical
/// entrypoints inside the synthetic TxGossip blob and never travel on the wire.
struct WanTemplate {
    bytes: Vec<u8>,
    transaction_ends: Vec<usize>,
}

fn wan_template(workload: &str, payload: usize) -> WanTemplate {
    // Reserve the first eight bytes for deliver_rounds. Only whole signed
    // transfers go into the body. Fill the unused tail with opaque bytes.
    let mut bytes = vec![0; payload];
    let mut transaction_ends = Vec::new();
    match workload {
        "transactions" | "opaque" => {
            StdRng::from_seed([0xa7; 32]).fill_bytes(&mut bytes[8..]);
        }
        "pattern" => {
            for (byte, value) in bytes.iter_mut().zip((0..=u8::MAX).cycle()) {
                *byte = value;
            }
        }
        _ => panic!("IROHA_WAN_WORKLOAD must be transactions, opaque or pattern"),
    }
    if workload == "transactions" {
        let network = super::super::test_network_id("four-peer-tls-goodput");
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("benchmark", "universal").unwrap(),
            "token".parse().unwrap(),
        );
        let mut offset = 8;
        // Match the public gossip batch ceiling. The core's route and plan
        // arrays are outside this transport-only measurement.
        for index in 1..=TRANSACTION_GOSSIP_MAX_SIZE.get() {
            let key = |role: &str| {
                KeyPair::from_seed(
                    format!("iroha:p2p:wan:{index}:{role}").into_bytes(),
                    Algorithm::Ed25519,
                )
            };
            let signer = key("sender");
            let authority = AccountId::new(signer.public_key().clone());
            let transfer = Transfer::asset_quantity(
                AssetId::new(asset.clone(), authority.clone()),
                index,
                AccountId::new(key("recipient").public_key().clone()),
            );
            let mut builder = TransactionBuilder::new(
                network,
                authority,
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([transfer]);
            builder.set_creation_time(Duration::from_millis(1_735_000_100_000 + u64::from(index)));
            let entry = TransactionEntrypoint::External(builder.sign(signer.private_key()));
            let frame = norito::encode_canonical(&entry).expect("canonical signed transfer");
            let end = offset + frame.len();
            if end > bytes.len() {
                break;
            }
            bytes[offset..end].copy_from_slice(&frame);
            transaction_ends.push(end);
            offset = end;
        }
    }
    WanTemplate {
        bytes,
        transaction_ends,
    }
}

#[test]
fn wan_transactions_are_distinct_signed_frames_with_an_opaque_tail() {
    let size = 4096;
    let template = wan_template("transactions", size);
    assert_eq!(template.bytes.len(), size);
    assert_eq!(template.bytes, wan_template("transactions", size).bytes);
    assert!(template.transaction_ends.len() >= 2);
    let mut frames = HashSet::new();
    let mut offset = 8;
    for end in template.transaction_ends {
        let frame = &template.bytes[offset..end];
        assert!(frames.insert(frame));
        let TransactionEntrypoint::External(transaction) = norito::decode_canonical(frame).unwrap()
        else {
            panic!("expected an external transfer");
        };
        transaction.verify_signature().expect("valid transfer");
        offset = end;
    }
    assert_eq!(
        template.bytes[offset..],
        wan_template("opaque", size).bytes[offset..]
    );
    let tiny = wan_template("transactions", 8);
    assert!(tiny.transaction_ends.is_empty());
    assert_eq!(tiny.bytes, [0; 8]);
}

#[test]
fn wan_control_templates_are_reproducible_and_distinct() {
    let opaque = wan_template("opaque", 1024);
    let pattern = wan_template("pattern", 1024);
    assert!(opaque.transaction_ends.is_empty() && pattern.transaction_ends.is_empty());
    assert_eq!(opaque.bytes, wan_template("opaque", 1024).bytes);
    assert_ne!(opaque.bytes[8..264], opaque.bytes[264..520]);
    assert_eq!(
        pattern.bytes,
        (0..=u8::MAX).cycle().take(1024).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_transfers_and_opaque_records_share_the_authenticated_mesh() {
    let signed = wan_template("transactions", 64 * 1024);
    let opaque = wan_template("opaque", signed.bytes.len());
    with_four_peer_mesh(
        None,
        2,
        "tight",
        super::super::next_addr,
        async |networks, peers, inboxes| {
            tokio::time::timeout(Duration::from_secs(30), async {
                for (round, template) in [(0, &signed), (2, &opaque), (4, &signed)] {
                    deliver_rounds(
                        networks,
                        peers,
                        inboxes,
                        &template.bytes,
                        round..round + 2,
                        2,
                    )
                    .await;
                }
            })
            .await
            .expect("delivery must progress across changes of representation");
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual four-peer TLS WAN latency and queued throughput benchmark"]
async fn four_peer_tls_wan() {
    let controller = std::env::var_os("IROHA_WAN_CONTROL_PORT").map(|s| {
        s.to_str()
            .unwrap()
            .parse::<NonZeroU16>()
            .expect("valid WAN control port")
    });
    let payload = std::env::var_os("IROHA_WAN_PAYLOAD_BYTES").map_or(64 * 1024, |s| {
        s.to_str().unwrap().parse::<usize>().expect("payload bytes")
    });
    assert!(
        (8..=PAYLOAD_BYTES).contains(&payload),
        "payload must fit a tag and the topic cap"
    );
    let samples = std::env::var_os("IROHA_WAN_SAMPLES").map_or(3, |s| {
        s.to_str().unwrap().parse::<usize>().expect("sample count")
    });
    assert!(samples > 0);
    // A long tail-latency trial can skip the subsequent queued workload.
    // Keep the same real warm-up and delivery checks for each measured batch.
    let queued_samples = if std::env::var_os("IROHA_WAN_SINGLE_ONLY").is_some() {
        0
    } else {
        samples
    };
    let workload = std::env::var_os("IROHA_WAN_WORKLOAD").unwrap_or_else(|| "transactions".into());
    let workload = workload.to_str().expect("valid workload name");
    let limits = std::env::var("IROHA_WAN_LIMITS").unwrap_or_else(|_| "tight".to_owned());
    println!("wan limits={limits}");
    let template = wan_template(workload, payload);
    let count = template.transaction_ends.len();
    let bytes = template.transaction_ends.last().copied().unwrap_or(8) - 8;
    // Fingerprint the fixed bytes once, outside timing. Each delivery
    // overwrites the leading eight bytes with a separately verified tag.
    let digest = iroha_crypto::Hash::new(&template.bytes[8..]);
    println!(
        "wan workload={workload} transactions={count} transaction_bytes={bytes} workload_digest={digest}"
    );
    let template = template.bytes;
    with_four_peer_mesh(controller, WAN_DEPTH, &limits, super::super::next_addr, async |networks, peers, inboxes| {
        let mut first = 0;
        for (phase, depth, batches) in [
            ("warmup", 1, WARMUP_ROUNDS),
            ("single", 1, samples),
            ("queued", WAN_DEPTH, queued_samples),
        ] {
            for batch in 0..batches {
                let elapsed = tokio::time::timeout(
                    Duration::from_secs(180),
                    deliver_rounds(networks, peers, inboxes, &template, first..first + depth, depth),
                )
                .await
                .expect("every offered WAN frame must reach its authenticated subscriber");
                first += depth;
                if phase == "warmup" {
                    continue;
                }
                let messages = PEERS * (PEERS - 1) * depth;
                let bytes = messages * payload;
                println!(
                    "wan phase={phase} batch={batch} messages={messages} bytes={bytes} elapsed_ns={}",
                    elapsed.as_nanos()
                );
            }
        }
    })
    .await;
}

/// Route just the dial through an optional local WAN emulator. The listener,
/// advertised peer address and cryptographic identity remain unchanged.
async fn dial_address(
    controller: Option<NonZeroU16>,
    source: usize,
    target: usize,
    listener: &SocketAddr,
) -> SocketAddr {
    let Some(port) = controller else {
        return listener.clone();
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port.get()))
            .await
            .expect("connect to WAN controller");
        stream
            .write_all(format!("{source} {target} {}\n", listener.port()).as_bytes())
            .await
            .expect("register WAN link");
        // A decimal TCP port has at most five digits plus a newline.
        let mut response = String::new();
        BufReader::new(stream.take(6))
            .read_line(&mut response)
            .await
            .expect("read WAN dial port");
        let port: NonZeroU16 = response
            .strip_suffix('\n')
            .expect("controller must terminate its port with a newline")
            .parse()
            .expect("valid WAN dial port");
        SocketAddr::from(([127, 0, 0, 1], port.get()))
    })
    .await
    .expect("WAN controller timeout")
}

#[tokio::test]
async fn wan_control_registers_the_actual_listener_and_changes_only_the_dial() {
    let listener = SocketAddr::from(([127, 0, 0, 1], 12345));
    assert_eq!(dial_address(None, 1, 3, &listener).await, listener);
    let controller = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = NonZeroU16::new(controller.local_addr().unwrap().port()).unwrap();
    let serve = async {
        let (mut socket, _) = controller.accept().await.unwrap();
        let mut request = String::new();
        BufReader::new(&mut socket)
            .read_line(&mut request)
            .await
            .unwrap();
        assert_eq!(request, "1 3 12345\n");
        socket.write_all(b"23456\n").await.unwrap();
    };
    let (dial, ()) = tokio::join!(dial_address(Some(port), 1, 3, &listener), serve);
    assert_eq!(dial, SocketAddr::from(([127, 0, 0, 1], 23456)));
}

/// Keep the four live identities fixed while varying the configured ceilings.
fn mesh_config(addr: &SocketAddr, limits: &str) -> Config {
    let mut config = make_config(addr, addr, 1024 * 1024, 32_768);
    match limits {
        "tight" => {
            // Block sync funds the progress reserve and protected safety frame.
            config.max_frame_bytes_block_sync = 2 * PAYLOAD_BYTES;
            config.max_frame_bytes_tx_gossip = 2 * PAYLOAD_BYTES;
            config.max_total_connections = NonZeroUsize::new(PEERS);
        }
        "core" => {
            config.max_total_connections =
                NonZeroUsize::new(defaults::lane_profile::CORE_MAX_TOTAL_CONNECTIONS);
            config.p2p_queue_cap_high = defaults::P2P_QUEUE_CAP_HIGH;
            config.p2p_queue_cap_low = defaults::P2P_QUEUE_CAP_LOW;
            config.p2p_post_queue_cap = defaults::P2P_POST_QUEUE_CAP;
            config.max_frame_bytes = defaults::MAX_FRAME_BYTES.get();
            config.max_frame_bytes_consensus = defaults::MAX_FRAME_BYTES_CONSENSUS.get();
            config.max_frame_bytes_control = defaults::MAX_FRAME_BYTES_CONTROL.get();
            config.max_frame_bytes_block_sync = defaults::MAX_FRAME_BYTES_BLOCK_SYNC.get();
            config.max_frame_bytes_tx_gossip = defaults::MAX_FRAME_BYTES_TX_GOSSIP.get();
            config.max_frame_bytes_peer_gossip = defaults::MAX_FRAME_BYTES_PEER_GOSSIP.get();
            config.max_frame_bytes_health = defaults::MAX_FRAME_BYTES_HEALTH.get();
            config.max_frame_bytes_connect = defaults::MAX_FRAME_BYTES_CONNECT.get();
            config.max_frame_bytes_other = defaults::MAX_FRAME_BYTES_OTHER.get();
        }
        _ => panic!("IROHA_WAN_LIMITS must be tight or core"),
    }
    config
}

#[test]
fn mesh_limits_distinguish_the_tight_window_from_core_defaults() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 12345));
    let tight = mesh_config(&addr, "tight");
    let core = mesh_config(&addr, "core");
    assert_eq!(tight.max_total_connections.unwrap().get(), PEERS);
    assert_eq!(tight.max_frame_bytes_tx_gossip, 2 * PAYLOAD_BYTES);
    assert_eq!(
        core.max_total_connections.unwrap().get(),
        defaults::lane_profile::CORE_MAX_TOTAL_CONNECTIONS
    );
    assert_eq!(
        core.max_frame_bytes_tx_gossip,
        defaults::MAX_FRAME_BYTES_TX_GOSSIP.get()
    );
    assert_eq!(core.max_frame_bytes, defaults::MAX_FRAME_BYTES.get());
    assert_eq!(
        core.p2p_outbound_frame_queue_max_low_bytes,
        tight.p2p_outbound_frame_queue_max_low_bytes
    );
    assert!(core.max_frame_bytes_tx_gossip > WAN_DEPTH * PAYLOAD_BYTES);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_benchmark_port_is_replaced_before_advertising_the_mesh() {
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied = SocketAddr::from(blocker.local_addr().unwrap());
    let mut first = Some(occupied.clone());
    let next = || first.take().unwrap_or_else(super::super::next_addr);
    with_four_peer_mesh(None, 1, "tight", next, async |networks, peers, inboxes| {
        assert!(peers.iter().all(|peer| peer.address() != &occupied));
        let input = wan_template("opaque", 4096);
        tokio::time::timeout(
            Duration::from_secs(30),
            deliver_rounds(networks, peers, inboxes, &input.bytes, 0..1, 1),
        )
        .await
        .expect("all directions deliver after replacing the port");
    })
    .await;
}

/// Use exactly one authenticated full mesh per run. Give each subscriber
/// room for the entire offered window, even if its inbox is drained last.
async fn with_four_peer_mesh<R>(
    controller: Option<NonZeroU16>,
    depth: usize,
    limits: &str,
    mut next_addr: impl FnMut() -> SocketAddr,
    exercise: impl AsyncFnOnce(
        &[NetworkHandle<BigMsg>],
        &[Peer],
        &mut [mpsc::Receiver<PeerMessage<BigMsg>>],
    ) -> R,
) -> R {
    let mut supervisor = Supervisor::new();
    let shutdown = supervisor.shutdown_signal();
    let chain = super::super::test_network_id("four-peer-tls-goodput");
    let mut networks = Vec::new();
    let mut peers = Vec::new();
    let mut inboxes = Vec::new();
    for index in 0..PEERS {
        // Another test process can bind between the port probe and
        // startup. Retry only that race, before publishing any address,
        // registering a WAN link or starting a measured delivery.
        let mut retries = 0;
        let (network, child) = loop {
            let keys = benchmark_identity(index);
            let addr = next_addr();
            let peer = Peer::new(addr.clone(), keys.node().public_key().clone());
            let mut config = mesh_config(&addr, limits);
            config.idle_timeout = Duration::from_secs(60);
            match NetworkHandle::<BigMsg>::start(keys, config, chain, None, None, shutdown.clone())
                .await
            {
                Ok(started) => {
                    peers.push(peer);
                    break started;
                }
                Err(iroha_p2p::Error::BindListener { error, .. })
                    if error.kind() == std::io::ErrorKind::AddrInUse && retries < PEERS =>
                {
                    retries += 1;
                }
                Err(error) => panic!("authenticated network must start: {error:?}"),
            }
        };
        supervisor.monitor(child);
        let (sender, inbox) = mpsc::channel(PEERS.max(depth * (PEERS - 1)));
        network
            .subscribe_to_peers_messages(sender)
            .expect("register benchmark subscriber");
        networks.push(network);
        inboxes.push(inbox);
    }
    let joined = tokio::spawn(supervisor.start());
    for (index, network) in networks.iter().enumerate() {
        network.update_topology(UpdateTopology(
            peers
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, peer)| peer.id().clone())
                .collect(),
        ));
        // Exactly one endpoint initiates each connection.
        let mut dials = Vec::new();
        for (target, peer) in peers.iter().enumerate().skip(index + 1) {
            let address = dial_address(controller, index, target, peer.address()).await;
            dials.push((peer.id().clone(), address));
        }
        network.update_peers_addresses(UpdatePeers(dials));
    }
    tokio::time::timeout(Duration::from_secs(60), async {
        while networks
            .iter()
            .any(|network| network.online_peers(HashSet::len) != PEERS - 1)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("all six authenticated TLS connections must be online");
    let result = exercise(&networks, &peers, &mut inboxes).await;
    shutdown.send();
    tokio::time::timeout(Duration::from_secs(30), joined)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    result
}

/// Streaming holds one round of application inputs at a time.
async fn measure_four_peer_mesh(timed_rounds: usize, rounds_per_batch: usize) {
    let duration = with_four_peer_mesh(
        None,
        1,
        "tight",
        super::super::next_addr,
        async |networks, peers, inboxes| {
            // Keep the cipher and I/O benchmarks at the full offered wire load.
            let template = wan_template("opaque", PAYLOAD_BYTES).bytes;
            tokio::time::timeout(Duration::from_secs(180), async {
                let mut deliver_batches = async |rounds: std::ops::Range<usize>| {
                    let mut elapsed = Duration::ZERO;
                    let end = rounds.end;
                    for start in rounds.step_by(rounds_per_batch) {
                        elapsed += deliver_rounds(
                            networks,
                            peers,
                            inboxes,
                            &template,
                            start..(start + rounds_per_batch).min(end),
                            1,
                        )
                        .await;
                    }
                    elapsed
                };
                deliver_batches(0..WARMUP_ROUNDS).await;
                deliver_batches(WARMUP_ROUNDS..WARMUP_ROUNDS + timed_rounds).await
            })
            .await
            .expect("every posted frame must reach its authenticated subscriber")
        },
    )
    .await;
    let delivered = PEERS * (PEERS - 1) * timed_rounds;
    let bytes = delivered * PAYLOAD_BYTES;
    println!(
        "four_peer_tls_goodput messages={delivered} bytes={bytes} elapsed_ns={} rounds_per_batch={rounds_per_batch}",
        duration.as_nanos()
    );
}
