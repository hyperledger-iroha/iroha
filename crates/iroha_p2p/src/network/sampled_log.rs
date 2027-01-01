//! Bounded logging of events that anybody can cause without an identity.
use std::sync::{LazyLock, Mutex, PoisonError};

use tokio::time::Duration;

use crate::sampler::LogSampler;

/// A sampler that all connections of the process share.
pub(crate) struct SharedSampler(LazyLock<Mutex<LogSampler>>);

impl SharedSampler {
    pub(crate) const fn new() -> Self {
        Self(LazyLock::new(|| Mutex::new(LogSampler::new())))
    }

    /// Return the number of suppressed lines if one is due. At most one is due each second.
    pub(crate) fn should_log(&self) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .should_log(Duration::from_secs(1))
    }
}

/// Warn at most once a second at this place in the code, so that a stranger cannot fill the disk.
macro_rules! warn_sampled {
    ($($event:tt)+) => {{
        static SAMPLER: $crate::network::sampled_log::SharedSampler =
            $crate::network::sampled_log::SharedSampler::new();
        if let Some(suppressed) = SAMPLER.should_log() {
            iroha_logger::warn!(suppressed, $($event)+);
        }
    }};
}
pub(crate) use warn_sampled;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn one_line_a_second_counts_the_suppressed_ones() {
        static SAMPLER: SharedSampler = SharedSampler::new();
        assert_eq!(SAMPLER.should_log(), Some(0));
        for _ in 0..1000 {
            assert_eq!(SAMPLER.should_log(), None);
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(SAMPLER.should_log(), Some(1000));
    }
}
