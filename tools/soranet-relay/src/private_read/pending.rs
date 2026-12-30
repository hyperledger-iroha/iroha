//! Slots for peers that have not presented a valid ticket.
use crate::client_network;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

/// Bounds the work that unauthenticated peers can cause. One source gets a part
/// of the slots, so it cannot occupy the verification queue.
///
/// The limit counts connections, not circuits: a middle relay sees the clients
/// of one guard under the guard's address. A guard therefore dials only for a
/// client whose complete ticket and hello have arrived, and an inner relay frees
/// the slot as soon as it has accepted the ticket.
pub(super) struct Pending {
    slots: Mutex<HashMap<IpAddr, usize>>,
    total: usize,
    per_source: usize,
}

pub(super) struct PendingSlot {
    pool: Arc<Pending>,
    source: IpAddr,
}

impl Pending {
    pub(super) fn new(total: usize, per_source: usize) -> Arc<Self> {
        Arc::new(Self {
            slots: Mutex::default(),
            total,
            per_source,
        })
    }

    pub(super) fn acquire(self: &Arc<Self>, peer: IpAddr) -> Option<PendingSlot> {
        let source = client_network(peer);
        let mut slots = self.slots.lock().ok()?;
        if slots.values().sum::<usize>() >= self.total
            || slots.get(&source).copied().unwrap_or(0) >= self.per_source
        {
            return None;
        }
        *slots.entry(source).or_default() += 1;
        Some(PendingSlot {
            pool: Arc::clone(self),
            source,
        })
    }
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        // A poisoned pool admits nobody. Releasing a slot must not panic.
        let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = slots.get_mut(&self.source) {
            *count -= 1;
            if *count == 0 {
                slots.remove(&self.source);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    #[test]
    fn one_source_cannot_take_every_slot_and_leaves_no_history() {
        let pool = Pending::new(3, 2);
        let mapped = pool.acquire(ip("::ffff:192.0.2.1")).unwrap();
        let second = pool.acquire(ip("192.0.2.1")).unwrap();
        assert!(pool.acquire(ip("192.0.2.1")).is_none());
        let other = pool.acquire(ip("192.0.2.2")).unwrap();
        assert!(pool.acquire(ip("192.0.2.3")).is_none(), "the pool is full");
        drop(mapped);
        let third = pool.acquire(ip("192.0.2.3")).unwrap();
        drop((second, other, third));
        assert!(pool.slots.lock().unwrap().is_empty());
    }

    #[test]
    fn an_ipv6_network_is_one_source() {
        let pool = Pending::new(8, 1);
        let _slot = pool.acquire(ip("2001:db8:1:2::1")).unwrap();
        assert!(pool.acquire(ip("2001:db8:1:2:ffff::9")).is_none());
        assert!(pool.acquire(ip("2001:db8:1:3::1")).is_some());
    }
}
