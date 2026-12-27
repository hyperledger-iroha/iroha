//! Integration tests for the peer-to-peer networking layer.
#![allow(unexpected_cfgs)]
use super::next_port;
use futures::{prelude::*, stream::FuturesUnordered, task::AtomicWaker};
use iroha_config::parameters::{
    actual::{Network as Config, RelayMode, SoranetHandshake as ActualSoranetHandshake},
    defaults::network::{DEFAULT_AEAD_FRAME_OVERHEAD_BYTES, TRUST_GOSSIP},
};
use iroha_crypto::KeyPair;
use iroha_data_model::prelude::NetworkId;
use iroha_futures::supervisor::ShutdownSignal;
use iroha_logger::{prelude::*, test_logger};
use iroha_model_base::peer::Peer;
use iroha_p2p::{NetworkHandle, network::message::*, peer::message::PeerMessage};
use iroha_primitives::addr::socket_addr;
use norito::codec::{Decode, Encode};
use std::{
    collections::HashSet,
    fmt::Debug,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use tokio::{
    sync::{Barrier, mpsc},
    time::Duration,
};
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_p2p::tests::integration::p2p::TestMessage")]
#[derive(Clone, Debug, Decode, Encode)]
struct TestMessage(String);
// Classify test payloads into a generic topic
impl iroha_p2p::network::message::ClassifyTopic for TestMessage {
    fn inbound_topic(payload: &[u8], flags: u8) -> Result<Option<Topic>, norito::core::Error> {
        norito::core::validate_header_flags(flags)?;
        if payload.is_empty() {
            return Err(norito::core::Error::LengthMismatch);
        }
        // The type has one fixed class and no variant discriminator. String
        // decoding remains the charged typed decoder's responsibility.
        Ok(Some(Topic::Other))
    }
    fn topic(&self) -> iroha_p2p::network::message::Topic {
        iroha_p2p::network::message::Topic::Other
    }
}
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_p2p::tests::integration::p2p::MultiTopic")]
#[derive(Clone, Debug, Decode, Encode)]
struct MultiTopic {
    chan: u8,
    payload: u32,
}
impl iroha_p2p::network::message::ClassifyTopic for MultiTopic {
    fn inbound_topic(payload: &[u8], flags: u8) -> Result<Option<Topic>, norito::core::Error> {
        fixed_fixture_topic::<Self>(payload, flags)
    }
    fn topic(&self) -> iroha_p2p::network::message::Topic {
        match self.chan {
            0 => iroha_p2p::network::message::Topic::TxGossip,
            1 => iroha_p2p::network::message::Topic::PeerGossip,
            2 => iroha_p2p::network::message::Topic::TrustGossip,
            _ => iroha_p2p::network::message::Topic::Other,
        }
    }
}
// These scalar fixtures have no dynamic fields. Their largest declared layout
// is two fixed scalars plus three u64 offsets; decoding stays bounded to 29 bytes.
fn fixed_fixture_topic<T>(payload: &[u8], flags: u8) -> Result<Option<Topic>, norito::core::Error>
where
    T: for<'a> norito::core::DecodeFromSlice<'a> + ClassifyTopic,
{
    norito::core::validate_header_flags(flags)?;
    if payload.len() > 29 {
        return Err(norito::core::Error::LengthMismatch);
    }
    let _flags = norito::core::DecodeFlagsGuard::enter(flags);
    let (value, consumed) = T::decode_from_slice(payload)?;
    if consumed != payload.len() {
        return Err(norito::core::Error::LengthMismatch);
    }
    Ok(Some(value.topic()))
}
macro_rules! impl_decode_from_slice_via_canonical {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl<'a> norito::core::DecodeFromSlice<'a> for $ty {
                fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
                    norito::core::decode_field_canonical::<Self>(bytes)
                }
            }
        )+
    };
}
impl_decode_from_slice_via_canonical!(TestMessage, MultiTopic, ConsensusMessage);
fn trust_config(
    addr: iroha_primitives::addr::SocketAddr,
    trust_gossip: bool,
    idle_timeout: Duration,
) -> Config {
    super::test_network_config(
        addr.clone(),
        addr,
        idle_timeout,
        default_soranet_handshake(),
        trust_gossip,
    )
}
/// This test creates a network and one peer. This peer connects back to our network, emulating some
/// distant peer. There is no need to create separate networks to check that messages are properly
/// sent and received using encryption and serialization/deserialization.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn network_create() {
    let delay = Duration::from_millis(200);
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    info!("Starting network tests...");
    let address = socket_addr!(127.0.0.1: {next_port()});
    let key_pair = super::random_node_key_pair();
    let public_key = key_pair.public_key().clone();
    let idle_timeout = Duration::from_secs(60);
    let chain_id = super::test_network_id("test_chain");
    let config = trust_config(address.clone(), TRUST_GOSSIP, idle_timeout);
    let started = NetworkHandle::start(
        super::p2p_identity_keys(key_pair),
        config,
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (network, _) = match started {
        Ok(ok) => ok,
        Err(e) => panic!("Failed network_create: cannot start network: {e:?}"),
    };
    tokio::time::sleep(delay).await;
    info!("Connecting to peer...");
    let peer1 = Peer::new(address.clone(), public_key.clone());
    update_topology_and_peers_addresses(&network, std::slice::from_ref(&peer1));
    tokio::time::sleep(delay).await;
    info!("Posting message...");
    network.post(Post {
        data: TestMessage("Some data to send to peer".to_owned()),
        peer_id: peer1.id().clone(),
        priority: Priority::Low,
    });
    tokio::time::sleep(delay).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn trust_gossip_opt_out_blocks_trust_frames() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let chain = super::test_network_id("trust_gate_opt_out");
    let addr_a = socket_addr!(127.0.0.1: {next_port()});
    let addr_b = socket_addr!(127.0.0.1: {next_port()});
    let kp_a = super::random_node_key_pair();
    let kp_b = super::random_node_key_pair();
    let started_a = NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_a.clone()),
        trust_config(addr_a.clone(), false, Duration::from_secs(60)),
        chain,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (mut net_a, _child_a) = match started_a {
        Ok(ok) => ok,
        Err(error) => panic!("network must start after TCP-bind preflight: {error:?}"),
    };
    let started_b = NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_b.clone()),
        trust_config(addr_b.clone(), true, Duration::from_secs(60)),
        chain,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (mut net_b, _child_b) = match started_b {
        Ok(ok) => ok,
        Err(error) => panic!("network must start after TCP-bind preflight: {error:?}"),
    };
    // Subscription queues a registration with the actor. Give it the whole
    // handshake to process that request before the first best-effort post.
    let (tx_a, mut rx_a) = mpsc::channel(8);
    let (tx_b, mut rx_b) = mpsc::channel(8);
    net_a
        .subscribe_to_peers_messages(tx_a)
        .expect("register subscriber");
    net_b
        .subscribe_to_peers_messages(tx_b)
        .expect("register subscriber");
    let peer_a = Peer::new(addr_a.clone(), kp_a.public_key().clone());
    let peer_b = Peer::new(addr_b.clone(), kp_b.public_key().clone());
    // Dial in one direction only (A -> B) to avoid flakiness from simultaneous connection
    // resolution dropping one of the sockets around the time we post the test message.
    net_a.update_topology(UpdateTopology(HashSet::from([peer_b.id().clone()])));
    net_a.update_peers_addresses(UpdatePeers(vec![(peer_b.id().clone(), addr_b.clone())]));
    // Still allow inbound from A, but do not provide A's address so B won't dial back.
    net_b.update_topology(UpdateTopology(HashSet::from([peer_a.id().clone()])));
    if tokio::time::timeout(Duration::from_millis(2500), async {
        let mut n = net_a
            .wait_online_peers_update(std::collections::HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = net_a
                .wait_online_peers_update(std::collections::HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .is_err()
    {
        panic!("authenticated fixture connection must complete before its deadline");
    }
    if tokio::time::timeout(Duration::from_millis(2500), async {
        let mut n = net_b
            .wait_online_peers_update(std::collections::HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = net_b
                .wait_online_peers_update(std::collections::HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .is_err()
    {
        panic!("authenticated fixture connection must complete before its deadline");
    }
    net_b.post(Post {
        data: MultiTopic {
            chan: 2,
            payload: 7,
        },
        peer_id: peer_a.id().clone(),
        priority: Priority::Low,
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(400), rx_a.recv())
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rx_a.try_recv().is_err());
    net_a.post(Post {
        data: MultiTopic {
            chan: 2,
            payload: 8,
        },
        peer_id: peer_b.id().clone(),
        priority: Priority::Low,
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(400), rx_b.recv())
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rx_b.try_recv().is_err());
    net_b.post(Post {
        data: MultiTopic {
            chan: 1,
            payload: 42,
        },
        peer_id: peer_a.id().clone(),
        priority: Priority::Low,
    });
    let msg_a = tokio::time::timeout(Duration::from_millis(2500), rx_a.recv())
        .await
        .expect("peer gossip delivery timed out")
        .expect("subscriber channel closed");
    assert_eq!(msg_a.payload.chan, 1);
    assert_eq!(msg_a.payload.payload, 42);
    net_a.post(Post {
        data: MultiTopic {
            chan: 1,
            payload: 43,
        },
        peer_id: peer_b.id().clone(),
        priority: Priority::Low,
    });
    let msg_b = tokio::time::timeout(Duration::from_millis(2500), rx_b.recv())
        .await
        .expect("peer gossip delivery timed out")
        .expect("subscriber channel closed");
    assert_eq!(msg_b.payload.chan, 1);
    assert_eq!(msg_b.payload.payload, 43);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trust_gossip_enabled_flows_through() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let chain = super::test_network_id("trust_gate_enabled");
    let addr_a = socket_addr!(127.0.0.1: {next_port()});
    let addr_b = socket_addr!(127.0.0.1: {next_port()});
    let kp_a = super::random_node_key_pair();
    let kp_b = super::random_node_key_pair();
    let started_a = NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_a.clone()),
        trust_config(addr_a.clone(), true, Duration::from_secs(60)),
        chain,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (mut net_a, _child_a) = match started_a {
        Ok(ok) => ok,
        Err(error) => panic!("network must start after TCP-bind preflight: {error:?}"),
    };
    let started_b = NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_b.clone()),
        trust_config(addr_b.clone(), true, Duration::from_secs(60)),
        chain,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (mut net_b, _child_b) = match started_b {
        Ok(ok) => ok,
        Err(error) => panic!("network must start after TCP-bind preflight: {error:?}"),
    };
    // Subscription queues a registration with the actor. Give it the whole
    // handshake to process that request before the first best-effort post.
    let (tx_b, mut rx_b) = mpsc::channel(4);
    net_b
        .subscribe_to_peers_messages(tx_b)
        .expect("register subscriber");
    let peer_a = Peer::new(addr_a.clone(), kp_a.public_key().clone());
    let peer_b = Peer::new(addr_b.clone(), kp_b.public_key().clone());
    // Dial in one direction only (A -> B) to avoid flakiness from simultaneous connection
    // resolution dropping one of the sockets around the time we post the test message.
    net_a.update_topology(UpdateTopology(HashSet::from([peer_b.id().clone()])));
    net_a.update_peers_addresses(UpdatePeers(vec![(peer_b.id().clone(), addr_b.clone())]));
    // Still allow inbound from A, but do not provide A's address so B won't dial back.
    net_b.update_topology(UpdateTopology(HashSet::from([peer_a.id().clone()])));
    if tokio::time::timeout(Duration::from_millis(2500), async {
        let mut n = net_a
            .wait_online_peers_update(std::collections::HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = net_a
                .wait_online_peers_update(std::collections::HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .is_err()
    {
        panic!("authenticated fixture connection must complete before its deadline");
    }
    if tokio::time::timeout(Duration::from_millis(2500), async {
        let mut n = net_b
            .wait_online_peers_update(std::collections::HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = net_b
                .wait_online_peers_update(std::collections::HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .is_err()
    {
        panic!("authenticated fixture connection must complete before its deadline");
    }
    net_a.post(Post {
        data: MultiTopic {
            chan: 2,
            payload: 99,
        },
        peer_id: peer_b.id().clone(),
        priority: Priority::Low,
    });
    let msg_b = tokio::time::timeout(Duration::from_millis(2500), rx_b.recv())
        .await
        .expect("trust gossip delivery timed out")
        .expect("subscriber channel closed");
    assert_eq!(msg_b.payload.chan, 2);
    assert_eq!(msg_b.payload.payload, 99);
}
#[derive(Clone, Debug)]
struct WaitForN(Arc<Inner>);
#[derive(Debug)]
struct Inner {
    counter: AtomicU32,
    n: u32,
    waker: AtomicWaker,
}
impl WaitForN {
    fn new(n: u32) -> Self {
        Self(Arc::new(Inner {
            counter: AtomicU32::new(0),
            n,
            waker: AtomicWaker::new(),
        }))
    }
    fn inc(&self) {
        self.0.counter.fetch_add(1, Ordering::Relaxed);
        self.0.waker.wake();
    }
    fn current(&self) -> u32 {
        self.0.counter.load(Ordering::Relaxed)
    }
}
impl Future for WaitForN {
    type Output = ();
    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        // Check if condition is already satisfied
        if self.0.counter.load(Ordering::Relaxed) >= self.0.n {
            return std::task::Poll::Ready(());
        }
        self.0.waker.register(cx.waker());
        if self.0.counter.load(Ordering::Relaxed) >= self.0.n {
            return std::task::Poll::Ready(());
        }
        std::task::Poll::Pending
    }
}
#[derive(Debug)]
pub struct TestActor {
    messages: WaitForN,
    receiver: mpsc::Receiver<PeerMessage<TestMessage>>,
}
impl TestActor {
    fn start(messages: WaitForN) -> mpsc::Sender<PeerMessage<TestMessage>> {
        let (sender, receiver) = mpsc::channel(10);
        let mut test_actor = Self { messages, receiver };
        tokio::task::spawn(async move {
            loop {
                tokio::select! {
                    Some(PeerMessage { peer, payload: msg, .. }) = test_actor.receiver.recv() => {
                        info!(?msg, "Actor received message from {peer}");
                        test_actor.messages.inc();
                    },
                    else => break,
                }
            }
        });
        sender
    }
}
/// This test creates two networks and one peer from the first network.
/// This peer connects to our second network, emulating some distant peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn two_networks() {
    // This is an event-driven bound, not a sleep. CI can run several CPU-heavy
    // integration binaries concurrently, so keep enough headroom for the
    // authenticated handshake and subscriber dispatch without relying on a
    // nextest retry to mask scheduler contention.
    let event_timeout = Duration::from_secs(10);
    let idle_timeout = Duration::from_secs(60);
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let key_pair1 = super::random_node_key_pair();
    let public_key1 = key_pair1.public_key().clone();
    let key_pair2 = super::random_node_key_pair().clone();
    let public_key2 = key_pair2.public_key().clone();
    let chain_id = super::test_network_id("test_chain");
    info!("Starting first network...");
    let address1 = socket_addr!(127.0.0.1: {next_port()});
    let config1 = Config {
        // `max_frame_bytes` is the encrypted ceiling, while topic caps are
        // plaintext. Reserve the fixed ChaCha20-Poly1305 nonce and tag.
        max_frame_bytes: 1_048_576 + DEFAULT_AEAD_FRAME_OVERHEAD_BYTES,
        ..trust_config(address1.clone(), TRUST_GOSSIP, idle_timeout)
    };
    let (mut network1, _) = NetworkHandle::start(
        super::p2p_identity_keys(key_pair1),
        config1,
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    .expect("start first network after TCP-bind preflight");
    info!("Starting second network...");
    let address2 = socket_addr!(127.0.0.1: {next_port()});
    let config2 = Config {
        // `max_frame_bytes` is the encrypted ceiling, while topic caps are
        // plaintext. Reserve the fixed ChaCha20-Poly1305 nonce and tag.
        max_frame_bytes: 1_048_576 + DEFAULT_AEAD_FRAME_OVERHEAD_BYTES,
        ..trust_config(address2.clone(), TRUST_GOSSIP, idle_timeout)
    };
    let (mut network2, _) = NetworkHandle::<TestMessage>::start(
        super::p2p_identity_keys(key_pair2),
        config2,
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    .expect("start second network after TCP-bind preflight");
    let mut messages2 = WaitForN::new(1);
    let actor2 = TestActor::start(messages2.clone());
    if let Err(sender) = network2.subscribe_to_peers_messages(actor2) {
        drop(sender);
        panic!("failed to subscribe actor2 to network2 messages");
    }
    info!("Connecting peers...");
    let peer1 = Peer::new(address1.clone(), public_key1);
    let peer2 = Peer::new(address2.clone(), public_key2);
    // Connect `network1` to `network2` (one direction only).
    //
    // Dialling both directions can create simultaneous connections and invoke the
    // connection-resolution policy, which may transiently drop a connection around the time we
    // post the test message, making the test flaky under parallel execution.
    update_topology_and_peers_addresses(&network1, std::slice::from_ref(&peer2));
    // Ensure `network2` will accept inbound from `network1` without causing it to dial back.
    network2.update_topology(UpdateTopology(HashSet::from([peer1.id().clone()])));
    tokio::time::timeout(event_timeout, async {
        let mut connections = network1
            .wait_online_peers_update(HashSet::len)
            .await
            .expect("online peers channel closed");
        while connections != 1 {
            connections = network1
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("Failed to get all connections");
    // Ensure `network2` has observed the inbound connection as well.
    tokio::time::timeout(event_timeout, async {
        let mut connections = network2
            .wait_online_peers_update(HashSet::len)
            .await
            .expect("online peers channel closed");
        while connections != 1 {
            connections = network2
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("Failed to get all connections");
    info!("Posting message...");
    network1.post(Post {
        data: TestMessage("Some data to send to peer".to_owned()),
        peer_id: peer2.id().clone(),
        priority: Priority::Low,
    });
    tokio::time::timeout(event_timeout, &mut messages2)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "Failed to get all messages in given time (received {} out of 1)",
                messages2.current()
            )
        });
    let connected_peers1 = network1.online_peers(HashSet::len);
    assert_eq!(connected_peers1, 1);
    let connected_peers2 = network2.online_peers(HashSet::len);
    assert_eq!(connected_peers2, 1);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[allow(clippy::too_many_lines)]
async fn update_peers_triggers_immediate_connect() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(60);
    let chain_id = super::test_network_id("test_chain");
    // Fixed but unused ports in this file; pick new ones unlikely to collide
    let address1 = socket_addr!(127.0.0.1: {next_port()});
    let address2 = socket_addr!(127.0.0.1: {next_port()});
    let key_pair1 = super::random_node_key_pair();
    let key_pair2 = super::random_node_key_pair();
    let started1 = NetworkHandle::<TestMessage>::start(
        super::p2p_identity_keys(key_pair1.clone()),
        trust_config(address1.clone(), TRUST_GOSSIP, idle_timeout),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (mut network1, _) = match started1 {
        Ok(ok) => ok,
        Err(e) => {
            panic!("Failed update_peers_triggers_immediate_connect: cannot start network1: {e:?}")
        }
    };
    let started2 = NetworkHandle::<TestMessage>::start(
        super::p2p_identity_keys(key_pair2.clone()),
        trust_config(address2.clone(), TRUST_GOSSIP, idle_timeout),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (network2, _) = match started2 {
        Ok(ok) => ok,
        Err(e) => {
            panic!("Failed update_peers_triggers_immediate_connect: cannot start network2: {e:?}")
        }
    };
    // Advertise only topology (no addresses yet), on both sides.
    let peer1 = Peer::new(address1.clone(), key_pair1.public_key().clone());
    let peer2 = Peer::new(address2.clone(), key_pair2.public_key().clone());
    network1.update_topology(UpdateTopology([peer2.id().clone()].into_iter().collect()));
    network2.update_topology(UpdateTopology([peer1.id().clone()].into_iter().collect()));
    // Now push addresses only for network1 and verify that connection is established
    // promptly (before the 1s periodic tick) due to immediate topology update on
    // UpdatePeers.
    network1.update_peers_addresses(UpdatePeers(vec![(peer2.id().clone(), address2.clone())]));
    tokio::time::timeout(Duration::from_millis(900), async {
        let mut n = network1
            .wait_online_peers_update(std::collections::HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = network1
                .wait_online_peers_update(std::collections::HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("expected immediate connect before periodic tick");
    assert_eq!(network1.online_peers(std::collections::HashSet::len), 1);
}
/// When multiple addresses are provided for the same peer id, the dialer should attempt them in
/// parallel so the reachable one wins quickly even if another is down or blackholed.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[allow(clippy::too_many_lines)]
async fn happy_eyeballs_parallel_dials() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(60);
    let chain_id = super::test_network_id("test_chain");
    // Listener (peer2)
    let address2 = socket_addr!(127.0.0.1: {next_port()});
    let key_pair2 = super::random_node_key_pair();
    let started2 = NetworkHandle::<TestMessage>::start(
        super::p2p_identity_keys(key_pair2.clone()),
        trust_config(address2.clone(), TRUST_GOSSIP, idle_timeout),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (network2, _) = match started2 {
        Ok(ok) => ok,
        Err(e) => panic!("Failed happy_eyeballs_parallel_dials: cannot start listener: {e:?}"),
    };
    // Dialer (network1)
    let address1 = socket_addr!(127.0.0.1: {next_port()});
    let key_pair1 = super::random_node_key_pair();
    let started1 = NetworkHandle::<TestMessage>::start(
        super::p2p_identity_keys(key_pair1.clone()),
        trust_config(address1.clone(), TRUST_GOSSIP, idle_timeout),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await;
    let (network1, _) = match started1 {
        Ok(ok) => ok,
        Err(e) => panic!("Failed happy_eyeballs_parallel_dials: cannot start dialer: {e:?}"),
    };
    // Admit the dialer without giving the listener an address to dial back.
    // Otherwise the dialer can briefly report success before the listener
    // rejects the connection as an untrusted observer.
    let peer1 = Peer::new(address1, key_pair1.public_key().clone());
    network2.update_topology(UpdateTopology(HashSet::from([peer1.id().clone()])));
    let peer2 = Peer::new(address2.clone(), key_pair2.public_key().clone());
    network1.update_topology(UpdateTopology([peer2.id().clone()].into_iter().collect()));
    let blackhole_listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(e) => {
            panic!("Failed happy_eyeballs_parallel_dials: cannot bind blackhole listener: {e:?}")
        }
    };
    let blackhole_port = blackhole_listener
        .local_addr()
        .expect("blackhole listener should have a local address")
        .port();
    let blackhole =
        iroha_primitives::addr::SocketAddr::Host(iroha_primitives::addr::SocketAddrHost {
            host: "127.0.0.1".into(),
            port: blackhole_port,
        });
    let blackhole_task = tokio::spawn(async move {
        let mut held_connections = Vec::new();
        while let Ok((stream, _)) = blackhole_listener.accept().await {
            held_connections.push(stream);
        }
    });
    // Provide two addresses: one TCP endpoint that accepts and never completes
    // the P2P handshake, and one correct endpoint. The blackhole address is a
    // host address so address preference schedules it before the IPv4 endpoint;
    // a serial dialer would wait for the stalled handshake path and time out.
    network1.update_peers_addresses(UpdatePeers(vec![
        (peer2.id().clone(), blackhole),
        (peer2.id().clone(), address2.clone()),
    ]));
    // Expect a quick connect well before the 5s dial timeout that would gate a
    // serial implementation.
    tokio::time::timeout(Duration::from_secs(2), async {
        for (network, expected) in [(&network1, peer2.id()), (&network2, peer1.id())] {
            network
                .online_peers_receiver()
                .wait_for(|peers| peers.iter().any(|peer| peer.id() == expected))
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("expected fast connect despite a stalled alternative address");
    blackhole_task.abort();
    assert_eq!(network1.online_peers(std::collections::HashSet::len), 1);
    assert_eq!(network2.online_peers(std::collections::HashSet::len), 1);
}
/// Ensure low-priority per-topic substreams avoid starvation of one topic by another.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn low_topics_do_not_starve_each_other() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(30);
    let chain_id = super::test_network_id("test_chain");
    // Start receiver network (B)
    let addr_b = socket_addr!(127.0.0.1: {next_port()});
    let kp_b = super::random_node_key_pair();
    let (net_b, _child_b) = match NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_b.clone()),
        Config {
            happy_eyeballs_stagger: Duration::from_millis(50),
            p2p_queue_cap_high: NonZeroUsize::new(1024).unwrap(),
            p2p_queue_cap_low: NonZeroUsize::new(1024).unwrap(),
            p2p_post_queue_cap: NonZeroUsize::new(1024).unwrap(),
            ..trust_config(addr_b.clone(), TRUST_GOSSIP, idle_timeout)
        },
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed low_topics_do_not_starve_each_other (receiver): {e:?}"),
    };
    // Start sender network (A)
    let addr_a = socket_addr!(127.0.0.1: {next_port()});
    let kp_a = super::random_node_key_pair();
    let (mut net_a, _child_a) = match NetworkHandle::<MultiTopic>::start(
        super::p2p_identity_keys(kp_a.clone()),
        Config {
            happy_eyeballs_stagger: Duration::from_millis(50),
            p2p_queue_cap_high: NonZeroUsize::new(1024).unwrap(),
            p2p_queue_cap_low: NonZeroUsize::new(1024).unwrap(),
            p2p_post_queue_cap: NonZeroUsize::new(1024).unwrap(),
            ..trust_config(addr_a.clone(), TRUST_GOSSIP, idle_timeout)
        },
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed low_topics_do_not_starve_each_other (sender): {e:?}"),
    };
    // The subscriber drains after posting the burst. Give every best-effort
    // delivery a slot so subscriber overflow cannot hide transport fairness.
    let flood_count = 500_u32;
    let (tx, mut rx) = mpsc::channel(usize::try_from(flood_count).unwrap() + 1);
    if let Err(sender) = net_b.subscribe_to_peers_messages(tx) {
        drop(sender);
        panic!("failed to subscribe net_b");
    }
    // Allow B to accept inbound connections from A
    let peer_a = Peer::new(addr_a.clone(), kp_a.public_key().clone());
    net_b.update_topology(UpdateTopology([peer_a.id().clone()].into_iter().collect()));
    // Connect A -> B
    let peer_b = Peer::new(addr_b.clone(), kp_b.public_key().clone());
    net_a.update_topology(UpdateTopology([peer_b.id().clone()].into_iter().collect()));
    net_a.update_peers_addresses(UpdatePeers(vec![(peer_b.id().clone(), addr_b.clone())]));
    // Wait until connected
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut n = net_a
            .wait_online_peers_update(HashSet::len)
            .await
            .expect("online peers channel closed");
        while n < 1 {
            n = net_a
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("sender failed to connect to receiver");
    // Flood topic 0 (TxGossip) and inject a single message on topic 1 (PeerGossip)
    for i in 0..flood_count {
        net_a.post(Post {
            data: MultiTopic {
                chan: 0,
                payload: i,
            },
            peer_id: peer_b.id().clone(),
            priority: Priority::Low,
        });
        if i == 10 {
            net_a.post(Post {
                data: MultiTopic {
                    chan: 1,
                    payload: 42,
                },
                peer_id: peer_b.id().clone(),
                priority: Priority::Low,
            });
        }
    }
    // Expect to receive the topic=1 message without starvation
    let found = tokio::time::timeout(Duration::from_secs(3), async move {
        while let Some(PeerMessage {
            peer: _from,
            payload: msg,
            ..
        }) = rx.recv().await
        {
            if matches!(msg.chan, 1) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(
        found,
        "topic 1 message should not starve behind topic 0 flood"
    );
}
/// Ensure relay hub forwards consensus traffic between spokes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn relay_hub_routes_consensus_between_spokes() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(30);
    let chain_id = super::test_network_id("test_chain");
    let hub_addr = socket_addr!(127.0.0.1: {next_port()});
    let spoke1_addr = socket_addr!(127.0.0.1: {next_port()});
    let spoke2_addr = socket_addr!(127.0.0.1: {next_port()});
    let hub_kp = super::random_node_key_pair();
    let spoke1_kp = super::random_node_key_pair();
    let spoke2_kp = super::random_node_key_pair();
    let hub_peer = Peer::new(hub_addr.clone(), hub_kp.public_key().clone());
    let spoke1_peer = Peer::new(spoke1_addr.clone(), spoke1_kp.public_key().clone());
    let spoke2_peer = Peer::new(spoke2_addr.clone(), spoke2_kp.public_key().clone());
    let make_config =
        |address: iroha_primitives::addr::SocketAddr,
         relay_mode: RelayMode,
         relay_hub_addresses: Vec<iroha_primitives::addr::SocketAddr>| {
            Config {
                relay_mode,
                relay_hub_addresses,
                happy_eyeballs_stagger: Duration::from_millis(50),
                p2p_queue_cap_high: NonZeroUsize::new(4096).unwrap(),
                p2p_queue_cap_low: NonZeroUsize::new(4096).unwrap(),
                p2p_post_queue_cap: NonZeroUsize::new(2048).unwrap(),
                ..trust_config(address.clone(), TRUST_GOSSIP, idle_timeout)
            }
        };
    let (mut hub_net, _hub_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(hub_kp.clone()),
        make_config(hub_addr.clone(), RelayMode::Hub, Vec::new()),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed relay_hub_routes_consensus_between_spokes (hub): {e:?}"),
    };
    let (mut spoke1_net, _spoke1_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(spoke1_kp.clone()),
        make_config(
            spoke1_addr.clone(),
            RelayMode::Spoke,
            vec![hub_addr.clone()],
        ),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed relay_hub_routes_consensus_between_spokes (spoke1): {e:?}"),
    };
    let (mut spoke2_net, _spoke2_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(spoke2_kp.clone()),
        make_config(
            spoke2_addr.clone(),
            RelayMode::Spoke,
            vec![hub_addr.clone()],
        ),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed relay_hub_routes_consensus_between_spokes (spoke2): {e:?}"),
    };
    let (spoke2_tx, mut spoke2_rx) = mpsc::channel(4);
    if let Err(sender) = spoke2_net.subscribe_to_peers_messages(spoke2_tx) {
        drop(sender);
        panic!("failed to subscribe spoke2 to messages");
    }
    // Spokes prove hub authority through their configured outbound dial.
    // Authorize both at the hub without starting a competing reverse dial.
    hub_net.update_topology(UpdateTopology(HashSet::from([
        spoke1_peer.id().clone(),
        spoke2_peer.id().clone(),
    ])));
    // The remote end peer is authorized; only the hub has a dial address.
    spoke1_net.update_topology(UpdateTopology(HashSet::from([
        hub_peer.id().clone(),
        spoke2_peer.id().clone(),
    ])));
    spoke1_net.update_peers_addresses(UpdatePeers(vec![(
        hub_peer.id().clone(),
        hub_peer.address().clone(),
    )]));
    // The remote end peer is authorized; only the hub has a dial address.
    spoke2_net.update_topology(UpdateTopology(HashSet::from([
        hub_peer.id().clone(),
        spoke1_peer.id().clone(),
    ])));
    spoke2_net.update_peers_addresses(UpdatePeers(vec![(
        hub_peer.id().clone(),
        hub_peer.address().clone(),
    )]));
    tokio::time::timeout(Duration::from_secs(5), async {
        while hub_net.online_peers(HashSet::len) < 2 {
            hub_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    tokio::time::timeout(Duration::from_secs(5), async {
        while spoke1_net.online_peers(HashSet::len) < 1 {
            spoke1_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    tokio::time::timeout(Duration::from_secs(5), async {
        while spoke2_net.online_peers(HashSet::len) < 1 {
            spoke2_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    // Give relay hub selection and subscriber wiring a moment to settle under parallel test load.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let payload = ConsensusMessage(7);
    spoke1_net
        .post_recoverable(
            Post {
                data: payload.clone(),
                peer_id: spoke2_peer.id().clone(),
                priority: Priority::High,
            },
            None,
        )
        .expect("admit exact authorized relay consensus owner");
    let received = tokio::time::timeout(Duration::from_secs(10), spoke2_rx.recv())
        .await
        .expect("spoke2 should receive consensus via hub")
        .expect("message channel closed");
    assert_eq!(received.peer.id(), spoke1_peer.id());
    assert_eq!(received.payload.0, payload.0);
}
/// Ensure relay hub can route consensus traffic between a spoke and an assist node.
///
/// This models mixed deployments where only constrained peers run as spokes, while
/// validators/observers use `Assist` to reach them without forcing the entire
/// network onto a relay-only topology.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn relay_hub_routes_consensus_between_spoke_and_assist() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(30);
    let chain_id = super::test_network_id("test_chain");
    let hub_addr = socket_addr!(127.0.0.1: {next_port()});
    let spoke_addr = socket_addr!(127.0.0.1: {next_port()});
    let assist_addr = socket_addr!(127.0.0.1: {next_port()});
    let hub_kp = super::random_node_key_pair();
    let spoke_kp = super::random_node_key_pair();
    let assist_kp = super::random_node_key_pair();
    let hub_peer = Peer::new(hub_addr.clone(), hub_kp.public_key().clone());
    let spoke_peer = Peer::new(spoke_addr.clone(), spoke_kp.public_key().clone());
    let assist_peer = Peer::new(assist_addr.clone(), assist_kp.public_key().clone());
    let make_config =
        |address: iroha_primitives::addr::SocketAddr,
         relay_mode: RelayMode,
         relay_hub_addresses: Vec<iroha_primitives::addr::SocketAddr>| {
            Config {
                relay_mode,
                relay_hub_addresses,
                happy_eyeballs_stagger: Duration::from_millis(50),
                p2p_queue_cap_high: NonZeroUsize::new(4096).unwrap(),
                p2p_queue_cap_low: NonZeroUsize::new(4096).unwrap(),
                p2p_post_queue_cap: NonZeroUsize::new(2048).unwrap(),
                ..trust_config(address.clone(), TRUST_GOSSIP, idle_timeout)
            }
        };
    let (mut hub_net, _hub_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(hub_kp.clone()),
        make_config(hub_addr.clone(), RelayMode::Hub, Vec::new()),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => panic!("Failed relay_hub_routes_consensus_between_spoke_and_assist (hub): {e:?}"),
    };
    let (mut spoke_net, _spoke_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(spoke_kp.clone()),
        make_config(spoke_addr.clone(), RelayMode::Spoke, vec![hub_addr.clone()]),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => {
            panic!("Failed relay_hub_routes_consensus_between_spoke_and_assist (spoke): {e:?}")
        }
    };
    let (mut assist_net, _assist_child) = match NetworkHandle::<ConsensusMessage>::start(
        super::p2p_identity_keys(assist_kp.clone()),
        make_config(
            assist_addr.clone(),
            RelayMode::Assist,
            vec![hub_addr.clone()],
        ),
        chain_id,
        None,
        None,
        ShutdownSignal::new(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => {
            panic!("Failed relay_hub_routes_consensus_between_spoke_and_assist (assist): {e:?}")
        }
    };
    let (spoke_tx, mut spoke_rx) = mpsc::channel(4);
    if let Err(sender) = spoke_net.subscribe_to_peers_messages(spoke_tx) {
        drop(sender);
        panic!("failed to subscribe spoke to messages");
    }
    let (assist_tx, mut assist_rx) = mpsc::channel(4);
    if let Err(sender) = assist_net.subscribe_to_peers_messages(assist_tx) {
        drop(sender);
        panic!("failed to subscribe assist to messages");
    }
    // Spokes prove hub authority through their configured outbound dial.
    // Authorize both at the hub without starting a competing reverse dial.
    hub_net.update_topology(UpdateTopology(HashSet::from([
        spoke_peer.id().clone(),
        assist_peer.id().clone(),
    ])));
    // The remote end peer is authorized; only the hub has a dial address.
    spoke_net.update_topology(UpdateTopology(HashSet::from([
        hub_peer.id().clone(),
        assist_peer.id().clone(),
    ])));
    spoke_net.update_peers_addresses(UpdatePeers(vec![(
        hub_peer.id().clone(),
        hub_peer.address().clone(),
    )]));
    // The remote end peer is authorized; only the hub has a dial address.
    assist_net.update_topology(UpdateTopology(HashSet::from([
        hub_peer.id().clone(),
        spoke_peer.id().clone(),
    ])));
    assist_net.update_peers_addresses(UpdatePeers(vec![(
        hub_peer.id().clone(),
        hub_peer.address().clone(),
    )]));
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub_net.online_peers(HashSet::len) < 2 {
            hub_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    tokio::time::timeout(Duration::from_secs(10), async {
        while spoke_net.online_peers(HashSet::len) < 1 {
            spoke_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    tokio::time::timeout(Duration::from_secs(10), async {
        while assist_net.online_peers(HashSet::len) < 1 {
            assist_net
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("connection deadline exceeded");
    // Give relay hub selection and subscriber wiring a moment to settle under parallel test load.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let payload_a = ConsensusMessage(11);
    assist_net
        .post_recoverable(
            Post {
                data: payload_a.clone(),
                peer_id: spoke_peer.id().clone(),
                priority: Priority::High,
            },
            None,
        )
        .expect("admit exact authorized relay consensus owner");
    let received = tokio::time::timeout(Duration::from_secs(20), spoke_rx.recv())
        .await
        .expect("spoke should receive consensus via hub")
        .expect("message channel closed");
    assert_eq!(received.peer.id(), assist_peer.id());
    assert_eq!(received.payload.0, payload_a.0);
    let payload_b = ConsensusMessage(12);
    spoke_net
        .post_recoverable(
            Post {
                data: payload_b.clone(),
                peer_id: assist_peer.id().clone(),
                priority: Priority::High,
            },
            None,
        )
        .expect("admit exact authorized relay consensus owner");
    let received = tokio::time::timeout(Duration::from_secs(20), assist_rx.recv())
        .await
        .expect("assist should receive consensus via hub")
        .expect("message channel closed");
    assert_eq!(received.peer.id(), spoke_peer.id());
    assert_eq!(received.payload.0, payload_b.0);
}
#[allow(dead_code)]
async fn multiple_networks() {
    setup_logger();
    info!("Starting...");
    let mut peers = Vec::new();
    let mut key_pairs = Vec::new();
    for _ in 0_u16..10_u16 {
        let address = socket_addr!(127.0.0.1: {next_port()});
        let key_pair = super::random_node_key_pair();
        let public_key = key_pair.public_key().clone();
        peers.push(Peer::new(address, public_key));
        key_pairs.push(key_pair);
    }
    let mut networks = Vec::new();
    let mut peer_ids = Vec::new();
    let expected_msgs = (peers.len() * (peers.len() - 1))
        .try_into()
        .expect("Failed to convert to u32");
    let mut msgs = WaitForN::new(expected_msgs);
    let barrier = Arc::new(Barrier::new(peers.len()));
    let chain_id = super::test_network_id("test_chain");
    peers
        .iter()
        .zip(key_pairs)
        .map(|(peer, key_pair)| {
            start_network(
                peer.clone(),
                key_pair,
                peers.clone(),
                msgs.clone(),
                Arc::clone(&barrier),
                chain_id,
                ShutdownSignal::new(),
            )
        })
        .collect::<FuturesUnordered<_>>()
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .for_each(|(peer_id, handle)| {
            networks.push(handle);
            peer_ids.push(peer_id);
        });
    info!("Sending posts...");
    for network in &networks {
        for id in &peer_ids {
            let post = Post {
                data: TestMessage(String::from("Some data to send to peer")),
                peer_id: id.id().clone(),
                priority: Priority::Low,
            };
            network.post(post);
        }
    }
    info!("Posts sent");
    let timeout = Duration::from_millis(10_000);
    tokio::time::timeout(timeout, &mut msgs)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "Failed to get all messages in given time {}ms (received {} out of {})",
                timeout.as_millis(),
                msgs.current(),
                expected_msgs,
            )
        });
}
#[allow(dead_code, clippy::too_many_lines)]
async fn start_network(
    peer: Peer,
    key_pair: KeyPair,
    peers: Vec<Peer>,
    messages: WaitForN,
    barrier: Arc<Barrier>,
    chain_id: NetworkId,
    shutdown_signal: ShutdownSignal,
) -> (Peer, NetworkHandle<TestMessage>) {
    info!(peer_addr = %peer.address(), "Starting network");
    // This actor will get the messages from other peers and increment the counter
    let actor = TestActor::start(messages);
    let address = peer.address().clone();
    let idle_timeout = Duration::from_secs(60);
    let config = trust_config(address.clone(), TRUST_GOSSIP, idle_timeout);
    let (mut network, _) = NetworkHandle::start(
        super::p2p_identity_keys(key_pair),
        config,
        chain_id,
        None,
        None,
        shutdown_signal,
    )
    .await
    .unwrap();
    if let Err(sender) = network.subscribe_to_peers_messages(actor) {
        drop(sender);
        panic!("failed to subscribe actor to network messages");
    }
    let _ = barrier.wait().await;
    let peers = peers.into_iter().filter(|p| p != &peer).collect::<Vec<_>>();
    let conn_count = peers.len();
    update_topology_and_peers_addresses(&network, &peers);
    let _ = barrier.wait().await;
    tokio::time::timeout(Duration::from_millis(10_000), async {
        let mut connections = network
            .wait_online_peers_update(HashSet::len)
            .await
            .expect("online peers channel closed");
        while conn_count != connections {
            info!(peer_addr = %peer.address(), %connections);
            connections = network
                .wait_online_peers_update(HashSet::len)
                .await
                .expect("online peers channel closed");
        }
    })
    .await
    .expect("Failed to get all connections");
    // This is needed to ensure that all peers are connected to each other.
    // The problem is that both peers establish connection (in each pair of peers),
    // and one of connections is dropped based on disambiguator rule.
    // So the check above (`conn_count != connections`) doesn't work,
    // since peer can establish connection but then it will be dropped.
    tokio::time::sleep(Duration::from_secs(10)).await;
    info!(peer_addr = %peer.address(), %conn_count, "Got all connections!");
    (peer, network)
}
fn update_topology_and_peers_addresses<T>(network: &NetworkHandle<T>, peers: &[Peer])
where
    T: iroha_p2p::boilerplate::Pload + iroha_p2p::network::message::ClassifyTopic + Sync,
{
    let topology = peers.iter().map(|peer| peer.id().clone()).collect();
    network.update_topology(UpdateTopology(topology));
    let addresses = peers
        .iter()
        .map(|peer| (peer.id().clone(), peer.address().clone()))
        .collect();
    network.update_peers_addresses(UpdatePeers(addresses));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tls_inbound_listener_smoke() {
    const PEER_COUNT: usize = 4;
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let idle_timeout = Duration::from_secs(30);
    let chain_id = super::test_network_id("test_chain");
    let mut networks = Vec::with_capacity(PEER_COUNT);
    let mut peers = Vec::with_capacity(PEER_COUNT);
    let mut children = Vec::with_capacity(PEER_COUNT);
    for _ in 0..PEER_COUNT {
        let address = super::next_addr();
        let key_pair = super::random_node_key_pair();
        let peer = Peer::new(address.clone(), key_pair.public_key().clone());
        let config = Config {
            happy_eyeballs_stagger: Duration::from_millis(50),
            p2p_queue_cap_high: NonZeroUsize::new(1024).unwrap(),
            p2p_queue_cap_low: NonZeroUsize::new(4096).unwrap(),
            p2p_post_queue_cap: NonZeroUsize::new(256).unwrap(),
            ..super::test_network_config(
                address.clone(),
                address,
                idle_timeout,
                default_soranet_handshake(),
                TRUST_GOSSIP,
            )
        };
        let (network, child) = match NetworkHandle::<TestMessage>::start(
            super::p2p_identity_keys(key_pair),
            config,
            chain_id,
            None,
            None,
            ShutdownSignal::new(),
        )
        .await
        {
            Ok(started) => started,
            Err(error) => panic!("Failed tls_inbound_listener_smoke: cannot start peer: {error:?}"),
        };
        peers.push(peer);
        networks.push(network);
        children.push(child);
    }
    for (index, network) in networks.iter().enumerate() {
        let topology = peers
            .iter()
            .enumerate()
            .filter(|(peer_index, _)| *peer_index != index)
            .map(|(_, peer)| peer.id().clone())
            .collect();
        network.update_topology(UpdateTopology(topology));
        let outbound_addresses = peers
            .iter()
            .enumerate()
            .filter(|(peer_index, _)| *peer_index > index)
            .map(|(_, peer)| (peer.id().clone(), peer.address().clone()))
            .collect();
        network.update_peers_addresses(UpdatePeers(outbound_addresses));
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if networks
                .iter()
                .all(|network| network.online_peers(HashSet::len) == PEER_COUNT - 1)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("all four peers must establish mandatory TLS sessions");
    drop(children);
}
include!("p2p_test_primitives.rs");

/// One fully supervised transport fixture; this is not a consensus or settlement run.
struct ArbitrationNode {
    network: NetworkHandle<ConsensusMessage>,
    shutdown: ShutdownSignal,
    joined: tokio::task::JoinHandle<iroha_futures::supervisor::Result<()>>,
    inbox: mpsc::Receiver<PeerMessage<ConsensusMessage>>,
}
async fn arbitration_node(key: KeyPair, peer: &Peer, chain: NetworkId) -> ArbitrationNode {
    let mut supervisor = iroha_futures::supervisor::Supervisor::new();
    let shutdown = supervisor.shutdown_signal();
    let (network, child) = NetworkHandle::start(
        super::p2p_identity_keys(key),
        trust_config(
            peer.address().clone(),
            TRUST_GOSSIP,
            Duration::from_secs(60),
        ),
        chain,
        None,
        None,
        shutdown.clone(),
    )
    .await
    .expect("four-peer fixture must pass actual startup admission");
    supervisor.monitor(child);
    let joined = tokio::spawn(supervisor.start());
    let (sender, inbox) = mpsc::channel(4);
    network
        .subscribe_to_peers_messages(sender)
        .expect("bounded fixture subscriber");
    ArbitrationNode {
        network,
        shutdown,
        joined,
        inbox,
    }
}
async fn arbitration_mesh_online(nodes: &mut [Option<ArbitrationNode>]) {
    tokio::time::timeout(Duration::from_secs(20), async {
        for node in nodes.iter_mut() {
            let node = node.as_mut().unwrap();
            while node.network.online_peers(HashSet::len) != 3 {
                node.network
                    .wait_online_peers_update(HashSet::len)
                    .await
                    .expect("online owner remains open");
            }
        }
    })
    .await
    .expect("all four bidirectionally dialling identities must connect");
}

/// Four authorized transport identities deliberately retain the ordinary eager
/// dial policy, including identities outside a validator dial roster. The unit
/// duplex control fixes the precise crossing schedule; this exercises shipping
/// TLS identity, central admission, geometry, dispatch and graceful restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn four_peer_crossed_dials_and_restart_progress_with_old_delivered_owner() {
    setup_logger();
    if super::skip_if_no_tcp_bind() {
        return;
    }
    let chain = super::test_network_id("four peer central reader arbitration");
    let keys: Vec<_> = (0..4).map(|_| super::random_node_key_pair()).collect();
    let peers: Vec<_> = keys
        .iter()
        .map(|key| {
            Peer::new(
                socket_addr!(127.0.0.1: {next_port()}),
                key.public_key().clone(),
            )
        })
        .collect();
    let mut nodes = Vec::new();
    for (key, peer) in keys.iter().zip(&peers) {
        nodes.push(Some(arbitration_node(key.clone(), peer, chain).await));
    }
    // Every endpoint receives the full authorized transport address set before
    // any test waits for a connection. No one-way fixture suppresses crossings.
    for (index, node) in nodes.iter().enumerate() {
        let others: Vec<_> = peers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, p)| p.clone())
            .collect();
        update_topology_and_peers_addresses(&node.as_ref().unwrap().network, &others);
    }
    let mut retained = None;
    for round in 0_u32..2 {
        arbitration_mesh_online(&mut nodes).await;
        for (source, node) in nodes.iter().enumerate() {
            let target = (source + 1) % 4;
            node.as_ref()
                .unwrap()
                .network
                .post_recoverable(
                    Post {
                        data: ConsensusMessage(round * 4 + u32::try_from(source).unwrap()),
                        peer_id: peers[target].id().clone(),
                        priority: Priority::High,
                    },
                    None,
                )
                .expect("one exact retained consensus post per sender");
        }
        for (target, node) in nodes.iter_mut().enumerate() {
            let source = (target + 3) % 4;
            let message =
                tokio::time::timeout(Duration::from_secs(20), node.as_mut().unwrap().inbox.recv())
                    .await
                    .expect("exact ring delivery must progress")
                    .expect("subscriber remains open");
            assert_eq!(message.peer.id(), peers[source].id());
            assert_eq!(
                message.payload.0,
                round * 4 + u32::try_from(source).unwrap()
            );
            if round == 0 && target == 1 {
                retained = Some(message);
            }
        }
        if round == 0 {
            // Retain a real message from source 0 at peer 1 while source 0
            // shuts down and reconnects with the same authenticated identity.
            let old = nodes[0].take().unwrap();
            old.shutdown.send();
            tokio::time::timeout(Duration::from_secs(20), old.joined)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            drop((old.network, old.inbox));
            let replacement = arbitration_node(keys[0].clone(), &peers[0], chain).await;
            update_topology_and_peers_addresses(&replacement.network, &peers[1..]);
            nodes[0] = Some(replacement);
        }
    }
    drop(retained);
    for node in nodes.iter().flatten() {
        node.shutdown.send();
    }
    for node in nodes.into_iter().flatten() {
        tokio::time::timeout(Duration::from_secs(20), node.joined)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
