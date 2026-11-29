//! Fixed-work diagnostics for the collection HTTP benchmark executable.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    num::NonZeroU16,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use axum::{Router, http::Uri};
use tokio::runtime::Runtime;

use super::{collect_page, request_page};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static REQUESTED_BYTES: AtomicUsize = AtomicUsize::new(0);
struct Allocator;

fn record(pointer: *mut u8, size: usize) -> *mut u8 {
    if COUNTING.load(Ordering::Relaxed) && !pointer.is_null() {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        REQUESTED_BYTES.fetch_add(size, Ordering::Relaxed);
    }
    pointer
}

// SAFETY: every allocation, zeroing, reallocation and deallocation is forwarded to
// System with the caller's original arguments. The accounting only updates atomics.
#[allow(
    unsafe_code,
    reason = "The benchmark counts successful Rust allocations across the async and blocking workers."
)]
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the original caller supplied this allocation layout.
        record(unsafe { System.alloc(layout) }, layout.size())
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegate zero initialization with the original layout.
        record(unsafe { System.alloc_zeroed(layout) }, layout.size())
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the pointer and original layout came from this same allocator.
        record(unsafe { System.realloc(ptr, layout, size) }, size)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the original pointer and layout are released by their allocator.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[cfg(unix)]
#[allow(
    unsafe_code,
    reason = "getrusage provides cumulative CPU for all threads in this benchmark process."
)]
fn cpu_time_us() -> (u128, u128) {
    let mut result = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage initializes the complete output on success.
    let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, result.as_mut_ptr()) };
    assert_eq!(status, 0, "getrusage: {}", std::io::Error::last_os_error());
    // SAFETY: the successful call initialized both timeval fields.
    let usage = unsafe { result.assume_init() };
    let micros = |time: libc::timeval| {
        u128::try_from(time.tv_sec).expect("positive CPU seconds") * 1_000_000
            + u128::try_from(time.tv_usec).expect("positive CPU microseconds")
    };
    (micros(usage.ru_utime), micros(usage.ru_stime))
}

/// Optional fixed-size measurement, enabled only in this executable.
pub(super) fn batch_size() -> Option<NonZeroU16> {
    std::env::var_os("TORII_COLLECTION_BATCH").map(|s| {
        s.to_str()
            .and_then(|s| s.parse().ok())
            .expect("TORII_COLLECTION_BATCH must be an integer from 1 to 65535")
    })
}

/// Run the same work twice. CPU timing excludes the pass that counts allocations.
pub(super) fn batch(
    name: &str,
    n: NonZeroU16,
    unit: &str,
    units_per_operation: usize,
    mut op: impl FnMut(),
) {
    let units = usize::from(n.get()) * units_per_operation;
    #[cfg(unix)]
    let before_cpu = cpu_time_us();
    let start = Instant::now();
    for _ in 0..n.get() {
        op();
    }
    let elapsed = start.elapsed();
    #[cfg(unix)]
    {
        let (user, system) = cpu_time_us();
        eprintln!(
            "collection_cpu case={name} {unit}={units} user_us={} system_us={}",
            user - before_cpu.0,
            system - before_cpu.1
        );
    }
    ALLOCATIONS.store(0, Ordering::Relaxed);
    REQUESTED_BYTES.store(0, Ordering::Relaxed);
    COUNTING.store(true, Ordering::SeqCst);
    for _ in 0..n.get() {
        op();
    }
    COUNTING.store(false, Ordering::SeqCst);
    eprintln!(
        "collection_batch case={name} {unit}={units} wall_ns={} rust_allocs={} requested_bytes={}",
        elapsed.as_nanos(),
        ALLOCATIONS.load(Ordering::Relaxed),
        REQUESTED_BYTES.load(Ordering::Relaxed)
    );
}

/// Fingerprint a successful response and time service dispatch separately from body consumption.
/// All hashes and the phase timers run outside the CPU, allocation and Criterion passes.
async fn page_profile(name: &str, n: NonZeroU16, router: &Router, uri: &Uri) {
    let response = request_page(router, uri).await;
    let status = response.status();
    let mut headers = Vec::new();
    let mut keys: Vec<_> = response.headers().keys().collect();
    keys.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    for key in keys {
        for value in response.headers().get_all(key) {
            headers.extend_from_slice(key.as_str().as_bytes());
            headers.push(0);
            headers.extend_from_slice(value.as_bytes());
            headers.push(0);
        }
    }
    let bytes = collect_page(response, uri).await;
    eprintln!(
        "collection_wire case={name} status={} bytes={} headers_blake3={} body_blake3={}",
        status.as_u16(),
        bytes.len(),
        blake3::hash(&headers),
        blake3::hash(&bytes)
    );
    if let Some(dir) = std::env::var_os("TORII_COLLECTION_WIRE_DIR") {
        let path = std::path::PathBuf::from(dir).join(name);
        std::fs::create_dir_all(path.parent().expect("case directory")).expect("wire directory");
        std::fs::write(path.with_extension("headers"), headers).expect("response headers");
        std::fs::write(path.with_extension("body"), &bytes).expect("response body");
    }
    drop(bytes);
    let mut service = Duration::ZERO;
    let mut body = Duration::ZERO;
    for _ in 0..n.get() {
        let start = Instant::now();
        let response = request_page(router, uri).await;
        let headers_ready = Instant::now();
        drop(black_box(collect_page(response, uri).await));
        service += headers_ready - start;
        body += headers_ready.elapsed();
    }
    eprintln!(
        "collection_phases case={name} requests={n} request_to_headers_ns={} collect_body_ns={}",
        service.as_nanos(),
        body.as_nanos()
    );
}

pub(super) fn single_page(
    name: &str,
    n: NonZeroU16,
    runtime: &Runtime,
    router: &Router,
    uri: &Uri,
) {
    runtime.block_on(page_profile(name, n, router, uri));
    batch(name, n, "requests", 1, || {
        drop(black_box(runtime.block_on(super::page_bytes(router, uri))));
    });
}
