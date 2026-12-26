//! Observation of direct Darwin allocation and mapping requests for a one-shot
//! diagnostic only. Notifications occur after acquisition. They cannot establish
//! pre-admission or account for unreported runtime storage.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::native::NativeError;

type Logger = unsafe extern "C" fn(u32, usize, usize, usize, usize, u32);

// Darwin libsystem_malloc and libsystem_kernel export these process-wide
// diagnostic slots. Do not replace a logger installed by another observer.
unsafe extern "C" {
    static mut malloc_logger: Option<Logger>;
    static mut __syscall_logger: Option<Logger>;
}

static MALLOC: AtomicUsize = AtomicUsize::new(0);
static MAPPINGS: AtomicUsize = AtomicUsize::new(0);
static INVALID: AtomicBool = AtomicBool::new(false);

fn add(counter: &AtomicUsize, bytes: usize) {
    if counter
        .fetch_add(bytes, Ordering::Relaxed)
        .checked_add(bytes)
        .is_none()
    {
        INVALID.store(true, Ordering::Relaxed);
    }
}

// No allocation, I/O or unwinding is permitted in the loggers. Count requested
// bytes cumulatively, never subtract a free. Realloc carries the new size in
// the third argument, with the old pointer in the second argument.
unsafe extern "C" fn allocation(
    kind: u32,
    _: usize,
    second: usize,
    third: usize,
    _: usize,
    _: u32,
) {
    match kind & 6 {
        2 => add(&MALLOC, second),
        6 => add(&MALLOC, third),
        4 => {}
        _ => INVALID.store(true, Ordering::Relaxed),
    }
}

unsafe extern "C" fn mapping(kind: u32, _: usize, size: usize, _: usize, _: usize, _: u32) {
    match kind & 48 {
        16 => add(&MAPPINGS, size),
        32 => {}
        _ => INVALID.store(true, Ordering::Relaxed),
    }
}

/// A single-threaded supervisor installs before creating the only worker
/// thread and removes after joining it. This module never runs in cold mode.
pub(super) struct Observer;

impl Observer {
    /// SAFETY: caller owns the fresh process, with no other threads or observers.
    pub(super) unsafe fn start() -> Result<Self, NativeError> {
        // SAFETY: exclusive single-threaded entry, no live worker yet.
        unsafe {
            let (allocator, kernel) = (malloc_logger, __syscall_logger);
            if allocator.is_some() || kernel.is_some() {
                return Err(NativeError("native_observer_busy", 0));
            }
            malloc_logger = Some(allocation);
            __syscall_logger = Some(mapping);
        }
        let observer = Self;
        // Verify both hooks on this host. A missing callback is never a zero.
        // SAFETY: both probes own and release their allocations immediately.
        unsafe {
            let p = std::hint::black_box(libc::malloc(193));
            if p.is_null() {
                return Err(NativeError("malloc_control", 0));
            }
            libc::free(p);
            let before = MAPPINGS.load(Ordering::Relaxed);
            let p = libc::mmap(
                std::ptr::null_mut(),
                16384,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            );
            if p == libc::MAP_FAILED
                || libc::munmap(p, 16384) != 0
                || MALLOC.load(Ordering::Relaxed) < 193
                || MAPPINGS.load(Ordering::Relaxed).checked_sub(before) != Some(16384)
                || INVALID.load(Ordering::Relaxed)
            {
                return Err(NativeError("native_observer_control", 0));
            }
        }
        MALLOC.store(0, Ordering::Relaxed);
        MAPPINGS.store(0, Ordering::Relaxed);
        Ok(observer)
    }

    pub(super) fn finish(self, allowance: usize) -> Result<(usize, usize), NativeError> {
        drop(self);
        let malloc = MALLOC.load(Ordering::Relaxed);
        let mappings = MAPPINGS.load(Ordering::Relaxed);
        if INVALID.load(Ordering::Relaxed)
            || malloc.checked_add(mappings).is_none_or(|n| n > allowance)
        {
            return Err(NativeError(
                "native_observation_incomplete_or_over_budget",
                0,
            ));
        }
        Ok((malloc, mappings))
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: the worker is joined or has never started. These are our slots.
        unsafe {
            malloc_logger = None;
            __syscall_logger = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_reallocation_and_mapping_keep_the_full_debit() {
        // Only exercise our own functions. Never hook a multithreaded test binary.
        unsafe {
            allocation(10, 0, 21, 0, 0, 0);
            allocation(14, 0, 1000, 33, 0, 0);
            allocation(12, 0, 1000, 0, 0, 0);
            mapping(16, 0, 16384, 0, 0, 0);
            mapping(32, 0, 16384, 0, 0, 0);
        }
        assert_eq!(MALLOC.load(Ordering::Relaxed), 54);
        assert_eq!(MAPPINGS.load(Ordering::Relaxed), 16384);
        assert!(!INVALID.load(Ordering::Relaxed));
        add(&MALLOC, usize::MAX);
        assert!(INVALID.load(Ordering::Relaxed));
    }
}
