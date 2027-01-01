//! Count completed work on the validating test thread. No digest is stored.

use super::SignedBlock;

/// Sites in validation order. Original parent preparation precedes expansion.
#[derive(Clone, Copy)]
pub(crate) enum Site {
    /// Original proposal, before any lane expansion.
    Original,
    /// Context check and ordered lazy fold.
    Static,
    /// Physical routing against the pristine overlay.
    Pristine,
    /// Recheck after the overlay's start hooks.
    Staged,
    /// First check on the output producer's owner.
    Output,
    /// Original parent service authentication.
    Parent,
}

/// Computed contexts, reused contexts, computed roots and reused roots.
type Counts = [usize; 4];

std::thread_local! {
    /// Independent validators on other test threads cannot contribute.
    static COUNTS: std::cell::Cell<[Counts; 6]> = const { std::cell::Cell::new([[0; 4]; 6]) };
}

/// Record only work actually completed at this site.
pub(crate) fn note(site: Site, work: Counts) {
    let mut counts = COUNTS.get();
    for (total, count) in counts[site as usize].iter_mut().zip(work) {
        *total += count;
    }
    COUNTS.set(counts);
}

/// Attribute just the model operations inside one synchronous check.
pub(crate) struct ModelCheck(Site, Counts);

impl ModelCheck {
    /// Start a difference without consuming any other traversal probe.
    pub(crate) fn start(site: Site) -> Self {
        Self(site, SignedBlock::commitment_counts_for_tests())
    }
}

impl Drop for ModelCheck {
    fn drop(&mut self) {
        let now = SignedBlock::commitment_counts_for_tests();
        note(self.0, std::array::from_fn(|i| now[i] - self.1[i]));
    }
}

/// Return this validation's work and start the next one with empty counters.
pub(crate) fn take() -> [Counts; 6] {
    COUNTS.replace([[0; 4]; 6])
}
