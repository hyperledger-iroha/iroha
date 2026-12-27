//! Timing of a member's first support transaction and the next block start.

/// Assumes the frozen window is already open at election. The epoch end
/// is inclusive, the support window end exclusive. At least one block
/// start after the carrier must still use the proposed committee.
pub(super) fn last_carrier(first: u64, last: u64, end: Option<u64>) -> Option<u64> {
    let final_start = last.min(end?.checked_sub(1)?);
    let carrier = final_start.checked_sub(1)?;
    (first != 0 && first <= carrier).then_some(carrier)
}

/// A missing newcomer requires one certified carrier before the first
/// usable block start. Earlier seats can have signed before handoff.
pub(super) fn earliest_start(
    first: u64,
    last: u64,
    end: Option<u64>,
    needs_carrier: bool,
) -> Option<u64> {
    let start = first.checked_add(u64::from(needs_carrier))?;
    (first != 0 && start <= last && start < end?).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_two_block_window_and_checked_endpoints() {
        assert_eq!(last_carrier(21, 30, Some(22)), None);
        assert_eq!(last_carrier(21, 30, Some(23)), Some(21));
        assert_eq!(last_carrier(21, 30, Some(35)), Some(29));
        assert_eq!(last_carrier(30, 30, Some(40)), None);
        assert_eq!(last_carrier(1, 4, None), None);
        assert_eq!(last_carrier(0, 4, Some(4)), None);
        assert_eq!(last_carrier(1, 4, Some(0)), None);
        assert_eq!(last_carrier(1, 4, Some(1)), None);
        let max = u64::MAX;
        assert_eq!(last_carrier(max - 2, max, Some(max)), Some(max - 2));
        assert_eq!(last_carrier(max - 1, max, Some(max)), None);
    }

    #[test]
    fn rehearsal_matches_enumeration_of_the_earliest_usable_start() {
        for first in 1..=32 {
            for last in 0..=32 {
                for end in 0..=32 {
                    let brute = (first..=last).rev().find(|&h| h < last && h + 1 < end);
                    assert_eq!(last_carrier(first, last, Some(end)), brute);
                }
            }
        }
    }

    #[test]
    fn first_start_respects_retained_support_and_new_seats() {
        for first in 1..=32 {
            for last in 0..=32 {
                for end in 0..=32 {
                    for needs_carrier in [false, true] {
                        let brute =
                            (first..=last).find(|&h| h < end && (!needs_carrier || first < h));
                        assert_eq!(earliest_start(first, last, Some(end), needs_carrier), brute);
                    }
                }
            }
        }
        assert_eq!(earliest_start(0, 30, Some(23), false), None);
        assert_eq!(earliest_start(21, 30, None, true), None);
        assert_eq!(
            earliest_start(u64::MAX, u64::MAX, Some(u64::MAX), true),
            None
        );
    }
}
