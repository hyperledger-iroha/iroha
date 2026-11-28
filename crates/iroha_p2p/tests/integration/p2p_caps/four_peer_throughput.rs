//! Opt-in end-to-end throughput measurement over six authenticated TCP/TLS connections.

use super::*;
use iroha_futures::supervisor::Supervisor;
use iroha_p2p::peer::message::PeerMessage;
use std::time::Instant;
use tokio::sync::mpsc;

const PEERS: usize = 4;
const PAYLOAD_BYTES: usize = 256 * 1024;
const WARMUP_ROUNDS: usize = 2;
const TIMED_ROUNDS: usize = 32;

/// Each round admits one message per directed link, then waits for all twelve
/// subscriber deliveries. This keeps the offered load within one credit window
/// per link and makes any loss, duplicate or misroute invalidate the sample.
async fn deliver_rounds(
    networks: &[NetworkHandle<BigMsg>],
    peers: &[Peer],
    inboxes: &mut [mpsc::Receiver<PeerMessage<BigMsg>>],
    template: &[u8],
    rounds: std::ops::Range<usize>,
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
    let started = Instant::now();
    for (round, posts) in rounds.zip(batches) {
        for (source, post) in posts {
            networks[source]
                .post_best_effort_recoverable(post)
                .expect("one frame per link must enter the network actor");
        }
        for (target, inbox) in inboxes.iter_mut().enumerate() {
            let mut seen = [false; PEERS];
            seen[target] = true;
            for _ in 1..PEERS {
                let msg = inbox.recv().await.expect("subscriber must remain online");
                let data = &msg.payload.data;
                assert_eq!(msg.payload.topic(), Topic::TxGossip);
                assert_eq!(data.len(), template.len());
                let tag =
                    usize::try_from(u64::from_le_bytes(data[..8].try_into().unwrap())).unwrap();
                let source = tag / PEERS % PEERS;
                assert_eq!(tag / (PEERS * PEERS), round);
                assert_eq!(tag % PEERS, target);
                assert!(!seen[source], "unexpected self-delivery or duplicate");
                assert_eq!(msg.peer.id(), peers[source].id());
                assert!(data[8..] == template[8..], "payload corruption");
                seen[source] = true;
            }
        }
    }
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual four-peer TLS throughput benchmark"]
async fn four_peer_tls_goodput() {
    let mut supervisor = Supervisor::new();
    let shutdown = supervisor.shutdown_signal();
    let chain = super::super::test_network_id("four-peer-tls-goodput");
    let mut networks = Vec::new();
    let mut peers = Vec::new();
    let mut inboxes = Vec::new();
    for _ in 0..PEERS {
        let key = super::super::random_node_key_pair();
        let addr = super::super::next_addr();
        peers.push(Peer::new(addr.clone(), key.public_key().clone()));
        let mut config = make_config(&addr, &addr, 1024 * 1024, 32_768);
        // Block sync sets the per-peer progress reserve. Fund the control
        // allowance and the protected safety frame before ordinary traffic.
        config.max_frame_bytes_block_sync = 2 * PAYLOAD_BYTES;
        config.max_frame_bytes_tx_gossip = 2 * PAYLOAD_BYTES;
        config.max_total_connections = NonZeroUsize::new(PEERS);
        config.idle_timeout = Duration::from_secs(60);
        let (network, child) = NetworkHandle::<BigMsg>::start(
            super::super::p2p_identity_keys(key),
            config,
            chain,
            None,
            None,
            shutdown.clone(),
        )
        .await
        .expect("authenticated network must start");
        supervisor.monitor(child);
        let (sender, inbox) = mpsc::channel(PEERS);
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
        network.update_peers_addresses(UpdatePeers(
            peers[index + 1..]
                .iter()
                .map(|peer| (peer.id().clone(), peer.address().clone()))
                .collect(),
        ));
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
    let template: Vec<_> = (0_u8..=u8::MAX).cycle().take(PAYLOAD_BYTES).collect();
    let duration = tokio::time::timeout(Duration::from_secs(180), async {
        deliver_rounds(&networks, &peers, &mut inboxes, &template, 0..WARMUP_ROUNDS).await;
        deliver_rounds(
            &networks,
            &peers,
            &mut inboxes,
            &template,
            WARMUP_ROUNDS..WARMUP_ROUNDS + TIMED_ROUNDS,
        )
        .await
    })
    .await
    .expect("every posted frame must reach its authenticated subscriber");
    let delivered = PEERS * (PEERS - 1) * TIMED_ROUNDS;
    let bytes = delivered * PAYLOAD_BYTES;
    shutdown.send();
    tokio::time::timeout(Duration::from_secs(30), joined)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    println!(
        "four_peer_tls_goodput messages={delivered} bytes={bytes} elapsed_ns={}",
        duration.as_nanos()
    );
}
