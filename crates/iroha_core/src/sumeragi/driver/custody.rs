//! Body-store admission of the driver (`specs/sumeragi.md` §7.4 body durability, §8.1).
//!
//! The body store has a finite capacity. A body write the store cannot take would stay at the
//! head of the ordered persistence queue forever and hold every later safety record, timeout
//! vote and commit behind it. Capacity is therefore decided before the core takes custody of a
//! body, never by a failing write: [`admit`] runs ahead of `Core::handle` for every
//! `BodyAvailable` and `PayloadAuthored` event and refuses a body that does not fit its share.
//! A refused body is simply not delivered. The core's want stays open and its fetch retry asks
//! again later, exactly as for a body that arrived late, so admission is local and needs no
//! agreement. Every body that reaches the persistence queue fits, and persist-before-send is
//! unchanged.
//!
//! The [`BodyLedger`] counts the exact stored record bytes of every body of an unapplied height
//! (the store's own measure) and splits the capacity by [`CustodyClass`], the core's answer:
//! - `Proposal` (wanted, named by no certificate) uses the capacity less a reserve of
//!   [`RESERVE_RECORDS`] maximum records and leaves that many entry slots for certified bodies;
//! - `Certified` and `Committed` use the whole capacity;
//! - the `Committed` body of the next height to apply may exceed it by one record, so the node
//!   can always apply, and applying prunes.
//!
//! The capacity `B` is node-local: `max(floor, CAP_RECORDS · M)` for the maximum record `M` of
//! the committed `max_block_bytes`, where the floor is the store's `BodyLimits::max_bytes`
//! (1 GiB). The store's own limit is `B + M` and is shared with it through [`BodyCapacity`], so
//! its check (a defence against foreign writers) never fires before the ledger's.
//!
//! A body stays until its height is applied or a durable record permits release
//! (§7.4 body durability, [`releasable`]). When a safety record of height `h` carrying the
//! lock `L` is durable, a stored body of height `h` is released if it is not `L`'s block, not the
//! block of the record's TC high `PrepareQC`, not a body the core still keeps
//! ([`Core::keeps_body`]), and this node signed it (as proposer or Prepare voter, with any key) at
//! no view `>= L.view`; a body it never signed is released even without a lock if it is known to be
//! unsigned. To bound the history of released bodies, newly stored bodies inherit the highest
//! signed view forgotten at their height. Bodies already held retain their individual signed-view
//! bounds. The views come from every routed `PersistSafety`
//! (a reservation counts, signed or not). A restored body counts as signed at an unknown view
//! unless the sole signing key's authenticated record bounds all reservations at its height.
//! The release is queued only once the record is
//! durable, so the release evidence survives a crash.
//! Every later lock certifies a committed block (§7.5), so its commit-view Prepare signers never
//! release it (`formal/lean/Sumeragi/BodyRetention.lean`).
//!
//! Under sustained pressure a durable timeout quorum also covers finite signing views
//! through its own view, except for its high block. An earlier commit would require
//! that very high block. Core retains the latest and contrary timeout certificates
//! so a delayed PrepareQC cannot force a released block (§7.4, TimeoutExclusion).
//! TODO: while a class has no room the core still re-fetches its refused bodies on every fetch
//! retry; dropping those `FetchPayload`/`AcquirePayload` effects would save bulk bandwidth.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use iroha_sumeragi::{
    Core,
    api::{CustodyClass, Event},
    availability::MAX_AVAILABILITY_FRAME_BYTES,
    crypto::Crypto,
    safety::SafetyRecord,
    types::Hash32,
};

use super::super::body_record::record_len;

/// Maximum records the certified reserve keeps free: the core holds at most this many bodies
/// in memory (`Footprint::bound`, `blocks`).
pub const RESERVE_RECORDS: u64 = 6;
/// Maximum records the capacity holds at least: the reserve and sixteen fresh records, so the
/// fresh share survives a governance increase of `max_block_bytes`.
pub const CAP_RECORDS: u64 = 22;
/// Largest number of stored bodies (tiny bodies cannot grow the ledger without bound).
pub const MAX_STORED_BODIES: usize = 4_096;
/// Slack of a stored record beyond its payload and availability table (header and framing).
const RECORD_SLACK: u64 = 64 * 1024;

/// The largest stored record of a body whose payload is at most `max_block_bytes`: the payload,
/// the largest availability table and the header and framing slack.
pub fn record_bound(max_block_bytes: u64) -> u64 {
    max_block_bytes
        .saturating_add(MAX_AVAILABILITY_FRAME_BYTES as u64)
        .saturating_add(RECORD_SLACK)
}

/// The store and the kernel share a byte limit and the last applied height at write dispatch.
#[derive(Clone, Debug)]
pub struct BodyCapacity {
    limit: Arc<AtomicU64>,
    applied: Arc<AtomicU64>,
    floor: Option<u64>,
}

impl BodyCapacity {
    /// A store sized by its driver: at least `floor` plus one record, raised to
    /// [`CAP_RECORDS`] plus one maximum records of the committed `max_block_bytes`
    /// ([`BodyCapacity::size_for`]); never lowered.
    pub fn sized(floor: u64) -> Self {
        Self {
            limit: Arc::new(AtomicU64::new(floor)),
            applied: Arc::new(AtomicU64::new(0)),
            floor: Some(floor),
        }
    }

    /// A device of fixed size (the simulator's), never raised.
    pub fn fixed(limit: u64) -> Self {
        Self {
            limit: Arc::new(AtomicU64::new(limit)),
            applied: Arc::new(AtomicU64::new(0)),
            floor: None,
        }
    }

    /// No limit (fakes and stores without one).
    pub fn unbounded() -> Self {
        Self::fixed(u64::MAX)
    }

    /// Applied height at the last body dispatch. The physical prune may still be queued.
    pub fn applied_before_write(&self) -> u64 {
        self.applied.load(Ordering::Acquire)
    }

    /// The store's byte limit now.
    pub fn limit(&self) -> u64 {
        self.limit.load(Ordering::Acquire)
    }

    /// Raise a sized store's limit to `max(floor, CAP_RECORDS · record) + record`.
    pub fn size_for(&self, record: u64) {
        if let Some(floor) = self.floor {
            let cap = floor.max(record.saturating_mul(CAP_RECORDS));
            self.limit
                .fetch_max(cap.saturating_add(record), Ordering::AcqRel);
        }
    }
}

/// What a body store holds at start: its shared capacity and the stored records
/// `(height, block hash, record bytes)`.
#[derive(Clone, Debug)]
pub struct BodyCustody {
    /// The store's limit.
    pub capacity: BodyCapacity,
    /// The stored records.
    pub stored: Vec<(u64, Hash32, u64)>,
}

impl BodyCustody {
    /// An unbounded store holding nothing.
    pub fn unbounded() -> Self {
        Self {
            capacity: BodyCapacity::unbounded(),
            stored: Vec::new(),
        }
    }
}

/// The view recorded for a body whose signed views are unknown (stored before a restart).
const UNKNOWN_VIEW: u64 = u64::MAX;

/// What a routed safety record decides for the lock-superseded release (§7.4 body durability) once
/// it is durable: its height, lock `(view, block)` and TC high `PrepareQC` block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordLock {
    height: u64,
    lock: Option<(u64, Hash32)>,
    tc_high: Option<Hash32>,
    tc_view: Option<u64>,
}

impl RecordLock {
    /// The release inputs of `record`; a certificate of another height decides nothing here.
    pub fn of(record: &SafetyRecord) -> Self {
        let height = record.height;
        Self {
            height,
            lock: record
                .lock
                .as_ref()
                .filter(|qc| qc.height == height)
                .map(|qc| (qc.view, qc.block_hash)),
            tc_view: record
                .high_tc
                .as_ref()
                .filter(|tc| {
                    tc.instance == record.instance
                        && tc.epoch == record.epoch
                        && tc.height == height
                        && tc.view != UNKNOWN_VIEW
                        && tc.high_pqc.as_ref().is_none_or(|q| {
                            q.kind == iroha_sumeragi::message::VoteKind::Prepare
                                && q.height == height
                                && q.instance == record.instance
                                && q.epoch == record.epoch
                                && q.view <= tc.view
                        })
                })
                .map(|tc| tc.view),
            tc_high: record
                .high_tc
                .as_ref()
                .and_then(|tc| tc.high_pqc.as_ref())
                .filter(|qc| qc.height == height)
                .map(|qc| qc.block_hash),
        }
    }
}

/// The bodies a routed safety record reserved for signing (its proposal and Prepare), with
/// their views; a reservation that failed to sign counts as signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedViews {
    height: u64,
    reserved: [Option<(u64, Hash32)>; 2],
}

impl SignedViews {
    /// The reservations of `record`.
    pub fn of(record: &SafetyRecord) -> Self {
        Self {
            height: record.height,
            reserved: [
                record.proposal.as_ref().map(|p| (p.view, p.block_hash)),
                record.prepare.as_ref().map(|v| (v.view, v.block_hash)),
            ],
        }
    }
}

/// The lock-superseded release (§7.4 body durability, module documentation): whether a stored body
/// `hash` may be released under the durable `lock` (`(view, block)`) and TC high `PrepareQC` block
/// `tc_high`. `kept`: the core keeps it; `signed`: the highest view at which this node signed it.
pub fn releasable(
    lock: Option<(u64, Hash32)>,
    tc_high: Option<Hash32>,
    kept: bool,
    signed: Option<u64>,
    hash: &Hash32,
) -> bool {
    if kept || tc_high == Some(*hash) || lock.is_some_and(|(_, block)| block == *hash) {
        return false;
    }
    match signed {
        None => true,
        Some(view) => lock.is_some_and(|(lock_view, _)| view < lock_view),
    }
}

/// The kernel's account of the body store (see the module documentation).
#[derive(Debug)]
pub struct BodyLedger {
    capacity: BodyCapacity,
    record: u64,
    entries: BTreeMap<(u64, Hash32), u64>,
    total: u64,
    refused: u64,
    /// Height and earliest TC view for pressure recovery. Give delayed collectors
    /// one committee rotation after the first actual admission refusal.
    pressure: Option<(u64, u64)>,
    /// An upper bound on the signed view of each stored body that may have been signed.
    signed: BTreeMap<(u64, Hash32), u64>,
    /// An upper bound on signed views of absent bodies, one entry per unapplied height.
    /// A reacquired hash inherits it because its original individual entry was discarded.
    absent_signed: BTreeMap<u64, u64>,
    /// Routed records not yet durable, by persistence sequence number.
    locks: BTreeMap<u64, RecordLock>,
    released: u64,
}

impl Default for BodyLedger {
    fn default() -> Self {
        Self::new(BodyCustody::unbounded())
    }
}

impl BodyLedger {
    /// The ledger of a store holding `custody`.
    pub fn new(custody: BodyCustody) -> Self {
        let mut ledger = Self {
            capacity: custody.capacity.clone(),
            record: 0,
            entries: BTreeMap::new(),
            total: 0,
            refused: 0,
            pressure: None,
            signed: BTreeMap::new(),
            absent_signed: BTreeMap::new(),
            locks: BTreeMap::new(),
            released: 0,
        };
        ledger.attach(custody, None);
        ledger
    }

    /// Attach the files found at startup to the already routed Core actions. A
    /// checked ceiling covers the files of one height, including a deleted file
    /// that might be fetched again. Neither attachment nor a ceiling releases a
    /// body. Only a subsequent durable decision can do that.
    pub(super) fn attach(&mut self, custody: BodyCustody, ceiling: Option<(u64, u64)>) {
        self.capacity = custody.capacity;
        #[cfg(all(test, sumeragi_core_mutation = "HC1005"))]
        self.locks.clear();
        let ceiling = ceiling.filter(|_| !cfg!(all(test, sumeragi_core_mutation = "HC1004")));
        if let Some((height, view)) = ceiling {
            let absent = self.absent_signed.entry(height).or_insert(view);
            *absent = (*absent).max(view);
        }
        for (height, hash, bytes) in custody.stored {
            self.store(height, hash, bytes);
            let view = ceiling
                .filter(|(h, _)| *h == height)
                .map_or(UNKNOWN_VIEW, |(_, view)| view);
            let bound = self.signed.entry((height, hash)).or_insert(view);
            *bound = (*bound).max(view);
        }
    }

    /// Size the capacity for the committed `max_block_bytes` (a sized store's limit only
    /// grows; the record bound follows the current configuration).
    pub fn size_for(&mut self, max_block_bytes: u64) {
        self.record = record_bound(max_block_bytes);
        self.capacity.size_for(self.record);
    }

    /// Ordinary admissions use the current configuration's capacity, even when the file
    /// store still honors a larger limit for earlier writes. A fixed device reserves one record.
    pub fn cap(&self) -> u64 {
        match self.capacity.floor {
            Some(floor) => floor.max(CAP_RECORDS.saturating_mul(self.record)),
            None => self.capacity.limit().saturating_sub(self.record),
        }
    }

    /// The store's limit.
    pub fn limit(&self) -> u64 {
        self.capacity.limit()
    }

    /// Publish the executor's applied height before dispatching a body to the store.
    pub(super) fn publish_applied(&self, height: u64) {
        self.capacity.applied.fetch_max(height, Ordering::Release);
    }

    /// Whether a body of class `class` and `len` record bytes fits now; `next` marks the height
    /// right above the applied one, `certified` the bytes of the stored certificate-named
    /// bodies (they count against the reserve).
    pub fn admits(&self, class: CustodyClass, next: bool, len: u64, certified: u64) -> bool {
        let after = self.total.saturating_add(len);
        #[cfg(not(all(test, sumeragi_core_mutation = "HC823")))]
        if class == CustodyClass::Committed && next {
            return after <= self.limit();
        }
        #[cfg(all(test, sumeragi_core_mutation = "HC823"))]
        let _ = next;
        // Even very small proposals must leave enough *entries* to use the byte
        // reserve. Keep the slots independent of certificate churn and provenance:
        // a recovered file of unknown signing view may survive until application.
        let entries = if class == CustodyClass::Proposal
            && !cfg!(all(test, sumeragi_core_mutation = "HC1003"))
        {
            MAX_STORED_BODIES - RESERVE_RECORDS as usize
        } else {
            MAX_STORED_BODIES
        };
        if self.entries.len() >= entries {
            return false;
        }
        let cap = self.cap();
        let reserve = RESERVE_RECORDS
            .saturating_mul(self.record)
            .saturating_sub(certified);
        match class {
            CustodyClass::Committed => after <= cap,
            #[cfg(not(all(test, sumeragi_core_mutation = "HC822")))]
            CustodyClass::Certified => after <= cap,
            #[cfg(all(test, sumeragi_core_mutation = "HC822"))]
            CustodyClass::Certified => after <= cap.saturating_sub(reserve),
            CustodyClass::Proposal => after <= cap.saturating_sub(reserve),
        }
    }

    /// Count a body pushed to the persistence queue (idempotent).
    pub fn store(&mut self, height: u64, hash: Hash32, bytes: u64) {
        // A restarted core asks again for a body the store already holds: count it once.
        if self.entries.insert((height, hash), bytes).is_none() {
            self.total = self.total.saturating_add(bytes);
            if let Some(&ceiling) = self.absent_signed.get(&height) {
                self.signed.insert((height, hash), ceiling);
            }
        }
    }

    /// Credit every body at or below the applied `height`: the `Prune` write of that height is
    /// ahead of every later body write in the ordered queue.
    pub fn retire_through(&mut self, height: u64) {
        while let Some(entry) = self.entries.first_entry() {
            if entry.key().0 > height {
                break;
            }
            self.total = self.total.saturating_sub(entry.remove());
        }
        while let Some(entry) = self.signed.first_entry() {
            if entry.key().0 > height {
                break;
            }
            entry.remove();
        }
        self.absent_signed.retain(|h, _| *h > height);
        if self.pressure.is_some_and(|(h, _)| h <= height) {
            self.pressure = None;
        }
    }

    /// A safety record was queued at `seq`, replacing the queued record `superseded` of its
    /// key (which will never be written): record its signed views and wait for it to be durable.
    pub fn record_routed(
        &mut self,
        seq: u64,
        superseded: Option<u64>,
        lock: RecordLock,
        signed: SignedViews,
    ) {
        if let Some(old) = superseded {
            self.locks.remove(&old);
        }
        for (view, hash) in signed.reserved.into_iter().flatten() {
            let key = (signed.height, hash);
            let highest = if self.entries.contains_key(&key) {
                self.signed.entry(key).or_insert(view)
            } else {
                self.absent_signed.entry(signed.height).or_insert(view)
            };
            // The maximum signed view decides: a re-proposal signed at or above a later lock
            // keeps its body even though it was first signed below it.
            #[cfg(not(all(test, sumeragi_core_mutation = "HC825")))]
            {
                *highest = (*highest).max(view);
            }
            #[cfg(all(test, sumeragi_core_mutation = "HC825"))]
            let _ = highest;
        }
        self.locks.insert(seq, lock);
    }

    /// The queued record `seq` failed and a newer record of its key replaces it.
    pub fn superseded(&mut self, seq: u64) {
        self.locks.remove(&seq);
    }

    /// Every write up to `durable` is durable: apply the lock and timeout releases (§7.4 body
    /// durability) its records allow. `keeps` is the core's [`Core::keeps_body`]. Returns
    /// `(height, hashes)` per release, credited now (it is ahead of every later body write).
    pub fn durable(
        &mut self,
        durable: u64,
        applied: u64,
        keeps: impl Fn(u64, &Hash32) -> bool,
    ) -> Vec<(u64, Vec<Hash32>)> {
        let mut releases = Vec::new();
        while let Some(entry) = self.locks.first_entry() {
            if *entry.key() > durable {
                break;
            }
            let lock = entry.remove();
            if lock.height <= applied {
                continue;
            }
            let through = lock.tc_view.filter(|view| {
                !cfg!(all(test, sumeragi_core_mutation = "HC1111"))
                    && self
                        .pressure
                        .is_some_and(|(height, first)| height == lock.height && *view >= first)
            });
            let hashes: Vec<Hash32> = self
                .entries
                .range((lock.height, Hash32([0; 32]))..=(lock.height, Hash32([u8::MAX; 32])))
                .map(|(&(_, hash), _)| hash)
                .filter(|hash| {
                    let signed = self.signed.get(&(lock.height, *hash)).copied();
                    // A timeout quorum covers only known reservations through
                    // its own view. All three pins in releasable still apply.
                    let uncovered = signed.filter(|view| {
                        through.is_none_or(|end| {
                            !cfg!(all(test, sumeragi_core_mutation = "HC1112")) && *view > end
                        })
                    });
                    releasable(
                        lock.lock,
                        lock.tc_high,
                        keeps(lock.height, hash),
                        uncovered,
                        hash,
                    )
                })
                .collect();
            if hashes.is_empty() {
                continue;
            }
            for hash in &hashes {
                if let Some(bytes) = self.entries.remove(&(lock.height, *hash)) {
                    self.total = self.total.saturating_sub(bytes);
                }
                if let Some(view) = self.signed.remove(&(lock.height, *hash)) {
                    let ceiling = self.absent_signed.entry(lock.height).or_insert(view);
                    *ceiling = (*ceiling).max(view);
                }
                self.released = self.released.saturating_add(1);
            }
            releases.push((lock.height, hashes));
        }
        releases
    }

    /// Whether the body `(height, hash)` is counted.
    pub fn holds(&self, height: u64, hash: &Hash32) -> bool {
        self.entries.contains_key(&(height, *hash))
    }

    /// The counted bytes of the listed bodies (each counted once).
    pub fn held_bytes(&self, bodies: &[(u64, Hash32)]) -> u64 {
        let mut seen: Vec<&(u64, Hash32)> = Vec::with_capacity(bodies.len());
        let mut bytes = 0_u64;
        for body in bodies {
            if seen.contains(&body) {
                continue;
            }
            seen.push(body);
            bytes = bytes.saturating_add(self.entries.get(body).copied().unwrap_or(0));
        }
        bytes
    }

    /// Record bytes of all counted bodies.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Counted bodies.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no body is counted.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bodies refused so far.
    pub fn refused(&self) -> u64 {
        self.refused
    }

    /// Bodies dropped so far on a durable record (§7.4 body durability).
    pub fn released(&self) -> u64 {
        self.released
    }

    /// Routed records whose durability is awaited.
    pub fn awaited_locks(&self) -> usize {
        self.locks.len()
    }
}

/// Admission of one input before the core sees it (see the module documentation): `None` when
/// the event carries a body the store has no room for; every other event passes unchanged.
/// `applied` is the executor's applied height.
pub fn admit(
    ledger: &mut BodyLedger,
    core: &Core,
    hasher: &dyn Crypto,
    applied: u64,
    event: Event,
) -> Option<Event> {
    #[cfg(all(test, sumeragi_core_mutation = "HC821"))]
    let _ = (ledger, core, hasher, applied);
    #[cfg(not(all(test, sumeragi_core_mutation = "HC821")))]
    if refuses(ledger, core, hasher, applied, &event) {
        ledger.refused = ledger.refused.saturating_add(1);
        return None;
    }
    Some(event)
}

/// Whether `event` carries a body that does not fit its class's share.
#[cfg_attr(all(test, sumeragi_core_mutation = "HC821"), allow(dead_code))]
fn refuses(
    ledger: &mut BodyLedger,
    core: &Core,
    hasher: &dyn Crypto,
    applied: u64,
    event: &Event,
) -> bool {
    let (body, authored) = match event {
        Event::BodyAvailable { block } => (block, false),
        Event::PayloadAuthored { body, .. } => (body, true),
        _ => return false,
    };
    ledger.retire_through(applied);
    let height = body.header().height;
    if height <= applied {
        // An applied height lives in the block store; nothing is written.
        return false;
    }
    let hash = body.hash(hasher);
    if ledger.holds(height, &hash) {
        return false;
    }
    let class = if authored {
        Some(CustodyClass::Proposal)
    } else {
        core.custody_class(height, &hash)
    };
    let Some(class) = class else {
        // The core ignores a body it does not want; nothing is written.
        return false;
    };
    ledger.size_for(u64::from(core.height_config().params.max_block_bytes));
    let Some(len) = record_len(body) else {
        return true;
    };
    let certified = ledger.held_bytes(&core.certified_bodies());
    let admitted = ledger.admits(class, height == applied.saturating_add(1), len, certified);
    if !admitted {
        if class == CustodyClass::Proposal && ledger.pressure.is_none() {
            let status = core.status();
            if height == status.height && !status.awaiting {
                let rotation =
                    u64::try_from(core.height_config().committee.n()).unwrap_or(u64::MAX);
                ledger.pressure = Some((height, status.view.saturating_add(rotation)));
            }
        }
        iroha_logger::debug!(
            height,
            ?class,
            len,
            total = ledger.total(),
            limit = ledger.limit(),
            "sumeragi body store full: body refused before custody"
        );
    }
    !admitted
}

#[cfg(test)]
mod tests {
    use iroha_sumeragi::{
        message::{Qc, VoteKind},
        safety::{RecordedProposal, RecordedVote},
        testing::TEST_EPOCH,
        types::{AggregateSignature, Bitmap, PublicKey, SIGNATURE_LEN},
    };

    use super::*;

    const M: u64 = 1_000;

    /// A ledger whose record bound is `M` and whose store limit is `limit`.
    fn ledger(limit: u64) -> BodyLedger {
        let mut ledger = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::fixed(limit),
            stored: Vec::new(),
        });
        ledger.record = M;
        ledger
    }

    fn h(byte: u8) -> Hash32 {
        Hash32([byte; 32])
    }

    #[test]
    fn record_bound_covers_payload_table_and_slack() {
        assert_eq!(
            record_bound(16 << 20),
            (16 << 20) + MAX_AVAILABILITY_FRAME_BYTES as u64 + RECORD_SLACK
        );
        assert_eq!(record_bound(u64::MAX), u64::MAX);
    }

    /// A sized store grows to the records of the committed maximum block and never shrinks;
    /// a fixed device keeps its size.
    #[test]
    fn sized_capacity_grows_with_the_maximum_record_only() {
        let sized = BodyCapacity::sized(1 << 30);
        let shared = sized.clone();
        sized.size_for(record_bound(16 << 20));
        let record = record_bound(16 << 20);
        assert_eq!(
            shared.limit(),
            (1 << 30) + record,
            "the floor holds 22 records"
        );
        let big = record_bound(64 << 20);
        sized.size_for(big);
        assert_eq!(shared.limit(), CAP_RECORDS * big + big);
        sized.size_for(record);
        assert_eq!(shared.limit(), CAP_RECORDS * big + big, "never lowered");
        let fixed = BodyCapacity::fixed(5_000);
        fixed.size_for(big);
        assert_eq!(fixed.limit(), 5_000);
        assert_eq!(BodyCapacity::unbounded().limit(), u64::MAX);
    }

    /// A governance decrease can leave larger writes queued on the device. Spending
    /// that old limit on new proposals would strand the next commit after restart.
    #[test]
    fn smaller_records_preserve_restart_headroom() {
        let floor = 1_u64 << 30;
        let mut ledger = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::sized(floor),
            stored: Vec::new(),
        });
        ledger.size_for(16 << 20);
        let old = ledger.limit();
        ledger.size_for(1 << 20);
        let current = record_bound(1 << 20);
        assert_eq!(ledger.limit(), old, "keep room for earlier queued writes");
        let reserve = RESERVE_RECORDS * current;
        let fresh = floor - reserve;
        ledger.store(1, h(1), fresh);
        assert!(
            !ledger.admits(CustodyClass::Proposal, false, 1, 0),
            "new proposals must use the fresh share that survives restart"
        );
        ledger.store(1, h(2), reserve);
        assert!(!ledger.admits(CustodyClass::Certified, false, 1, 0));
        let mut restarted = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::sized(floor),
            stored: vec![(1, h(1), fresh), (1, h(2), reserve)],
        });
        restarted.size_for(1 << 20);
        assert_eq!(restarted.limit(), floor + current);
        assert!(restarted.admits(CustodyClass::Committed, true, current, 0));
    }

    /// A fresh body uses the capacity less the reserve; certificate-named bodies already stored
    /// use up the reserve; a certified body may fill the whole capacity.
    #[test]
    fn proposal_share_keeps_the_certified_reserve() {
        // limit 10 M: cap 9 M, reserve 6 M, fresh share 3 M.
        let mut ledger = ledger(10 * M);
        assert_eq!(ledger.cap(), 9 * M);
        assert!(ledger.admits(CustodyClass::Proposal, false, 3 * M, 0));
        assert!(!ledger.admits(CustodyClass::Proposal, false, 3 * M + 1, 0));
        ledger.store(2, h(1), 3 * M);
        assert!(!ledger.admits(CustodyClass::Proposal, false, 1, 0));
        // Two certified bodies stored: the reserve shrinks by their bytes.
        assert!(ledger.admits(CustodyClass::Proposal, false, 2 * M, 2 * M));
        assert!(!ledger.admits(CustodyClass::Proposal, false, 2 * M + 1, 2 * M));
        // Certified reserve beyond the reserve itself: the share is the whole capacity.
        assert!(ledger.admits(CustodyClass::Proposal, false, 6 * M, 7 * M));
    }

    /// The decisive reserve property (HC822): with the fresh share full, a body the lock names
    /// is still admitted, up to the capacity.
    #[test]
    fn certified_body_admitted_when_fresh_share_full() {
        let mut ledger = ledger(10 * M);
        ledger.store(2, h(1), 3 * M);
        assert!(!ledger.admits(CustodyClass::Proposal, false, M, 0));
        assert!(
            ledger.admits(CustodyClass::Certified, false, M, 0),
            "a body the lock names is admitted while the fresh share is full"
        );
        assert!(ledger.admits(CustodyClass::Certified, false, 6 * M, 0));
        assert!(!ledger.admits(CustodyClass::Certified, false, 6 * M + 1, 0));
        assert!(ledger.admits(CustodyClass::Committed, false, 6 * M, 0));
        assert!(!ledger.admits(CustodyClass::Committed, false, 6 * M + 1, 0));
    }

    /// The next applied body (HC823) may use the record kept beyond the capacity, so the node
    /// can always apply; a later committed height may not.
    #[test]
    fn next_applied_body_admitted_beyond_the_capacity() {
        let mut ledger = ledger(10 * M);
        ledger.store(3, h(1), 9 * M);
        assert!(!ledger.admits(CustodyClass::Committed, false, M, 0));
        assert!(!ledger.admits(CustodyClass::Certified, true, M, 0));
        assert!(
            ledger.admits(CustodyClass::Committed, true, M, 0),
            "the next applied body may use the record kept beyond the capacity"
        );
        assert!(!ledger.admits(CustodyClass::Committed, true, M + 1, 0));
    }

    /// Counting is idempotent per body, credits whole applied heights and seeds from the store.
    #[test]
    fn store_and_retire_keep_the_exact_total() {
        let mut ledger = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::fixed(100),
            stored: vec![(1, h(1), 10), (2, h(2), 20), (2, h(3), 5)],
        });
        assert_eq!((ledger.total(), ledger.len()), (35, 3));
        assert!(ledger.holds(2, &h(3)) && !ledger.holds(3, &h(3)));
        assert_eq!(ledger.held_bytes(&[(2, h(2)), (2, h(2)), (9, h(9))]), 20);
        ledger.retire_through(1);
        assert_eq!((ledger.total(), ledger.len()), (25, 2));
        ledger.store(4, h(4), 7);
        ledger.retire_through(3);
        assert_eq!((ledger.total(), ledger.len()), (7, 1));
        ledger.retire_through(9);
        assert!(ledger.is_empty());
        assert_eq!(ledger.total(), 0);
    }

    /// A `PrepareQC`-shaped certificate of `block` at `(height, view)` (only the driver reads it).
    fn qc(height: u64, view: u64, block: Hash32) -> Qc {
        Qc {
            kind: VoteKind::Prepare,
            instance: Hash32::ZERO,
            epoch: TEST_EPOCH.id,
            height,
            view,
            block_hash: block,
            result: Hash32::ZERO,
            signers: Bitmap::new(4),
            agg_sig: AggregateSignature([0; SIGNATURE_LEN]),
        }
    }

    /// A record of height `height` reserving a Prepare (`(view, block)`) and carrying `lock`.
    fn record(
        height: u64,
        prepare: Option<(u64, Hash32)>,
        lock: Option<(u64, Hash32)>,
    ) -> SafetyRecord {
        let key = PublicKey::new(vec![1; 32]).unwrap();
        let mut record = SafetyRecord::fresh(Hash32::ZERO, TEST_EPOCH.id, key, height, None);
        record.prepare = prepare.map(|(view, block_hash)| RecordedVote {
            view,
            block_hash,
            result: Hash32::ZERO,
        });
        record.lock = lock.map(|(view, block)| qc(height, view, block));
        record
    }

    /// Route `record` at `seq` as the kernel does.
    fn route(ledger: &mut BodyLedger, seq: u64, superseded: Option<u64>, record: &SafetyRecord) {
        ledger.record_routed(
            seq,
            superseded,
            RecordLock::of(record),
            SignedViews::of(record),
        );
    }

    /// An earlier or failed record cannot free space. A covering timeout
    /// preserves reservations beyond its view, unknown views, and all live pins.
    #[test]
    fn pressure_requires_durable_coverage_and_keeps_pins() {
        let mut ledger = ledger(16 * M);
        let peers = iroha_sumeragi::testing::FakeValidators::new(4, 1, None);
        let (old, future, unknown, high, locked, kept) = (h(1), h(2), h(3), h(4), h(5), h(6));
        for (i, (hash, view)) in [
            (old, 7),
            (future, 8),
            (unknown, UNKNOWN_VIEW),
            (high, 5),
            (locked, 4),
            (kept, 6),
        ]
        .into_iter()
        .enumerate()
        {
            ledger.store(5, hash, M);
            route(
                &mut ledger,
                i as u64 + 1,
                None,
                &record(5, Some((view, hash)), None),
            );
        }
        let mut r = record(5, None, Some((4, locked)));
        let certificate = |view| {
            peers.tc(
                &Hash32::ZERO,
                5,
                view,
                &[(0, Some(qc(5, 5, high))), (1, None), (2, None)],
            )
        };
        let keep = |_: u64, hash: &Hash32| *hash == kept;
        r.high_tc = Some(certificate(7));
        route(&mut ledger, 7, None, &r);
        assert!(ledger.durable(7, 0, keep).is_empty());
        ledger.pressure = Some((5, 7));
        r.high_tc = Some(certificate(6));
        route(&mut ledger, 8, None, &r);
        assert!(ledger.durable(8, 0, keep).is_empty());
        r.high_tc = Some(certificate(7));
        r.high_tc.as_mut().unwrap().height += 1;
        route(&mut ledger, 9, None, &r);
        assert!(ledger.durable(9, 0, keep).is_empty());
        r.high_tc = Some(certificate(7));
        route(&mut ledger, 10, None, &r);
        ledger.superseded(10);
        route(&mut ledger, 11, None, &r);
        assert!(ledger.durable(10, 0, keep).is_empty());
        assert_eq!(
            ledger.durable(11, 0, keep),
            vec![(5, vec![old])],
            "timeout release must retain newer and unknown reservations and all pins"
        );
        assert_eq!(ledger.total(), 5 * M);
        ledger.retire_through(5);
        assert!(ledger.pressure.is_none());
    }

    /// Repeated complete fills at the production entry limit leave the same
    /// certified reserve and reclaim space without extending the byte limit.
    #[test]
    fn repeated_full_entry_pressure_reclaims_only_covered_reservations() {
        let mut ledger = ledger(24 * M);
        let peers = iroha_sumeragi::testing::FakeValidators::new(4, 1, None);
        let slots = MAX_STORED_BODIES - RESERVE_RECORDS as usize;
        let mut seq = 0;
        ledger.pressure = Some((5, 4));
        for view in 4..7 {
            for i in 0..slots {
                let mut hash = Hash32::ZERO;
                hash.0[..8].copy_from_slice(&(i as u64).to_le_bytes());
                assert!(ledger.admits(CustodyClass::Proposal, true, 1, 0));
                ledger.store(5, hash, 1);
                seq += 1;
                route(
                    &mut ledger,
                    seq,
                    Some(seq - 1),
                    &record(5, Some((view, hash)), None),
                );
            }
            assert!(!ledger.admits(CustodyClass::Proposal, true, 1, 0));
            assert!(ledger.admits(CustodyClass::Certified, true, M, 0));
            let mut r = record(5, None, None);
            r.high_tc = Some(peers.tc(&Hash32::ZERO, 5, view, &[(0, None), (1, None), (2, None)]));
            seq += 1;
            route(&mut ledger, seq, Some(seq - 1), &r);
            assert_eq!(ledger.durable(seq, 0, |_, _| false)[0].1.len(), slots);
            assert!(ledger.is_empty());
            assert_eq!(ledger.limit(), 24 * M);
        }
    }

    /// The lock-superseded release (§7.4 body durability) spares the lock and TC blocks and kept
    /// bodies; a signed body goes only under a lock above its signed views; an unsigned one goes.
    #[test]
    fn releasable_needs_a_lock_above_every_signed_view() {
        let (x, y, z) = (h(1), h(2), h(3));
        let lock = Some((5, y));
        assert!(releasable(lock, None, false, Some(4), &x));
        assert!(
            !releasable(lock, None, false, Some(5), &x),
            "signed at the lock view"
        );
        assert!(
            !releasable(lock, None, false, Some(4), &y),
            "the lock's block"
        );
        assert!(
            !releasable(lock, Some(x), false, Some(4), &x),
            "the TC block"
        );
        assert!(
            !releasable(lock, None, true, Some(4), &x),
            "kept by the core"
        );
        assert!(
            !releasable(None, None, false, Some(0), &x),
            "signed, no lock"
        );
        assert!(releasable(None, None, false, None, &z), "never signed");
        assert!(
            !releasable(lock, None, false, Some(UNKNOWN_VIEW), &x),
            "unknown views"
        );
    }

    /// HC825: a body signed below the lock and again at or above it (a re-proposal) is kept;
    /// only its maximum signed view counts.
    #[test]
    fn release_keeps_bodies_signed_above_the_lock() {
        let (x, y, w) = (h(1), h(2), h(4));
        let mut ledger = ledger(u64::MAX);
        for hash in [x, y, w] {
            ledger.store(5, hash, 10);
        }
        route(&mut ledger, 1, None, &record(5, Some((1, x)), None));
        route(&mut ledger, 2, Some(1), &record(5, Some((1, w)), None));
        route(
            &mut ledger,
            3,
            Some(2),
            &record(5, Some((3, x)), Some((2, y))),
        );
        let released = ledger.durable(3, 0, |_, _| false);
        assert_eq!(
            released,
            vec![(5, vec![w])],
            "a body signed at or above the lock's view is kept"
        );
        assert!(ledger.holds(5, &x) && ledger.holds(5, &y) && !ledger.holds(5, &w));
        assert_eq!((ledger.total(), ledger.released()), (20, 1));
    }

    /// A body this node never signed goes at the next durable record of its height, even
    /// without a lock; kept bodies, other heights and applied heights are untouched.
    #[test]
    fn unsigned_stale_bodies_released() {
        let (x, y, z) = (h(1), h(2), h(3));
        let mut ledger = ledger(u64::MAX);
        ledger.store(5, x, 10);
        ledger.store(5, y, 10);
        ledger.store(6, z, 10);
        let mut proposal = record(5, None, None);
        proposal.proposal = Some(RecordedProposal {
            view: 0,
            block_hash: y,
            exclusion: None,
            justify: None,
        });
        route(&mut ledger, 7, None, &proposal);
        assert!(
            ledger.durable(6, 0, |_, _| false).is_empty(),
            "not durable yet"
        );
        assert_eq!(ledger.awaited_locks(), 1);
        assert_eq!(ledger.durable(7, 0, |_, _| false), vec![(5, vec![x])]);
        assert!(ledger.holds(5, &y) && ledger.holds(6, &z));
        // A kept body stays; an applied height decides nothing.
        ledger.store(5, x, 10);
        route(&mut ledger, 8, None, &record(5, None, None));
        assert!(ledger.durable(8, 0, |_, hash| *hash == x).is_empty());
        route(&mut ledger, 9, None, &record(6, None, None));
        assert!(ledger.durable(9, 6, |_, _| false).is_empty());
        assert_eq!(ledger.awaited_locks(), 0);
    }

    /// A superseded record is never written: it decides nothing, and its replacement does.
    /// Bodies the store held at start count as signed at an unknown view and stay.
    #[test]
    fn superseded_records_and_restarted_bodies_release_nothing() {
        let (x, y) = (h(1), h(2));
        let mut ledger = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::fixed(u64::MAX),
            stored: vec![(5, x, 10)],
        });
        ledger.store(5, y, 10);
        route(&mut ledger, 1, None, &record(5, None, Some((9, h(7)))));
        route(
            &mut ledger,
            2,
            Some(1),
            &record(5, Some((10, y)), Some((9, h(7)))),
        );
        assert!(ledger.durable(1, 0, |_, _| false).is_empty(), "superseded");
        assert!(
            ledger.durable(2, 0, |_, _| false).is_empty(),
            "y signed above the lock"
        );
        route(&mut ledger, 3, None, &record(5, None, Some((11, h(7)))));
        ledger.superseded(3);
        assert!(
            ledger.durable(3, 0, |_, _| false).is_empty(),
            "failed and superseded"
        );
        route(&mut ledger, 4, None, &record(5, None, Some((11, h(7)))));
        assert_eq!(ledger.durable(4, 0, |_, _| false), vec![(5, vec![y])]);
        assert!(
            ledger.holds(5, &x),
            "a restarted node keeps what it may have signed"
        );
    }

    /// A restored Commit may already have routed a record before the
    /// inventory is attached. Its failed reservations must still be fenced.
    #[test]
    fn attach_preserves_startup_barriers_and_failed_reservations() {
        let mut ledger = BodyLedger::default();
        let (old, reserved, active, other) = (h(1), h(2), h(3), h(4));
        let record = record(5, Some((9, reserved)), Some((8, active)));
        route(&mut ledger, 17, None, &record);
        ledger.attach(
            BodyCustody {
                capacity: BodyCapacity::fixed(1000),
                stored: vec![(5, old, 10), (5, reserved, 10), (6, other, 10)],
            },
            Some((5, 9)),
        );
        assert_eq!(
            ledger.awaited_locks(),
            1,
            "attachment must preserve queued record sequences"
        );
        assert!(ledger.durable(16, 0, |_, _| false).is_empty());
        assert!(ledger.durable(17, 0, |_, _| false).is_empty());
        let mut next = record;
        next.lock = Some(qc(5, 10, active));
        route(&mut ledger, 18, None, &next);
        assert_eq!(
            ledger.durable(18, 0, |_, _| false),
            vec![(5, vec![old, reserved])],
            "a strictly higher durable lock clears the verified restart ceiling"
        );
        assert_eq!(ledger.total(), 10);
        assert!(ledger.holds(6, &other));
        ledger.store(5, old, 10);
        next.lock = Some(qc(5, 9, active));
        route(&mut ledger, 19, None, &next);
        assert!(ledger.durable(19, 0, |_, _| false).is_empty());
    }

    /// A single stalled height can release arbitrarily many signed candidates. A later
    /// acquisition must respect their forgotten views without keeping one entry per hash.
    #[test]
    fn signed_history_stays_bounded_and_protects_reacquired_bodies() {
        let (kept, lock) = (h(1), h(2));
        let mut ledger = ledger(u64::MAX);
        let mut reacquired = Hash32::ZERO;
        ledger.store(5, kept, 10);
        route(&mut ledger, 1, None, &record(5, Some((1, kept)), None));
        for view in 2_u64..=512 {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&view.to_le_bytes());
            let hash = Hash32(bytes);
            ledger.store(5, hash, 10);
            route(
                &mut ledger,
                view,
                None,
                &record(5, Some((view, hash)), Some((view + 1, lock))),
            );
            assert_eq!(
                ledger.durable(view, 0, |_, bh| *bh == kept),
                vec![(5, vec![hash])]
            );
            assert!(
                ledger.signed.len() <= ledger.len(),
                "released hashes must leave individual history"
            );
            reacquired = hash;
        }

        ledger.store(5, reacquired, 10);
        route(&mut ledger, 513, None, &record(5, None, Some((512, lock))));
        assert_eq!(
            ledger.durable(513, 0, |_, _| false),
            vec![(5, vec![kept])],
            "the stale lock spares the reacquired body and releases the original low-view body"
        );

        let missing = h(3);
        route(
            &mut ledger,
            514,
            None,
            &record(5, Some((520, missing)), Some((513, lock))),
        );
        ledger.store(5, missing, 10);
        assert_eq!(
            ledger.durable(514, 0, |_, _| false),
            vec![(5, vec![reacquired])],
            "reservations for an absent hash protect it when its body arrives"
        );
        route(&mut ledger, 515, None, &record(5, None, Some((521, lock))));
        assert_eq!(
            ledger.durable(515, 0, |_, _| false),
            vec![(5, vec![missing])]
        );
        ledger.retire_through(5);
        assert!(ledger.signed.is_empty());
        // Inspecting the retired height in isolation must start with no historical charge.
        ledger.store(5, kept, 10);
        route(&mut ledger, 516, None, &record(5, None, None));
        assert_eq!(ledger.durable(516, 0, |_, _| false), vec![(5, vec![kept])]);
    }

    /// HC1003: tiny signed proposals cannot consume the six slots needed to receive
    /// certificate-named bodies. Restart restores the exact count even without provenance.
    #[test]
    fn fresh_entries_leave_certified_slots_across_restart() {
        let mut ledger = ledger(u64::MAX);
        let fresh = MAX_STORED_BODIES - usize::try_from(RESERVE_RECORDS).unwrap();
        for i in 0..fresh {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&u64::try_from(i).unwrap().to_le_bytes());
            assert!(ledger.admits(CustodyClass::Proposal, false, 1, 0));
            ledger.store(2, Hash32(bytes), 1);
        }
        let mut restarted = BodyLedger::new(BodyCustody {
            capacity: BodyCapacity::fixed(u64::MAX),
            stored: ledger
                .entries
                .iter()
                .map(|(&(height, hash), &len)| (height, hash, len))
                .collect(),
        });
        restarted.record = M;
        for state in [&mut ledger, &mut restarted] {
            assert!(
                !state.admits(CustodyClass::Proposal, false, 1, 0),
                "tiny fresh proposals must leave six certified entries"
            );
            for i in 0..RESERVE_RECORDS {
                assert!(state.admits(CustodyClass::Certified, false, M, i * M));
                state.store(3, h(u8::try_from(i).unwrap()), M);
            }
            assert_eq!(state.len(), MAX_STORED_BODIES);
            assert!(!state.admits(CustodyClass::Certified, false, 1, 0));
            assert!(state.admits(CustodyClass::Committed, true, M, 0));
            state.retire_through(2);
            assert!(state.admits(CustodyClass::Proposal, false, M, 0));
        }
    }

    /// Tiny bodies cannot grow the ledger without bound; the next applied body is exempt.
    #[test]
    fn stored_body_count_is_bounded() {
        let mut ledger = ledger(u64::MAX);
        for i in 0..MAX_STORED_BODIES {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&u64::try_from(i).unwrap().to_le_bytes());
            ledger.store(2, Hash32(bytes), 1);
        }
        assert!(!ledger.admits(CustodyClass::Proposal, false, 1, 0));
        assert!(!ledger.admits(CustodyClass::Certified, false, 1, 0));
        assert!(ledger.admits(CustodyClass::Committed, true, 1, 0));
    }
}
