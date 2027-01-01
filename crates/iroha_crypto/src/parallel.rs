//! Threads for the independent checks inside one verification.
//!
//! These are plain scoped threads and not a Rayon pool. A verifier's caller may hold a lock, and
//! a pool thread that waits for its jobs may run an unrelated one that needs the same lock.

use std::{
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread,
};

/// Most threads that one batch uses, the caller's own included.
const WIDTH: usize = 8;

/// Stack of each helper thread, a quarter of the standard library's default. One job is curve
/// arithmetic on a few points without recursion, and its larger tables are on the heap.
const STACK_BYTES: usize = 512 * 1024;

/// Call `work` once for every index below `jobs` and return when all calls have returned.
///
/// The caller takes jobs as well, so a machine that has no thread left still finishes them. The
/// order of the calls differs from run to run; `work` must not depend on it.
pub(crate) fn for_each(jobs: usize, work: impl Fn(usize) + Sync) {
    static CORES: LazyLock<usize> =
        LazyLock::new(|| thread::available_parallelism().map_or(1, usize::from));
    let next = AtomicUsize::new(0);
    let drain = || {
        loop {
            let job = next.fetch_add(1, Relaxed);
            if job >= jobs {
                break;
            }
            work(job);
        }
    };
    let width = jobs.min(WIDTH).min(*CORES);
    if width < 2 {
        return drain();
    }
    thread::scope(|scope| {
        for _ in 1..width {
            let helper = thread::Builder::new().stack_size(STACK_BYTES);
            if helper.spawn_scoped(scope, &drain).is_err() {
                break;
            }
        }
        drain();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_job_runs_exactly_once() {
        for jobs in [0, 1, 2, 7, 8, 9, 400] {
            let runs: Vec<_> = (0..jobs).map(|_| AtomicUsize::new(0)).collect();
            for_each(jobs, |job| {
                runs[job].fetch_add(1, Relaxed);
            });
            assert!(runs.iter().all(|runs| runs.load(Relaxed) == 1), "{jobs}");
        }
    }

    #[test]
    fn a_panic_in_a_job_reaches_the_caller() {
        let outcome = std::panic::catch_unwind(|| for_each(64, |job| assert_ne!(job, 63)));
        assert!(outcome.is_err());
    }
}
