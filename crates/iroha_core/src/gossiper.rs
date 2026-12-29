//! Gossiper actor responsible for transaction gossiping.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use iroha_config::parameters::{
    actual::{
        DataspaceGossip, DataspaceGossipFallback, LaneConfig as LaneGeometry,
        Network as NetworkConfig, Nexus, RestrictedPublicPayload, TransactionGossiper as Config,
    },
    defaults::network::TRANSACTION_GOSSIP_MAX_SIZE,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    ChainId, DataSpaceId,
    account::AccountId,
    isi::InstructionBox,
    nexus::{DataSpaceCatalog, LaneCatalog, LaneId, LaneVisibility},
    peer::PeerId,
    transaction::{SignedTransaction, signed::TransactionEntrypoint},
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_p2p::{Broadcast, Post, Priority};
use iroha_primitives::time::TimeSource;
use norito::{
    NoritoDeserialize, NoritoSerialize,
    codec::{Decode, Encode},
    core as ncore,
};
use tokio::sync::mpsc;

use crate::{
    IrohaNetwork, NetworkMessage,
    queue::{
        GossipBatchEntry, Queue, RoutingDecision, RoutingPlan, resolve_routing_decision,
        resolve_routing_plan_against_catalogs,
    },
    state::{State, StatelessValidationContext, TransactionsReadOnly},
    tx::{
        AcceptTransactionFail, AcceptedTransaction, PreparedTransactionMetadata,
        SignatureRejectionCode, SignatureVerificationFail,
    },
};

/// Grouped gossip entries and the lanes they originated from.
#[derive(Default)]
struct DataspaceBatch {
    entries: Vec<GossipBatchEntry>,
    lanes: BTreeSet<LaneId>,
}

#[derive(Debug, PartialEq, Eq)]
enum RestrictedTargetPlan {
    Send {
        targets: Vec<PeerId>,
        fallback_used: bool,
        fallback_surface: Option<&'static str>,
        reason: Option<&'static str>,
    },
    Drop {
        reason: &'static str,
        fallback_used: bool,
        fallback_surface: Option<&'static str>,
        targets: Vec<PeerId>,
    },
}

const DROP_REASON_NO_RESTRICTED_TARGETS: &str = "no_restricted_targets";
const DROP_REASON_PUBLIC_OVERLAY_REFUSED: &str = "restricted_public_overlay_refused";
const DROP_REASON_ROUTE_MISMATCH: &str = "route_mismatch";
const DROP_REASON_NONCANONICAL_ROUTING_PLAN: &str = "noncanonical_routing_plan";
const DROP_REASON_INACTIVE_LANE: &str = "inactive_lane";
const DROP_REASON_PEER_RECENT_SUPPRESSION: &str = "peer_recent_suppression";
const OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY: &str = "peer_recent_suppression_replay";
const OUTCOME_PUBLIC_OVERLAY_FORWARD: &str = "restricted_public_overlay_forward";
const SURFACE_PUBLIC_OVERLAY: &str = "public_overlay";
const GOSSIP_SEED_PUBLIC_DOMAIN: u64 = 0x5055_424C_4943_5F00;
const GOSSIP_SEED_RESTRICTED_DOMAIN: u64 = 0x5245_5354_5249_4354;
const GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS: usize = 8;
const TX_GOSSIP_FRAME_PROBE_KEY_SEED: &[u8] = b"iroha:tx-gossip-frame-probe:v1";

fn active_gossip_lane_ids(state: &State, nexus: &Nexus) -> Option<BTreeSet<LaneId>> {
    nexus.enabled.then(|| {
        nexus
            .lane_catalog
            .lanes()
            .iter()
            .filter_map(|lane| {
                state
                    .is_lane_active_for_authority(lane.id)
                    .then_some(lane.id)
            })
            .collect()
    })
}

#[derive(Debug, Clone)]
struct PeerRecentSuppressionEntry {
    peer_id: PeerId,
    tx_hash: HashOf<SignedTransaction>,
    expires_tick: u64,
}

fn tx_gossip_frame_payload_cap(
    network_cfg: &NetworkConfig,
    chain_id: &ChainId,
    self_peer_id: &PeerId,
    max_peer_id: &PeerId,
) -> usize {
    let plaintext_cap = network_cfg
        .max_frame_bytes_tx_gossip
        .min(iroha_p2p::frame_plaintext_cap(network_cfg.max_frame_bytes));
    if plaintext_cap == 0 {
        return 0;
    }
    let dummy_keypair = tx_gossip_frame_probe_keypair();
    let dummy_authority = AccountId::new(dummy_keypair.public_key().clone());
    let dummy_signed = match iroha_data_model::transaction::TransactionBuilder::new(
        chain_id.clone(),
        dummy_authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(std::iter::empty::<InstructionBox>())
    .try_sign(dummy_keypair.private_key())
    {
        Ok(transaction) => transaction,
        Err(err) => {
            iroha_logger::warn!(
                %err,
                "failed to sign transaction gossip frame-size probe"
            );
            return 0;
        }
    };
    let probe_payload_len = plaintext_cap;
    let payload = Arc::new(vec![0u8; probe_payload_len]);
    let probe_gossip = TransactionGossip {
        txs: vec![GossipTransaction::with_encoded(dummy_signed, payload)],
        routes: vec![GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        }],
        plans: vec![RoutingPlan::single(RoutingDecision::default())],
        plane: GossipPlane::Public,
    };
    let gossip_len = probe_gossip
        .encoded_len_exact()
        .or_else(|| probe_gossip.encoded_len_hint())
        .unwrap_or(0);
    let payload = NetworkMessage::TransactionGossiper(Arc::new(probe_gossip));
    let direct_len = iroha_p2p::network::data_frame_wire_len(
        self_peer_id,
        Some(max_peer_id),
        network_cfg.relay_ttl,
        Priority::Low,
        &payload,
    );
    let broadcast_len = iroha_p2p::network::data_frame_wire_len(
        self_peer_id,
        None,
        network_cfg.relay_ttl,
        Priority::Low,
        &payload,
    );
    let envelope_len = direct_len.max(broadcast_len).saturating_sub(gossip_len);
    plaintext_cap.saturating_sub(envelope_len)
}

fn tx_gossip_frame_probe_keypair() -> KeyPair {
    KeyPair::try_from_seed(TX_GOSSIP_FRAME_PROBE_KEY_SEED.to_vec(), Algorithm::Ed25519)
        .expect("fixed transaction gossip frame probe Ed25519 seed must derive")
}

fn splitmix64(mut state: u64) -> u64 {
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Debug)]
struct GossipTargetSeed {
    seed: u64,
    last_reshuffle: Instant,
    reshuffle_period: Duration,
}

impl GossipTargetSeed {
    fn new(seed: u64, reshuffle_period: Duration, now: Instant) -> Self {
        Self {
            seed,
            last_reshuffle: now,
            reshuffle_period,
        }
    }

    fn current(&mut self, now: Instant) -> u64 {
        if now.saturating_duration_since(self.last_reshuffle) >= self.reshuffle_period {
            self.seed = splitmix64(self.seed);
            self.last_reshuffle = now;
        }
        self.seed
    }
}

/// [`TransactionGossiper`] actor handle.
#[derive(Clone)]
pub struct TransactionGossiperHandle {
    message_sender: mpsc::Sender<Arc<TransactionGossip>>,
}

impl TransactionGossiperHandle {
    /// Send [`TransactionGossip`] to actor.
    ///
    /// Messages are best-effort: if the queue is full, the gossip is dropped
    /// to avoid blocking consensus traffic.
    pub fn gossip(&self, gossip: Arc<TransactionGossip>) {
        let txs = gossip.txs.len();
        let plane = gossip_plane_label(gossip.plane);
        match self.message_sender.try_send(gossip) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                iroha_logger::debug!(
                    plane,
                    txs,
                    "transaction gossiper queue full; dropping gossip"
                );
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                iroha_logger::warn!(
                    plane,
                    txs,
                    "transaction gossiper channel closed; dropping gossip"
                );
            }
        }
    }
}

#[cfg(test)]
mod handle_tests {
    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn gossip_drops_when_queue_full() {
        let (message_sender, mut message_receiver) = mpsc::channel(1);
        let handle = TransactionGossiperHandle { message_sender };

        let msg1 = TransactionGossip {
            txs: Vec::new(),
            routes: Vec::new(),
            plans: Vec::new(),
            plane: GossipPlane::Public,
        };
        let msg2 = TransactionGossip {
            txs: Vec::new(),
            routes: Vec::new(),
            plans: Vec::new(),
            plane: GossipPlane::Restricted,
        };

        handle
            .message_sender
            .try_send(Arc::new(msg1))
            .expect("queue has space");
        handle.gossip(Arc::new(msg2));

        let received = message_receiver
            .try_recv()
            .expect("expected queued message");
        assert_eq!(received.plane, GossipPlane::Public);
        assert!(matches!(
            message_receiver.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }
}

/// Actor which gossips transactions and receives transaction gossips
pub struct TransactionGossiper {
    /// Unique id of the blockchain. Used for simple replay attack protection.
    chain_id: ChainId,
    /// The time between gossip messages. More frequent gossiping shortens
    /// the time to sync, but can overload the network.
    gossip_period: Duration,
    /// Maximum transaction count for both outgoing and accepted gossip batches. Smaller values
    /// reduce synchronization throughput and bound per-message verification work.
    gossip_size: NonZeroU32,
    /// Number of gossip periods to wait before re-sending the same transactions.
    gossip_resend_ticks: NonZeroU32,
    /// Monotonic tick counter for gossip resend pacing.
    gossip_tick: u64,
    /// Deferred gossip hashes bucketed by resend tick.
    gossip_deferred: Vec<Vec<HashOf<SignedTransaction>>>,
    /// Recently-sent transaction hashes tracked per peer to suppress duplicate fanout.
    peer_recently_sent: BTreeMap<PeerId, HashMap<HashOf<SignedTransaction>, u64>>,
    /// Expiry ring for per-peer suppression entries (tick-based TTL).
    peer_recent_ring: Vec<Vec<PeerRecentSuppressionEntry>>,
    /// Subscriber-queue drop counter at the last backpressure observation.
    last_drop_count: u64,
    /// Timestamp of the last observed subscriber-queue drop.
    last_drop_at: Option<Instant>,
    network: IrohaNetwork,
    queue: Arc<Queue>,
    state: Arc<State>,
    tx_frame_cap: usize,
    dataspace_cfg: DataspaceGossip,
    public_seed: GossipTargetSeed,
    restricted_seed: GossipTargetSeed,
}

impl TransactionGossiper {
    /// Start [`Self`] actor.
    pub fn start(self, shutdown_signal: ShutdownSignal) -> (TransactionGossiperHandle, Child) {
        let (message_sender, message_receiver) = mpsc::channel(1);
        (
            TransactionGossiperHandle { message_sender },
            Child::new(
                tokio::task::spawn(self.run(message_receiver, shutdown_signal)),
                OnShutdown::Abort,
            ),
        )
    }

    /// Construct [`Self`] from configuration
    #[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
    pub fn from_config(
        chain_id: ChainId,
        Config {
            gossip_period,
            gossip_size,
            gossip_resend_ticks,
            dataspace,
        }: Config,
        network_cfg: &NetworkConfig,
        self_peer_id: PeerId,
        max_peer_id: PeerId,
        network: IrohaNetwork,
        queue: Arc<Queue>,
        state: Arc<State>,
    ) -> Self {
        assert!(
            gossip_size <= TRANSACTION_GOSSIP_MAX_SIZE,
            "configured transaction gossip size {gossip_size} exceeds the canonical per-message maximum {TRANSACTION_GOSSIP_MAX_SIZE}"
        );
        let now = Instant::now();
        let dataspace_cfg = dataspace;
        let public_seed = GossipTargetSeed::new(
            Self::initial_target_seed(
                &chain_id,
                &self_peer_id,
                &max_peer_id,
                GOSSIP_SEED_PUBLIC_DOMAIN,
            ),
            dataspace_cfg.public_target_reshuffle,
            now,
        );
        let restricted_seed = GossipTargetSeed::new(
            Self::initial_target_seed(
                &chain_id,
                &self_peer_id,
                &max_peer_id,
                GOSSIP_SEED_RESTRICTED_DOMAIN,
            ),
            dataspace_cfg.restricted_target_reshuffle,
            now,
        );
        // Keep gossip batches below the plaintext per-topic cap while respecting the encrypted
        // frame ceiling and the P2P message envelope overhead.
        let tx_frame_cap =
            tx_gossip_frame_payload_cap(network_cfg, &chain_id, &self_peer_id, &max_peer_id);
        let gossip_deferred = vec![Vec::new(); gossip_resend_ticks.get() as usize];
        let peer_recent_ring = vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS];
        Self {
            chain_id,
            gossip_period,
            gossip_size,
            gossip_resend_ticks,
            gossip_tick: 0,
            gossip_deferred,
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring,
            last_drop_count: 0,
            last_drop_at: None,
            network,
            queue,
            state,
            tx_frame_cap,
            dataspace_cfg,
            public_seed,
            restricted_seed,
        }
    }

    async fn run(
        mut self,
        mut message_receiver: mpsc::Receiver<Arc<TransactionGossip>>,
        shutdown_signal: ShutdownSignal,
    ) {
        let mut gossip_period = tokio::time::interval(self.gossip_period);
        gossip_period.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = gossip_period.tick() => self.gossip_transactions(),
                Some(transaction_gossip) = message_receiver.recv() => {
                    self.handle_transaction_gossip(transaction_gossip);
                }
                () = shutdown_signal.receive() => {
                    iroha_logger::debug!("Shutting down transactions gossiper");
                    break;
                },
            }
            tokio::task::yield_now().await;
        }
    }

    fn deferred_index(&self) -> usize {
        let len = u64::from(self.gossip_resend_ticks.get());
        let len_usize = usize::try_from(len).expect("gossip_resend_ticks fits usize");
        debug_assert!(len > 0, "gossip_resend_ticks must be non-zero");
        debug_assert_eq!(
            self.gossip_deferred.len(),
            len_usize,
            "gossip_deferred must match gossip_resend_ticks"
        );
        usize::try_from(self.gossip_tick % len).expect("gossip_resend_ticks fits usize")
    }

    fn backpressure_cooldown(&self) -> Duration {
        self.gossip_period
            .checked_mul(self.gossip_resend_ticks.get())
            .unwrap_or(self.gossip_period)
    }

    fn gossip_backpressure_active(&mut self, now: Instant) -> bool {
        let current = iroha_p2p::network::subscriber_queue_full_count();
        if current > self.last_drop_count {
            self.last_drop_count = current;
            self.last_drop_at = Some(now);
        }
        let cooldown = self.backpressure_cooldown();
        self.last_drop_at
            .is_some_and(|last| now.saturating_duration_since(last) < cooldown)
    }

    fn release_deferred_gossip(&mut self) {
        if self.gossip_deferred.is_empty() {
            return;
        }
        let index = self.deferred_index();
        let hashes = std::mem::take(&mut self.gossip_deferred[index]);
        if hashes.is_empty() {
            return;
        }
        self.queue.requeue_gossip_hashes(hashes);
    }

    fn defer_gossip_hashes(&mut self, hashes: impl IntoIterator<Item = HashOf<SignedTransaction>>) {
        if self.gossip_deferred.is_empty() {
            return;
        }
        let index = self.deferred_index();
        let slot = &mut self.gossip_deferred[index];
        let mut seen: HashSet<_> = slot.iter().copied().collect();
        for hash in hashes {
            if seen.insert(hash) {
                slot.push(hash);
            }
        }
    }

    fn retry_public_broadcast_hashes(&mut self, hashes: Vec<HashOf<SignedTransaction>>) {
        self.defer_gossip_hashes(hashes);
    }

    fn advance_gossip_tick(&mut self) {
        self.gossip_tick = self.gossip_tick.wrapping_add(1);
    }

    fn peer_recent_slot_for_tick(&self, tick: u64) -> usize {
        let slots = self.peer_recent_ring.len();
        if slots == 0 {
            return 0;
        }
        let slots_u64 = u64::try_from(slots).expect("peer_recent_ring length fits u64");
        usize::try_from(tick % slots_u64).expect("slot index fits usize")
    }

    fn expire_peer_recent_suppression(&mut self) {
        if self.peer_recent_ring.is_empty() {
            return;
        }
        let slot_idx = self.peer_recent_slot_for_tick(self.gossip_tick);
        let expiring = std::mem::take(&mut self.peer_recent_ring[slot_idx]);
        if expiring.is_empty() {
            return;
        }
        let mut empty_peers = BTreeSet::new();
        let mut deferred = Vec::new();
        for entry in expiring {
            let peer_id = entry.peer_id.clone();
            if let Some(peer_map) = self.peer_recently_sent.get_mut(&peer_id) {
                match peer_map.get(&entry.tx_hash).copied() {
                    Some(expiry) if expiry == entry.expires_tick && expiry <= self.gossip_tick => {
                        peer_map.remove(&entry.tx_hash);
                    }
                    Some(expiry) if expiry == entry.expires_tick => {
                        deferred.push(entry);
                    }
                    Some(_) | None => {
                        // A newer send replaced this peer/hash expiry, or the
                        // hash was already removed. Drop the stale ring entry.
                    }
                }
                if peer_map.is_empty() {
                    empty_peers.insert(peer_id);
                }
            }
        }
        for peer in empty_peers {
            self.peer_recently_sent.remove(&peer);
        }
        for entry in deferred {
            let deferred_slot = self.peer_recent_slot_for_tick(entry.expires_tick);
            self.peer_recent_ring[deferred_slot].push(entry);
        }
    }

    fn peer_recently_seen_all_hashes(
        &self,
        peer_id: &PeerId,
        tx_hashes: &[HashOf<SignedTransaction>],
    ) -> bool {
        self.peer_recently_sent
            .get(peer_id)
            .is_some_and(|seen| tx_hashes.iter().all(|hash| seen.contains_key(hash)))
    }

    fn filter_targets_by_peer_recent_suppression(
        &self,
        targets: Vec<PeerId>,
        tx_hashes: &[HashOf<SignedTransaction>],
    ) -> (Vec<PeerId>, usize) {
        if tx_hashes.is_empty() || targets.is_empty() {
            return (targets, 0);
        }
        let mut filtered = Vec::with_capacity(targets.len());
        let mut suppressed = 0usize;
        for peer in &targets {
            if self.peer_recently_seen_all_hashes(peer, tx_hashes) {
                suppressed = suppressed.saturating_add(1);
            } else {
                filtered.push(peer.clone());
            }
        }
        (filtered, suppressed)
    }

    fn filter_targets_or_replay_recent_suppressed(
        &self,
        targets: Vec<PeerId>,
        tx_hashes: &[HashOf<SignedTransaction>],
    ) -> (Vec<PeerId>, usize, bool) {
        if tx_hashes.is_empty() || targets.is_empty() {
            return (targets, 0, false);
        }
        let (targets, suppressed) =
            self.filter_targets_by_peer_recent_suppression(targets, tx_hashes);
        (targets, suppressed, false)
    }

    fn filter_targets_for_priority(
        &self,
        targets: Vec<PeerId>,
        tx_hashes: &[HashOf<SignedTransaction>],
        priority: Priority,
    ) -> (Vec<PeerId>, usize, bool) {
        if matches!(priority, Priority::High) {
            (targets, 0, false)
        } else {
            self.filter_targets_or_replay_recent_suppressed(targets, tx_hashes)
        }
    }

    fn remember_peer_recent_sends(
        &mut self,
        targets: &[PeerId],
        tx_hashes: &[HashOf<SignedTransaction>],
    ) {
        if targets.is_empty() || tx_hashes.is_empty() || self.peer_recent_ring.is_empty() {
            return;
        }
        let ttl_ticks =
            u64::try_from(self.peer_recent_ring.len()).expect("peer_recent_ring length fits u64");
        let expires_tick = self.gossip_tick.saturating_add(ttl_ticks);
        let slot_idx = self.peer_recent_slot_for_tick(expires_tick);
        let slot = &mut self.peer_recent_ring[slot_idx];
        for peer_id in targets {
            let peer_map = self.peer_recently_sent.entry(peer_id.clone()).or_default();
            for tx_hash in tx_hashes {
                if peer_map.insert(*tx_hash, expires_tick) != Some(expires_tick) {
                    slot.push(PeerRecentSuppressionEntry {
                        peer_id: peer_id.clone(),
                        tx_hash: *tx_hash,
                        expires_tick,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn gossip_transactions(&mut self) {
        let now = Instant::now();
        let queue_active_len = self.queue.active_len();
        let targeted_backlog_active =
            Self::targeted_backlog_requires_gossip(self.gossip_size, queue_active_len);
        if self.gossip_backpressure_active(now) && !targeted_backlog_active {
            iroha_logger::trace!(
                drops = self.last_drop_count,
                cooldown_ms = self.backpressure_cooldown().as_millis(),
                "transaction gossiper skipping gossip due to relay backpressure"
            );
            return;
        }
        if targeted_backlog_active && self.last_drop_at.is_some() {
            iroha_logger::debug!(
                queue_active_len,
                gossip_size = self.gossip_size.get(),
                drops = self.last_drop_count,
                cooldown_ms = self.backpressure_cooldown().as_millis(),
                "transaction gossiper continuing under targeted backlog despite relay backpressure"
            );
        }
        self.expire_peer_recent_suppression();
        self.release_deferred_gossip();
        let (
            entries,
            lane_config,
            lane_catalog,
            dataspace_catalog,
            active_lane_ids,
            commit_topology,
        ) = {
            let nexus = self.state.nexus_snapshot();
            let lane_config = nexus.lane_config.clone();
            let lane_catalog = nexus.lane_catalog.clone();
            let dataspace_catalog = nexus.dataspace_catalog.clone();
            let active_lane_ids = active_gossip_lane_ids(&self.state, &nexus);
            let entries = self
                .queue
                .gossip_batch_with_state(self.gossip_size.get(), &self.state);
            let commit_topology = self.state.commit_topology_snapshot();
            (
                entries,
                lane_config,
                lane_catalog,
                dataspace_catalog,
                active_lane_ids,
                commit_topology,
            )
        };

        if entries.is_empty() {
            self.advance_gossip_tick();
            return;
        }
        let public_seed = self.public_seed.current(now);
        let restricted_seed = self.restricted_seed.current(now);

        #[cfg(feature = "telemetry")]
        {
            self.record_gossip_caps();
        }

        let mut grouped: BTreeMap<DataSpaceId, DataspaceBatch> = BTreeMap::new();
        for entry in entries {
            let route = GossipRoute {
                lane_id: entry.routing.lane_id,
                dataspace_id: entry.routing.dataspace_id,
            };
            if let Err(reason) = validate_route(
                &lane_catalog,
                &dataspace_catalog,
                active_lane_ids.as_ref(),
                route,
            ) {
                iroha_logger::warn!(
                    lane_id = %route.lane_id,
                    dataspace_id = %route.dataspace_id,
                    reason,
                    "dropping transaction gossip entry before broadcast"
                );
                let plane = dataspace_plane(&lane_config, route.dataspace_id)
                    .unwrap_or(GossipPlane::Restricted);
                self.record_drop_metric(
                    plane,
                    route.dataspace_id,
                    &[route.lane_id],
                    reason,
                    false,
                    None,
                    &[],
                    self.target_cap_for_plane(plane),
                    0,
                    0,
                );
                continue;
            }

            let entry_slot = grouped.entry(entry.routing.dataspace_id).or_default();
            entry_slot.lanes.insert(route.lane_id);
            entry_slot.entries.push(entry);
        }

        for (dataspace_id, batch) in grouped {
            let mut lane_ids = Vec::with_capacity(batch.lanes.len());
            lane_ids.extend(batch.lanes.iter().copied());
            let entries = batch.entries;
            let plane = dataspace_plane(&lane_config, dataspace_id).or({
                if self.dataspace_cfg.drop_unknown_dataspace {
                    None
                } else {
                    Some(GossipPlane::Restricted)
                }
            });

            let Some(plane) = plane else {
                iroha_logger::warn!(
                    dataspace = %dataspace_id,
                    "dataspace missing from lane catalog; requeueing gossip batch"
                );
                self.defer_gossip_hashes(entries.iter().map(|entry| entry.tx.hash()));
                self.record_drop_metric(
                    GossipPlane::Restricted,
                    dataspace_id,
                    &lane_ids,
                    "unknown_dataspace",
                    false,
                    None,
                    &[],
                    self.target_cap_for_plane(GossipPlane::Restricted),
                    entries.len(),
                    0,
                );
                continue;
            };

            match plane {
                GossipPlane::Public => {
                    self.gossip_public(dataspace_id, &lane_ids, entries, public_seed);
                }
                GossipPlane::Restricted => self.gossip_restricted(
                    dataspace_id,
                    &lane_ids,
                    entries,
                    &commit_topology,
                    restricted_seed,
                ),
            }
        }
        self.advance_gossip_tick();
    }

    fn gossip_priority(&self) -> Priority {
        let pressure = self.queue.pressure_snapshot();
        if pressure.saturated_by_age || pressure.saturated_by_count {
            Priority::High
        } else {
            Priority::Low
        }
    }

    #[allow(clippy::too_many_lines)]
    fn gossip_public(
        &mut self,
        dataspace_id: DataSpaceId,
        lane_ids: &[LaneId],
        entries: Vec<GossipBatchEntry>,
        gossip_seed: u64,
    ) {
        if entries.is_empty() {
            return;
        }
        let PartitionedGossipBatch {
            message,
            requeue,
            encoded_len,
        } = partition_gossip_batch(
            self.gossip_size.get() as usize,
            self.tx_frame_cap,
            GossipPlane::Public,
            entries,
        );

        if !requeue.is_empty() {
            self.defer_gossip_hashes(requeue);
        }

        if message.txs.is_empty() {
            iroha_logger::debug!(
                frame_cap = self.tx_frame_cap,
                "Skipping transaction gossip broadcast because current frame cap cannot fit any transaction"
            );
            self.record_drop_metric(
                GossipPlane::Public,
                dataspace_id,
                lane_ids,
                "frame_cap_too_small",
                false,
                None,
                &[],
                self.target_cap_for_plane(GossipPlane::Public),
                0,
                encoded_len,
            );
            return;
        }

        let mut sent_hashes = Vec::with_capacity(message.txs.len());
        for tx in &message.txs {
            sent_hashes.push(tx.hash());
        }
        let batch_txs = message.txs.len();
        let frame_bytes = encoded_len;

        let targets: Vec<PeerId> = self
            .network
            .online_peers(|online| online.iter().map(|peer| peer.id().clone()).collect());
        let total_online = targets.len();
        let seed = Self::seed_for_plane(gossip_seed, dataspace_id, GOSSIP_SEED_PUBLIC_DOMAIN);
        let priority = self.gossip_priority();
        let public_target_cap = if matches!(priority, Priority::High) {
            None
        } else {
            Self::effective_public_target_cap(
                self.dataspace_cfg.public_target_cap,
                self.gossip_size,
                self.queue.active_len(),
                self.queue.current_backpressure().is_saturated(),
            )
        };
        let (targets, suppressed_targets, replaying_suppressed_targets) =
            self.filter_targets_for_priority(targets, &sent_hashes, priority);
        let (targets, _) = Self::select_targets_with_seed(targets, public_target_cap, seed);

        if targets.is_empty() {
            iroha_logger::debug!(
                tx_count = batch_txs,
                dataspace = %dataspace_id,
                suppressed_targets,
                "skipping public gossip batch after per-peer suppression"
            );
            self.defer_gossip_hashes(sent_hashes);
            self.record_drop_metric(
                GossipPlane::Public,
                dataspace_id,
                lane_ids,
                DROP_REASON_PEER_RECENT_SUPPRESSION,
                false,
                None,
                &[],
                self.target_cap_for_plane(GossipPlane::Public),
                batch_txs,
                frame_bytes,
            );
            return;
        }

        let message = Arc::new(message);
        if public_target_cap.is_some() {
            iroha_logger::debug!(
                tx_count = batch_txs,
                size_bytes = encoded_len,
                targets = targets.len(),
                high_priority = matches!(priority, Priority::High),
                suppressed_targets,
                replaying_suppressed_targets,
                online_peers = total_online,
                dataspace = %dataspace_id,
                "gossiping public transaction batch to capped target set"
            );
            let payload = NetworkMessage::TransactionGossiper(Arc::clone(&message));
            for peer_id in &targets {
                self.network.post(Post {
                    data: payload.clone(),
                    peer_id: peer_id.clone(),
                    priority,
                });
            }
            self.record_sent_metric(
                GossipPlane::Public,
                dataspace_id,
                lane_ids,
                &targets,
                public_target_cap,
                batch_txs,
                frame_bytes,
                false,
                None,
                replaying_suppressed_targets.then_some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY),
            );
            self.remember_peer_recent_sends(&targets, &sent_hashes);
            // Re-enqueue sent hashes when we gossip to a capped target set so the batch can
            // continue spreading to other peers in subsequent rounds.
            self.defer_gossip_hashes(sent_hashes);
        } else {
            if suppressed_targets == 0 {
                iroha_logger::debug!(
                    tx_count = batch_txs,
                    size_bytes = encoded_len,
                    high_priority = matches!(priority, Priority::High),
                    online_peers = total_online,
                    dataspace = %dataspace_id,
                    "broadcasting transaction gossip batch"
                );
                self.network.broadcast(Broadcast {
                    data: NetworkMessage::TransactionGossiper(Arc::clone(&message)),
                    priority,
                });
            } else {
                iroha_logger::debug!(
                    tx_count = batch_txs,
                    size_bytes = encoded_len,
                    targets = targets.len(),
                    high_priority = matches!(priority, Priority::High),
                    suppressed_targets,
                    replaying_suppressed_targets,
                    online_peers = total_online,
                    dataspace = %dataspace_id,
                    "gossiping public transaction batch to unsuppressed peer subset"
                );
                let payload = NetworkMessage::TransactionGossiper(Arc::clone(&message));
                for peer_id in &targets {
                    self.network.post(Post {
                        data: payload.clone(),
                        peer_id: peer_id.clone(),
                        priority,
                    });
                }
            }
            self.record_sent_metric(
                GossipPlane::Public,
                dataspace_id,
                lane_ids,
                &targets,
                public_target_cap,
                batch_txs,
                frame_bytes,
                false,
                None,
                replaying_suppressed_targets.then_some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY),
            );
            self.remember_peer_recent_sends(&targets, &sent_hashes);
            // Broadcast is best-effort during startup and under targeted ingress load. Keep
            // pending transactions on the resend ring until consensus removes them from the queue.
            self.retry_public_broadcast_hashes(sent_hashes);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn gossip_restricted(
        &mut self,
        dataspace_id: DataSpaceId,
        lane_ids: &[LaneId],
        entries: Vec<GossipBatchEntry>,
        commit_topology: &[PeerId],
        gossip_seed: u64,
    ) {
        if entries.is_empty() {
            return;
        }

        let PartitionedGossipBatch {
            message,
            requeue,
            encoded_len,
        } = partition_gossip_batch(
            self.gossip_size.get() as usize,
            self.tx_frame_cap,
            GossipPlane::Restricted,
            entries,
        );

        if !requeue.is_empty() {
            self.defer_gossip_hashes(requeue);
        }

        if message.txs.is_empty() {
            iroha_logger::debug!(
                frame_cap = self.tx_frame_cap,
                %dataspace_id,
                "Skipping restricted transaction gossip because current frame cap cannot fit any transaction"
            );
            self.record_drop_metric(
                GossipPlane::Restricted,
                dataspace_id,
                lane_ids,
                "frame_cap_too_small",
                false,
                None,
                &[],
                self.target_cap_for_plane(GossipPlane::Restricted),
                0,
                encoded_len,
            );
            return;
        }

        let batch_txs = message.txs.len();
        let frame_bytes = encoded_len;
        let mut sent_hashes = Vec::with_capacity(message.txs.len());
        for tx in &message.txs {
            sent_hashes.push(tx.hash());
        }

        let seed = Self::seed_for_plane(gossip_seed, dataspace_id, GOSSIP_SEED_RESTRICTED_DOMAIN);
        let priority = self.gossip_priority();
        let plan = self.restricted_target_plan(
            commit_topology,
            batch_txs,
            seed,
            matches!(priority, Priority::High),
        );
        let (targets, fallback_used, fallback_surface, reason) = match plan {
            RestrictedTargetPlan::Send {
                targets,
                fallback_used,
                fallback_surface,
                reason,
            } => (targets, fallback_used, fallback_surface, reason),
            RestrictedTargetPlan::Drop {
                reason,
                fallback_used,
                fallback_surface,
                targets,
            } => {
                self.defer_gossip_hashes(sent_hashes);
                self.record_drop_metric(
                    GossipPlane::Restricted,
                    dataspace_id,
                    lane_ids,
                    reason,
                    fallback_used,
                    fallback_surface,
                    &targets,
                    self.target_cap_for_plane(GossipPlane::Restricted),
                    batch_txs,
                    encoded_len,
                );
                return;
            }
        };
        let (targets, suppressed_targets, replaying_suppressed_targets) =
            self.filter_targets_for_priority(targets, &sent_hashes, priority);
        if targets.is_empty() {
            self.defer_gossip_hashes(sent_hashes);
            self.record_drop_metric(
                GossipPlane::Restricted,
                dataspace_id,
                lane_ids,
                DROP_REASON_PEER_RECENT_SUPPRESSION,
                fallback_used,
                fallback_surface,
                &[],
                self.target_cap_for_plane(GossipPlane::Restricted),
                batch_txs,
                encoded_len,
            );
            return;
        }

        let message = Arc::new(message);
        let payload = NetworkMessage::TransactionGossiper(Arc::clone(&message));
        for peer_id in &targets {
            self.network.post(Post {
                data: payload.clone(),
                peer_id: peer_id.clone(),
                priority,
            });
        }

        iroha_logger::debug!(
            tx_count = message.txs.len(),
            size_bytes = encoded_len,
            targets = targets.len(),
            high_priority = matches!(priority, Priority::High),
            suppressed_targets,
            replaying_suppressed_targets,
            %dataspace_id,
            "gossiping restricted transactions to online commit topology"
        );
        self.record_sent_metric(
            GossipPlane::Restricted,
            dataspace_id,
            lane_ids,
            &targets,
            self.dataspace_cfg.restricted_target_cap,
            batch_txs,
            frame_bytes,
            fallback_used,
            fallback_surface,
            if replaying_suppressed_targets {
                Some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY)
            } else {
                reason
            },
        );
        self.remember_peer_recent_sends(&targets, &sent_hashes);
        self.defer_gossip_hashes(sent_hashes);
    }

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    #[allow(clippy::unused_self)]
    #[allow(clippy::too_many_arguments)]
    fn record_drop_metric(
        &self,
        plane: GossipPlane,
        dataspace: DataSpaceId,
        lane_ids: &[LaneId],
        reason: &str,
        fallback_used: bool,
        fallback_surface: Option<&str>,
        targets: &[PeerId],
        target_cap: Option<NonZeroUsize>,
        batch_txs: usize,
        frame_bytes: usize,
    ) {
        iroha_logger::debug!(
            %dataspace,
            reason,
            plane = gossip_plane_label(plane),
            fallback_used,
            lanes = ?lane_ids,
            "transaction gossip drop recorded for dataspace"
        );
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = (
                fallback_surface,
                targets,
                target_cap,
                batch_txs,
                frame_bytes,
            );
        }
        #[cfg(feature = "telemetry")]
        {
            self.state.telemetry.record_tx_gossip_attempt(
                plane,
                dataspace,
                lane_ids,
                targets,
                target_cap,
                false,
                Some(reason),
                fallback_used,
                fallback_surface,
                batch_txs,
                frame_bytes,
            );
        }
    }

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    #[allow(clippy::unused_self)]
    #[allow(clippy::too_many_arguments)]
    fn record_sent_metric(
        &self,
        plane: GossipPlane,
        dataspace: DataSpaceId,
        lane_ids: &[LaneId],
        targets: &[PeerId],
        target_cap: Option<NonZeroUsize>,
        batch_txs: usize,
        frame_bytes: usize,
        fallback_used: bool,
        fallback_surface: Option<&str>,
        reason: Option<&str>,
    ) {
        iroha_logger::debug!(
            %dataspace,
            targets = targets.len(),
            plane = gossip_plane_label(plane),
            fallback_used,
            lanes = ?lane_ids,
            "transaction gossip sent metric recorded"
        );
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = (target_cap, batch_txs, frame_bytes, fallback_surface, reason);
        }
        #[cfg(feature = "telemetry")]
        {
            self.state.telemetry.record_tx_gossip_attempt(
                plane,
                dataspace,
                lane_ids,
                targets,
                target_cap,
                true,
                reason,
                fallback_used,
                fallback_surface,
                batch_txs,
                frame_bytes,
            );
        }
    }

    #[cfg(feature = "telemetry")]
    fn record_gossip_caps(&self) {
        self.state.telemetry.record_tx_gossip_caps(
            self.tx_frame_cap,
            self.dataspace_cfg.public_target_cap.map(NonZeroUsize::get),
            self.dataspace_cfg
                .restricted_target_cap
                .map(NonZeroUsize::get),
            self.dataspace_cfg.drop_unknown_dataspace,
            self.dataspace_cfg.restricted_fallback,
            self.dataspace_cfg.restricted_public_payload,
            self.dataspace_cfg.public_target_reshuffle,
            self.dataspace_cfg.restricted_target_reshuffle,
        );
    }

    fn target_cap_for_plane(&self, plane: GossipPlane) -> Option<NonZeroUsize> {
        match plane {
            GossipPlane::Public => self.dataspace_cfg.public_target_cap,
            GossipPlane::Restricted => self.dataspace_cfg.restricted_target_cap,
        }
    }

    fn effective_public_target_cap(
        configured_cap: Option<NonZeroUsize>,
        gossip_size: NonZeroU32,
        queue_active_len: usize,
        queue_saturated: bool,
    ) -> Option<NonZeroUsize> {
        let configured_cap = configured_cap?;
        if queue_saturated {
            return None;
        }

        let backlog_threshold = (gossip_size.get() as usize)
            .max(configured_cap.get())
            .saturating_mul(2);
        if queue_active_len >= backlog_threshold {
            None
        } else {
            Some(configured_cap)
        }
    }

    fn targeted_backlog_requires_gossip(gossip_size: NonZeroU32, queue_active_len: usize) -> bool {
        let backlog_threshold = (gossip_size.get() as usize).saturating_mul(2);
        queue_active_len >= backlog_threshold
    }

    fn seed_for_plane(seed: u64, dataspace_id: DataSpaceId, domain: u64) -> u64 {
        splitmix64(seed ^ dataspace_id.as_u64() ^ domain)
    }

    fn initial_target_seed(
        chain_id: &ChainId,
        self_peer_id: &PeerId,
        max_peer_id: &PeerId,
        domain: u64,
    ) -> u64 {
        let material = format!(
            "iroha:tx-gossip-target-seed:v1\n{domain:016x}\n{chain_id}\n{self_peer_id}\n{max_peer_id}"
        );
        let digest = Hash::new(material.as_bytes());
        let mut seed = [0_u8; 8];
        seed.copy_from_slice(&digest.as_ref()[..8]);
        u64::from_le_bytes(seed)
    }

    /// Deterministically shuffle targets by seed and return a capped subset.
    fn select_targets_with_seed(
        mut targets: Vec<PeerId>,
        cap: Option<NonZeroUsize>,
        seed: u64,
    ) -> (Vec<PeerId>, usize) {
        targets.sort();
        targets.dedup();
        let total = targets.len();
        let Some(cap) = cap else {
            return (targets, total);
        };
        let cap = cap.get();
        if total <= cap {
            return (targets, total);
        }
        let mut scored: Vec<(u64, PeerId)> = Vec::with_capacity(total);
        for peer in targets {
            scored.push((Self::peer_target_score(&peer, seed), peer));
        }
        scored.sort_by_key(|(score, _)| *score);
        scored.truncate(cap);
        let mut targets = Vec::with_capacity(scored.len());
        for (_, peer) in scored {
            targets.push(peer);
        }
        (targets, total)
    }

    /// Stable score for a peer keyed by the gossip seed.
    fn peer_target_score(peer_id: &PeerId, seed: u64) -> u64 {
        let mut state = seed;
        let payload = match peer_id.public_key().try_to_bytes() {
            Ok((algorithm, payload)) => {
                state ^= u64::from(algorithm as u8);
                payload
            }
            Err(_) => {
                state ^= u64::from(u8::MAX);
                let marker = peer_id.public_key().to_string();
                for chunk in marker.as_bytes().chunks(8) {
                    let mut buf = [0u8; 8];
                    buf[..chunk.len()].copy_from_slice(chunk);
                    state = splitmix64(state ^ u64::from_le_bytes(buf));
                }
                return splitmix64(state);
            }
        };
        for chunk in payload.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            state = splitmix64(state ^ u64::from_le_bytes(buf));
        }
        splitmix64(state)
    }

    fn restricted_target_plan_with_targets(
        commit_topology: Vec<PeerId>,
        fallback_targets: Vec<PeerId>,
        target_cap: Option<NonZeroUsize>,
        fallback_policy: DataspaceGossipFallback,
        payload_policy: RestrictedPublicPayload,
        tx_count: usize,
        seed: u64,
    ) -> RestrictedTargetPlan {
        let online: BTreeSet<_> = fallback_targets.iter().cloned().collect();
        let mut filtered_commit = Vec::with_capacity(commit_topology.len());
        for peer in commit_topology {
            if online.contains(&peer) {
                filtered_commit.push(peer);
            }
        }
        let commit_topology = filtered_commit;
        let (capped_commit, _) = Self::select_targets_with_seed(commit_topology, target_cap, seed);
        if !capped_commit.is_empty() {
            return RestrictedTargetPlan::Send {
                targets: capped_commit,
                fallback_used: false,
                fallback_surface: None,
                reason: None,
            };
        }

        let (capped_fallback, _) =
            Self::select_targets_with_seed(fallback_targets, target_cap, seed);
        decide_restricted_target_plan(capped_fallback, fallback_policy, payload_policy, tx_count)
    }

    fn restricted_target_plan(
        &self,
        commit_topology: &[PeerId],
        tx_count: usize,
        seed: u64,
        urgent_gossip: bool,
    ) -> RestrictedTargetPlan {
        let fallback_targets: Vec<PeerId> = self.network.online_peers(|online| {
            let mut peers = Vec::with_capacity(online.len());
            for peer in online {
                peers.push(peer.id().clone());
            }
            peers
        });
        Self::restricted_target_plan_with_targets(
            commit_topology.to_vec(),
            fallback_targets,
            if urgent_gossip {
                None
            } else {
                self.dataspace_cfg.restricted_target_cap
            },
            self.dataspace_cfg.restricted_fallback,
            self.dataspace_cfg.restricted_public_payload,
            tx_count,
            seed,
        )
    }

    fn is_transaction_known_locally(
        &self,
        tx_hash: HashOf<SignedTransaction>,
        committed_transactions: &impl TransactionsReadOnly,
    ) -> bool {
        if self.queue.contains_transaction_hash(tx_hash) {
            return true;
        }
        committed_transactions.get(&tx_hash).is_some()
    }

    fn is_transaction_known_locally_cached(
        &self,
        tx_hash: HashOf<SignedTransaction>,
        committed_transactions: &impl TransactionsReadOnly,
    ) -> bool {
        if GOSSIP_KNOWN_TX_HASH_CACHE.with(|cache| cache.borrow().contains(tx_hash)) {
            return true;
        }
        if self.is_transaction_known_locally(tx_hash, committed_transactions) {
            GOSSIP_KNOWN_TX_HASH_CACHE.with(|cache| cache.borrow_mut().remember(tx_hash));
            return true;
        }
        false
    }

    fn handle_transaction_gossip(&self, gossip: Arc<TransactionGossip>) {
        match Arc::try_unwrap(gossip) {
            Ok(owned) => self.handle_transaction_gossip_owned(owned),
            Err(shared) => self.handle_transaction_gossip_shared(shared.as_ref()),
        }
    }

    fn reject_oversized_incoming_batch(
        &self,
        plane: GossipPlane,
        transaction_count: usize,
    ) -> bool {
        let max_transactions = self.gossip_size.get() as usize;
        if transaction_count <= max_transactions {
            return false;
        }
        iroha_logger::warn!(
            transaction_count,
            max_transactions,
            "dropping transaction gossip batch above the configured transaction-count limit"
        );
        self.record_drop_metric(
            plane,
            DataSpaceId::UNIVERSAL,
            &[],
            "transaction_count_limit",
            false,
            None,
            &[],
            self.target_cap_for_plane(plane),
            transaction_count,
            0,
        );
        true
    }

    fn reject_invalid_incoming_batch_shape(
        &self,
        plane: GossipPlane,
        transaction_count: usize,
        route_count: usize,
        plan_count: usize,
    ) -> bool {
        if self.reject_oversized_incoming_batch(plane, transaction_count) {
            return true;
        }
        if route_count == 0 {
            iroha_logger::warn!("dropping transaction gossip without routing metadata");
            self.record_drop_metric(
                plane,
                DataSpaceId::UNIVERSAL,
                &[],
                "missing_routes",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                transaction_count,
                0,
            );
            return true;
        }
        if route_count > transaction_count || plan_count > transaction_count {
            let reason = match (
                route_count > transaction_count,
                plan_count > transaction_count,
            ) {
                (true, true) => "extra_route_and_plan_metadata",
                (true, false) => "extra_route_metadata",
                (false, true) => "extra_plan_metadata",
                (false, false) => {
                    unreachable!("extra metadata guard only runs on overlong vectors")
                }
            };
            iroha_logger::warn!(
                routes = route_count,
                plans = plan_count,
                txs = transaction_count,
                reason,
                "dropping transaction gossip with unpaired routing metadata"
            );
            self.record_drop_metric(
                plane,
                DataSpaceId::UNIVERSAL,
                &[],
                reason,
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                transaction_count,
                0,
            );
            return true;
        }
        if route_count != transaction_count {
            iroha_logger::warn!(
                routes = route_count,
                txs = transaction_count,
                "transaction gossip route/tx length mismatch; dropping entries with missing metadata"
            );
        }
        if plan_count != transaction_count {
            iroha_logger::warn!(
                plans = plan_count,
                txs = transaction_count,
                "transaction gossip plan/tx length mismatch; dropping entries with missing metadata"
            );
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn validated_incoming_route_plan(
        &self,
        plane: GossipPlane,
        index: usize,
        routes: &[GossipRoute],
        plans: &[RoutingPlan],
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
        active_lane_ids: Option<&BTreeSet<LaneId>>,
        lane_config: &LaneGeometry,
    ) -> Option<(GossipRoute, RoutingPlan)> {
        let Some(route) = routes.get(index).copied() else {
            iroha_logger::warn!("route metadata missing for transaction gossip entry");
            self.record_drop_metric(
                plane,
                DataSpaceId::UNIVERSAL,
                &[],
                "missing_route_entry",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        };
        let Some(plan) = plans.get(index).cloned() else {
            iroha_logger::warn!("routing plan metadata missing for transaction gossip entry");
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                "missing_plan_entry",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        };
        if plan.coordinator_route() != RoutingDecision::new(route.lane_id, route.dataspace_id) {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                dataspace_id = %route.dataspace_id,
                "dropping transaction gossip entry due to route/plan coordinator mismatch"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                "route_plan_mismatch",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        }
        if let Err(reason) = validate_route(lane_catalog, dataspace_catalog, active_lane_ids, route)
        {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                dataspace_id = %route.dataspace_id,
                reason,
                "dropping transaction gossip entry due to invalid route"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                reason,
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        }
        if let Err(reason) = validate_advertised_routing_plan(
            lane_catalog,
            dataspace_catalog,
            active_lane_ids,
            &plan,
        ) {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                dataspace_id = %route.dataspace_id,
                reason,
                "dropping transaction gossip entry due to invalid routing plan"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                reason,
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        }
        let expected_plane = dataspace_plane(lane_config, route.dataspace_id).or_else(|| {
            (!self.dataspace_cfg.drop_unknown_dataspace).then_some(GossipPlane::Restricted)
        });
        let Some(expected_plane) = expected_plane else {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                dataspace_id = %route.dataspace_id,
                "dropping transaction gossip entry due to unknown dataspace"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                "unknown_dataspace",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        };
        if plane == GossipPlane::Restricted && route.dataspace_id == DataSpaceId::UNIVERSAL {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                "restricted plane reported universal dataspace; dropping entry"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                "restricted_universal_dataspace",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        }
        if expected_plane != plane {
            iroha_logger::warn!(
                lane_id = %route.lane_id,
                dataspace_id = %route.dataspace_id,
                plane = ?plane,
                expected_plane = ?expected_plane,
                "dropping transaction gossip entry due to plane mismatch"
            );
            self.record_drop_metric(
                plane,
                route.dataspace_id,
                &[route.lane_id],
                "plane_mismatch",
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return None;
        }
        Some((route, plan))
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn enqueue_gossip_acceptance(
        &self,
        accepted: Result<AcceptedTransaction<'static>, AcceptTransactionFail>,
        state: &State,
        route: GossipRoute,
        advertised_plan: RoutingPlan,
        tx_hash: HashOf<SignedTransaction>,
        plane: GossipPlane,
        payload: Option<Arc<Vec<u8>>>,
    ) {
        let tx = match accepted {
            Ok(tx) => tx,
            Err(err) => {
                iroha_logger::error!(%err, "Transaction rejected");
                return;
            }
        };
        let advertised_route = RoutingDecision::new(route.lane_id, route.dataspace_id);
        let local_plan = match self.queue.route_plan_for_gossip_with_state(&tx, state) {
            Ok(plan) => plan,
            Err(err) => {
                iroha_logger::warn!(
                    %tx_hash,
                    reason = %err,
                    reason_label = err.as_label(),
                    "dropping transaction gossip entry due to unresolved local route"
                );
                self.record_drop_metric(
                    plane,
                    route.dataspace_id,
                    &[route.lane_id],
                    "route_unresolved",
                    false,
                    None,
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                return;
            }
        };
        let local_route = local_plan.coordinator_route();
        if local_route != advertised_route {
            iroha_logger::warn!(
                %tx_hash,
                advertised_lane_id = %route.lane_id,
                advertised_dataspace_id = %route.dataspace_id,
                expected_lane_id = %local_route.lane_id,
                expected_dataspace_id = %local_route.dataspace_id,
                "dropping transaction gossip entry due to routing mismatch"
            );
            self.record_drop_metric(
                plane,
                local_route.dataspace_id,
                &[local_route.lane_id],
                DROP_REASON_ROUTE_MISMATCH,
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return;
        }
        if local_plan != advertised_plan {
            iroha_logger::warn!(
                %tx_hash,
                advertised_digest = %advertised_plan.digest(),
                expected_digest = %local_plan.digest(),
                "dropping transaction gossip entry due to routing plan mismatch"
            );
            self.record_drop_metric(
                plane,
                local_route.dataspace_id,
                &[local_route.lane_id],
                DROP_REASON_ROUTE_MISMATCH,
                false,
                None,
                &[],
                self.target_cap_for_plane(plane),
                1,
                0,
            );
            return;
        }
        match self
            .queue
            .push_with_gossip_payload_with_state_and_routing_plan(tx, state, local_plan, payload)
        {
            Ok(()) => iroha_logger::debug!(%tx_hash, "transaction enqueued from gossip"),
            Err(crate::queue::Failure {
                tx,
                err: crate::queue::Error::InBlockchain,
            }) => iroha_logger::debug!(
                tx = %tx.hash(),
                "Transaction already in blockchain, ignoring..."
            ),
            Err(crate::queue::Failure {
                tx,
                err: crate::queue::Error::IsInQueue,
            }) => iroha_logger::trace!(
                tx = %tx.hash(),
                "Transaction already in the queue, ignoring..."
            ),
            Err(crate::queue::Failure {
                tx,
                err: crate::queue::Error::NexusFeeAdmissionRejected { code, reason },
            }) => {
                iroha_logger::debug!(
                    tx = %tx.hash(),
                    code = %code,
                    reason,
                    "Dropping gossiped transaction rejected by Nexus fee admission"
                );
                self.record_drop_metric(
                    plane,
                    local_route.dataspace_id,
                    &[local_route.lane_id],
                    "nexus_fee_rejected",
                    false,
                    None,
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
            }
            Err(crate::queue::Failure {
                tx,
                err: crate::queue::Error::NexusFeeAdmissionConfigInvalid { code, reason },
            }) => {
                iroha_logger::warn!(
                    tx = %tx.hash(),
                    code = %code,
                    reason,
                    "Dropping gossiped transaction due to invalid Nexus fee configuration"
                );
                self.record_drop_metric(
                    plane,
                    local_route.dataspace_id,
                    &[local_route.lane_id],
                    "nexus_fee_config_invalid",
                    false,
                    None,
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
            }
            Err(crate::queue::Failure { tx, err }) => {
                if matches!(err, crate::queue::Error::Full) {
                    iroha_logger::debug!(
                        tx = %tx.hash(),
                        "queue rejected gossiped transaction due to backpressure"
                    );
                } else {
                    iroha_logger::error!(?err, tx = %tx.hash(), "Failed to enqueue transaction.");
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_transaction_gossip_owned(
        &self,
        TransactionGossip {
            txs,
            routes,
            plans,
            plane,
        }: TransactionGossip,
    ) {
        iroha_logger::debug!(size = txs.len(), "received transaction gossip batch");
        let batch_txs = txs.len();
        if self.reject_invalid_incoming_batch_shape(plane, batch_txs, routes.len(), plans.len()) {
            return;
        }

        let nexus = self.state.nexus_snapshot();
        let lane_catalog = nexus.lane_catalog.clone();
        let dataspace_catalog = nexus.dataspace_catalog.clone();
        let lane_config = nexus.lane_config.clone();
        let (max_clock_drift, tx_limits) = {
            let world_view = self.state.world_view();
            let params = &world_view.parameters;
            (params.sumeragi().max_clock_drift(), params.transaction())
        };
        let crypto_cfg = self.state.crypto();
        let mut batch_seen_hashes = HashSet::with_capacity(batch_txs);
        let state = self.state.as_ref();
        let committed_transactions = state.transactions.view();
        let ed25519_batch_cap = self.state.pipeline.signature_batch_max_ed25519;
        let stateless_cache_cap = self.state.pipeline.stateless_cache_cap;
        let active_lane_ids = active_gossip_lane_ids(state, &nexus);

        struct MaterializedGossipCandidate {
            entrypoint: TransactionEntrypoint,
            payload: Arc<Vec<u8>>,
            entrypoint_hash: HashOf<TransactionEntrypoint>,
            route: GossipRoute,
            plan: RoutingPlan,
            tx_hash: HashOf<SignedTransaction>,
            prepared: Option<PreparedTransactionMetadata>,
            ed25519_prechecked: bool,
            precheck_rejection: Option<AcceptTransactionFail>,
        }

        let mut materialized = Vec::with_capacity(batch_txs);
        for (idx, tx) in txs.into_iter().enumerate() {
            let Some((route, plan)) = self.validated_incoming_route_plan(
                plane,
                idx,
                &routes,
                &plans,
                &lane_catalog,
                &dataspace_catalog,
                active_lane_ids.as_ref(),
                &lane_config,
            ) else {
                continue;
            };

            let tx_hash = tx.hash();
            if !batch_seen_hashes.insert(tx_hash.clone()) {
                crate::sumeragi::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            if self.is_transaction_known_locally_cached(tx_hash, &committed_transactions) {
                crate::sumeragi::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            let entrypoint_hash = tx.hash_as_entrypoint();
            let (entrypoint, payload) = match tx.into_entrypoint_with_payload() {
                Ok(decoded) => decoded,
                Err(err) => {
                    iroha_logger::warn!(
                        %tx_hash,
                        ?err,
                        "dropping transaction gossip entry due to entrypoint decode failure"
                    );
                    self.record_drop_metric(
                        plane,
                        route.dataspace_id,
                        &[route.lane_id],
                        "entrypoint_decode",
                        false,
                        None,
                        &[],
                        self.target_cap_for_plane(plane),
                        1,
                        0,
                    );
                    continue;
                }
            };
            let prepared = match &entrypoint {
                TransactionEntrypoint::External(signed) => {
                    Some(AcceptedTransaction::prepare_gossip_signed_metadata(
                        signed,
                        entrypoint_hash,
                        Arc::clone(&payload),
                    ))
                }
                _ => None,
            };
            materialized.push(MaterializedGossipCandidate {
                entrypoint,
                payload,
                entrypoint_hash,
                route,
                plan,
                tx_hash,
                prepared,
                ed25519_prechecked: false,
                precheck_rejection: None,
            });
        }

        if stateless_cache_cap > 0 && !materialized.is_empty() {
            let cache_context = StatelessValidationContext::new(
                self.chain_id.clone(),
                u64::try_from(max_clock_drift.as_millis()).unwrap_or(u64::MAX),
                tx_limits,
                crypto_cfg.allowed_signing.clone(),
            );
            let cache_now_ms = TimeSource::new_system().get_unix_time().as_millis();
            let mut cache = state.stateless_validation_cache().lock();
            cache.set_cap(stateless_cache_cap);
            cache.ensure_context(cache_context);
            for candidate in &mut materialized {
                let Some(prepared) = candidate.prepared.as_ref() else {
                    continue;
                };
                if prepared.single_ed25519_key.is_some()
                    && cache.get_ok(&prepared.signed_hash, cache_now_ms)
                {
                    candidate.ed25519_prechecked = true;
                }
            }
        }

        if ed25519_batch_cap > 0 {
            #[derive(Clone, Copy)]
            struct Ed25519BatchItem {
                idx: usize,
            }

            fn verify_ed25519_batch_slices<'a>(
                messages: &[&'a [u8]],
                signatures: &[&'a [u8]],
                public_keys: &[iroha_crypto::Ed25519ParsedPublicKey],
                scratch: &mut iroha_crypto::Ed25519BatchScratch<'a>,
            ) -> Result<(), iroha_crypto::Error> {
                iroha_crypto::ed25519_verify_batch_preparsed_deterministic_with_scratch(
                    messages,
                    signatures,
                    public_keys,
                    [0; 32],
                    scratch,
                )
            }

            fn signature_error(tx: &SignedTransaction, detail: String) -> AcceptTransactionFail {
                AcceptTransactionFail::SignatureVerification(SignatureVerificationFail::new(
                    tx.signature().clone(),
                    SignatureRejectionCode::InvalidSignature,
                    detail,
                ))
            }

            let mut batch_items = Vec::new();
            let mut messages = Vec::new();
            let mut signatures = Vec::new();
            let mut public_keys = Vec::new();
            for (idx, candidate) in materialized.iter().enumerate() {
                if candidate.ed25519_prechecked {
                    continue;
                }
                let TransactionEntrypoint::External(signed) = &candidate.entrypoint else {
                    continue;
                };
                let signature = signed.signature().payload().payload();
                if signature.len() != crate::tx::ED25519_SIGNATURE_LENGTH {
                    continue;
                }
                let Some(prepared) = candidate.prepared.as_ref() else {
                    continue;
                };
                let Some(public_key) = prepared.single_ed25519_key else {
                    continue;
                };
                let message: &[u8] = prepared.payload_hash.as_ref();
                batch_items.push(Ed25519BatchItem { idx });
                messages.push(message);
                signatures.push(signature);
                public_keys.push(public_key);
            }
            let mut scratch = iroha_crypto::Ed25519BatchScratch::default();
            let mut prechecked_indices = Vec::new();
            let mut precheck_rejections = Vec::new();
            for range_start in (0..batch_items.len()).step_by(ed25519_batch_cap) {
                let range_end = range_start
                    .saturating_add(ed25519_batch_cap)
                    .min(batch_items.len());
                let batch = &batch_items[range_start..range_end];
                let batch_messages = &messages[range_start..range_end];
                let batch_signatures = &signatures[range_start..range_end];
                let batch_public_keys = &public_keys[range_start..range_end];
                let batch_result = verify_ed25519_batch_slices(
                    batch_messages,
                    batch_signatures,
                    batch_public_keys,
                    &mut scratch,
                )
                .map_err(|err| {
                    iroha_crypto::ed25519_first_bad_preparsed_deterministic_with_scratch(
                        batch_messages,
                        batch_signatures,
                        batch_public_keys,
                        [0; 32],
                        &mut scratch,
                    )
                    .map_or_else(|| (0, err.to_string()), |bad| bad)
                });
                match batch_result {
                    Ok(()) => prechecked_indices.extend(batch.iter().map(|item| item.idx)),
                    Err((relative_idx, detail)) => {
                        if let Some(item) = batch.get(relative_idx)
                            && let TransactionEntrypoint::External(signed) =
                                &materialized[item.idx].entrypoint
                        {
                            precheck_rejections.push((item.idx, signature_error(signed, detail)));
                        }
                    }
                }
            }
            drop(batch_items);
            drop(messages);
            drop(signatures);
            drop(public_keys);

            for idx in prechecked_indices {
                materialized[idx].ed25519_prechecked = true;
            }
            for (idx, err) in precheck_rejections {
                materialized[idx].precheck_rejection = Some(err);
            }
        }

        for mut candidate in materialized {
            let route = candidate.route;
            let advertised_plan = candidate.plan;
            let tx_hash = candidate.tx_hash;
            let payload = Some(Arc::clone(&candidate.payload));
            let accepted = if let Some(err) = candidate.precheck_rejection.take() {
                Err(err)
            } else {
                AcceptedTransaction::accept_gossip_entrypoint_with_payload_and_prepared_metadata(
                    candidate.entrypoint,
                    Arc::clone(&candidate.payload),
                    candidate.entrypoint_hash,
                    &self.chain_id,
                    max_clock_drift,
                    tx_limits,
                    crypto_cfg.as_ref(),
                    candidate.prepared.as_ref(),
                    candidate.ed25519_prechecked,
                )
            };
            self.enqueue_gossip_acceptance(
                accepted,
                state,
                route,
                advertised_plan,
                tx_hash,
                plane,
                payload,
            );
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_transaction_gossip_shared(&self, gossip: &TransactionGossip) {
        let txs = &gossip.txs;
        let routes = &gossip.routes;
        let plans = &gossip.plans;
        let plane = gossip.plane;

        iroha_logger::debug!(size = txs.len(), "received transaction gossip batch");
        let batch_txs = txs.len();
        if self.reject_invalid_incoming_batch_shape(plane, batch_txs, routes.len(), plans.len()) {
            return;
        }

        let nexus = self.state.nexus_snapshot();
        let lane_catalog = nexus.lane_catalog.clone();
        let dataspace_catalog = nexus.dataspace_catalog.clone();
        let lane_config = nexus.lane_config.clone();
        let (max_clock_drift, tx_limits) = {
            let world_view = self.state.world_view();
            let params = &world_view.parameters;
            (params.sumeragi().max_clock_drift(), params.transaction())
        };
        let crypto_cfg = self.state.crypto();
        let mut batch_seen_hashes = HashSet::with_capacity(batch_txs);
        let state = self.state.as_ref();
        let committed_transactions = state.transactions.view();
        let active_lane_ids = active_gossip_lane_ids(state, &nexus);

        for (idx, tx) in txs.iter().enumerate() {
            let Some((route, advertised_plan)) = self.validated_incoming_route_plan(
                plane,
                idx,
                routes,
                plans,
                &lane_catalog,
                &dataspace_catalog,
                active_lane_ids.as_ref(),
                &lane_config,
            ) else {
                continue;
            };

            let tx_hash = tx.hash();
            if !batch_seen_hashes.insert(tx_hash.clone()) {
                crate::sumeragi::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            if self.is_transaction_known_locally_cached(tx_hash, &committed_transactions) {
                crate::sumeragi::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            let entrypoint_hash = tx.hash_as_entrypoint();
            let entrypoint = match tx.materialize_entrypoint() {
                Ok(entrypoint) => (*entrypoint).clone(),
                Err(err) => {
                    iroha_logger::warn!(
                        %tx_hash,
                        ?err,
                        "dropping transaction gossip entry due to invalid entrypoint payload"
                    );
                    self.record_drop_metric(
                        plane,
                        route.dataspace_id,
                        &[route.lane_id],
                        "invalid_entrypoint_payload",
                        false,
                        None,
                        &[],
                        self.target_cap_for_plane(plane),
                        1,
                        0,
                    );
                    continue;
                }
            };
            let payload = tx.payload();
            let accepted = AcceptedTransaction::accept_gossip_entrypoint_with_payload(
                entrypoint,
                Arc::clone(&payload),
                entrypoint_hash,
                &self.chain_id,
                max_clock_drift,
                tx_limits,
                crypto_cfg.as_ref(),
            );
            self.enqueue_gossip_acceptance(
                accepted,
                state,
                route,
                advertised_plan,
                tx_hash,
                plane,
                Some(payload),
            );
        }
    }
}

fn decide_restricted_target_plan(
    fallback_targets: Vec<PeerId>,
    fallback_policy: DataspaceGossipFallback,
    payload_policy: RestrictedPublicPayload,
    tx_count: usize,
) -> RestrictedTargetPlan {
    match fallback_policy {
        DataspaceGossipFallback::Drop => RestrictedTargetPlan::Drop {
            reason: DROP_REASON_NO_RESTRICTED_TARGETS,
            fallback_used: false,
            fallback_surface: None,
            targets: fallback_targets,
        },
        DataspaceGossipFallback::UsePublicOverlay => {
            if fallback_targets.is_empty() {
                iroha_logger::warn!(tx_count, "restricted gossip fallback found no online peers");
                return RestrictedTargetPlan::Drop {
                    reason: DROP_REASON_NO_RESTRICTED_TARGETS,
                    fallback_used: true,
                    fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
                    targets: fallback_targets,
                };
            }
            match payload_policy {
                RestrictedPublicPayload::Forward => {
                    iroha_logger::warn!(
                        tx_count,
                        targets = fallback_targets.len(),
                        "restricted gossip forwarded to public overlay per configuration"
                    );
                    RestrictedTargetPlan::Send {
                        targets: fallback_targets,
                        fallback_used: true,
                        fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
                        reason: Some(OUTCOME_PUBLIC_OVERLAY_FORWARD),
                    }
                }
                RestrictedPublicPayload::Refuse => {
                    iroha_logger::warn!(
                        tx_count,
                        targets = fallback_targets.len(),
                        "restricted gossip fallback refused due to overlay policy"
                    );
                    RestrictedTargetPlan::Drop {
                        reason: DROP_REASON_PUBLIC_OVERLAY_REFUSED,
                        fallback_used: true,
                        fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
                        targets: fallback_targets,
                    }
                }
            }
        }
    }
}

fn validate_route(
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    active_lane_ids: Option<&BTreeSet<LaneId>>,
    route: GossipRoute,
) -> Result<(), &'static str> {
    let resolved = resolve_routing_decision(
        RoutingDecision::new(route.lane_id, route.dataspace_id),
        lane_catalog,
        dataspace_catalog,
    )
    .map_err(|err| err.as_label())?;
    if let Some(active_lane_ids) = active_lane_ids
        && !active_lane_ids.contains(&resolved.lane_id)
    {
        return Err(DROP_REASON_INACTIVE_LANE);
    }
    Ok(())
}

fn validate_advertised_routing_plan(
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    active_lane_ids: Option<&BTreeSet<LaneId>>,
    plan: &RoutingPlan,
) -> Result<(), &'static str> {
    let resolved =
        resolve_routing_plan_against_catalogs(plan.clone(), lane_catalog, dataspace_catalog)
            .map_err(|err| err.as_label())?;
    if resolved != *plan {
        return Err(DROP_REASON_NONCANONICAL_ROUTING_PLAN);
    }
    if let Some(active_lane_ids) = active_lane_ids {
        for leg in resolved.legs() {
            if !active_lane_ids.contains(&leg.route.lane_id) {
                return Err(DROP_REASON_INACTIVE_LANE);
            }
        }
    }
    Ok(())
}

fn dataspace_plane(lane_config: &LaneGeometry, dataspace_id: DataSpaceId) -> Option<GossipPlane> {
    let mut plane: Option<GossipPlane> = None;
    for entry in lane_config.entries() {
        if entry.dataspace_id != dataspace_id {
            continue;
        }
        let entry_plane = match entry.visibility {
            LaneVisibility::Public => GossipPlane::Public,
            LaneVisibility::Restricted => GossipPlane::Restricted,
        };
        plane = match plane {
            Some(GossipPlane::Restricted) => Some(GossipPlane::Restricted),
            Some(GossipPlane::Public) if entry_plane == GossipPlane::Restricted => {
                Some(GossipPlane::Restricted)
            }
            Some(existing) => Some(existing),
            None => Some(entry_plane),
        };
        if entry_plane == GossipPlane::Restricted {
            break;
        }
    }
    plane
}

pub(crate) fn gossip_plane_label(plane: GossipPlane) -> &'static str {
    match plane {
        GossipPlane::Public => "public",
        GossipPlane::Restricted => "restricted",
    }
}

#[cfg(test)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn dataspace_label(dataspace: DataSpaceId) -> String {
    dataspace.as_u64().to_string()
}

/// Message for gossiping batches of transactions.
#[derive(Debug, Clone)]
pub struct TransactionGossip {
    /// Batch of transactions.
    pub txs: Vec<GossipTransaction>,
    /// Routing metadata aligned with `txs`.
    pub routes: Vec<GossipRoute>,
    /// Full routing plans aligned with `txs`.
    pub plans: Vec<RoutingPlan>,
    /// Visibility plane this batch targets.
    pub plane: GossipPlane,
}

impl TransactionGossip {
    /// Constructor.
    pub fn new(txs: Vec<AcceptedTransaction<'static>>) -> Self {
        let mut gossip_txs = Vec::with_capacity(txs.len());
        gossip_txs.extend(txs.into_iter().map(GossipTransaction::new));
        Self {
            // Converting into non-accepted transaction because it's not possible
            // to guarantee that the sending peer checked transaction limits
            txs: gossip_txs,
            routes: Vec::new(),
            plans: Vec::new(),
            plane: GossipPlane::Public,
        }
    }
}

fn transaction_gossip_sequence_limit() -> usize {
    usize::try_from(TRANSACTION_GOSSIP_MAX_SIZE.get())
        .expect("the u32 transaction gossip limit must fit usize")
}

fn ensure_transaction_gossip_sequence_len(length: usize) -> Result<(), ncore::Error> {
    let limit = transaction_gossip_sequence_limit();
    if length <= limit {
        return Ok(());
    }
    Err(ncore::Error::SequenceLengthExceeded {
        length: u64::try_from(length).map_err(|_| ncore::Error::LengthMismatch)?,
        limit: u64::try_from(limit).map_err(|_| ncore::Error::LengthMismatch)?,
    })
}

fn len_prefixed_field_payload(bytes: &[u8], offset: usize) -> Result<(&[u8], usize), ncore::Error> {
    let field = bytes.get(offset..).ok_or(ncore::Error::LengthMismatch)?;
    let (field_len, header_len) = ncore::read_len_from_slice(field)?;
    let payload_start = offset
        .checked_add(header_len)
        .ok_or(ncore::Error::LengthMismatch)?;
    let payload_end = payload_start
        .checked_add(field_len)
        .ok_or(ncore::Error::LengthMismatch)?;
    let payload = bytes
        .get(payload_start..payload_end)
        .ok_or(ncore::Error::LengthMismatch)?;
    Ok((payload, payload_end))
}

fn decode_len_prefixed_field<T>(bytes: &[u8], offset: usize) -> Result<(T, usize), ncore::Error>
where
    T: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
{
    let (payload, payload_end) = len_prefixed_field_payload(bytes, offset)?;
    let (value, used) = ncore::decode_field_canonical::<T>(payload)?;
    if used != payload.len() {
        return Err(ncore::Error::LengthMismatch);
    }
    Ok((value, payload_end))
}

fn decode_bounded_len_prefixed_sequence<T>(
    bytes: &[u8],
    offset: usize,
) -> Result<(Vec<T>, usize), ncore::Error>
where
    T: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
{
    let (payload, payload_end) = len_prefixed_field_payload(bytes, offset)?;
    let (sequence_len, _) = ncore::inspect_seq_len_slice(payload)?;
    ensure_transaction_gossip_sequence_len(sequence_len)?;
    let (value, used) = ncore::decode_field_canonical::<Vec<T>>(payload)?;
    if used != payload.len() {
        return Err(ncore::Error::LengthMismatch);
    }
    Ok((value, payload_end))
}

fn decode_transaction_gossip_payload(
    bytes: &[u8],
) -> Result<(TransactionGossip, usize), ncore::Error> {
    let (txs, offset) = decode_bounded_len_prefixed_sequence::<GossipTransaction>(bytes, 0)?;
    let (routes, offset) = decode_bounded_len_prefixed_sequence::<GossipRoute>(bytes, offset)?;
    let (plans, offset) = decode_bounded_len_prefixed_sequence::<RoutingPlan>(bytes, offset)?;
    let (plane, offset) = decode_len_prefixed_field::<GossipPlane>(bytes, offset)?;
    Ok((
        TransactionGossip {
            txs,
            routes,
            plans,
            plane,
        },
        offset,
    ))
}

impl NoritoSerialize for TransactionGossip {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), ncore::Error> {
        ensure_transaction_gossip_sequence_len(self.txs.len())?;
        ensure_transaction_gossip_sequence_len(self.routes.len())?;
        ensure_transaction_gossip_sequence_len(self.plans.len())?;
        let mut tmp = ncore::DeriveSmallBuf::new();
        ncore::write_len_prefixed_exact(writer, &self.txs, &mut tmp)?;
        ncore::write_len_prefixed_exact(writer, &self.routes, &mut tmp)?;
        ncore::write_len_prefixed_exact(writer, &self.plans, &mut tmp)?;
        ncore::write_len_prefixed_exact(writer, &self.plane, &mut tmp)?;
        Ok(())
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.encoded_len_exact()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        let limit = transaction_gossip_sequence_limit();
        if self.txs.len() > limit || self.routes.len() > limit || self.plans.len() > limit {
            return None;
        }
        let txs_payload_len = gossip_vec_payload_len_cached(self.txs.iter())
            .or_else(|| gossip_vec_payload_len_exact(self.txs.iter()))?;
        let routes_payload_len = gossip_routes_payload_len(self.routes.len())?;
        let plans_payload_len = gossip_encoded_vec_payload_len_exact(self.plans.iter())?;
        gossip_message_encoded_len(txs_payload_len, routes_payload_len, plans_payload_len)
    }
}

impl<'a> NoritoDeserialize<'a> for TransactionGossip {
    fn deserialize(archived: &'a ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("decode transaction gossip")
    }

    fn try_deserialize(archived: &'a ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        let ptr = core::ptr::from_ref(archived).cast::<u8>();
        let bytes = ncore::payload_slice_from_ptr(ptr)?;
        let (message, consumed) = decode_transaction_gossip_payload(bytes)?;
        ncore::note_payload_access(bytes, consumed);
        Ok(message)
    }
}

impl<'a> ncore::DecodeFromSlice<'a> for TransactionGossip {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), ncore::Error> {
        decode_transaction_gossip_payload(bytes)
    }
}

/// Gossip payload wrapper for transaction entrypoints.
#[derive(Debug)]
pub struct GossipTransaction {
    entrypoint: Arc<OnceLock<Arc<TransactionEntrypoint>>>,
    encoded: Arc<Vec<u8>>,
    tx_hash: HashOf<SignedTransaction>,
}

impl Clone for GossipTransaction {
    fn clone(&self) -> Self {
        Self {
            entrypoint: Arc::clone(&self.entrypoint),
            encoded: Arc::clone(&self.encoded),
            tx_hash: self.tx_hash,
        }
    }
}

const GOSSIP_TX_DECODE_CACHE_LIMIT: usize = 2048;
const GOSSIP_TX_DECODE_CACHE_BYTE_LIMIT: usize = 8 * 1024 * 1024;
const GOSSIP_KNOWN_TX_HASH_CACHE_LIMIT: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GossipTxDecodeCacheKey {
    len: u32,
    prefix: u128,
    suffix: u128,
}

impl GossipTxDecodeCacheKey {
    fn from_bytes(bytes: &[u8]) -> Self {
        let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        let mut prefix_bytes = [0u8; 16];
        let mut suffix_bytes = [0u8; 16];

        let prefix_len = bytes.len().min(prefix_bytes.len());
        prefix_bytes[..prefix_len].copy_from_slice(&bytes[..prefix_len]);

        let suffix_len = bytes.len().min(suffix_bytes.len());
        if suffix_len > 0 {
            suffix_bytes[..suffix_len].copy_from_slice(&bytes[bytes.len() - suffix_len..]);
        }

        Self {
            len,
            prefix: u128::from_le_bytes(prefix_bytes),
            suffix: u128::from_le_bytes(suffix_bytes),
        }
    }
}

struct GossipTxDecodeCacheEntry {
    encoded: Arc<Vec<u8>>,
    tx_hash: HashOf<SignedTransaction>,
    consumed: usize,
}

struct GossipTxDecodeCache {
    map: HashMap<GossipTxDecodeCacheKey, GossipTxDecodeCacheEntry>,
    bytes: usize,
    count_limit: usize,
    byte_limit: usize,
}

impl GossipTxDecodeCache {
    fn new() -> Self {
        Self::with_limits(
            GOSSIP_TX_DECODE_CACHE_LIMIT,
            GOSSIP_TX_DECODE_CACHE_BYTE_LIMIT,
        )
    }

    fn with_limits(count_limit: usize, byte_limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            bytes: 0,
            count_limit,
            byte_limit,
        }
    }

    fn get(&self, key: &GossipTxDecodeCacheKey) -> Option<&GossipTxDecodeCacheEntry> {
        self.map.get(key)
    }

    fn insert(&mut self, key: GossipTxDecodeCacheKey, entry: GossipTxDecodeCacheEntry) {
        let entry_len = entry.encoded.len();
        if entry_len > self.byte_limit {
            if let Some(previous) = self.map.remove(&key) {
                self.bytes = self.bytes.saturating_sub(previous.encoded.len());
            }
            return;
        }
        if let Some(previous) = self.map.remove(&key) {
            self.bytes = self.bytes.saturating_sub(previous.encoded.len());
        }
        if self.map.len() >= self.count_limit
            || self.bytes.saturating_add(entry_len) > self.byte_limit
        {
            // Simple bounded cache: clear rather than paying LRU bookkeeping cost.
            self.map.clear();
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(entry_len);
        self.map.insert(key, entry);
    }
}

thread_local! {
    static GOSSIP_TX_DECODE_CACHE: RefCell<GossipTxDecodeCache> =
        RefCell::new(GossipTxDecodeCache::new());
}

#[derive(Default)]
struct GossipKnownTxHashCache {
    known: HashMap<HashOf<SignedTransaction>, ()>,
}

impl GossipKnownTxHashCache {
    fn contains(&self, tx_hash: HashOf<SignedTransaction>) -> bool {
        self.known.contains_key(&tx_hash)
    }

    fn remember(&mut self, tx_hash: HashOf<SignedTransaction>) {
        if self.known.len() >= GOSSIP_KNOWN_TX_HASH_CACHE_LIMIT {
            // Simple bounded cache: clear when full to keep overhead predictable.
            self.known.clear();
        }
        self.known.insert(tx_hash, ());
    }
}

thread_local! {
    static GOSSIP_KNOWN_TX_HASH_CACHE: RefCell<GossipKnownTxHashCache> =
        RefCell::new(GossipKnownTxHashCache::default());
}

fn framed_payload_len(payload_len: usize, align: usize) -> Option<usize> {
    let padding = if align <= 1 {
        0
    } else {
        let rem = ncore::Header::SIZE % align;
        if rem == 0 { 0 } else { align - rem }
    };
    ncore::Header::SIZE
        .checked_add(padding)?
        .checked_add(payload_len)
}

struct FramedPrefixInfo {
    consumed: usize,
}

fn framed_prefix_info<T: NoritoSerialize>(bytes: &[u8]) -> Result<FramedPrefixInfo, ncore::Error> {
    const LEN_OFF: usize = 4 + 1 + 1 + 16 + 1;

    if bytes.len() < ncore::Header::SIZE {
        return Err(ncore::Error::LengthMismatch);
    }
    if bytes[..4] != ncore::MAGIC {
        return Err(ncore::Error::InvalidMagic);
    }
    if bytes.get(4) != Some(&ncore::VERSION_MAJOR) {
        return Err(ncore::Error::UnsupportedVersion {
            found: bytes[4],
            expected: ncore::VERSION_MAJOR,
        });
    }
    if bytes.get(5) != Some(&ncore::VERSION_MINOR) {
        return Err(ncore::Error::UnsupportedMinorVersion {
            found: bytes[5],
            supported: ncore::VERSION_MINOR,
        });
    }
    let schema = bytes.get(6..22).ok_or(ncore::Error::LengthMismatch)?;
    if schema != <T as NoritoSerialize>::schema_hash().as_slice() {
        return Err(ncore::Error::SchemaMismatch);
    }
    let compression = *bytes.get(22).ok_or(ncore::Error::LengthMismatch)?;
    if compression != ncore::Compression::None as u8 {
        return Err(ncore::Error::unsupported_compression_with(
            compression,
            &[ncore::Compression::None],
        ));
    }
    let len_bytes = bytes
        .get(LEN_OFF..LEN_OFF + 8)
        .ok_or(ncore::Error::LengthMismatch)?;
    let mut length = [0u8; 8];
    length.copy_from_slice(len_bytes);
    let payload_len =
        usize::try_from(u64::from_le_bytes(length)).map_err(|_| ncore::Error::LengthMismatch)?;
    let _padding = if ncore::archived_payload_align::<T>() <= 1 {
        0
    } else {
        let rem = ncore::Header::SIZE % ncore::archived_payload_align::<T>();
        if rem == 0 {
            0
        } else {
            ncore::archived_payload_align::<T>() - rem
        }
    };
    let consumed = framed_payload_len(payload_len, ncore::archived_payload_align::<T>())
        .filter(|size| *size <= bytes.len())
        .ok_or(ncore::Error::LengthMismatch)?;
    let _flags = *bytes
        .get(ncore::Header::SIZE - 1)
        .ok_or(ncore::Error::LengthMismatch)?;
    Ok(FramedPrefixInfo { consumed })
}

fn encode_transaction_entrypoint(entrypoint: &TransactionEntrypoint) -> Vec<u8> {
    norito::encode_canonical(entrypoint).expect("encode canonical transaction entrypoint")
}

fn signed_hash_from_entrypoint_hash(
    entrypoint_hash: HashOf<TransactionEntrypoint>,
) -> HashOf<SignedTransaction> {
    HashOf::<SignedTransaction>::from_untyped_unchecked(iroha_crypto::Hash::from(entrypoint_hash))
}

fn decode_framed_transaction_entrypoint(
    framed: &[u8],
) -> Result<TransactionEntrypoint, ncore::Error> {
    norito::decode_canonical::<TransactionEntrypoint>(framed)
}

fn decode_gossip_transaction_payload(
    bytes: &[u8],
) -> Result<(Arc<Vec<u8>>, HashOf<SignedTransaction>, usize), ncore::Error> {
    if let Some(hit) = GOSSIP_TX_DECODE_CACHE.with(|cache| {
        let cache = cache.borrow();
        let key = GossipTxDecodeCacheKey::from_bytes(bytes);
        cache.get(&key).and_then(|entry| {
            // Key collisions must not produce incorrect transactions. Confirm the actual bytes
            // match the cached encoded payload before reusing it.
            if entry.consumed <= bytes.len() && entry.encoded.as_slice() == &bytes[..entry.consumed]
            {
                Some((Arc::clone(&entry.encoded), entry.tx_hash, entry.consumed))
            } else {
                None
            }
        })
    }) {
        return Ok(hit);
    }

    let prefix = framed_prefix_info::<TransactionEntrypoint>(bytes)?;
    let framed = bytes
        .get(..prefix.consumed)
        .ok_or(ncore::Error::LengthMismatch)?;
    let entrypoint_hash = crate::tx::entrypoint_hash_from_framed_bytes(framed)?;
    let tx_hash = signed_hash_from_entrypoint_hash(entrypoint_hash);
    let encoded = Arc::new(framed.to_vec());
    let entry = GossipTxDecodeCacheEntry {
        encoded: encoded.clone(),
        tx_hash,
        consumed: prefix.consumed,
    };
    let key = GossipTxDecodeCacheKey::from_bytes(bytes);
    GOSSIP_TX_DECODE_CACHE.with(|cache| cache.borrow_mut().insert(key, entry));
    Ok((encoded, tx_hash, prefix.consumed))
}

impl GossipTransaction {
    /// Wrap an accepted transaction, dropping acceptance metadata for gossip.
    pub fn new(tx: AcceptedTransaction<'static>) -> Self {
        let encoded = tx.entrypoint_bytes();
        let tx_hash = tx.hash();
        let entrypoint = tx.entrypoint().clone();
        let entrypoint_cache = OnceLock::new();
        let _ = entrypoint_cache.set(Arc::new(entrypoint));
        Self {
            entrypoint: Arc::new(entrypoint_cache),
            encoded,
            tx_hash,
        }
    }

    /// Wrap an entrypoint with cached default full-frame bytes.
    pub fn with_encoded(
        entrypoint: impl Into<TransactionEntrypoint>,
        encoded: Arc<Vec<u8>>,
    ) -> Self {
        let entrypoint = entrypoint.into();
        let canonical = Arc::new(encode_transaction_entrypoint(&entrypoint));
        let encoded = if encoded.as_slice() == canonical.as_slice() {
            encoded
        } else {
            canonical
        };
        let tx_hash = signed_hash_from_entrypoint_hash(entrypoint.hash());
        let entrypoint_cache = OnceLock::new();
        let _ = entrypoint_cache.set(Arc::new(entrypoint));
        Self {
            entrypoint: Arc::new(entrypoint_cache),
            encoded,
            tx_hash,
        }
    }

    fn lazy_from_encoded(encoded: Arc<Vec<u8>>, tx_hash: HashOf<SignedTransaction>) -> Self {
        Self {
            entrypoint: Arc::new(OnceLock::new()),
            encoded,
            tx_hash,
        }
    }

    /// Whether this gossip item has already materialized its transaction entrypoint.
    #[cfg(test)]
    fn is_entrypoint_materialized(&self) -> bool {
        self.entrypoint.get().is_some()
    }

    /// Return the cached framed entrypoint bytes.
    fn payload(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.encoded)
    }

    /// Materialize the owned entrypoint only when admission needs semantic validation.
    fn materialize_entrypoint(&self) -> Result<Arc<TransactionEntrypoint>, ncore::Error> {
        if let Some(entrypoint) = self.entrypoint.get() {
            return Ok(Arc::clone(entrypoint));
        }
        let entrypoint = Arc::new(decode_framed_transaction_entrypoint(
            self.encoded.as_slice(),
        )?);
        let _ = self.entrypoint.set(Arc::clone(&entrypoint));
        Ok(self.entrypoint.get().map_or(entrypoint, Arc::clone))
    }

    /// Borrow the transaction entrypoint payload.
    pub fn as_entrypoint(&self) -> &TransactionEntrypoint {
        if self.entrypoint.get().is_none() {
            self.materialize_entrypoint()
                .expect("decode gossip transaction entrypoint");
        }
        self.entrypoint
            .get()
            .expect("entrypoint materialized above")
            .as_ref()
    }

    /// Borrow the signed transaction payload when this gossip item exposes one.
    pub fn as_signed(&self) -> &SignedTransaction {
        match self.as_entrypoint() {
            TransactionEntrypoint::External(signed) => signed,
            TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::PrivateKaigi(_)
            | TransactionEntrypoint::Time(_) => {
                panic!("gossip entrypoint is not a signed transaction")
            }
        }
    }

    /// Return the transaction hash without rehashing.
    pub fn hash(&self) -> HashOf<SignedTransaction> {
        self.tx_hash
    }

    /// Return the entrypoint hash without rehashing.
    pub fn hash_as_entrypoint(&self) -> HashOf<TransactionEntrypoint> {
        HashOf::<TransactionEntrypoint>::from_untyped_unchecked(iroha_crypto::Hash::from(
            self.tx_hash,
        ))
    }

    /// Consume the wrapper and return the entrypoint and cached full-frame payload.
    pub fn into_entrypoint_with_payload(
        self,
    ) -> Result<(TransactionEntrypoint, Arc<Vec<u8>>), ncore::Error> {
        let entrypoint = self.materialize_entrypoint()?;
        let entrypoint = Arc::try_unwrap(entrypoint).unwrap_or_else(|arc| (*arc).clone());
        Ok((entrypoint, self.encoded))
    }
}

impl From<SignedTransaction> for GossipTransaction {
    fn from(signed: SignedTransaction) -> Self {
        let entrypoint = TransactionEntrypoint::External(signed);
        let tx_hash = signed_hash_from_entrypoint_hash(entrypoint.hash());
        let encoded = Arc::new(encode_transaction_entrypoint(&entrypoint));
        let entrypoint_cache = OnceLock::new();
        let _ = entrypoint_cache.set(Arc::new(entrypoint));
        Self {
            entrypoint: Arc::new(entrypoint_cache),
            encoded,
            tx_hash,
        }
    }
}

impl NoritoSerialize for GossipTransaction {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), ncore::Error> {
        writer.write_all(self.encoded.as_slice())?;
        Ok(())
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        Some(self.encoded.len())
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        Some(self.encoded.len())
    }
}

impl<'a> NoritoDeserialize<'a> for GossipTransaction {
    fn deserialize(archived: &'a ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("decode gossip transaction")
    }

    fn try_deserialize(archived: &'a ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        let ptr = core::ptr::from_ref(archived).cast::<u8>();
        let bytes = ncore::payload_slice_from_ptr(ptr)?;
        let (encoded, tx_hash, consumed) = decode_gossip_transaction_payload(bytes)?;
        ncore::note_payload_access(bytes, consumed);
        Ok(Self::lazy_from_encoded(encoded, tx_hash))
    }
}

impl<'a> ncore::DecodeFromSlice<'a> for GossipTransaction {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), ncore::Error> {
        let (encoded, tx_hash, consumed) = decode_gossip_transaction_payload(bytes)?;
        Ok((Self::lazy_from_encoded(encoded, tx_hash), consumed))
    }
}

/// Visibility plane for transaction gossip frames.
#[derive(Decode, Encode, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GossipPlane {
    /// Public lanes/dataspaces; broadcast is permitted.
    Public,
    /// Restricted lanes/dataspaces; targets must be explicitly selected.
    Restricted,
}

fn gossip_route_encoded_len() -> Option<usize> {
    let route = GossipRoute {
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
    };
    route
        .encoded_len_exact()
        .or_else(|| route.encoded_len_hint())
}

fn gossip_plane_encoded_len() -> Option<usize> {
    GossipPlane::Public
        .encoded_len_exact()
        .or_else(|| GossipPlane::Public.encoded_len_hint())
}

fn gossip_message_empty_len() -> Option<usize> {
    let txs_payload_len = ncore::seq_len_prefix_len(0);
    let routes_payload_len = ncore::seq_len_prefix_len(0);
    let plans_payload_len = ncore::seq_len_prefix_len(0);
    gossip_message_encoded_len(txs_payload_len, routes_payload_len, plans_payload_len)
}

fn gossip_message_encoded_len(
    txs_payload_len: usize,
    routes_payload_len: usize,
    plans_payload_len: usize,
) -> Option<usize> {
    let plane_payload_len = gossip_plane_encoded_len()?;
    let mut total = ncore::len_prefix_len(txs_payload_len).checked_add(txs_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(routes_payload_len))?
        .checked_add(routes_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(plans_payload_len))?
        .checked_add(plans_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(plane_payload_len))?
        .checked_add(plane_payload_len)?;
    Some(total)
}

#[allow(single_use_lifetimes)]
fn gossip_vec_payload_len_exact<'a>(
    items: impl Iterator<Item = &'a GossipTransaction>,
) -> Option<usize> {
    let mut count = 0usize;
    let mut total = 0usize;
    for item in items {
        count = count.checked_add(1)?;
        let item_len = item.encoded_len_exact()?;
        total = total.checked_add(ncore::len_prefix_len(item_len))?;
        total = total.checked_add(item_len)?;
    }
    ncore::seq_len_prefix_len(count).checked_add(total)
}

#[allow(single_use_lifetimes)]
fn gossip_vec_payload_len_cached<'a>(
    items: impl Iterator<Item = &'a GossipTransaction>,
) -> Option<usize> {
    let mut count = 0usize;
    let mut total = 0usize;
    for item in items {
        count = count.checked_add(1)?;
        let item_len = item.encoded.len();
        total = total.checked_add(ncore::len_prefix_len(item_len))?;
        total = total.checked_add(item_len)?;
    }
    ncore::seq_len_prefix_len(count).checked_add(total)
}

fn gossip_encoded_vec_payload_len_exact<'a, T>(items: impl Iterator<Item = &'a T>) -> Option<usize>
where
    T: NoritoSerialize + 'a,
{
    let mut count = 0usize;
    let mut total = 0usize;
    for item in items {
        count = count.checked_add(1)?;
        let item_len = item
            .encoded_len_exact()
            .or_else(|| item.encoded_len_hint())?;
        total = total.checked_add(ncore::len_prefix_len(item_len))?;
        total = total.checked_add(item_len)?;
    }
    ncore::seq_len_prefix_len(count).checked_add(total)
}

fn gossip_routes_payload_len(len: usize) -> Option<usize> {
    let route_len = gossip_route_encoded_len()?;
    let per_elem = ncore::len_prefix_len(route_len).checked_add(route_len)?;
    let elems = per_elem.checked_mul(len)?;
    ncore::seq_len_prefix_len(len).checked_add(elems)
}

/// Lane/dataspace tags carried alongside gossiped transactions for visibility gating.
#[derive(Debug, Clone, Copy, Decode, Encode)]
pub struct GossipRoute {
    /// Lane assigned to the transaction at the sender.
    pub lane_id: LaneId,
    /// Dataspace assigned to the transaction at the sender.
    pub dataspace_id: DataSpaceId,
}

struct PartitionedGossipBatch {
    message: TransactionGossip,
    requeue: Vec<HashOf<SignedTransaction>>,
    encoded_len: usize,
}

fn partition_gossip_batch(
    max_count: usize,
    frame_cap_bytes: usize,
    plane: GossipPlane,
    txs: Vec<GossipBatchEntry>,
) -> PartitionedGossipBatch {
    let mut message = TransactionGossip {
        txs: Vec::new(),
        routes: Vec::new(),
        plans: Vec::new(),
        plane,
    };
    let reserved = max_count.min(txs.len());
    message.txs.reserve(reserved);
    message.routes.reserve(reserved);
    message.plans.reserve(reserved);
    let mut requeue = Vec::with_capacity(txs.len());
    let mut encoded_len = gossip_message_empty_len().unwrap_or(0);
    let Some(route_len) = gossip_route_encoded_len() else {
        requeue.extend(txs.into_iter().map(|entry| entry.tx.hash()));
        return PartitionedGossipBatch {
            message,
            requeue,
            encoded_len,
        };
    };
    let Some(route_entry_len) = ncore::len_prefix_len(route_len).checked_add(route_len) else {
        requeue.extend(txs.into_iter().map(|entry| entry.tx.hash()));
        return PartitionedGossipBatch {
            message,
            requeue,
            encoded_len,
        };
    };

    if frame_cap_bytes == 0 {
        requeue.extend(txs.into_iter().map(|entry| entry.tx.hash()));
        return PartitionedGossipBatch {
            message,
            requeue,
            encoded_len,
        };
    }

    for entry in txs {
        let hash = entry.tx.hash();

        if message.txs.len() >= max_count {
            requeue.push(hash);
            continue;
        }

        let routing = entry.routing;
        let routing_plan = entry.routing_plan;
        let tx_payload_len = entry.payload.len();
        let Some(tx_entry_len) = ncore::len_prefix_len(tx_payload_len).checked_add(tx_payload_len)
        else {
            requeue.push(hash);
            continue;
        };
        let plan_len = routing_plan
            .encoded_len_exact()
            .or_else(|| routing_plan.encoded_len_hint())
            .unwrap_or_else(|| routing_plan.encode().len());
        let Some(plan_entry_len) = ncore::len_prefix_len(plan_len).checked_add(plan_len) else {
            requeue.push(hash);
            continue;
        };
        let Some(next_encoded_len) = encoded_len
            .checked_add(tx_entry_len)
            .and_then(|total| total.checked_add(route_entry_len))
            .and_then(|total| total.checked_add(plan_entry_len))
        else {
            requeue.push(hash);
            continue;
        };
        if next_encoded_len > frame_cap_bytes {
            requeue.push(hash);
            continue;
        }

        message.txs.push(GossipTransaction::with_encoded(
            entry.tx.entrypoint().clone(),
            entry.payload,
        ));
        message.routes.push(GossipRoute {
            lane_id: routing.lane_id,
            dataspace_id: routing.dataspace_id,
        });
        message.plans.push(routing_plan);
        encoded_len = next_encoded_len;
    }

    let mut exact_len = message.encoded_len_exact().unwrap_or(encoded_len);
    while exact_len > frame_cap_bytes && !message.txs.is_empty() {
        if let Some(removed) = message.txs.pop() {
            requeue.push(removed.hash());
        }
        message.routes.pop();
        message.plans.pop();
        exact_len = message.encoded_len_exact().unwrap_or(exact_len);
    }

    PartitionedGossipBatch {
        message,
        requeue,
        encoded_len: exact_len,
    }
}

#[cfg(test)]
mod tests;
