//! What an optional `SoraFS` service does when it cannot go on.
//!
//! The supervisor ends the whole node when a child returns or panics. Nodes that serve
//! `SoraFS` can also validate blocks, and they all read the same finalized records. A service
//! that ended the node over one record could therefore stop many validators at once. A service
//! repeats work that is safe to repeat, with a growing pause. Otherwise it stops alone and
//! leaves consensus running.
use iroha_futures::supervisor::ShutdownSignal;
use std::{fmt::Display, time::Duration};

/// Longest pause between attempts of a failing service.
pub(crate) const MAX_RETRY_PAUSE: Duration = Duration::from_secs(60);
/// How often the log repeats that a service has stopped.
const STOPPED_NOTICE_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Pause after `failures` attempts failed in a row: the ordinary interval, doubled each time.
/// It never drops below that interval.
pub(crate) fn retry_pause(interval: Duration, failures: u32) -> Duration {
    interval
        .saturating_mul(1 << failures.min(16))
        .min(MAX_RETRY_PAUSE)
        .max(interval)
}

/// Keep the task of a stopped service alive until shutdown and keep reporting the reason.
///
/// The service itself does nothing more. Only a restart starts it again.
pub(crate) async fn stopped_until_shutdown(
    service: &'static str,
    reason: impl Display,
    shutdown_signal: &ShutdownSignal,
) {
    let reason = reason.to_string();
    let mut notice = tokio::time::interval(STOPPED_NOTICE_INTERVAL);
    loop {
        tokio::select! {
            biased;
            () = shutdown_signal.receive() => return,
            _ = notice.tick() => iroha_logger::error!(
                service,
                %reason,
                "SoraFS service stopped, repair the cause and restart the node"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_doubles_up_to_a_minute_and_never_undercuts_the_interval() {
        let second = Duration::from_secs(1);
        assert_eq!(
            [1, 2, 3, 6, 7, u32::MAX].map(|failures| retry_pause(second, failures).as_secs()),
            [2, 4, 8, 60, 60, 60]
        );
        let slow = Duration::from_secs(300);
        assert_eq!(retry_pause(slow, 1), slow);
        assert_eq!(retry_pause(Duration::MAX, 5), Duration::MAX);
    }

    #[tokio::test]
    async fn a_stopped_service_leaves_the_node_running_until_shutdown() {
        let shutdown = ShutdownSignal::new();
        let signal = shutdown.clone();
        let task = tokio::spawn(async move {
            stopped_until_shutdown("test", "refused record", &signal).await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!task.is_finished());
        assert!(
            !shutdown.is_sent(),
            "a stopped service never ends the node itself"
        );
        shutdown.send();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("shutdown is observed")
            .expect("the task does not panic");
    }
}
