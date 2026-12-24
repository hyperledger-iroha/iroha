//! How long a relay waits for its circuits when it ends.
use super::ConfigError;
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::time::Duration;

/// A supervisor kills a relay that takes much longer, and with it the records
/// that the wait is meant to protect.
const DRAIN_TIMEOUT_MAX_MILLIS: u64 = 600_000;

fn default_drain_timeout_millis() -> u64 {
    10_000
}

/// Settings of an orderly shutdown.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct ShutdownConfig {
    /// Time that open circuits have to complete the work in progress. Zero ends
    /// that work at once. Every circuit still completes its own records.
    #[norito(default = "default_drain_timeout_millis")]
    pub drain_timeout_millis: u64,
}
impl Default for ShutdownConfig {
    fn default() -> Self {
        Self {
            drain_timeout_millis: default_drain_timeout_millis(),
        }
    }
}
impl ShutdownConfig {
    /// Check the settings.
    ///
    /// # Errors
    /// Refuses a drain time above ten minutes.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.drain_timeout_millis > DRAIN_TIMEOUT_MAX_MILLIS {
            return Err(ConfigError::Shutdown(format!(
                "shutdown.drain_timeout_millis is {}; it must be at most {DRAIN_TIMEOUT_MAX_MILLIS}",
                self.drain_timeout_millis
            )));
        }
        Ok(())
    }
    /// Time that open circuits have to complete the work in progress.
    #[must_use]
    pub const fn drain_timeout(&self) -> Duration {
        Duration::from_millis(self.drain_timeout_millis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circuits_have_ten_seconds_unless_the_operator_says_otherwise() {
        let config: ShutdownConfig = norito::json::from_str("{}").expect("empty settings");
        assert_eq!(config, ShutdownConfig::default());
        assert_eq!(config.drain_timeout(), Duration::from_secs(10));
        config.validate().expect("the default is valid");
        norito::json::from_str::<ShutdownConfig>(r#"{"drain_timeout_secs": 5}"#)
            .expect_err("a misspelled setting must not be ignored");
    }

    #[test]
    fn the_drain_time_is_bounded() {
        for (millis, valid) in [
            (0, true),
            (DRAIN_TIMEOUT_MAX_MILLIS, true),
            (DRAIN_TIMEOUT_MAX_MILLIS + 1, false),
            (u64::MAX, false),
        ] {
            let config = ShutdownConfig {
                drain_timeout_millis: millis,
            };
            assert_eq!(config.validate().is_ok(), valid, "{millis}");
        }
    }
}
