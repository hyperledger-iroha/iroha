//! Gossiper actor responsible for transaction gossiping.
#[cfg(all(feature = "bench", feature = "iroha-core-tests"))]
pub mod benchmark;
use crate::execution_attempt::{ExecutionAttemptError, ExecutionDeferred};
use crate::retained_gossip::RetainedGossip;
use crate::{
    IrohaNetwork, NetworkMessage,
    queue::{
        GossipAdmission, GossipBatchEntry, Queue, RoutingDecision, RoutingPlan,
        resolve_routing_decision, resolve_routing_plan_against_catalogs,
    },
    state::{State, StateReadOnly, StatelessValidationContext, TransactionsReadOnly},
    tx::{AcceptedTransaction, PreparedGossipEntrypoint},
};
use iroha_config::parameters::{
    actual::{
        DataspaceGossip, LaneConfig as LaneGeometry, Network as NetworkConfig, Nexus,
        TransactionGossiper as Config,
    },
    defaults::network::TRANSACTION_GOSSIP_MAX_SIZE,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    nexus::{DataSpaceCatalog, LaneCatalog, LaneVisibility},
    transaction::{SignedTransaction, signed::TransactionEntrypoint},
};
use iroha_futures::supervisor::{Child, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use iroha_p2p::{Broadcast, Post, Priority};
use iroha_primitives::time::TimeSource;
use norito::{
    DeserializePayload, NoritoSerialize, SerializePayload,
    codec::{Decode, Encode},
    core as ncore,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

mod restricted;
mod signature_batches;
mod worker;
#[doc(hidden)]
pub use signature_batches::ChunkVerdict;
/// Check configured Ed25519 chunks on the node's existing pipeline worker pool.
/// Returns one verdict per chunk in input order. The first failing index is relative
/// to that chunk so each ingress surface can preserve its own per-entry outcomes; a chunk
/// that established no failing equation is [`ChunkVerdict::Unverified`].
/// With no worker pool, the caller completes all chunks in order on its own thread.
/// An optional issuer takes the original tuple index and may return an independently
/// established equation. Incomplete evidence uses the original complete chunk verifier.
///
/// # Panics
///
/// The message, signature and key columns must contain the same number of entries.
#[doc(hidden)]
pub fn verify_ingress_ed25519_batches(
    state: Option<&State>,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    public_keys: &[iroha_crypto::Ed25519ParsedPublicKey],
    batch_cap: NonZeroUsize,
    issue: Option<&(dyn Fn(usize) -> Option<iroha_crypto::Ed25519EquationEvidence> + Sync)>,
) -> Vec<ChunkVerdict> {
    assert_eq!(messages.len(), signatures.len());
    assert_eq!(messages.len(), public_keys.len());
    let pool = state
        .filter(|_| messages.len() > batch_cap.get())
        .and_then(|state| state.pipeline_parallelism().pool());
    signature_batches::verify(
        messages,
        signatures,
        public_keys,
        batch_cap,
        pool.as_deref(),
        issue,
    )
}

type EntrypointHash = HashOf<TransactionEntrypoint>;
/// Inbound gossip inputs admitted under one lifecycle fence and committed view.
///
/// A chunk bounds how long one inbound batch holds the fence that Torii admission and lane
/// lifecycle publication also take, while still replacing per-input views with one.
const GOSSIP_ADMISSION_CHUNK: usize = 64;
/// Gossip metadata of one accepted input, kept for its outcome after queue admission.
struct AcceptedGossipInput<'a> {
    frame: GossipFrame<'a>,
    route: GossipRoute,
    advertised_plan: &'a RoutingPlan,
    entrypoint_hash: EntrypointHash,
}
/// One immutable transport frame borrowed from the live inbound message.
/// Its digest indexes exact bytes only. It never supplies a transaction identity.
pub(crate) struct GossipFrame<'a> {
    bytes: &'a Arc<Vec<u8>>,
    digest: Hash,
}

impl<'a> GossipFrame<'a> {
    /// Bind the digest to a borrowed frame for this admission attempt only.
    pub(crate) fn measure(bytes: &'a Arc<Vec<u8>>) -> Self {
        Self {
            bytes,
            digest: Hash::new(bytes.as_slice()),
        }
    }

    /// Reuse the pre-decode measurement only for the same immutable allocation.
    pub(crate) fn digest_for(&self, bytes: &Arc<Vec<u8>>) -> Option<Hash> {
        Arc::ptr_eq(self.bytes, bytes).then_some(self.digest)
    }
}

const DROP_REASON_NO_RESTRICTED_TARGETS: &str = "no_restricted_targets";
const DROP_REASON_ROUTE_MISMATCH: &str = "route_mismatch";
const DROP_REASON_NONCANONICAL_ROUTING_PLAN: &str = "noncanonical_routing_plan";
const DROP_REASON_INACTIVE_LANE: &str = "inactive_lane";
const DROP_REASON_PEER_RECENT_SUPPRESSION: &str = "peer_recent_suppression";
const OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY: &str = "peer_recent_suppression_replay";
const GOSSIP_SEED_PUBLIC_DOMAIN: u64 = 0x5055_424C_4943_5F00;
const GOSSIP_SEED_RESTRICTED_DOMAIN: u64 = 0x5245_5354_5249_4354;
const GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS: usize = 8;
/// Longest a fresh admission waits for companions before its first forward. Admissions
/// published within this bound leave together in bounded wire batches instead of one frame
/// per transaction; a full wire batch leaves at once. This is local scheduling only: it never
/// changes what a peer sends, only how soon.
const FRESH_GOSSIP_LINGER: Duration = Duration::from_millis(5);
/// The two passes that offer transactions to peers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GossipPass {
    /// The periodic tick: releases due resends and offers fresh and due admissions.
    Tick,
    /// The event-driven forward of fresh admissions between ticks.
    Forward,
}
/// What one pass sampled from the queue.
#[derive(Clone, Copy, Debug, Default)]
struct DispatchOutcome {
    /// Entries sampled into this pass's wire batch.
    sampled: usize,
    /// Unsent entries that a forward pass returned to the fresh list.
    refilled: bool,
}
// A large complete admission input occupies the relay for longer than an ordinary
// default-sized gossip frame. Pace retries by the bytes actually posted to peers.
const GOSSIP_RESEND_PACING_QUANTUM_BYTES: usize = 256 * 1024;
// Spend up to four ordinary retry windows on a large frame. Above that delay,
// retain the existing one-tick-per-quantum allowance for very large frames.
const MAX_GOSSIP_RESEND_WINDOWS: u64 = 4;
fn tx_gossip_relay_drop_count() -> u64 {
    iroha_p2p::network::subscriber_queue_full_count()
        .saturating_add(iroha_p2p::network::post_overflow_tx_gossip_count())
}
fn active_gossip_lane_ids(nexus: &Nexus, is_active: impl Fn(LaneId) -> bool) -> BTreeSet<LaneId> {
    nexus
        .lane_catalog
        .lanes()
        .iter()
        .filter_map(|lane| is_active(lane.id).then_some(lane.id))
        .collect()
}
/// The Nexus projection and the active lane set that inbound gossip checks routes against.
struct InboundNexusView {
    /// State view generation read before the projection. A cached view's generation is
    /// even and was read again, unchanged, after the active lane set.
    generation: u64,
    nexus: Nexus,
    active_lane_ids: BTreeSet<LaneId>,
}
/// The latest [`InboundNexusView`] one gossiper has read from its State.
///
/// On a running node every writer of the view's inputs (the canonical runtime, the
/// committed parameters, the committed header and the World) changes them inside a State
/// publication, which holds the view generation odd and leaves it two higher. The
/// configured baseline changes only through `&mut State`, which cannot exist while a
/// gossiper shares the State. An unchanged even generation therefore names unchanged
/// inputs, and the cached view is the one a new read would return.
///
/// A test fixture that changes those inputs after the gossiper's first admission does it
/// inside a State publication, as a block commit does (`tests::publish_state_fixture`); one
/// that writes them bare, or replaces the gossiper's State, runs before that admission.
#[derive(Default)]
struct InboundNexusCache {
    view: parking_lot::Mutex<Option<Arc<InboundNexusView>>>,
}
/// Every key, including a stale one, occupies one ring position charged to ingress.
/// Only the first position of each contiguous group owns the peer and expiry.
#[derive(Debug, Clone)]
struct PeerRecentSuppressionEntry {
    group: Option<(PeerId, u64)>,
    key: PeerRecentSendKey,
}
impl PeerRecentSuppressionEntry {
    /// Filtering can drop the original first key, including on a later ring rotation.
    /// Attach the header to the first surviving key and skip empty groups entirely.
    fn append_group(
        slot: &mut Vec<Self>,
        peer: &PeerId,
        expires_tick: u64,
        mut keys: impl Iterator<Item = PeerRecentSendKey>,
    ) {
        let Some(key) = keys.next() else {
            return;
        };
        slot.push(Self {
            group: Some((peer.clone(), expires_tick)),
            key,
        });
        slot.extend(keys.map(|key| Self { group: None, key }));
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PeerRecentSendKey {
    entrypoint_hash: EntrypointHash,
}
impl PeerRecentSendKey {
    const fn new(entrypoint_hash: EntrypointHash) -> Self {
        Self { entrypoint_hash }
    }
}
/// Count canonical `NetworkMessage` framing before asking the P2P owner to count
/// its authenticated relay and Data envelopes. No transaction bytes or signatures
/// are constructed for sizing; the variant retains its Arc-owned field framing.
fn tx_gossip_data_frame_len(
    self_peer_id: &PeerId,
    target: Option<&PeerId>,
    gossip_len: usize,
) -> Option<usize> {
    let flags = ncore::default_encode_flags();
    // Norito Arc<T> length-delimits its owned T. The enum variant then
    // length-delimits that Arc field, so both prefixes belong to the frame.
    let owned_len = ncore::len_prefix_len_with_flags(gossip_len, flags).checked_add(gossip_len)?;
    let payload_len = core::mem::size_of::<u32>()
        .checked_add(ncore::len_prefix_len_with_flags(owned_len, flags))?
        .checked_add(owned_len)?;
    let frame_len = iroha_p2p::network::data_frame_wire_len_from_payload_len::<NetworkMessage>(
        self_peer_id,
        target,
        payload_len,
    );
    // The canonical P2P owner uses MAX for invalid identities or overflow.
    (frame_len != usize::MAX).then_some(frame_len)
}
fn tx_gossip_frame_payload_cap(
    network_cfg: &NetworkConfig,
    self_peer_id: &PeerId,
    max_peer_id: &PeerId,
) -> usize {
    let plaintext_cap = network_cfg
        .max_frame_bytes_tx_gossip
        .min(iroha_p2p::frame_plaintext_cap(network_cfg.max_frame_bytes));
    let mut low = 0usize;
    let mut high = plaintext_cap;
    // The complete canonical envelope is monotone, including every compact
    // length-prefix transition. A small probe cannot supply constant overhead
    // for a larger frame. At most usize::BITS count-only steps are needed.
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let fits = tx_gossip_data_frame_len(self_peer_id, Some(max_peer_id), mid)
            .zip(tx_gossip_data_frame_len(self_peer_id, None, mid))
            .is_some_and(|(direct, broadcast)| direct.max(broadcast) <= plaintext_cap);
        if fits {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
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
    message_sender: Option<mpsc::Sender<RetainedGossip<Arc<TransactionGossip>>>>,
}
impl TransactionGossiperHandle {
    /// Construct the inert handle used by emergency Fast mode.
    ///
    /// Transaction admission is closed in that mode, so retaining an actor,
    /// timer, queue, topology clone, or network fanout path would only consume
    /// outage-recovery resources.
    #[must_use]
    pub fn emergency_fast_disabled() -> Self {
        Self {
            message_sender: None,
        }
    }
    /// Send [`TransactionGossip`] to actor.
    ///
    /// Messages are best-effort: if the queue is full, the gossip is dropped
    /// to avoid blocking consensus traffic.
    pub fn gossip(&self, gossip: RetainedGossip<Arc<TransactionGossip>>) {
        let Some(message_sender) = self.message_sender.as_ref() else {
            return;
        };
        let txs = gossip.payload().txs.len();
        let plane = gossip_plane_label(gossip.payload().plane);
        match message_sender.try_send(gossip) {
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
    use super::*;
    use tokio::sync::mpsc;

    #[test]
    fn gossip_drops_when_queue_full() {
        let (message_sender, mut message_receiver) = mpsc::channel(1);
        let handle = TransactionGossiperHandle {
            message_sender: Some(message_sender),
        };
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
        let (first, first_count) = RetainedGossip::with_count_for_test(Arc::new(msg1));
        let (second, second_count) = RetainedGossip::with_count_for_test(Arc::new(msg2));
        handle
            .message_sender
            .as_ref()
            .expect("ordinary test handle has a sender")
            .try_send(first)
            .expect("queue has space");
        handle.gossip(second);
        assert_eq!(
            first_count.available_permits(),
            0,
            "queued owner survives sender return"
        );
        assert_eq!(
            second_count.available_permits(),
            1,
            "rejected owner is released exactly once"
        );
        let received = message_receiver
            .try_recv()
            .expect("expected queued message");
        assert_eq!(received.payload().plane, GossipPlane::Public);
        received.with_payload(|payload| {
            assert_eq!(first_count.available_permits(), 0);
            assert_eq!(payload.plane, GossipPlane::Public);
        });
        assert_eq!(first_count.available_permits(), 1);
        assert!(matches!(
            message_receiver.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }
    #[test]
    fn emergency_fast_handle_has_no_actor_queue() {
        let handle = TransactionGossiperHandle::emergency_fast_disabled();
        assert!(handle.message_sender.is_none());
        handle.gossip(RetainedGossip::synthetic_for_test(Arc::new(
            TransactionGossip {
                txs: Vec::new(),
                routes: Vec::new(),
                plans: Vec::new(),
                plane: GossipPlane::Public,
            },
        )));
    }
}
/// Invalid execution context for the transaction-gossip actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransactionGossiperStartError {
    /// No Tokio runtime is active on the calling thread.
    #[error("transaction gossip requires an active Tokio runtime")]
    MissingRuntime,
    /// The runtime cannot hand off an executor core during synchronous durable work.
    #[error("transaction gossip requires a multithreaded Tokio runtime")]
    UnsupportedRuntime,
    /// A zero interval cannot define bounded periodic scheduling.
    #[error("transaction gossip period must be positive")]
    ZeroPeriod,
}
/// Actor which gossips transactions and receives transaction gossips
pub struct TransactionGossiper {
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
    /// Original Queue admission incarnations bucketed by resend tick.
    gossip_deferred: Vec<Vec<u64>>,
    /// Admissions offered by forward passes since the last tick. The next tick defers them
    /// into the slot it releases `gossip_resend_ticks` ticks later, so a forwarded admission
    /// waits at least that many periods for its first resend.
    forwarded: Vec<u64>,
    /// Recently-sent wire identities tracked per peer to suppress duplicate fanout.
    peer_recently_sent: BTreeMap<PeerId, BTreeMap<PeerRecentSendKey, u64>>,
    /// Expiry ring for per-peer suppression entries (tick-based TTL).
    peer_recent_ring: Vec<Vec<PeerRecentSuppressionEntry>>,
    /// Subscriber and outbound `TxGossip` drop counter at the last backpressure observation.
    last_drop_count: u64,
    /// Timestamp of the first relay drop in the current cooldown.
    last_drop_at: Option<Instant>,
    network: IrohaNetwork,
    self_peer_id: PeerId,
    queue: Arc<Queue>,
    state: Arc<State>,
    tx_frame_cap: usize,
    dataspace_cfg: DataspaceGossip,
    public_seed: GossipTargetSeed,
    restricted_seed: GossipTargetSeed,
    /// Route-check view of the latest State publication that inbound admission has read.
    inbound_nexus: InboundNexusCache,
}
impl TransactionGossiper {
    /// Start the sole gossip worker, retaining each physical operation until return.
    ///
    /// # Errors
    /// Rejects a zero period or a runtime that cannot hand off blocking work.
    pub fn start(
        self,
        shutdown_signal: ShutdownSignal,
    ) -> Result<(TransactionGossiperHandle, Child), TransactionGossiperStartError> {
        let (message_sender, message_receiver) = mpsc::channel(1);
        let schedule = worker::Schedule {
            period: self.gossip_period,
            linger: FRESH_GOSSIP_LINGER,
            fresh: self.queue.fresh_gossip_wake(),
        };
        let child = worker::start(schedule, message_receiver, shutdown_signal, self)?;
        Ok((
            TransactionGossiperHandle {
                message_sender: Some(message_sender),
            },
            child,
        ))
    }
    /// Construct [`Self`], deriving target seeds from the state's exact network identity.
    #[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
    pub fn from_config(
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
        let network_id = *state.network_id_ref();
        let public_seed = GossipTargetSeed::new(
            Self::initial_target_seed(
                &network_id,
                &self_peer_id,
                &max_peer_id,
                GOSSIP_SEED_PUBLIC_DOMAIN,
            ),
            dataspace_cfg.public_target_reshuffle,
            now,
        );
        let restricted_seed = GossipTargetSeed::new(
            Self::initial_target_seed(
                &network_id,
                &self_peer_id,
                &max_peer_id,
                GOSSIP_SEED_RESTRICTED_DOMAIN,
            ),
            dataspace_cfg.restricted_target_reshuffle,
            now,
        );
        // Keep gossip batches below the plaintext per-topic cap while respecting the encrypted
        // frame ceiling and the P2P message envelope overhead.
        let tx_frame_cap = tx_gossip_frame_payload_cap(network_cfg, &self_peer_id, &max_peer_id);
        let gossip_deferred = vec![Vec::new(); gossip_resend_ticks.get() as usize];
        let peer_recent_ring = vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS];
        Self {
            gossip_period,
            gossip_size,
            gossip_resend_ticks,
            gossip_tick: 0,
            gossip_deferred,
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring,
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network,
            self_peer_id,
            queue,
            state,
            tx_frame_cap,
            dataspace_cfg,
            public_seed,
            restricted_seed,
            inbound_nexus: InboundNexusCache::default(),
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
    fn gossip_backpressure_active(&mut self, now: Instant, current: u64) -> bool {
        if current > self.last_drop_count {
            self.last_drop_count = current;
            // The drop counter is shared across routes. A saturated peer must
            // not postpone every other route's next sampling turn indefinitely.
            if self.last_drop_at.is_none() || cfg!(all(test, sumeragi_core_mutation = "HC844")) {
                self.last_drop_at = Some(now);
            }
        }
        if self.backpressure_holds(now) {
            return true;
        }
        self.last_drop_at = None;
        false
    }
    /// Whether a relay drop an earlier pass observed still pauses outgoing gossip.
    fn backpressure_holds(&self, now: Instant) -> bool {
        let cooldown = self.backpressure_cooldown();
        self.last_drop_at
            .is_some_and(|start| now.saturating_duration_since(start) < cooldown)
    }
    fn release_deferred_gossip(&mut self) {
        if self.gossip_deferred.is_empty() {
            return;
        }
        let index = self.deferred_index();
        let admissions = std::mem::take(&mut self.gossip_deferred[index]);
        if !admissions.is_empty() {
            self.queue.requeue_gossip_admissions(admissions);
        }
    }
    fn defer_gossip(&mut self, admissions: impl IntoIterator<Item = u64>) {
        if self.gossip_deferred.is_empty() {
            return;
        }
        let index = self.deferred_index();
        let slot = &mut self.gossip_deferred[index];
        let mut seen: BTreeSet<_> = slot.iter().copied().collect();
        for incarnation in admissions {
            if seen.insert(incarnation) {
                slot.push(incarnation);
            }
        }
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
        for group in expiring.chunk_by(|_, next| next.group.is_none()) {
            let (peer, expires_tick) = group[0]
                .group
                .as_ref()
                .expect("ring group starts with a peer");
            let Some(peer_map) = self.peer_recently_sent.get_mut(peer) else {
                continue;
            };
            if *expires_tick > self.gossip_tick {
                // Extended TTLs rotate through this same slot. A replacement
                // can invalidate any subset of the group before its next turn.
                let live = group.iter().filter_map(|entry| {
                    (peer_map.get(&entry.key) == Some(expires_tick)).then_some(entry.key)
                });
                PeerRecentSuppressionEntry::append_group(
                    &mut self.peer_recent_ring[slot_idx],
                    peer,
                    *expires_tick,
                    live,
                );
                continue;
            }
            for entry in group {
                if let std::collections::btree_map::Entry::Occupied(current) =
                    peer_map.entry(entry.key)
                    && current.get() == expires_tick
                {
                    current.remove();
                }
            }
            if peer_map.is_empty() {
                self.peer_recently_sent.remove(peer);
            }
        }
    }
    fn peer_recently_seen_all_keys(&self, peer_id: &PeerId, keys: &[PeerRecentSendKey]) -> bool {
        self.peer_recently_sent
            .get(peer_id)
            .is_some_and(|seen| keys.iter().all(|key| seen.contains_key(key)))
    }
    /// A peer's recent-send set applies to individual inputs, not an entire batch. A newly
    /// arrived small input must not carry a previously posted large input back into its relay.
    fn unsent_gossip_for_peer(
        &self,
        peer_id: &PeerId,
        message: &Arc<TransactionGossip>,
        keys: &[PeerRecentSendKey],
        encoded_len: usize,
    ) -> Option<(Arc<TransactionGossip>, Vec<PeerRecentSendKey>, usize)> {
        debug_assert_eq!(message.txs.len(), keys.len());
        debug_assert_eq!(message.routes.len(), keys.len());
        debug_assert_eq!(message.plans.len(), keys.len());
        let Some(seen) = self.peer_recently_sent.get(peer_id) else {
            return Some((Arc::clone(message), keys.to_vec(), encoded_len));
        };
        let unsent = keys
            .iter()
            .enumerate()
            .filter_map(|(index, key)| (!seen.contains_key(key)).then_some(index))
            .collect::<Vec<_>>();
        if unsent.is_empty() {
            return None;
        }
        if unsent.len() == keys.len() {
            return Some((Arc::clone(message), keys.to_vec(), encoded_len));
        }
        let filtered = TransactionGossip {
            txs: unsent.iter().map(|&i| message.txs[i].clone()).collect(),
            routes: unsent.iter().map(|&i| message.routes[i]).collect(),
            plans: unsent.iter().map(|&i| message.plans[i].clone()).collect(),
            plane: message.plane,
        };
        let filtered_len = filtered.encoded_len_exact()?;
        Some((
            Arc::new(filtered),
            unsent.iter().map(|&i| keys[i]).collect(),
            filtered_len,
        ))
    }
    fn post_unsent_gossip_to_peer(
        &mut self,
        dispatch: GossipDispatch<'_>,
        peer_id: &PeerId,
        message: &Arc<TransactionGossip>,
        keys: &[PeerRecentSendKey],
        encoded_len: usize,
        priority: Priority,
    ) -> Option<(usize, usize)> {
        let (message, sent_keys, frame_bytes) =
            self.unsent_gossip_for_peer(peer_id, message, keys, encoded_len)?;
        if !self.queue.gossip_dispatch_current(
            &self.state,
            dispatch.generation,
            dispatch.admissions,
        ) {
            return None;
        }
        let sent_count = sent_keys.len();
        let overflow_before = iroha_p2p::network::post_overflow_tx_gossip_count();
        self.network.post(Post {
            data: NetworkMessage::TransactionGossiper(message),
            peer_id: peer_id.clone(),
            priority,
        });
        // Best-effort P2P post has no return value. Its synchronous overflow counter is the
        // only acknowledgement available here; a rejected post must stay eligible for retry.
        if iroha_p2p::network::post_overflow_tx_gossip_count() != overflow_before {
            return None;
        }
        self.remember_peer_recent_sends(std::slice::from_ref(peer_id), &sent_keys, frame_bytes);
        Some((sent_count, frame_bytes))
    }
    fn filter_targets_by_peer_recent_suppression(
        &self,
        targets: Vec<PeerId>,
        keys: &[PeerRecentSendKey],
    ) -> (Vec<PeerId>, usize) {
        if keys.is_empty() || targets.is_empty() {
            return (targets, 0);
        }
        let mut filtered = Vec::with_capacity(targets.len());
        let mut suppressed = 0usize;
        for peer in &targets {
            if self.peer_recently_seen_all_keys(peer, keys) {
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
        keys: &[PeerRecentSendKey],
    ) -> (Vec<PeerId>, usize, bool) {
        if keys.is_empty() || targets.is_empty() {
            return (targets, 0, false);
        }
        let (targets, suppressed) = self.filter_targets_by_peer_recent_suppression(targets, keys);
        (targets, suppressed, false)
    }
    fn peer_recent_ttl_ticks(&self, frame_bytes: usize) -> u64 {
        let base = u64::try_from(self.peer_recent_ring.len()).expect("ring length fits u64");
        let frames = frame_bytes
            .max(1)
            .div_ceil(GOSSIP_RESEND_PACING_QUANTUM_BYTES);
        let frames = u64::try_from(frames).unwrap_or(u64::MAX);
        frames.max(base.saturating_mul(frames.min(MAX_GOSSIP_RESEND_WINDOWS)))
    }
    fn remember_peer_recent_sends(
        &mut self,
        targets: &[PeerId],
        keys: &[PeerRecentSendKey],
        frame_bytes: usize,
    ) {
        if targets.is_empty() || keys.is_empty() || self.peer_recent_ring.is_empty() {
            return;
        }
        let ttl_ticks = self.peer_recent_ttl_ticks(frame_bytes);
        let expires_tick = self.gossip_tick.saturating_add(ttl_ticks);
        let slot_idx = self.peer_recent_slot_for_tick(expires_tick);
        let slot = &mut self.peer_recent_ring[slot_idx];
        for peer_id in targets {
            let peer_map = self.peer_recently_sent.entry(peer_id.clone()).or_default();
            let changed = keys
                .iter()
                .copied()
                .filter(|key| peer_map.insert(*key, expires_tick) != Some(expires_tick));
            PeerRecentSuppressionEntry::append_group(slot, peer_id, expires_tick, changed);
        }
    }
    /// Hold offered admissions for their first resend, never earlier than
    /// `gossip_resend_ticks` periods after the pass that offered them.
    fn defer(&mut self, pass: GossipPass, admissions: impl IntoIterator<Item = u64>) {
        match pass {
            GossipPass::Tick => self.defer_gossip(admissions),
            // Between ticks `deferred_index` names the slot the very next tick releases.
            // The next tick moves these admissions into the slot it fills after release.
            GossipPass::Forward if cfg!(all(test, sumeragi_core_mutation = "HC1024")) => {
                self.defer_gossip(admissions);
            }
            GossipPass::Forward => self.forwarded.extend(admissions),
        }
    }
    /// Place entries one frame could not carry. A forward pass that sent others offers them
    /// again at once, so a burst larger than one frame still leaves in bounded frames. Any
    /// other unsent entry waits for the resend horizon. Returns whether entries were refilled.
    fn defer_unsent(&mut self, pass: GossipPass, unsent: Vec<u64>, frame_sent: bool) -> bool {
        if unsent.is_empty() {
            return false;
        }
        if pass == GossipPass::Forward && frame_sent {
            self.queue.requeue_fresh_gossip_admissions(unsent);
            return true;
        }
        self.defer(pass, unsent);
        false
    }
    /// Classify fresh admissions after a pass. `left_behind` reports that the pass filled a
    /// wire batch or refilled unsent entries, so the remainder may be as old as what it sent.
    fn classify_fresh_backlog(&self, left_behind: bool) -> worker::FreshBacklog {
        let waiting = self.queue.fresh_gossip_len();
        if waiting == 0 {
            worker::FreshBacklog::Idle
        } else if left_behind || waiting >= self.gossip_size.get() as usize {
            worker::FreshBacklog::Ready
        } else {
            worker::FreshBacklog::Linger
        }
    }
    /// Periodic tick: expire suppression, release due resends and offer one wire batch of
    /// fresh and due admissions.
    fn gossip_transactions(&mut self) {
        let now = Instant::now();
        if self.gossip_backpressure_active(now, tx_gossip_relay_drop_count()) {
            iroha_logger::trace!(
                drops = self.last_drop_count,
                cooldown_ms = self.backpressure_cooldown().as_millis(),
                "transaction gossiper skipping gossip due to relay backpressure"
            );
            return;
        }
        self.begin_gossip_tick();
        self.dispatch_gossip(now, GossipPass::Tick);
        self.advance_gossip_tick();
    }
    /// Expire suppression and release this tick's due resends. Admissions forwarded since
    /// the previous tick then join the slot this tick fills, released one full resend
    /// horizon from now.
    fn begin_gossip_tick(&mut self) {
        self.expire_peer_recent_suppression();
        self.release_deferred_gossip();
        let forwarded = std::mem::take(&mut self.forwarded);
        self.defer_gossip(forwarded);
    }
    /// Event-driven pass: offer one bounded wire batch of fresh admissions between ticks.
    /// Due resends stay with the periodic tick.
    fn forward_fresh_gossip(&mut self) -> worker::FreshBacklog {
        let now = Instant::now();
        if !cfg!(all(test, sumeragi_core_mutation = "HC1026"))
            && self.gossip_backpressure_active(now, tx_gossip_relay_drop_count())
        {
            iroha_logger::trace!(
                drops = self.last_drop_count,
                cooldown_ms = self.backpressure_cooldown().as_millis(),
                "transaction gossiper holding fresh admissions for the periodic tick due to relay backpressure"
            );
            return worker::FreshBacklog::Idle;
        }
        let outcome = self.dispatch_gossip(now, GossipPass::Forward);
        self.classify_fresh_backlog(
            outcome.sampled >= self.gossip_size.get() as usize || outcome.refilled,
        )
    }
    /// Sample one wire batch for `pass` and offer it on every route's plane.
    #[allow(clippy::too_many_lines)]
    fn dispatch_gossip(&mut self, now: Instant, pass: GossipPass) -> DispatchOutcome {
        let mut outcome = DispatchOutcome::default();
        let has_candidates = match pass {
            GossipPass::Tick => self.queue.has_gossip_candidates(),
            GossipPass::Forward => self.queue.fresh_gossip_len() != 0,
        };
        if !has_candidates {
            return outcome;
        }
        // A route sampled after a lifecycle transition cannot inherit the old
        // catalog's public visibility. Release the admission fence before any
        // transport calls. Restricted targets still require live membership.
        // Bracket the complete selection, including later restricted target lookup.
        let generation = self.state.state_view_generation();
        let (entries, lane_config, lane_catalog, dataspace_catalog, active_lane_ids) =
            self.state.with_lane_admission_view(|view| {
                let nexus = view.nexus();
                let size = self.gossip_size.get();
                (
                    match pass {
                        GossipPass::Forward
                            if !cfg!(all(test, sumeragi_core_mutation = "HC1028")) =>
                        {
                            self.queue.fresh_gossip_batch(size, view)
                        }
                        // Alternate the first FIFO so both advance even with a one-entry
                        // batch, continuous admissions and no time for forwards between ticks.
                        GossipPass::Tick
                            if !self.gossip_tick.is_multiple_of(2)
                                && !cfg!(all(test, sumeragi_core_mutation = "HC1042")) =>
                        {
                            self.queue.due_first_gossip_batch(size, view)
                        }
                        GossipPass::Tick | GossipPass::Forward => {
                            self.queue.gossip_batch(size, view)
                        }
                    },
                    nexus.lane_config.clone(),
                    nexus.lane_catalog.clone(),
                    nexus.dataspace_catalog.clone(),
                    active_gossip_lane_ids(nexus, |lane| view.is_lane_active_for_authority(lane)),
                )
            });
        outcome.sampled = entries.len();
        if entries.is_empty() {
            return outcome;
        }
        let public_seed = self.public_seed.current(now);
        let restricted_seed = self.restricted_seed.current(now);
        #[cfg(feature = "telemetry")]
        {
            self.record_gossip_caps();
        }
        let mut validated = Vec::with_capacity(entries.len());
        for entry in entries {
            let route = GossipRoute {
                lane_id: entry.routing.lane_id,
                dataspace_id: entry.routing.dataspace_id,
            };
            if let Err(reason) =
                validate_route(&lane_catalog, &dataspace_catalog, &active_lane_ids, route)
            {
                iroha_logger::warn!(
                    lane_id = %route.lane_id,
                    dataspace_id = %route.dataspace_id,
                    reason,
                    "deferring transaction gossip entry before broadcast"
                );
                self.defer(pass, [entry.incarnation]);
                let plane = dataspace_plane(&lane_config, route.dataspace_id)
                    .unwrap_or(GossipPlane::Restricted);
                self.record_drop_metric(
                    plane,
                    route.dataspace_id,
                    &[route.lane_id],
                    reason,
                    &[],
                    self.target_cap_for_plane(plane),
                    0,
                    0,
                );
                continue;
            }
            validated.push(entry);
        }
        for ((dataspace_id, lane_id), entries) in restricted::group_by_route(validated) {
            let lane_ids = [lane_id];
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
                self.defer(pass, entries.iter().map(|entry| entry.incarnation));
                self.record_drop_metric(
                    GossipPlane::Restricted,
                    dataspace_id,
                    &lane_ids,
                    "unknown_dataspace",
                    &[],
                    self.target_cap_for_plane(GossipPlane::Restricted),
                    entries.len(),
                    0,
                );
                continue;
            };
            let refilled = match plane {
                GossipPlane::Public => self.gossip_public(
                    pass,
                    dataspace_id,
                    &lane_ids,
                    entries,
                    public_seed,
                    generation,
                ),
                GossipPlane::Restricted => self.gossip_restricted(
                    pass,
                    dataspace_id,
                    lane_id,
                    entries,
                    restricted_seed,
                    generation,
                ),
            };
            outcome.refilled |= refilled;
        }
        outcome
    }
    fn gossip_priority(&self) -> Priority {
        let pressure = self.queue.pressure_snapshot();
        if pressure.saturated_by_age || pressure.saturated_by_count {
            Priority::High
        } else {
            Priority::Low
        }
    }
    /// Offer one public frame. Returns whether unsent entries were refilled as fresh work.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn gossip_public(
        &mut self,
        pass: GossipPass,
        dataspace_id: DataSpaceId,
        lane_ids: &[LaneId],
        entries: Vec<GossipBatchEntry>,
        gossip_seed: u64,
        generation: u64,
    ) -> bool {
        if entries.is_empty() {
            return false;
        }
        let PartitionedGossipBatch {
            message,
            admissions,
            requeue,
            encoded_len,
        } = partition_gossip_batch(
            self.gossip_size.get() as usize,
            self.tx_frame_cap,
            GossipPlane::Public,
            entries,
        );
        let refilled = self.defer_unsent(pass, requeue, !message.txs.is_empty());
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
                &[],
                self.target_cap_for_plane(GossipPlane::Public),
                0,
                encoded_len,
            );
            return refilled;
        }
        let dispatch = GossipDispatch {
            generation,
            admissions: &admissions,
        };
        let sent_keys = admissions
            .iter()
            .map(|&(hash, _)| PeerRecentSendKey::new(hash))
            .collect::<Vec<_>>();
        let batch_txs = message.txs.len();
        let frame_bytes = encoded_len;
        let targets: Vec<PeerId> = self
            .network
            .online_peers(|online| online.iter().map(|peer| peer.id().clone()).collect());
        let total_online = targets.len();
        let seed = Self::seed_for_plane(gossip_seed, dataspace_id, GOSSIP_SEED_PUBLIC_DOMAIN);
        let priority = { self.gossip_priority() };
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
            self.filter_targets_or_replay_recent_suppressed(targets, &sent_keys);
        let (targets, _) = Self::select_targets_with_seed(targets, public_target_cap, seed);
        if targets.is_empty() {
            iroha_logger::debug!(
                tx_count = batch_txs,
                dataspace = %dataspace_id,
                suppressed_targets,
                "skipping public gossip batch after per-peer suppression"
            );
            self.defer(pass, admissions.into_iter().map(|(_, id)| id));
            self.record_drop_metric(
                GossipPlane::Public,
                dataspace_id,
                lane_ids,
                DROP_REASON_PEER_RECENT_SUPPRESSION,
                &[],
                self.target_cap_for_plane(GossipPlane::Public),
                batch_txs,
                frame_bytes,
            );
            return refilled;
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
            for peer_id in &targets {
                if let Some((sent_count, sent_bytes)) = self.post_unsent_gossip_to_peer(
                    dispatch,
                    peer_id,
                    &message,
                    &sent_keys,
                    frame_bytes,
                    priority,
                ) {
                    self.record_sent_metric(
                        GossipPlane::Public,
                        dataspace_id,
                        lane_ids,
                        std::slice::from_ref(peer_id),
                        public_target_cap,
                        sent_count,
                        sent_bytes,
                        replaying_suppressed_targets
                            .then_some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY),
                    );
                }
            }
            // Keep the original admissions eligible for other peers in later rounds.
            self.defer(pass, admissions.into_iter().map(|(_, id)| id));
        } else {
            let every_target_needs_full_batch = targets.iter().all(|peer_id| {
                self.peer_recently_sent
                    .get(peer_id)
                    .is_none_or(|seen| sent_keys.iter().all(|key| !seen.contains_key(key)))
            });
            if suppressed_targets == 0 && every_target_needs_full_batch {
                iroha_logger::debug!(
                    tx_count = batch_txs,
                    size_bytes = encoded_len,
                    high_priority = matches!(priority, Priority::High),
                    online_peers = total_online,
                    dataspace = %dataspace_id,
                    "broadcasting transaction gossip batch"
                );
                let overflow_before = iroha_p2p::network::post_overflow_tx_gossip_count();
                if !self.queue.gossip_dispatch_current(
                    &self.state,
                    dispatch.generation,
                    dispatch.admissions,
                ) {
                    self.defer(pass, admissions.into_iter().map(|(_, id)| id));
                    return refilled;
                }
                self.network.broadcast(Broadcast {
                    data: NetworkMessage::TransactionGossiper(Arc::clone(&message)),
                    priority,
                });
                if iroha_p2p::network::post_overflow_tx_gossip_count() == overflow_before {
                    self.record_sent_metric(
                        GossipPlane::Public,
                        dataspace_id,
                        lane_ids,
                        &targets,
                        public_target_cap,
                        batch_txs,
                        frame_bytes,
                        None,
                    );
                    self.remember_peer_recent_sends(&targets, &sent_keys, frame_bytes);
                }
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
                for peer_id in &targets {
                    if let Some((sent_count, sent_bytes)) = self.post_unsent_gossip_to_peer(
                        dispatch,
                        peer_id,
                        &message,
                        &sent_keys,
                        frame_bytes,
                        priority,
                    ) {
                        self.record_sent_metric(
                            GossipPlane::Public,
                            dataspace_id,
                            lane_ids,
                            std::slice::from_ref(peer_id),
                            public_target_cap,
                            sent_count,
                            sent_bytes,
                            replaying_suppressed_targets
                                .then_some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY),
                        );
                    }
                }
            }
            // Broadcast is best-effort during startup and under targeted ingress load. Keep
            // pending transactions on the resend ring until consensus removes them from the queue.
            self.defer(pass, admissions.into_iter().map(|(_, id)| id));
        }
        refilled
    }
    /// Offer one restricted frame. Returns whether unsent entries were refilled as fresh work.
    #[allow(clippy::too_many_lines)]
    fn gossip_restricted(
        &mut self,
        pass: GossipPass,
        dataspace_id: DataSpaceId,
        lane_id: LaneId,
        entries: Vec<GossipBatchEntry>,
        gossip_seed: u64,
        generation: u64,
    ) -> bool {
        let lane_ids = &[lane_id];
        if entries.is_empty() {
            return false;
        }
        let PartitionedGossipBatch {
            message,
            admissions,
            requeue,
            encoded_len,
        } = partition_gossip_batch(
            self.gossip_size.get() as usize,
            self.tx_frame_cap,
            GossipPlane::Restricted,
            entries,
        );
        let refilled = self.defer_unsent(pass, requeue, !message.txs.is_empty());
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
                &[],
                self.target_cap_for_plane(GossipPlane::Restricted),
                0,
                encoded_len,
            );
            return refilled;
        }
        let batch_txs = message.txs.len();
        let frame_bytes = encoded_len;
        let dispatch = GossipDispatch {
            generation,
            admissions: &admissions,
        };
        let sent_keys = admissions
            .iter()
            .map(|&(hash, _)| PeerRecentSendKey::new(hash))
            .collect::<Vec<_>>();
        let seed = Self::seed_for_plane(gossip_seed, dataspace_id, GOSSIP_SEED_RESTRICTED_DOMAIN);
        let priority = { self.gossip_priority() };
        let targets = match self.restricted_target_plan(
            GossipRoute {
                lane_id,
                dataspace_id,
            },
            seed,
            matches!(priority, Priority::High),
        ) {
            Ok(targets) => targets,
            Err(reason) => {
                self.defer(pass, admissions.into_iter().map(|(_, id)| id));
                self.record_drop_metric(
                    GossipPlane::Restricted,
                    dataspace_id,
                    lane_ids,
                    reason,
                    &[],
                    self.target_cap_for_plane(GossipPlane::Restricted),
                    batch_txs,
                    encoded_len,
                );
                return refilled;
            }
        };
        let (targets, suppressed_targets, replaying_suppressed_targets) =
            self.filter_targets_or_replay_recent_suppressed(targets, &sent_keys);
        if targets.is_empty() {
            self.defer(pass, admissions.into_iter().map(|(_, id)| id));
            self.record_drop_metric(
                GossipPlane::Restricted,
                dataspace_id,
                lane_ids,
                DROP_REASON_PEER_RECENT_SUPPRESSION,
                &[],
                self.target_cap_for_plane(GossipPlane::Restricted),
                batch_txs,
                encoded_len,
            );
            return refilled;
        }
        let message = Arc::new(message);
        for peer_id in &targets {
            if let Some((sent_count, sent_bytes)) = self.post_unsent_gossip_to_peer(
                dispatch,
                peer_id,
                &message,
                &sent_keys,
                frame_bytes,
                priority,
            ) {
                self.record_sent_metric(
                    GossipPlane::Restricted,
                    dataspace_id,
                    lane_ids,
                    std::slice::from_ref(peer_id),
                    self.dataspace_cfg.restricted_target_cap,
                    sent_count,
                    sent_bytes,
                    if replaying_suppressed_targets {
                        Some(OUTCOME_PEER_RECENT_SUPPRESSION_REPLAY)
                    } else {
                        None
                    },
                );
            }
        }
        iroha_logger::debug!(
            tx_count = message.txs.len(),
            size_bytes = encoded_len,
            targets = targets.len(),
            high_priority = matches!(priority, Priority::High),
            suppressed_targets,
            replaying_suppressed_targets,
            %dataspace_id,
            "gossiping restricted transactions to the committed native lane committee"
        );
        self.defer(pass, admissions.into_iter().map(|(_, id)| id));
        refilled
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
        targets: &[PeerId],
        target_cap: Option<NonZeroUsize>,
        batch_txs: usize,
        frame_bytes: usize,
    ) {
        iroha_logger::debug!(
            %dataspace,
            reason,
            plane = gossip_plane_label(plane),
            lanes = ?lane_ids,
            "transaction gossip drop recorded for dataspace"
        );
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = (targets, target_cap, batch_txs, frame_bytes);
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
        reason: Option<&str>,
    ) {
        iroha_logger::debug!(
            %dataspace,
            targets = targets.len(),
            plane = gossip_plane_label(plane),
            lanes = ?lane_ids,
            "transaction gossip sent metric recorded"
        );
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = (target_cap, batch_txs, frame_bytes, reason);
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
    fn seed_for_plane(seed: u64, dataspace_id: DataSpaceId, domain: u64) -> u64 {
        splitmix64(seed ^ dataspace_id.as_u64() ^ domain)
    }
    fn initial_target_seed(
        network_id: &NetworkId,
        self_peer_id: &PeerId,
        max_peer_id: &PeerId,
        domain: u64,
    ) -> u64 {
        let self_peer = self_peer_id.encode();
        let max_peer = max_peer_id.encode();
        let mut material = Vec::with_capacity(
            b"iroha:tx-gossip-target-seed:v2\0".len()
                + Hash::LENGTH
                + core::mem::size_of::<u64>() * 3
                + self_peer.len()
                + max_peer.len(),
        );
        material.extend_from_slice(b"iroha:tx-gossip-target-seed:v2\0");
        material.extend_from_slice(network_id.as_bytes());
        material.extend_from_slice(&domain.to_be_bytes());
        material.extend_from_slice(
            &u64::try_from(self_peer.len())
                .expect("canonical peer id length fits in u64")
                .to_be_bytes(),
        );
        material.extend_from_slice(&self_peer);
        material.extend_from_slice(
            &u64::try_from(max_peer.len())
                .expect("canonical peer id length fits in u64")
                .to_be_bytes(),
        );
        material.extend_from_slice(&max_peer);
        let digest = Hash::new(&material);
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
        let payload = if let Ok((algorithm, payload)) = peer_id.public_key().try_to_bytes() {
            state ^= u64::from(algorithm as u8);
            payload
        } else {
            state ^= u64::from(u8::MAX);
            let marker = peer_id.public_key().to_string();
            for chunk in marker.as_bytes().chunks(8) {
                let mut buf = [0u8; 8];
                buf[..chunk.len()].copy_from_slice(chunk);
                state = splitmix64(state ^ u64::from_le_bytes(buf));
            }
            return splitmix64(state);
        };
        for chunk in payload.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            state = splitmix64(state ^ u64::from_le_bytes(buf));
        }
        splitmix64(state)
    }
    fn restricted_target_plan(
        &self,
        route: GossipRoute,
        seed: u64,
        urgent_gossip: bool,
    ) -> Result<Vec<PeerId>, &'static str> {
        let online = self
            .network
            .online_peers(|online| online.iter().map(|peer| peer.id().clone()).collect());
        let view = self.state.view();
        restricted::targets(
            &view.world,
            u64::try_from(view.height()).unwrap_or(u64::MAX),
            route,
            &online,
            if urgent_gossip {
                None
            } else {
                self.dataspace_cfg.restricted_target_cap
            },
            seed,
        )
    }
    fn validate_restricted_recipient(
        &self,
        route: GossipRoute,
    ) -> Result<(), ExecutionAttemptError<&'static str>> {
        let view = self.state.view();
        let members = restricted::committee(
            &view.world,
            u64::try_from(view.height()).unwrap_or(u64::MAX),
            route,
        )?;
        if members.contains(&self.self_peer_id) {
            Ok(())
        } else {
            Err("not_native_lane_member".into())
        }
    }
    fn is_transaction_known_locally(
        &self,
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        committed_transactions: &impl TransactionsReadOnly,
    ) -> bool {
        if self.queue.contains_entrypoint_hash(entrypoint_hash) {
            return true;
        }
        committed_transactions.get(&entrypoint_hash).is_some()
    }
    fn is_transaction_known_locally_cached(
        &self,
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        committed_transactions: &impl TransactionsReadOnly,
    ) -> bool {
        if KNOWN_ENTRYPOINT_CACHE.with(|cache| cache.borrow().contains(entrypoint_hash)) {
            return true;
        }
        if self.is_transaction_known_locally(entrypoint_hash, committed_transactions) {
            KNOWN_ENTRYPOINT_CACHE.with(|cache| cache.borrow_mut().remember(entrypoint_hash));
            return true;
        }
        false
    }
    /// Borrow the authenticated original while its worker retains transport credit for retry.
    fn handle_retained_gossip(
        &mut self,
        message: &RetainedGossip<Arc<TransactionGossip>>,
    ) -> Result<(), ExecutionDeferred> {
        let mut large_frames = Vec::new();
        // The immediate sender supplied these bytes, even when it forwarded another
        // peer's message. Only remember a full frame the local queue actually retains.
        let peer = message.authenticated_via();
        let result = self.admit_transaction_gossip(
            message.payload(),
            Some(message.origin()),
            &mut large_frames,
        );
        for (frame, bytes) in large_frames {
            if let Some(hash) = self.queue.resident_hash_for_frame(&frame) {
                let key = PeerRecentSendKey::new(hash);
                // Ingress continues while backpressure pauses the outgoing tick. At the
                // cache budget, let the ordinary relay send and repair policy take over.
                if !self.peer_recently_seen_all_keys(peer, &[key])
                    && self.peer_recent_ring.iter().map(Vec::len).sum::<usize>()
                        < GOSSIP_KNOWN_ENTRYPOINT_HASH_CACHE_LIMIT
                {
                    self.remember_peer_recent_sends(std::slice::from_ref(peer), &[key], bytes);
                }
            }
        }
        result
    }
    /// One completed admission attempt using a synthetic payload.
    #[cfg(test)]
    fn handle_transaction_gossip(&self, gossip: Arc<TransactionGossip>) {
        self.admit_transaction_gossip(&gossip, None, &mut Vec::new())
            .expect("fixture gossip attempt must complete");
    }
    fn reject_oversized_incoming_batch(
        &self,
        plane: GossipPlane,
        transaction_count: usize,
    ) -> bool {
        let max_transactions = self
            .gossip_size
            .get()
            .min(TRANSACTION_GOSSIP_MAX_SIZE.get()) as usize;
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
            &[],
            self.target_cap_for_plane(plane),
            transaction_count,
            0,
        );
        true
    }
    /// The Nexus projection and active lane set for one inbound batch's route checks.
    ///
    /// One view serves every batch admitted between two State publications. A view read
    /// while a publication was in progress serves that batch only.
    fn inbound_nexus_view(&self) -> Arc<InboundNexusView> {
        let state = self.state.as_ref();
        let generation = state.state_view_generation();
        let mut cached = self.inbound_nexus.view.lock();
        if let Some(view) = cached.as_ref()
            && view.generation == generation
        {
            return Arc::clone(view);
        }
        let nexus = state.nexus_snapshot();
        let active_lane_ids =
            active_gossip_lane_ids(&nexus, |lane| state.is_lane_active_for_authority(lane));
        let view = Arc::new(InboundNexusView {
            generation,
            nexus,
            active_lane_ids,
        });
        if crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
        {
            *cached = Some(Arc::clone(&view));
        }
        view
    }
    /// Admit one inbound gossip batch, then republish the queue's TEU backlog gauges once.
    ///
    /// Each admission defers that republish to this batch boundary; nothing admission
    /// decides reads the gauges. A deferred batch still republishes for the inputs it admitted.
    /// The queue's limits for each source count the batch against `origin`, the authenticated peer
    /// that produced it. A relay hub does not answer for the peers whose messages it forwards.
    fn admit_transaction_gossip(
        &self,
        gossip: &TransactionGossip,
        origin: Option<&PeerId>,
        large_frames: &mut Vec<(Hash, usize)>,
    ) -> Result<(), ExecutionDeferred> {
        let mut enqueued = 0_usize;
        let admitted =
            self.admit_transaction_gossip_entries(gossip, origin, &mut enqueued, large_frames);
        if enqueued > 0 {
            self.queue.publish_teu_backlog_with_state(&self.state);
        }
        admitted
    }
    /// Admit every valid entry of `gossip`, counting the inputs it enqueued in `enqueued`.
    #[allow(clippy::too_many_lines)]
    fn admit_transaction_gossip_entries(
        &self,
        gossip: &TransactionGossip,
        origin: Option<&PeerId>,
        enqueued: &mut usize,
        large_frames: &mut Vec<(Hash, usize)>,
    ) -> Result<(), ExecutionDeferred> {
        struct MaterializedGossipCandidate<'a> {
            frame: GossipFrame<'a>,
            /// The decoded entrypoint, its frame and, for an external transaction, its framing.
            input: PreparedGossipEntrypoint,
            route: GossipRoute,
            plan: &'a RoutingPlan,
        }
        let TransactionGossip {
            txs,
            routes,
            plans,
            plane,
        } = gossip;
        let plane = *plane;

        iroha_logger::debug!(size = txs.len(), "received transaction gossip batch");
        let batch_txs = txs.len();
        if self.reject_oversized_incoming_batch(plane, batch_txs) {
            return Ok(());
        }
        if routes.is_empty() {
            iroha_logger::warn!("dropping transaction gossip without routing metadata");
            self.record_drop_metric(
                plane,
                DataSpaceId::UNIVERSAL,
                &[],
                "missing_routes",
                &[],
                self.target_cap_for_plane(plane),
                batch_txs,
                0,
            );
            return Ok(());
        }
        if routes.len() > txs.len() || plans.len() > txs.len() {
            let reason = match (routes.len() > txs.len(), plans.len() > txs.len()) {
                (true, true) => "extra_route_and_plan_metadata",
                (true, false) => "extra_route_metadata",
                (false, true) => "extra_plan_metadata",
                (false, false) => {
                    unreachable!("extra metadata guard only runs on overlong vectors")
                }
            };
            iroha_logger::warn!(
                routes = routes.len(),
                plans = plans.len(),
                txs = txs.len(),
                reason,
                "dropping transaction gossip with unpaired routing metadata"
            );
            self.record_drop_metric(
                plane,
                DataSpaceId::UNIVERSAL,
                &[],
                reason,
                &[],
                self.target_cap_for_plane(plane),
                batch_txs,
                0,
            );
            return Ok(());
        }
        // One restricted frame travels to one authorized committee. Check the
        // entire metadata shape before opening even the first transaction. A
        // valid prefix cannot authorize a sibling lane's body in this frame.
        if plane == GossipPlane::Restricted && !cfg!(all(test, sumeragi_core_mutation = "HC843")) {
            let first = routes[0];
            let expected =
                RoutingPlan::single(RoutingDecision::new(first.lane_id, first.dataspace_id));
            if routes.len() != batch_txs
                || plans.len() != batch_txs
                || routes.iter().any(|route| {
                    route.lane_id != first.lane_id || route.dataspace_id != first.dataspace_id
                })
                || plans.iter().any(|plan| plan != &expected)
            {
                self.record_drop_metric(
                    plane,
                    first.dataspace_id,
                    &[first.lane_id],
                    "inconsistent_restricted_route",
                    &[],
                    self.target_cap_for_plane(plane),
                    batch_txs,
                    0,
                );
                return Ok(());
            }
        }
        if routes.len() != txs.len() {
            iroha_logger::warn!(
                routes = routes.len(),
                txs = txs.len(),
                "transaction gossip route/tx length mismatch; dropping entries with missing metadata"
            );
        }
        if plans.len() != txs.len() {
            iroha_logger::warn!(
                plans = plans.len(),
                txs = txs.len(),
                "transaction gossip plan/tx length mismatch; dropping entries with missing metadata"
            );
        }
        let nexus_view = self.inbound_nexus_view();
        let lane_catalog = &nexus_view.nexus.lane_catalog;
        let dataspace_catalog = &nexus_view.nexus.dataspace_catalog;
        let lane_config = &nexus_view.nexus.lane_config;
        let active_lane_ids = &nexus_view.active_lane_ids;
        let parameters = self.state.transaction_admission_parameters();
        let crypto_policy = parameters.require_crypto_policy().map_err(|_| {
            ExecutionDeferred::from(ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable)
        })?;
        let max_clock_drift = parameters.sumeragi().max_clock_drift();
        let tx_limits = parameters.transaction();
        // The intents accepted from this batch. An intent is claimed only when one of its
        // envelopes is accepted: the witness, the bundle and the signature lie outside the
        // intent hash, so an invalid envelope of an intent must not displace a valid one
        // (`specs/account_id_commitment.md` section 5.3). Byte-identical frames are skipped
        // before decoding.
        let mut batch_accepted_hashes = BTreeSet::<EntrypointHash>::new();
        let mut batch_seen_frames = BTreeSet::<Hash>::new();
        let state = self.state.as_ref();
        let committed_transactions = state.transactions.view();
        let ed25519_batch_cap = self.state.installed_pipeline().signature_batch_max_ed25519;
        let stateless_cache_cap = self.state.installed_pipeline().stateless_cache_cap;
        let mut materialized = Vec::with_capacity(batch_txs);
        for (idx, tx) in txs.iter().enumerate() {
            let Some(route) = routes.get(idx).copied() else {
                iroha_logger::warn!("route metadata missing for transaction gossip entry");
                self.record_drop_metric(
                    plane,
                    DataSpaceId::UNIVERSAL,
                    &[],
                    "missing_route_entry",
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            };
            let Some(plan) = plans.get(idx) else {
                iroha_logger::warn!("routing plan metadata missing for transaction gossip entry");
                self.record_drop_metric(
                    plane,
                    route.dataspace_id,
                    &[route.lane_id],
                    "missing_plan_entry",
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            };
            if let Err(error) = crate::queue::validate_current_admission_route(plan) {
                iroha_logger::warn!(%error, "dropping unsupported_transaction_admission gossip");
                continue;
            }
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            }
            if let Err(reason) =
                validate_route(lane_catalog, dataspace_catalog, active_lane_ids, route)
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            }
            if let Err(reason) = validate_advertised_routing_plan(
                lane_catalog,
                dataspace_catalog,
                active_lane_ids,
                plan,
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            }
            let expected_plane = dataspace_plane(lane_config, route.dataspace_id).or({
                if self.dataspace_cfg.drop_unknown_dataspace {
                    None
                } else {
                    Some(GossipPlane::Restricted)
                }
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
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
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            }
            if plane == GossipPlane::Restricted
                && let Err(error) = self.validate_restricted_recipient(route)
            {
                // An incomplete authority read must keep the worker's original
                // frame and transport credit until a fresh membership check.
                let reason = match error {
                    ExecutionAttemptError::Rejected(reason) => reason,
                    ExecutionAttemptError::Deferred(original) => {
                        if cfg!(all(test, sumeragi_core_mutation = "HC874")) {
                            continue;
                        }
                        return Err(original);
                    }
                };
                self.record_drop_metric(
                    plane,
                    route.dataspace_id,
                    &[route.lane_id],
                    reason,
                    &[],
                    self.target_cap_for_plane(plane),
                    1,
                    0,
                );
                continue;
            }
            // A resident frame can be skipped. Every other frame is decoded canonically
            // and identified by its decoded entrypoint. If accepted, the identical frame
            // can reuse its digest in the Queue's resident frame index.
            let frame = GossipFrame::measure(&tx.encoded);
            let frame_digest = frame.digest;
            let first_frame = batch_seen_frames.insert(frame_digest);
            if first_frame && tx.encoded.len() > GOSSIP_RESEND_PACING_QUANTUM_BYTES {
                large_frames.push((frame_digest, tx.encoded.len()));
            }
            if !first_frame
                || self.queue.holds_entrypoint_frame(&frame_digest)
                || tx.hash().is_some_and(|known| {
                    self.is_transaction_known_locally_cached(known, &committed_transactions)
                })
            {
                crate::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            // Capture the actual lazy frame read while its observer is alive. The
            // original frame and transport owner remain in the worker on refusal.
            let input = match ncore::classify_decode_attempt(|| {
                PreparedGossipEntrypoint::decode(tx.clone())
            }) {
                Ok(decoded) => decoded,
                Err(attempt) => {
                    let err = match attempt.into_local_refusal() {
                        Ok(original) => return Err(original.into()),
                        Err(completed) => completed.into_error(),
                    };
                    if let Some(original) =
                        crate::execution_attempt::crypto_public_key_decode_deferred(&err)
                    {
                        return Err(original);
                    }
                    iroha_logger::warn!(
                        %frame_digest,
                        ?err,
                        "dropping transaction gossip entry due to entrypoint decode failure"
                    );
                    self.record_drop_metric(
                        plane,
                        route.dataspace_id,
                        &[route.lane_id],
                        "entrypoint_decode",
                        &[],
                        self.target_cap_for_plane(plane),
                        1,
                        0,
                    );
                    continue;
                }
            };

            // Every entrypoint is owned as decoded, an external transaction framed only. No
            // entrypoint is hashed or looked up before its gate below
            // (`specs/account_id_commitment.md` section 9.4, D3).
            materialized.push(MaterializedGossipCandidate {
                input,
                route,
                plan,
                frame,
            });
        }
        // Every candidate's gate runs once at the batch's one admission instant, before its
        // identity, known-status lookup, cache reuse, key decoding or batch signature work
        // (`specs/account_id_commitment.md` section 5.3, "Batch prechecks"; section 9.4, D3):
        // the checks before step S for an external transaction and for a sealed reveal's inner
        // transaction, a sealed commitment's checks before its key decode, and an anonymous
        // ballot's wire bound. Ordinary admission below repeats the checks at the same instant,
        // so a candidate they refuse receives its own refusal, and a cache or batch verdict is
        // honoured only at step S.
        let at = crate::tx::AdmissionTime::capture();
        let gate = crate::tx::BatchGate {
            expected_network_id: self.state.network_id_ref(),
            max_clock_drift,
            limits: tx_limits,
            admission_policy: Some(crypto_policy),
            now: at.now(),
        };
        let mut signature_checks = vec![crate::tx::SignatureCheck::Verify; materialized.len()];
        let mut known = vec![false; materialized.len()];
        let mut derived_hashes = vec![None; materialized.len()];
        {
            // A candidate that passed is identified only now, and one this node already holds or
            // committed is skipped. A refused candidate is left to its admission, which refuses
            // it without hashing it.
            let gated: Vec<Option<crate::tx::GossipChecked<'_>>> = materialized
                .iter()
                .map(|candidate| candidate.input.gate(&gate))
                .collect();
            for (idx, passed) in gated.iter().enumerate() {
                let Some(passed) = passed else {
                    continue;
                };
                derived_hashes[idx] = Some(passed.entrypoint_hash);
                known[idx] = self.is_transaction_known_locally_cached(
                    passed.entrypoint_hash,
                    &committed_transactions,
                );
            }
            let checked: Vec<Option<&crate::tx::PreSignatureChecked<'_>>> = gated
                .iter()
                .zip(&known)
                .map(|(passed, known)| {
                    passed
                        .as_ref()
                        .and_then(|passed| passed.signed.as_ref())
                        .filter(|checked| !known && checked.is_single_ed25519())
                })
                .collect();
            if stateless_cache_cap > 0 && checked.iter().any(Option::is_some) {
                let cache_context = StatelessValidationContext::new(
                    *self.state.network_id_ref(),
                    u64::try_from(max_clock_drift.as_millis()).unwrap_or(u64::MAX),
                    tx_limits,
                    crypto_policy,
                );
                let cache_now_ms = TimeSource::new_system().get_unix_time().as_millis();
                let mut cache = state.stateless_validation_cache().lock();
                cache.set_cap(stateless_cache_cap);
                cache.ensure_context(cache_context);
                for (idx, checked) in checked.iter().enumerate() {
                    let Some(identities) = checked.and_then(|checked| checked.identities()) else {
                        continue;
                    };
                    if let Some(receipt) =
                        cache.verified_signature(&identities.stateless_cache_key, cache_now_ms)
                    {
                        signature_checks[idx] = crate::tx::SignatureCheck::Verified(receipt);
                    }
                }
            }
            if let Some(batch_cap) = NonZeroUsize::new(ed25519_batch_cap) {
                let inputs = checked
                    .iter()
                    .enumerate()
                    .map(|(idx, checked)| {
                        if !matches!(signature_checks[idx], crate::tx::SignatureCheck::Verify) {
                            return None;
                        }
                        let checked = (*checked)?;
                        let input = checked.batch_input(at.now())?;
                        #[cfg(any(test, feature = "iroha-core-tests"))]
                        crate::tx::admission_work::note(checked.tx(), |work| {
                            work.signature_checks += 1
                        });
                        Some(input)
                    })
                    .collect();
                // For each eligible input the gossip evidence issuer (`issue` below) can
                // serialize/hash the envelope and perform up to one strict individual equation
                // before subsequent admission. Partial or invalid chunks can also pay for batch
                // verification and first-bad search. Valid signatures on inputs never queued can
                // occupy or evict records. Lookups and inserts can contend on shard locks and
                // verification can contend on the pipeline pool. The 65,536-record limit applies to
                // retained evidence. Temporary serialization and scheduling have separate costs.
                let gossip_state = &self.state;
                let issue = |idx: usize| {
                    checked[idx]?.record_verified_gossip_ed25519(gossip_state, crypto_policy)
                };
                let results = crate::tx::verify_ed25519_batch(
                    Some(&self.state),
                    inputs,
                    batch_cap,
                    Some(&issue),
                );
                for (check, result) in signature_checks.iter_mut().zip(results) {
                    use crate::tx::{Ed25519BatchVerdict, SignatureCheck};
                    match result {
                        Ed25519BatchVerdict::Verified(receipt) => {
                            *check = SignatureCheck::Ed25519Receipt(receipt);
                        }
                        // No equation established. Keep ordinary verification or the cache receipt.
                        Ed25519BatchVerdict::NotInBatch => {}
                        Ed25519BatchVerdict::Failed(_, detail) => {
                            *check = SignatureCheck::Failed(
                                iroha_data_model::transaction::signed::TransactionSignatureError::CryptoError(detail),
                            );
                        }
                    }
                }
            }
        }
        // Acceptance is a stateless check of each input. Stop at the first local refusal:
        // the inputs before it are still admitted, in order, before it is returned. A
        // completed rejection is reported at its position among the admission outcomes.
        let mut accepted_inputs = Vec::with_capacity(materialized.len());
        let mut accept_deferred = None;
        for (((candidate, signature_check), known), derived_hash) in materialized
            .into_iter()
            .zip(signature_checks)
            .zip(known)
            .zip(derived_hashes)
        {
            if known {
                crate::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            if derived_hash
                .is_some_and(|entrypoint_hash| batch_accepted_hashes.contains(&entrypoint_hash))
            {
                crate::status::inc_gossip_duplicate_known_skipped();
                continue;
            }
            let accepted = candidate.input.accept(
                self.state.network_id_ref(),
                max_clock_drift,
                tx_limits,
                crypto_policy,
                at,
                signature_check,
            );
            match accepted {
                Ok(tx) => {
                    // The accepted transaction carries the identity derived after its checks.
                    let entrypoint_hash = tx.hash_as_entrypoint();
                    batch_accepted_hashes.insert(entrypoint_hash);
                    accepted_inputs.push(Ok((
                        tx,
                        AcceptedGossipInput {
                            frame: candidate.frame,
                            route: candidate.route,
                            advertised_plan: candidate.plan,
                            entrypoint_hash,
                        },
                    )));
                }
                Err(err) => match err.into_execution_deferred() {
                    Ok(original) => {
                        accept_deferred = Some(original);
                        break;
                    }
                    Err(completed) => accepted_inputs.push(Err(completed)),
                },
            }
        }
        let mut accepted_inputs = accepted_inputs.into_iter().peekable();
        while accepted_inputs.peek().is_some() {
            let mut chunk = Vec::with_capacity(GOSSIP_ADMISSION_CHUNK);
            let mut rejected = None;
            while chunk.len() < GOSSIP_ADMISSION_CHUNK {
                match accepted_inputs.next_if(Result::is_ok) {
                    Some(admit) => chunk.push(admit.expect("matched accepted input")),
                    None => match accepted_inputs.next_if(Result::is_err) {
                        // A rejection ends the chunk; it is reported after the chunk's outcomes.
                        Some(completed) => {
                            rejected = completed.err();
                            break;
                        }
                        None => break,
                    },
                }
            }
            let outcomes = if chunk.is_empty() {
                Vec::new()
            } else {
                self.admit_gossip_chunk(state, chunk, origin)
            };
            for (input, admission) in outcomes {
                let AcceptedGossipInput {
                    frame: _,
                    route,
                    advertised_plan,
                    entrypoint_hash,
                } = input;
                {
                    let advertised_route = RoutingDecision::new(route.lane_id, route.dataspace_id);
                    // Acceptance already retains the original canonical frame in `tx`. The
                    // queue routed it and, only on an exact advertised-plan match, admitted
                    // that same owner under its chunk's one lifecycle fence and committed view.
                    let push_result = match admission {
                        GossipAdmission::Pushed(push_result) => push_result,
                        GossipAdmission::Unrouted(crate::queue::RoutingResolveError::Deferred(
                            original,
                        )) => {
                            return Err(original);
                        }
                        GossipAdmission::Unrouted(err) => {
                            iroha_logger::warn!(
                                %entrypoint_hash,
                                reason = %err,
                                reason_label = err.as_label(),
                                "dropping transaction gossip entry due to unresolved local route"
                            );
                            self.record_drop_metric(
                                plane,
                                route.dataspace_id,
                                &[route.lane_id],
                                "route_unresolved",
                                &[],
                                self.target_cap_for_plane(plane),
                                1,
                                0,
                            );
                            continue;
                        }
                        GossipAdmission::PlanMismatch(local_plan) => {
                            let local_route = local_plan.coordinator_route();
                            if local_route == advertised_route {
                                iroha_logger::warn!(
                                    %entrypoint_hash,
                                    advertised_digest = %advertised_plan.digest(),
                                    expected_digest = %local_plan.digest(),
                                    "dropping transaction gossip entry due to routing plan mismatch"
                                );
                            } else {
                                iroha_logger::warn!(
                                    %entrypoint_hash,
                                    advertised_lane_id = %route.lane_id,
                                    advertised_dataspace_id = %route.dataspace_id,
                                    expected_lane_id = %local_route.lane_id,
                                    expected_dataspace_id = %local_route.dataspace_id,
                                    "dropping transaction gossip entry due to routing mismatch"
                                );
                            }
                            self.record_drop_metric(
                                plane,
                                local_route.dataspace_id,
                                &[local_route.lane_id],
                                DROP_REASON_ROUTE_MISMATCH,
                                &[],
                                self.target_cap_for_plane(plane),
                                1,
                                0,
                            );
                            continue;
                        }
                    };
                    // Admission ran only on the advertised plan, so its coordinator is local.
                    let local_route = advertised_route;
                    match push_result {
                        Ok(_) => {
                            *enqueued = enqueued.saturating_add(1);
                            iroha_logger::debug!(%entrypoint_hash, "transaction enqueued from gossip");
                        }
                        Err(crate::queue::Failure {
                            tx,
                            err: crate::queue::Error::InBlockchain,
                        }) => {
                            iroha_logger::debug!(
                                tx = %tx.hash_as_entrypoint(),
                                "Transaction already in blockchain, ignoring..."
                            )
                        }
                        Err(crate::queue::Failure {
                            tx,
                            err: crate::queue::Error::IsInQueue,
                        }) => {
                            iroha_logger::trace!(
                                tx = %tx.hash_as_entrypoint(),
                                "Transaction already in the queue, ignoring..."
                            )
                        }
                        Err(crate::queue::Failure {
                            tx,
                            err: crate::queue::Error::NexusFeeAdmissionRejected { code, reason },
                        }) => {
                            iroha_logger::debug!(
                                tx = %tx.hash_as_entrypoint(),
                                code = %code,
                                reason,
                                "Dropping gossiped transaction rejected by Nexus fee admission"
                            );
                            self.record_drop_metric(
                                plane,
                                local_route.dataspace_id,
                                &[local_route.lane_id],
                                "nexus_fee_rejected",
                                &[],
                                self.target_cap_for_plane(plane),
                                1,
                                0,
                            );
                        }
                        Err(crate::queue::Failure {
                            tx,
                            err:
                                crate::queue::Error::NexusFeeAdmissionConfigInvalid { code, reason },
                        }) => {
                            iroha_logger::warn!(
                                tx = %tx.hash_as_entrypoint(),
                                code = %code,
                                reason,
                                "Dropping gossiped transaction due to invalid Nexus fee configuration"
                            );
                            self.record_drop_metric(
                                plane,
                                local_route.dataspace_id,
                                &[local_route.lane_id],
                                "nexus_fee_config_invalid",
                                &[],
                                self.target_cap_for_plane(plane),
                                1,
                                0,
                            );
                        }
                        Err(crate::queue::Failure {
                            err: crate::queue::Error::Deferred(original),
                            ..
                        }) => {
                            // The failed Accepted copy is retired, but this exact
                            // canonical frame, routing metadata and transport credit
                            // remain the pending worker job until retry or shutdown.
                            return Err(original);
                        }
                        Err(crate::queue::Failure { tx, err }) => {
                            if matches!(
                                err,
                                crate::queue::Error::Full
                                    | crate::queue::Error::MaximumTransactionsPerUser
                            ) {
                                iroha_logger::debug!(
                                    tx = %tx.hash_as_entrypoint(),
                                    "queue rejected gossiped transaction due to backpressure"
                                );
                            } else if matches!(
                                &err,
                                crate::queue::Error::SccpForgeryIngress(refusal)
                                    if refusal.is_throttled()
                            ) {
                                // Expected under a flood, which must not fill the log too. The
                                // queue remembers nothing, so a later delivery is a full retry.
                                iroha_logger::debug!(
                                    ?err,
                                    tx = %tx.hash_as_entrypoint(),
                                    "Not verifying gossiped SCCP evidence at this rate"
                                );
                            } else {
                                iroha_logger::error!(
                                    ?err,
                                    tx = %tx.hash_as_entrypoint(),
                                    "Failed to enqueue transaction."
                                );
                            }
                        }
                    }
                }
            }
            if let Some(completed) = rejected {
                iroha_logger::error!(%completed, "Transaction rejected");
            }
        }
        accept_deferred.map_or(Ok(()), Err)
    }
    /// Admit one chunk of accepted gossip inputs in order under one lifecycle fence and
    /// committed view, stopping after the first local refusal.
    ///
    /// Each input's outcome is exactly [`Queue::admit_gossip_with_state`]'s. If the shared
    /// admission cannot start, every input takes that separate operation instead.
    fn admit_gossip_chunk<'a>(
        &self,
        state: &State,
        chunk: Vec<(AcceptedTransaction<'static>, AcceptedGossipInput<'a>)>,
        origin: Option<&PeerId>,
    ) -> Vec<(AcceptedGossipInput<'a>, GossipAdmission)> {
        fn deferred(admission: &GossipAdmission) -> bool {
            matches!(
                admission,
                GossipAdmission::Unrouted(crate::queue::RoutingResolveError::Deferred(_))
                    | GossipAdmission::Pushed(Err(crate::queue::Failure {
                        err: crate::queue::Error::Deferred(_),
                        ..
                    }))
            )
        }
        let mut outcomes = Vec::with_capacity(chunk.len());
        let operations = chunk.len().saturating_mul(2);
        let mut pending = chunk.into_iter();
        let mut stopped = false;
        // The caller republishes the TEU backlog gauges once per gossip batch.
        let shared =
            self.queue
                .with_unpublished_ingress_admission(state, operations, |admission| {
                    if let Some(origin) = origin {
                        admission.attribute_gossip_to(origin);
                    }
                    for (tx, input) in pending.by_ref() {
                        let outcome =
                            admission.admit_gossip(tx, input.advertised_plan, Some(&input.frame));
                        stopped = deferred(&outcome);
                        outcomes.push((input, outcome));
                        if stopped {
                            return;
                        }
                    }
                });
        if shared.is_err() && !stopped {
            for (tx, input) in pending {
                let outcome =
                    self.queue
                        .admit_gossip_with_state(tx, state, input.advertised_plan, origin);
                let stop = deferred(&outcome);
                outcomes.push((input, outcome));
                if stop {
                    break;
                }
            }
        }
        outcomes
    }
}
impl worker::Handler for TransactionGossiper {
    fn forward(&mut self) -> worker::FreshBacklog {
        self.forward_fresh_gossip()
    }
    fn fresh_backlog(&self) -> worker::FreshBacklog {
        // Admissions held by relay back-pressure wait for the periodic tick, so new
        // events do not arm forward passes that the cooldown would refuse anyway.
        if self.backpressure_holds(Instant::now()) {
            return worker::FreshBacklog::Idle;
        }
        self.classify_fresh_backlog(false)
    }
    fn tick(&mut self) {
        self.gossip_transactions();
    }
    fn incoming(
        &mut self,
        message: &RetainedGossip<Arc<TransactionGossip>>,
    ) -> Result<(), ExecutionDeferred> {
        self.handle_retained_gossip(message)
    }
}
fn validate_route(
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    active_lane_ids: &BTreeSet<LaneId>,
    route: GossipRoute,
) -> Result<(), &'static str> {
    let resolved = resolve_routing_decision(
        RoutingDecision::new(route.lane_id, route.dataspace_id),
        lane_catalog,
        dataspace_catalog,
    )
    .map_err(|err| err.as_label())?;
    if !active_lane_ids.contains(&resolved.lane_id) {
        return Err(DROP_REASON_INACTIVE_LANE);
    }
    Ok(())
}
fn validate_advertised_routing_plan(
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    active_lane_ids: &BTreeSet<LaneId>,
    plan: &RoutingPlan,
) -> Result<(), &'static str> {
    let resolved =
        resolve_routing_plan_against_catalogs(plan.clone(), lane_catalog, dataspace_catalog)
            .map_err(|err| err.as_label())?;
    if resolved != *plan {
        return Err(DROP_REASON_NONCANONICAL_ROUTING_PLAN);
    }
    for leg in resolved.legs() {
        if !active_lane_ids.contains(&leg.route.lane_id) {
            return Err(DROP_REASON_INACTIVE_LANE);
        }
    }
    Ok(())
}
fn dataspace_plane(lane_config: &LaneGeometry, dataspace_id: DataSpaceId) -> Option<GossipPlane> {
    // The lane catalog keeps one visibility per dataspace (`LaneCatalog::new`), so any lane
    // of the dataspace decides its plane.
    lane_config
        .entries()
        .iter()
        .find(|entry| entry.dataspace_id == dataspace_id)
        .map(|entry| match entry.visibility {
            LaneVisibility::Public => GossipPlane::Public,
            LaneVisibility::Restricted => GossipPlane::Restricted,
        })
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
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::gossiper::TransactionGossip")]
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
    T: SerializePayload + for<'de> DeserializePayload<'de>,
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
    T: SerializePayload + for<'de> DeserializePayload<'de>,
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
    let (gossip_plane, offset) = decode_len_prefixed_field::<GossipPlane>(bytes, offset)?;
    Ok((
        TransactionGossip {
            txs,
            routes,
            plans,
            plane: gossip_plane,
        },
        offset,
    ))
}
impl SerializePayload for TransactionGossip {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), ncore::Error> {
        ensure_transaction_gossip_sequence_len(self.txs.len())?;
        ensure_transaction_gossip_sequence_len(self.routes.len())?;
        ensure_transaction_gossip_sequence_len(self.plans.len())?;
        ncore::write_len_prefixed(writer, &self.txs)?;
        ncore::write_len_prefixed(writer, &self.routes)?;
        ncore::write_len_prefixed(writer, &self.plans)?;
        ncore::write_len_prefixed(writer, &self.plane)?;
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
        let txs_payload_len = gossip_vec_payload_len_exact(self.txs.iter())?;
        let routes_payload_len = gossip_routes_payload_len(self.routes.len())?;
        let plans_payload_len = gossip_encoded_vec_payload_len_exact(self.plans.iter())?;
        gossip_message_encoded_len(txs_payload_len, routes_payload_len, plans_payload_len)
    }
}
impl<'a> DeserializePayload<'a> for TransactionGossip {
    fn deserialize(archived: &'a ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("decode transaction gossip")
    }
    fn try_deserialize(archived: &'a ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        let bytes = ncore::payload_slice(archived)?;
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
///
/// A locally built item knows its canonical identity. An item decoded from a peer frame keeps
/// only the exact frame: its identity is derived when admission decodes it, once.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::gossiper::GossipTransaction")]
#[derive(Clone, Debug)]
pub struct GossipTransaction {
    // Local constructors populate this once. Peer frames and lazy Queue handles
    // never install a decoded value, so they need no separate cache allocation.
    entrypoint: Option<Arc<TransactionEntrypoint>>,
    // Exactly one canonical Norito transaction entrypoint frame.
    encoded: Arc<Vec<u8>>,
    entrypoint_hash: Option<EntrypointHash>,
}
const GOSSIP_KNOWN_ENTRYPOINT_HASH_CACHE_LIMIT: usize = 8192;
#[derive(Default)]
struct GossipKnownEntrypointHashCache {
    known: BTreeSet<HashOf<TransactionEntrypoint>>,
}
impl GossipKnownEntrypointHashCache {
    fn contains(&self, entrypoint_hash: HashOf<TransactionEntrypoint>) -> bool {
        self.known.contains(&entrypoint_hash)
    }
    fn remember(&mut self, entrypoint_hash: HashOf<TransactionEntrypoint>) {
        if self.known.len() >= GOSSIP_KNOWN_ENTRYPOINT_HASH_CACHE_LIMIT {
            // Simple bounded cache: clear when full to keep overhead predictable.
            self.known.clear();
        }
        self.known.insert(entrypoint_hash);
    }
}
thread_local! {
    static KNOWN_ENTRYPOINT_CACHE: RefCell<GossipKnownEntrypointHashCache> =
        RefCell::new(GossipKnownEntrypointHashCache::default());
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
    if schema != norito::schema::identity::frame_hash::<T>().as_slice() {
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
fn decode_framed_transaction_entrypoint(
    framed: &[u8],
) -> Result<TransactionEntrypoint, ncore::Error> {
    norito::decode_canonical::<TransactionEntrypoint>(framed)
}
/// Bound one peer transaction frame and retain its exact bytes without decoding the body.
///
/// The header must carry the canonical entrypoint schema, version, compression and layout
/// flags, so a frame in any other layout is refused at the transport boundary. The body is
/// decoded canonically, once, only if admission needs it.
fn decode_gossip_transaction_payload(bytes: &[u8]) -> Result<(Arc<Vec<u8>>, usize), ncore::Error> {
    let consumed = framed_prefix_info::<TransactionEntrypoint>(bytes)?.consumed;
    let framed = bytes.get(..consumed).ok_or(ncore::Error::LengthMismatch)?;
    let flags = *framed
        .get(ncore::Header::SIZE - 1)
        .ok_or(ncore::Error::LengthMismatch)?;
    if flags != ncore::default_encode_flags() {
        return Err(ncore::Error::NonCanonicalEncoding);
    }
    Ok((Arc::new(framed.to_vec()), consumed))
}
impl GossipTransaction {
    /// Wrap an accepted transaction, dropping acceptance metadata for gossip.
    pub fn new(tx: AcceptedTransaction<'static>) -> Self {
        let encoded = tx.entrypoint_bytes();
        let entrypoint_hash = tx.hash_as_entrypoint();
        let entrypoint = tx.into_entrypoint();
        Self {
            entrypoint: Some(Arc::new(entrypoint)),
            encoded,
            entrypoint_hash: Some(entrypoint_hash),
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
        let entrypoint_hash = entrypoint.hash();
        Self {
            entrypoint: Some(Arc::new(entrypoint)),
            encoded,
            entrypoint_hash: Some(entrypoint_hash),
        }
    }
    /// Wrap the exact canonical frame of an input whose canonical identity is already known,
    /// such as one retained by the local queue. Nothing is decoded or re-encoded.
    fn lazy_from_encoded(encoded: Arc<Vec<u8>>, entrypoint_hash: EntrypointHash) -> Self {
        Self {
            entrypoint: None,
            encoded,
            entrypoint_hash: Some(entrypoint_hash),
        }
    }
    /// Retain one peer frame whose identity is derived only by its canonical decode.
    fn undecoded_frame(encoded: Arc<Vec<u8>>) -> Self {
        Self {
            entrypoint: None,
            encoded,
            entrypoint_hash: None,
        }
    }
    /// Whether this gossip item has already materialized its transaction entrypoint.
    #[cfg(test)]
    fn is_entrypoint_materialized(&self) -> bool {
        self.entrypoint.is_some()
    }
    /// Share the exact canonical transaction entrypoint frame with a test.
    #[cfg(test)]
    fn payload(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.encoded)
    }
    /// Canonical entrypoint identity when it is known without decoding: always for locally
    /// built items, never for a peer frame that admission has not decoded yet.
    pub fn hash(&self) -> Option<HashOf<TransactionEntrypoint>> {
        self.entrypoint_hash
    }
    /// Consume the wrapper and return its entrypoint and exact cached canonical frame.
    ///
    /// An entrypoint this wrapper owns is moved out without copying. A peer frame is decoded
    /// canonically into an owned entrypoint without changing other holders of the frame.
    ///
    /// # Errors
    /// Returns the original Norito error if the cached canonical frame cannot be
    /// decoded into an entrypoint, including local decoder resource refusals.
    pub fn into_entrypoint_with_payload(
        self,
    ) -> Result<(TransactionEntrypoint, Arc<Vec<u8>>), ncore::Error> {
        let Self {
            entrypoint,
            encoded,
            entrypoint_hash: _,
        } = self;
        let entrypoint = match entrypoint {
            Some(entrypoint) => Arc::try_unwrap(entrypoint).unwrap_or_else(|arc| (*arc).clone()),
            None => decode_framed_transaction_entrypoint(&encoded)?,
        };
        Ok((entrypoint, encoded))
    }
}
impl From<SignedTransaction> for GossipTransaction {
    fn from(signed: SignedTransaction) -> Self {
        let entrypoint = TransactionEntrypoint::External(signed);
        let entrypoint_hash = entrypoint.hash();
        let encoded = Arc::new(encode_transaction_entrypoint(&entrypoint));
        Self {
            entrypoint: Some(Arc::new(entrypoint)),
            encoded,
            entrypoint_hash: Some(entrypoint_hash),
        }
    }
}
impl SerializePayload for GossipTransaction {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), ncore::Error> {
        writer.write_all(self.encoded.as_slice())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.encoded_len_exact()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(self.encoded.len())
    }
}
impl<'a> DeserializePayload<'a> for GossipTransaction {
    fn deserialize(archived: &'a ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("decode gossip transaction")
    }
    fn try_deserialize(archived: &'a ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        let bytes = ncore::payload_slice(archived)?;
        let (encoded, consumed) = decode_gossip_transaction_payload(bytes)?;
        ncore::note_payload_access(bytes, consumed);
        Ok(Self::undecoded_frame(encoded))
    }
}
impl<'a> ncore::DecodeFromSlice<'a> for GossipTransaction {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), ncore::Error> {
        let (encoded, consumed) = decode_gossip_transaction_payload(bytes)?;
        Ok((Self::undecoded_frame(encoded), consumed))
    }
}
/// Visibility plane for transaction gossip frames.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::gossiper::GossipPlane")]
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
    let encoded_plane_len = gossip_plane_encoded_len()?;
    let mut total = ncore::len_prefix_len(txs_payload_len).checked_add(txs_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(routes_payload_len))?
        .checked_add(routes_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(plans_payload_len))?
        .checked_add(plans_payload_len)?;
    total = total
        .checked_add(ncore::len_prefix_len(encoded_plane_len))?
        .checked_add(encoded_plane_len)?;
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
fn gossip_encoded_vec_payload_len_exact<'a, T>(items: impl Iterator<Item = &'a T>) -> Option<usize>
where
    T: SerializePayload + 'a,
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
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::gossiper::GossipRoute")]
#[derive(Debug, Clone, Copy, Decode, Encode)]
pub struct GossipRoute {
    /// Lane assigned to the transaction at the sender.
    pub lane_id: LaneId,
    /// Dataspace assigned to the transaction at the sender.
    pub dataspace_id: DataSpaceId,
}
/// Node-local proof obligations for one frame, never serialized.
#[derive(Clone, Copy)]
struct GossipDispatch<'a> {
    generation: u64,
    admissions: &'a [(EntrypointHash, u64)],
}

struct PartitionedGossipBatch {
    message: TransactionGossip,
    /// Canonical identity of each message transaction, aligned with `message.txs`.
    admissions: Vec<(EntrypointHash, u64)>,
    requeue: Vec<u64>,
    encoded_len: usize,
}
/// Pack queue entries into one frame-capped message, requeueing the rest.
///
/// Each item wraps the queue's exact canonical frame and identity: no transaction graph is
/// copied, re-encoded or re-hashed.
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
    let mut admissions = Vec::with_capacity(reserved);
    let mut requeue = Vec::with_capacity(txs.len());
    let mut encoded_len = gossip_message_empty_len().unwrap_or(0);
    let route_entry_len = gossip_route_encoded_len()
        .and_then(|route_len| ncore::len_prefix_len(route_len).checked_add(route_len));
    let Some(route_entry_len) = route_entry_len.filter(|_| frame_cap_bytes != 0) else {
        requeue.extend(txs.into_iter().map(|entry| entry.incarnation));
        return PartitionedGossipBatch {
            message,
            admissions,
            requeue,
            encoded_len,
        };
    };
    for entry in txs {
        let GossipBatchEntry {
            hash,
            incarnation,
            routing,
            routing_plan,
            payload,
        } = entry;
        if message.txs.len() >= max_count {
            requeue.push(incarnation);
            continue;
        }
        let gossip_transaction = GossipTransaction::lazy_from_encoded(payload, hash);
        let Some(tx_payload_len) = gossip_transaction.encoded_len_exact() else {
            requeue.push(incarnation);
            continue;
        };
        let Some(tx_entry_len) = ncore::len_prefix_len(tx_payload_len).checked_add(tx_payload_len)
        else {
            requeue.push(incarnation);
            continue;
        };
        let plan_len = routing_plan
            .encoded_len_exact()
            .or_else(|| routing_plan.encoded_len_hint())
            .unwrap_or_else(|| routing_plan.encode().len());
        let Some(plan_entry_len) = ncore::len_prefix_len(plan_len).checked_add(plan_len) else {
            requeue.push(incarnation);
            continue;
        };
        let Some(next_encoded_len) = encoded_len
            .checked_add(tx_entry_len)
            .and_then(|total| total.checked_add(route_entry_len))
            .and_then(|total| total.checked_add(plan_entry_len))
        else {
            requeue.push(incarnation);
            continue;
        };
        if next_encoded_len > frame_cap_bytes {
            requeue.push(incarnation);
            continue;
        }
        message.txs.push(gossip_transaction);
        message.routes.push(GossipRoute {
            lane_id: routing.lane_id,
            dataspace_id: routing.dataspace_id,
        });
        message.plans.push(routing_plan);
        admissions.push((hash, incarnation));
        encoded_len = next_encoded_len;
    }
    let mut exact_len = message.encoded_len_exact().unwrap_or(encoded_len);
    while exact_len > frame_cap_bytes && !message.txs.is_empty() {
        message.txs.pop();
        message.routes.pop();
        message.plans.pop();
        if let Some((_, removed)) = admissions.pop() {
            requeue.push(removed);
        }
        exact_len = message.encoded_len_exact().unwrap_or(exact_len);
    }
    PartitionedGossipBatch {
        message,
        admissions,
        requeue,
        encoded_len: exact_len,
    }
}
#[cfg(test)]
mod payload_codec_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::NetworkMessage;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        queue::{LaneRouter, RoutingDecision},
        state::{State, World},
    };
    use iroha_config::{
        kura::FsyncMode,
        parameters::{
            actual::{
                Kura as KuraConfig, LaneConfig as LaneGeometry, LaneProfile, Queue as QueueConfig,
                RelayMode, SoranetHandshake, SoranetPrivacy, SoranetVpn,
            },
            defaults,
        },
    };
    use iroha_config_base::WithOrigin;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Level,
        account::{AccountDetails, AccountValue},
        isi::{InstructionBox, Log},
        nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneVisibility},
        transaction::{
            TransactionBuilder,
            signed::{
                SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
                TransactionSignature, compute_sealed_transaction_commitment,
            },
        },
    };
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
    use iroha_primitives::{addr::socket_addr, numeric::Quantity, time::TimeSource};
    use iroha_test_samples::{
        ALICE_ID, ALICE_KEYPAIR, BOB_KEYPAIR, CARPENTER_KEYPAIR, PEER_KEYPAIR,
    };
    use norito::{codec::Decode, core as ncore};
    use std::{
        borrow::Cow,
        collections::BTreeSet,
        num::{NonZeroU32, NonZeroUsize},
        sync::Arc,
        time::Duration,
    };
    use tempfile::tempdir;
    pub(super) fn test_network_id() -> NetworkId {
        "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .expect("valid default test network id")
    }
    pub(super) fn build_transaction(
        message: &str,
    ) -> (SignedTransaction, AcceptedTransaction<'static>) {
        let authority = (*ALICE_ID).clone();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, message.to_string())])
        .sign(ALICE_KEYPAIR.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone()));
        (signed, accepted)
    }
    fn world_with_alice() -> World {
        world_with_account(&ALICE_ID)
    }
    /// A world holding `account`, with the fixture routing metadata and algorithm policy.
    fn world_with_account(account: &iroha_data_model::account::AccountId) -> World {
        let mut world = World::new();
        world.accounts.insert(
            account.clone(),
            AccountValue::new(AccountDetails::default()),
        );
        // This component fixture needs explicit routing metadata; it has no signed
        // genesis, certified history or native publication authority.
        let budget = world.sccp_committee_generations.allocation_budget();
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("admitted parameter-only fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ),
            budget,
        )
        .expect("valid fixture parameters");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
                Algorithm::Secp256k1,
            ])
            .expect("explicit two-algorithm gossip fixture policy")
            .into_parameter()
            .unwrap(),
            budget,
        )
        .unwrap();
        parameters.commit();
        world
    }
    /// Run a fixture's writes to committed State the way a block commit publishes them:
    /// under the State writer, inside one State publication.
    ///
    /// A fixture that changes committed State after a gossiper's first admission goes
    /// through here, so that the gossiper reads a new Nexus view as it does on a node. The
    /// writes must not read a State view: views wait for the publication to end.
    pub(super) fn publish_state_fixture<R>(state: &State, write: impl FnOnce() -> R) -> R {
        let before = state.state_view_generation();
        let written = state.with_held_view_publication_for_reader_test(|_| write());
        assert_eq!(
            state.state_view_generation(),
            before + 2,
            "a State publication ends every view read before it"
        );
        written
    }
    /// The Nexus view the gossiper keeps for its inbound route checks, if it has read one.
    fn cached_inbound_view(gossiper: &TransactionGossiper) -> Option<Arc<InboundNexusView>> {
        gossiper.inbound_nexus.view.lock().clone()
    }
    fn install_active_single_lane_nexus(state: &State) {
        let lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("non-zero lane count"),
            vec![LaneConfig::default()],
        )
        .expect("authoritative default lane catalog");
        let mut nexus = state.nexus.write();
        nexus.autoscale.enabled = false;
        nexus.lane_catalog = lane_catalog;
        nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = DataSpaceCatalog::default();
        nexus.routing_policy = iroha_config::parameters::actual::LaneRoutingPolicy::default();
        nexus.fees.base_fee = Quantity::zero();
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
    }
    pub(super) fn payload_for(tx: &SignedTransaction) -> Arc<Vec<u8>> {
        Arc::new(encode_transaction_entrypoint(
            &TransactionEntrypoint::External(tx.clone()),
        ))
    }
    fn plan_for_route(route: GossipRoute) -> RoutingPlan {
        RoutingPlan::single(RoutingDecision::new(route.lane_id, route.dataspace_id))
    }
    fn default_plan() -> RoutingPlan {
        RoutingPlan::single(RoutingDecision::default())
    }
    fn decode_gossip_message(message: &TransactionGossip) -> TransactionGossip {
        let encoded = message.encode();
        Decode::decode(&mut encoded.as_slice()).expect("decode transaction gossip")
    }
    fn corrupt_signature(tx: &mut SignedTransaction) {
        let mut signature_payload = tx.signature().payload().payload().to_vec();
        let flip_index = signature_payload
            .len()
            .checked_sub(1)
            .expect("transaction signature payload should never be empty");
        signature_payload[flip_index] ^= 0xFF;
        let forged_signature = iroha_crypto::Signature::try_from_bytes(&signature_payload)
            .expect("tampered gossip signature remains structurally admissible");
        tx.set_signature(TransactionSignature(
            iroha_crypto::SignatureOf::from_signature(forged_signature),
        ));
    }
    #[test]
    fn gossip_transaction_hash_from_framed_entrypoint_matches_canonical_hash() {
        let (signed, _accepted) = build_transaction("framed-entrypoint-hash");
        let entrypoint = TransactionEntrypoint::External(signed);
        let payload = Arc::new(encode_transaction_entrypoint(&entrypoint));
        let hash = crate::tx::entrypoint_hash_from_framed_bytes(payload.as_slice())
            .expect("hash framed entrypoint payload");
        assert_eq!(hash, entrypoint.hash());
        let gossip_tx = GossipTransaction::with_encoded(entrypoint, payload);
        assert_eq!(gossip_tx.hash(), Some(hash));
    }
    #[test]
    fn gossip_transaction_hash_rejects_zero_filled_logical_frame_tail() {
        let (signed, _accepted) = build_transaction("framed-entrypoint-zero-tail");
        let canonical = encode_transaction_entrypoint(&TransactionEntrypoint::External(signed));
        let view = ncore::from_bytes_view(&canonical).expect("canonical entrypoint frame");
        let flags = view.flags();
        let mut tailed_payload = view.as_bytes().to_vec();
        tailed_payload.push(0);
        let reframed =
            ncore::frame_bare_with_header_flags::<TransactionEntrypoint>(&tailed_payload, flags)
                .expect("reframe checksummed tailed payload");
        assert!(matches!(
            crate::tx::entrypoint_hash_from_framed_bytes(&reframed),
            Err(ncore::Error::LengthMismatch)
        ));
    }
    #[test]
    fn gossip_transaction_rejects_alternate_layout_frame() {
        let (signed, _accepted) = build_transaction("framed-entrypoint-alternate-layout");
        let entrypoint = TransactionEntrypoint::External(signed);
        let canonical = encode_transaction_entrypoint(&entrypoint);
        let alternate_flags = ncore::default_encode_flags() ^ ncore::header_flags::COMPACT_LEN;
        let alternate = {
            let _alternate = ncore::DecodeFlagsGuard::enter(alternate_flags);
            ncore::to_bytes(&entrypoint).expect("encode alternate-layout entrypoint")
        };
        assert_ne!(alternate, canonical);
        norito::decode_from_bytes::<TransactionEntrypoint>(&alternate)
            .expect("ordinary Norito accepts the advertised alternate layout");
        assert!(matches!(
            crate::tx::entrypoint_hash_from_framed_bytes(&alternate),
            Err(ncore::Error::NonCanonicalEncoding)
        ));
        assert!(matches!(
            decode_framed_transaction_entrypoint(&alternate),
            Err(ncore::Error::NonCanonicalEncoding)
        ));
    }
    fn build_sealed_commitment_entrypoint() -> TransactionEntrypoint {
        let network_id = test_network_id();
        let authority = (*ALICE_ID).clone();
        let inner = TransactionBuilder::new(
            network_id,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed-inner".to_string())])
        .sign(ALICE_KEYPAIR.private_key());
        let reveal_deadline_height = 10;
        let commitment = compute_sealed_transaction_commitment(
            &network_id,
            &inner,
            [0x5A; 32],
            reveal_deadline_height,
        );
        let payload = SealedTransactionCommitmentPayload::new(
            network_id,
            authority,
            commitment,
            5,
            reveal_deadline_height,
            None,
        );
        TransactionEntrypoint::SealedCommitment(SignedSealedTransactionCommitment::sign(
            payload,
            ALICE_KEYPAIR.private_key(),
        ))
    }

    fn checked_ram_lfe_policy_signer() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::MlDsa87)
            .expect("generate checked RAM-LFE policy signer")
    }

    fn register_large_hkdf_program_policy_tx() -> SignedTransaction {
        use iroha_crypto::ram_lfe::{RamLfeBackend, RamLfeVerificationMode, policy_commitment};
        use iroha_data_model::{
            isi::{Instruction as _, ram_lfe::RegisterRamLfeProgramPolicy},
            ram_lfe::{RamLfeProgramId, RamLfeProgramPolicy},
        };

        let owner = (*ALICE_ID).clone();
        let signer = checked_ram_lfe_policy_signer();
        let commitment = policy_commitment(&[0x42; 32], vec![0x5a; 64 * 1024])
            .expect("large supported HKDF policy commitment");
        let policy = RamLfeProgramPolicy::new(
            "gossip_large_hkdf"
                .parse::<RamLfeProgramId>()
                .expect("program id"),
            owner.clone(),
            RamLfeBackend::HkdfSha3_512PrfV1,
            RamLfeVerificationMode::Signed,
            commitment,
            signer.public_key().clone(),
        );
        crate::smartcontracts::isi::ram_lfe::validate_program_policy(&policy)
            .expect("gossip fixture uses a supported policy");
        let instructions: [InstructionBox; 1] =
            [Box::new(RegisterRamLfeProgramPolicy { policy }).into_instruction_box()];
        TransactionBuilder::new(
            test_network_id(),
            owner,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(instructions)
        .sign(ALICE_KEYPAIR.private_key())
    }
    #[test]
    fn gossip_transaction_decode_retains_the_exact_frame_without_decoding_its_body() {
        let (signed, _accepted) = build_transaction("gossip-undecoded-frame");
        let payload = payload_for(&signed);
        let wire = GossipTransaction::with_encoded(signed.clone(), Arc::clone(&payload)).encode();
        let (decoded, used) =
            <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(wire.as_slice())
                .expect("bound one canonical gossip frame");
        assert_eq!(used, wire.len());
        assert!(
            !decoded.is_entrypoint_materialized(),
            "transport decode must not materialize the entrypoint"
        );
        assert_eq!(
            decoded.hash(),
            None,
            "a peer frame has no identity until admission decodes it"
        );
        assert_eq!(decoded.payload().as_slice(), payload.as_slice());
        let (entrypoint, frame) = decoded.into_entrypoint_with_payload().unwrap();
        assert_eq!(entrypoint, TransactionEntrypoint::External(signed.clone()));
        assert_eq!(entrypoint.hash(), signed.hash_as_entrypoint());
        assert_eq!(frame.as_slice(), payload.as_slice());
        let via_try_deserialize: GossipTransaction =
            Decode::decode(&mut wire.as_slice()).expect("archived gossip transaction");
        assert!(!via_try_deserialize.is_entrypoint_materialized());
        assert_eq!(via_try_deserialize.hash(), None);
    }
    #[test]
    fn gossip_transaction_decode_refuses_noncanonical_layout_flags_before_admission() {
        let (signed, _accepted) = build_transaction("gossip-alternate-layout-transport");
        let entrypoint = TransactionEntrypoint::External(signed);
        let alternate = {
            let _alternate = ncore::DecodeFlagsGuard::enter(
                ncore::default_encode_flags() ^ ncore::header_flags::COMPACT_LEN,
            );
            ncore::to_bytes(&entrypoint).expect("encode alternate-layout entrypoint")
        };
        assert!(matches!(
            <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&alternate),
            Err(ncore::Error::NonCanonicalEncoding)
        ));
    }
    #[test]
    fn gossip_transaction_body_corruption_is_refused_by_the_single_admission_decode() {
        let (signed, _accepted) = build_transaction("gossip-corrupted-body");
        let mut frame = payload_for(&signed).to_vec();
        let last = frame.len() - 1;
        frame[last] ^= 0xFF;
        let (decoded, used) =
            <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&frame)
                .expect("header bounds the frame without decoding its body");
        assert_eq!(used, frame.len());
        assert!(decoded.clone().into_entrypoint_with_payload().is_err());
        assert!(!decoded.is_entrypoint_materialized());
    }
    #[test]
    fn gossip_frame_digest_requires_the_original_allocation_through_decode() {
        let (signed, _) = build_transaction("gossip-digest-owner");
        let encoded = payload_for(&signed);
        let original = GossipFrame::measure(&encoded);
        let lazy = GossipTransaction::undecoded_frame(Arc::clone(&encoded));
        assert!(!lazy.is_entrypoint_materialized());
        let (entrypoint, frame) = lazy.into_entrypoint_with_payload().unwrap();
        assert_eq!(entrypoint, TransactionEntrypoint::External(signed));
        assert_eq!(
            original.digest_for(&frame),
            Some(Hash::new(frame.as_slice()))
        );
        let copy = Arc::new(frame.as_ref().clone());
        assert_eq!(original.digest_for(&copy), None);
        let (other, _) = build_transaction("gossip-other-frame");
        assert_eq!(original.digest_for(&payload_for(&other)), None);
    }
    #[test]
    fn gossip_item_materialization_moves_unique_entrypoints_and_copies_shared_ones() {
        let (signed, _accepted) = build_transaction("owned-gossip-entrypoint");
        let expected = TransactionEntrypoint::External(signed.clone());
        let item = GossipTransaction::from(signed);
        let shared = item.clone();
        let (copied, _) = shared.into_entrypoint_with_payload().unwrap();
        assert_eq!(copied, expected);
        assert!(
            item.is_entrypoint_materialized(),
            "a remaining holder keeps its own materialized entrypoint"
        );
        assert_eq!(
            Arc::strong_count(item.entrypoint.as_ref().unwrap()),
            1,
            "the consumed holder released the shared entrypoint"
        );
        let (moved, _) = item.into_entrypoint_with_payload().unwrap();
        assert_eq!(moved, expected);
    }
    fn test_network_config(addr: iroha_primitives::addr::SocketAddr) -> NetworkConfig {
        let public_addr = addr.clone();
        NetworkConfig {
            address: WithOrigin::inline(addr),
            public_address: WithOrigin::inline(public_addr),
            relay_mode: RelayMode::Disabled,
            relay_hub_addresses: Vec::new(),
            relay_ttl: defaults::network::RELAY_TTL,
            soranet_handshake: SoranetHandshake::default(),
            soranet_privacy: SoranetPrivacy::default(),
            soranet_vpn: SoranetVpn::default(),
            lane_profile: LaneProfile::Core,
            require_sm_handshake_match: defaults::network::REQUIRE_SM_HANDSHAKE_MATCH,
            require_sm_openssl_preview_match: defaults::network::REQUIRE_SM_OPENSSL_PREVIEW_MATCH,
            idle_timeout: defaults::network::IDLE_TIMEOUT,
            preauth_timeout: defaults::network::PREAUTH_TIMEOUT,
            preauth_max_connections_per_ip:
                defaults::network::PREAUTH_MAX_CONNECTIONS_PER_IP,
            reply_writer_flush_timeout: defaults::network::REPLY_WRITER_FLUSH_TIMEOUT,
            connect_startup_delay: defaults::network::CONNECT_STARTUP_DELAY,
            dial_timeout: defaults::network::DIAL_TIMEOUT,
            peer_gossip_period: defaults::network::PEER_GOSSIP_PERIOD,
            peer_gossip_max_period: defaults::network::PEER_GOSSIP_PERIOD,
            trust_gossip: defaults::network::TRUST_GOSSIP,
            trust_decay_half_life: defaults::network::TRUST_DECAY_HALF_LIFE,
            trust_penalty_bad_gossip: defaults::network::TRUST_PENALTY_BAD_GOSSIP,
            trust_penalty_unknown_peer: defaults::network::TRUST_PENALTY_UNKNOWN_PEER,
            trust_min_score: defaults::network::TRUST_MIN_SCORE,
deferred_send_ttl: Duration::from_millis(defaults::network::DEFERRED_SEND_TTL_MS),
            deferred_send_max_per_peer: defaults::network::DEFERRED_SEND_MAX_PER_PEER,
            deferred_send_max_bytes_per_peer: defaults::network::DEFERRED_SEND_MAX_BYTES_PER_PEER,
            deferred_send_max_bytes_total: iroha_config::parameters::defaults::network::DEFERRED_SEND_MAX_BYTES_TOTAL,
            dns_refresh_interval: None,
            dns_refresh_ttl: None,
            p2p_proxy: None,
            p2p_proxy_required: false,
            p2p_no_proxy: Vec::new(),
            outbound_dial_allow_cidrs: Vec::new(),
            outbound_dial_deny_cidrs: Vec::new(),
            outbound_dial_allow_dns_suffixes: Vec::new(),
            outbound_dial_deny_dns_suffixes: Vec::new(),
            p2p_proxy_tls_verify: true,
            p2p_proxy_tls_pinned_cert_der_base64: None,
            quic_enabled: false,
            quic_datagrams_enabled: defaults::network::QUIC_DATAGRAMS_ENABLED,
            quic_datagram_max_payload_bytes: defaults::network::QUIC_DATAGRAM_MAX_PAYLOAD_BYTES.get(),
            quic_datagram_receive_buffer_bytes: defaults::network::QUIC_DATAGRAM_RECEIVE_BUFFER_BYTES.get(),
            quic_datagram_send_buffer_bytes: defaults::network::QUIC_DATAGRAM_SEND_BUFFER_BYTES.get(),
            p2p_queue_cap_high: defaults::network::P2P_QUEUE_CAP_HIGH,
            p2p_queue_cap_low: defaults::network::P2P_QUEUE_CAP_LOW,
            p2p_post_queue_cap: defaults::network::P2P_POST_QUEUE_CAP,
            p2p_outbound_frame_queue_max_high_bytes:
                defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_BYTES,
            p2p_outbound_frame_queue_max_low_bytes:
                defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_BYTES,
            p2p_outbound_frame_queue_max_high_frames:
                defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_FRAMES,
            p2p_outbound_frame_queue_max_low_frames:
                defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_FRAMES,
            p2p_subscriber_queue_cap: defaults::network::P2P_SUBSCRIBER_QUEUE_CAP,
            consensus_ingress_rate_per_sec: defaults::network::CONSENSUS_INGRESS_RATE_PER_SEC,
            consensus_ingress_burst: defaults::network::CONSENSUS_INGRESS_BURST,
            consensus_ingress_bytes_per_sec: defaults::network::CONSENSUS_INGRESS_BYTES_PER_SEC,
            consensus_ingress_bytes_burst: defaults::network::CONSENSUS_INGRESS_BYTES_BURST,
            consensus_ingress_critical_rate_per_sec:
                iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_RATE_PER_SEC,
            consensus_ingress_critical_burst:
                iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BURST,
            consensus_ingress_critical_bytes_per_sec:
                iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BYTES_PER_SEC,
            consensus_ingress_critical_bytes_burst:
                iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BYTES_BURST,
            consensus_ingress_penalty_threshold:
                defaults::network::CONSENSUS_INGRESS_PENALTY_THRESHOLD,
            consensus_ingress_penalty_window: Duration::from_millis(
                defaults::network::CONSENSUS_INGRESS_PENALTY_WINDOW_MS,
            ),
            consensus_ingress_penalty_cooldown: Duration::from_millis(
                defaults::network::CONSENSUS_INGRESS_PENALTY_COOLDOWN_MS,
            ),
            happy_eyeballs_stagger: defaults::network::HAPPY_EYEBALLS_STAGGER,
            addr_ipv6_first: false,
            max_incoming: None,
            max_total_connections: None,
            accept_rate_per_ip_per_sec: None,
            accept_burst_per_ip: None,
            max_accept_buckets: defaults::network::MAX_ACCEPT_BUCKETS,
            accept_bucket_idle: defaults::network::ACCEPT_BUCKET_IDLE,
            accept_prefix_v4_bits: defaults::network::ACCEPT_PREFIX_V4_BITS,
            accept_prefix_v6_bits: defaults::network::ACCEPT_PREFIX_V6_BITS,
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
            disconnect_on_post_overflow: defaults::network::DISCONNECT_ON_POST_OVERFLOW,
            max_frame_bytes: defaults::network::MAX_FRAME_BYTES.get(),
            tcp_nodelay: defaults::network::TCP_NODELAY,
            tcp_keepalive: Some(defaults::network::TCP_KEEPALIVE),
            max_frame_bytes_consensus: defaults::network::MAX_FRAME_BYTES_CONSENSUS.get(),
            max_frame_bytes_control: defaults::network::MAX_FRAME_BYTES_CONTROL.get(),
            max_frame_bytes_block_sync: defaults::network::MAX_FRAME_BYTES_BLOCK_SYNC.get(),
            max_frame_bytes_tx_gossip: defaults::network::MAX_FRAME_BYTES_TX_GOSSIP.get(),
            max_frame_bytes_peer_gossip: defaults::network::MAX_FRAME_BYTES_PEER_GOSSIP.get(),
            max_frame_bytes_health: defaults::network::MAX_FRAME_BYTES_HEALTH.get(),
            max_frame_bytes_connect: iroha_config::parameters::defaults::network::MAX_FRAME_BYTES_CONNECT.get(),
            max_frame_bytes_other: defaults::network::MAX_FRAME_BYTES_OTHER.get(),
            quic_max_idle_timeout: None,
        }
    }
    pub(super) fn closed_test_gossiper(resend_ticks: NonZeroU32) -> TransactionGossiper {
        closed_test_gossiper_with_world(resend_ticks, world_with_alice())
    }
    /// [`closed_test_gossiper`] over `world`.
    fn closed_test_gossiper_with_world(
        resend_ticks: NonZeroU32,
        world: World,
    ) -> TransactionGossiper {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(world, kura, live_query));
        install_active_single_lane_nexus(state.as_ref());
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let now = Instant::now();
        TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: defaults::network::TRANSACTION_GOSSIP_SIZE,
            gossip_resend_ticks: resend_ticks,
            gossip_tick: 0,
            gossip_deferred: vec![Vec::new(); resend_ticks.get() as usize],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network: IrohaNetwork::closed_for_tests(),
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue,
            state,
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        }
    }
    #[test]
    fn current_gossip_rejects_multiroute_work_without_suppressing_ordinary() {
        for shared in [false, true] {
            let gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
            let (multiroute, _) = build_transaction("unsupported multi-route");
            let (ordinary, _) = build_transaction("supported ordinary after rejected work");
            let ordinary_hash = TransactionEntrypoint::External(ordinary.clone()).hash();
            let multiroute_plan = RoutingPlan::native_amx(
                RoutingDecision::default(),
                vec![crate::queue::RouteLeg::new(
                    RoutingDecision::default(),
                    crate::queue::RouteLegRole::Participant,
                )],
            );
            let message = Arc::new(decode_gossip_message(&TransactionGossip {
                txs: vec![multiroute.into(), ordinary.into()],
                routes: vec![
                    GossipRoute {
                        lane_id: LaneId::SINGLE,
                        dataspace_id: DataSpaceId::UNIVERSAL
                    };
                    2
                ],
                plans: vec![multiroute_plan, default_plan()],
                plane: GossipPlane::Public,
            }));
            let retained = shared.then(|| Arc::clone(&message));
            gossiper.handle_transaction_gossip(message);
            assert_eq!(gossiper.queue.queued_len(), 1);
            assert!(gossiper.queue.contains_entrypoint_hash(ordinary_hash));
            drop(retained);
        }
    }
    #[test]
    fn gossip_admission_refuses_a_forged_witness_before_batching() {
        // The forgery input of `specs/account_id_commitment.md` section 4: Alice's payload with
        // the witness of another Ed25519 key and that key's valid signature. Gossip ingress
        // derives no fast-path key from it, refuses it (step W4) and, because neither a refusal
        // nor an unaccepted envelope claims the shared intent hash, still admits Alice's own
        // transaction, before or after it and in the same batch.
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
        let (honest, _) = build_transaction("gossip forged witness victim");
        let attacker =
            iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let forged = crate::unit_test_support::forged_witness_transaction(&honest, &attacker);
        let honest_hash = TransactionEntrypoint::External(honest.clone()).hash();
        assert_eq!(
            TransactionEntrypoint::External(forged.clone()).hash(),
            honest_hash
        );
        // Preparation decodes no key; the batch decodes one only after the checks, which
        // refuse this witness at step W4.
        assert!(
            AcceptedTransaction::prepare_signed_metadata(&forged)
                .decoded_key_for_test()
                .is_none()
        );
        let message = |txs: Vec<SignedTransaction>| {
            let routes = txs
                .iter()
                .map(|_| GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                })
                .collect();
            let plans = txs.iter().map(|_| default_plan()).collect();
            Arc::new(decode_gossip_message(&TransactionGossip {
                txs: txs.into_iter().map(Into::into).collect(),
                routes,
                plans,
                plane: GossipPlane::Public,
            }))
        };
        gossiper.handle_transaction_gossip(message(vec![forged.clone()]));
        assert_eq!(gossiper.queue.queued_len(), 0);
        gossiper.handle_transaction_gossip(message(vec![honest.clone()]));
        assert_eq!(gossiper.queue.queued_len(), 1);
        assert!(gossiper.queue.contains_entrypoint_hash(honest_hash));
        // Within one batch the forged envelope shares the honest intent; in either order the
        // honest envelope is the one admitted.
        for batch in [
            vec![forged.clone(), honest.clone()],
            vec![honest.clone(), forged.clone()],
        ] {
            let gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
            gossiper.handle_transaction_gossip(message(batch));
            assert_eq!(gossiper.queue.queued_len(), 1);
            assert!(gossiper.queue.contains_entrypoint_hash(honest_hash));
        }
    }
    #[test]
    fn gossip_spends_no_key_or_signature_work_on_a_policy_denied_input() {
        // Steps W and A precede every key decoding and equation on gossip ingress too
        // (`specs/account_id_commitment.md` section 5.3, "Batch prechecks"). A fresh authority
        // keeps the probe's counts to this test.
        use crate::tx::admission_work::Watch;
        let keys = iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let authority = iroha_data_model::account::AccountId::new(keys.public_key().clone());
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "gossip work probe".to_string())])
        .sign(keys.private_key());
        let gossip = || {
            Arc::new(decode_gossip_message(&TransactionGossip {
                txs: vec![signed.clone().into()],
                routes: vec![GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                }],
                plans: vec![default_plan()],
                plane: GossipPlane::Public,
            }))
        };
        // The fixture policy admits Ed25519: the input joins the batch and is admitted.
        let admitting = closed_test_gossiper_with_world(
            NonZeroU32::new(1).unwrap(),
            world_with_account(&authority),
        );
        {
            let watch = Watch::new(&authority);
            admitting.handle_transaction_gossip(gossip());
            assert_eq!(admitting.queue.queued_len(), 1);
            let work = watch.work();
            assert!(
                work.key_parses >= 1 && work.signature_checks >= 1,
                "{work:?}"
            );
        }
        // The forgery input of `specs/account_id_commitment.md` section 4: this payload with
        // another key's witness and that key's valid signature. The batch precheck refuses it at
        // step W4, before any key decoding or equation, and it joins no batch.
        {
            let attacker =
                iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
            let forged = crate::unit_test_support::forged_witness_transaction(&signed, &attacker);
            let fresh = closed_test_gossiper_with_world(
                NonZeroU32::new(1).unwrap(),
                world_with_account(&authority),
            );
            let watch = Watch::new(&authority);
            fresh.handle_transaction_gossip(Arc::new(decode_gossip_message(&TransactionGossip {
                txs: vec![forged.into()],
                routes: vec![GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                }],
                plans: vec![default_plan()],
                plane: GossipPlane::Public,
            })));
            assert_eq!(fresh.queue.queued_len(), 0);
            let work = watch.work();
            assert!(work.witness_walks > 0, "step W4 refuses the forged witness");
            assert_eq!(
                (work.key_parses, work.pop_checks, work.signature_checks),
                (0, 0, 0),
                "{work:?}"
            );
        }
        // Without Ed25519 in the committed policy the same input is refused at step A, before
        // any key decoding or equation, and joins no batch.
        let denying = closed_test_gossiper_with_world(
            NonZeroU32::new(1).unwrap(),
            world_with_account(&authority),
        );
        let mut parameters = crate::state::parameter_cell_block_for_testing(&denying.state.world)
            .expect("parameter-only fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Secp256k1,
            ])
            .unwrap()
            .into_parameter()
            .unwrap(),
            denying
                .state
                .world
                .sccp_committee_generations
                .allocation_budget(),
        )
        .unwrap();
        parameters.commit();
        let watch = Watch::new(&authority);
        denying.handle_transaction_gossip(gossip());
        assert_eq!(denying.queue.queued_len(), 0);
        let work = watch.work();
        assert!(work.witness_walks > 0, "step W precedes step A");
        assert_eq!(
            (work.key_parses, work.pop_checks, work.signature_checks),
            (0, 0, 0)
        );
    }
    /// Preparation follows L and A on gossip ingress (`specs/account_id_commitment.md` section
    /// 9.4, D3): byte-identical frame deduplication stays first, and a signed input's intent
    /// identity, known-status lookup, cache lookup and metadata depth parse follow its checks
    /// before step S. An envelope one byte over the governed L and a bound input with a
    /// policy-denied algorithm are refused with none of them; the admitted control derives its
    /// identities once.
    #[test]
    fn gossip_derives_no_identity_for_an_over_limit_or_policy_denied_input() {
        use crate::tx::admission_work::Watch;
        let keys = iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let authority = iroha_data_model::account::AccountId::new(keys.public_key().clone());
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        // The control is admitted at the wall clock after both refused cases; on a loaded host
        // that can pass the default 100 s lifetime, and an expired control would be refused at
        // its envelope checks.
        builder.set_ttl(Duration::from_secs(60 * 60));
        let signed = builder
            .with_instructions([Log::new(Level::INFO, "gossip identity probe".to_string())])
            .sign(keys.private_key());
        let gossip = || {
            Arc::new(decode_gossip_message(&TransactionGossip {
                txs: vec![signed.clone().into()],
                routes: vec![GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                }],
                plans: vec![default_plan()],
                plane: GossipPlane::Public,
            }))
        };
        let encoded_len = AcceptedTransaction::prepare_signed_metadata(&signed).encoded_len;
        let over_limit = iroha_data_model::parameter::Parameter::Transaction(
            iroha_data_model::parameter::TransactionParameter::MaxTxBytes(
                core::num::NonZeroU64::new(u64::try_from(encoded_len - 1).unwrap()).unwrap(),
            ),
        );
        let denying =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Secp256k1,
            ])
            .unwrap()
            .into_parameter()
            .unwrap();
        let governed = |parameter: iroha_data_model::parameter::Parameter| {
            let gossiper = closed_test_gossiper_with_world(
                NonZeroU32::new(1).unwrap(),
                world_with_account(&authority),
            );
            let mut parameters =
                crate::state::parameter_cell_block_for_testing(&gossiper.state.world)
                    .expect("parameter-only fixture block");
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                parameter,
                gossiper
                    .state
                    .world
                    .sccp_committee_generations
                    .allocation_budget(),
            )
            .unwrap();
            parameters.commit();
            gossiper
        };
        for (gossiper, case) in [
            (governed(over_limit), "one byte over L"),
            (governed(denying), "policy-denied algorithm"),
        ] {
            // The message is built, as a peer's, before the watches start.
            let message = gossip();
            let watch = Watch::new(&authority);
            // Every identity entry point call, memo hits included (`identity_probe`).
            let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(&authority);
            gossiper.handle_transaction_gossip(message);
            assert_eq!(gossiper.queue.queued_len(), 0, "{case}");
            assert_eq!(raw.hashes(), 0, "{case}: an identity entry point ran");
            let work = watch.work();
            assert_eq!(
                (
                    work.identity_hashes,
                    work.json_traversals,
                    work.evidence_lookups
                ),
                (0, 0, 0),
                "{case}: {work:?}"
            );
        }
        let admitting = closed_test_gossiper_with_world(
            NonZeroU32::new(1).unwrap(),
            world_with_account(&authority),
        );
        let message = gossip();
        let watch = Watch::new(&authority);
        let raw = iroha_data_model::transaction::signed::identity_probe::Watch::new(&authority);
        admitting.handle_transaction_gossip(message);
        assert_eq!(admitting.queue.queued_len(), 1);
        // The positive control on the same path.
        assert!(raw.hashes() > 0, "the control derives its identities");
        let work = watch.work();
        assert_eq!(
            (work.identity_hashes, work.json_traversals),
            (1, 1),
            "derived once, after the checks: {work:?}"
        );
    }
    /// Every check before step S keeps precedence over the signature on gossip ingress
    /// (`specs/account_id_commitment.md` section 5.3; review round 1, item 4). An expired
    /// transaction and one carrying retired fee metadata, each with a signature by another key,
    /// are refused before any key decoding or equation, for the expiry and the fee intent, and
    /// an honest control joins the batch and is admitted.
    #[test]
    fn gossip_refuses_combined_faults_before_any_signature_work() {
        use crate::tx::admission_work::Watch;
        let keys = iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let stranger =
            iroha_crypto::KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let authority = iroha_data_model::account::AccountId::new(keys.public_key().clone());
        let build = |metadata: iroha_model_base::metadata::Metadata, expired: bool| {
            let mut builder = TransactionBuilder::new(
                test_network_id(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "gossip combined faults".to_string())])
            .with_metadata(metadata);
            if expired {
                builder.set_creation_time(
                    TimeSource::new_system()
                        .get_unix_time()
                        .saturating_sub(Duration::from_secs(60)),
                );
                builder.set_ttl(Duration::from_millis(1));
            }
            builder.sign(keys.private_key())
        };
        let badly_signed = |mut tx: SignedTransaction| {
            tx.set_signature(TransactionSignature(
                iroha_crypto::SignatureOf::try_new(stranger.private_key(), tx.payload())
                    .expect("a signature by another key"),
            ));
            tx
        };
        let mut retired = iroha_model_base::metadata::Metadata::default();
        retired.insert(
            "fee_sponsor".parse().expect("valid metadata key"),
            iroha_primitives::json::Json::new("retired".to_owned()),
        );
        // The signing builders refuse retired fee metadata, so the stranger's signature is
        // attached to the built payload directly.
        let retired_fee_badly_signed = {
            let builder = TransactionBuilder::new(
                test_network_id(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "gossip combined faults".to_string())])
            .with_metadata(retired);
            let signature = iroha_crypto::Signature::try_new(
                stranger.private_key(),
                &builder.payload_hash_bytes(),
            )
            .expect("a signature by another key");
            builder
                .try_build_with_signature(signature, keys.public_key())
                .expect("the fixture key controls its account")
        };
        let gossip = |tx: SignedTransaction| {
            Arc::new(decode_gossip_message(&TransactionGossip {
                txs: vec![tx.into()],
                routes: vec![GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                }],
                plans: vec![default_plan()],
                plane: GossipPlane::Public,
            }))
        };
        let policy = iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            Algorithm::Ed25519,
        ])
        .unwrap();
        for (case, tx) in [
            (
                "expired",
                badly_signed(build(iroha_model_base::metadata::Metadata::default(), true)),
            ),
            ("retired fee metadata", retired_fee_badly_signed),
        ] {
            // The refusal admission gives it is the earlier check's.
            let refusal = AcceptedTransaction::validate_with_now(
                &tx,
                &test_network_id(),
                Duration::ZERO,
                iroha_data_model::parameter::TransactionParameters::default(),
                &policy,
                TimeSource::new_system().get_unix_time(),
            )
            .expect_err(case);
            assert!(
                match &refusal {
                    crate::tx::AcceptTransactionFail::TransactionExpired { .. } =>
                        case == "expired",
                    crate::tx::AcceptTransactionFail::SignatureVerification(failure) => {
                        case == "retired fee metadata" && failure.detail.contains("fee_sponsor")
                    }
                    _ => false,
                },
                "{case}: {refusal:?}"
            );
            let gossiper = closed_test_gossiper_with_world(
                NonZeroU32::new(1).unwrap(),
                world_with_account(&authority),
            );
            let watch = Watch::new(&authority);
            gossiper.handle_transaction_gossip(gossip(tx));
            assert_eq!(gossiper.queue.queued_len(), 0, "{case}");
            let work = watch.work();
            assert_eq!(
                (work.key_parses, work.signature_checks),
                (0, 0),
                "{case}: refused before step S"
            );
        }
        let gossiper = closed_test_gossiper_with_world(
            NonZeroU32::new(1).unwrap(),
            world_with_account(&authority),
        );
        gossiper.handle_transaction_gossip(gossip(build(
            iroha_model_base::metadata::Metadata::default(),
            false,
        )));
        assert_eq!(gossiper.queue.queued_len(), 1, "the honest control");
    }
    #[test]
    fn transaction_gossip_priority_elevates_under_queue_age_pressure() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(2).expect("nonzero resend ticks"));
        let (_signed, accepted) = build_transaction("priority-pressure");
        gossiper
            .queue
            .push(accepted, gossiper.state.view())
            .expect("queue accepts tx");
        gossiper
            .queue
            .set_pressure_age_budget_for_tests(Duration::from_secs(60));
        assert_eq!(gossiper.gossip_priority(), Priority::Low);
        gossiper
            .queue
            .set_pressure_age_budget_for_tests(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(gossiper.gossip_priority(), Priority::High);
    }
    #[test]
    fn tx_gossip_frame_cap_rejects_invalid_identities_overflow_and_empty_capacity() {
        let key = KeyPair::try_from_seed(vec![0xE3; 32], Algorithm::BlsNormal).unwrap();
        let peer = PeerId::new(key.public_key().clone());
        let foreign_key = KeyPair::try_from_seed(vec![0xE4; 32], Algorithm::Ed25519).unwrap();
        let foreign = PeerId::new(foreign_key.public_key().clone());
        let mut config = test_network_config(socket_addr!(127.0.0.1:0));
        assert!(tx_gossip_frame_payload_cap(&config, &peer, &peer) > 0);
        assert_eq!(tx_gossip_frame_payload_cap(&config, &foreign, &peer), 0);
        assert_eq!(tx_gossip_frame_payload_cap(&config, &peer, &foreign), 0);
        assert_eq!(
            tx_gossip_data_frame_len(&peer, Some(&peer), usize::MAX),
            None
        );
        config.max_frame_bytes_tx_gossip = 0;
        assert_eq!(tx_gossip_frame_payload_cap(&config, &peer, &peer), 0);
        config.max_frame_bytes_tx_gossip = 1;
        assert_eq!(tx_gossip_frame_payload_cap(&config, &peer, &peer), 0);
        config.max_frame_bytes_tx_gossip = 256 * 1024;
        config.max_frame_bytes = 0;
        assert_eq!(tx_gossip_frame_payload_cap(&config, &peer, &peer), 0);
    }
    #[test]
    fn ram_lfe_policy_signer_uses_checked_mldsa87_generation() {
        let keypair = checked_ram_lfe_policy_signer();
        assert_eq!(
            keypair
                .public_key()
                .try_algorithm()
                .expect("checked RAM-LFE policy signer algorithm"),
            Algorithm::MlDsa87
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn gossiper_tx_frame_cap_respects_encrypted_frame_limit() {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(World::new(), kura, live_query));
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let mut network_cfg = test_network_config(socket_addr!(127.0.0.1:0));
        network_cfg.max_frame_bytes = 512;
        network_cfg.max_frame_bytes_tx_gossip = 1024;
        let self_peer_id = PeerId::new(PEER_KEYPAIR.public_key().clone());
        let max_peer_id = self_peer_id.clone();
        let expected = tx_gossip_frame_payload_cap(&network_cfg, &self_peer_id, &max_peer_id);
        let network = IrohaNetwork::closed_for_tests();
        let gossiper = TransactionGossiper::from_config(
            Config {
                gossip_period: Duration::from_millis(1000),
                gossip_size: NonZeroU32::new(1).expect("nonzero size"),
                gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
                dataspace: DataspaceGossip::default(),
            },
            &network_cfg,
            self_peer_id,
            max_peer_id,
            network,
            queue,
            Arc::clone(&state),
        );
        assert_eq!(gossiper.tx_frame_cap, expected);
    }
    #[test]
    fn idle_gossip_advances_without_losing_a_later_candidate_or_resend() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        assert!(!gossiper.queue.has_gossip_candidates());
        let tick = gossiper.gossip_tick;
        gossiper.gossip_transactions();
        assert_eq!(gossiper.gossip_tick, tick + 1);
        let (_signed, accepted) = build_transaction("arrived after an empty gossip poll");
        let hash = accepted.hash_as_entrypoint();
        gossiper
            .queue
            .push(accepted, gossiper.state.view())
            .unwrap();
        assert!(gossiper.queue.has_gossip_candidates());
        let batch = gossiper.queue.gossip_batch(1, &gossiper.state.view());
        assert_eq!(batch[0].hash, hash);
        assert!(!gossiper.queue.has_gossip_candidates());
        gossiper.queue.requeue_gossip_hashes([hash]);
        assert!(gossiper.queue.has_gossip_candidates());
        assert_eq!(
            gossiper.queue.gossip_batch(1, &gossiper.state.view())[0].hash,
            hash
        );
    }

    #[test]
    fn gossip_defers_requeue_until_resend_tick() {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(world_with_alice(), kura, live_query));
        install_active_single_lane_nexus(state.as_ref());
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let (_signed, accepted) = build_transaction("defer");
        queue
            .push(accepted, state.view())
            .expect("queue accepts tx");
        let batch = queue.gossip_batch(1, &state.view());
        assert_eq!(batch.len(), 1);
        let incarnation = batch[0].incarnation;
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let now = Instant::now();
        let mut gossiper = TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: NonZeroU32::new(1).expect("nonzero size"),
            gossip_resend_ticks: resend_ticks,
            gossip_tick: 0,
            gossip_deferred: vec![Vec::new(); resend_ticks.get() as usize],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network: IrohaNetwork::closed_for_tests(),
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue: Arc::clone(&queue),
            state: Arc::clone(&state),
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        };
        gossiper.release_deferred_gossip();
        gossiper.defer_gossip([incarnation]);
        gossiper.advance_gossip_tick();
        assert!(queue.gossip_batch(1, &state.view()).is_empty());
        gossiper.release_deferred_gossip();
        gossiper.advance_gossip_tick();
        assert!(queue.gossip_batch(1, &state.view()).is_empty());
        gossiper.release_deferred_gossip();
        let batch = queue.gossip_batch(1, &state.view());
        assert_eq!(batch.len(), 1);
    }
    #[test]
    fn gossip_deferred_slot_deduplicates_repeated_hashes() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let (_signed, accepted) = build_transaction("deferred-dedup");
        gossiper
            .queue
            .push(accepted, gossiper.state.view())
            .expect("queue accepts tx");
        let id = gossiper.queue.gossip_batch_with_state(1, &gossiper.state)[0].incarnation;
        gossiper.defer_gossip([id, id]);
        gossiper.defer_gossip([id]);
        assert_eq!(
            gossiper.gossip_deferred[gossiper.deferred_index()].len(),
            1,
            "same entrypoint hash should be retained once per resend slot"
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn gossip_dispatch_rechecks_original_publication_before_each_target() {
        use crate::governance::manifest::LaneManifestRegistry;

        let (mut gossiper, route) = restricted_gossip_fixture();
        let (signed, _) = build_transaction("publication between target decisions");
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![route],
            plans: vec![plan_for_route(route)],
            plane: GossipPlane::Restricted,
        }));
        let queue = Arc::clone(&gossiper.queue);
        let state = Arc::clone(&gossiper.state);
        let generation = state.state_view_generation();
        let frame = partition_gossip_batch(
            1,
            usize::MAX,
            GossipPlane::Restricted,
            queue.gossip_batch_with_state(1, &state),
        );
        assert_eq!(frame.admissions.len(), 1);
        let dispatch = GossipDispatch {
            generation,
            admissions: &frame.admissions,
        };
        assert!(queue.gossip_dispatch_current(&state, generation, &frame.admissions));

        state.install_lane_manifests_for_testing(&Arc::new(LaneManifestRegistry::empty()));
        let current = state.state_view_generation();
        assert_ne!(generation, current);
        assert!(
            !queue.gossip_dispatch_current(&state, generation, &frame.admissions),
            "an earlier publication cannot authorize a later gossip target"
        );
        let peer = gossiper.self_peer_id.clone();
        let (hash, incarnation) = frame.admissions[0];
        assert!(
            gossiper
                .post_unsent_gossip_to_peer(
                    dispatch,
                    &peer,
                    &Arc::new(frame.message),
                    &[PeerRecentSendKey::new(hash)],
                    frame.encoded_len,
                    Priority::Low,
                )
                .is_none()
        );
        assert!(gossiper.peer_recently_sent.is_empty());
        queue.requeue_gossip_admissions(vec![incarnation]);
        let retry = queue.gossip_batch_with_state(1, &state);
        assert_eq!(retry.len(), 1);
        assert_eq!((retry[0].hash, retry[0].incarnation), (hash, incarnation));
        assert!(queue.gossip_dispatch_current(&state, current, &frame.admissions));
    }

    #[test]
    fn gossip_dispatch_and_delayed_retry_cannot_adopt_same_hash_readmission() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
        let queue = Arc::clone(&gossiper.queue);
        let state = Arc::clone(&gossiper.state);
        let generation = state.state_view_generation();
        let (_, tx) = build_transaction("same bytes after clear");
        queue.push(tx.clone(), state.view()).unwrap();
        let original = queue.gossip_batch_with_state(1, &state);
        let admission = (original[0].hash, original[0].incarnation);
        assert!(queue.gossip_dispatch_current(&state, generation, &[admission]));
        gossiper.gossip_public(
            GossipPass::Tick,
            DataSpaceId::UNIVERSAL,
            &[LaneId::SINGLE],
            original,
            1,
            generation,
        );
        assert_eq!(
            gossiper.gossip_deferred[gossiper.deferred_index()],
            [admission.1]
        );
        queue.clear_all();
        queue.push(tx, state.view()).unwrap();
        let replacement = queue.gossip_batch_with_state(1, &state);
        assert_eq!(replacement[0].hash, admission.0);
        assert_ne!(replacement[0].incarnation, admission.1);
        assert!(
            !queue.gossip_dispatch_current(&state, generation, &[admission]),
            "a prepared gossip frame cannot borrow a replacement admission"
        );
        gossiper.advance_gossip_tick();
        gossiper.release_deferred_gossip();
        assert!(queue.gossip_batch_with_state(1, &state).is_empty());
        assert_eq!(queue.queued_len(), 1);
        assert!(queue.gossip_dispatch_current(
            &state,
            generation,
            &[(replacement[0].hash, replacement[0].incarnation)]
        ));
    }

    #[test]
    fn public_broadcast_retry_hashes_return_to_gossip_backlog() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let (_signed, accepted) = build_transaction("public-broadcast-retry");
        gossiper
            .queue
            .push(accepted, gossiper.state.view())
            .expect("queue accepts tx");
        let first_batch = gossiper.queue.gossip_batch(1, &gossiper.state.view());
        assert_eq!(first_batch.len(), 1);
        let incarnation = first_batch[0].incarnation;
        assert!(
            gossiper
                .queue
                .gossip_batch(1, &gossiper.state.view())
                .is_empty()
        );
        gossiper.defer_gossip([incarnation]);
        gossiper.advance_gossip_tick();
        gossiper.release_deferred_gossip();
        assert!(
            gossiper
                .queue
                .gossip_batch(1, &gossiper.state.view())
                .is_empty(),
            "retry should wait until the configured resend tick"
        );
        gossiper.advance_gossip_tick();
        gossiper.release_deferred_gossip();
        let retried_batch = gossiper.queue.gossip_batch(1, &gossiper.state.view());
        assert_eq!(retried_batch.len(), 1);
    }
    #[test]
    fn gossip_backpressure_cooldown_respects_last_drop() {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(World::new(), kura, live_query));
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let now = Instant::now();
        let mut gossiper = TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: NonZeroU32::new(1).expect("nonzero size"),
            gossip_resend_ticks: resend_ticks,
            gossip_tick: 0,
            gossip_deferred: vec![Vec::new(); resend_ticks.get() as usize],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: u64::MAX,
            last_drop_at: Some(now),
            network: IrohaNetwork::closed_for_tests(),
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue,
            state,
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        };
        assert!(gossiper.gossip_backpressure_active(now, u64::MAX));
        let cooldown = gossiper.backpressure_cooldown();
        let past = now
            .checked_sub(cooldown.saturating_add(Duration::from_millis(1)))
            .unwrap_or(now);
        gossiper.last_drop_at = Some(past);
        assert!(!gossiper.gossip_backpressure_active(now, u64::MAX));
    }
    #[test]
    fn sustained_relay_drops_cannot_extend_another_routes_gossip_cooldown() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        gossiper.last_drop_count = 0;
        let now = Instant::now();
        let period = gossiper.gossip_period;
        for tick in 0..9 {
            let blocked =
                gossiper.gossip_backpressure_active(now + period * tick, u64::from(tick) + 1);
            assert_eq!(
                blocked,
                tick % 3 != 2,
                "shared relay drops must permit a gossip turn after each configured cooldown"
            );
        }
        assert!(!gossiper.gossip_backpressure_active(now + period * 9, 9));
    }
    fn ordinary_send_key(entrypoint_hash: EntrypointHash) -> PeerRecentSendKey {
        PeerRecentSendKey { entrypoint_hash }
    }
    #[test]
    fn peer_recent_suppression_expires_after_ttl_ticks() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
        let (signed, _) = build_transaction("suppression-expiry");
        let key = ordinary_send_key(signed.hash_as_entrypoint());
        gossiper.remember_peer_recent_sends(
            std::slice::from_ref(&peer),
            std::slice::from_ref(&key),
            1,
        );
        let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
            vec![peer.clone()],
            std::slice::from_ref(&key),
        );
        assert!(
            targets.is_empty(),
            "all-suppressed target sets should wait for resend TTL instead of replaying immediately"
        );
        assert_eq!(suppressed, 1);
        for _ in 0..GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS {
            gossiper.expire_peer_recent_suppression();
            gossiper.advance_gossip_tick();
        }
        gossiper.expire_peer_recent_suppression();
        let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
            vec![peer.clone()],
            std::slice::from_ref(&key),
        );
        assert_eq!(targets, vec![peer]);
        assert_eq!(suppressed, 0);
    }
    #[test]
    fn peer_recent_suppression_deduplicates_same_tick_entries() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
        let (signed, _) = build_transaction("suppression-same-tick-dedup");
        let key = ordinary_send_key(signed.hash_as_entrypoint());
        let slot = gossiper.peer_recent_slot_for_tick(
            gossiper
                .gossip_tick
                .saturating_add(GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64),
        );
        gossiper.remember_peer_recent_sends(
            std::slice::from_ref(&peer),
            std::slice::from_ref(&key),
            1,
        );
        gossiper.remember_peer_recent_sends(
            std::slice::from_ref(&peer),
            std::slice::from_ref(&key),
            1,
        );
        assert_eq!(
            gossiper.peer_recent_ring[slot].len(),
            1,
            "same peer/hash expiry should have one ring entry"
        );
    }
    #[test]
    fn peer_recent_suppression_groups_changed_keys_in_target_order() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        let peers: [PeerId; 2] = [
            ALICE_KEYPAIR.public_key().clone().into(),
            BOB_KEYPAIR.public_key().clone().into(),
        ];
        let [a, b, c] = ["first", "second", "third"]
            .map(|name| ordinary_send_key(build_transaction(name).0.hash_as_entrypoint()));
        let ttl = gossiper.peer_recent_ttl_ticks(1);
        let slot = gossiper.peer_recent_slot_for_tick(ttl);
        gossiper.remember_peer_recent_sends(&peers[..1], &[a], 1);
        for _ in 0..2 {
            gossiper.remember_peer_recent_sends(&peers, &[a, b, a, c], 1);
        }
        let entries = &gossiper.peer_recent_ring[slot];
        assert_eq!(
            entries.iter().map(|e| e.key).collect::<Vec<_>>(),
            [a, b, c, a, b, c],
        );
        assert_eq!(
            entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.group.as_ref().map(|(peer, expiry)| (i, peer, *expiry)))
                .collect::<Vec<_>>(),
            [
                (0, &peers[0], ttl),
                (1, &peers[0], ttl),
                (3, &peers[1], ttl)
            ],
        );
        gossiper.gossip_tick = ttl;
        gossiper.expire_peer_recent_suppression();
        assert!(gossiper.peer_recent_ring[slot].is_empty());
        assert!(gossiper.peer_recently_sent.is_empty());
    }
    #[test]
    fn peer_recent_suppression_rotates_only_live_keys_when_first_is_stale() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        let peers: [PeerId; 2] = [
            ALICE_KEYPAIR.public_key().clone().into(),
            BOB_KEYPAIR.public_key().clone().into(),
        ];
        let [a, b, c] = ["first", "second", "third"]
            .map(|name| ordinary_send_key(build_transaction(name).0.hash_as_entrypoint()));
        let bytes = GOSSIP_RESEND_PACING_QUANTUM_BYTES + 1;
        let ttl = gossiper.peer_recent_ttl_ticks(bytes);
        let slot = gossiper.peer_recent_slot_for_tick(ttl);
        gossiper.remember_peer_recent_sends(&peers, &[a, b, c], bytes);
        gossiper.advance_gossip_tick();
        gossiper.remember_peer_recent_sends(&peers[..1], &[a, c], bytes);
        // All stale markers count until the original slot is visited.
        assert_eq!(gossiper.peer_recent_ring[slot].len(), 6);
        gossiper.gossip_tick = GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64;
        gossiper.expire_peer_recent_suppression();
        let entries = &gossiper.peer_recent_ring[slot];
        assert_eq!(
            entries.iter().map(|e| e.key).collect::<Vec<_>>(),
            [b, a, b, c]
        );
        assert_eq!(entries[0].group, Some((peers[0].clone(), ttl)));
        assert_eq!(entries[1].group, Some((peers[1].clone(), ttl)));
        assert!(entries[2..].iter().all(|e| e.group.is_none()));
        gossiper.advance_gossip_tick();
        gossiper.expire_peer_recent_suppression();
        gossiper.gossip_tick = ttl;
        gossiper.expire_peer_recent_suppression();
        assert!(!gossiper.peer_recently_sent.contains_key(&peers[1]));
        assert!(!gossiper.peer_recently_seen_all_keys(&peers[0], &[b]));
        assert!(gossiper.peer_recently_seen_all_keys(&peers[0], &[a, c]));
        gossiper.advance_gossip_tick();
        gossiper.expire_peer_recent_suppression();
        assert!(gossiper.peer_recently_sent.is_empty());
        assert!(gossiper.peer_recent_ring.iter().all(Vec::is_empty));
    }
    #[test]
    fn peer_recent_suppression_drops_stale_replaced_ring_entries() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
        let (signed, _) = build_transaction("suppression-stale-ring-entry");
        let key = ordinary_send_key(signed.hash_as_entrypoint());
        let ttl = GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64;
        let first_expiry = gossiper.gossip_tick.saturating_add(ttl);
        let first_slot = gossiper.peer_recent_slot_for_tick(first_expiry);
        gossiper.remember_peer_recent_sends(
            std::slice::from_ref(&peer),
            std::slice::from_ref(&key),
            1,
        );
        gossiper.advance_gossip_tick();
        let second_expiry = gossiper.gossip_tick.saturating_add(ttl);
        let second_slot = gossiper.peer_recent_slot_for_tick(second_expiry);
        gossiper.remember_peer_recent_sends(
            std::slice::from_ref(&peer),
            std::slice::from_ref(&key),
            1,
        );
        assert_eq!(gossiper.peer_recent_ring[first_slot].len(), 1);
        assert_eq!(gossiper.peer_recent_ring[second_slot].len(), 1);
        gossiper.gossip_tick = first_expiry;
        gossiper.expire_peer_recent_suppression();
        assert!(
            gossiper.peer_recent_ring[first_slot].is_empty(),
            "overwritten expiry entry should be dropped instead of retained forever"
        );
        assert!(
            gossiper
                .peer_recently_sent
                .get(&peer)
                .is_some_and(|seen| seen.get(&key) == Some(&second_expiry)),
            "newer suppression expiry should remain active"
        );
        gossiper.gossip_tick = second_expiry;
        gossiper.expire_peer_recent_suppression();
        assert!(
            !gossiper.peer_recently_sent.contains_key(&peer),
            "current suppression entry should still expire normally"
        );
    }
    #[test]
    fn peer_recent_suppression_keeps_peers_missing_any_hash() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let peer_a: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
        let peer_b: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
        let (signed_a, _) = build_transaction("peer-a");
        let (signed_b, _) = build_transaction("peer-b");
        let key_a = ordinary_send_key(signed_a.hash_as_entrypoint());
        let key_b = ordinary_send_key(signed_b.hash_as_entrypoint());
        let all_keys = vec![key_a, key_b];
        gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer_a), &[key_a], 1);
        gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer_b), &all_keys, 1);
        let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
            vec![peer_a.clone(), peer_b.clone()],
            &all_keys,
        );
        assert_eq!(targets, vec![peer_a]);
        assert_eq!(suppressed, 1);
    }
    #[test]
    fn peer_recent_suppression_defers_when_every_target_was_recently_sent() {
        let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
        let mut gossiper = closed_test_gossiper(resend_ticks);
        let peer_a: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
        let peer_b: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
        let (signed, _) = build_transaction("peer-recent-defer");
        let key = ordinary_send_key(signed.hash_as_entrypoint());
        let targets = vec![peer_a.clone(), peer_b.clone()];
        gossiper.remember_peer_recent_sends(&targets, std::slice::from_ref(&key), 1);
        let (targets, suppressed, replayed) = gossiper
            .filter_targets_or_replay_recent_suppressed(targets, std::slice::from_ref(&key));
        assert!(targets.is_empty());
        assert_eq!(suppressed, 2);
        assert!(!replayed);
    }
    #[test]
    fn large_gossip_frame_extends_suppression_until_relay_can_drain() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
        let (signed, _) = build_transaction("large-frame-pacing");
        let key = ordinary_send_key(signed.hash_as_entrypoint());
        let quantum = GOSSIP_RESEND_PACING_QUANTUM_BYTES;
        for (bytes, expected_ticks) in [
            (1, 8),
            (quantum, 8),
            (quantum + 1, 16),
            (960 * 1024, 32),
            (8 * 1024 * 1024, 32),
        ] {
            assert_eq!(gossiper.peer_recent_ttl_ticks(bytes), expected_ticks);
        }
        let frame_bytes = 10 * 1024 * 1024;
        let ttl = gossiper.peer_recent_ttl_ticks(frame_bytes);
        assert_eq!(ttl, 40);
        gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer), &[key], frame_bytes);
        gossiper.gossip_tick = GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64;
        gossiper.expire_peer_recent_suppression();
        let (targets, suppressed) =
            gossiper.filter_targets_by_peer_recent_suppression(vec![peer.clone()], &[key]);
        assert!(targets.is_empty());
        assert_eq!(suppressed, 1);
        gossiper.gossip_tick = ttl;
        gossiper.expire_peer_recent_suppression();
        let (targets, suppressed) =
            gossiper.filter_targets_by_peer_recent_suppression(vec![peer.clone()], &[key]);
        assert_eq!(targets, vec![peer]);
        assert_eq!(suppressed, 0);
    }
    #[test]
    fn new_small_input_does_not_resend_recent_large_input_to_same_peer() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
        let peer_a: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
        let peer_b: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
        let (large, _) = build_transaction(&"L".repeat(128 * 1024));
        let (small, _) = build_transaction("new-small-input");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let message = Arc::new(TransactionGossip {
            txs: vec![large.clone().into(), small.clone().into()],
            routes: vec![route, route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        });
        let keys = message
            .txs
            .iter()
            .map(|tx| PeerRecentSendKey::new(tx.hash().expect("locally built gossip identity")))
            .collect::<Vec<_>>();
        let full_len = message
            .as_ref()
            .encoded_len_exact()
            .expect("complete batch length");
        gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer_a), &keys[..1], full_len);

        let (filtered, filtered_keys, filtered_len) = gossiper
            .unsent_gossip_for_peer(&peer_a, &message, &keys, full_len)
            .expect("new input needs delivery");
        assert_eq!(filtered.txs.len(), 1);
        assert_eq!(filtered.txs[0].hash(), Some(small.hash_as_entrypoint()));
        assert_eq!(filtered_keys, keys[1..]);
        assert_eq!(filtered.routes.len(), 1);
        assert_eq!(filtered.plans.len(), 1);
        assert_eq!(filtered_len, filtered.as_ref().encode().len());
        assert!(filtered_len < full_len / 2);
        let network_bytes = NetworkMessage::TransactionGossiper(Arc::clone(&filtered)).encode();
        let decoded: NetworkMessage = Decode::decode(&mut network_bytes.as_slice())
            .expect("filtered batch is a valid network message");
        match decoded {
            NetworkMessage::TransactionGossiper(decoded) => {
                assert_eq!(decoded.txs.len(), 1);
                let (entrypoint, _) = decoded.txs[0]
                    .clone()
                    .into_entrypoint_with_payload()
                    .unwrap();
                assert_eq!(entrypoint.hash(), small.hash_as_entrypoint());
            }
            _ => panic!("filtered network message changed its variant"),
        }

        let (complete, complete_keys, complete_len) = gossiper
            .unsent_gossip_for_peer(&peer_b, &message, &keys, full_len)
            .expect("other peer needs complete batch");
        assert!(Arc::ptr_eq(&complete, &message));
        assert_eq!(complete_keys, keys);
        assert_eq!(complete_len, full_len);
    }
    include!("gossiper/gossip_partition_and_nexus_activity_tests.rs");
    #[test]
    fn validate_route_rejects_inactive_lane() {
        let lane = iroha_data_model::nexus::LaneConfig {
            id: LaneId::new(2),
            dataspace_id: DataSpaceId::new(9),
            alias: "inactive".to_string(),
            visibility: LaneVisibility::Restricted,
            ..iroha_data_model::nexus::LaneConfig::default()
        };
        let catalog = LaneCatalog::new(
            core::num::NonZeroU32::new(3).expect("nonzero lanes"),
            vec![lane],
        )
        .expect("lane catalog");
        let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
            id: DataSpaceId::new(9),
            alias: "inactive-dataspace".to_string(),
            description: None,
            fault_tolerance: 1,
        }])
        .expect("dataspace catalog");
        let active_lane_ids = BTreeSet::from([LaneId::SINGLE]);
        let route = GossipRoute {
            lane_id: LaneId::new(2),
            dataspace_id: DataSpaceId::new(9),
        };
        assert_eq!(
            validate_route(&catalog, &dataspace_catalog, &active_lane_ids, route),
            Err(DROP_REASON_INACTIVE_LANE)
        );
    }
    #[test]
    fn dataspace_plane_follows_the_single_dataspace_visibility() {
        let lane = |id: u32, alias: &str, visibility| iroha_data_model::nexus::LaneConfig {
            id: LaneId::new(id),
            dataspace_id: DataSpaceId::new(42),
            alias: alias.to_string(),
            visibility,
            ..iroha_data_model::nexus::LaneConfig::default()
        };
        let nonzero = core::num::NonZeroU32::new(2).expect("nonzero lanes");
        // A dataspace cannot mix public and restricted lanes.
        assert!(
            LaneCatalog::new(
                nonzero,
                vec![
                    lane(0, "public-lane", LaneVisibility::Public),
                    lane(1, "restricted-lane", LaneVisibility::Restricted),
                ],
            )
            .is_err()
        );
        let catalog = LaneCatalog::new(
            nonzero,
            vec![
                lane(0, "restricted-a", LaneVisibility::Restricted),
                lane(1, "restricted-b", LaneVisibility::Restricted),
            ],
        )
        .expect("lane catalog");
        let lane_config = LaneGeometry::from_catalog(&catalog);
        assert_eq!(
            dataspace_plane(&lane_config, DataSpaceId::new(42)),
            Some(GossipPlane::Restricted)
        );
    }
    #[test]
    fn dataspace_plane_handles_unknown_dataspace() {
        let catalog = LaneCatalog::default();
        let lane_config = LaneGeometry::from_catalog(&catalog);
        assert_eq!(dataspace_plane(&lane_config, DataSpaceId::new(999)), None);
    }
    #[test]
    fn gossip_plane_labels_are_stable() {
        assert_eq!(gossip_plane_label(GossipPlane::Public), "public");
        assert_eq!(gossip_plane_label(GossipPlane::Restricted), "restricted");
    }
    #[test]
    fn dataspace_label_renders_numeric_id() {
        let dataspace = DataSpaceId::new(42);
        assert_eq!(dataspace_label(dataspace), "42");
    }
    #[test]
    fn select_targets_dedups_and_caps_with_seed() {
        let targets = vec![
            (*ALICE_KEYPAIR).public_key().clone().into(),
            (*BOB_KEYPAIR).public_key().clone().into(),
            (*ALICE_KEYPAIR).public_key().clone().into(),
            (*PEER_KEYPAIR).public_key().clone().into(),
        ];
        let cap = NonZeroUsize::new(2).expect("non-zero cap");
        let seed = 0xA5A5_1234;
        let (selected, total) =
            TransactionGossiper::select_targets_with_seed(targets.clone(), Some(cap), seed);
        let unique: BTreeSet<_> = targets.into_iter().collect();
        assert_eq!(total, unique.len(), "total should count unique targets");
        assert_eq!(selected.len(), cap.get(), "selection should respect cap");
        assert!(
            selected.iter().all(|peer| unique.contains(peer)),
            "selection must be a subset of inputs"
        );
    }
    #[test]
    fn select_targets_is_deterministic_for_seed() {
        let targets = vec![
            (*ALICE_KEYPAIR).public_key().clone().into(),
            (*BOB_KEYPAIR).public_key().clone().into(),
            (*PEER_KEYPAIR).public_key().clone().into(),
            (*CARPENTER_KEYPAIR).public_key().clone().into(),
        ];
        let cap = NonZeroUsize::new(3).expect("non-zero cap");
        let seed = 0xDEAD_BEEF;
        let (first, _) =
            TransactionGossiper::select_targets_with_seed(targets.clone(), Some(cap), seed);
        let (second, _) = TransactionGossiper::select_targets_with_seed(targets, Some(cap), seed);
        assert_eq!(
            first, second,
            "selection should be stable for the same seed"
        );
    }
    #[test]
    fn public_gossip_fanout_keeps_cap_without_backlog() {
        let cap = NonZeroUsize::new(4).expect("non-zero cap");
        let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");
        let effective =
            TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 7, false);
        assert_eq!(effective, Some(cap));
    }
    #[test]
    fn public_gossip_fanout_widens_under_targeted_backlog() {
        let cap = NonZeroUsize::new(4).expect("non-zero cap");
        let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");
        let effective =
            TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 16, false);
        assert_eq!(
            effective, None,
            "backlogged public ingress should feed the whole online validator set"
        );
    }
    #[test]
    fn public_gossip_fanout_widens_when_queue_is_saturated() {
        let cap = NonZeroUsize::new(4).expect("non-zero cap");
        let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");
        let effective =
            TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 1, true);
        assert_eq!(effective, None);
    }
    #[test]
    fn seed_for_plane_changes_with_dataspace() {
        let base = 0xCAFE_BABE;
        let first = TransactionGossiper::seed_for_plane(
            base,
            DataSpaceId::new(1),
            GOSSIP_SEED_PUBLIC_DOMAIN,
        );
        let second = TransactionGossiper::seed_for_plane(
            base,
            DataSpaceId::new(2),
            GOSSIP_SEED_PUBLIC_DOMAIN,
        );
        assert_ne!(first, second, "dataspace should perturb the gossip seed");
    }
    #[test]
    fn gossip_target_seed_holds_until_reshuffle_period() {
        let now = Instant::now();
        let mut seed = GossipTargetSeed::new(0xA5A5_1234, Duration::from_secs(5), now);
        let first = seed.current(now);
        let still = seed.current(now + Duration::from_secs(4));
        assert_eq!(first, still, "seed should remain stable before reshuffle");
    }
    #[test]
    fn gossip_target_seed_advances_after_reshuffle_period() {
        let now = Instant::now();
        let mut seed = GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(5), now);
        let first = seed.current(now);
        let updated = seed.current(now + Duration::from_secs(5));
        assert_eq!(
            updated,
            splitmix64(first),
            "seed should advance on reshuffle"
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn gossip_accepts_valid_entries_with_invalid_routes_present() {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(world_with_alice(), kura, live_query));
        install_active_single_lane_nexus(state.as_ref());
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let now = Instant::now();
        let gossiper = TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: NonZeroU32::new(2).expect("nonzero size"),
            gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
            gossip_tick: 0,
            gossip_deferred: vec![
                Vec::new();
                defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS.get() as usize
            ],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network: IrohaNetwork::closed_for_tests(),
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue: Arc::clone(&queue),
            state: Arc::clone(&state),
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        };
        let (invalid_signed, _) = build_transaction("invalid");
        let (valid_signed, _) = build_transaction("valid");
        let invalid_route = GossipRoute {
            lane_id: LaneId::new(9),
            dataspace_id: DataSpaceId::new(9),
        };
        let valid_route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![invalid_signed.into(), valid_signed.into()],
            routes: vec![invalid_route, valid_route],
            plans: vec![plan_for_route(invalid_route), plan_for_route(valid_route)],
            plane: GossipPlane::Public,
        }));
        assert_eq!(queue.queued_len(), 1);
    }
    #[test]
    fn gossip_accepts_valid_prefix_when_route_metadata_is_short() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("valid-before-missing-route");
        let (missing_route, _) = build_transaction("missing-route");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![valid.into(), missing_route.into()],
            routes: vec![route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            gossiper.queue.queued_len(),
            1,
            "missing suffix route metadata must not suppress aligned valid entries"
        );
    }
    #[test]
    fn gossip_admission_chunks_keep_every_input_outcome() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let foreign = GossipRoute {
            lane_id: LaneId::new(9),
            dataspace_id: DataSpaceId::new(9),
        };
        let count = GOSSIP_ADMISSION_CHUNK * 2 + 3;
        let (mut txs, mut routes, mut plans) = (Vec::new(), Vec::new(), Vec::new());
        let (mut admitted, mut refused) = (Vec::new(), Vec::new());
        for index in 0..count {
            let (mut signed, _) = build_transaction(&format!("chunked gossip {index}"));
            let entry_route = match index % 7 {
                // A completed signature rejection splits the accepted inputs around it.
                3 => {
                    corrupt_signature(&mut signed);
                    route
                }
                // A route that the local plan does not select is not admitted.
                5 => foreign,
                _ => route,
            };
            let hash = TransactionEntrypoint::External(signed.clone()).hash();
            if matches!(index % 7, 3 | 5) {
                refused.push(hash);
            } else {
                admitted.push(hash);
            }
            routes.push(entry_route);
            plans.push(plan_for_route(entry_route));
            txs.push(signed.into());
        }
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs,
            routes,
            plans,
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), admitted.len());
        assert!(
            admitted
                .iter()
                .all(|hash| gossiper.queue.contains_entrypoint_hash(*hash))
        );
        assert!(
            refused
                .iter()
                .all(|hash| !gossiper.queue.contains_entrypoint_hash(*hash))
        );
    }
    #[test]
    fn gossip_accepts_valid_prefix_when_plan_metadata_is_short() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("valid-before-missing-plan");
        let (missing_plan, _) = build_transaction("missing-plan");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![valid.into(), missing_plan.into()],
            routes: vec![route, route],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            gossiper.queue.queued_len(),
            1,
            "missing suffix plan metadata must not suppress aligned valid entries"
        );
    }
    #[test]
    fn gossip_drops_batch_with_extra_routing_metadata() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (extra_route_tx, _) = build_transaction("extra-route-metadata");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![extra_route_tx.into()],
            routes: vec![route, route],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            gossiper.queue.queued_len(),
            0,
            "unpaired extra route metadata must reject the whole gossip frame"
        );
        let (extra_plan_tx, _) = build_transaction("extra-plan-metadata");
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![extra_plan_tx.into()],
            routes: vec![route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            gossiper.queue.queued_len(),
            0,
            "unpaired extra plan metadata must reject the whole gossip frame"
        );
    }
    #[test]
    fn gossip_drops_owned_batch_above_transaction_count_limit() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        gossiper.gossip_size = NonZeroU32::new(1).expect("nonzero batch limit");
        let (first, _) = build_transaction("owned-count-limit-first");
        let (second, _) = build_transaction("owned-count-limit-second");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![first.into(), second.into()],
            routes: vec![route, route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 0);
    }
    #[test]
    fn gossip_drops_shared_batch_above_transaction_count_limit_before_materialization() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        gossiper.gossip_size = NonZeroU32::new(1).expect("nonzero batch limit");
        let (first, _) = build_transaction("shared-count-limit-first");
        let (second, _) = build_transaction("shared-count-limit-second");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![first.into(), second.into()],
            routes: vec![route, route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(
            decoded
                .txs
                .iter()
                .all(|transaction| !transaction.is_entrypoint_materialized())
        );
        let message = Arc::new(decoded);
        let retained = Arc::clone(&message);
        gossiper.handle_transaction_gossip(message);
        assert_eq!(gossiper.queue.queued_len(), 0);
        assert!(
            retained
                .txs
                .iter()
                .all(|transaction| !transaction.is_entrypoint_materialized()),
            "count rejection must happen before entrypoint decoding"
        );
    }
    #[test]
    fn shared_gossip_accepts_valid_prefix_when_route_metadata_is_short() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("shared-valid-before-missing-route");
        let (missing_route, _) = build_transaction("shared-missing-route");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![
                GossipTransaction::with_encoded(valid.clone(), payload_for(&valid)),
                GossipTransaction::with_encoded(missing_route.clone(), payload_for(&missing_route)),
            ],
            routes: vec![route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(!decoded.txs[1].is_entrypoint_materialized());
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert_eq!(
            gossiper.queue.queued_len(),
            1,
            "shared route-short gossip must keep aligned valid entries"
        );
        assert!(
            !retained.txs[1].is_entrypoint_materialized(),
            "missing route metadata must drop before entrypoint materialization"
        );
    }
    #[test]
    fn shared_gossip_accepts_valid_prefix_when_plan_metadata_is_short() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("shared-valid-before-missing-plan");
        let (missing_plan, _) = build_transaction("shared-missing-plan");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![
                GossipTransaction::with_encoded(valid.clone(), payload_for(&valid)),
                GossipTransaction::with_encoded(missing_plan.clone(), payload_for(&missing_plan)),
            ],
            routes: vec![route, route],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(!decoded.txs[1].is_entrypoint_materialized());
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert_eq!(
            gossiper.queue.queued_len(),
            1,
            "shared plan-short gossip must keep aligned valid entries"
        );
        assert!(
            !retained.txs[1].is_entrypoint_materialized(),
            "missing plan metadata must drop before entrypoint materialization"
        );
    }
    #[test]
    fn shared_gossip_drops_batch_with_extra_routing_metadata_without_materialization() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("shared-extra-routing-metadata");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                valid.clone(),
                payload_for(&valid),
            )],
            routes: vec![route],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(!decoded.txs[0].is_entrypoint_materialized());
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert_eq!(
            gossiper.queue.queued_len(),
            0,
            "shared gossip with unpaired extra metadata must reject the whole frame"
        );
        assert!(
            !retained.txs[0].is_entrypoint_materialized(),
            "extra routing metadata must drop before entrypoint materialization"
        );
    }
    #[test]
    fn shared_gossip_drops_noncanonical_single_plan_without_materialization() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (invalid, _) = build_transaction("shared-noncanonical-single-plan");
        let (valid, _) = build_transaction("shared-valid-after-noncanonical-single-plan");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let noncanonical_plan = RoutingPlan::Single(crate::queue::RouteLeg::new(
            RoutingDecision::default(),
            crate::queue::RouteLegRole::Participant,
        ));
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![
                GossipTransaction::with_encoded(invalid.clone(), payload_for(&invalid)),
                GossipTransaction::with_encoded(valid.clone(), payload_for(&valid)),
            ],
            routes: vec![route, route],
            plans: vec![noncanonical_plan, default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(!decoded.txs[0].is_entrypoint_materialized());
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert_eq!(
            gossiper.queue.queued_len(),
            1,
            "shared noncanonical routing plan must keep valid entries"
        );
        assert!(
            !retained.txs[0].is_entrypoint_materialized(),
            "noncanonical routing plan must drop before materialization"
        );
    }
    #[test]
    fn route_invalid_gossip_drop_does_not_materialize_entrypoint() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (signed, _) = build_transaction("lazy-invalid-route");
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                signed.clone(),
                payload_for(&signed),
            )],
            routes: vec![GossipRoute {
                lane_id: LaneId::new(9),
                dataspace_id: DataSpaceId::new(9),
            }],
            plans: vec![RoutingPlan::single(RoutingDecision::new(
                LaneId::new(9),
                DataSpaceId::new(9),
            ))],
            plane: GossipPlane::Public,
        });
        assert!(
            !decoded.txs[0].is_entrypoint_materialized(),
            "decoded gossip should start without semantic entrypoint materialization"
        );
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert!(
            !retained.txs[0].is_entrypoint_materialized(),
            "route rejection should not force entrypoint decode"
        );
        assert_eq!(gossiper.queue.queued_len(), 0);
    }
    #[test]
    fn inactive_autoscale_route_gossip_drop_does_not_materialize_entrypoint() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let inactive_lane = LaneId::new(1);
        let mut autoscale_lane = iroha_data_model::nexus::LaneConfig {
            id: inactive_lane,
            alias: "elastic-lane-1".to_string(),
            dataspace_id: DataSpaceId::UNIVERSAL,
            visibility: iroha_data_model::nexus::LaneVisibility::Public,
            ..iroha_data_model::nexus::LaneConfig::default()
        };
        autoscale_lane.metadata.insert(
            iroha_data_model::nexus::AUTOSCALE_META_MANAGED.to_string(),
            "true".to_string(),
        );
        autoscale_lane.metadata.insert(
            iroha_data_model::nexus::AUTOSCALE_META_CREATED_HEIGHT.to_string(),
            "7".to_string(),
        );
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut autoscale_lane);
        let lane_catalog = LaneCatalog::new(
            core::num::NonZeroU32::new(2).expect("nonzero lanes"),
            vec![
                iroha_data_model::nexus::LaneConfig::default(),
                autoscale_lane,
            ],
        )
        .expect("future-created autoscale lane catalog");
        let mut nexus = iroha_config::parameters::actual::Nexus {
            lane_config: LaneGeometry::from_catalog(&lane_catalog),
            lane_catalog,
            ..iroha_config::parameters::actual::Nexus::default()
        };
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lane_id = NonZeroU32::new(1).expect("nonzero min lanes");
        nexus.autoscale.max_lane_id_exclusive = NonZeroU32::new(2).expect("nonzero max lanes");
        gossiper
            .state
            .install_synthetic_routing_snapshot_for_testing(nexus);
        assert_eq!(
            crate::state::nexus_active_lane_dataspace_at_height(
                inactive_lane,
                &gossiper.state.nexus_snapshot(),
                7,
            ),
            Some(DataSpaceId::UNIVERSAL),
            "future-created autoscale gossip fixture must be a valid elastic lane at its creation height"
        );
        assert!(
            !gossiper.state.is_lane_active_for_authority(inactive_lane),
            "future-created autoscale gossip fixture must be inactive at the committed lane-authority height"
        );
        let route = GossipRoute {
            lane_id: inactive_lane,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let (signed, _) = build_transaction("lazy-inactive-autoscale-route");
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                signed.clone(),
                payload_for(&signed),
            )],
            routes: vec![route],
            plans: vec![plan_for_route(route)],
            plane: GossipPlane::Public,
        });
        assert!(
            !decoded.txs[0].is_entrypoint_materialized(),
            "decoded gossip should start without semantic entrypoint materialization"
        );
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert!(
            !retained.txs[0].is_entrypoint_materialized(),
            "inactive route rejection should not force entrypoint decode"
        );
        assert_eq!(gossiper.queue.queued_len(), 0);
    }
    #[test]
    fn inbound_batches_between_publications_share_one_nexus_view() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        assert!(cached_inbound_view(&gossiper).is_none());
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        let admit = |message: &str| {
            let (signed, _) = build_transaction(message);
            gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
                txs: vec![signed.into()],
                routes: vec![route],
                plans: vec![default_plan()],
                plane: GossipPlane::Public,
            }));
        };
        admit("one view a");
        let first = cached_inbound_view(&gossiper).expect("an admission keeps the view it read");
        assert_eq!(first.generation, gossiper.state.state_view_generation());
        assert!(first.active_lane_ids.contains(&LaneId::SINGLE));
        admit("one view b");
        admit("one view c");
        assert_eq!(gossiper.queue.queued_len(), 3);
        let third = cached_inbound_view(&gossiper).expect("the view is kept");
        assert!(
            Arc::ptr_eq(&first, &third),
            "batches admitted at one State publication read one projection"
        );

        // Any State publication ends the view's use, here one that changes nothing.
        publish_state_fixture(&gossiper.state, || {});
        assert_ne!(first.generation, gossiper.state.state_view_generation());
        // The next batch reads the projection again; its unknown route stops it there.
        let unknown = GossipRoute {
            lane_id: LaneId::new(9),
            dataspace_id: DataSpaceId::new(9),
        };
        let (signed, _) = build_transaction("unknown route after a publication");
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![unknown],
            plans: vec![plan_for_route(unknown)],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 3);
        let after = cached_inbound_view(&gossiper).expect("the new view is kept");
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(after.generation, gossiper.state.state_view_generation());
        assert!(Arc::ptr_eq(&after, &gossiper.inbound_nexus_view()));
    }
    #[test]
    fn committed_blocks_refresh_inbound_lane_activity() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        // An autoscale lane created at height 7: inactive until the committed
        // lane-authority height reaches 7.
        let lane = LaneId::new(1);
        let mut autoscale_lane = iroha_data_model::nexus::LaneConfig {
            id: lane,
            alias: "elastic-lane-1".to_string(),
            dataspace_id: DataSpaceId::UNIVERSAL,
            visibility: iroha_data_model::nexus::LaneVisibility::Public,
            ..iroha_data_model::nexus::LaneConfig::default()
        };
        autoscale_lane.metadata.insert(
            iroha_data_model::nexus::AUTOSCALE_META_MANAGED.to_string(),
            "true".to_string(),
        );
        autoscale_lane.metadata.insert(
            iroha_data_model::nexus::AUTOSCALE_META_CREATED_HEIGHT.to_string(),
            "7".to_string(),
        );
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut autoscale_lane);
        let lane_catalog = LaneCatalog::new(
            core::num::NonZeroU32::new(2).expect("nonzero lanes"),
            vec![
                iroha_data_model::nexus::LaneConfig::default(),
                autoscale_lane,
            ],
        )
        .expect("future-created autoscale lane catalog");
        let mut nexus = iroha_config::parameters::actual::Nexus {
            lane_config: LaneGeometry::from_catalog(&lane_catalog),
            lane_catalog,
            ..iroha_config::parameters::actual::Nexus::default()
        };
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lane_id = NonZeroU32::new(1).expect("nonzero min lanes");
        nexus.autoscale.max_lane_id_exclusive = NonZeroU32::new(2).expect("nonzero max lanes");
        gossiper
            .state
            .install_synthetic_routing_snapshot_for_testing(nexus);
        let route = GossipRoute {
            lane_id: lane,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        for message in [
            "before the creation height a",
            "before the creation height b",
        ] {
            let (signed, _) = build_transaction(message);
            gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
                txs: vec![signed.into()],
                routes: vec![route],
                plans: vec![plan_for_route(route)],
                plane: GossipPlane::Public,
            }));
        }
        assert_eq!(gossiper.queue.queued_len(), 0);
        let before = cached_inbound_view(&gossiper).expect("an admission keeps the view it read");
        assert!(!before.active_lane_ids.contains(&lane));
        assert!(
            Arc::ptr_eq(&before, &gossiper.inbound_nexus_view()),
            "both batches read one projection"
        );

        // Every appended header is one State publication.
        for height in 1..=7 {
            gossiper.state.append_committed_block_header_for_tests(
                iroha_data_model::block::BlockHeader::new(
                    std::num::NonZeroU64::new(height).expect("fixture height"),
                    None,
                    None,
                    0,
                    0,
                ),
            );
        }
        let view = gossiper.inbound_nexus_view();
        assert!(!Arc::ptr_eq(&before, &view));
        assert!(
            view.active_lane_ids.contains(&lane),
            "the view read after the committed blocks holds the lane active at height 7"
        );
        assert_eq!(view.generation, gossiper.state.state_view_generation());
    }
    #[test]
    fn known_duplicate_gossip_drop_does_not_materialize_entrypoint() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (signed, accepted) = build_transaction("lazy-known-duplicate");
        gossiper
            .queue
            .push(accepted, gossiper.state.view())
            .expect("seed queue with known transaction");
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                signed.clone(),
                payload_for(&signed),
            )],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        });
        assert!(!decoded.txs[0].is_entrypoint_materialized());
        let shared = Arc::new(decoded);
        let retained = Arc::clone(&shared);
        gossiper.handle_transaction_gossip(shared);
        assert!(
            !retained.txs[0].is_entrypoint_materialized(),
            "known duplicate rejection should not force entrypoint decode"
        );
        assert_eq!(gossiper.queue.queued_len(), 1);
    }
    #[test]
    fn gossip_before_initial_policy_retains_original_source_then_retries_without_rejection() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
        // Explicit pre-initialization component fixture, not a permitted production removal.
        let budget = gossiper
            .state
            .world
            .sccp_committee_generations
            .allocation_budget();
        let mut parameters = crate::state::parameter_cell_block_for_testing(&gossiper.state.world)
            .expect("admitted parameter-only fixture block");
        let original_parameters = parameters.get().clone();
        assert!(original_parameters.root_fees().is_some());
        let uninitialized =
            crate::pipeline_gas_policy::RetainedStateParameters::try_copy_for_testing(
                &crate::state::StateParameters::default(),
                budget,
            )
            .expect("fund the explicit uninitialized fixture graph");
        *parameters.get_mut() = uninitialized;
        parameters.commit();
        let (signed, _) = build_transaction("policy readiness original source");
        let hash = signed.hash_as_entrypoint();
        let message = RetainedGossip::synthetic_for_test(Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        let payload = message.payload().txs[0].payload();
        let original = gossiper.handle_retained_gossip(&message).unwrap_err();
        assert_eq!(
            original.reason(),
            ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable
        );
        assert!(original.allocation_refusal().is_none());
        assert!(original.decode_refusal().is_none());
        assert!(original.verification_refusal().is_none());
        assert!(original.phase().is_none());
        assert_eq!(gossiper.queue.queued_len(), 0);
        assert_eq!(message.payload().txs[0].hash(), Some(hash));
        assert!(Arc::ptr_eq(&payload, &message.payload().txs[0].payload()));
        // The policy arrives between two admissions, published as a block commit publishes it.
        publish_state_fixture(&gossiper.state, || {
            let mut parameters =
                crate::state::parameter_cell_block_for_testing(&gossiper.state.world)
                    .expect("admitted parameter-only fixture block");
            // Restore the same complete owner, including its committed fee policy.
            // Restoring only crypto/metadata would leave ordinary admission uninitialized.
            *parameters.get_mut() = original_parameters.clone();
            parameters.commit();
        });
        assert_eq!(
            gossiper.state.world.parameters.view().get(),
            &original_parameters
        );
        gossiper.handle_retained_gossip(&message).unwrap();
        assert_eq!(gossiper.queue.queued_len(), 1);
        assert!(gossiper.queue.contains_entrypoint_hash(hash));
        assert!(Arc::ptr_eq(&payload, &message.payload().txs[0].payload()));
        let batch = gossiper.queue.gossip_batch_with_state(1, &gossiper.state);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].hash, hash);
        assert!(Arc::ptr_eq(&batch[0].payload, &payload));
    }

    #[test]
    fn large_gossip_echo_suppression_requires_the_actual_sender_and_resident_frame() {
        use iroha_model_base::peer::Peer;
        use iroha_p2p::peer::message::PeerMessage;

        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).unwrap());
        let via = Peer::new(
            "127.0.0.1:9911".parse().unwrap(),
            BOB_KEYPAIR.public_key().clone(),
        );
        let origin = Peer::new(
            "127.0.0.1:9912".parse().unwrap(),
            ALICE_KEYPAIR.public_key().clone(),
        );
        let retained = |txs: Vec<GossipTransaction>| {
            let route = GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            };
            let message = Arc::new(TransactionGossip {
                routes: vec![route; txs.len()],
                plans: vec![default_plan(); txs.len()],
                txs,
                plane: GossipPlane::Public,
            });
            let mut envelope = PeerMessage::new(via.clone(), NetworkMessage::Health, 1);
            // Model a relay that preserved the payload's semantic origin.
            envelope.peer = origin.clone();
            let (_, _, _, _, guard) = envelope.into_parts();
            RetainedGossip::new(message, guard).produced_by(origin.id().clone())
        };

        let (large, _) = build_transaction(&"l".repeat(300 * 1024));
        let large_hash = large.hash_as_entrypoint();
        let large_key = ordinary_send_key(large_hash);
        let (small, _) = build_transaction("small gossip keeps its normal relay policy");
        let small_key = ordinary_send_key(small.hash_as_entrypoint());
        let message = retained(vec![large.into(), small.into()]);
        let frame_len = message.payload().txs[0].encoded.len();
        assert!(frame_len > GOSSIP_RESEND_PACING_QUANTUM_BYTES);
        assert_eq!(message.authenticated_via(), via.id());
        assert_eq!(message.origin(), origin.id());

        gossiper.handle_retained_gossip(&message).unwrap();
        assert_eq!(gossiper.queue.queued_len(), 2);
        assert!(gossiper.peer_recently_seen_all_keys(via.id(), &[large_key]));
        assert!(!gossiper.peer_recently_seen_all_keys(via.id(), &[small_key]));
        assert!(!gossiper.peer_recently_seen_all_keys(origin.id(), &[large_key]));
        gossiper.handle_retained_gossip(&message).unwrap();
        assert_eq!(
            gossiper
                .peer_recent_ring
                .iter()
                .map(Vec::len)
                .sum::<usize>(),
            1
        );

        gossiper.gossip_tick = gossiper.peer_recent_ttl_ticks(frame_len);
        gossiper.expire_peer_recent_suppression();
        assert!(!gossiper.peer_recently_seen_all_keys(via.id(), &[large_key]));
        // Even a locally cached identity cannot establish possession of different bytes.
        let other_frame =
            GossipTransaction::lazy_from_encoded(Arc::new(vec![0; frame_len]), large_hash);
        gossiper
            .handle_retained_gossip(&retained(vec![other_frame]))
            .unwrap();
        assert!(!gossiper.peer_recently_seen_all_keys(via.id(), &[large_key]));
        // Backpressure can pause expiry ticks while authenticated ingress keeps arriving.
        // Stale markers occupying the ring must still count against its receive budget.
        PeerRecentSuppressionEntry::append_group(
            &mut gossiper.peer_recent_ring[0],
            origin.id(),
            gossiper.gossip_tick,
            std::iter::repeat_n(small_key, GOSSIP_KNOWN_ENTRYPOINT_HASH_CACHE_LIMIT),
        );
        gossiper.handle_retained_gossip(&message).unwrap();
        assert!(!gossiper.peer_recently_seen_all_keys(via.id(), &[large_key]));
        gossiper.peer_recent_ring[0].clear();
        // A lazy, byte-identical repeat proves possession again without a second admission.
        let lazy = decode_gossip_message(message.payload());
        assert!(lazy.txs[0].hash().is_none());
        gossiper
            .handle_retained_gossip(&retained(lazy.txs))
            .unwrap();
        assert!(gossiper.peer_recently_seen_all_keys(via.id(), &[large_key]));
        assert_eq!(gossiper.queue.queued_len(), 2);
    }

    #[test]
    fn admitted_peer_gossip_reuses_original_frame_for_regossip() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (signed, _) = build_transaction("original peer frame through queue");
        let hash = signed.hash_as_entrypoint();
        let decoded = decode_gossip_message(&TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        });
        assert_eq!(decoded.txs[0].hash(), None);
        assert!(!decoded.txs[0].is_entrypoint_materialized());
        let payload = decoded.txs[0].payload();
        let message = RetainedGossip::synthetic_for_test(Arc::new(decoded));
        gossiper.handle_retained_gossip(&message).unwrap();
        assert_eq!(gossiper.queue.queued_len(), 1);
        assert!(gossiper.queue.contains_entrypoint_hash(hash));
        assert!(!message.payload().txs[0].is_entrypoint_materialized());
        assert!(Arc::ptr_eq(&payload, &message.payload().txs[0].payload()));
        let batch = gossiper.queue.gossip_batch_with_state(1, &gossiper.state);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].hash, hash);
        assert_eq!(batch[0].routing_plan, default_plan());
        assert!(
            Arc::ptr_eq(&batch[0].payload, &payload),
            "admission and regossip must share the exact original peer frame"
        );
    }

    #[test]
    fn gossip_ed25519_batch_precheck_accepts_all_valid_single_key_transactions() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (first, _) = build_transaction("batch-valid-a");
        let (second, _) = build_transaction("batch-valid-b");
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![first.into(), second.into()],
            routes: vec![
                GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                },
                GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                },
            ],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 2);
    }
    #[test]
    fn gossip_ed25519_batch_precheck_drops_invalid_single_key_signature() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("batch-valid-before-invalid");
        let (mut invalid, _) = build_transaction("batch-invalid-signature");
        corrupt_signature(&mut invalid);
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![valid.into(), invalid.into()],
            routes: vec![
                GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                },
                GossipRoute {
                    lane_id: LaneId::SINGLE,
                    dataspace_id: DataSpaceId::UNIVERSAL,
                },
            ],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 1);
    }
    fn single_lane_gossip(txs: &[&SignedTransaction]) -> Arc<TransactionGossip> {
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        Arc::new(TransactionGossip {
            txs: txs.iter().map(|tx| (*tx).clone().into()).collect(),
            routes: vec![route; txs.len()],
            plans: vec![default_plan(); txs.len()],
            plane: GossipPlane::Public,
        })
    }
    /// Node-local evidence `ctx` holds for `tx`, required to equal its cold preparation and
    /// an independently established strict equation.
    fn assert_gossip_evidence(ctx: &crate::tx::Ed25519EvidenceContext<'_>, tx: &SignedTransaction) {
        let (metadata, equation) = ctx
            .lookup_for_test(tx)
            .expect("gossip ingress recorded evidence");
        let cold = AcceptedTransaction::prepare_signed_metadata(tx).with_decoded_key_for_test(tx);
        metadata.assert_same_derivation(&cold, tx);
        assert!(metadata.signed_bytes.is_none() && metadata.entrypoint_bytes.is_none());
        let strict = cold
            .decoded_key_for_test()
            .expect("single Ed25519 signatory")
            .verify_equation_for_evidence(
                cold.identities_for_test(tx).payload_hash.as_ref(),
                tx.signature().payload().payload(),
            );
        assert_eq!(Some(equation), strict);
    }
    #[test]
    fn gossip_ed25519_precheck_records_evidence_equal_to_cold_preparation() {
        let _cache = crate::tx::isolate_ed25519_evidence();
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (first, _) = build_transaction("gossip-evidence-a");
        let (second, _) = build_transaction("gossip-evidence-b");
        let (beside, _) = build_transaction("gossip-evidence-valid-beside-invalid");
        let (mut invalid, _) = build_transaction("gossip-evidence-invalid-beside-valid");
        corrupt_signature(&mut invalid);
        let parameters = gossiper.state.transaction_admission_parameters();
        let policy = parameters.require_crypto_policy().expect("fixture policy");
        let ctx = crate::tx::Ed25519EvidenceContext::new(&gossiper.state, policy);
        for tx in [&first, &second, &beside] {
            assert!(ctx.lookup_for_test(tx).is_none());
        }
        gossiper.handle_transaction_gossip(single_lane_gossip(&[&first, &second]));
        assert_eq!(gossiper.queue.queued_len(), 2);
        assert_gossip_evidence(&ctx, &first);
        assert_gossip_evidence(&ctx, &second);
        // A valid input whose chunk also holds an invalid one: its own strict equation holds,
        // so it is recorded, exactly as Torii records such an input.
        gossiper.handle_transaction_gossip(single_lane_gossip(&[&beside, &invalid]));
        assert_eq!(gossiper.queue.queued_len(), 3);
        assert_gossip_evidence(&ctx, &beside);
    }
    #[test]
    fn gossip_ed25519_precheck_records_nothing_for_an_invalid_signature() {
        let _cache = crate::tx::isolate_ed25519_evidence();
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let (valid, _) = build_transaction("gossip-evidence-valid-before-invalid");
        let (mut invalid, _) = build_transaction("gossip-evidence-invalid-signature");
        corrupt_signature(&mut invalid);
        let parameters = gossiper.state.transaction_admission_parameters();
        let policy = parameters.require_crypto_policy().expect("fixture policy");

        // The refusal is the chunk verifier's: with the gossip issuer offered for each input,
        // the chunk reports the same first bad index and detail as without it, and the issuer
        // records only the input whose own equation holds.
        let cap = NonZeroUsize::new(
            gossiper
                .state
                .installed_pipeline()
                .signature_batch_max_ed25519,
        )
        .expect("fixture batches Ed25519 checks");
        let txs = [&valid, &invalid];
        // Each input exactly as gossip ingress owns it, gated as ingress gates it.
        let inputs = txs.map(|tx| {
            crate::tx::PreparedGossipEntrypoint::decode(GossipTransaction::undecoded_frame(
                payload_for(tx),
            ))
            .expect("the original gossip frame decodes")
        });
        let gate = crate::tx::BatchGate {
            expected_network_id: gossiper.state.network_id_ref(),
            max_clock_drift: parameters.sumeragi().max_clock_drift(),
            limits: parameters.transaction(),
            admission_policy: Some(policy),
            now: invalid.creation_time().max(valid.creation_time()),
        };
        let checked: Vec<_> = inputs
            .iter()
            .map(|input| {
                input
                    .gate(&gate)
                    .and_then(|passed| passed.signed)
                    .expect("checks before the signature pass")
            })
            .collect();
        let messages: Vec<&[u8]> = checked
            .iter()
            .map(|checked| {
                checked
                    .identities()
                    .expect("an owned candidate")
                    .payload_hash
                    .as_ref()
                    .as_slice()
            })
            .collect();
        let signatures: Vec<&[u8]> = txs
            .iter()
            .map(|tx| tx.signature().payload().payload())
            .collect();
        let keys: Vec<_> = checked
            .iter()
            .map(|checked| {
                checked
                    .single_ed25519_key()
                    .expect("single Ed25519 signatory")
            })
            .collect();
        let plain = verify_ingress_ed25519_batches(None, &messages, &signatures, &keys, cap, None);
        assert!(
            matches!(plain.as_slice(), [ChunkVerdict::Failed(1, _)]),
            "{plain:?}"
        );
        // A detached State keeps this comparison's records away from the gossiper's.
        let detached = Arc::new(State::new_for_testing(
            world_with_alice(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        // Each proof records only its own envelope, and the invalid input's own equation fails.
        assert!(
            checked[1]
                .record_verified_gossip_ed25519(&detached, policy)
                .is_none()
        );
        let issue =
            |position: usize| checked[position].record_verified_gossip_ed25519(&detached, policy);
        let issued = verify_ingress_ed25519_batches(
            Some(&detached),
            &messages,
            &signatures,
            &keys,
            cap,
            Some(&issue),
        );
        assert_eq!(issued, plain);
        let detached_ctx = crate::tx::Ed25519EvidenceContext::new(&detached, policy);
        assert!(detached_ctx.lookup_for_test(&invalid).is_none());
        assert_gossip_evidence(&detached_ctx, &valid);

        // Gossip admission refuses as without evidence: the invalid input is dropped, the
        // valid one admitted, and no record names the invalid input.
        gossiper.handle_transaction_gossip(single_lane_gossip(&[&valid, &invalid]));
        assert_eq!(gossiper.queue.queued_len(), 1);
        let ctx = crate::tx::Ed25519EvidenceContext::new(&gossiper.state, policy);
        assert!(ctx.lookup_for_test(&invalid).is_none());
    }
    #[test]
    fn gossip_admission_derives_each_view_route_once() {
        struct ViewCountingRouter {
            view_calls: Arc<std::sync::atomic::AtomicUsize>,
        }
        impl LaneRouter for ViewCountingRouter {
            fn try_route(
                &self,
                _tx: &dyn crate::queue::TransactionRoutingView,
            ) -> Result<RoutingDecision, crate::queue::RoutingResolveError> {
                Ok(RoutingDecision::default())
            }
            fn try_route_without_state(
                &self,
                _tx: &dyn crate::queue::TransactionRoutingView,
            ) -> Result<Option<RoutingDecision>, crate::queue::RoutingResolveError> {
                Ok(None)
            }
            fn try_route_with_view(
                &self,
                tx: &dyn crate::queue::TransactionRoutingView,
                _state_view: &crate::state::StateView<'_>,
            ) -> Result<RoutingDecision, crate::queue::RoutingResolveError> {
                self.view_calls
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.try_route(tx)
            }
        }
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let view_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let queue = Queue::test_with_router(
            QueueConfig::default(),
            &TimeSource::new_system(),
            Arc::new(ViewCountingRouter {
                view_calls: Arc::clone(&view_calls),
            }),
        );
        queue.install_test_router_metadata_for_nexus(&gossiper.state.nexus_snapshot());
        gossiper.queue = Arc::new(queue);
        let (first, _) = build_transaction("view-route-once-a");
        let (second, _) = build_transaction("view-route-once-b");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![first.into(), second.into()],
            routes: vec![route; 2],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 2);
        assert_eq!(
            view_calls.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "routing and admission of each input share one view-derived route"
        );
    }
    #[cfg(feature = "telemetry")]
    #[test]
    fn gossip_batch_republishes_teu_backlog_gauges_after_its_admissions() {
        let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
        Arc::get_mut(&mut gossiper.state)
            .expect("the fixture gossiper solely owns its State")
            .telemetry = crate::telemetry::StateTelemetry::new(Arc::clone(&metrics), true);
        let (first, _) = build_transaction("teu-batch-a");
        let (second, _) = build_transaction("teu-batch-b");
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![first.into(), second.into()],
            routes: vec![route; 2],
            plans: vec![default_plan(), default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 2);
        let committed = metrics
            .nexus_scheduler_lane_teu_status
            .read()
            .expect("lane TEU cache")
            .get(&LaneId::SINGLE.as_u32())
            .map(|status| status.committed)
            .expect("the batch republishes the lane gauge");
        assert!(committed > 0, "the gauge reflects the admitted pending TEU");
    }
    #[test]
    fn gossip_rejects_changed_signature_after_exact_valid_envelope_warms_cache() {
        let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
        assert!(gossiper.state.installed_pipeline().stateless_cache_cap > 0);
        let (valid, _) = build_transaction("signature-cache-identity");
        let parameters = gossiper.state.transaction_admission_parameters();
        let max_clock_drift = parameters.sumeragi().max_clock_drift();
        let limits = parameters.transaction();
        let (_clock, time_source) = TimeSource::new_mock(valid.creation_time());
        let accepted = AcceptedTransaction::accept_with_time_source(
            valid.clone(),
            gossiper.state.network_id_ref(),
            max_clock_drift,
            limits,
            parameters.require_crypto_policy().unwrap(),
            &time_source,
        )
        .expect("validate the complete original signed envelope");
        gossiper
            .state
            .warm_stateless_validation_cache_for_torii_prechecked_batch([&accepted]);
        let valid_key = crate::tx::StatelessValidationCacheKey::new(&valid);
        assert!(
            gossiper
                .state
                .stateless_validation_cache()
                .lock()
                .contains_key(&valid_key)
        );
        let mut invalid = valid.clone();
        corrupt_signature(&mut invalid);
        assert_eq!(
            valid.hash_as_entrypoint(),
            invalid.hash_as_entrypoint(),
            "the signature substitution preserves logical transaction identity"
        );
        assert_ne!(
            valid_key,
            crate::tx::StatelessValidationCacheKey::new(&invalid)
        );
        // A cached identity alone carries no verifier result.
        gossiper
            .state
            .stateless_validation_cache()
            .lock()
            .insert_ok(
                crate::tx::StatelessValidationCacheKey::new(&invalid),
                None,
                0,
            );
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![invalid.into()],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            gossiper.queue.queued_len(),
            0,
            "an invalid signature cannot reuse the valid envelope's precheck"
        );
        {
            let receipt = crate::block::valid::VerifiedSignature::verify_for_test(&valid);
            let mut cache = gossiper.state.stateless_validation_cache().lock();
            cache.insert_verified(receipt, None, 0);
            assert_eq!(
                cache.verified_signature(&valid_key, 1).unwrap().envelope(),
                valid_key
            );
        }
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![valid.into()],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(gossiper.queue.queued_len(), 1);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn gossip_skips_already_known_transaction_hashes() {
        let temp_dir = tempdir().expect("temp dir");
        let kura_cfg = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
            max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
            debug_output_new_blocks: false,
            fsync_mode: FsyncMode::Batched,
            fsync_interval: defaults::kura::FSYNC_INTERVAL,
        };
        let (kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&kura_cfg, &LaneGeometry::default())
                .expect("init kura");
        let live_query = LiveQueryStore::start_test();
        let state = Arc::new(State::new_for_testing(world_with_alice(), kura, live_query));
        install_active_single_lane_nexus(state.as_ref());
        let queue = Arc::new(Queue::test(
            QueueConfig::default(),
            &TimeSource::new_system(),
        ));
        let network = IrohaNetwork::closed_for_tests();
        let (known_signed, _) = build_transaction("known");
        queue
            .push(
                AcceptedTransaction::new_unchecked(Cow::Owned(known_signed.clone())),
                state.view(),
            )
            .expect("seed queue with known tx");
        assert_eq!(queue.queued_len(), 1, "queue should contain the seeded tx");
        let now = Instant::now();
        let gossiper = TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: NonZeroU32::new(1).expect("nonzero size"),
            gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
            gossip_tick: 0,
            gossip_deferred: vec![
                Vec::new();
                defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS.get() as usize
            ],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network,
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue: Arc::clone(&queue),
            state,
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![known_signed.into()],
            routes: vec![GossipRoute {
                lane_id: LaneId::SINGLE,
                dataspace_id: DataSpaceId::UNIVERSAL,
            }],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        }));
        assert_eq!(
            queue.queued_len(),
            1,
            "already-known gossip should be ignored without queue churn"
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn gossip_drops_route_mismatch() {
        struct FixedRouter {
            lane: LaneId,
            dataspace: DataSpaceId,
        }
        impl LaneRouter for FixedRouter {
            fn try_route(
                &self,
                _tx: &dyn crate::queue::TransactionRoutingView,
            ) -> Result<RoutingDecision, crate::queue::RoutingResolveError> {
                Ok(RoutingDecision::new(self.lane, self.dataspace))
            }
        }
        let mismatched_lane = LaneId::new(1);
        let mismatched_dataspace = DataSpaceId::new(7);
        let lane_catalog = LaneCatalog::new(
            NonZeroU32::new(2).expect("nonzero lanes"),
            vec![
                iroha_data_model::nexus::LaneConfig::default(),
                iroha_data_model::nexus::LaneConfig {
                    id: mismatched_lane,
                    dataspace_id: mismatched_dataspace,
                    alias: "mismatched".to_string(),
                    ..iroha_data_model::nexus::LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
        let dataspace_catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: mismatched_dataspace,
                alias: "mismatched".to_string(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog");
        let nexus = iroha_config::parameters::actual::Nexus {
            lane_catalog: lane_catalog.clone(),
            lane_config: LaneGeometry::from_catalog(&lane_catalog),
            dataspace_catalog: dataspace_catalog.clone(),
            ..Default::default()
        };
        let state = Arc::new(State::new_with_nexus_for_testing(
            world_with_alice(),
            nexus,
            LiveQueryStore::start_test(),
        ));
        let lane_catalog = Arc::new(lane_catalog);
        let dataspace_catalog = Arc::new(dataspace_catalog);
        let queue = Arc::new(Queue::from_config_with_router_limits_and_catalogs(
            QueueConfig::default(),
            tokio::sync::broadcast::Sender::new(1),
            Arc::new(FixedRouter {
                lane: mismatched_lane,
                dataspace: mismatched_dataspace,
            }),
            crate::queue::QueueLimits::default(),
            &lane_catalog,
            &dataspace_catalog,
            None,
        ));
        queue.install_test_router_metadata_for_nexus(&state.nexus_snapshot());
        let now = Instant::now();
        let gossiper = TransactionGossiper {
            gossip_period: Duration::from_millis(50),
            gossip_size: NonZeroU32::new(1).expect("nonzero size"),
            gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
            gossip_tick: 0,
            gossip_deferred: vec![
                Vec::new();
                defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS.get() as usize
            ],
            forwarded: Vec::new(),
            peer_recently_sent: BTreeMap::new(),
            peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
            last_drop_count: tx_gossip_relay_drop_count(),
            last_drop_at: None,
            network: IrohaNetwork::closed_for_tests(),
            self_peer_id: PeerId::new(PEER_KEYPAIR.public_key().clone()),
            queue: Arc::clone(&queue),
            state,
            tx_frame_cap: 1024,
            dataspace_cfg: DataspaceGossip::default(),
            public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
            restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
            inbound_nexus: InboundNexusCache::default(),
        };
        let (signed, accepted) = build_transaction("route-mismatch");
        // Establish successful admission and local routing before exercising
        // advertised-route drift; a missing fixture policy is not that rejection.
        let parameters = gossiper.state.transaction_admission_parameters();
        AcceptedTransaction::validate_with_now(
            &signed,
            gossiper.state.network_id_ref(),
            Duration::ZERO,
            parameters.transaction(),
            parameters
                .require_crypto_policy()
                .expect("explicit gossip fixture crypto policy"),
            signed.creation_time(),
        )
        .expect("the original envelope passes stateless admission");
        assert_eq!(
            gossiper
                .queue
                .route_plan_for_gossip_with_state(&accepted, gossiper.state.as_ref())
                .expect("the local fixture route is available")
                .coordinator_route(),
            RoutingDecision::new(mismatched_lane, mismatched_dataspace)
        );
        let route = GossipRoute {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
        };
        gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
            txs: vec![signed.into()],
            routes: vec![route],
            plans: vec![plan_for_route(route)],
            plane: GossipPlane::Public,
        }));
        assert_eq!(queue.queued_len(), 0);
    }
    include!("gossiper/certified_single_owner_tests.rs");
    include!("gossiper/fresh_forward_tests.rs");
    include!("gossiper_network_domain_tests.rs");
    include!("gossiper_restricted_route_tests.rs");
    #[test]
    fn lazy_gossip_materialization_retains_every_complete_original_carrier() {
        use iroha_data_model::transaction::signed::SealedTransactionReveal;
        let (signed, _) = build_transaction("complete-gossip-carrier");
        let inputs = [
            TransactionEntrypoint::External(signed.clone()),
            build_sealed_commitment_entrypoint(),
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                iroha_crypto::Hash::new(b"original-gossip-commitment"),
                signed,
                [0x91; 32],
            )),
        ];
        for input in inputs {
            let bytes = Arc::new(encode_transaction_entrypoint(&input));
            let (decoded, used) =
                <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&bytes)
                    .expect("decode the canonical complete carrier");
            assert_eq!(used, bytes.len());
            assert!(!decoded.is_entrypoint_materialized());
            assert_eq!(
                decoded.hash(),
                None,
                "identity follows the canonical decode"
            );
            let original_frame = decoded.payload();
            for _ in 0..2 {
                let (retained, frame) = decoded.clone().into_entrypoint_with_payload().unwrap();
                assert_eq!(retained, input);
                assert_eq!(retained.hash(), input.hash());
                assert_eq!(frame.as_slice(), bytes.as_slice());
                assert!(Arc::ptr_eq(&frame, &original_frame));
                assert!(
                    !decoded.is_entrypoint_materialized(),
                    "an owned decode never populates a cache shared with other holders"
                );
            }
        }
    }
    #[test]
    fn lazy_gossip_decode_error_preserves_unmaterialized_original_for_retry() {
        let (signed, _) = build_transaction("refused-gossip-carrier");
        let original = Arc::new(vec![0_u8; ncore::Header::SIZE]);
        let item = GossipTransaction::lazy_from_encoded(
            Arc::clone(&original),
            signed.hash_as_entrypoint(),
        );
        let identity = item.hash();
        for _ in 0..2 {
            assert!(item.clone().into_entrypoint_with_payload().is_err());
            assert!(!item.is_entrypoint_materialized());
            assert!(Arc::ptr_eq(&item.payload(), &original));
            assert_eq!(item.payload().as_slice(), original.as_slice());
            assert_eq!(item.hash(), identity);
        }
    }
    #[test]
    fn native_gossip_item_is_one_canonical_frame_and_rejects_retired_prefixes() {
        let (signed, _) = build_transaction("native-gossip-frame");
        let frame = payload_for(&signed);
        let item = GossipTransaction::with_encoded(signed.clone(), Arc::clone(&frame));
        let bytes = item.encode();
        assert_eq!(bytes.as_slice(), frame.as_slice());
        assert_eq!(item.encoded_len_exact(), Some(frame.len()));
        let (decoded, used) =
            <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&bytes)
                .expect("canonical item");
        assert_eq!(used, bytes.len());
        assert_eq!(
            decoded.clone().into_entrypoint_with_payload().unwrap().0,
            TransactionEntrypoint::External(signed.clone())
        );
        for retired_tag in [0, 1] {
            let mut retired = vec![retired_tag];
            retired.extend_from_slice(&bytes);
            assert!(
                <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&retired).is_err()
            );
        }
        let mut followed = bytes.clone();
        followed.extend_from_slice(&[0xA5, 0x5A]);
        let (_, boundary) =
            <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(&followed)
                .expect("bounded prefix");
        assert_eq!(boundary, bytes.len());
        assert_eq!(&followed[boundary..], &[0xA5, 0x5A]);
    }
}
