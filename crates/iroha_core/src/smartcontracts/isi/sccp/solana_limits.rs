//! Limits of a source chain whose events Taira's own validators attest (`specs/sccp.md` §4.13.6).
//!
//! Core verifies every other source chain from that chain's signatures. An attested event is
//! only as good as the Solana endpoints of the validators that signed it, and a false one cannot
//! be proven later. These rules bound what one false event can take, and leave the fast pause the
//! time to act before anything is released.

use iroha_data_model::sccp::risk::SccpRiskV1;

use super::risk::{DAY_MS, rotate};

/// Liability time between the proof of an attested event and the release it allows.
pub(super) const RELEASE_DELAY_MS: u64 = DAY_MS;

/// What a revision may release within a liability day and the day before it: a tenth of its cap.
pub(crate) fn daily_limit(cap: u128) -> u128 {
    cap / 10
}

/// When an event proven at liability time `proven` may release value.
pub(super) fn unlock(proven: u64) -> Option<u64> {
    proven.checked_add(RELEASE_DELAY_MS)
}

/// Whether `amount` may leave the escrow at liability time `now`, as a claim or as a refund.
///
/// A false void returns the lock of a transfer that was minted, so refunds count like claims.
/// Nothing is released before `unlock`, and the daily limit still holds after it.
pub(super) fn permits(
    risk: SccpRiskV1,
    now: u64,
    unlock: Option<u64>,
    cap: u128,
    amount: u128,
) -> bool {
    let (Some(risk), Some(unlock)) = (rotate(risk, now), unlock) else {
        return false;
    };
    now >= unlock
        && risk
            .released_previous
            .checked_add(risk.released_today)
            .and_then(|used| used.checked_add(amount))
            .is_some_and(|total| total <= daily_limit(cap))
}

/// Whether a transfer of `amount` could ever come back under [`permits`].
///
/// Taira refuses a larger lock, because neither its refund nor its redemption in one burn could
/// be released.
pub(super) fn returnable(cap: u128, amount: u128) -> bool {
    amount <= daily_limit(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: u128 = 1_000;

    #[test]
    fn nothing_leaves_before_the_delay() {
        let at = unlock(5).expect("a time");
        assert_eq!(at, 5 + DAY_MS);
        let risk = SccpRiskV1::default();
        assert!(!permits(risk, at - 1, Some(at), CAP, 1));
        assert!(permits(risk, at, Some(at), CAP, 1));
        assert!(!permits(risk, at, None, CAP, 1));
        assert_eq!(unlock(u64::MAX), None);
    }

    #[test]
    fn the_daily_limit_holds_after_the_delay() {
        let mut risk = SccpRiskV1::default();
        assert!(permits(risk, DAY_MS, Some(0), CAP, 100));
        assert!(!permits(risk, DAY_MS, Some(0), CAP, 101));
        // What left yesterday counts today, so no 24 hours release more than the limit.
        risk.release_day = 1;
        risk.released_today = 60;
        assert!(permits(risk, DAY_MS, Some(0), CAP, 40));
        assert!(!permits(risk, DAY_MS, Some(0), CAP, 41));
        assert!(!permits(risk, 2 * DAY_MS, Some(0), CAP, 41));
        assert!(permits(risk, 3 * DAY_MS, Some(0), CAP, 100));
        // A clock that went back releases nothing.
        assert!(!permits(risk, 0, Some(0), CAP, 1));
        risk.released_today = u128::MAX;
        assert!(!permits(risk, DAY_MS, Some(0), u128::MAX, 1));
    }

    #[test]
    fn a_lock_that_could_not_return_is_not_returnable() {
        assert!(returnable(CAP, 100));
        assert!(!returnable(CAP, 101));
        assert!(!returnable(9, 1));
    }
}
