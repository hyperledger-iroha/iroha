//! Resource bounds of one hub.
use iroha_crypto::soranet::replay::REPLAY_LEDGER_MAX_ENTRIES_V1;
use std::time::Duration;

use crate::record::MAX_MESSAGE_BYTES;

/// Tickets a channel can have in the ledger for each session of its grant. A member that renews in
/// time uses one or two while their open windows last. The others are for members that reconnect.
const TICKETS_PER_SESSION: usize = 4;
/// Longest time between two pings to a relay. Relays give a hub up that sends nothing for 45 s, so
/// a larger value needs new relays first.
const PING_INTERVAL_MAX: Duration = Duration::from_secs(15);

/// Bound of one outgoing queue. A payload sent to many sessions is held once and counted in the
/// queue of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueLimit {
    /// Most records waiting.
    pub records: usize,
    /// Most bytes waiting.
    pub bytes: usize,
}

/// Token bucket for what one session sends. A session that empties it is read more slowly, which
/// pushes back through the relay to the sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendRate {
    /// Sustained bytes per second.
    pub bytes_per_second: u32,
    /// Bytes a session can send at once.
    pub burst_bytes: u32,
    /// Sustained records per second.
    pub records_per_second: u32,
    /// Records a session can send at once. A key change in a full room is one record per member.
    pub burst_records: u32,
}

/// Every bound a hub enforces beyond those in the grants and the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubLimits {
    /// Channels whose grant has not expired.
    pub max_channels: usize,
    /// Sessions over all channels. Each grant bounds its own channel.
    pub max_sessions: usize,
    /// Connections that have not joined a channel yet. One IPv4 address, or one IPv6 /64, gets at
    /// most a quarter of them, and one place at least. The hub closes a connection above that at
    /// once.
    pub max_handshakes: usize,
    /// Consumed tickets the hub remembers while their open windows last. One channel can hold four
    /// for each session of its grant, and at most half of them all.
    pub max_tickets: usize,
    /// Time from the accepted connection to the joined session.
    pub handshake_timeout: Duration,
    /// Time to deliver a close code, and to end every session at shutdown.
    pub close_timeout: Duration,
    /// Longest time one record may take to leave for a session. A relay that takes nothing for so
    /// long has vanished, or its member has stopped reading. The session ends.
    ///
    /// The hub pings each relay at least twice in this time and every 15 s. A session whose relay
    /// sends nothing for four times as long, not even an answer to a ping, ends as well.
    pub stall_timeout: Duration,
    /// Control records waiting for one session. An overflow ends that session.
    pub control_queue: QueueLimit,
    /// Media records waiting for one session. An overflow drops the oldest.
    pub media_queue: QueueLimit,
    /// Bytes waiting for all sessions together, with a fixed cost for each record and for its place
    /// in each queue. A record that several queues share counts once.
    ///
    /// Above this, a channel that holds more than its share when it sends loses its sessions with
    /// the longest queues as `Slow` until it is back at its share. The share is this limit divided
    /// by the number of channels that have sessions. A channel within its share never loses a
    /// session to this. The queues hold at most twice this limit.
    pub queued_bytes: usize,
    /// What one session can send.
    pub send_rate: SendRate,
}

impl Default for HubLimits {
    fn default() -> Self {
        Self {
            max_channels: 1_024,
            max_sessions: 16_384,
            max_handshakes: 256,
            max_tickets: REPLAY_LEDGER_MAX_ENTRIES_V1,
            handshake_timeout: Duration::from_secs(10),
            close_timeout: Duration::from_secs(5),
            stall_timeout: Duration::from_secs(30),
            control_queue: QueueLimit {
                records: 8_192,
                bytes: 4 * 1_024 * 1_024,
            },
            media_queue: QueueLimit {
                records: 512,
                bytes: 4 * 1_024 * 1_024,
            },
            queued_bytes: 1_024 * 1_024 * 1_024,
            send_rate: SendRate {
                bytes_per_second: 2 * 1_024 * 1_024,
                burst_bytes: 4 * 1_024 * 1_024,
                records_per_second: 1_000,
                burst_records: 8_192,
            },
        }
    }
}

impl HubLimits {
    /// Most consumed tickets the hub remembers for a channel with `max_sessions`.
    pub(super) fn ticket_share(&self, max_sessions: u32) -> usize {
        TICKETS_PER_SESSION
            .saturating_mul(max_sessions as usize)
            .min(self.max_tickets.div_ceil(2))
    }

    /// Time between two pings to a relay.
    pub(super) fn ping_interval(&self) -> Duration {
        (self.stall_timeout / 2).min(PING_INTERVAL_MAX)
    }

    /// Longest time without any message from a relay. A slow member delays the answers to pings by
    /// what waits for it in the sockets, so this is longer than one stall.
    pub(super) fn relay_silence(&self) -> Duration {
        self.stall_timeout.saturating_mul(4)
    }

    /// Name the first bound that is zero or too small for one protocol record.
    ///
    /// # Errors
    /// Returns the name of that bound.
    pub fn check(&self) -> Result<(), &'static str> {
        let checks = [
            (self.max_channels > 0, "max_channels"),
            (
                (1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&self.max_sessions),
                "max_sessions",
            ),
            (
                (1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&self.max_handshakes),
                "max_handshakes",
            ),
            (
                (1..=REPLAY_LEDGER_MAX_ENTRIES_V1).contains(&self.max_tickets),
                "max_tickets",
            ),
            (!self.handshake_timeout.is_zero(), "handshake_timeout"),
            (!self.close_timeout.is_zero(), "close_timeout"),
            (!self.stall_timeout.is_zero(), "stall_timeout"),
            (
                self.control_queue.records > 0 && self.control_queue.bytes >= MAX_MESSAGE_BYTES,
                "control_queue",
            ),
            (
                self.media_queue.records > 0 && self.media_queue.bytes >= MAX_MESSAGE_BYTES,
                "media_queue",
            ),
            (
                // One session can fill its queues in a hub that is otherwise empty.
                self.queued_bytes
                    >= self
                        .control_queue
                        .bytes
                        .saturating_add(self.media_queue.bytes),
                "queued_bytes",
            ),
            (
                self.send_rate.bytes_per_second > 0
                    && self.send_rate.records_per_second > 0
                    && self.send_rate.burst_records > 0
                    && self.send_rate.burst_bytes as usize >= MAX_MESSAGE_BYTES,
                "send_rate",
            ),
        ];
        checks
            .into_iter()
            .find(|(holds, _)| !holds)
            .map_or(Ok(()), |(_, name)| Err(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_gets_tickets_for_its_sessions_and_never_more_than_half() {
        let limits = HubLimits::default();
        assert_eq!(limits.ticket_share(1), 4);
        assert_eq!(limits.ticket_share(8_192), 32_768);
        assert_eq!(limits.ticket_share(u32::MAX), 32_768);
        let smallest = HubLimits {
            max_tickets: 1,
            ..limits
        };
        assert_eq!(smallest.ticket_share(1), 1);
    }

    #[test]
    fn defaults_hold_and_every_zero_or_undersized_bound_is_named() {
        assert_eq!(HubLimits::default().check(), Ok(()));
        let refused: [(fn(&mut HubLimits), &str); 13] = [
            (|limits| limits.max_channels = 0, "max_channels"),
            (|limits| limits.max_sessions = 0, "max_sessions"),
            (
                |limits| limits.max_handshakes = usize::MAX,
                "max_handshakes",
            ),
            (|limits| limits.max_tickets = 65_537, "max_tickets"),
            (
                |limits| limits.handshake_timeout = Duration::ZERO,
                "handshake_timeout",
            ),
            (
                |limits| limits.close_timeout = Duration::ZERO,
                "close_timeout",
            ),
            (
                |limits| limits.stall_timeout = Duration::ZERO,
                "stall_timeout",
            ),
            (
                |limits| limits.control_queue.bytes = MAX_MESSAGE_BYTES - 1,
                "control_queue",
            ),
            (|limits| limits.control_queue.records = 0, "control_queue"),
            (|limits| limits.media_queue.records = 0, "media_queue"),
            (
                |limits| limits.queued_bytes = 2 * limits.media_queue.bytes - 1,
                "queued_bytes",
            ),
            (|limits| limits.send_rate.burst_bytes = 1_024, "send_rate"),
            (
                |limits| limits.send_rate.records_per_second = 0,
                "send_rate",
            ),
        ];
        for (change, name) in refused {
            let mut limits = HubLimits::default();
            change(&mut limits);
            assert_eq!(limits.check(), Err(name));
        }
    }
}
