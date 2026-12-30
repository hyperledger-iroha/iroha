//! Failures reported by the backend.
use iroha_data_model::soranet::vpn_packet::VpnPacketFramingError;
use std::io;
use thiserror::Error;

/// A failure that ends a session or keeps the daemon from starting.
#[derive(Debug, Error)]
pub enum BackendError {
    /// Configuration or a peer request is outside the accepted corridor.
    #[error("invalid backend config: {0}")]
    InvalidConfig(String),
    /// Text is not an address with a prefix length.
    #[error("invalid cidr: {0}")]
    InvalidCidr(String),
    /// The operating system refused an operation.
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    /// The relay sent a packet length outside the tunnel corridor.
    #[error(transparent)]
    Framing(#[from] VpnPacketFramingError),
    /// The backend cannot continue safely from its current state.
    #[error("backend state error: {0}")]
    State(String),
    /// A trusted host command failed.
    #[error("{program} {arguments} failed ({status}): {detail}")]
    CommandFailed {
        /// Command name.
        program: String,
        /// Joined arguments.
        arguments: String,
        /// Rendered exit status.
        status: String,
        /// Numeric exit status, absent after a signal.
        exit_code: Option<i32>,
        /// Standard error output.
        detail: String,
    },
}
