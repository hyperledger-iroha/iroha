//! The node's relay of inbound P2P traffic other than consensus: transaction, peer and trust
//! gossip, streaming control and network time.
//!
//! Sumeragi frames reach the consensus driver on their own route
//! (`iroha_core::sumeragi::node::start_on_network`); Torii proxy, Connect and health frames have
//! dedicated subscribers. Each semantic class has its own subscriber and task, so a flood in one
//! class never delays another; low-priority gossip is rate limited per authenticated peer.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use iroha_core::{
    IrohaNetwork, NetworkMessage,
    gossiper::TransactionGossiperHandle,
    peers_gossiper::PeersGossiperHandle,
    retained_gossip::RetainedGossip,
    streaming::StreamingHandle,
    sumeragi::{finality::outbound::service as outbound, pq_beacon::live},
};
use iroha_futures::supervisor::ShutdownSignal;
use iroha_model_base::peer::{Peer, PeerId};
use iroha_p2p::{
    TransportAdmissionClass,
    network::{SubscriberFilter, message::Topic},
    peer::message::{PeerMessage, PeerMessageRetentionGuard},
};
use tokio::sync::{mpsc, oneshot};

/// Bound of the single peer/trust subscriber of the read-only emergency runtime.
const EMERGENCY_FAST_SUBSCRIBER_CAP: usize = 32;
/// Pause before a refused or closed subscription is registered again.
const RESUBSCRIBE_DELAY: Duration = Duration::from_millis(50);

/// The relay's inputs.
pub struct NetworkRelay {
    pub(crate) state: Arc<iroha_core::state::State>,
    pub(crate) pq_beacon: Option<live::Sender>,
    pub(crate) xmss: Option<iroha_core::sumeragi::finality::xmss::Sender>,
    pub(crate) sccp_shares: Option<outbound::Sender>,
    pub(crate) local_peer: PeerId,
    pub(crate) da_relay_period: Duration,
    pub(crate) tx_gossiper: TransactionGossiperHandle,
    pub(crate) peers_gossiper: PeersGossiperHandle,
    pub(crate) network: IrohaNetwork,
    pub(crate) streaming: StreamingHandle,
    pub(crate) low_priority_ingress: LowPriorityIngressLimiter,
    /// Emergency Fast startup: only peer and trust gossip, nothing that admits or persists.
    pub(crate) emergency_fast: bool,
}

type IncomingDa = (Arc<Vec<u8>>, PeerMessageRetentionGuard);

struct Shared {
    da_inbox: Option<mpsc::Sender<IncomingDa>>,
    pq_beacon: Option<live::Sender>,
    xmss: Option<iroha_core::sumeragi::finality::xmss::Sender>,
    sccp_shares: Option<outbound::Sender>,
    managed_launch: bool,
    tx_gossiper: TransactionGossiperHandle,
    peers_gossiper: PeersGossiperHandle,
    network: IrohaNetwork,
    streaming: StreamingHandle,
    low_priority_ingress: Mutex<LowPriorityIngressLimiter>,
    emergency_fast: bool,
    torii_started: AtomicBool,
}

impl NetworkRelay {
    /// Register one low-priority FIFO early if a beacon or managed startup
    /// needs peer traffic. Open the other routes when Torii signals readiness.
    pub(crate) fn commission(
        self,
        managed_launch: bool,
        shutdown_signal: ShutdownSignal,
    ) -> (oneshot::Sender<()>, impl Future<Output = ()> + Send) {
        let startup = match (
            self.emergency_fast,
            managed_launch || self.pq_beacon.is_some(),
        ) {
            (true, _) => RelayStartup::EmergencyFast,
            (false, true) => RelayStartup::EarlyLow,
            (false, false) => RelayStartup::Ordinary,
        };
        let da = (!self.emergency_fast).then(|| mpsc::channel::<IncomingDa>(1));
        let (da_inbox, da_work) = match da {
            Some((sender, receiver)) => (Some(sender), Some(receiver)),
            None => (None, None),
        };
        let shared = Arc::new(Shared {
            da_inbox,
            pq_beacon: self.pq_beacon,
            xmss: self.xmss,
            sccp_shares: self.sccp_shares,
            managed_launch,
            tx_gossiper: self.tx_gossiper,
            peers_gossiper: self.peers_gossiper,
            network: self.network,
            streaming: self.streaming,
            low_priority_ingress: Mutex::new(self.low_priority_ingress),
            emergency_fast: self.emergency_fast,
            torii_started: AtomicBool::new(false),
        });
        let base = shared.network.subscriber_queue_cap().get().max(2);
        let early = early_subscription(startup, base).map(|(filter, capacity)| {
            let receiver = subscribe(&shared, &filter, capacity);
            (filter, capacity, receiver)
        });
        let (started, ready) = oneshot::channel();
        let task = async move {
            let mut tasks = tokio::task::JoinSet::new();
            if let Some((filter, capacity, receiver)) = early {
                tasks.spawn(subscribe_and_relay(
                    Arc::clone(&shared),
                    filter,
                    capacity,
                    receiver,
                ));
            }
            let open = tokio::select! {
                biased;
                () = shutdown_signal.receive() => false,
                result = ready => result.is_ok(),
            };
            if open {
                shared.torii_started.store(true, Ordering::Release);
                if let Some(receiver) = da_work {
                    tasks.spawn(run_da_relay(
                        self.state,
                        self.local_peer,
                        shared.network.clone(),
                        self.da_relay_period,
                        receiver,
                    ));
                }
                for (filter, capacity) in subscriptions_after_torii(startup, base) {
                    let receiver = subscribe(&shared, &filter, capacity);
                    tasks.spawn(subscribe_and_relay(
                        Arc::clone(&shared),
                        filter,
                        capacity,
                        receiver,
                    ));
                }
                shutdown_signal.receive().await;
            }
            tasks.shutdown().await;
        };
        (started, task)
    }
}

/// One physical worker and one waiting frame. Dropped or refused attempts are retried by the
/// originating durable queue on its periodic pass until the pair is committed.
async fn run_da_relay(
    state: Arc<iroha_core::state::State>,
    local: PeerId,
    network: IrohaNetwork,
    period: Duration,
    mut incoming: mpsc::Receiver<IncomingDa>,
) {
    let mut timer = tokio::time::interval(period);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut cursor = 0;
    loop {
        tokio::select! {
            _ = timer.tick() => {
                tokio::task::block_in_place(|| {
                    if let Err(error) = state.relay_da_proposal_candidate(&local, &mut cursor, &network) {
                        iroha_logger::debug!(%error, "DA candidate relay deferred");
                    }
                });
            }
            message = incoming.recv() => {
                let Some((bytes, retention)) = message else {break};
                tokio::task::block_in_place(|| {
                    if let Err(error) = state.accept_relayed_da_proposal_candidate(&local, &bytes) {
                        iroha_logger::debug!(%error, "DA candidate relay refused");
                    }
                    drop(retention);
                });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RelayStartup {
    EarlyLow,
    Ordinary,
    EmergencyFast,
}

pub(super) fn early_subscription(
    startup: RelayStartup,
    base: usize,
) -> Option<(SubscriberFilter, usize)> {
    (startup == RelayStartup::EarlyLow).then(|| {
        (
            SubscriberFilter::semantic_class(TransportAdmissionClass::Low),
            base,
        )
    })
}

pub(super) fn subscriptions_after_torii(
    startup: RelayStartup,
    base: usize,
) -> Vec<(SubscriberFilter, usize)> {
    if startup == RelayStartup::EmergencyFast {
        vec![(
            SubscriberFilter::topics([Topic::PeerGossip, Topic::TrustGossip]),
            EMERGENCY_FAST_SUBSCRIBER_CAP,
        )]
    } else {
        TransportAdmissionClass::ALL
            .into_iter()
            .filter(|class| {
                startup != RelayStartup::EarlyLow || *class != TransportAdmissionClass::Low
            })
            .map(|class| (SubscriberFilter::semantic_class(class), base))
            .collect()
    }
}

fn subscribe(
    shared: &Shared,
    filter: &SubscriberFilter,
    capacity: usize,
) -> Option<mpsc::Receiver<PeerMessage<NetworkMessage>>> {
    let (sender, receiver) = mpsc::channel(capacity);
    shared
        .network
        .subscribe_to_peers_messages_with_filter(sender, filter.clone())
        .ok()
        .map(|()| receiver)
}

/// Keep the original class's one subscriber registered across startup and normal service.
async fn subscribe_and_relay(
    shared: Arc<Shared>,
    filter: SubscriberFilter,
    capacity: usize,
    mut receiver: Option<mpsc::Receiver<PeerMessage<NetworkMessage>>>,
) {
    loop {
        if let Some(mut receiver) = receiver.take() {
            while let Some(message) = receiver.recv().await {
                shared.handle(message);
            }
            iroha_logger::warn!(?filter, "relay subscriber closed; subscribing again");
        }
        tokio::time::sleep(RESUBSCRIBE_DELAY).await;
        receiver = subscribe(&shared, &filter, capacity);
    }
}

fn accepts_message(
    torii_started: bool,
    managed_launch: bool,
    beacon_enabled: bool,
    payload: &NetworkMessage,
) -> bool {
    match payload {
        NetworkMessage::PqBeacon(_) => beacon_enabled,
        NetworkMessage::TransactionGossiper(_) => torii_started || managed_launch,
        _ => torii_started,
    }
}

#[cfg(test)]
mod commissioning_tests;

fn relay_beacon(
    inbox: &live::Sender,
    origin: &PeerId,
    bytes: Arc<Vec<u8>>,
    retention: PeerMessageRetentionGuard,
) {
    // The transport credit and authenticated peer stay together through
    // admission. Only a direct sender can claim a seat in this exchange.
    if origin == retention.authenticated_via()
        && (1..=live::MAX_PACKET_BYTES).contains(&bytes.len())
    {
        let _ = inbox.try_send((retention.authenticated_via().clone(), bytes, retention));
    }
}

fn relay_share(
    inbox: &outbound::Sender,
    origin: &PeerId,
    bytes: Arc<Vec<u8>>,
    retention: PeerMessageRetentionGuard,
) {
    // The worker answers and mutes the sender itself, so nobody may speak for another peer.
    if origin == retention.authenticated_via()
        && (1..=outbound::MAX_PACKET_BYTES).contains(&bytes.len())
    {
        let _ = inbox.push(origin, (bytes, retention));
    }
}

impl Shared {
    fn handle(&self, message: PeerMessage<NetworkMessage>) {
        let (peer, authenticated_via, payload, size_bytes, retention) = message.into_parts();
        // The retained transport guard drops here for unrelated pre-Torii traffic.
        if !accepts_message(
            self.torii_started.load(Ordering::Acquire),
            self.managed_launch,
            self.pq_beacon.is_some(),
            &payload,
        ) {
            return;
        }
        if Self::low_priority(&payload) && !self.admit_low_priority(&authenticated_via, size_bytes)
        {
            iroha_logger::debug!(
                %peer,
                via = %authenticated_via,
                size_bytes,
                "dropping inbound low-priority message due to ingress limits"
            );
            return;
        }
        self.dispatch(peer, payload, retention);
    }

    fn dispatch(&self, peer: Peer, payload: NetworkMessage, retention: PeerMessageRetentionGuard) {
        use NetworkMessage::*;
        match payload {
            StreamingControl(frame) => {
                // Streaming control persists session snapshots: never in emergency Fast.
                if !self.emergency_fast
                    && let Err(error) = self.streaming.process_control_frame(&peer, frame.as_ref())
                {
                    // A connected peer chooses how often it sends a frame that is refused, so
                    // a refusal is logged like the other refusals of peer input here: at debug.
                    iroha_logger::debug!(%peer, ?error, "failed to process streaming control frame");
                }
            }
            DaProposal(data) => {
                if let Some(inbox) = &self.da_inbox {
                    // Original transport credit follows the body through signature and disk work.
                    let _ = inbox.try_send((data, retention));
                }
            }
            Xmss(bytes) => {
                if !self.emergency_fast
                    && let Some(inbox) = &self.xmss
                    && peer.id() == retention.authenticated_via()
                    && (1..=iroha_core::sumeragi::finality::xmss::MAX_PACKET_BYTES)
                        .contains(&bytes.len())
                {
                    let _ = inbox.try_send((peer.id().clone(), bytes, retention));
                }
            }
            PqBeacon(bytes) => {
                if let Some(inbox) = &self.pq_beacon {
                    relay_beacon(inbox, peer.id(), bytes, retention);
                }
            }
            SccpShare(bytes) => {
                if let Some(inbox) = &self.sccp_shares {
                    relay_share(inbox, peer.id(), bytes, retention);
                }
            }
            TransactionGossiper(data) => {
                if !self.emergency_fast {
                    self.tx_gossiper.gossip(
                        RetainedGossip::new(data, retention).produced_by(peer.id().clone()),
                    );
                }
            }
            PeersGossiper(data) => self
                .peers_gossiper
                .gossip(RetainedGossip::new((*data, peer), retention)),
            PeerTrustGossip(data) => self
                .peers_gossiper
                .gossip_trust(RetainedGossip::new((*data, peer), retention)),
            TimePing(ping) => {
                iroha_core::time::handle_message(&(peer), TimePing(ping), &self.network);
            }
            TimePong(pong) => {
                iroha_core::time::handle_message(&(peer), TimePong(pong), &self.network);
            }
            // The consensus driver's own route carries Sumeragi frames.
            // Dedicated subscribers (Torii, health) handle these.
            Sumeragi(_) | ToriiProxyRequest(_) | ToriiProxyResponse(_) | Health | Connect(_) => {}
        }
    }

    fn low_priority(message: &NetworkMessage) -> bool {
        use iroha_p2p::network::message::ClassifyTopic;
        matches!(
            message.topic(),
            Topic::TxGossip
                | Topic::TxGossipRestricted
                | Topic::PeerGossip
                | Topic::TrustGossip
                | Topic::Health
                | Topic::Connect
                | Topic::Other
        ) || matches!(message, NetworkMessage::StreamingControl(_))
    }

    fn admit_low_priority(&self, authenticated_via: &PeerId, size_bytes: usize) -> bool {
        self.low_priority_ingress
            .lock()
            .expect("low-priority ingress mutex poisoned")
            .should_drop_from(authenticated_via, size_bytes)
            .is_none()
    }
}

/// Why a low-priority message was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LowPriorityIngressDropReason {
    Rate,
    Bytes,
}

#[derive(Clone, Copy, Debug)]
pub struct BucketConfig {
    pub(crate) rate_per_sec: std::num::NonZeroU32,
    pub(crate) burst: std::num::NonZeroU32,
}

/// Smallest number of tracked peers at which refilled entries are swept.
const LOW_PRIORITY_SWEEP_MIN_PEERS: usize = 1024;

/// Per-peer message and byte rate limits of low-priority traffic.
pub struct LowPriorityIngressLimiter {
    msg_rate: Option<BucketConfig>,
    bytes_rate: Option<BucketConfig>,
    peers: HashMap<PeerId, LowPriorityPeerState>,
    /// Number of tracked peers at which a new peer triggers the next sweep.
    sweep_at: usize,
}

struct LowPriorityPeerState {
    msg_bucket: Option<TokenBucket>,
    bytes_bucket: Option<TokenBucket>,
}

#[derive(Debug)]
struct TokenBucket {
    rate_per_sec: f64,
    capacity: f64,
    tokens: f64,
    last_refill: Instant,
}

impl LowPriorityIngressLimiter {
    pub(crate) fn from_config(network: &iroha_config::parameters::actual::Network) -> Self {
        let msg_rate = network.low_priority_rate_per_sec.map(|rate| BucketConfig {
            rate_per_sec: rate,
            burst: network.low_priority_burst.unwrap_or(rate),
        });
        let bytes_rate = network.low_priority_bytes_per_sec.map(|rate| BucketConfig {
            rate_per_sec: rate,
            burst: network.low_priority_bytes_burst.unwrap_or(rate),
        });
        Self::new(msg_rate, bytes_rate)
    }

    pub(crate) fn new(msg_rate: Option<BucketConfig>, bytes_rate: Option<BucketConfig>) -> Self {
        Self {
            msg_rate,
            bytes_rate,
            peers: HashMap::new(),
            sweep_at: LOW_PRIORITY_SWEEP_MIN_PEERS,
        }
    }

    pub(crate) fn should_drop_from(
        &mut self,
        authenticated_via: &PeerId,
        size_bytes: usize,
    ) -> Option<LowPriorityIngressDropReason> {
        self.should_drop_from_at(authenticated_via, size_bytes, Instant::now())
    }

    fn should_drop_from_at(
        &mut self,
        authenticated_via: &PeerId,
        size_bytes: usize,
        now: Instant,
    ) -> Option<LowPriorityIngressDropReason> {
        if self.msg_rate.is_none() && self.bytes_rate.is_none() {
            return None;
        }
        if self.peers.len() >= self.sweep_at && !self.peers.contains_key(authenticated_via) {
            self.forget_refilled_peers(now);
        }
        let (msg_rate, bytes_rate) = (self.msg_rate, self.bytes_rate);
        let entry = self
            .peers
            .entry(authenticated_via.clone())
            .or_insert_with(|| LowPriorityPeerState {
                msg_bucket: msg_rate.map(|config| TokenBucket::new(config, now)),
                bytes_bucket: bytes_rate.map(|config| TokenBucket::new(config, now)),
            });
        if let Some(bucket) = entry.msg_bucket.as_mut()
            && !bucket.allow(1.0, now)
        {
            return Some(LowPriorityIngressDropReason::Rate);
        }
        let size = f64::from(u32::try_from(size_bytes).unwrap_or(u32::MAX));
        if let Some(bucket) = entry.bytes_bucket.as_mut()
            && !bucket.allow(size, now)
        {
            return Some(LowPriorityIngressDropReason::Bytes);
        }
        None
    }

    /// Forget every peer whose buckets are full again at `now`.
    ///
    /// A full bucket decides exactly like the fresh one its peer would get with its next
    /// message, so no verdict changes. Without the sweep the map keeps one entry, public key
    /// included, for every identity that ever sent a low-priority message. The threshold
    /// doubles with the entries that remain, so the sweep costs constant time per new peer.
    fn forget_refilled_peers(&mut self, now: Instant) {
        self.peers.retain(|_, state| {
            let msg_full = state
                .msg_bucket
                .as_ref()
                .is_none_or(|bucket| bucket.is_full_at(now));
            let bytes_full = state
                .bytes_bucket
                .as_ref()
                .is_none_or(|bucket| bucket.is_full_at(now));
            !(msg_full && bytes_full)
        });
        self.sweep_at = self
            .peers
            .len()
            .saturating_mul(2)
            .max(LOW_PRIORITY_SWEEP_MIN_PEERS);
    }
}

impl TokenBucket {
    fn new(config: BucketConfig, now: Instant) -> Self {
        let capacity = f64::from(config.burst.get());
        Self {
            rate_per_sec: f64::from(config.rate_per_sec.get()),
            capacity,
            tokens: capacity,
            last_refill: now,
        }
    }

    fn allow(&mut self, cost: f64, now: Instant) -> bool {
        if cost <= 0.0 {
            return true;
        }
        let elapsed = now.saturating_duration_since(self.last_refill);
        if !elapsed.is_zero() {
            self.tokens = elapsed
                .as_secs_f64()
                .mul_add(self.rate_per_sec, self.tokens)
                .min(self.capacity);
            self.last_refill = now;
        }
        if cost > self.capacity || self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }

    /// Whether the refill that [`Self::allow`] would apply at `now` fills the bucket.
    fn is_full_at(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last_refill);
        elapsed
            .as_secs_f64()
            .mul_add(self.rate_per_sec, self.tokens)
            >= self.capacity
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use iroha_crypto::KeyPair;

    use super::*;

    fn config(rate: u32, burst: u32) -> BucketConfig {
        BucketConfig {
            rate_per_sec: NonZeroU32::new(rate).expect("non-zero"),
            burst: NonZeroU32::new(burst).expect("non-zero"),
        }
    }

    fn peer() -> PeerId {
        PeerId::new(KeyPair::random().public_key().clone())
    }

    #[test]
    fn refilled_peers_are_forgotten_when_a_new_peer_arrives() {
        let mut limiter =
            LowPriorityIngressLimiter::new(Some(config(1, 2)), Some(config(100, 100)));
        limiter.sweep_at = 8;
        let start = Instant::now();
        for _ in 0..8 {
            assert!(limiter.should_drop_from_at(&peer(), 10, start).is_none());
        }
        assert_eq!(limiter.peers.len(), 8);
        // One message and ten bytes are back within a second.
        let later = start + Duration::from_secs(1);
        let newcomer = peer();
        assert!(limiter.should_drop_from_at(&newcomer, 10, later).is_none());
        assert_eq!(limiter.peers.len(), 1);
        assert!(limiter.peers.contains_key(&newcomer));
        assert_eq!(limiter.sweep_at, LOW_PRIORITY_SWEEP_MIN_PEERS);
    }

    #[test]
    fn a_throttled_peer_stays_throttled_across_a_sweep() {
        let mut limiter = LowPriorityIngressLimiter::new(Some(config(1, 2)), None);
        limiter.sweep_at = 8;
        let start = Instant::now();
        let idle: Vec<PeerId> = (0..7).map(|_| peer()).collect();
        for id in &idle {
            assert!(limiter.should_drop_from_at(id, 10, start).is_none());
        }
        let later = start + Duration::from_secs(10);
        let busy = peer();
        assert!(limiter.should_drop_from_at(&busy, 10, later).is_none());
        assert!(limiter.should_drop_from_at(&busy, 10, later).is_none());
        assert_eq!(
            limiter.should_drop_from_at(&busy, 10, later),
            Some(LowPriorityIngressDropReason::Rate)
        );
        // The map is at the threshold: the next new peer sweeps the seven idle entries.
        assert!(limiter.should_drop_from_at(&peer(), 10, later).is_none());
        assert_eq!(limiter.peers.len(), 2);
        assert_eq!(
            limiter.should_drop_from_at(&busy, 10, later),
            Some(LowPriorityIngressDropReason::Rate)
        );
        // A forgotten peer starts from a full bucket, as it would have without the sweep.
        assert!(limiter.should_drop_from_at(&idle[0], 10, later).is_none());
        assert!(limiter.should_drop_from_at(&idle[0], 10, later).is_none());
        assert_eq!(
            limiter.should_drop_from_at(&idle[0], 10, later),
            Some(LowPriorityIngressDropReason::Rate)
        );
    }

    #[test]
    fn a_peer_that_is_still_refilling_is_kept() {
        let mut limiter = LowPriorityIngressLimiter::new(Some(config(1, 2)), None);
        limiter.sweep_at = 1;
        let start = Instant::now();
        let busy = peer();
        assert!(limiter.should_drop_from_at(&busy, 10, start).is_none());
        assert!(limiter.should_drop_from_at(&busy, 10, start).is_none());
        // Half a second returns half a message: the entry must survive the sweep.
        let later = start + Duration::from_millis(500);
        assert!(limiter.should_drop_from_at(&peer(), 10, later).is_none());
        assert!(limiter.peers.contains_key(&busy));
        assert_eq!(
            limiter.should_drop_from_at(&busy, 10, later),
            Some(LowPriorityIngressDropReason::Rate)
        );
    }

    #[test]
    fn low_priority_limits_are_per_peer() {
        let mut limiter = LowPriorityIngressLimiter::new(Some(config(1, 2)), None);
        let a = PeerId::new(KeyPair::random().public_key().clone());
        let b = PeerId::new(KeyPair::random().public_key().clone());
        assert!(limiter.should_drop_from(&a, 10).is_none());
        assert!(limiter.should_drop_from(&a, 10).is_none());
        assert_eq!(
            limiter.should_drop_from(&a, 10),
            Some(LowPriorityIngressDropReason::Rate)
        );
        assert!(limiter.should_drop_from(&b, 10).is_none());
    }

    #[test]
    fn byte_limit_rejects_a_message_above_the_burst() {
        let mut limiter = LowPriorityIngressLimiter::new(None, Some(config(100, 100)));
        let a = PeerId::new(KeyPair::random().public_key().clone());
        assert_eq!(
            limiter.should_drop_from(&a, 101),
            Some(LowPriorityIngressDropReason::Bytes)
        );
        assert!(limiter.should_drop_from(&a, 100).is_none());
    }

    #[test]
    fn no_limits_admit_everything() {
        let mut limiter = LowPriorityIngressLimiter::new(None, None);
        let a = PeerId::new(KeyPair::random().public_key().clone());
        for _ in 0..1000 {
            assert!(limiter.should_drop_from(&a, usize::MAX).is_none());
        }
    }
}
