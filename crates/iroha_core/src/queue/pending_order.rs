//! Admission-ordered index of queue-resident inputs.
//!
//! Every resident input owns exactly one entry keyed by its non-reusable admission incarnation:
//! a FIFO position, an optional expiry deadline and the digest of its exact canonical entrypoint
//! frame. Removal is by key, so retiring committed, expired or cleared inputs costs `O(log n)`
//! per removed input and never rescans unrelated queued work. Memory is bounded by the number of
//! resident inputs; no stale entry survives a removal.

use core::{num::NonZeroU64, time::Duration};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use iroha_crypto::Hash;

use super::{EntrypointHash, ResidentPartition};

/// One queue-resident input in admission order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PendingOrderEntry {
    /// Canonical entrypoint identity of the resident input.
    pub(super) hash: EntrypointHash,
    /// Canonical admission timestamp in milliseconds, used for queue-residence age.
    pub(super) enqueued_at_ms: u64,
    /// First instant at which the input is expired; `None` when it never expires by TTL.
    pub(super) expires_at: Option<Duration>,
    /// Digest of the exact canonical entrypoint frame the queue retains and gossips.
    pub(super) frame: Hash,
    /// The budget the input counts against: the ordinary queue's or the ballot partition's.
    pub(super) partition: ResidentPartition,
    /// Application ballots have a separate proposal cursor within the ballot partition.
    pub(super) application: bool,
    /// The immutable signed input is exactly one ordinary asset transfer. Such an input
    /// cannot require whole-window lookahead or a Queue exemption budget.
    pub(super) plain_transfer: bool,
    /// Links in one gossip list. They are present only while this admission is scheduled.
    pub(super) gossip: GossipLinks,
}

/// The gossip list that holds a scheduled admission.
///
/// A fresh admission has never been offered to a peer. The gossiper forwards it as soon as
/// its admission wake fires, within a short coalescing bound. Every other scheduled position
/// (a resend released by the periodic tick, an unroutable input waiting for its route, an
/// external retry) is due on the periodic tick, which keeps resend pacing timer-driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GossipList {
    /// Admitted and not yet offered to any peer.
    Fresh,
    /// Offered before, or waiting for a route: sent on the periodic tick.
    Due,
}

impl GossipList {
    /// Window order: fresh admissions are offered before due resends.
    pub(super) const ALL: [Self; 2] = [Self::Fresh, Self::Due];

    const fn index(self) -> usize {
        match self {
            Self::Fresh => 0,
            Self::Due => 1,
        }
    }
}

/// Two admission identities and their list, stored inline so retries never allocate or copy
/// a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct GossipLinks {
    previous: Option<NonZeroU64>,
    next: Option<NonZeroU64>,
    /// The list holding this position; `None` while unscheduled.
    list: Option<GossipList>,
}

/// One intrusive FIFO of scheduled gossip positions.
#[derive(Debug, Default)]
struct GossipFifo {
    front: Option<NonZeroU64>,
    back: Option<NonZeroU64>,
    len: usize,
}

/// FIFO keyed by admission incarnation, with a deadline-ordered expiry set and frame digests.
///
/// The owning queue changes membership under its admission/removal fence. Readers, advisory
/// cursors and gossip scheduling use the index mutex without changing membership.
#[derive(Debug, Default)]
pub(super) struct PendingOrderIndex {
    /// Incarnations increase with admission order, so key order is FIFO order.
    fifo: BTreeMap<u64, PendingOrderEntry>,
    /// Disjoint ranges over that same FIFO. One integer per resident lets proposal
    /// selection and queue pressure reads skip the other partition's prefix.
    ordinary: BTreeSet<u64>,
    ballots: BTreeSet<u64>,
    applications: BTreeSet<u64>,
    application_from: Option<u64>,
    /// Continuation past stale or not-yet-open ballots, independent of ordinary churn.
    ballot_from: Option<u64>,
    /// `(deadline, incarnation)` of every entry with a finite expiry deadline.
    expiry: BTreeSet<(Duration, u64)>,
    /// Canonical frame digest of every entry, mapped to its incarnation.
    frames: BTreeMap<Hash, u64>,
    /// First-scheduled order of each [`GossipList`], indexed by [`GossipList::index`]. The
    /// due list keeps the gossiper's deferrals before its resends.
    gossip: [GossipFifo; 2],
    /// Advisory local sampling position of the next ordinary or shared FIFO window.
    scan_from: Option<u64>,
}

impl PendingOrderIndex {
    /// Record one admitted input under its fresh incarnation.
    ///
    /// Returns `false` and changes nothing when the incarnation or the exact frame is already
    /// indexed; the queue treats that as an admission invariant failure.
    pub(super) fn insert(&mut self, incarnation: u64, entry: PendingOrderEntry) -> bool {
        // Check both identities before changing any index and reuse both search paths.
        let Entry::Vacant(position) = self.fifo.entry(incarnation) else {
            return false;
        };
        let Entry::Vacant(frame) = self.frames.entry(entry.frame) else {
            return false;
        };
        if let Some(deadline) = entry.expires_at {
            self.expiry.insert((deadline, incarnation));
        }
        match entry.partition {
            ResidentPartition::Ordinary => self.ordinary.insert(incarnation),
            ResidentPartition::Ballot if entry.application => self.applications.insert(incarnation),
            ResidentPartition::Ballot => self.ballots.insert(incarnation),
        };
        frame.insert(incarnation);
        position.insert(entry);
        true
    }

    /// Remove the admission from both the common FIFO and its own proposal partition.
    pub(super) fn remove(&mut self, incarnation: u64) -> Option<PendingOrderEntry> {
        let mut entry = self.fifo.remove(&incarnation)?;
        let links = std::mem::take(&mut entry.gossip);
        if !cfg!(all(test, sumeragi_core_mutation = "HC896")) {
            self.unlink_gossip(incarnation, links);
        }
        if let Some(deadline) = entry.expires_at {
            self.expiry.remove(&(deadline, incarnation));
        }
        if self.frames.get(&entry.frame) == Some(&incarnation) {
            self.frames.remove(&entry.frame);
        }
        match entry.partition {
            ResidentPartition::Ordinary => {
                self.ordinary.remove(&incarnation);
                if self.ballot_len() == 0 || self.ordinary.is_empty() {
                    self.scan_from = None;
                }
            }
            ResidentPartition::Ballot if entry.application => {
                self.applications.remove(&incarnation);
                if self.applications.is_empty() {
                    self.application_from = None;
                }
            }
            ResidentPartition::Ballot => {
                self.ballots.remove(&incarnation);
                if self.ballots.is_empty() {
                    self.ballot_from = None;
                }
            }
        }
        Some(entry)
    }

    /// A retry keeps the first position. A late notification cannot revive an old admission.
    /// Every retry is due on the periodic tick.
    pub(super) fn schedule_gossip(&mut self, incarnation: u64) {
        self.schedule_in(incarnation, GossipList::Due);
    }

    /// Schedule a new admission for its first offer by the gossiper's forward pass.
    /// An admission already scheduled keeps its first position and list.
    pub(super) fn schedule_fresh_gossip(&mut self, incarnation: u64) {
        self.schedule_in(incarnation, GossipList::Fresh);
    }

    fn schedule_in(&mut self, incarnation: u64, list: GossipList) {
        let Some(id) = NonZeroU64::new(incarnation) else {
            return;
        };
        let Some(entry) = self.fifo.get_mut(&incarnation) else {
            return;
        };
        if entry.gossip.list.is_some() {
            return;
        }
        let fifo = &mut self.gossip[list.index()];
        entry.gossip = GossipLinks {
            previous: fifo.back,
            next: None,
            list: Some(list),
        };
        if let Some(tail) = fifo.back {
            self.fifo
                .get_mut(&tail.get())
                .expect("resident gossip tail")
                .gossip
                .next = Some(id);
        } else {
            fifo.front = Some(id);
        }
        fifo.back = Some(id);
        fifo.len += 1;
    }

    /// Splice out one position on send, removal or expiry under the original index lock.
    fn unlink_gossip(&mut self, incarnation: u64, links: GossipLinks) {
        let Some(list) = links.list else {
            return; // Already popped, or retired before notification.
        };
        if let Some(previous) = links.previous {
            self.fifo
                .get_mut(&previous.get())
                .expect("resident gossip predecessor")
                .gossip
                .next = links.next;
        } else {
            debug_assert_eq!(
                self.gossip[list.index()].front.map(NonZeroU64::get),
                Some(incarnation),
                "an unlinked head is its list's front"
            );
            self.gossip[list.index()].front = links.next;
        }
        if let Some(next) = links.next {
            self.fifo
                .get_mut(&next.get())
                .expect("resident gossip successor")
                .gossip
                .previous = links.previous;
        } else {
            self.gossip[list.index()].back = links.previous;
        }
        self.gossip[list.index()].len -= 1;
    }

    /// Number of distinct admissions scheduled for gossip, fresh or due.
    pub(super) fn gossip_len(&self) -> usize {
        self.gossip.iter().map(|fifo| fifo.len).sum()
    }

    /// Number of admissions still waiting for their first offer.
    pub(super) fn fresh_gossip_len(&self) -> usize {
        self.gossip[GossipList::Fresh.index()].len
    }

    /// Freeze one bounded prefix of every list, fresh positions first. Leave unclaimed
    /// positions in place if the batch fills early.
    #[cfg(test)]
    pub(super) fn gossip_window<'a>(&self, slots: &'a mut [u64]) -> &'a [u64] {
        self.gossip_window_of(&GossipList::ALL, slots)
    }

    /// Freeze one bounded prefix of `lists`, in that order.
    pub(super) fn gossip_window_of<'a>(
        &self,
        lists: &[GossipList],
        slots: &'a mut [u64],
    ) -> &'a [u64] {
        let mut used = 0;
        for list in lists {
            let mut next = self.gossip[list.index()].front;
            while used < slots.len() {
                let Some(id) = next else {
                    break;
                };
                slots[used] = id.get();
                used += 1;
                next = self.fifo[&id.get()].gossip.next;
            }
        }
        &slots[..used]
    }

    /// Claim only a sampled list head. A retirement or competing poll may have advanced it.
    pub(super) fn pop_gossip(&mut self, expected: u64) -> Option<EntrypointHash> {
        let heads = GossipList::ALL.map(|list| self.gossip[list.index()].front);
        let incarnation = match NonZeroU64::new(expected).filter(|id| heads.contains(&Some(*id))) {
            Some(head) => head.get(),
            None if cfg!(all(test, sumeragi_core_mutation = "HC997")) => {
                heads.into_iter().flatten().next()?.get()
            }
            None => return None,
        };
        let entry = self
            .fifo
            .get_mut(&incarnation)
            .expect("resident gossip head");
        let hash = entry.hash;
        let links = std::mem::take(&mut entry.gossip);
        self.unlink_gossip(incarnation, links);
        Some(hash)
    }

    /// Number of resident inputs.
    pub(super) fn len(&self) -> usize {
        self.fifo.len()
    }

    /// Count only published ballot admissions, excluding unfinished claims and retired readers.
    pub(super) fn ballot_len(&self) -> usize {
        self.ballots.len() + self.applications.len()
    }

    /// Whether no input is resident.
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.fifo.is_empty()
    }

    /// Oldest ordinary admission for age pressure, skipping any leading ballots.
    pub(super) fn ordinary_front(&self) -> Option<&PendingOrderEntry> {
        if self.ballot_len() == 0 {
            return self.fifo.first_key_value().map(|(_, entry)| entry);
        }
        self.fifo.get(self.ordinary.first()?)
    }

    /// Whether a resident input retains exactly this canonical frame digest.
    pub(super) fn holds_frame(&self, frame: &Hash) -> bool {
        self.frames.contains_key(frame)
    }

    /// The admitted identity of the input retaining this exact canonical frame.
    pub(super) fn resident_hash_for_frame(&self, frame: &Hash) -> Option<EntrypointHash> {
        self.fifo
            .get(self.frames.get(frame)?)
            .map(|entry| entry.hash)
    }

    /// Take the next advisory window of at most `max` resident inputs. A global
    /// fill request with resident ballots samples each partition in admission
    /// order using separate cursors. Removed incarnations advance naturally to
    /// their successors, even when removals happen between every pair of scans.
    ///
    /// Returns the window, whether further resident inputs follow it and whether every
    /// captured entry (including the wrapped prefix) is a plain transfer. In the common
    /// FIFO path the cursor stays after the last scanned input, so later admissions
    /// are sampled before wrapping to the front. A global proposer can request enough
    /// distinct entries to fill its usable slots when the suffix alone is short.
    /// This does not move the cursor again or arm another wake for the visited prefix.
    pub(super) fn next_window(
        &mut self,
        max: usize,
        fill_slots: usize,
    ) -> (Vec<(u64, EntrypointHash)>, bool, bool) {
        // SPEC: §13.4 HC1018 — the ordinary prefix cannot consume ballot lookahead.
        if fill_slots != 0
            && self.ballot_len() != 0
            && !cfg!(all(test, sumeragi_core_mutation = "HC1018"))
        {
            let mut window = Vec::with_capacity(max.min(self.fifo.len()));
            // A ballot page takes at most half the window and one fence chunk.
            // The offer still checks eligibility and the original view's proof budget.
            // Return unused lookahead to ordinary transactions in this very scan.
            let ballot_limit = max.div_ceil(2).min(super::SELECTION_FENCE_CHUNK);
            let mut append = |ids: &BTreeSet<u64>, cursor: &mut Option<u64>, limit: usize| {
                // Capturing lookahead does not mean a block used it. Always
                // revisit the oldest half, and rotate the rest past stale or
                // differently routed inputs without letting churn reset it.
                if limit == 0 {
                    return false;
                }
                if ids.len() <= limit {
                    window.extend(ids.iter().map(|&id| (id, self.fifo[&id].hash)));
                    *cursor = None;
                    return false;
                }
                let head = limit / 2;
                let mut after_head = 0;
                for &id in ids.iter().take(head) {
                    window.push((id, self.fifo[&id].hash));
                    after_head = id.saturating_add(1);
                }
                let limit = limit - head;
                let start = cursor.take().unwrap_or_default().max(after_head);
                let mut range = ids.range(start..);
                let first = window.len();
                for &id in range.by_ref().take(limit) {
                    window.push((id, self.fifo[&id].hash));
                }
                *cursor = range.next().copied();
                let more = cursor.is_some();
                // A short suffix wraps without duplicate handles or a second wake.
                let suffix = window.len() - first;
                if suffix < limit {
                    for &id in ids.range(after_head..start).take(limit - suffix) {
                        window.push((id, self.fifo[&id].hash));
                    }
                    window[first..].rotate_left(suffix);
                }
                more
            };
            // A long poll backlog must never hide Parliament behind its prefix.
            // Reuse idle lookahead without allowing poll work to spend the
            // reserved Parliament share of the actual block.
            let parliament_limit = ballot_limit - (ballot_limit / 2).min(self.applications.len());
            let poll_limit = ballot_limit - parliament_limit.min(self.ballots.len());
            let ballot_more = append(&self.ballots, &mut self.ballot_from, parliament_limit);
            let poll_more = append(&self.applications, &mut self.application_from, poll_limit);
            let ordinary_more = append(
                &self.ordinary,
                &mut self.scan_from,
                max - ballot_limit.min(self.ballots.len() + self.applications.len()),
            );
            // SPEC: §13.4 HC1019 — offset pages must not wake each other forever.
            // Park finished partitions just past their tails until the sweep ends.
            let more = ballot_more || poll_more || ordinary_more;
            if more && !cfg!(all(test, sumeragi_core_mutation = "HC1019")) {
                for (unfinished, ids, cursor) in [
                    (ballot_more, &self.ballots, &mut self.ballot_from),
                    (poll_more, &self.applications, &mut self.application_from),
                    (ordinary_more, &self.ordinary, &mut self.scan_from),
                ] {
                    if !unfinished {
                        *cursor = ids.last().map(|id| id.saturating_add(1));
                    }
                }
            }
            return (window, more, false);
        }
        let start = self
            .scan_from
            .take()
            .filter(|first| self.fifo.range(*first..).next().is_some())
            .unwrap_or_default();
        let (mut window, next, mut transfers_only) = self.window_from(start.., max);
        self.scan_from = next.or_else(|| {
            window
                .last()
                .and_then(|(incarnation, _)| incarnation.checked_add(1))
        });
        let shortfall = max.min(fill_slots).saturating_sub(window.len());
        if shortfall > 0 && start != 0 {
            // These ranges are disjoint. Keep admission order and the original
            // single allocation, even when the whole FIFO fits in one window.
            let suffix = window.len();
            window.extend(
                self.fifo
                    .range(..start)
                    .take(shortfall)
                    .map(|(&incarnation, entry)| {
                        transfers_only &= entry.plain_transfer;
                        (incarnation, entry.hash)
                    }),
            );
            window.rotate_left(suffix);
        }
        (window, next.is_some(), transfers_only)
    }

    /// Inspect a caller's FIFO suffix without moving another builder's cursor.
    /// Removal of the first requested admission naturally advances to its successor.
    /// Classify only captured inputs, excluding the continuation key.
    pub(super) fn window_from(
        &self,
        range: impl core::ops::RangeBounds<u64>,
        max: usize,
    ) -> (Vec<(u64, EntrypointHash)>, Option<u64>, bool) {
        let mut window = Vec::with_capacity(max.min(self.fifo.len()));
        let mut next = None;
        let mut transfers_only = true;
        for (&incarnation, entry) in self.fifo.range(range) {
            if window.len() == max {
                next = Some(incarnation);
                break;
            }
            transfers_only &= entry.plain_transfer;
            window.push((incarnation, entry.hash));
        }
        (window, next, transfers_only)
    }

    /// Resident inputs whose expiry deadline is not after `now`, earliest deadline first.
    pub(super) fn expired(&self, now: Duration, max: usize) -> Vec<(u64, EntrypointHash)> {
        self.expiry
            .iter()
            .take_while(|(deadline, _)| *deadline <= now)
            .take(max)
            .filter_map(|(_, incarnation)| {
                self.fifo
                    .get(incarnation)
                    .map(|entry| (*incarnation, entry.hash))
            })
            .collect()
    }

    /// Rewrite every resident input's admission timestamp and expiry deadline in place.
    ///
    /// FIFO order is preserved; only fixtures that backdate queue residence use this.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(super) fn rebase(
        &mut self,
        mut rebase: impl FnMut(&PendingOrderEntry) -> (u64, Option<Duration>),
    ) {
        let mut expiry = BTreeSet::new();
        for (incarnation, entry) in &mut self.fifo {
            let (enqueued_at_ms, expires_at) = rebase(entry);
            entry.enqueued_at_ms = enqueued_at_ms;
            entry.expires_at = expires_at;
            if let Some(deadline) = expires_at {
                expiry.insert((deadline, *incarnation));
            }
        }
        self.expiry = expiry;
    }

    /// Number of entries tracked by the expiry set.
    #[cfg(test)]
    pub(super) fn expiry_len(&self) -> usize {
        self.expiry.len()
    }

    /// Number of tracked frame digests.
    #[cfg(test)]
    pub(super) fn frame_len(&self) -> usize {
        self.frames.len()
    }

    /// Every entry in admission order.
    #[cfg(test)]
    pub(super) fn entries(&self) -> Vec<(u64, PendingOrderEntry)> {
        self.fifo
            .iter()
            .map(|(incarnation, entry)| (*incarnation, *entry))
            .collect()
    }

    /// Whether an entry for `hash` is resident.
    #[cfg(test)]
    pub(super) fn contains_hash(&self, hash: &EntrypointHash) -> bool {
        self.fifo.values().any(|entry| entry.hash == *hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::HashOf;

    fn entry(seed: u8, expires_at_ms: Option<u64>) -> PendingOrderEntry {
        PendingOrderEntry {
            hash: HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])),
            enqueued_at_ms: u64::from(seed),
            expires_at: expires_at_ms.map(Duration::from_millis),
            frame: Hash::new([seed]),
            partition: ResidentPartition::Ordinary,
            application: false,
            plain_transfer: false,
            gossip: GossipLinks::default(),
        }
    }

    #[test]
    fn ordinary_front_advances_past_a_ballot_prefix_in_admission_order() {
        let mut index = PendingOrderIndex::default();
        assert_eq!(index.ordinary_front(), None);
        for seed in 1_u8..=128 {
            let mut ballot = entry(seed, None);
            ballot.partition = ResidentPartition::Ballot;
            assert!(index.insert(u64::from(seed), ballot));
        }
        assert_eq!(index.ordinary_front(), None);
        // Even if the clock moves backwards, the earliest admission still counts.
        let first = entry(130, None);
        let second = entry(129, None);
        assert!(index.insert(129, first));
        assert!(index.insert(130, second));
        assert_eq!(index.ordinary_front(), Some(&first));
        assert_eq!(index.remove(129), Some(first));
        assert_eq!(index.ordinary_front(), Some(&second));
        assert_eq!(index.remove(130), Some(second));
        assert_eq!(index.ordinary_front(), None);
        assert_eq!(index.ballot_len(), 128);
        assert_eq!(index.fifo.first_key_value().map(|(&id, _)| id), Some(1));
    }

    fn hashes(window: &[(u64, EntrypointHash)]) -> Vec<u64> {
        window.iter().map(|(incarnation, _)| *incarnation).collect()
    }

    #[test]
    fn global_partitions_advance_independently_through_a_saturated_prefix() {
        let mut index = PendingOrderIndex::default();
        for id in 1_u8..=9 {
            let mut row = entry(id, None);
            if id > 4 {
                row.partition = ResidentPartition::Ballot;
            }
            assert!(index.insert(u64::from(id), row));
        }
        let (window, more, plain) = index.next_window(4, 2);
        assert_eq!(
            hashes(&window),
            [5, 6, 1, 2],
            "a saturated ordinary prefix cannot hide the ballot partition"
        );
        assert!(more && !plain);
        // Releasing an ordinary input cannot hide ballots behind stale carriers.
        index.remove(1).unwrap();
        assert_eq!(hashes(&index.next_window(4, 2).0), [5, 7, 2, 3]);
        // Releasing a ballot cannot restart the ordinary scan either.
        index.remove(5).unwrap();
        let (window, more, _) = index.next_window(4, 2);
        assert_eq!(hashes(&window), [6, 8, 2, 4]);
        assert!(more);
        for id in 6..9 {
            index.remove(id).unwrap();
        }
        let (window, more, _) = index.next_window(4, 2);
        assert_eq!(hashes(&window), [9, 2, 3, 4]);
        assert!(!more);
        assert!(!index.insert(10, entry(9, None)), "duplicate frame");
        assert_eq!(index.ordinary.len() + index.ballots.len(), index.len());
        index.remove(9).unwrap();
        assert!(index.ballots.is_empty());
        assert_eq!(hashes(&index.next_window(4, 2).0), [2, 3, 4]);
    }

    #[test]
    fn full_poll_prefix_cannot_hide_parliament_and_all_three_cursors_finish() {
        let mut index = PendingOrderIndex::default();
        for id in 1_u8..=16 {
            let mut row = entry(id, None);
            if id <= 13 {
                row.partition = ResidentPartition::Ballot;
                row.application = id != 13;
            }
            assert!(index.insert(u64::from(id), row));
        }
        assert_eq!(index.ballot_len(), 13);
        let (window, more, _) = index.next_window(4, 2);
        assert_eq!(hashes(&window), [13, 1, 14, 15]);
        assert!(more);
        for id in 2..=12 {
            let (window, more, _) = index.next_window(4, 2);
            assert_eq!(&hashes(&window)[..2], &[13, id]);
            assert_eq!(more, id < 12);
        }
        index.remove(13).unwrap();
        assert_eq!(hashes(&index.next_window(4, 2).0), [1, 2, 14, 15]);
        for id in 1..=12 {
            index.remove(id).unwrap();
        }
        assert!(index.application_from.is_none());
        assert_eq!(index.ballot_len(), 0);
    }

    #[test]
    fn mixed_sweep_at_the_final_admission_does_not_restart_a_finished_page() {
        let mut index = PendingOrderIndex::default();
        for id in 1_u8..=7 {
            let mut row = entry(id, None);
            if id >= 5 {
                row.partition = ResidentPartition::Ballot;
            }
            let incarnation = if id == 7 { u64::MAX } else { u64::from(id) };
            assert!(index.insert(incarnation, row));
        }
        assert!(index.next_window(4, 2).1);
        assert!(index.next_window(4, 2).1);
        let (last, more, _) = index.next_window(4, 2);
        assert_eq!(hashes(&last), [5, u64::MAX, 1, 4]);
        assert!(!more);
    }

    #[test]
    fn mixed_retries_stop_after_both_partitions_finish_a_sweep() {
        for late in [ResidentPartition::Ballot, ResidentPartition::Ordinary] {
            let mut index = PendingOrderIndex::default();
            for id in 1_u8..=5 {
                let mut row = entry(id, None);
                if id <= 2 || (id == 3 && late == ResidentPartition::Ordinary) {
                    row.partition = ResidentPartition::Ballot;
                }
                assert!(index.insert(u64::from(id), row));
            }
            // One partition has a single page, the other has two. A late
            // admission makes both need two pages, offset by one retry.
            let (first, more, _) = index.next_window(4, 2);
            assert!(more);
            assert_eq!(first.len(), 4);
            let mut row = entry(6, None);
            row.partition = late;
            assert!(index.insert(6, row));
            let (last, more, _) = index.next_window(4, 2);
            assert!(
                !more,
                "offset partition cursors must not rearm each other forever"
            );
            let expected = match late {
                ResidentPartition::Ballot => [1, 6, 3, 5],
                ResidentPartition::Ordinary => [1, 3, 4, 6],
            };
            assert_eq!(hashes(&last), expected);
            let (again, more, _) = index.next_window(4, 2);
            assert_eq!(hashes(&again), hashes(&first));
            assert!(more);
            assert!(!index.next_window(4, 2).1);
        }
    }

    #[test]
    fn mixed_retries_keep_the_fifo_head_and_scan_past_churning_ballots() {
        let mut index = PendingOrderIndex::default();
        for id in 1_u64..=900 {
            let mut row = entry(0, None);
            row.frame = Hash::new(id.to_le_bytes());
            row.hash = HashOf::from_untyped_unchecked(row.frame);
            if id <= 514 {
                row.partition = ResidentPartition::Ballot;
            }
            assert!(index.insert(id, row));
        }
        // Two packed slots can leave most of a 512-row lookahead untouched.
        // The oldest admissions stay first. Even with a ballot released
        // on every retry, the other half can reach past two stale pages.
        for (released, first, last) in [(514, 129, 256), (513, 257, 384), (385, 129, 512)] {
            index.remove(released).unwrap();
            let (window, _, _) = index.next_window(512, 2);
            let ids = hashes(&window);
            assert_eq!(ids.len(), 512);
            assert_eq!(&ids[..2], &[1, 2]);
            assert_eq!((ids[128], ids[255]), (first, last));
            assert_eq!(&ids[256..258], &[515, 516]);
            assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        }
    }

    #[test]
    fn gossip_fifo_retains_one_position_per_live_admission() {
        let mut index = PendingOrderIndex::default();
        for seed in 1_u8..=4 {
            let id = u64::from(seed);
            assert!(index.insert(id, entry(seed, None)));
            index.schedule_gossip(id);
        }
        for id in [1, 3, 4] {
            index.schedule_gossip(id);
        }
        assert_eq!(index.gossip_len(), 4);
        assert_eq!(index.remove(2), Some(entry(2, None)));
        assert_eq!(
            index.gossip_len(),
            3,
            "retirement must release the original gossip position before the next poll"
        );
        assert_eq!(index.remove(4), Some(entry(4, None)));
        assert_eq!(index.pop_gossip(1), Some(entry(1, None).hash));
        assert_eq!(index.pop_gossip(3), Some(entry(3, None).hash));
        assert_eq!(index.pop_gossip(4), None);
        // The frame cap deferred 3 before the gossiper offered 1 for resend.
        for id in [3, 1, 3] {
            index.schedule_gossip(id);
        }
        assert_eq!(index.pop_gossip(3), Some(entry(3, None).hash));
        assert_eq!(index.remove(1), Some(entry(1, None)));
        assert_eq!(index.remove(3), Some(entry(3, None)));
        assert!(index.insert(5, entry(1, None)));
        index.schedule_gossip(1);
        assert_eq!(
            index.gossip_len(),
            0,
            "late publication cannot bind readmission"
        );
        index.schedule_gossip(5);
        assert_eq!(index.pop_gossip(5), Some(entry(1, None).hash));
        assert_eq!(index.gossip_len(), 0);
    }

    #[test]
    fn gossip_retry_cannot_replace_another_position_in_the_same_poll() {
        let mut index = PendingOrderIndex::default();
        for seed in 1_u8..=2 {
            let id = u64::from(seed);
            assert!(index.insert(id, entry(seed, None)));
            index.schedule_gossip(id);
        }
        assert!(index.gossip_window(&mut []).is_empty());
        assert_eq!(index.gossip_window(&mut [0]), &[1]);
        let mut slots = [0; 3];
        let poll = index.gossip_window(&mut slots);
        assert_eq!(poll, &[1, 2]);
        assert_eq!(index.pop_gossip(poll[0]), Some(entry(1, None).hash));
        index.schedule_gossip(1);
        assert!(index.remove(2).is_some());
        assert_eq!(
            index.pop_gossip(poll[1]),
            None,
            "a resend cannot occupy another admission's retired position"
        );
        assert_eq!(index.gossip_window(&mut slots), &[1]);
        assert_eq!(index.pop_gossip(1), Some(entry(1, None).hash));
    }

    #[test]
    fn fresh_admissions_keep_their_own_list_ahead_of_due_resends() {
        let mut index = PendingOrderIndex::default();
        for seed in 1_u8..=5 {
            let mut row = entry(seed, None);
            if matches!(seed, 3 | 4) {
                row.partition = ResidentPartition::Ballot;
            }
            assert!(index.insert(u64::from(seed), row));
        }
        index.schedule_gossip(1);
        index.schedule_fresh_gossip(2);
        index.schedule_fresh_gossip(3);
        index.schedule_gossip(4);
        index.schedule_fresh_gossip(5);
        // The first position wins in either direction: a late admission notification
        // cannot pull a due resend forward, and a retry cannot delay a fresh admission.
        index.schedule_fresh_gossip(1);
        index.schedule_gossip(2);
        // Proposal scans partition by ballot status. Gossip orders both kinds by first offer.
        assert_eq!(hashes(&index.next_window(2, 2).0), [3, 1]);
        assert_eq!((index.gossip_len(), index.fresh_gossip_len()), (5, 3));
        let mut slots = [0; 6];
        assert_eq!(index.gossip_window(&mut slots), &[2, 3, 5, 1, 4]);
        assert_eq!(
            index.gossip_window_of(&[GossipList::Fresh], &mut slots),
            &[2, 3, 5],
            "the forward pass samples fresh admissions only"
        );
        assert_eq!(
            index.gossip_window_of(&[GossipList::Due], &mut slots),
            &[1, 4]
        );
        assert_eq!(index.gossip_window(&mut [0; 4]), &[2, 3, 5, 1]);
        // Each list hands out only its own head.
        assert_eq!(index.pop_gossip(3), None);
        assert_eq!(index.pop_gossip(4), None);
        assert_eq!(index.pop_gossip(1), Some(entry(1, None).hash));
        assert_eq!(index.pop_gossip(2), Some(entry(2, None).hash));
        // A forwarded admission returns as a due resend, never as fresh work.
        index.schedule_gossip(2);
        assert_eq!(index.remove(5), Some(entry(5, None)));
        assert_eq!(hashes(&index.next_window(2, 2).0), [4, 2]);
        assert_eq!((index.gossip_len(), index.fresh_gossip_len()), (3, 1));
        assert_eq!(index.gossip_window(&mut slots), &[3, 4, 2]);
        assert_eq!(
            index.gossip_window_of(&[GossipList::Fresh], &mut slots),
            &[3]
        );
        assert_eq!(index.pop_gossip(3), Some(entry(3, None).hash));
        assert_eq!(index.fresh_gossip_len(), 0);
        assert!(
            index
                .gossip_window_of(&[GossipList::Fresh], &mut slots)
                .is_empty()
        );
        assert_eq!(index.gossip_window(&mut slots), &[4, 2]);
    }

    #[test]
    fn a_saturated_gossip_prefix_yields_to_the_next_window() {
        let mut index = PendingOrderIndex::default();
        for seed in 1_u8..=5 {
            let id = u64::from(seed);
            assert!(index.insert(id, entry(seed, None)));
            index.schedule_gossip(id);
        }
        let mut slots = [0; 2];
        for prefix in [[1, 2], [3, 4]] {
            let window = index.gossip_window(&mut slots);
            assert_eq!(window, prefix);
            for &id in window {
                assert!(index.pop_gossip(id).is_some());
                index.schedule_gossip(id);
            }
        }
        assert_eq!(index.gossip_window(&mut slots), &[5, 1]);
        assert_eq!(index.pop_gossip(5), Some(entry(5, None).hash));
        assert_eq!(index.gossip_len(), 4);
    }

    #[test]
    fn gossip_removal_permutations_preserve_the_remaining_send_order() {
        // Every subset of a short FIFO, including adjacent removals, the two
        // endpoints and the last resident, followed by a retry of every survivor.
        for removed in 0_u32..64 {
            let mut index = PendingOrderIndex::default();
            let order = [5_u8, 2, 4, 1, 6, 3];
            for seed in 1_u8..=6 {
                assert!(index.insert(u64::from(seed), entry(seed, None)));
            }
            for seed in order {
                index.schedule_gossip(u64::from(seed));
            }
            let retired = |seed: u8| removed & (1 << (seed - 1)) != 0;
            for seed in 1_u8..=6 {
                if retired(seed) {
                    assert_eq!(index.remove(u64::from(seed)), Some(entry(seed, None)));
                }
                index.schedule_gossip(u64::from(seed));
            }
            assert_eq!(index.gossip_len(), index.len());
            for seed in order.into_iter().filter(|seed| !retired(*seed)) {
                assert_eq!(
                    index.pop_gossip(u64::from(seed)),
                    Some(entry(seed, None).hash)
                );
            }
            assert_eq!(index.pop_gossip(1), None);
            assert_eq!(index.gossip_len(), 0);
        }
    }

    #[test]
    fn insert_rejects_reused_incarnation_and_frame_without_mutation() {
        let mut index = PendingOrderIndex::default();
        let original = entry(1, Some(10));
        assert!(index.insert(1, original));
        let mut ballot = entry(2, Some(20));
        ballot.partition = ResidentPartition::Ballot;
        assert!(!index.insert(1, ballot), "incarnations are unique");
        ballot.frame = original.frame;
        assert!(!index.insert(2, ballot), "one resident owner per frame");
        assert_eq!(index.entries(), [(1, original)]);
        assert_eq!(
            index.expiry,
            BTreeSet::from([(Duration::from_millis(10), 1)])
        );
        assert_eq!(index.frames, BTreeMap::from([(original.frame, 1)]));
        assert_eq!(index.ordinary, BTreeSet::from([1]));
        assert!(index.ballots.is_empty());
    }

    #[test]
    fn removal_by_key_clears_fifo_expiry_and_frame_without_touching_other_entries() {
        let mut index = PendingOrderIndex::default();
        for seed in 1..=4 {
            assert!(index.insert(u64::from(seed), entry(seed, Some(u64::from(seed) * 10))));
        }
        assert!(index.insert(5, entry(5, None)));
        assert_eq!(index.remove(2), Some(entry(2, Some(20))));
        assert_eq!(index.remove(2), None, "removal is idempotent");
        assert_eq!(index.remove(5), Some(entry(5, None)));
        assert_eq!(
            index
                .entries()
                .into_iter()
                .map(|(incarnation, _)| incarnation)
                .collect::<Vec<_>>(),
            vec![1, 3, 4]
        );
        assert_eq!(index.expiry_len(), 3);
        assert_eq!(index.frame_len(), 3);
        assert!(!index.holds_frame(&Hash::new([2])));
        assert_eq!(index.ordinary_front(), Some(&entry(1, Some(10))));
        assert_eq!(
            index.remove(1).map(|removed| removed.hash),
            Some(entry(1, None).hash)
        );
        assert_eq!(
            index.ordinary_front().map(|front| front.enqueued_at_ms),
            Some(3)
        );
        for incarnation in [3, 4] {
            assert!(index.remove(incarnation).is_some());
        }
        assert!(index.is_empty());
        assert_eq!((index.expiry_len(), index.frame_len()), (0, 0));
    }

    #[test]
    fn independent_scans_keep_their_position_through_competing_reads_and_removal() {
        let mut index = PendingOrderIndex::default();
        for seed in 1..=5 {
            let mut row = entry(seed, None);
            row.plain_transfer = seed != 3;
            assert!(index.insert(u64::from(seed), row));
            index.schedule_gossip(u64::from(seed));
        }
        // Admission 3 is outside both first pages. Its shape only matters to
        // the following global page, which captures it before its removal.
        let (global, more, plain) = index.next_window(2, 0);
        assert_eq!((hashes(&global), more, plain), (vec![1, 2], true, true));
        let (first, next, plain) = index.window_from(0..=5, 2);
        assert_eq!((hashes(&first), next, plain), (vec![1, 2], Some(3), true));
        let (global, more, plain) = index.next_window(2, 0);
        assert_eq!((hashes(&global), more, plain), (vec![3, 4], true, false));
        assert!(index.remove(3).is_some());
        assert!(index.insert(6, entry(6, None)));
        index.schedule_gossip(6);
        let (rest, next, plain) = index.window_from(next.unwrap()..=5, 2);
        assert_eq!((hashes(&rest), next, plain), (vec![4, 5], None, true));
        assert_eq!(hashes(&index.next_window(2, 0).0), [1, 2]);
        assert_eq!(index.gossip_window(&mut [0; 6]), &[1, 2, 4, 5, 6]);
    }

    #[test]
    fn windows_follow_admission_order_wrap_at_the_end_and_restart_after_removal() {
        let mut index = PendingOrderIndex::default();
        for seed in 1..=5 {
            assert!(index.insert(u64::from(seed), entry(seed, None)));
        }
        let (first, more, _) = index.next_window(2, 0);
        assert_eq!((hashes(&first), more), (vec![1, 2], true));
        let (second, more, _) = index.next_window(2, 0);
        assert_eq!((hashes(&second), more), (vec![3, 4], true));
        let (third, more, _) = index.next_window(2, 0);
        assert_eq!((hashes(&third), more), (vec![5], false));
        let (wrapped, more, _) = index.next_window(2, 0);
        assert_eq!(
            (hashes(&wrapped), more),
            (vec![1, 2], true),
            "an exhausted window restarts at the FIFO front"
        );
        assert!(index.remove(1).is_some());
        let (restarted, more, _) = index.next_window(2, 0);
        assert_eq!(
            (hashes(&restarted), more),
            (vec![2, 3], true),
            "removal restarts sampling at the oldest resident input"
        );
        let (all, more, _) = index.next_window(usize::MAX, 0);
        assert_eq!((hashes(&all), more), (vec![4, 5], false));
        assert_eq!(index.next_window(usize::MAX, 0).0.len(), 4);
    }

    #[test]
    fn a_window_that_reached_the_end_continues_with_inputs_admitted_after_it() {
        let mut index = PendingOrderIndex::default();
        assert!(index.insert(1, entry(1, None)));
        let (first, more, _) = index.next_window(8, 0);
        assert_eq!((hashes(&first), more), (vec![1], false));
        assert!(index.insert(2, entry(2, None)));
        let (suffix, more, _) = index.next_window(8, 0);
        assert_eq!(
            (hashes(&suffix), more),
            (vec![2], false),
            "inputs admitted after an exhausted window are sampled next"
        );
        let (wrapped, _, _) = index.next_window(8, 0);
        assert_eq!(
            hashes(&wrapped),
            vec![1, 2],
            "with nothing new after the cursor, sampling wraps to the front"
        );
    }

    #[test]
    fn transfer_window_includes_the_last_row_and_any_wrapped_prefix() {
        let mut index = PendingOrderIndex::default();
        for seed in 1..=6 {
            let mut row = entry(seed, None);
            row.plain_transfer = seed != 2;
            assert!(index.insert(u64::from(seed), row));
        }
        let (first, more, plain) = index.next_window(2, 0);
        assert_eq!((hashes(&first), more, plain), (vec![1, 2], true, false));
        let (middle, more, plain) = index.next_window(3, 0);
        assert_eq!((hashes(&middle), more, plain), (vec![3, 4, 5], true, true));
        let (last, more, plain) = index.next_window(3, 3);
        assert_eq!((hashes(&last), more, plain), (vec![1, 2, 6], false, false));
        index.remove(2).unwrap();
        assert!(index.next_window(6, 0).2);
    }

    #[test]
    fn short_suffix_tops_up_in_fifo_order_without_duplicates_or_an_extra_wake() {
        let mut index = PendingOrderIndex::default();
        for seed in 1..=5 {
            assert!(index.insert(u64::from(seed), entry(seed, None)));
        }
        assert_eq!(hashes(&index.next_window(4, 0).0), vec![1, 2, 3, 4]);
        let (last, more, _) = index.next_window(4, 3);
        assert_eq!((hashes(&last), more), (vec![1, 2, 5], false));
        assert!(index.insert(6, entry(6, None)));
        let (added, more, _) = index.next_window(3, usize::MAX);
        assert_eq!((hashes(&added), more), (vec![1, 2, 6], false));
        let (front, more, _) = index.next_window(5, 5);
        assert_eq!((hashes(&front), more), (vec![1, 2, 3, 4, 5], true));
        let (all, more, _) = index.next_window(8, 8);
        assert_eq!((hashes(&all), more), (vec![1, 2, 3, 4, 5, 6], false));
    }

    #[test]
    fn expired_returns_only_due_deadlines_in_deadline_order_and_respects_the_budget() {
        let mut index = PendingOrderIndex::default();
        // Admission order differs from deadline order.
        assert!(index.insert(1, entry(1, Some(30))));
        assert!(index.insert(2, entry(2, Some(10))));
        assert!(index.insert(3, entry(3, None)));
        assert!(index.insert(4, entry(4, Some(20))));
        assert!(index.expired(Duration::from_millis(9), 8).is_empty());
        assert_eq!(
            hashes(&index.expired(Duration::from_millis(10), 8)),
            vec![2]
        );
        assert_eq!(
            hashes(&index.expired(Duration::from_millis(30), 8)),
            vec![2, 4, 1]
        );
        assert_eq!(
            hashes(&index.expired(Duration::from_millis(30), 2)),
            vec![2, 4]
        );
        assert_eq!(index.expired(Duration::MAX, usize::MAX).len(), 3);
    }

    #[test]
    fn rebase_rewrites_age_and_expiry_without_reordering() {
        let mut index = PendingOrderIndex::default();
        assert!(index.insert(1, entry(1, Some(50))));
        assert!(index.insert(2, entry(2, None)));
        index.rebase(|current| (current.enqueued_at_ms + 100, Some(Duration::from_millis(5))));
        assert_eq!(
            index.ordinary_front().map(|front| front.enqueued_at_ms),
            Some(101)
        );
        assert_eq!(index.expiry_len(), 2);
        assert_eq!(
            hashes(&index.expired(Duration::from_millis(5), 8)),
            vec![1, 2]
        );
        let (window, _, _) = index.next_window(8, 0);
        assert_eq!(hashes(&window), vec![1, 2]);
    }
}
