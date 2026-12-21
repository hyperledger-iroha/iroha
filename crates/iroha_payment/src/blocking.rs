//! Typed context failures shared by clients of the transaction workflow.
use thiserror::Error;

/// Tokio runtime kind in which a blocking SDK call was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsyncRuntimeFlavor {
    /// A Tokio current-thread runtime.
    CurrentThread,
    /// A Tokio multi-thread runtime.
    MultiThread,
    /// A future Tokio runtime kind unknown to this SDK release.
    Unknown,
}

impl std::fmt::Display for AsyncRuntimeFlavor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::CurrentThread => "current-thread",
            Self::MultiThread => "multi-thread",
            Self::Unknown => "unknown",
        })
    }
}

/// Structured failure returned when a blocking SDK call cannot run safely.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum BlockingCallError {
    /// The caller is already executing inside a Tokio runtime.
    #[error("blocking Iroha SDK call rejected inside a Tokio {flavor} runtime")]
    AsyncRuntime {
        /// Runtime kind observed by the SDK.
        flavor: AsyncRuntimeFlavor,
    },
    /// The facade runtime has already shut down.
    #[error("blocking Iroha SDK runtime is unavailable")]
    RuntimeUnavailable,
}

impl BlockingCallError {
    /// Return the runtime kind for an async-context rejection.
    #[must_use]
    pub const fn async_runtime_flavor(self) -> Option<AsyncRuntimeFlavor> {
        match self {
            Self::AsyncRuntime { flavor } => Some(flavor),
            Self::RuntimeUnavailable => None,
        }
    }
}
