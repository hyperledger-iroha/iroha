//! What waits to be written to one session's socket.
use super::{
    QueueLimit,
    memory::{ChannelMemory, PLACE_BYTES},
};
use bytes::Bytes;
use iroha_data_model::soranet::kaigi_route::KaigiRouteCloseV1;
use parking_lot::Mutex;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::Notify;

/// The next thing to write.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    /// One encoded message.
    Record(Bytes),
    /// Media dropped since the last report.
    Dropped(u64),
    /// The last message of the session.
    Close(KaigiRouteCloseV1),
}

/// Slots an empty queue keeps, so that a queue with little in it does not allocate for each record.
const KEPT_SLOTS: usize = 64;

#[derive(Default)]
struct Queue {
    records: VecDeque<Bytes>,
    bytes: usize,
}

impl Queue {
    fn push(&mut self, record: Bytes, memory: &ChannelMemory) {
        memory.add(PLACE_BYTES);
        self.bytes += record.len();
        self.records.push_back(record);
    }

    fn pop(&mut self, memory: &ChannelMemory) -> Option<Bytes> {
        let record = self.records.pop_front()?;
        memory.subtract(PLACE_BYTES);
        self.bytes -= record.len();
        // `PLACE_BYTES` counts on this. A queue would otherwise keep the slots of its longest time.
        let waiting = self.records.len();
        if self.records.capacity() > KEPT_SLOTS.max(4 * waiting) {
            self.records.shrink_to(KEPT_SLOTS.max(2 * waiting));
        }
        Some(record)
    }

    fn exceeds(&self, limit: QueueLimit) -> bool {
        self.records.len() > limit.records || self.bytes > limit.bytes
    }

    fn held(&self) -> usize {
        self.bytes + PLACE_BYTES * self.records.len()
    }

    fn clear(&mut self, memory: &ChannelMemory) {
        memory.subtract(PLACE_BYTES * self.records.len());
        *self = Self::default();
    }
}

#[derive(Default)]
struct State {
    control: Queue,
    media: Queue,
    dropped: u64,
    close: Option<KaigiRouteCloseV1>,
}

/// Bounded queues between every sender in a channel and one receiver's socket.
///
/// Filling a queue never waits, so a slow receiver costs the senders nothing. Control records
/// leave before media records.
pub(super) struct Outbox {
    control: QueueLimit,
    media: QueueLimit,
    memory: Arc<ChannelMemory>,
    state: Mutex<State>,
    filled: Notify,
    closed: Notify,
}

impl Outbox {
    pub(super) fn new(control: QueueLimit, media: QueueLimit, memory: Arc<ChannelMemory>) -> Self {
        Self {
            control,
            media,
            memory,
            state: Mutex::default(),
            filled: Notify::new(),
            closed: Notify::new(),
        }
    }

    /// Queue a record the receiver must not miss, or end a session that is too slow for it.
    pub(super) fn control(&self, record: Bytes) {
        let overflow = {
            let mut state = self.state.lock();
            if state.close.is_some() {
                return;
            }
            state.control.push(record, &self.memory);
            state.control.exceeds(self.control)
        };
        if overflow {
            self.close(KaigiRouteCloseV1::Slow, None);
        } else {
            self.filled.notify_one();
        }
    }

    /// Queue a media record in place of the oldest ones it does not fit beside.
    pub(super) fn media(&self, record: Bytes) {
        {
            let mut state = self.state.lock();
            if state.close.is_some() {
                return;
            }
            state.media.push(record, &self.memory);
            while state.media.exceeds(self.media) {
                state.media.pop(&self.memory);
                state.dropped += 1;
            }
        }
        self.filled.notify_one();
    }

    /// End the session. Only `last` and the close code are still written. The first call wins.
    pub(super) fn close(&self, code: KaigiRouteCloseV1, last: Option<Bytes>) {
        {
            let mut state = self.state.lock();
            if state.close.is_some() {
                return;
            }
            state.close = Some(code);
            state.control.clear(&self.memory);
            state.media.clear(&self.memory);
            state.dropped = 0;
            if let Some(last) = last {
                state.control.push(last, &self.memory);
            }
        }
        self.closed.notify_one();
        self.filled.notify_one();
    }

    /// What waits here, with the full cost of records that other queues share.
    pub(super) fn held(&self) -> usize {
        let state = self.state.lock();
        state.control.held() + state.media.held()
    }

    /// Wait until the session was ended. One task waits.
    pub(super) async fn closed(&self) {
        while self.state.lock().close.is_none() {
            self.closed.notified().await;
        }
    }

    /// Wait for the next thing to write. One task waits. Cancel-safe.
    pub(super) async fn next(&self) -> Next {
        loop {
            if let Some(next) = self.take() {
                return next;
            }
            self.filled.notified().await;
        }
    }

    fn take(&self) -> Option<Next> {
        let mut state = self.state.lock();
        if let Some(record) = state.control.pop(&self.memory) {
            return Some(Next::Record(record));
        }
        if let Some(code) = state.close {
            return Some(Next::Close(code));
        }
        if state.dropped > 0 {
            return Some(Next::Dropped(std::mem::take(&mut state.dropped)));
        }
        state.media.pop(&self.memory).map(Next::Record)
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        state.control.clear(&self.memory);
        state.media.clear(&self.memory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::memory::HubMemory;
    use futures::FutureExt as _;

    const LIMIT: QueueLimit = QueueLimit {
        records: 3,
        bytes: 10,
    };

    fn record(value: u8, len: usize) -> Bytes {
        vec![value; len].into()
    }

    fn outbox(limit: QueueLimit) -> Outbox {
        Outbox::new(limit, limit, ChannelMemory::new(&HubMemory::new(0)))
    }

    fn drain(outbox: &Outbox) -> Vec<Next> {
        std::iter::from_fn(|| outbox.take()).take(16).collect()
    }

    #[test]
    fn control_leaves_before_media_and_both_keep_their_order() {
        let outbox = outbox(LIMIT);
        outbox.media(record(1, 1));
        outbox.control(record(2, 1));
        outbox.media(record(3, 1));
        outbox.control(record(4, 1));
        assert_eq!(
            drain(&outbox),
            [2, 4, 1, 3].map(|value| Next::Record(record(value, 1)))
        );
    }

    #[test]
    fn media_overflow_drops_the_oldest_and_reports_the_exact_count_once() {
        let outbox = outbox(LIMIT);
        for value in 0..5 {
            outbox.media(record(value, 1));
        }
        // Eight bytes fit beside two of the three waiting records.
        outbox.media(record(9, 8));
        assert_eq!(
            drain(&outbox),
            [
                Next::Dropped(3),
                Next::Record(record(3, 1)),
                Next::Record(record(4, 1)),
                Next::Record(record(9, 8)),
            ]
        );
        outbox.media(record(7, 1));
        assert_eq!(drain(&outbox), [Next::Record(record(7, 1))]);
    }

    #[test]
    fn media_bytes_are_bounded_as_well_as_their_number() {
        let outbox = outbox(LIMIT);
        outbox.media(record(1, 6));
        outbox.media(record(2, 6));
        assert_eq!(
            drain(&outbox),
            [Next::Dropped(1), Next::Record(record(2, 6))]
        );
    }

    #[test]
    fn control_overflow_ends_the_session_as_slow() {
        for records in [vec![record(1, 1); 4], vec![record(1, 6); 2]] {
            let outbox = outbox(LIMIT);
            for record in records {
                outbox.control(record);
            }
            outbox.control(record(5, 1));
            outbox.media(record(5, 1));
            assert_eq!(
                outbox.next().now_or_never(),
                Some(Next::Close(KaigiRouteCloseV1::Slow))
            );
        }
    }

    #[test]
    fn a_close_replaces_what_waits_and_the_first_code_stays() {
        let outbox = outbox(LIMIT);
        outbox.control(record(1, 1));
        outbox.media(record(2, 1));
        assert!(outbox.closed().now_or_never().is_none());
        outbox.close(KaigiRouteCloseV1::Revoked, Some(record(3, 40)));
        outbox.close(KaigiRouteCloseV1::Left, None);
        outbox.control(record(4, 1));
        assert!(outbox.closed().now_or_never().is_some());
        assert_eq!(outbox.take(), Some(Next::Record(record(3, 40))));
        assert_eq!(outbox.take(), Some(Next::Close(KaigiRouteCloseV1::Revoked)));
    }

    #[test]
    fn every_place_in_a_queue_counts_until_it_is_free() {
        let limit = QueueLimit {
            records: 1_000,
            bytes: 1_000,
        };
        let outbox = outbox(limit);
        let memory = Arc::clone(&outbox.memory);
        for _ in 0..1_000 {
            outbox.control(record(1, 1));
        }
        outbox.media(record(2, 600));
        assert_eq!(memory.held(), 1_001 * PLACE_BYTES);
        assert_eq!(outbox.held(), 1_600 + 1_001 * PLACE_BYTES);
        // This one takes the place of the other.
        outbox.media(record(3, 600));
        assert_eq!(memory.held(), 1_001 * PLACE_BYTES);
        while let Some(Next::Record(_)) = outbox.take() {
            let queue = &outbox.state.lock().control.records;
            assert!(queue.capacity() <= KEPT_SLOTS.max(4 * queue.len()));
        }
        assert_eq!(outbox.take(), Some(Next::Record(record(3, 600))));
        assert_eq!((memory.held(), outbox.held()), (0, 0));

        outbox.control(record(1, 1));
        outbox.media(record(2, 1));
        outbox.close(KaigiRouteCloseV1::Slow, Some(record(3, 1)));
        assert_eq!(memory.held(), PLACE_BYTES);
        drop(outbox);
        assert_eq!(memory.held(), 0);
    }

    #[tokio::test]
    async fn a_waiting_writer_wakes_for_a_record_and_for_a_close() {
        let outbox = Arc::new(outbox(LIMIT));
        let writer = tokio::spawn({
            let outbox = outbox.clone();
            async move { (outbox.next().await, outbox.next().await) }
        });
        tokio::task::yield_now().await;
        outbox.media(record(1, 1));
        tokio::task::yield_now().await;
        outbox.close(KaigiRouteCloseV1::Expired, None);
        let (first, _) = writer.await.expect("writer");
        assert!(matches!(
            first,
            Next::Record(_) | Next::Close(KaigiRouteCloseV1::Expired)
        ));
    }
}
