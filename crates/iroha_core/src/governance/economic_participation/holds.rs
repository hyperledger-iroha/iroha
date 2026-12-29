//! Exact-slot civic bond diagnostics and a proposed expiry rule for review.
//!
//! Only [`pending_slots`] reads the live anonymous family. The review model
//! has no World or execution interface and never releases a real bond.

use super::*;
use crate::governance::parliament_anonymous::{
    AnonymousGenerationStatusV1, AnonymousParliamentAttemptStateV1,
};
use iroha_data_model::governance::types::GovernanceAttemptId;

/// Pending slots retaining the caller's bond. A sealed seat in a different
/// generation does not imply membership in the waiting candidate snapshot.
#[must_use]
pub fn pending_slots(attempt: &AnonymousParliamentAttemptStateV1, member: &AccountId) -> Vec<u64> {
    if !attempt.retains_citizenship_bond(member) {
        return Vec::new();
    }
    attempt
        .generations()
        .iter()
        .filter(|generation| {
            matches!(
                generation.status(),
                AnonymousGenerationStatusV1::AwaitingPulse
            ) && generation.candidates().binary_search(member).is_ok()
        })
        .map(|generation| generation.slot())
        .collect()
}

/// Review outcome for a single independently retained request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::WaitStatusV1")]
pub enum WaitStatusV1 {
    /// Exact-slot result has not arrived.
    Pending,
    /// The exact result was available. Its actual draw still owns the hold.
    Ready,
    /// Proposed terminal expiry, without a replacement draw.
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::Request")]
struct Request {
    slot: u64,
    expires: Option<u64>,
    redraws_used: u32,
    status: WaitStatusV1,
}

/// Counterfactual review for one citizen's cross-attempt collateral. The
/// installed rule is `None`. No operation resets the per-attempt retry cost,
/// changes a slot, or opens another request for an expired attempt.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::governance::economic_participation::HoldReviewV1")]
pub struct HoldReviewV1(BTreeMap<GovernanceAttemptId, Request>);

impl HoldReviewV1 {
    /// Freeze an exact-slot request and any proposed wait bound.
    ///
    /// # Errors
    /// Refuses duplicate attempts, invalid clocks or a missing candidate.
    pub fn register(
        &mut self,
        attempt: &AnonymousParliamentAttemptStateV1,
        member: &AccountId,
        max_wait: Option<u64>,
    ) -> Result<()> {
        let id = attempt.attempt().id;
        if self.0.contains_key(&id) {
            return Err(Error::Duplicate);
        }
        let slots = pending_slots(attempt, member);
        let [slot] = slots.as_slice() else {
            return Err(Error::Evidence);
        };
        let expires = match max_wait {
            None => None,
            Some(0) => return Err(Error::InvalidTerms),
            Some(n) => Some(slot.checked_add(n).ok_or(Error::Overflow)?),
        };
        let redraws_used = attempt
            .randomness_redraws_used()
            .map_err(|_| Error::Overflow)?;
        self.0.insert(
            id,
            Request {
                slot: *slot,
                expires,
                redraws_used,
                status: WaitStatusV1::Pending,
            },
        );
        Ok(())
    }

    /// Model a pass with the exact committed pulse height, when present.
    /// Even on the final block an available result takes precedence.
    ///
    /// # Errors
    /// Refuses an unknown attempt, nonmatching pulse or terminal transition.
    pub fn observe(
        &mut self,
        id: GovernanceAttemptId,
        height: u64,
        pulse: Option<u64>,
    ) -> Result<WaitStatusV1> {
        let request = self.0.get_mut(&id).ok_or(Error::Evidence)?;
        if request.status != WaitStatusV1::Pending {
            return Err(Error::Closed);
        }
        if let Some(slot) = pulse {
            if slot != request.slot || height < slot {
                return Err(Error::Stale);
            }
            request.status = WaitStatusV1::Ready;
        } else if request.expires.is_some_and(|end| height >= end) {
            request.status = WaitStatusV1::Expired;
        }
        Ok(request.status)
    }

    /// Number of independent obligations still holding this bond in the model.
    #[must_use]
    pub fn retained(&self) -> usize {
        self.0
            .values()
            .filter(|row| row.status != WaitStatusV1::Expired)
            .count()
    }

    /// Frozen redraw units, including those spent before an expiry.
    #[must_use]
    pub fn redraws_used(&self, id: GovernanceAttemptId) -> Option<u32> {
        self.0.get(&id).map(|row| row.redraws_used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(status: WaitStatusV1) -> &'static str {
        match status {
            WaitStatusV1::Pending => "pending",
            WaitStatusV1::Ready => "ready",
            WaitStatusV1::Expired => "expired",
        }
    }

    #[test]
    fn pulse_observations_match_lean_boundary_cases() {
        let id = GovernanceAttemptId::new([1; 32]);
        let other = GovernanceAttemptId::new([2; 32]);
        let held = Request {
            slot: 29,
            expires: None,
            redraws_used: 1,
            status: WaitStatusV1::Pending,
        };
        let mut rows = String::from("status\texpires\theight\tabsent\t18\t19\t20\n");
        for status in [
            WaitStatusV1::Pending,
            WaitStatusV1::Ready,
            WaitStatusV1::Expired,
        ] {
            for expires in [None, Some(31)] {
                let original = Request {
                    slot: 19,
                    expires,
                    redraws_used: 2,
                    status,
                };
                for height in [18, 19, 30, 31, 32] {
                    let mut cells = vec![
                        label(status).to_owned(),
                        expires.map_or_else(|| "-".to_owned(), |n| n.to_string()),
                        height.to_string(),
                    ];
                    for pulse in [None, Some(18), Some(19), Some(20)] {
                        let mut table =
                            HoldReviewV1(BTreeMap::from([(id, original), (other, held)]));
                        let result = table.observe(id, height, pulse);
                        let actual = match result {
                            Ok(phase) => label(phase),
                            Err(Error::Stale) => "stale",
                            Err(Error::Closed) => "closed",
                            Err(error) => panic!("unexpected refusal {error:?}"),
                        };
                        assert_eq!(
                            table.0[&id],
                            Request {
                                status: result.unwrap_or(status),
                                ..original
                            }
                        );
                        assert_eq!(table.0[&other], held);
                        assert!(table.retained() >= 1);
                        cells.push(actual.to_owned());
                    }
                    rows.push_str(&cells.join("\t"));
                    rows.push('\n');
                }
            }
        }
        assert_eq!(
            rows,
            include_str!("../../../../../fixtures/governance/parliament_civic_pulse.tsv")
        );
    }
}
