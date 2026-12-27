//! The test harness and standalone socket tests share this policy. Keep it std-only
//! so that lower-level test targets can include it without linking a node.
use std::env;

/// Test-only switch that turns a sandbox-related network skip into a test failure.
pub const REQUIRE_NETWORK_ENV: &str = "IROHA_TEST_REQUIRE_NETWORK";
/// Whether a denied local network may be skipped in this test run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkStartRequirement {
    /// A developer sandbox may deny socket access.
    Optional,
    /// A real network is required for the test to pass.
    Required,
}
/// Interpret the test runner's network requirement.
///
/// # Errors
///
/// Reject unrecognized values so a misspelled requirement cannot disable coverage.
pub fn parse_network_start_requirement(
    raw: Option<&str>,
) -> Result<NetworkStartRequirement, String> {
    let Some(raw) = raw else {
        return Ok(NetworkStartRequirement::Optional);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(NetworkStartRequirement::Required),
        "0" | "false" | "no" | "off" => Ok(NetworkStartRequirement::Optional),
        _ => Err(format!(
            "{REQUIRE_NETWORK_ENV} must be one of 1, true, yes, on, 0, false, no, or off; got {raw:?}"
        )),
    }
}
/// Read the network requirement for the current invocation.
///
/// # Errors
///
/// Reject malformed values, including non-UTF-8 input.
pub fn network_start_requirement() -> Result<NetworkStartRequirement, String> {
    match env::var(REQUIRE_NETWORK_ENV) {
        Ok(raw) => parse_network_start_requirement(Some(&raw)),
        Err(env::VarError::NotPresent) => parse_network_start_requirement(None),
        Err(env::VarError::NotUnicode(_)) => {
            Err(format!("{REQUIRE_NETWORK_ENV} must contain valid UTF-8"))
        }
    }
}

/// Permit a sandbox skip only if the test runner explicitly allows it or uses the default.
#[cfg(test)]
#[track_caller]
pub(crate) fn assert_network_optional(reason: impl std::fmt::Display) {
    assert_network_optional_for(network_start_requirement(), reason);
}

#[cfg(test)]
#[track_caller]
pub(crate) fn assert_network_optional_for(
    requirement: Result<NetworkStartRequirement, String>,
    reason: impl std::fmt::Display,
) {
    match requirement {
        Ok(NetworkStartRequirement::Optional) => {}
        Ok(NetworkStartRequirement::Required) => {
            panic!("{REQUIRE_NETWORK_ENV}=1 requires a real network: {reason}")
        }
        Err(error) => panic!("{error}: {reason}"),
    }
}
