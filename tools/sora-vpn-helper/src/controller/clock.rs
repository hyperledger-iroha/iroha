//! Wall-clock time and the end of a helper ticket.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use crate::controller::error::{ControllerError, invalid};

/// Milliseconds since the Unix epoch.
pub(crate) fn unix_now_ms() -> Result<u64, ControllerError> {
    unix_time_ms_at(SystemTime::now())
}

fn unix_time_ms_at(now: SystemTime) -> Result<u64, ControllerError> {
    let elapsed = now.duration_since(UNIX_EPOCH).map_err(|_| {
        ControllerError::State("the system clock is before the Unix epoch".to_owned())
    })?;
    Ok(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

/// Moment at which a ticket ends.
///
/// The signed time is converted to the monotonic clock once. Setting the clock of the host back
/// does not extend a ticket.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TicketDeadline {
    expires_at_ms: u64,
    monotonic: Instant,
}

impl TicketDeadline {
    /// Convert the end of a ticket, given a way to read the wall clock in milliseconds.
    pub(crate) fn new(
        expires_at_ms: u64,
        now_ms: impl FnOnce() -> Result<u64, ControllerError>,
    ) -> Result<Self, ControllerError> {
        // Reading the monotonic clock first can only shorten the ticket.
        let monotonic_now = Instant::now();
        Self::at(expires_at_ms, now_ms()?, monotonic_now)
    }

    fn at(
        expires_at_ms: u64,
        now_ms: u64,
        monotonic_now: Instant,
    ) -> Result<Self, ControllerError> {
        let remaining = Duration::from_millis(expires_at_ms.saturating_sub(now_ms));
        match monotonic_now.checked_add(remaining) {
            Some(monotonic) if !remaining.is_zero() => Ok(Self {
                expires_at_ms,
                monotonic,
            }),
            _ => invalid(format!(
                "the helper ticket ended at {expires_at_ms} (the time is {now_ms})"
            )),
        }
    }

    /// Fail when the ticket has ended by either clock.
    pub(crate) fn check(&self, now_ms: u64) -> Result<(), ControllerError> {
        self.check_at(now_ms, Instant::now())
    }

    fn check_at(&self, now_ms: u64, monotonic_now: Instant) -> Result<(), ControllerError> {
        if monotonic_now >= self.monotonic {
            return invalid(format!("the helper ticket ended at {}", self.expires_at_ms));
        }
        Self::at(self.expires_at_ms, now_ms, monotonic_now).map(drop)
    }

    /// The end by the monotonic clock.
    pub(crate) const fn instant(&self) -> Instant {
        self.monotonic
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_time_is_checked_and_never_truncated() {
        let time = |elapsed| UNIX_EPOCH + elapsed;
        assert_eq!(
            unix_time_ms_at(time(Duration::from_micros(1_999))).expect("time"),
            1
        );
        assert_eq!(
            unix_time_ms_at(time(Duration::from_secs(1 << 33))).expect("time"),
            (1 << 33) * 1_000
        );
        assert!(unix_time_ms_at(UNIX_EPOCH - Duration::from_millis(1)).is_err());
    }

    #[test]
    fn a_ticket_ends_by_whichever_clock_is_first() {
        let start = Instant::now();
        let deadline = TicketDeadline::at(2_000, 1_000, start).expect("ticket");
        assert_eq!(deadline.instant(), start + Duration::from_secs(1));
        deadline
            .check_at(1_999, start + Duration::from_millis(999))
            .expect("still valid");
        // The clock was set back, so only the monotonic clock knows.
        assert!(
            deadline
                .check_at(1, start + Duration::from_millis(1_000))
                .is_err()
        );
        // The host slept, and the monotonic clock with it.
        assert!(deadline.check_at(2_000, start).is_err());
        for ended in [0, 999, 1_000] {
            assert!(TicketDeadline::at(ended, 1_000, start).is_err());
        }
    }
}
