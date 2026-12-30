//! Clearing fixed-extent host staging for accelerator-owned private words.
//!
//! This owner clears its allocation on normal return and unwinding. Borrowed
//! caller storage and device allocations have separate owners. It intentionally
//! exposes no resizing operations after private values have been written.

#[cfg(test)]
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use std::{
    collections::TryReserveError,
    ops::{Deref, DerefMut},
};
use zeroize::Zeroize as _;

pub struct SecretWords(Vec<u64>);

impl SecretWords {
    pub fn zeroed(length: usize) -> Result<Self, TryReserveError> {
        let mut words = Vec::new();
        words.try_reserve_exact(length)?;
        words.resize(length, 0);
        Ok(Self(words))
    }

    pub fn copy_from(values: &[u64]) -> Result<Self, TryReserveError> {
        let mut words = Self::zeroed(values.len())?;
        words.copy_from_slice(values);
        Ok(words)
    }

    /// Restore the original allocation and take ownership of the replaced one.
    #[cfg(any(test, target_os = "macos"))]
    pub fn swap_with(&mut self, destination: &mut Vec<u64>) {
        std::mem::swap(&mut self.0, destination);
    }

    /// Transfer completed output to the caller's existing ownership boundary.
    pub fn into_vec(mut self) -> Vec<u64> {
        std::mem::take(&mut self.0)
    }
}

/// Allocate the outer output list before transferring any private allocation.
pub fn release_columns(columns: Vec<SecretWords>) -> Result<Vec<Vec<u64>>, TryReserveError> {
    let mut output = Vec::new();
    output.try_reserve_exact(columns.len())?;
    for column in columns {
        output.push(column.into_vec());
    }
    Ok(output)
}

impl Deref for SecretWords {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        &self.0
    }
}

impl DerefMut for SecretWords {
    fn deref_mut(&mut self) -> &mut [u64] {
        &mut self.0
    }
}

impl Drop for SecretWords {
    fn drop(&mut self) {
        self.0.as_mut_slice().zeroize();
        #[cfg(test)]
        observe_cleared_words(&self.0);
    }
}

#[cfg(test)]
pub fn observe_cleared_words(words: &[u64]) {
    if let Some(counts) = OBSERVATION.get() {
        let clean = words.iter().filter(|&&word| word == 0).count();
        // Publish a fault before the progress that a waiting test reads.
        counts
            .uncleared
            .fetch_add(words.len() - clean, Ordering::Release);
        counts.cleared.fetch_add(clean, Ordering::Release);
    }
}

#[cfg(test)]
#[derive(Default)]
struct ErasureCounts {
    cleared: AtomicUsize,
    uncleared: AtomicUsize,
}

#[cfg(test)]
std::thread_local! {
    // The counts are leaked: a device callback may outlive the staging thread.
    static OBSERVATION: Cell<Option<&'static ErasureCounts>> = const { Cell::new(None) };
}

/// The observation active where a staging owner was handed to the device.
///
/// Metal may drop the final owner on its own callback thread. Entering this
/// handle there credits that erasure to the test which staged the words.
#[cfg(test)]
#[derive(Clone, Copy)]
pub struct ErasureObserver(Option<&'static ErasureCounts>);

#[cfg(test)]
impl ErasureObserver {
    pub fn current() -> Self {
        Self(OBSERVATION.get())
    }

    /// Without a handed-over observation, the calling thread keeps its own.
    pub fn enter(self) -> ErasureObserverScope {
        ErasureObserverScope(OBSERVATION.replace(self.0.or_else(|| OBSERVATION.get())))
    }
}

/// Restores the calling thread's own observation, also on unwind.
#[cfg(test)]
pub struct ErasureObserverScope(Option<&'static ErasureCounts>);

#[cfg(test)]
impl Drop for ErasureObserverScope {
    fn drop(&mut self) {
        OBSERVATION.set(self.0);
    }
}

#[cfg(test)]
// This guard owns a thread-local observation and cannot move to another thread.
pub struct ErasureObservation {
    thread: std::thread::ThreadId,
    _local: std::marker::PhantomData<std::rc::Rc<()>>,
}
#[cfg(test)]
impl ErasureObservation {
    pub fn begin() -> Self {
        // A refused nested scope must preserve the original observation.
        assert!(OBSERVATION.get().is_none());
        OBSERVATION.set(Some(Box::leak(Box::default())));
        Self {
            thread: std::thread::current().id(),
            _local: std::marker::PhantomData,
        }
    }
    pub fn counts(&self) -> (usize, usize) {
        assert_eq!(self.thread, std::thread::current().id());
        let counts = OBSERVATION.get().unwrap();
        let cleared = counts.cleared.load(Ordering::Acquire);
        (cleared, counts.uncleared.load(Ordering::Acquire))
    }

    /// Wait until at least `words` cleared words have been observed.
    ///
    /// A Metal command reads as completed before Metal drops its references to
    /// the command's buffers, so the final owner may be erased shortly after
    /// the submitting call returned. An owner that is never released, or is
    /// released without clearing its words, still fails here.
    pub fn wait_for_cleared(&self, words: usize) {
        self.wait_for_cleared_within(words, Duration::from_secs(30));
    }

    fn wait_for_cleared_within(&self, words: usize, limit: Duration) {
        let start = Instant::now();
        loop {
            let (cleared, uncleared) = self.counts();
            assert_eq!(uncleared, 0, "a released staging owner kept private words");
            if cleared >= words {
                return;
            }
            assert!(
                start.elapsed() < limit,
                "only {cleared} of {words} staged words were released and erased"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
#[cfg(test)]
impl Drop for ErasureObservation {
    fn drop(&mut self) {
        OBSERVATION.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_nested_observation_preserves_original_counts_and_drop_reopens_scope() {
        let observed = ErasureObservation::begin();
        drop(SecretWords::copy_from(&[11, 13, 17, 19]).unwrap());
        assert_eq!(observed.counts(), (4, 0));
        let nested = std::panic::catch_unwind(ErasureObservation::begin);
        assert!(nested.is_err());
        assert_eq!(observed.counts(), (4, 0));
        drop(SecretWords::copy_from(&[23, 29]).unwrap());
        assert_eq!(observed.counts(), (6, 0));
        drop(observed);
        let next = ErasureObservation::begin();
        assert_eq!(next.counts(), (0, 0));
        drop(SecretWords::copy_from(&[31]).unwrap());
        assert_eq!(next.counts(), (1, 0));
    }

    #[test]
    fn erasure_on_another_thread_is_credited_only_through_the_handed_over_observer() {
        let observed = ErasureObservation::begin();
        let observer = ErasureObserver::current();
        let handed_over = SecretWords::copy_from(&[11, 13, 17]).unwrap();
        std::thread::spawn(move || {
            let own = ErasureObservation::begin();
            drop(SecretWords::copy_from(&[19]).unwrap());
            {
                let _scope = observer.enter();
                drop(handed_over);
            }
            // The callback thread keeps its own observation.
            assert_eq!(own.counts(), (1, 0));
        })
        .join()
        .unwrap();
        observed.wait_for_cleared(3);
        assert_eq!(observed.counts(), (3, 0));
    }

    #[test]
    fn waiting_refuses_a_missing_release_and_a_release_without_erasure() {
        let observed = ErasureObservation::begin();
        drop(SecretWords::copy_from(&[11, 13]).unwrap());
        observed.wait_for_cleared(2);
        // Nothing releases the third word: the wait is bounded and fails.
        let missing = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            observed.wait_for_cleared_within(3, Duration::from_millis(5));
        }));
        assert!(missing.is_err());
        // A release that leaves one private word fails even at the full count.
        observe_cleared_words(&[0, 0, 17]);
        let kept = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            observed.wait_for_cleared(4);
        }));
        assert!(kept.is_err());
        assert_eq!(observed.counts(), (4, 1));
    }

    #[test]
    fn staged_words_clear_real_cells_on_success_partial_error_and_unwind() {
        let observed = ErasureObservation::begin();
        let source = [11, 29, 47, u64::MAX];
        drop(SecretWords::copy_from(&source).unwrap());
        assert_eq!(observed.counts(), (4, 0));
        let allocation_failure = (|| {
            let _earlier_column = SecretWords::copy_from(&source)?;
            SecretWords::zeroed(usize::MAX)
        })();
        assert!(allocation_failure.is_err());
        assert_eq!(observed.counts(), (8, 0));
        let unwind = std::panic::catch_unwind(|| {
            let _inflight = SecretWords::copy_from(&source).unwrap();
            panic!("private staging unwind fixture");
        });
        assert!(unwind.is_err());
        assert_eq!(observed.counts(), (12, 0));
        assert_eq!(source, [11, 29, 47, u64::MAX]);
    }

    #[test]
    fn rollback_preserves_original_allocation_and_clears_replaced_cells() {
        let observed = ErasureObservation::begin();
        let mut original = SecretWords::copy_from(&[17, 19, 23]).unwrap();
        let original_address = original.as_ptr();
        let mut destination = vec![71, 73, 79];
        original.swap_with(&mut destination);
        assert_eq!(destination, [17, 19, 23]);
        assert_eq!(destination.as_ptr(), original_address);
        assert_eq!(&*original, [71, 73, 79]);
        drop(original);
        assert_eq!(observed.counts(), (3, 0));
    }

    #[test]
    fn complete_column_list_transfer_preserves_order_and_allocations() {
        let observed = ErasureObservation::begin();
        let columns = vec![
            SecretWords::copy_from(&[11, 13]).unwrap(),
            SecretWords::copy_from(&[17, 19]).unwrap(),
        ];
        let addresses = columns
            .iter()
            .map(|column| column.as_ptr())
            .collect::<Vec<_>>();
        let result = release_columns(columns).unwrap();
        assert_eq!(result, [vec![11, 13], vec![17, 19]]);
        assert_eq!(
            result.iter().map(Vec::as_ptr).collect::<Vec<_>>(),
            addresses
        );
        assert_eq!(observed.counts(), (0, 0));
    }

    #[test]
    fn completed_output_transfers_without_copy_or_premature_erasure() {
        let observed = ErasureObservation::begin();
        let words = SecretWords::copy_from(&[31, 37]).unwrap();
        let address = words.as_ptr();
        let output = words.into_vec();
        assert_eq!(output, [31, 37]);
        assert_eq!(output.as_ptr(), address);
        assert_eq!(observed.counts(), (0, 0));
    }
}
