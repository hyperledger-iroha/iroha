//! Authenticated priced-settlement operations shared by the Rust client and Torii.
//!
//! The endpoint is selected from a closed set. Implementing the request trait
//! cannot make the client sign a different path or change a transport limit.

use crate::route_catalog::private_settlement as routes;

/// One local APZ1 record and the shared APX1 record, including envelope overhead.
pub const PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1: usize = 24 * 1024 * 1024;
/// The full barrier budget covers the manifest and catalog. Reserve another
/// 512 KiB for the certificate, framing and up to 32 signed auditor approvals.
pub const PRICED_PREPARE_REQUEST_MAX_BYTES_V1: usize =
    iroha_data_model::nexus::PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1 + 512 * 1024;
/// Upper bound for a bundle, leg or pool selector including its Norito header.
pub const PRICED_SELECTOR_MAX_BYTES_V1: usize = 256;
/// Maximum bundle state plus its observation wrapper.
pub const PRICED_RESPONSE_MAX_BYTES_V1: usize = 4 * 1024 * 1024 + 1024;

/// Account-signed binary POST operations for a priced exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSwapRouteV1 {
    /// Store a local payment and shared pricing evidence.
    Availability,
    /// Check the evidence and approvals before staging one leg.
    Prepare,
    /// Check the committed registration before signing a vote.
    Commit,
    /// Read one public liquidity book head.
    Pool,
    /// Observe one sponsored priced bundle.
    Bundle,
}

impl PrivateSwapRouteV1 {
    /// Return the exact canonical path to sign.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Availability => routes::PRICED_AVAILABILITY_SHARE.path(),
            Self::Prepare => routes::PRICED_PREPARE_VOTE.path(),
            Self::Commit => routes::PRICED_COMMIT_VOTE.path(),
            Self::Pool => routes::PRICED_POOL.path(),
            Self::Bundle => routes::PRICED_BUNDLE.path(),
        }
    }

    /// Limit the complete canonical frame before signing or dispatch.
    #[must_use]
    pub const fn request_limit(self) -> usize {
        match self {
            Self::Availability => PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1,
            Self::Prepare => PRICED_PREPARE_REQUEST_MAX_BYTES_V1,
            Self::Commit | Self::Pool | Self::Bundle => PRICED_SELECTOR_MAX_BYTES_V1,
        }
    }
}

/// Bind a canonical operation to its response without depending on a node runtime.
pub trait PrivateSwapRequestV1: norito::core::NoritoSerialize {
    /// Expected canonical response. Its semantic bindings must still be verified.
    type Response: norito::core::NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de>;
    /// One immutable protocol operation.
    const ROUTE: PrivateSwapRouteV1;
}

#[cfg(test)]
mod tests {
    use super::{PrivateSwapRouteV1::*, *};

    #[test]
    fn only_uploads_receive_the_large_body_budget() {
        const { assert!(PRICED_PREPARE_REQUEST_MAX_BYTES_V1 < PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1) };
        for (route, suffix, limit) in [
            (
                Availability,
                "availability-shares",
                PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1,
            ),
            (
                Prepare,
                "prepare-votes",
                PRICED_PREPARE_REQUEST_MAX_BYTES_V1,
            ),
            (Commit, "commit-votes", PRICED_SELECTOR_MAX_BYTES_V1),
            (Pool, "pool", PRICED_SELECTOR_MAX_BYTES_V1),
            (Bundle, "bundle", PRICED_SELECTOR_MAX_BYTES_V1),
        ] {
            assert_eq!(route.path(), format!("/v1/nexus/private-swaps/{suffix}"));
            assert_eq!(route.request_limit(), limit);
        }
    }
}
