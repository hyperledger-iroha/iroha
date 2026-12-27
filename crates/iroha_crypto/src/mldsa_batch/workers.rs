//! Bounded synchronous scheduling shared with the individual-verification control.

const WIDTH: usize = 8;

/// Number of participants available to this caller, including itself.
pub(super) fn width() -> usize {
    #[cfg(target_os = "macos")]
    if rayon::current_thread_index().is_none() {
        return WIDTH;
    }
    rayon::current_num_threads().min(WIDTH)
}

/// Only offer a two-signature split to an already active Rayon pool.
/// Checking the thread index first avoids starting a pool for two keys.
pub(super) fn split_two() -> bool {
    rayon::current_thread_index().is_some() && width() > 1
}

/// Equal-cost model for signatures whose messages fit a single SHAKE block.
/// Every full group of 2w admits w pairs. In the remainder r, use one job
/// per available worker, pairing exactly r - w signatures with a partner
/// when r > w. This maximizes pairs while each worker receives
/// either floor(n / w) or ceil(n / w) individual checks.
/// Issue pairs first so a single check can fill a gap.
pub(super) fn short_pairs(n: usize, width: usize) -> usize {
    let tail = n % (2 * width);
    (n - tail) / 2 + tail.saturating_sub(width)
}

/// Run up to eight copies of a shared work loop. Always join before returning,
/// so the loop can safely borrow messages and keys from the caller.
pub(super) fn run(drain: impl Fn() + Sync) {
    #[cfg(target_os = "macos")]
    if rayon::current_thread_index().is_none() {
        return dispatch_workers(drain);
    }
    let width = width();
    if width == 1 {
        drain();
        return;
    }
    rayon::in_place_scope(|scope| {
        for _ in 1..width {
            scope.spawn(|_| drain());
        }
        drain();
    });
}

#[cfg(target_os = "macos")]
fn dispatch_workers(drain: impl Fn() + Sync) {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

    // Outside a caller-installed pool, use the system's synchronous work
    // queue without first starting a global Rayon pool. A panic must never
    // unwind through the C trampoline. Each iteration owns one result slot.
    let panics = [const { parking_lot::Mutex::new(None) }; WIDTH];
    dispatch::Queue::global(dispatch::QueuePriority::Default).apply(WIDTH, |i| {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(&drain)) {
            *panics[i].lock() = Some(payload);
        }
    });
    for slot in panics {
        if let Some(payload) = slot.into_inner() {
            resume_unwind(payload);
        }
    }
}
