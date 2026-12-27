//! Shared descriptor budget for file-backed SDK tests.
//!
//! Acquire once at test entry, before opening any stores. A test may reopen a
//! journal while retaining its runner lease or exercise independent coordinators.
//! Charging each open separately could deadlock those cases.

use std::sync::LazyLock;
use tokio::sync::Semaphore;

/// One permit per active file-backed workflow test.
pub static FILE_TESTS: LazyLock<Semaphore> = LazyLock::new(|| {
    #[cfg(unix)]
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
    #[cfg(not(unix))]
    let limit = None;
    file_test_budget(limit)
});

fn file_test_budget(limit: Option<u64>) -> Semaphore {
    // PrivateDirectory pins the entire path. A macOS temporary store typically
    // retains nine descriptors. Allow six simultaneous roots plus locks and
    // staging files per case. Leave half the process limit for Tokio runtimes
    // (including waiting tests), network tests and other concurrent I/O.
    const PER_CASE: usize = 64;
    let available = limit
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(usize::MAX);
    Semaphore::new((available / 2 / PER_CASE).max(1))
}

#[test]
fn file_tests_share_the_limit_and_release_capacity_on_drop() {
    let budget = file_test_budget(Some(256));
    let first = budget.blocking_acquire().unwrap();
    let _second = budget.try_acquire().unwrap();
    assert!(budget.try_acquire().is_err());
    drop(first);
    assert!(budget.try_acquire().is_ok());
    assert_eq!(file_test_budget(Some(64)).available_permits(), 1);
    assert!(file_test_budget(None).available_permits() > 128);
}
