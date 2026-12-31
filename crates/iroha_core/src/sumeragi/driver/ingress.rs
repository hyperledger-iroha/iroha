//! Bounded ingress of network messages (`specs/sumeragi.md` §12.3 O5, O6, O8): one queue per
//! `(peer, class)` that drops its oldest message when full, a latest-`Status` slot per peer,
//! round-robin service within a class, and priority for control with reserved service for
//! proposals and bulk so a control backlog cannot separate manifests from their rows. Payload
//! rows share bulk slots, so the rows of one full payload wait for a busy loop instead of
//! displacing each other.

use std::{
    collections::{BTreeMap, VecDeque},
    ops::Bound,
};

use iroha_sumeragi::{
    message::{TrafficClass, WireMessage},
    types::PublicKey,
};

/// Ingress bounds and the bulk share (§12.3 O6, O8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IngressLimits {
    /// Messages kept per peer in the control, proposal and bulk classes. In the bulk class this
    /// counts slots: one sync response, or up to [`ROWS_PER_SLOT`] payload rows.
    pub per_peer: [usize; 3],
    /// While bulk messages wait, at least one pop in every `bulk_every` serves bulk (10: a
    /// 10 % share).
    pub bulk_every: u32,
}

impl Default for IngressLimits {
    fn default() -> Self {
        Self {
            per_peer: [256, 16, 8],
            bulk_every: 10,
        }
    }
}

/// Payload rows that share one bulk slot of a peer (O6).
///
/// A row holds at most 256 KiB, so the rows of a slot hold at most 4 MiB. Every frame limit a
/// driver accepts is larger (O10), so sharing never lets a peer occupy more bytes than whole
/// frames in the same slots could. The default eight slots keep 128 rows; a full payload has 96
/// in the recommended layout.
pub const ROWS_PER_SLOT: usize = 16;

/// Priority index of a class: control 0, proposal 1, bulk 2.
pub fn lane(class: TrafficClass) -> usize {
    match class {
        TrafficClass::Control => 0,
        TrafficClass::Proposal => 1,
        TrafficClass::Bulk => 2,
    }
}

fn is_status(msg: &WireMessage) -> bool {
    matches!(msg, WireMessage::Status(_))
}

/// Whether `msg` is a payload row, which shares its bulk slot with other rows.
fn shares_slot(msg: &WireMessage) -> bool {
    // SPEC: §13.4 HC1119 — a row that takes a whole slot displaces the rows a busy loop has not
    // read yet.
    matches!(msg, WireMessage::PayloadChunk(_))
        && !cfg!(all(test, sumeragi_core_mutation = "HC1119"))
}

/// One class: a bounded queue per peer, served round-robin.
#[derive(Debug, Default)]
struct Lane {
    peers: BTreeMap<PublicKey, VecDeque<WireMessage>>,
    /// The peer served last.
    cursor: Option<PublicKey>,
    len: usize,
}

impl Lane {
    /// Queue `msg` from `from`; returns whether a message was dropped. A `Status` replaces the
    /// peer's queued `Status` in place; otherwise a full queue drops its oldest message that is
    /// not the peer's latest `Status`.
    fn push(&mut self, from: PublicKey, msg: WireMessage, cap: usize) -> bool {
        let queue = self.peers.entry(from).or_default();
        if is_status(&msg)
            && let Some(slot) = queue.iter_mut().find(|m| is_status(m))
        {
            *slot = msg;
            return false;
        }
        let dropped = if queue.len() >= cap.max(1)
            && let Some(oldest) = queue.iter().position(|m| !is_status(m))
        {
            queue.remove(oldest);
            self.len -= 1;
            true
        } else {
            false
        };
        queue.push_back(msg);
        self.len += 1;
        dropped
    }

    /// Drop the oldest messages of `from` until `msg` fits into its `slots` as well; returns how
    /// many were dropped.
    fn make_room(&mut self, from: &PublicKey, msg: &WireMessage, slots: usize) -> u64 {
        let Some(queue) = self.peers.get_mut(from) else {
            return 0;
        };
        let mut rows = queue.iter().filter(|m| shares_slot(m)).count();
        let mut whole = queue.len() - rows;
        if shares_slot(msg) {
            rows += 1;
        } else {
            whole += 1;
        }
        // SPEC: §13.4 HC1115 — one slot for any number of rows leaves a peer's queue unbounded.
        let per_slot = if cfg!(all(test, sumeragi_core_mutation = "HC1115")) {
            usize::MAX
        } else {
            ROWS_PER_SLOT
        };
        let mut dropped = 0;
        while whole + rows.div_ceil(per_slot) > slots.max(1) {
            let Some(oldest) = queue.pop_front() else {
                break;
            };
            if shares_slot(&oldest) {
                rows -= 1;
            } else {
                whole -= 1;
            }
            self.len -= 1;
            dropped += 1;
        }
        dropped
    }

    /// The next message: the next peer after the one served last that has one.
    fn pop(&mut self) -> Option<(PublicKey, WireMessage)> {
        if self.len == 0 {
            return None;
        }
        let after = match &self.cursor {
            Some(last) => self
                .peers
                .range::<PublicKey, _>((Bound::Excluded(last), Bound::Unbounded))
                .next(),
            None => None,
        };
        let peer = after
            .or_else(|| self.peers.iter().next())
            .map(|(k, _)| k.clone())?;
        let queue = self.peers.get_mut(&peer)?;
        let msg = queue.pop_front()?;
        if queue.is_empty() {
            self.peers.remove(&peer);
        }
        self.len -= 1;
        self.cursor = Some(peer.clone());
        Some((peer, msg))
    }
}

/// The ingress queues of one instance.
#[derive(Debug)]
pub struct Ingress {
    limits: IngressLimits,
    lanes: [Lane; 3],
    /// Pops since bulk was last served, saturating at `u32::MAX` (a saturated count keeps bulk's
    /// turn due).
    since_bulk: u32,
    /// Successful pops since the last proposal or payload manifest.
    since_proposal: u32,
    dropped: u64,
}

impl Ingress {
    /// Empty queues with `limits`.
    pub fn new(limits: IngressLimits) -> Self {
        Self {
            limits,
            lanes: Default::default(),
            since_bulk: 0,
            since_proposal: 0,
            dropped: 0,
        }
    }

    /// Release every retained frame when its instance stops, preserving drop diagnostics.
    pub(super) fn clear(&mut self) {
        self.lanes = Default::default();
        self.since_bulk = 0;
        self.since_proposal = 0;
    }

    /// Queue a message of class `class` from the authenticated peer `from` (O6: the oldest
    /// messages of that peer and class are dropped when its queue is full).
    pub fn push(&mut self, from: PublicKey, msg: WireMessage, class: TrafficClass) {
        let lane = lane(class);
        let mut cap = self.limits.per_peer[lane];
        if class == TrafficClass::Bulk {
            // Bulk is bounded by slots, not by messages: the room made here is the whole bound.
            self.dropped += self.lanes[lane].make_room(&from, &msg, cap);
            cap = usize::MAX;
        }
        if self.lanes[lane].push(from, msg, cap) {
            self.dropped += 1;
        }
    }

    /// Prefer control, then proposals, then bulk. After eight other pops a waiting
    /// proposal takes the next turn unless bulk is due. Bulk always keeps its
    /// configured share. With the default limits neither class waits past ten pops.
    pub fn pop(&mut self) -> Option<(PublicKey, WireMessage)> {
        let bulk_turn = self.since_bulk.saturating_add(1) >= self.limits.bulk_every.max(1)
            && self.lanes[2].len > 0;
        let proposal_turn = self.since_proposal.saturating_add(1) >= 9
            && self.lanes[1].len > 0
            && !cfg!(all(test, sumeragi_core_mutation = "HC1113"));
        let order: [usize; 3] = if bulk_turn {
            [2, 0, 1]
        } else if proposal_turn {
            [1, 0, 2]
        } else {
            [0, 1, 2]
        };
        for lane in order {
            if let Some(next) = self.lanes[lane].pop() {
                self.since_proposal = if lane == 1 {
                    0
                } else {
                    self.since_proposal.saturating_add(1)
                };
                self.since_bulk = if lane == 2 {
                    0
                } else {
                    self.since_bulk.saturating_add(1)
                };
                return Some(next);
            }
        }
        None
    }

    /// Messages queued.
    pub fn len(&self) -> usize {
        self.lanes.iter().map(|l| l.len).sum()
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Messages dropped by the bounds so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use iroha_sumeragi::{
        availability::{MAX_DA_CHUNK_SIZE_BYTES, MAX_DA_ENCODED_PAYLOAD_BYTES, RowBytes},
        message::{PayloadChunk, PayloadRequest, Status, SyncResponse},
        types::Hash32,
    };

    use super::*;

    fn peer(byte: u8) -> PublicKey {
        PublicKey::new(vec![byte; 32]).unwrap()
    }

    fn request(height: u64) -> WireMessage {
        WireMessage::PayloadRequest(PayloadRequest {
            instance: Hash32::ZERO,
            height,
            block_hash: Hash32::ZERO,
        })
    }

    fn status(height: u64) -> WireMessage {
        WireMessage::Status(Box::new(Status {
            instance: Hash32::ZERO,
            height,
            view: 0,
            committed_qc: None,
            high_pqc: None,
            high_tc: None,
            proposal_hash: None,
            want_proposal: false,
            probe: None,
            echo: None,
        }))
    }

    fn bulk() -> WireMessage {
        WireMessage::SyncResponse(SyncResponse {
            instance: Hash32::ZERO,
            blocks: Vec::new(),
        })
    }

    fn row(index: u32) -> WireMessage {
        WireMessage::PayloadChunk(PayloadChunk {
            instance: Hash32::ZERO,
            height: 1,
            block_hash: Hash32::ZERO,
            index,
            bytes: RowBytes::from_untrusted(vec![7; 2]).unwrap(),
        })
    }

    /// The row indices queued from a peer in service order; `None` is a sync response.
    fn drain_bulk(ingress: &mut Ingress) -> Vec<Option<u32>> {
        std::iter::from_fn(|| ingress.pop())
            .map(|(_, msg)| match msg {
                WireMessage::PayloadChunk(chunk) => Some(chunk.index),
                _ => None,
            })
            .collect()
    }

    fn height_of(msg: &WireMessage) -> u64 {
        match msg {
            WireMessage::PayloadRequest(r) => r.height,
            WireMessage::Status(s) => s.height,
            _ => u64::MAX,
        }
    }

    #[test]
    fn lane_indices() {
        assert_eq!(lane(TrafficClass::Control), 0);
        assert_eq!(lane(TrafficClass::Proposal), 1);
        assert_eq!(lane(TrafficClass::Bulk), 2);
    }

    /// O6: a flooding peer's queue is bounded and loses its oldest messages.
    #[test]
    fn bounded_drop_oldest() {
        let mut ingress = Ingress::new(IngressLimits::default());
        for h in 0..300 {
            ingress.push(peer(1), request(h), TrafficClass::Control);
        }
        assert_eq!(ingress.len(), 256);
        assert_eq!(ingress.dropped(), 44);
        let (_, first) = ingress.pop().unwrap();
        assert_eq!(height_of(&first), 44, "the 44 oldest were dropped");
        assert!(!ingress.is_empty());
    }

    /// O6: the latest `Status` of a peer replaces the previous one in place and is never the
    /// message a full queue drops.
    #[test]
    fn latest_status_slot() {
        let limits = IngressLimits {
            per_peer: [3, 1, 1],
            bulk_every: 10,
        };
        let mut ingress = Ingress::new(limits);
        ingress.push(peer(1), status(1), TrafficClass::Control);
        ingress.push(peer(1), request(10), TrafficClass::Control);
        ingress.push(peer(1), status(2), TrafficClass::Control);
        assert_eq!(ingress.len(), 2, "one Status slot");
        for h in 11..20 {
            ingress.push(peer(1), request(h), TrafficClass::Control);
        }
        assert_eq!(ingress.len(), 3);
        let order: Vec<u64> = std::iter::from_fn(|| ingress.pop())
            .map(|(_, m)| height_of(&m))
            .collect();
        assert_eq!(
            order,
            vec![2, 18, 19],
            "the latest Status survived at its place"
        );
    }

    /// O6: sixteen rows share a bulk slot, so a row flood keeps the peer's newest 128 rows and
    /// no more bytes than one maximum codeword. Another peer's rows are untouched.
    #[test]
    fn a_row_flood_stays_within_the_slots_of_its_peer() {
        let limits = IngressLimits::default();
        let kept = limits.per_peer[2] * ROWS_PER_SLOT;
        assert!(kept as u64 * u64::from(MAX_DA_CHUNK_SIZE_BYTES) <= MAX_DA_ENCODED_PAYLOAD_BYTES);
        let mut ingress = Ingress::new(limits);
        ingress.push(peer(2), row(9_999), TrafficClass::Bulk);
        for index in 0..300 {
            ingress.push(peer(1), row(index), TrafficClass::Bulk);
            assert!(
                ingress.len() <= kept + 1,
                "a row flood must stay within the slots of its peer"
            );
        }
        assert_eq!(ingress.dropped(), 300 - kept as u64);
        let mut rows = drain_bulk(&mut ingress);
        assert_eq!(
            rows.remove(1),
            Some(9_999),
            "round-robin serves the other peer"
        );
        let newest: Vec<Option<u32>> = (300 - u32::try_from(kept).unwrap()..300)
            .map(Some)
            .collect();
        assert_eq!(rows, newest, "the oldest rows were dropped");
        assert!(ingress.is_empty());
    }

    /// O6: a sync response takes a whole bulk slot. It displaces the sixteen oldest rows of a
    /// full queue, and eight responses leave room for no row without dropping one of them.
    #[test]
    fn a_sync_response_takes_a_whole_bulk_slot() {
        let mut ingress = Ingress::new(IngressLimits::default());
        for index in 0..128 {
            ingress.push(peer(1), row(index), TrafficClass::Bulk);
        }
        assert_eq!((ingress.len(), ingress.dropped()), (128, 0));
        ingress.push(peer(1), bulk(), TrafficClass::Bulk);
        assert_eq!((ingress.len(), ingress.dropped()), (113, 16));
        for _ in 1..8 {
            ingress.push(peer(1), bulk(), TrafficClass::Bulk);
        }
        assert_eq!((ingress.len(), ingress.dropped()), (8, 128));
        ingress.push(peer(1), row(200), TrafficClass::Bulk);
        assert_eq!((ingress.len(), ingress.dropped()), (8, 129));
        let mut expected = vec![None; 7];
        expected.push(Some(200));
        assert_eq!(drain_bulk(&mut ingress), expected);
    }

    /// A zero limit still keeps the newest message, as in the other classes.
    #[test]
    fn a_zero_bulk_limit_keeps_the_newest_slot() {
        let mut ingress = Ingress::new(IngressLimits {
            per_peer: [0; 3],
            ..IngressLimits::default()
        });
        ingress.push(peer(1), bulk(), TrafficClass::Bulk);
        ingress.push(peer(1), row(1), TrafficClass::Bulk);
        ingress.push(peer(1), row(2), TrafficClass::Bulk);
        assert_eq!(ingress.dropped(), 1);
        assert_eq!(drain_bulk(&mut ingress), vec![Some(1), Some(2)]);
    }

    /// Within a class, peers are served round-robin: a flooding peer does not starve another.
    #[test]
    fn round_robin_between_peers() {
        let mut ingress = Ingress::new(IngressLimits::default());
        for h in 0..5 {
            ingress.push(peer(1), request(h), TrafficClass::Control);
        }
        ingress.push(peer(2), request(100), TrafficClass::Control);
        ingress.push(peer(2), request(101), TrafficClass::Control);
        let order: Vec<(u8, u64)> = std::iter::from_fn(|| ingress.pop())
            .map(|(p, m)| (p.as_bytes()[0], height_of(&m)))
            .collect();
        assert_eq!(
            order,
            vec![(1, 0), (2, 100), (1, 1), (2, 101), (1, 2), (1, 3), (1, 4)]
        );
    }

    /// O8: ordinary priority control > proposal > bulk, with a guaranteed share for bulk.
    #[test]
    fn class_priority_and_bulk_share() {
        let mut ingress = Ingress::new(IngressLimits::default());
        ingress.push(peer(1), bulk(), TrafficClass::Bulk);
        ingress.push(peer(1), request(1), TrafficClass::Proposal);
        ingress.push(peer(1), request(0), TrafficClass::Control);
        let classes: Vec<u64> = std::iter::from_fn(|| ingress.pop())
            .map(|(_, m)| height_of(&m))
            .collect();
        assert_eq!(classes, vec![0, 1, u64::MAX]);
        // A control flood: bulk still gets every tenth pop.
        for h in 0..30 {
            ingress.push(
                peer(u8::try_from(h).unwrap()),
                request(h),
                TrafficClass::Control,
            );
        }
        ingress.push(peer(99), bulk(), TrafficClass::Bulk);
        ingress.push(peer(98), bulk(), TrafficClass::Bulk);
        let positions: Vec<usize> = std::iter::from_fn(|| ingress.pop())
            .enumerate()
            .filter(|(_, (_, m))| matches!(m, WireMessage::SyncResponse(_)))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(positions, vec![9, 19]);
    }

    /// O8: a steady control backlog must not keep manifests behind the bulk rows they authorize.
    #[test]
    fn control_flood_preserves_proposal_and_bulk_turns() {
        let mut ingress = Ingress::new(IngressLimits::default());
        // Distinct peer IDs identify the queues. Keep every class continuously
        // backlogged and verify proposal peer rotation across service turns.
        for h in 0..100 {
            ingress.push(peer(1), request(h), TrafficClass::Control);
        }
        for h in 0..12 {
            ingress.push(peer(2), request(h), TrafficClass::Proposal);
            ingress.push(peer(3), request(h), TrafficClass::Proposal);
        }
        for _ in 0..8 {
            ingress.push(peer(4), bulk(), TrafficClass::Bulk);
            ingress.push(peer(5), bulk(), TrafficClass::Bulk);
        }
        assert_eq!(ingress.dropped(), 0);
        let mut last_proposal = 0;
        let mut last_bulk = 0;
        let mut next_peer = 2;
        for turn in 1..=100 {
            let (from, _) = ingress.pop().unwrap();
            let id = from.as_bytes()[0];
            if turn == 9 {
                assert_eq!(
                    id, 2,
                    "a continuous control backlog must allow the waiting proposal its turn"
                );
            }
            match id {
                1 => {}
                2 | 3 => {
                    assert_eq!(id, next_peer);
                    next_peer = if id == 2 { 3 } else { 2 };
                    last_proposal = turn;
                }
                4 | 5 => {
                    assert_eq!(turn % 10, 0);
                    last_bulk = turn;
                }
                _ => unreachable!(),
            }
            assert!(turn - last_proposal < 10, "proposal starved on turn {turn}");
            assert!(turn - last_bulk < 10, "bulk starved on turn {turn}");
        }
    }

    #[test]
    fn coincident_turns_serve_bulk_then_proposal_and_clear_resets_both() {
        let mut ingress = Ingress::new(IngressLimits::default());
        ingress.since_bulk = u32::MAX;
        ingress.since_proposal = u32::MAX;
        for _ in 0..2 {
            ingress.push(peer(1), request(1), TrafficClass::Control);
            ingress.push(peer(2), request(2), TrafficClass::Proposal);
            ingress.push(peer(3), bulk(), TrafficClass::Bulk);
        }
        assert_eq!(ingress.pop().unwrap().0, peer(3));
        assert_eq!(ingress.since_proposal, u32::MAX);
        assert_eq!(ingress.pop().unwrap().0, peer(2));
        assert_eq!(ingress.pop().unwrap().0, peer(1));
        ingress.clear();
        assert_eq!((ingress.since_bulk, ingress.since_proposal), (0, 0));
        assert!(ingress.pop().is_none());
    }

    /// O8 at the counter's bound: a non-bulk pop at `u32::MAX` keeps the counter saturated
    /// instead of overflowing, and a saturated counter serves queued bulk next.
    #[test]
    fn bulk_counter_saturates() {
        let mut ingress = Ingress::new(IngressLimits::default());
        ingress.since_bulk = u32::MAX;
        ingress.push(peer(1), request(0), TrafficClass::Control);
        let (_, first) = ingress.pop().unwrap();
        assert_eq!(height_of(&first), 0);
        assert_eq!(ingress.since_bulk, u32::MAX, "the counter saturates");
        ingress.push(peer(1), request(1), TrafficClass::Control);
        ingress.push(peer(2), bulk(), TrafficClass::Bulk);
        let (_, second) = ingress.pop().unwrap();
        assert!(
            matches!(second, WireMessage::SyncResponse(_)),
            "a saturated counter serves bulk first"
        );
        assert_eq!(ingress.since_bulk, 0);
        let (_, third) = ingress.pop().unwrap();
        assert_eq!(height_of(&third), 1);
        assert_eq!(ingress.since_bulk, 1);
        assert!(ingress.pop().is_none());
    }
}
