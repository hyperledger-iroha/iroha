//! What waits in the hub's queues, counted in bytes.
//!
//! A record counts once, however many queues share it. Its place in each queue has a fixed cost,
//! because thousands of tiny records cost mostly their places. Two atomic counters keep the sum of
//! one channel and of the hub, so counting takes no lock.
//!
//! What every connection needs for itself is not counted, and `max_sessions` bounds it: its TLS
//! state, its socket and the one record that is on its way out.
use bytes::Bytes;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

/// Cost of one record's place in one queue, which keeps up to four slots for each record in it.
pub(super) const PLACE_BYTES: usize = 4 * size_of::<Bytes>();
/// Cost of a record beyond its own bytes: its owner and what the allocator adds.
pub(super) const RECORD_BYTES: usize = 128;

/// The counter of a hub.
pub(super) struct HubMemory {
    limit: usize,
    held: AtomicUsize,
    /// Channels that have sessions.
    channels: AtomicUsize,
}

impl HubMemory {
    pub(super) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            held: AtomicUsize::new(0),
            channels: AtomicUsize::new(0),
        })
    }

    pub(super) fn held(&self) -> usize {
        self.held.load(Relaxed)
    }

    /// Whether the queues hold more than `times` the limit.
    pub(super) fn exceeds(&self, times: usize) -> bool {
        self.held() > self.limit.saturating_mul(times)
    }

    /// What each channel can hold for certain.
    pub(super) fn share(&self) -> usize {
        self.limit / self.channels.load(Relaxed).max(1)
    }
}

/// The counter of one channel, which counts for its hub as well.
pub(super) struct ChannelMemory {
    hub: Arc<HubMemory>,
    held: AtomicUsize,
}

impl ChannelMemory {
    pub(super) fn new(hub: &Arc<HubMemory>) -> Arc<Self> {
        Arc::new(Self {
            hub: Arc::clone(hub),
            held: AtomicUsize::new(0),
        })
    }

    pub(super) fn held(&self) -> usize {
        self.held.load(Relaxed)
    }

    pub(super) fn add(&self, bytes: usize) {
        self.held.fetch_add(bytes, Relaxed);
        self.hub.held.fetch_add(bytes, Relaxed);
    }

    pub(super) fn subtract(&self, bytes: usize) {
        self.held.fetch_sub(bytes, Relaxed);
        self.hub.held.fetch_sub(bytes, Relaxed);
    }

    /// Count `record` until its last copy is gone.
    pub(super) fn hold(self: &Arc<Self>, record: Bytes) -> Bytes {
        self.add(record.len() + RECORD_BYTES);
        Bytes::from_owner(Held {
            record,
            memory: Arc::clone(self),
        })
    }

    /// The channel has its first session.
    pub(super) fn occupied(&self) {
        self.hub.channels.fetch_add(1, Relaxed);
    }

    /// The channel's last session left.
    pub(super) fn vacated(&self) {
        self.hub.channels.fetch_sub(1, Relaxed);
    }
}

struct Held {
    record: Bytes,
    memory: Arc<ChannelMemory>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.record
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.memory.subtract(self.record.len() + RECORD_BYTES);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_counts_once_until_its_last_copy_is_gone() {
        let hub = HubMemory::new(1_000);
        let (one, two) = (ChannelMemory::new(&hub), ChannelMemory::new(&hub));
        let record = one.hold(Bytes::from_static(&[7; 100]));
        let copies = [record.clone(), record.slice(50..)];
        assert_eq!(record[..], [7; 100]);
        two.add(40);
        assert_eq!((one.held(), two.held()), (100 + RECORD_BYTES, 40));
        assert_eq!(hub.held(), 140 + RECORD_BYTES);
        drop(record);
        assert_eq!(one.held(), 100 + RECORD_BYTES);
        drop(copies);
        two.subtract(40);
        assert_eq!((one.held(), two.held(), hub.held()), (0, 0, 0));
    }

    #[test]
    fn the_limit_is_shared_by_the_channels_that_have_sessions() {
        let hub = HubMemory::new(1_000);
        let channels = [(); 3].map(|()| ChannelMemory::new(&hub));
        assert_eq!(hub.share(), 1_000);
        for channel in &channels {
            channel.occupied();
        }
        assert_eq!(hub.share(), 333);
        channels[0].vacated();
        assert_eq!(hub.share(), 500);
        channels[1].add(1_000);
        assert!(!hub.exceeds(1));
        channels[2].add(1);
        assert!(hub.exceeds(1) && !hub.exceeds(2));
    }
}
