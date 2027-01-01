//! Opt-in reuse of verified prefixes in tests. Every reader of a running node has it.

use super::{SHARE_PREFIXES_IN_TEST, SHARED_PREFIXES};

// The opt-in flag is thread-local, but the newest verified cursors belong to
// the process. Keep another fixture from reordering them between reads.
pub(super) static PREFIX_TEST: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Lets the readers of the current test thread share verified prefixes until it is dropped.
///
/// Without it, every fresh reader of a test chain verifies all certificates from signed genesis.
/// A running node does not: its readers resume from a recent prefix and verify only later
/// heights. Use it in a test that opens many readers under a wall-clock limit.
///
/// One scope exists at a time in a process. Its end discards every shared prefix, so nothing
/// reaches a later chain that repeats its genesis.
#[must_use = "the thread shares prefixes only while this scope lives"]
pub struct SharedPrefixTest {
    _guard: parking_lot::MutexGuard<'static, ()>,
}

impl SharedPrefixTest {
    /// Wait for any other scope to end, then share prefixes on this thread.
    pub fn enter() -> Self {
        let guard = PREFIX_TEST.lock();
        SHARE_PREFIXES_IN_TEST.set(true);
        Self { _guard: guard }
    }
}

impl Drop for SharedPrefixTest {
    fn drop(&mut self) {
        SHARE_PREFIXES_IN_TEST.set(false);
        SHARED_PREFIXES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}
