//! Authenticated priced-settlement operations shared by the Rust client and Torii.
//!
//! The endpoint is selected from a closed set. Implementing the request trait
//! cannot make the client sign a different path or change a transport limit.

use std::collections::BTreeSet;

use iroha_data_model::nexus::{
    PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
};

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

/// Counts one committee's verified replies to one priced operation.
///
/// A certificate carries three members' signatures over one body. A sponsor
/// refuses a reply that differs from its own request before counting it, but it
/// cannot derive every signed field: a member alone reads the retention height
/// of an availability share from its committed state. Replies are therefore
/// grouped by the body they certify, and only three members' replies over one
/// body are a quorum. With at most one faulty member of four, a reply over any
/// other body neither completes nor blocks the honest members' quorum.
#[derive(Clone, Debug)]
pub struct PrivateSwapTallyV1<B, T> {
    waiting: BTreeSet<usize>,
    groups: Vec<(B, Vec<(usize, T)>)>,
}

impl<B, T> Default for PrivateSwapTallyV1<B, T> {
    fn default() -> Self {
        Self {
            waiting: (0..PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1).collect(),
            groups: Vec::new(),
        }
    }
}

impl<B: PartialEq, T> PrivateSwapTallyV1<B, T> {
    const QUORUM: usize = PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1 as usize;

    /// Count the verified reply of the member at roster index `index`, which
    /// certifies `body`.
    ///
    /// Returns the replies of the first three members that certified one body,
    /// in roster order, when this reply completes them. Only a member's first
    /// answer counts.
    pub fn count(&mut self, index: usize, body: B, reply: T) -> Option<Vec<(usize, T)>> {
        if !self.waiting.remove(&index) {
            return None;
        }
        let at = self
            .groups
            .iter()
            .position(|(certified, _)| *certified == body)
            .unwrap_or_else(|| {
                self.groups.push((body, Vec::with_capacity(Self::QUORUM)));
                self.groups.len() - 1
            });
        let replies = &mut self.groups[at].1;
        replies.push((index, reply));
        if replies.len() < Self::QUORUM {
            return None;
        }
        let (_, mut quorum) = self.groups.swap_remove(at);
        quorum.sort_unstable_by_key(|(index, _)| *index);
        Some(quorum)
    }

    /// Record that the member at `index` gave no countable reply.
    pub fn exclude(&mut self, index: usize) {
        self.waiting.remove(&index);
    }

    /// Whether the members still to answer can complete a quorum for some body.
    #[must_use]
    pub fn can_complete(&self) -> bool {
        self.leading() + self.waiting.len() >= Self::QUORUM
    }

    /// The most members counted so far for one body.
    #[must_use]
    pub fn leading(&self) -> usize {
        let largest = self.groups.iter().map(|(_, replies)| replies.len()).max();
        largest.unwrap_or(0)
    }

    /// How many different bodies the counted replies certify.
    #[must_use]
    pub fn bodies(&self) -> usize {
        self.groups.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{PrivateSwapRouteV1::*, *};

    #[test]
    fn a_tally_completes_only_three_members_over_one_body() {
        // One member certifies another body, at every position in the arrival order.
        for faulty in 0..4 {
            for position in 0..4 {
                let mut order: Vec<_> = (0..4).filter(|index| *index != faulty).rev().collect();
                order.insert(position, faulty);
                let mut tally = PrivateSwapTallyV1::default();
                let mut quorum = None;
                for index in order {
                    assert!(quorum.is_none() && tally.can_complete());
                    quorum = tally.count(index, if index == faulty { 'x' } else { 'b' }, index);
                    if quorum.is_some() {
                        break;
                    }
                }
                let honest: Vec<_> = (0..4)
                    .filter(|index| *index != faulty)
                    .map(|index| (index, index))
                    .collect();
                assert_eq!(quorum, Some(honest));
            }
        }
    }

    #[test]
    fn a_tally_stops_when_no_body_can_reach_three_members() {
        // Two members against two others, then one split and one missing answer.
        let mut split = PrivateSwapTallyV1::default();
        for (index, body) in [(0, 'a'), (1, 'b'), (2, 'a')] {
            assert_eq!(split.count(index, body, ()), None);
            assert!(split.can_complete());
        }
        assert_eq!((split.leading(), split.bodies()), (2, 2));
        assert_eq!(split.count(3, 'b', ()), None);
        assert!(!split.can_complete());
        assert_eq!((split.leading(), split.bodies()), (2, 2));

        let mut missing = PrivateSwapTallyV1::default();
        assert_eq!(missing.count(0, 'a', ()), None);
        assert_eq!(missing.count(1, 'b', ()), None);
        assert!(missing.can_complete());
        missing.exclude(2);
        assert!(!missing.can_complete());

        let mut unavailable = PrivateSwapTallyV1::<char, ()>::default();
        unavailable.exclude(1);
        assert!(unavailable.can_complete());
        unavailable.exclude(3);
        assert!(!unavailable.can_complete());
        assert_eq!((unavailable.leading(), unavailable.bodies()), (0, 0));
    }

    #[test]
    fn a_tally_counts_only_the_first_answer_of_a_roster_member() {
        let mut tally = PrivateSwapTallyV1::default();
        assert_eq!(tally.count(0, 'a', 1), None);
        assert_eq!(tally.count(0, 'a', 2), None);
        assert_eq!(tally.count(4, 'a', 3), None);
        tally.exclude(1);
        assert_eq!(tally.count(1, 'a', 4), None);
        assert_eq!(tally.count(3, 'a', 5), None);
        assert_eq!(tally.count(2, 'a', 6), Some(vec![(0, 1), (2, 6), (3, 5)]));
    }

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
