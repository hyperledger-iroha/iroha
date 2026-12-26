//! Wall-clock time for credential windows and leases.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// A step of the wall clock, or a suspended machine, moves a deadline relative to the monotonic
// timer. Looking again this often bounds the error.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// Source of the time that credentials are checked against.
#[derive(Debug, Clone)]
pub(crate) enum Clock {
    /// The operating system's clock.
    System,
    /// A clock that a test moves.
    #[cfg(test)]
    Manual(tokio::sync::watch::Receiver<u64>),
}

impl Clock {
    /// Milliseconds since the Unix epoch.
    pub(crate) fn now_ms(&self) -> u64 {
        match self {
            // Before 1970 nothing is valid yet, which refuses every credential.
            Self::System => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
                }),
            #[cfg(test)]
            Self::Manual(now) => *now.borrow(),
        }
    }

    /// Wait until the clock reads `deadline_ms` or later. Cancel-safe.
    pub(crate) async fn wait_until(&self, deadline_ms: u64) {
        match self {
            Self::System => {
                while let Some(left @ 1..) = deadline_ms.checked_sub(self.now_ms()) {
                    tokio::time::sleep(Duration::from_millis(left).min(LONGEST_WAIT)).await;
                }
            }
            #[cfg(test)]
            Self::Manual(now) => {
                if now
                    .clone()
                    .wait_for(|now| *now >= deadline_ms)
                    .await
                    .is_err()
                {
                    // The test dropped its handle, so this clock never moves again.
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt as _;
    use std::pin::pin;

    #[tokio::test]
    async fn a_wait_ends_at_its_deadline_and_not_before() {
        let (move_to, now) = tokio::sync::watch::channel(10);
        let clock = Clock::Manual(now);
        clock.wait_until(10).await;
        let mut wait = pin!(clock.wait_until(20));
        assert!(wait.as_mut().now_or_never().is_none());
        move_to.send_replace(19);
        assert!(wait.as_mut().now_or_never().is_none());
        move_to.send_replace(25);
        assert!(wait.as_mut().now_or_never().is_some());
        assert_eq!(clock.now_ms(), 25);
    }

    #[tokio::test]
    async fn the_system_clock_is_after_the_first_release_and_past_deadlines_do_not_wait() {
        let now = Clock::System.now_ms();
        assert!(now > 1_700_000_000_000);
        Clock::System.wait_until(now).await;
    }
}
