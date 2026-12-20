//! Scheduling hints for a finite sweep of authenticated epoch boundaries.
//! Each probe and each handoff visit consumes one source-height allowance.
//! The original handoff itself is authenticated only by the usual route visit.

/// A probe reads the certified epoch interval. An offer discovers a handoff at its own height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoundaryStep {
    Probe(u64),
    Offer(u64),
}

/// Captured tip and one next action, independent of the number of historical epochs.
pub(super) struct BoundaryScan {
    through: u64,
    next: Option<BoundaryStep>,
}

impl BoundaryScan {
    pub(super) fn new(through: u64, completed: Option<u64>) -> Self {
        let next = completed
            .unwrap_or(1)
            .max(1)
            .checked_add(1)
            .filter(|height| *height <= through)
            .map(BoundaryStep::Probe);
        Self { through, next }
    }

    // H2 may be inside the genesis epoch. Every subsequent probe must begin a
    // new epoch. A refusal, inconsistent interval or partial final epoch leaves
    // the remaining heights to ordinary authenticated discovery, starting at H2.
    pub(super) fn step(
        &mut self,
        mut bounds: impl FnMut(u64) -> Option<(u64, u64)>,
    ) -> Option<BoundaryStep> {
        let step = self.next.take()?;
        self.next = match step {
            BoundaryStep::Probe(height) => bounds(height)
                .filter(|&(first, last)| {
                    (first == height || (height == 2 && first == 1))
                        && height <= last
                        && last <= self.through
                })
                .map(|(_, last)| BoundaryStep::Offer(last)),
            BoundaryStep::Offer(height) => height
                .checked_add(1)
                .filter(|next| *next <= self.through)
                .map(BoundaryStep::Probe),
        };
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_restart_walk_can_offer_the_first_handoff_without_reading_the_tail() {
        let mut scan = BoundaryScan::new(u64::MAX, None);
        let mut reads = 0;
        for index in 0..10_000u64 {
            let height = index + 2;
            let step = scan.step(|probe| {
                reads += 1;
                assert_eq!(probe, height);
                Some((height, height))
            });
            assert_eq!(step, Some(BoundaryStep::Probe(height)));
            // This is a separate scheduling turn even with a one-height budget.
            assert_eq!(
                scan.step(|_| unreachable!()),
                Some(BoundaryStep::Offer(height))
            );
            assert_eq!(reads, index + 1);
        }
    }

    #[test]
    fn exhausted_or_refused_boundary_walk_leaves_work_to_the_ordinary_sweep() {
        for bounds in [
            None,
            Some((0, 2)),
            Some((3, 4)),
            Some((1, 1)),
            Some((1, 11)),
        ] {
            let mut scan = BoundaryScan::new(10, None);
            assert_eq!(scan.step(|_| bounds), Some(BoundaryStep::Probe(2)));
            assert_eq!(scan.step(|_| unreachable!()), None);
        }
        let mut scan = BoundaryScan::new(10, Some(6));
        assert_eq!(scan.step(|_| Some((6, 9))), Some(BoundaryStep::Probe(7)));
        assert_eq!(scan.step(|_| unreachable!()), None, "overlapping epoch");
        for (tip, completed) in [(1, None), (10, Some(10)), (u64::MAX, Some(u64::MAX))] {
            assert_eq!(
                BoundaryScan::new(tip, completed).step(|_| unreachable!()),
                None
            );
        }
    }

    #[test]
    fn restart_replays_unconfirmed_boundary_and_handles_the_last_height() {
        let mut scan = BoundaryScan::new(16, None);
        assert_eq!(scan.step(|_| Some((1, 8))), Some(BoundaryStep::Probe(2)));
        // A crash between the probe and the offer confers no completion.
        let mut restored = BoundaryScan::new(24, None);
        assert_eq!(
            restored.step(|_| Some((1, 8))),
            Some(BoundaryStep::Probe(2))
        );
        assert_eq!(
            restored.step(|_| unreachable!()),
            Some(BoundaryStep::Offer(8))
        );
        let mut end = BoundaryScan::new(u64::MAX, Some(u64::MAX - 1));
        assert_eq!(
            end.step(|h| Some((h, h))),
            Some(BoundaryStep::Probe(u64::MAX))
        );
        assert_eq!(
            end.step(|_| unreachable!()),
            Some(BoundaryStep::Offer(u64::MAX))
        );
        assert_eq!(end.step(|_| unreachable!()), None);
    }
}
