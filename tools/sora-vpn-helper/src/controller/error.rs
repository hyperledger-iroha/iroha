//! Errors of the controller and its child processes.

use std::io;

use sora_vpn_helper::{payment::PaymentError, routes::RouteError, tunnel::CircuitError};
use thiserror::Error;

/// Reason for which an action failed.
///
/// The text reaches the terminal of the user and the status of the session. It never contains text
/// that the relay chose.
#[derive(Debug, Error)]
pub(crate) enum ControllerError {
    #[error("connect payload is required")]
    MissingPayload,
    #[error("invalid connect payload: {0}")]
    InvalidPayload(String),
    #[error("invalid relay address: {0}")]
    InvalidMultiaddr(String),
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    State(String),
    /// A command may still be running. No other command may be started, and nothing may be undone.
    #[error("privileged system-command custody is uncertain: {0}")]
    CommandCustody(String),
    #[error(transparent)]
    Route(#[from] RouteError),
    #[error(transparent)]
    Circuit(#[from] CircuitError),
    #[error(transparent)]
    Payment(#[from] PaymentError),
}

impl From<nix::errno::Errno> for ControllerError {
    fn from(error: nix::errno::Errno) -> Self {
        Self::Io(error.into())
    }
}

/// Combine what went wrong here with what a child process reported before it ended.
///
/// Without an error of its own the caller has only seen that the process ended.
pub(crate) fn explain(
    error: Option<ControllerError>,
    process: &str,
    report: Option<String>,
) -> ControllerError {
    match (error, report) {
        (None, Some(report)) => ControllerError::State(report),
        (None, None) => ControllerError::State(format!("{process} ended without giving a reason")),
        // The first error may only be a consequence of what the process reports.
        (Some(error), Some(report)) => {
            ControllerError::State(format!("{error} ({process}: {report})"))
        }
        (Some(error), None) => error,
    }
}

/// Shorthand for the error that most checks return.
pub(crate) fn refused<T>(text: impl Into<String>) -> Result<T, ControllerError> {
    Err(ControllerError::State(text.into()))
}

/// Shorthand for a refused connect payload.
pub(crate) fn invalid<T>(text: impl Into<String>) -> Result<T, ControllerError> {
    Err(ControllerError::InvalidPayload(text.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_of_a_process_explains_an_error() {
        let error = || Some(ControllerError::State("it was slow".to_owned()));
        let report = || Some("no route".to_owned());
        for (error, report, expected) in [
            (None, report(), "no route"),
            (None, None, "the worker ended without giving a reason"),
            (error(), report(), "it was slow (the worker: no route)"),
            (error(), None, "it was slow"),
        ] {
            assert_eq!(explain(error, "the worker", report).to_string(), expected);
        }
    }

    #[test]
    fn a_failed_system_call_keeps_its_number() {
        let error = ControllerError::from(nix::errno::Errno::EPERM);
        assert!(matches!(
            error,
            ControllerError::Io(error) if error.raw_os_error() == Some(nix::libc::EPERM)
        ));
    }
}
