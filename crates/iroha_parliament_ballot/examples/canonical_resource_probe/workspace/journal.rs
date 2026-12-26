//! Bounded allocator events in the existing control mapping. No input bytes or
//! process addresses leave the worker. Reporting happens only after pthread_join.

use std::{
    alloc::Layout,
    fs::OpenOptions,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};

use super::native::{CONTROL_BYTES, STACK_BYTES};

const START: usize = 8192;
const EVENTS: usize = (CONTROL_BYTES - START) / 16;
static BUFFER: AtomicPtr<[u64; 2]> = AtomicPtr::new(ptr::null_mut());
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(0);
static STACK_TOP: AtomicUsize = AtomicUsize::new(0);
static SAMPLED: AtomicUsize = AtomicUsize::new(0);

/// The caller keeps the one-shot mapping live, with the request ending before START.
pub(super) unsafe fn begin(mapping: &super::native::Mapping) {
    STACK_TOP.store(mapping.stack().addr() + STACK_BYTES, Ordering::Relaxed);
    // SAFETY: the first page of control holds Arena and the next holds Request.
    let start = unsafe { mapping.control().add(START - 4096) };
    BUFFER.store(start.cast(), Ordering::Release);
}

fn event(offset: usize, layout: Layout, release: bool) -> [u64; 2] {
    // A successful allocation is at most 32 MiB and starts on a 64-byte boundary.
    let word = (layout.size() as u64) << 8 | u64::from(layout.align().trailing_zeros());
    [word, offset as u64 | u64::from(release)]
}

/// Record a successful transition. Never allocate or unwind in GlobalAlloc.
#[inline]
pub(super) fn record(mapping: usize, address: usize, layout: Layout, release: bool) {
    let buffer = BUFFER.load(Ordering::Acquire);
    if buffer.is_null() {
        return;
    }
    let index = NEXT.fetch_add(1, Ordering::Relaxed);
    let top = STACK_TOP.load(Ordering::Relaxed);
    let depth = top.wrapping_sub(ptr::addr_of!(index).addr());
    if index >= EVENTS || depth > STACK_BYTES {
        // Instrumentation failure cannot become a proof or allocation refusal.
        unsafe { libc::_exit(74) };
    }
    if !release {
        // The allocator already admitted the layout, so rounding cannot overflow.
        let block = layout.size().max(layout.align()).max(super::MIN_BLOCK);
        TOTAL.fetch_add(block.next_power_of_two(), Ordering::Relaxed);
    }
    SAMPLED.fetch_max(depth, Ordering::Relaxed);
    let offset = address.wrapping_sub(mapping).wrapping_sub(CONTROL_BYTES);
    // SAFETY: the index reserves exactly one unique slot. No reader until join.
    unsafe { buffer.add(index).write(event(offset, layout, release)) };
}

/// Return the deepest stack sample at an allocator call, never a depth bound.
pub(super) fn finish(path: &Path) -> io::Result<(usize, usize)> {
    let buffer = BUFFER.swap(ptr::null_mut(), Ordering::AcqRel);
    if buffer.is_null() {
        return Err(io::Error::other("missing journal"));
    }
    let count = NEXT.load(Ordering::Acquire);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    // SAFETY: the worker has joined and initialized all count entries. The
    // control mapping is retained through process exit. The entries contain
    // plain u64s and no compiler padding.
    let entries = unsafe { std::slice::from_raw_parts(buffer, count) };
    for entry in entries {
        for word in entry {
            file.write_all(&word.to_le_bytes())?;
        }
    }
    Ok((
        SAMPLED.load(Ordering::Relaxed),
        TOTAL.load(Ordering::Relaxed),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_offset_and_release_are_independent() {
        let layout = Layout::from_size_align(511, 16).unwrap();
        assert_eq!(event(1024, layout, false), [511 << 8 | 4, 1024]);
        assert_eq!(event(1024, layout, true), [511 << 8 | 4, 1025]);
        assert_eq!(START + 16 * EVENTS, CONTROL_BYTES);
    }

    #[test]
    fn journal_stays_inside_control_and_cannot_overwrite() {
        let mapping = super::super::native::Mapping::new(0).unwrap();
        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("journal");
        // SAFETY: this private mapping has no other user. No routed allocator
        // runs while the journal is published in this test.
        unsafe { begin(&mapping) };
        let marker = 0_u8;
        STACK_TOP.store(ptr::addr_of!(marker).addr() + 8192, Ordering::Relaxed);
        let layout = Layout::new::<u64>();
        record(0, CONTROL_BYTES, layout, false);
        record(0, CONTROL_BYTES, layout, true);
        let (depth, total) = finish(&file).unwrap();
        assert!(depth > 0);
        assert_eq!(total, 64);
        let expected: Vec<_> = [2051_u64, 0, 2051, 1]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        assert_eq!(std::fs::read(&file).unwrap(), expected);
        unsafe { begin(&mapping) };
        assert_eq!(
            finish(&file).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
