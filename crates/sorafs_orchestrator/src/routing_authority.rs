//! Certified routing authority: which providers may be offered for one content address.
//!
//! Only finalized ledger records grant a route: an approved, unexpired pin and a completed
//! placement of it. Provider adverts add connectivity later and cannot grant anything.
//!
//! Work happens in two steps, both against one immutable certified view:
//!
//! 1. Once per block, a scan without decoding builds a [`RoutingIndex`]. It names the live pins
//!    of each content address, their orders and the providers that completed one. Pending,
//!    retired and expired pins do not enter it, however long the ledger keeps their history.
//! 2. For each lookup, an exact join decodes and checks every order of the pins involved.
//!
//! A pin whose records are inconsistent grants nothing. Content of other pins is unaffected.
use iroha_data_model::sorafs::pin_registry::{
    ManifestDigest, ManifestRootCid, PinManifestRecord, PinStatus, ReplicationOrderId,
    ReplicationOrderRecord, ReplicationOrderStatus, derive_sorafs_auto_replication_order_id_v1,
};
use norito::core::DecodeLimits;
use sorafs_manifest::capacity::{MAX_CAPACITY_METADATA_VALUE_BYTES, ReplicationOrderV1};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering as AtomicOrdering},
    },
};
use thiserror::Error;
/// Rows of one index. A live pin with three completed copies uses five, of at most 72 bytes
/// each, so a full registry of one million such pins fits with room to spare.
const MAX_INDEX_ROWS: usize = 8 * 1024 * 1024;
/// Pins joined for one lookup, latest retention first. Every indexed pin has a completed
/// placement, so pinning popular content again can add routes and never displace all of them.
const MAX_JOINED_PINS: usize = 1_024;
const MAX_PIN_ORDERS: usize = 4_096;
const MAX_PIN_ORDER_BYTES: usize = 16 * 1024 * 1024;
const MAX_REPLICATION_ORDER_PAYLOAD_BYTES: usize = 1024 * 1024;
const REPLICATION_ORDER_DECODE_LIMITS: DecodeLimits = DecodeLimits::new(
    MAX_CAPACITY_METADATA_VALUE_BYTES,
    MAX_REPLICATION_ORDER_PAYLOAD_BYTES,
    65_536,
    MAX_REPLICATION_ORDER_PAYLOAD_BYTES * 4,
    32,
);
/// Exact identity of an immutable finalized ledger view.
///
/// The bootstrap identity is `(height = 0, block_hash = None)`. Every
/// committed height must carry the canonical 32-byte block hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FinalizedStateIdentityV1 {
    height: u64,
    block_hash: Option<[u8; 32]>,
}
impl FinalizedStateIdentityV1 {
    /// Construct and validate a finalized-state identity.
    ///
    /// # Errors
    ///
    /// Returns [`RoutingAuthorityError::InvalidFinalizedIdentity`] when a
    /// bootstrap view has a hash, a committed view has no hash, or a committed
    /// hash does not satisfy the canonical Iroha hash marker.
    pub fn new(height: u64, block_hash: Option<[u8; 32]>) -> Result<Self, RoutingAuthorityError> {
        let valid = match (height, block_hash) {
            (0, None) => true,
            (0, Some(_)) | (_, None) => false,
            (_, Some(hash)) => hash[31] & 1 == 1,
        };
        if !valid {
            return Err(RoutingAuthorityError::InvalidFinalizedIdentity);
        }
        Ok(Self { height, block_hash })
    }
    /// Finalized block height.
    #[must_use]
    pub const fn height(self) -> u64 {
        self.height
    }
    /// Finalized block hash, absent only before genesis is committed.
    #[must_use]
    pub const fn block_hash(self) -> Option<[u8; 32]> {
        self.block_hash
    }
}
/// Pin-registry records of one immutable certified view.
///
/// Every method must read the same view.
pub trait RoutingLedger {
    /// Authenticate the tip of this view and return its identity and its block time in Unix
    /// seconds.
    ///
    /// # Errors
    ///
    /// Returns a routing-authority error when the view has no certified tip.
    fn certified_cut(&self) -> Result<(FinalizedStateIdentityV1, u64), RoutingAuthorityError>;
    /// Every pin of the view, with its registry key.
    fn pins(&self) -> impl Iterator<Item = (&ManifestDigest, &PinManifestRecord)>;
    /// Every replication order of the view, with its registry key.
    fn orders(&self) -> impl Iterator<Item = (&ReplicationOrderId, &ReplicationOrderRecord)>;
    /// The pin stored under this digest.
    fn pin(&self, digest: &ManifestDigest) -> Option<&PinManifestRecord>;
    /// The replication order stored under this identifier.
    fn order(&self, id: &ReplicationOrderId) -> Option<&ReplicationOrderRecord>;
    /// Hash of the block at a one-based height of the same certified history. Each completion
    /// anchor must be a member of it, including those older than the tip.
    fn block_hash_at(&self, height: u64) -> Option<[u8; 32]>;
    /// Authenticate the completed copy that a supplemental order replaces, and that copy's
    /// failed repair ticket. An order's own metadata cannot identify a lost provider.
    ///
    /// # Errors
    ///
    /// Returns [`RoutingAuthorityError::Corrupt`] for an unproven loss.
    fn resolve_loss(
        &self,
        pin: &PinManifestRecord,
        order: &ReplicationOrderRecord,
    ) -> Result<[u8; 32], RoutingAuthorityError>;
}
/// Errors returned by the finalized routing-authority join and cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RoutingAuthorityError {
    /// Finalized state did not provide a structurally valid height/hash pair.
    #[error("routing authority source has an invalid finalized identity")]
    InvalidFinalizedIdentity,
    /// This process could not finish the certified read. It proves nothing about the records.
    #[error("routing authority source cannot be read at the moment")]
    Unavailable,
    /// A caller attempted to replace the cache with an older finalized view.
    #[error("routing authority source is older than the cached finalized identity")]
    StaleFinalizedIdentity,
    /// Distinct block hashes were observed for the same finalized height.
    #[error("routing authority source conflicts with the cached finalized block hash")]
    FinalizedFork,
    /// The live registry or the orders of one pin exceed what this process may hold.
    #[error("routing authority exceeds its resource limits")]
    CapacityExceeded,
    /// The ledger records of the requested content were inconsistent.
    #[error("routing authority records failed canonical validation")]
    Corrupt,
}
/// A key with the pins that may answer for it, latest retention first.
type PinRow<K> = (K, Reverse<u64>, ManifestDigest);
/// Live pins of one certified block. It grants nothing by itself: [`RoutingView`] joins the
/// named pins against the ledger before it answers.
#[derive(Debug, PartialEq, Eq)]
pub struct RoutingIndex {
    identity: FinalizedStateIdentityV1,
    certified_epoch: u64,
    /// Sorted live pins with a completed order, by content address.
    contents: Vec<PinRow<ManifestRootCid>>,
    /// Sorted live pins, by provider that completed one of their orders.
    holders: Vec<PinRow<[u8; 32]>>,
    /// Every order of a live pin, sorted.
    orders: Vec<(ManifestDigest, ReplicationOrderId)>,
}
impl RoutingIndex {
    fn build(
        ledger: &impl RoutingLedger,
        identity: FinalizedStateIdentityV1,
        certified_epoch: u64,
        max_rows: usize,
    ) -> Result<Self, RoutingAuthorityError> {
        let mut live = Vec::new();
        for (digest, pin) in ledger.pins() {
            let retention = pin.policy.retention_epoch;
            if matches!(pin.status, PinStatus::Approved(_)) && certified_epoch < retention {
                if live.len() >= max_rows {
                    return Err(RoutingAuthorityError::CapacityExceeded);
                }
                live.push((*digest, pin.root_cid, Reverse(retention)));
            }
        }
        live.sort_unstable();
        let mut index = Self {
            identity,
            certified_epoch,
            contents: Vec::new(),
            holders: Vec::new(),
            orders: Vec::new(),
        };
        for (id, order) in ledger.orders() {
            let Ok(row) = live.binary_search_by_key(&order.manifest_digest, |pin| pin.0) else {
                continue;
            };
            let (digest, content, retention) = live[row];
            index.orders.push((digest, *id));
            if matches!(order.status, ReplicationOrderStatus::Completed(_)) {
                index.contents.push((content, retention, digest));
                index.holders.extend(
                    order
                        .provider_completions
                        .iter()
                        .map(|completion| (*completion.provider_id.as_bytes(), retention, digest)),
                );
            }
            if index.orders.len() + index.contents.len() + index.holders.len() > max_rows {
                return Err(RoutingAuthorityError::CapacityExceeded);
            }
        }
        index.orders.sort_unstable();
        index.contents.sort_unstable();
        index.contents.dedup();
        index.holders.sort_unstable();
        index.holders.dedup();
        Ok(index)
    }
    fn orders_of(&self, digest: &ManifestDigest) -> &[(ManifestDigest, ReplicationOrderId)] {
        let start = self.orders.partition_point(|row| row.0 < *digest);
        let rows = &self.orders[start..];
        &rows[..rows.partition_point(|row| row.0 == *digest)]
    }
}
/// The pins listed for `key`, latest retention first.
fn pins_of<K: Ord>(rows: &[PinRow<K>], key: &K) -> impl Iterator<Item = (u64, ManifestDigest)> {
    let start = rows.partition_point(|row| row.0 < *key);
    let rows = &rows[start..];
    rows[..rows.partition_point(|row| row.0 == *key)]
        .iter()
        .take(MAX_JOINED_PINS)
        .map(|(_, retention, digest)| (retention.0, *digest))
}
/// Providers granted for one content address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentGrants {
    /// Each provider and the exclusive Unix-second expiry of its grant. Recheck local time
    /// before use, because the certified tip can stay unchanged past it.
    pub providers: BTreeMap<[u8; 32], u64>,
    /// Pins of this content that granted nothing because their records are inconsistent or exceed
    /// the limits of one pin.
    pub refused_pins: usize,
}
/// The error of a lookup that no pin answered. Inconsistent records are reported before a limit,
/// because only they mean that the ledger is damaged.
const fn worse_refusal(
    known: Option<RoutingAuthorityError>,
    new: RoutingAuthorityError,
) -> RoutingAuthorityError {
    match (known, new) {
        (Some(known), RoutingAuthorityError::CapacityExceeded) => known,
        (_, new) => new,
    }
}
/// One certified view of the pin registry together with its index.
#[derive(Debug)]
pub struct RoutingView<L> {
    index: Arc<RoutingIndex>,
    ledger: L,
}
impl<L: RoutingLedger> RoutingView<L> {
    /// Finalized ledger identity of this view.
    #[must_use]
    pub fn identity(&self) -> FinalizedStateIdentityV1 {
        self.index.identity
    }
    /// Join the live pins of one content address. Each pin grants routes independently.
    ///
    /// # Errors
    ///
    /// When no pin grants a route, returns [`RoutingAuthorityError::Corrupt`] if the records of at
    /// least one are inconsistent, and [`RoutingAuthorityError::CapacityExceeded`] if pins were
    /// refused only because they exceed their limits. Unknown content is an empty grant.
    pub fn providers_for_content(
        &self,
        content: &ManifestRootCid,
    ) -> Result<ContentGrants, RoutingAuthorityError> {
        let mut grants = ContentGrants::default();
        let mut refusal = None;
        for (retention, digest) in pins_of(&self.index.contents, content) {
            let providers = match self.providers_of_pin(&digest) {
                Ok(providers) => providers,
                Err(error) => {
                    grants.refused_pins += 1;
                    refusal = Some(worse_refusal(refusal, error));
                    continue;
                }
            };
            for provider in providers {
                let until = grants.providers.entry(provider).or_default();
                *until = (*until).max(retention);
            }
        }
        match refusal {
            Some(error) if grants.providers.is_empty() => Err(error),
            _ => Ok(grants),
        }
    }
    /// The latest exclusive expiry among the copies this provider is granted, for peer lookup.
    /// Content lookup requires a grant for the exact content address.
    ///
    /// # Errors
    ///
    /// When it is granted none, returns the error of its refused pins as
    /// [`Self::providers_for_content`] does.
    pub fn provider_retention(
        &self,
        provider: &[u8; 32],
    ) -> Result<Option<u64>, RoutingAuthorityError> {
        let mut refusal = None;
        for (retention, digest) in pins_of(&self.index.holders, provider) {
            match self.providers_of_pin(&digest) {
                Ok(providers) if providers.contains(provider) => return Ok(Some(retention)),
                Ok(_) => {}
                Err(error) => refusal = Some(worse_refusal(refusal, error)),
            }
        }
        refusal.map_or(Ok(None), Err)
    }
    /// Check every order of one live pin and return the providers that hold a current copy.
    fn providers_of_pin(
        &self,
        digest: &ManifestDigest,
    ) -> Result<BTreeSet<[u8; 32]>, RoutingAuthorityError> {
        let pin = self
            .ledger
            .pin(digest)
            .ok_or(RoutingAuthorityError::Corrupt)?;
        let approved_epoch = check_pin(digest, pin)?;
        let rows = self.index.orders_of(digest);
        if rows.len() > MAX_PIN_ORDERS {
            return Err(RoutingAuthorityError::CapacityExceeded);
        }
        let mut order_bytes = 0usize;
        let mut original = BTreeSet::new();
        let mut holders = BTreeSet::new();
        let mut losses = BTreeSet::new();
        let mut spares = BTreeSet::new();
        let mut replacements = Vec::new();
        for (_, id) in rows {
            let record = self
                .ledger
                .order(id)
                .ok_or(RoutingAuthorityError::Corrupt)?;
            order_bytes = order_bytes.saturating_add(record.canonical_order.len());
            if order_bytes > MAX_PIN_ORDER_BYTES {
                return Err(RoutingAuthorityError::CapacityExceeded);
            }
            let (payload, completed) = self.check_order(pin, approved_epoch, id, record)?;
            if payload.target_replicas < pin.policy.min_replicas {
                if id.is_auto()
                    || record.assignment_revision != 1
                    || record.musubi_archive.is_some()
                {
                    return Err(RoutingAuthorityError::Corrupt);
                }
                let lost = self.ledger.resolve_loss(pin, record)?;
                let spare = payload.assignments[0].provider_id;
                let current = !matches!(record.status, ReplicationOrderStatus::Expired(_));
                if lost == spare || lost == [0; 32] || (current && !spares.insert(spare)) {
                    return Err(RoutingAuthorityError::Corrupt);
                }
                losses.insert(lost);
                replacements.push(Replacement {
                    lost,
                    spare,
                    current,
                    completed: matches!(record.status, ReplicationOrderStatus::Completed(_)),
                });
            }
            // Valid incomplete orders remain auditable, but only exact completion evidence
            // grants a route.
            if let ReplicationOrderStatus::Completed(epoch) = record.status {
                if *id == derive_sorafs_auto_replication_order_id_v1(digest) {
                    original.clone_from(&completed);
                }
                if epoch <= self.index.certified_epoch {
                    holders.extend(completed);
                }
            }
        }
        require_original_slots(&replacements, &losses, &original)?;
        // A lost copy stays lost: an expired replacement must not restore its provider.
        holders.retain(|provider| !losses.contains(provider));
        Ok(holders)
    }
    /// Validate one order of a live pin and return its payload and its completed providers.
    fn check_order(
        &self,
        pin: &PinManifestRecord,
        approved_epoch: u64,
        id: &ReplicationOrderId,
        record: &ReplicationOrderRecord,
    ) -> Result<(ReplicationOrderV1, BTreeSet<[u8; 32]>), RoutingAuthorityError> {
        let corrupt = RoutingAuthorityError::Corrupt;
        if *id != record.order_id
            || record.manifest_digest != pin.digest
            || record.manifest_root_cid != pin.root_cid
        {
            return Err(corrupt);
        }
        let payload = decode_canonical_order(record)?;
        if payload.chunking_profile != pin.chunker.to_handle()
            || record.issued_epoch < approved_epoch
            || record.deadline_epoch >= pin.policy.retention_epoch
            || (payload.target_replicas < pin.policy.min_replicas
                && payload.recovery_ticket().is_none())
            || record.assignment_revision == 0
        {
            return Err(corrupt);
        }
        let mut completed = BTreeSet::new();
        let mut previous_epoch = record.issued_epoch;
        for completion in &record.provider_completions {
            let provider = *completion.provider_id.as_bytes();
            let anchor = completion.finalized_anchor;
            // Canonical validation requires strictly increasing provider IDs.
            if payload
                .assignments
                .binary_search_by_key(&provider, |slot| slot.provider_id)
                .is_err()
                || !completed.insert(provider)
                || completion.completion_epoch < previous_epoch
                || completion.completion_epoch > record.deadline_epoch
                || !record.accepts_retained_revision(completion.assignment_revision)
                || !completion.completion_authority.is_valid()
                || completion.completed_by != completion.completion_authority.completion_signer
                || !anchor.is_valid()
                || anchor.height > self.index.identity.height()
                || self.ledger.block_hash_at(anchor.height) != Some(anchor.block_hash)
                || (anchor.height == self.index.identity.height()
                    && self.index.identity.block_hash() != Some(anchor.block_hash))
            {
                return Err(corrupt);
            }
            previous_epoch = completion.completion_epoch;
        }
        let target = usize::from(payload.target_replicas);
        let consistent = match record.status {
            ReplicationOrderStatus::Pending => completed.len() < target,
            ReplicationOrderStatus::Expired(epoch) => {
                epoch > record.deadline_epoch && completed.len() < target
            }
            // Only the retirement of its pin cancels an order.
            ReplicationOrderStatus::Cancelled(_) => false,
            ReplicationOrderStatus::Completed(epoch) => {
                completed.len() == target
                    && record
                        .provider_completions
                        .last()
                        .is_some_and(|last| last.completion_epoch == epoch)
            }
        };
        if !consistent {
            return Err(corrupt);
        }
        Ok((payload, completed))
    }
}
/// Validate the lifecycle of an approved pin and return its approval epoch.
fn check_pin(
    digest: &ManifestDigest,
    pin: &PinManifestRecord,
) -> Result<u64, RoutingAuthorityError> {
    match pin.status {
        PinStatus::Approved(epoch)
            if pin.digest == *digest
                && pin.approved_epoch == Some(epoch)
                && pin.submitted_epoch <= epoch
                && epoch < pin.policy.retention_epoch
                && pin.retirement_reason.is_none() =>
        {
            Ok(epoch)
        }
        _ => Err(RoutingAuthorityError::Corrupt),
    }
}
#[derive(Debug, Clone)]
struct CachedIndex {
    identity: FinalizedStateIdentityV1,
    result: Result<Arc<RoutingIndex>, RoutingAuthorityError>,
}
/// Bounded, single-flight cache for the index of the newest certified block.
///
/// One index (or deterministic failure) is retained. Older identities and same-height
/// conflicting hashes fail closed without evicting the cached entry. A newer identity is rebuilt
/// while holding the single-flight lock and atomically replaces the previous result; no local
/// fallback can become authoritative.
#[derive(Debug, Default)]
pub struct RoutingAuthorityCache {
    cached: std::sync::Mutex<Option<CachedIndex>>,
    hits: AtomicU64,
    rebuilds: AtomicU64,
    rebuild_failures: AtomicU64,
    stale_rejections: AtomicU64,
    fork_rejections: AtomicU64,
    evictions: AtomicU64,
}
/// Payload-free counters for bounded routing-authority cache outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoutingAuthorityCacheMetrics {
    /// Exact finalized-identity cache hits.
    pub hits: u64,
    /// Single-flight rebuild attempts.
    pub rebuilds: u64,
    /// Deterministic rebuild failures cached for a finalized identity.
    pub rebuild_failures: u64,
    /// Older finalized identities rejected without mutation.
    pub stale_rejections: u64,
    /// Same-height conflicting hashes rejected without mutation.
    pub fork_rejections: u64,
    /// Previous entries atomically replaced by a newer finalized identity.
    pub evictions: u64,
}
/// Bounded telemetry outcome for one routing-authority cache request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingAuthorityCacheOutcome {
    /// The exact finalized identity was already cached.
    Hit,
    /// A new finalized identity was rebuilt successfully.
    Rebuild,
    /// A new finalized identity rebuilt to a deterministic failure.
    RebuildFailure,
    /// An older finalized identity was rejected.
    StaleRejected,
    /// A same-height conflicting finalized hash was rejected.
    ForkRejected,
}
impl RoutingAuthorityCacheOutcome {
    /// Stable bounded Prometheus label for this outcome.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Rebuild => "rebuild",
            Self::RebuildFailure => "rebuild_failure",
            Self::StaleRejected => "stale_rejected",
            Self::ForkRejected => "fork_rejected",
        }
    }
}
impl RoutingAuthorityCache {
    /// Open one immutable certified view together with its index, rebuilt if it is new.
    ///
    /// Call this on an admitted blocking worker. The ledger may need disk-backed finality
    /// verification even on a hit. That happens before the single-flight lock is taken, so
    /// lookups at an unchanged tip do not wait for each other. A caller that waited for a
    /// rebuild may hold an older cut, which its own check of the current tip refuses. A failure
    /// to authenticate the cut is transient and must not become a cached deterministic failure.
    pub fn open<L: RoutingLedger>(
        &self,
        open_ledger: impl FnOnce() -> L,
    ) -> (
        Result<RoutingView<L>, RoutingAuthorityError>,
        RoutingAuthorityCacheOutcome,
    ) {
        self.open_bounded(open_ledger, MAX_INDEX_ROWS)
    }
    fn open_bounded<L: RoutingLedger>(
        &self,
        open_ledger: impl FnOnce() -> L,
        max_rows: usize,
    ) -> (
        Result<RoutingView<L>, RoutingAuthorityError>,
        RoutingAuthorityCacheOutcome,
    ) {
        let ledger = open_ledger();
        let (identity, certified_epoch) = match ledger.certified_cut() {
            Ok(cut) => cut,
            Err(error) => {
                increment(&self.rebuild_failures);
                return (Err(error), RoutingAuthorityCacheOutcome::RebuildFailure);
            }
        };
        // An entry is replaced whole and only after its rebuild returned, so a panicked
        // rebuild leaves a complete older entry. Routing must not stay down because of it.
        let mut cached = self.cached.lock().unwrap_or_else(|poisoned| {
            self.cached.clear_poison();
            poisoned.into_inner()
        });
        if let Some(entry) = cached.as_ref() {
            match identity.height.cmp(&entry.identity.height) {
                Ordering::Less => {
                    increment(&self.stale_rejections);
                    return (
                        Err(RoutingAuthorityError::StaleFinalizedIdentity),
                        RoutingAuthorityCacheOutcome::StaleRejected,
                    );
                }
                Ordering::Equal if identity.block_hash != entry.identity.block_hash => {
                    increment(&self.fork_rejections);
                    return (
                        Err(RoutingAuthorityError::FinalizedFork),
                        RoutingAuthorityCacheOutcome::ForkRejected,
                    );
                }
                Ordering::Equal => {
                    increment(&self.hits);
                    let view = entry
                        .result
                        .clone()
                        .map(|index| RoutingView { index, ledger });
                    return (view, RoutingAuthorityCacheOutcome::Hit);
                }
                Ordering::Greater => {}
            }
        }
        increment(&self.rebuilds);
        let result =
            RoutingIndex::build(&ledger, identity, certified_epoch, max_rows).map(Arc::new);
        let outcome = if result.is_err() {
            increment(&self.rebuild_failures);
            RoutingAuthorityCacheOutcome::RebuildFailure
        } else {
            RoutingAuthorityCacheOutcome::Rebuild
        };
        if cached.is_some() {
            increment(&self.evictions);
        }
        *cached = Some(CachedIndex {
            identity,
            result: result.clone(),
        });
        (result.map(|index| RoutingView { index, ledger }), outcome)
    }
    /// Return payload-free cache counters.
    #[must_use]
    pub fn metrics(&self) -> RoutingAuthorityCacheMetrics {
        RoutingAuthorityCacheMetrics {
            hits: self.hits.load(AtomicOrdering::Relaxed),
            rebuilds: self.rebuilds.load(AtomicOrdering::Relaxed),
            rebuild_failures: self.rebuild_failures.load(AtomicOrdering::Relaxed),
            stale_rejections: self.stale_rejections.load(AtomicOrdering::Relaxed),
            fork_rejections: self.fork_rejections.load(AtomicOrdering::Relaxed),
            evictions: self.evictions.load(AtomicOrdering::Relaxed),
        }
    }
}
fn increment(counter: &AtomicU64) {
    let _ = counter.try_update(AtomicOrdering::Relaxed, AtomicOrdering::Relaxed, |value| {
        Some(value.saturating_add(1))
    });
}
/// One supplemental order of an approved pin.
struct Replacement {
    lost: [u8; 32],
    spare: [u8; 32],
    /// The order has not expired.
    current: bool,
    /// The spare holds a finalized receipt for its copy.
    completed: bool,
}
/// Require every replacement to refill a slot of the completed original placement, directly
/// or through earlier replacements whose own copies were lost. At most one current order
/// whose spare is not itself lost may cover each slot.
fn require_original_slots(
    replacements: &[Replacement],
    losses: &BTreeSet<[u8; 32]>,
    original: &BTreeSet<[u8; 32]>,
) -> Result<(), RoutingAuthorityError> {
    let supplied: BTreeMap<_, _> = replacements
        .iter()
        .filter(|replacement| replacement.completed)
        .map(|replacement| (replacement.spare, replacement.lost))
        .collect();
    let mut covered = BTreeSet::new();
    for replacement in replacements {
        let mut slot = replacement.lost;
        let mut steps = 0;
        while let Some(earlier) = supplied.get(&slot) {
            slot = *earlier;
            steps += 1;
            if steps > supplied.len() {
                return Err(RoutingAuthorityError::Corrupt);
            }
        }
        let covers = replacement.current && !losses.contains(&replacement.spare);
        if !original.contains(&slot)
            || original.contains(&replacement.spare)
            || (covers && !covered.insert(slot))
        {
            return Err(RoutingAuthorityError::Corrupt);
        }
    }
    Ok(())
}
fn decode_canonical_order(
    record: &ReplicationOrderRecord,
) -> Result<ReplicationOrderV1, RoutingAuthorityError> {
    if record.canonical_order.is_empty()
        || record.canonical_order.len() > MAX_REPLICATION_ORDER_PAYLOAD_BYTES
    {
        return Err(RoutingAuthorityError::Corrupt);
    }
    let payload: ReplicationOrderV1 = norito::decode_from_bytes_with_limits(
        &record.canonical_order,
        REPLICATION_ORDER_DECODE_LIMITS,
    )
    .map_err(|_| RoutingAuthorityError::Corrupt)?;
    payload
        .validate()
        .map_err(|_| RoutingAuthorityError::Corrupt)?;
    let canonical = norito::to_bytes(&payload).map_err(|_| RoutingAuthorityError::Corrupt)?;
    if canonical != record.canonical_order
        || payload.order_id != *record.order_id.as_bytes()
        || payload.manifest_digest != *record.manifest_digest.as_bytes()
        || payload.manifest_cid.as_slice() != record.manifest_root_cid.as_bytes()
        || payload.issued_at != record.issued_epoch
        || payload.deadline_at != record.deadline_epoch
    {
        return Err(RoutingAuthorityError::Corrupt);
    }
    Ok(payload)
}
#[cfg(test)]
mod tests;
