//! Durable account workflows and native payments shared by Rust and the mobile bridges.

use std::time::Duration;
pub mod blocking;
pub mod client;
pub mod compatibility;
pub mod error;
pub mod media;
#[cfg(any(test, feature = "mobile"))]
pub mod mobile;
mod payment_mutation_guard;
pub mod query;
pub mod transaction_dispatch_error;
pub mod workflow;
pub use error::{
    ApiError, ApiErrorDetails, CanonicalDecodeFailure, Error, NativeFinalityDecodeFailure, Result,
    StatusFailureReason, TransactionPreparationError, TransactionSigningError, TransportErrorKind,
};

/// Default time-to-live for transactions submitted via the client API.
pub use iroha_data_model::transaction::DEFAULT_TRANSACTION_TIME_TO_LIVE;
/// Mandatory lifetime of one signed query request.
///
/// Query requests are one-shot and are never automatically re-signed on retry. The node rejects
/// requests whose lifetime exceeds its configured replay-retention window.
pub const DEFAULT_QUERY_TIME_TO_LIVE: Duration = Duration::from_secs(100);
/// Default timeout for waiting on transaction status updates.
pub const DEFAULT_TRANSACTION_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// Default timeout for Torii HTTP requests issued by the client.
///
/// This must remain above the Nexus routed/fanout HTTP budget so clients do
/// not abandon a request while Torii is still within its allowed route window.
pub const DEFAULT_TORII_REQUEST_TIMEOUT: Duration = Duration::from_secs(70);
/// Whether to add a random transaction nonce by default.
pub const DEFAULT_TRANSACTION_NONCE: bool = false;
