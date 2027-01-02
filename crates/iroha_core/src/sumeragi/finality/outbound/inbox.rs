//! Packets of the share round between the network and the worker.
//!
//! Every registered peer has a short queue of its own, and the worker takes one packet of each
//! in turn. All other nodes together have one small share, which is read last. So nobody can
//! fill the place of a validator, neither a stranger nor another validator. A packet without a
//! place is dropped: whatever is missing is asked for again.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Mutex, MutexGuard, PoisonError},
};

use iroha_model_base::peer::PeerId;

/// Packets of one registered peer that may wait. It sends a request and a few packets of shares
/// or certificates in the time of one tick.
const PEER_QUEUE: usize = 16;
/// Packets of one other node, and of all of them, that may wait.
const STRANGER_QUEUE: usize = 2;
const STRANGERS: usize = 32;
/// Packets of registered peers, and of other nodes, that one call of [`Inbox::take`] gives.
const TAKE_PEERS: usize = 64;
const TAKE_STRANGERS: usize = 8;

struct Queues<T> {
    registered: BTreeSet<PeerId>,
    /// No queue is empty.
    waiting: BTreeMap<PeerId, VecDeque<T>>,
    /// The peer that was read last; the next call starts behind it.
    last: Option<PeerId>,
    closed: bool,
}

/// Bounded, nonblocking queues by sender.
pub struct Inbox<T> {
    queues: Mutex<Queues<T>>,
}

impl<T> Default for Inbox<T> {
    fn default() -> Self {
        Self {
            queues: Mutex::new(Queues {
                registered: BTreeSet::new(),
                waiting: BTreeMap::new(),
                last: None,
                closed: false,
            }),
        }
    }
}

impl<T> Inbox<T> {
    // No call leaves the queues half changed, so a panic elsewhere does not spoil them.
    fn queues(&self) -> MutexGuard<'_, Queues<T>> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep `packet` of `peer` for the worker. Returns whether it had a place.
    pub fn push(&self, peer: &PeerId, packet: T) -> bool {
        let mut queues = self.queues();
        if queues.closed {
            return false;
        }
        let registered =
            queues.registered.contains(peer) || cfg!(all(test, sumeragi_core_mutation = "HC1161"));
        let own = queues.waiting.get(peer).map_or(0, VecDeque::len);
        let place = if registered {
            own < PEER_QUEUE
        } else {
            let strangers: usize = queues
                .waiting
                .iter()
                .filter(|(peer, _)| !queues.registered.contains(*peer))
                .map(|(_, packets)| packets.len())
                .sum();
            own < STRANGER_QUEUE && strangers < STRANGERS
        };
        if place {
            queues
                .waiting
                .entry(peer.clone())
                .or_default()
                .push_back(packet);
        }
        place
    }

    /// Packets of `peer` that wait for the worker.
    #[must_use]
    pub fn waiting(&self, peer: &PeerId) -> usize {
        self.queues().waiting.get(peer).map_or(0, VecDeque::len)
    }

    /// Drop all packets and take no more: the worker has ended.
    pub(super) fn close(&self) {
        let mut queues = self.queues();
        queues.closed = true;
        queues.waiting.clear();
    }

    /// Take the next packets, each with its sender and whether that is a registered peer.
    ///
    /// `registered` are the peers of this moment. They come first, one packet of each in turn.
    pub(super) fn take(&self, registered: &BTreeSet<PeerId>) -> Vec<(PeerId, bool, T)> {
        let mut queues = self.queues();
        if queues.registered != *registered {
            queues.registered.clone_from(registered);
        }
        let (mut peers, strangers): (Vec<_>, Vec<_>) = queues
            .waiting
            .keys()
            .cloned()
            .partition(|peer| queues.registered.contains(peer));
        let next = queues.last.as_ref().map_or(0, |last| {
            peers.partition_point(|peer| peer <= last) % peers.len().max(1)
        });
        peers.rotate_left(next);
        let mut taken = Vec::new();
        queues.turns(&peers, true, TAKE_PEERS, &mut taken);
        if let Some((peer, ..)) = taken.last() {
            queues.last = Some(peer.clone());
        }
        queues.turns(&strangers, false, TAKE_STRANGERS, &mut taken);
        taken
    }
}

impl<T> Queues<T> {
    /// Move up to `limit` packets of `peers`, one of each in turn, to `taken`.
    fn turns(
        &mut self,
        peers: &[PeerId],
        registered: bool,
        limit: usize,
        taken: &mut Vec<(PeerId, bool, T)>,
    ) {
        let end = taken.len() + limit;
        loop {
            let before = taken.len();
            for peer in peers {
                if taken.len() == end {
                    return;
                }
                let Some(queue) = self.waiting.get_mut(peer) else {
                    continue;
                };
                if let Some(packet) = queue.pop_front() {
                    taken.push((peer.clone(), registered, packet));
                }
                if queue.is_empty() {
                    self.waiting.remove(peer);
                }
            }
            if taken.len() == before {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
