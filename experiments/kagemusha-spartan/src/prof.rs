//! Named wall-clock timers for the prover's kernels (review lane ebb983).
//! `ZKS_PROF=1` prints them after each proof; otherwise they only accumulate.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

static TIMES: Mutex<BTreeMap<&'static str, f64>> = Mutex::new(BTreeMap::new());

pub fn add(name: &'static str, seconds: f64) {
    *TIMES.lock().unwrap().entry(name).or_insert(0.0) += seconds;
}

/// Runs `f` and charges its wall time to `name`.
pub fn time<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    let clock = Instant::now();
    let out = f();
    add(name, clock.elapsed().as_secs_f64());
    out
}

/// The timers since the last call, cleared.
pub fn take() -> BTreeMap<&'static str, f64> {
    std::mem::take(&mut *TIMES.lock().unwrap())
}

pub fn enabled() -> bool {
    std::env::var("ZKS_PROF").is_ok()
}

/// `ZKS_PROF` set to anything but `time`: also trace and account memory.
pub fn memory_enabled() -> bool {
    std::env::var("ZKS_PROF").is_ok_and(|v| v != "time")
}

/// One line of the timers in milliseconds, cleared.
pub fn line() -> String {
    take()
        .into_iter()
        .map(|(k, v)| format!("{k} {:.1}", v * 1e3))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Resident set size and physical footprint of this process now, in bytes
/// (0 where unsupported). The footprint leaves out pages the allocator has
/// freed and marked reusable, which the resident set still counts.
#[cfg(target_os = "macos")]
pub fn resident_and_footprint() -> (u64, u64) {
    // <mach/task_info.h>: TASK_VM_INFO (22); resident_size at byte 16,
    // phys_footprint at byte 144.
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: i32, info: *mut u64, count: *mut u32) -> i32;
    }
    let mut info = [0u64; 48];
    let mut count = (info.len() * 2) as u32;
    // SAFETY: task_info writes at most `count` 32-bit words into `info`.
    let ok = unsafe { task_info(mach_task_self_, 22, info.as_mut_ptr(), &mut count) } == 0;
    if ok && count >= 38 {
        (info[2], info[18])
    } else {
        (0, 0)
    }
}

/// Resident set size of this process now, in bytes, twice (no separate
/// footprint); 0 where unsupported.
#[cfg(not(target_os = "macos"))]
pub fn resident_and_footprint() -> (u64, u64) {
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|kb| kb.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb * 1024);
    (rss, rss)
}

/// CPU seconds of this process so far (user and system, every thread). Under a
/// loaded host a kernel's CPU time moves far less than its wall time.
#[cfg(unix)]
#[cfg(test)]
pub fn process_cpu_seconds() -> f64 {
    #[cfg(target_vendor = "apple")]
    type Usec = i32;
    #[cfg(not(target_vendor = "apple"))]
    type Usec = i64;
    #[repr(C)]
    struct TimeVal {
        sec: i64,
        usec: Usec,
    }
    #[repr(C)]
    struct RUsage {
        user: TimeVal,
        system: TimeVal,
        rest: [i64; 14],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut RUsage) -> i32;
    }
    let mut usage = std::mem::MaybeUninit::<RUsage>::zeroed();
    // SAFETY: getrusage(RUSAGE_SELF) writes one complete struct rusage.
    if unsafe { getrusage(0, usage.as_mut_ptr()) } != 0 {
        return 0.0;
    }
    // SAFETY: zero-initialized and then fully written by getrusage.
    let usage = unsafe { usage.assume_init() };
    let seconds = |t: &TimeVal| t.sec as f64 + t.usec as f64 * 1e-6;
    seconds(&usage.user) + seconds(&usage.system)
}

/// CPU seconds of this process: unavailable here, 0.
#[cfg(all(not(unix), test))]
pub fn process_cpu_seconds() -> f64 {
    0.0
}

/// Instructions retired by this process so far, every thread (macOS; 0
/// elsewhere). Unlike CPU seconds they do not depend on which cores ran the
/// work or on what else the host was doing.
#[cfg(all(test, target_os = "macos"))]
pub fn process_instructions() -> u64 {
    unsafe extern "C" {
        fn getpid() -> i32;
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    // <sys/resource.h> rusage_info_v4: a 16-byte uuid, then 35 64-bit
    // fields; ri_instructions is the 30th of them.
    const RUSAGE_INFO_V4: i32 = 4;
    let mut info = [0u64; 2 + 35];
    // SAFETY: proc_pid_rusage writes one rusage_info_v4 (296 bytes) into
    // `info`, which has that size and 8-byte alignment.
    if unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, info.as_mut_ptr()) } != 0 {
        return 0;
    }
    info[2 + 29]
}

#[cfg(all(test, not(target_os = "macos")))]
pub fn process_instructions() -> u64 {
    0
}

/// Returns the allocator's free pages to the system (macOS and iOS), so that a
/// measurement's starting resident set holds live memory only and a phase's
/// peak shows its own allocations rather than reused free pages. The native
/// engine also calls it between proving stages: freed witness and table
/// pages otherwise stay resident until the kernel reclaims them.
pub fn release_free_memory() {
    #[cfg(not(test))]
    release_free_pages();
    // (Tests can time the request or leave it out: [`measured`].)
    #[cfg(test)]
    {
        measured::page_request(release_free_pages);
        counted::purged();
    }
}

#[cfg(target_vendor = "apple")]
fn release_free_pages() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone asks every malloc zone to release free memory.
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

/// Elsewhere nothing is asked: on Android a request (`M_PURGE_ALL`) between
/// the stages lowered no operation's peak and cost 4 to 6 ms each.
#[cfg(not(target_vendor = "apple"))]
fn release_free_pages() {}

/// Gives the whole pages of `len` bytes at `start` back to the system now:
/// the owner is about to free them and reads nothing there again. Linux and
/// Android only (elsewhere, and where the system refuses, nothing happens):
/// their allocators keep the pages of freed blocks on a timer of their own,
/// and some system versions know no request to return them.
///
/// # Safety
/// The bytes belong to the caller, who treats them as uninitialized after.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) unsafe fn discard_pages(start: *mut u8, len: usize) {
    use std::ffi::{c_int, c_long, c_void};
    unsafe extern "C" {
        fn sysconf(name: c_int) -> c_long;
        fn madvise(address: *mut c_void, len: usize, advice: c_int) -> c_int;
    }
    // <bits/sysconf.h>, <bits/confname.h>; <sys/mman.h>.
    const SC_PAGESIZE: c_int = if cfg!(target_os = "android") { 39 } else { 30 };
    const MADV_DONTNEED: c_int = 4;
    // SAFETY: sysconf reads a constant of the system.
    let page = usize::try_from(unsafe { sysconf(SC_PAGESIZE) }).unwrap_or(0);
    if !page.is_power_of_two() {
        return;
    }
    let first = start.align_offset(page);
    if first >= len {
        return;
    }
    let whole = (len - first) & !(page - 1);
    if whole > 0 {
        // SAFETY: whole pages inside the caller's bytes; private anonymous
        // pages read zero after this, and no other memory is touched.
        unsafe {
            madvise(start.add(first).cast(), whole, MADV_DONTNEED);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) unsafe fn discard_pages(_: *mut u8, _: usize) {}

/// Bytes the allocator holds for live allocations now (macOS; 0 elsewhere).
/// A fresh zeroed allocation counts whole, its untouched pages included.
/// (This crate's tests count every allocation themselves: [`counted`].)
#[cfg(test)]
pub fn heap_in_use() -> u64 {
    counted::live()
}

#[cfg(all(not(test), target_os = "macos"))]
pub fn heap_in_use() -> u64 {
    #[repr(C)]
    struct Statistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut Statistics);
    }
    let mut stats = Statistics {
        blocks_in_use: 0,
        size_in_use: 0,
        max_size_in_use: 0,
        size_allocated: 0,
    };
    // SAFETY: a null zone sums every malloc zone into `stats`.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut stats) };
    stats.size_in_use as u64
}

#[cfg(all(not(test), not(target_os = "macos")))]
pub fn heap_in_use() -> u64 {
    0
}

/// Peak resident memory per prover phase (`ZKS_PROF=1`, not `time`): a thread samples
/// the process's resident set every millisecond; each [`MemTrace::mark`]
/// closes a phase with the largest sample since the previous mark.
pub struct MemTrace {
    state: std::sync::Arc<(
        std::sync::atomic::AtomicU64,
        std::sync::atomic::AtomicU64,
        std::sync::atomic::AtomicBool,
    )>,
    /// The smallest resident set and footprint sampled (the floor a phase
    /// peak stands on, when memory left over from earlier work is freed
    /// during the trace).
    floor: std::sync::Arc<(std::sync::atomic::AtomicU64, std::sync::atomic::AtomicU64)>,
    /// The allocator's live bytes at the start and their largest sample
    /// (every few milliseconds).
    heap: (u64, std::sync::Arc<std::sync::atomic::AtomicU64>),
    /// The largest live-bytes sample since the last mark.
    heap_phase: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The exact high-water marks since the last mark ([`counted`]), and
    /// the held bytes at the start.
    #[cfg(test)]
    exact: counted::PhasePeaks,
    #[cfg(test)]
    start_others: [u64; 3],
    sampler: Option<std::thread::JoinHandle<()>>,
    start: (u64, u64),
    clock: Instant,
    /// Per phase: name, peak resident set, peak footprint, end time, peak
    /// live heap bytes and (tests) the peaks of the other accounts
    /// ([`counted`]: held, whole, kept).
    phases: Mutex<Vec<(&'static str, u64, u64, f64, u64, [u64; 3])>>,
}

impl MemTrace {
    pub fn start() -> Option<Self> {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        if !memory_enabled() {
            return None;
        }
        // (For the measurement only: a traced run returns free pages here,
        // an untraced one does not, so the tests' held bytes are not reset.)
        release_free_pages();
        #[cfg(test)]
        let (exact, start_others) = (
            counted::PhasePeaks::start(),
            [counted::held(), counted::whole(), counted::kept()],
        );
        let start = resident_and_footprint();
        let state = std::sync::Arc::new((
            AtomicU64::new(start.0),
            AtomicU64::new(start.1),
            AtomicBool::new(false),
        ));
        let shared = state.clone();
        let floor = std::sync::Arc::new((AtomicU64::new(start.0), AtomicU64::new(start.1)));
        let low = floor.clone();
        let heap_start = heap_in_use();
        let heap = std::sync::Arc::new(AtomicU64::new(heap_start));
        let heap_peak = heap.clone();
        let heap_phase = std::sync::Arc::new(AtomicU64::new(heap_start));
        let phase_peak = heap_phase.clone();
        let sampler = std::thread::spawn(move || {
            let mut tick = 0u32;
            while !shared.2.load(Ordering::Relaxed) {
                if tick % 4 == 0 {
                    let live = heap_in_use();
                    heap_peak.fetch_max(live, Ordering::Relaxed);
                    phase_peak.fetch_max(live, Ordering::Relaxed);
                }
                tick = tick.wrapping_add(1);
                let (rss, footprint) = resident_and_footprint();
                shared.0.fetch_max(rss, Ordering::Relaxed);
                shared.1.fetch_max(footprint, Ordering::Relaxed);
                low.0.fetch_min(rss, Ordering::Relaxed);
                low.1.fetch_min(footprint, Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        Some(MemTrace {
            state,
            floor,
            heap: (heap_start, heap),
            heap_phase,
            #[cfg(test)]
            exact,
            #[cfg(test)]
            start_others,
            sampler: Some(sampler),
            start,
            clock: Instant::now(),
            phases: Mutex::new(Vec::new()),
        })
    }

    /// Ends phase `name` with its peak resident set and peak footprint.
    pub fn mark(&self, name: &'static str) {
        use std::sync::atomic::Ordering;
        let (rss, footprint) = resident_and_footprint();
        let peak = self.state.0.swap(rss, Ordering::Relaxed).max(rss);
        let peak_footprint = self
            .state
            .1
            .swap(footprint, Ordering::Relaxed)
            .max(footprint);
        let t = self.clock.elapsed().as_secs_f64();
        let live = heap_in_use();
        let heap_peak = self.heap_phase.swap(live, Ordering::Relaxed).max(live);
        // Tests take the phase's exact high-water marks, not samples.
        #[cfg(test)]
        let (heap_peak, others) = {
            let [exact, held, whole, kept] = self.exact.take();
            (heap_peak.max(exact), [held, whole, kept])
        };
        #[cfg(not(test))]
        let others = [0; 3];
        self.heap.1.fetch_max(heap_peak, Ordering::Relaxed);
        self.phases
            .lock()
            .unwrap()
            .push((name, peak, peak_footprint, t, heap_peak, others));
    }

    /// One line: start, overall peaks, and each phase's peak resident set /
    /// peak footprint (and end time).
    pub fn finish(self, label: &str) -> String {
        self.finish_as("prover memory", label)
    }

    /// [`MemTrace::finish`] under its own line prefix.
    pub fn finish_as(mut self, prefix: &str, label: &str) -> String {
        use std::sync::atomic::Ordering;
        self.state.2.store(true, Ordering::Relaxed);
        if let Some(s) = self.sampler.take() {
            let _ = s.join();
        }
        let mb = |b: u64| b as f64 / 1e6;
        let phases = self.phases.lock().unwrap();
        let peak = phases.iter().map(|p| p.1).max().unwrap_or(self.start.0);
        let peak_footprint = phases.iter().map(|p| p.2).max().unwrap_or(self.start.1);
        let list = phases
            .iter()
            .map(|(n, p, f, t, _, _)| format!("{n} {:.0}/{:.0}@{t:.2}s", mb(*p), mb(*f)))
            .collect::<Vec<_>>()
            .join(", ");
        let heap_list = phases
            .iter()
            .map(|(n, _, _, _, h, _)| format!("{n} {:.0}", mb(*h)))
            .collect::<Vec<_>>()
            .join(", ");
        let floor = (
            self.floor.0.load(Ordering::Relaxed),
            self.floor.1.load(Ordering::Relaxed),
        );
        format!(
            "{prefix} {label}: start rss {:.0} MB footprint {:.0} MB; peak rss {:.0} MB (+{:.0}), footprint {:.0} MB (+{:.0}); floor rss {:.0} footprint {:.0} (peak over floor rss +{:.0} footprint +{:.0}); heap in use start {:.0} MB peak +{:.0}; total {:.3} s; phase peaks rss/footprint MB: {list}; phase heap peaks MB: {heap_list}",
            mb(self.start.0),
            mb(self.start.1),
            mb(peak),
            mb(peak.saturating_sub(self.start.0)),
            mb(peak_footprint),
            mb(peak_footprint.saturating_sub(self.start.1)),
            mb(floor.0),
            mb(floor.1),
            mb(peak.saturating_sub(floor.0)),
            mb(peak_footprint.saturating_sub(floor.1)),
            mb(self.heap.0),
            mb(self
                .heap
                .1
                .load(Ordering::Relaxed)
                .saturating_sub(self.heap.0)),
            self.clock.elapsed().as_secs_f64()
        )
    }
}

impl Drop for MemTrace {
    /// A trace left unfinished (an error path) stops its sampler.
    fn drop(&mut self) {
        self.state
            .2
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A native operation stage's memory trace (`ZKS_PROF` memory): phase marks
/// and one `native memory` line, with the allocator's live bytes at each
/// mark; nothing when profiling is off.
pub struct Stage(Option<(MemTrace, Mutex<Vec<(&'static str, u64)>>, u64)>);

impl Stage {
    pub fn start() -> Self {
        // (An operation begins: what it frees from here on is its own.)
        #[cfg(test)]
        counted::operation_started();
        // (The live bytes at the trace's own start: the level its exact
        // phase peaks are counted from.)
        Stage(MemTrace::start().map(|m| {
            let start = m.heap.0;
            (m, Mutex::new(Vec::new()), start)
        }))
    }
    pub fn mark(&self, name: &'static str) {
        if let Some((m, live, _)) = &self.0 {
            m.mark(name);
            live.lock().unwrap().push((name, heap_in_use()));
        }
    }
    pub fn finish(self, label: &str) {
        if let Some((m, live, start)) = self.0 {
            #[cfg(test)]
            recorded::stage(recorded::StageRecord {
                label: label.to_owned(),
                start: [
                    start,
                    m.start_others[0],
                    m.start_others[1],
                    m.start_others[2],
                ],
                phases: m
                    .phases
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|phase| recorded::Phase {
                        name: phase.0,
                        peaks: [phase.4, phase.5[0], phase.5[1], phase.5[2]],
                        footprint: phase.2,
                    })
                    .collect(),
            });
            let live = live
                .lock()
                .unwrap()
                .iter()
                .map(|(n, b)| format!("{n} {:.0}", *b as f64 / 1e6))
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "{}; heap in use at marks MB: start {:.0}, {live}",
                m.finish_as("native memory", label),
                start as f64 / 1e6
            );
        }
    }
}

/// Finished traces, kept for tests that account a native operation by stage
/// (`ZKS_PROF` memory tracing on). Process-wide: an operation's secondary is
/// built on a pool thread.
#[cfg(test)]
pub(crate) mod recorded {
    use std::sync::Mutex;

    /// One phase of a finished [`super::Stage`]: the exact high-water marks
    /// during it of the four accounts of [`super::counted`] (live, held,
    /// whole, kept), and the largest footprint sample during it.
    pub(crate) struct Phase {
        pub name: &'static str,
        pub peaks: [u64; 4],
        pub footprint: u64,
    }

    /// A finished [`super::Stage`] and the four accounts at its start.
    pub(crate) struct StageRecord {
        pub label: String,
        pub start: [u64; 4],
        pub phases: Vec<Phase>,
    }

    static STAGES: Mutex<Vec<StageRecord>> = Mutex::new(Vec::new());

    pub(crate) fn stage(record: StageRecord) {
        STAGES.lock().unwrap().push(record);
    }

    /// Every record since the last call, in the order finished.
    pub(crate) fn take() -> Vec<StageRecord> {
        std::mem::take(&mut *STAGES.lock().unwrap())
    }
}

/// Allocation accounting for this crate's tests: every allocation of the
/// test process is counted as it is made, so a phase's peak is a true
/// high-water mark of the account and not the largest of a sampler's
/// readings. The accounts are models of what a process holds, not bounds on
/// it; what none of them counts is listed below.
///
/// - *live*: bytes requested and not freed, less the pages of a registered
///   dense witness that its build has not written ([`Untouched`]). Such a
///   witness is zero-allocated above every allocator's direct-mapping
///   threshold, so its unwritten pages are demand-zero. Freeing a registered
///   witness counts it whole first: its rows are wiped then. (The prover's
///   own writes into a lent witness are not followed: *whole* covers them.)
/// - *held*: blocks as Android's allocator sizes them (scudo's size classes
///   with their headers, larger blocks by pages), less the unwritten witness
///   pages, plus, per size class, the freed blocks no later block of that
///   class has taken, counted until the next [`super::release_free_memory`]:
///   an allocator that returns a class's free pages when asked and not
///   before.
/// - *kept*: the same with the freed blocks counted until the operation ends
///   ([`operation_started`]): an allocator that returns nothing while an
///   operation runs, asked or not. Freed blocks of 64 KiB to 2 MiB (scudo's
///   cache of mapped blocks) are kept the same way, by power of two, up to
///   the 32 blocks of 2 MiB that cache holds.
/// - *whole*: held, with every registered witness counted whole from its
///   allocation: a witness handed a block used before (zeroed by writing),
///   or a system where a first read makes a zero page resident (Apple's).
/// - per thread, the net bytes that thread requested ([`thread_peak`]).
///
/// A reallocation that moves counts both blocks until the old one is freed.
/// Not counted by any account: thread stacks and code pages, zstd's own
/// buffers (a few MB while a tape is stored or restored), partially used
/// pages of a size class beyond its freed blocks, and whatever the host
/// application holds.
#[cfg(test)]
pub(crate) mod counted {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, Weak};

    /// The page of the witness accounting: Apple's 16 KiB (Android's is
    /// 4 KiB, so a written cell holds less there).
    pub(crate) const PAGE: usize = 16 << 10;

    /// Scudo's Android size classes (LLVM `size_class_map.h`,
    /// `AndroidSizeClassConfig`, 64-bit): block sizes with their header.
    const CLASSES: [usize; 32] = [
        0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x90, 0xb0, 0xc0, 0xe0, 0x120, 0x160, 0x1c0, 0x250,
        0x320, 0x450, 0x670, 0x830, 0xa10, 0xc30, 0x1010, 0x1210, 0x1bd0, 0x2210, 0x2d90, 0x3790,
        0x4010, 0x4810, 0x5a10, 0x7310, 0x8210, 0x10010,
    ];
    const HEADER: usize = 16;
    /// A freed block above the classes and up to this size stays mapped in
    /// scudo's cache; five more buckets, by power of two, stand for it.
    const CACHED_BLOCK_BYTES: usize = 2 << 20;
    const BUCKETS: usize = CLASSES.len() + 5;
    /// Blocks above the classes are mapped by 4 KiB pages, one for a header.
    const MAPPED_PAGE: usize = 4 << 10;

    /// A block's bucket (none above the cache) and its size as allocated.
    fn sized(bytes: usize) -> (Option<usize>, usize) {
        let block = bytes + HEADER;
        if block <= CLASSES[CLASSES.len() - 1] {
            let class = CLASSES.partition_point(|size| *size < block);
            return (Some(class), CLASSES[class]);
        }
        let mapped = bytes.div_ceil(MAPPED_PAGE) * MAPPED_PAGE + MAPPED_PAGE;
        if bytes > CACHED_BLOCK_BYTES {
            return (None, mapped);
        }
        // (64 KiB, 128 KiB], ..., (1 MiB, 2 MiB].
        let bucket = (bytes - 1).ilog2() as usize - 16;
        (Some(CLASSES.len() + bucket.min(4)), mapped)
    }

    /// Bytes requested, and as allocated.
    static ALLOCATED: AtomicI64 = AtomicI64::new(0);
    static SIZED: AtomicI64 = AtomicI64::new(0);
    /// Per bucket: its blocks' bytes, and their high-water marks since the
    /// last purge and since the operation began.
    static IN_USE: [AtomicI64; BUCKETS] = [const { AtomicI64::new(0) }; BUCKETS];
    static HELD_HIGH: [AtomicI64; BUCKETS] = [const { AtomicI64::new(0) }; BUCKETS];
    static KEPT_HIGH: [AtomicI64; BUCKETS] = [const { AtomicI64::new(0) }; BUCKETS];
    /// Over every bucket, its high-water mark less its bytes in use: the
    /// freed blocks nothing has taken since.
    static HELD_FREE: AtomicI64 = AtomicI64::new(0);
    static KEPT_FREE: AtomicI64 = AtomicI64::new(0);
    /// The part of those in the cached-block buckets.
    static HELD_CACHED_FREE: AtomicI64 = AtomicI64::new(0);
    static KEPT_CACHED_FREE: AtomicI64 = AtomicI64::new(0);
    static UNTOUCHED: AtomicI64 = AtomicI64::new(0);
    /// High-water marks of live, held, whole and kept since the last
    /// [`flush`].
    static PEAK: AtomicI64 = AtomicI64::new(0);
    static HELD_PEAK: AtomicI64 = AtomicI64::new(0);
    static WHOLE_PEAK: AtomicI64 = AtomicI64::new(0);
    static KEPT_PEAK: AtomicI64 = AtomicI64::new(0);

    thread_local! {
        static THREAD: Cell<(i64, i64)> = const { Cell::new((0, 0)) };
        /// The size of this thread's next zeroed allocation that is a dense
        /// witness ([`Untouched::announce`]); 0 for none.
        static ANNOUNCED: Cell<usize> = const { Cell::new(0) };
    }

    /// Scudo's cache of mapped blocks holds at most this many (Android's
    /// default), each of at most [`CACHED_BLOCK_BYTES`].
    const CACHED_BLOCKS: i64 = 32;

    /// The freed bytes counted: those of the size classes whole, those of
    /// the cached blocks up to what the cache can hold.
    fn counted_free(free: &AtomicI64, cached_free: &AtomicI64) -> i64 {
        let cached = cached_free.load(Relaxed).max(0);
        (free.load(Relaxed).max(0) - cached).max(0)
            + cached.min(CACHED_BLOCKS * CACHED_BLOCK_BYTES as i64)
    }

    fn accounts() -> [i64; 4] {
        let (sized, untouched) = (SIZED.load(Relaxed), UNTOUCHED.load(Relaxed));
        let held = sized + counted_free(&HELD_FREE, &HELD_CACHED_FREE);
        [
            ALLOCATED.load(Relaxed) - untouched,
            held - untouched,
            held,
            sized - untouched + counted_free(&KEPT_FREE, &KEPT_CACHED_FREE),
        ]
    }

    fn note_peaks() {
        let now = accounts();
        for (peak, now) in [&PEAK, &HELD_PEAK, &WHOLE_PEAK, &KEPT_PEAK]
            .into_iter()
            .zip(now)
        {
            peak.fetch_max(now, Relaxed);
        }
    }

    /// Whether allocations are counted: a run that measures instructions
    /// only turns the accounting off ([`stop`]) so that it measures the
    /// crate's allocations and not their bookkeeping.
    static COUNTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    /// Stops the accounting for the rest of the process: every account is
    /// meaningless from here.
    pub(crate) fn stop() {
        COUNTING.store(false, Relaxed);
    }

    /// The freed bytes kept per bucket since the operation began, largest
    /// first (measurement): `0x…` a size class, `≤…K` a cached block size.
    pub(crate) fn kept_report() -> String {
        let mut kept: Vec<(i64, String)> = (0..BUCKETS)
            .map(|bucket| {
                let name = match CLASSES.get(bucket) {
                    Some(size) => format!("{size:#x}"),
                    None => format!("≤{}K", 128 << (bucket - CLASSES.len())),
                };
                (
                    KEPT_HIGH[bucket].load(Relaxed) - IN_USE[bucket].load(Relaxed),
                    name,
                )
            })
            .filter(|(bytes, _)| *bytes >= 1 << 20)
            .collect();
        kept.sort_by_key(|(bytes, _)| std::cmp::Reverse(*bytes));
        kept.iter()
            .map(|(bytes, name)| format!("{name} {:.1}", *bytes as f64 / 1e6))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn add(bytes: usize) {
        if !COUNTING.load(Relaxed) {
            return;
        }
        let (bucket, sized) = sized(bytes);
        ALLOCATED.fetch_add(bytes as i64, Relaxed);
        SIZED.fetch_add(sized as i64, Relaxed);
        if let Some(bucket) = bucket {
            let sized = sized as i64;
            let before = IN_USE[bucket].fetch_add(sized, Relaxed);
            // The block takes freed bytes of its bucket as far as there are.
            for (high, free, cached) in [
                (&HELD_HIGH, &HELD_FREE, &HELD_CACHED_FREE),
                (&KEPT_HIGH, &KEPT_FREE, &KEPT_CACHED_FREE),
            ] {
                let high = high[bucket].fetch_max(before + sized, Relaxed);
                let taken = (high - before).clamp(0, sized);
                free.fetch_sub(taken, Relaxed);
                if bucket >= CLASSES.len() {
                    cached.fetch_sub(taken, Relaxed);
                }
            }
        }
        note_peaks();
        let _ = THREAD.try_with(|t| {
            let (live, peak) = t.get();
            let live = live + bytes as i64;
            t.set((live, peak.max(live)));
        });
    }

    fn sub(bytes: usize) {
        if !COUNTING.load(Relaxed) {
            return;
        }
        let (bucket, sized) = sized(bytes);
        ALLOCATED.fetch_sub(bytes as i64, Relaxed);
        SIZED.fetch_sub(sized as i64, Relaxed);
        if let Some(bucket) = bucket {
            IN_USE[bucket].fetch_sub(sized as i64, Relaxed);
            HELD_FREE.fetch_add(sized as i64, Relaxed);
            KEPT_FREE.fetch_add(sized as i64, Relaxed);
            if bucket >= CLASSES.len() {
                HELD_CACHED_FREE.fetch_add(sized as i64, Relaxed);
                KEPT_CACHED_FREE.fetch_add(sized as i64, Relaxed);
            }
        }
        let _ = THREAD.try_with(|t| {
            let (live, peak) = t.get();
            t.set((live - bytes as i64, peak));
        });
    }

    pub(crate) struct Counting;

    // SAFETY: every request is forwarded unchanged to the system allocator;
    // the counters never touch the blocks.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller's contract, forwarded.
            let block = unsafe { System.alloc(layout) };
            if !block.is_null() {
                add(layout.size());
            }
            block
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller's contract, forwarded.
            let block = unsafe { System.alloc_zeroed(layout) };
            if !block.is_null() {
                // An announced witness is untouched from its first instant.
                let announced =
                    ANNOUNCED.try_with(|size| size.get() == layout.size() && size.replace(0) != 0);
                if announced == Ok(true) {
                    register_region(block as usize, layout.size());
                }
                add(layout.size());
            }
            block
        }
        unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
            if layout.size() >= PAGE {
                release_region(block as usize);
            }
            sub(layout.size());
            // SAFETY: the caller's contract, forwarded.
            unsafe { System.dealloc(block, layout) }
        }
        unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: the caller's contract, forwarded.
            let moved = unsafe { System.realloc(block, layout, new_size) };
            if moved == block {
                sub(layout.size());
                add(new_size);
            } else if !moved.is_null() {
                // Both blocks exist while the old one's bytes are copied.
                add(new_size);
                sub(layout.size());
            }
            moved
        }
    }

    /// Live bytes now.
    pub(crate) fn live() -> u64 {
        accounts()[0].max(0) as u64
    }

    /// Held bytes now.
    pub(crate) fn held() -> u64 {
        accounts()[1].max(0) as u64
    }

    /// Whole bytes now.
    pub(crate) fn whole() -> u64 {
        accounts()[2].max(0) as u64
    }

    /// Kept bytes now.
    pub(crate) fn kept() -> u64 {
        accounts()[3].max(0) as u64
    }

    fn forget_free(high: &[AtomicI64; BUCKETS], free: [&AtomicI64; 2]) {
        for (high, in_use) in high.iter().zip(&IN_USE) {
            high.store(in_use.load(Relaxed), Relaxed);
        }
        for free in free {
            free.store(0, Relaxed);
        }
    }

    /// Requests to return free pages so far: by the process, and by this
    /// thread.
    static PURGES: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static THREAD_PURGES: Cell<usize> = const { Cell::new(0) };
    }

    /// The allocator was asked to return its free pages: no freed block is
    /// held from here.
    pub(crate) fn purged() {
        forget_free(&HELD_HIGH, [&HELD_FREE, &HELD_CACHED_FREE]);
        PURGES.fetch_add(1, Relaxed);
        THREAD_PURGES.with(|purges| purges.set(purges.get() + 1));
    }

    /// The requests so far of the process, and of this thread.
    pub(crate) fn purges() -> (usize, usize) {
        (PURGES.load(Relaxed), THREAD_PURGES.with(Cell::get))
    }

    /// An operation begins: the blocks freed before it are taken as
    /// returned.
    pub(crate) fn operation_started() {
        forget_free(&KEPT_HIGH, [&KEPT_FREE, &KEPT_CACHED_FREE]);
    }

    /// Runs `work` on this thread and returns its result, the most this
    /// thread's net allocation rose above its level at the start, and its
    /// net allocation at the end (negative when it freed more).
    pub(crate) fn thread_peak<T>(work: impl FnOnce() -> T) -> (T, i64, i64) {
        let start = THREAD.with(|t| {
            let (live, _) = t.get();
            t.set((live, live));
            live
        });
        let out = work();
        let (live, peak) = THREAD.with(Cell::get);
        (out, peak - start, live - start)
    }

    type Cells = [AtomicU64; 4];
    static TRACES: Mutex<Vec<Weak<Cells>>> = Mutex::new(Vec::new());

    /// Hands the high-water marks since the last call to every open trace.
    fn flush() {
        let now = [live(), held(), whole(), kept()].map(|bytes| bytes as i64);
        let peaks = [&PEAK, &HELD_PEAK, &WHOLE_PEAK, &KEPT_PEAK];
        let peaks: [u64; 4] =
            std::array::from_fn(|i| peaks[i].swap(now[i], Relaxed).max(now[i]) as u64);
        TRACES.lock().unwrap().retain(|trace| {
            trace.upgrade().is_some_and(|cells| {
                for (cell, peak) in cells.iter().zip(peaks) {
                    cell.fetch_max(peak, Relaxed);
                }
                true
            })
        });
    }

    /// One trace's exact high-water marks, phase by phase. Traces nest and
    /// overlap (a proof's inside an operation's): each sees every peak.
    pub(crate) struct PhasePeaks(Arc<Cells>);

    impl PhasePeaks {
        pub(crate) fn start() -> Self {
            flush();
            let cells = Arc::new([live(), held(), whole(), kept()].map(AtomicU64::new));
            TRACES.lock().unwrap().push(Arc::downgrade(&cells));
            PhasePeaks(cells)
        }

        /// The live, held, whole and kept high-water marks since the last
        /// call (or the start).
        pub(crate) fn take(&self) -> [u64; 4] {
            flush();
            check_regions();
            let now = [live(), held(), whole(), kept()];
            std::array::from_fn(|i| self.0[i].swap(now[i], Relaxed))
        }
    }

    const REGIONS: usize = 4;
    static REGION_AT: [AtomicUsize; REGIONS] = [const { AtomicUsize::new(0) }; REGIONS];
    static REGION_BYTES: [AtomicUsize; REGIONS] = [const { AtomicUsize::new(0) }; REGIONS];
    static REGION_UNTOUCHED: [AtomicI64; REGIONS] = [const { AtomicI64::new(0) }; REGIONS];
    /// The most a registered region's resident bytes exceeded the bytes of
    /// its pages counted as written (macOS `mincore`; 0 elsewhere).
    static REGION_EXCESS: AtomicI64 = AtomicI64::new(i64::MIN);
    /// The most resident bytes measured in one registered region.
    static REGION_RESIDENT: AtomicU64 = AtomicU64::new(0);

    /// Registers `bytes` just zero-allocated at `base`: its whole pages are
    /// untouched. With every slot taken nothing is registered.
    fn register_region(base: usize, bytes: usize) -> Option<usize> {
        let first = base.div_ceil(PAGE) * PAGE;
        let pages = (base + bytes).saturating_sub(first) / PAGE;
        let slot = (0..REGIONS).find(|slot| {
            REGION_AT[*slot]
                .compare_exchange(0, base, Relaxed, Relaxed)
                .is_ok()
        })?;
        let untouched = (pages * PAGE) as i64;
        REGION_BYTES[slot].store(bytes, Relaxed);
        REGION_UNTOUCHED[slot].store(untouched, Relaxed);
        UNTOUCHED.fetch_add(untouched, Relaxed);
        Some(slot)
    }

    /// A dense witness just zero-allocated, and which of its pages have been
    /// written since.
    pub(crate) struct Untouched {
        slot: Option<usize>,
        /// The first whole page's address and the whole pages.
        first: usize,
        written: Vec<u64>,
        base: usize,
    }

    impl Untouched {
        /// This thread's next zeroed allocation of exactly `bytes` is a
        /// dense witness: untouched from the instant it exists.
        pub(crate) fn announce(bytes: usize) {
            ANNOUNCED.with(|size| size.set(bytes));
        }

        /// The announced witness of `bytes` now at `at` (registered here if
        /// its allocation was not seen). Only whole pages count as
        /// untouched.
        pub(crate) fn new(at: *const u8, bytes: usize) -> Self {
            ANNOUNCED.with(|size| size.set(0));
            let base = at as usize;
            let first = base.div_ceil(PAGE) * PAGE;
            let pages = (base + bytes).saturating_sub(first) / PAGE;
            let slot = (0..REGIONS)
                .find(|slot| REGION_AT[*slot].load(Relaxed) == base)
                .or_else(|| register_region(base, bytes));
            Untouched {
                slot,
                first,
                written: vec![0; pages.div_ceil(64)],
                base,
            }
        }

        /// The byte at `offset` is written.
        pub(crate) fn write(&mut self, offset: usize) {
            let Some(slot) = self.slot else { return };
            let Some(page) = (self.base + offset)
                .checked_sub(self.first)
                .map(|b| b / PAGE)
            else {
                return;
            };
            let Some(word) = self.written.get_mut(page >> 6) else {
                return;
            };
            if *word >> (page & 63) & 1 == 0 {
                *word |= 1 << (page & 63);
                REGION_UNTOUCHED[slot].fetch_sub(PAGE as i64, Relaxed);
                UNTOUCHED.fetch_sub(PAGE as i64, Relaxed);
                note_peaks();
            }
        }

        /// Bytes of the pages written so far.
        pub(crate) fn written_bytes(&self) -> u64 {
            self.written
                .iter()
                .map(|w| w.count_ones() as u64)
                .sum::<u64>()
                * PAGE as u64
        }
    }

    /// A registered region is freed: its rows are wiped first, so count it
    /// whole from here.
    fn release_region(at: usize) {
        for slot in 0..REGIONS {
            if REGION_AT[slot].load(Relaxed) == at {
                let untouched = REGION_UNTOUCHED[slot].swap(0, Relaxed);
                UNTOUCHED.fetch_sub(untouched, Relaxed);
                note_peaks();
                REGION_AT[slot].store(0, Relaxed);
            }
        }
    }

    /// Measures each registered region's resident pages against the pages
    /// counted as written (macOS).
    fn check_regions() {
        for slot in 0..REGIONS {
            let (at, bytes) = (
                REGION_AT[slot].load(Relaxed),
                REGION_BYTES[slot].load(Relaxed),
            );
            if at == 0 {
                continue;
            }
            let first = at.div_ceil(PAGE) * PAGE;
            let pages = (at + bytes).saturating_sub(first) / PAGE;
            let Some(resident) = resident_pages(first, pages) else {
                continue;
            };
            let untouched = REGION_UNTOUCHED[slot].load(Relaxed);
            // (The region may have been freed since its address was read:
            // then it is no longer registered and the reading is dropped.)
            if REGION_AT[slot].load(Relaxed) != at {
                continue;
            }
            let counted = (pages * PAGE) as i64 - untouched;
            REGION_EXCESS.fetch_max((resident * PAGE) as i64 - counted, Relaxed);
            REGION_RESIDENT.fetch_max((resident * PAGE) as u64, Relaxed);
        }
    }

    /// The largest excess of measured resident bytes over counted written
    /// bytes in a registered region, and the most resident bytes measured in
    /// one, since the last call; `None` where no reading was taken.
    pub(crate) fn take_region_readings() -> Option<(i64, u64)> {
        let excess = REGION_EXCESS.swap(i64::MIN, Relaxed);
        let resident = REGION_RESIDENT.swap(0, Relaxed);
        (excess != i64::MIN).then_some((excess, resident))
    }

    #[cfg(target_os = "macos")]
    fn resident_pages(first: usize, pages: usize) -> Option<usize> {
        unsafe extern "C" {
            fn mincore(addr: *const std::ffi::c_void, len: usize, vec: *mut u8) -> i32;
            fn getpagesize() -> i32;
        }
        // SAFETY: no arguments, no side effects.
        if unsafe { getpagesize() } as usize != PAGE {
            return None;
        }
        let mut states = vec![0u8; pages];
        // SAFETY: `mincore` only reports on the address range and writes one
        // byte per page of it into `states`, which has `pages` bytes.
        let ok = unsafe { mincore(first as *const _, pages * PAGE, states.as_mut_ptr()) } == 0;
        ok.then(|| states.iter().filter(|state| **state & 1 != 0).count())
    }

    #[cfg(not(target_os = "macos"))]
    fn resident_pages(_: usize, _: usize) -> Option<usize> {
        None
    }
}

/// The system's own account of this process, for measurement runs on the
/// system allocator (the counting one stopped: it then only forwards). Linux
/// and Android read `/proc/self/status` (resident set, its anonymous part,
/// swap, and the kernel's resident high-water mark, which a write to
/// `clear_refs` resets); Apple reads `proc_pid_rusage` (resident set,
/// physical footprint and the kernel's footprint high-water mark of the
/// interval, which `proc_reset_footprint_interval` resets). A thread samples
/// the same readings every two milliseconds for the peaks the kernel does
/// not keep.
#[cfg(test)]
pub(crate) mod measured {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

    /// Bytes: resident set, anonymous resident pages, swap, physical
    /// footprint, and the kernel's own high-water marks of the resident set
    /// and of the footprint since the last [`reset_peak`] (0 where the
    /// system has no such reading).
    #[derive(Clone, Copy, Default)]
    pub(crate) struct Sample {
        pub rss: u64,
        pub anon: u64,
        pub swap: u64,
        pub footprint: u64,
        pub rss_peak: u64,
        pub footprint_peak: u64,
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn sample() -> Sample {
        use std::io::Read;
        // (A fixed buffer: the reading itself allocates nothing.)
        let mut text = [0u8; 4096];
        let length = std::fs::File::open("/proc/self/status")
            .and_then(|mut status| status.read(&mut text))
            .unwrap_or(0);
        let mut sample = Sample::default();
        for line in text[..length].split(|byte| *byte == b'\n') {
            let Some(colon) = line.iter().position(|byte| *byte == b':') else {
                continue;
            };
            let kb = line[colon + 1..]
                .iter()
                .filter(|byte| byte.is_ascii_digit())
                .fold(0u64, |value, digit| value * 10 + u64::from(digit - b'0'));
            let field = match &line[..colon] {
                b"VmRSS" => &mut sample.rss,
                b"RssAnon" => &mut sample.anon,
                b"VmSwap" => &mut sample.swap,
                b"VmHWM" => &mut sample.rss_peak,
                _ => continue,
            };
            *field = kb * 1024;
        }
        sample
    }

    /// The kernel's resident high-water mark starts again from now.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn reset_peak() {
        let _ = std::fs::write("/proc/self/clear_refs", b"5");
    }

    #[cfg(target_vendor = "apple")]
    unsafe extern "C" {
        fn getpid() -> i32;
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        fn proc_reset_footprint_interval(pid: i32) -> i32;
    }

    #[cfg(target_vendor = "apple")]
    pub(crate) fn sample() -> Sample {
        // <sys/resource.h> rusage_info_v4: a 16-byte uuid, then 35 64-bit
        // fields: ri_resident_size the 7th, ri_phys_footprint the 8th,
        // ri_interval_max_phys_footprint the 34th.
        let mut info = [0u64; 2 + 35];
        // SAFETY: proc_pid_rusage writes one rusage_info_v4 (296 bytes) into
        // `info`, which has that size and 8-byte alignment.
        if unsafe { proc_pid_rusage(getpid(), 4, info.as_mut_ptr()) } != 0 {
            return Sample::default();
        }
        Sample {
            rss: info[2 + 6],
            footprint: info[2 + 7],
            footprint_peak: info[2 + 33],
            ..Sample::default()
        }
    }

    /// The kernel's footprint high-water mark starts again from now.
    #[cfg(target_vendor = "apple")]
    pub(crate) fn reset_peak() {
        // SAFETY: resets this process's own footprint interval.
        unsafe {
            proc_reset_footprint_interval(getpid());
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    pub(crate) fn sample() -> Sample {
        Sample::default()
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    pub(crate) fn reset_peak() {}

    /// CPU nanoseconds of the calling thread.
    #[cfg(unix)]
    fn thread_cpu_ns() -> u64 {
        #[repr(C)]
        struct TimeSpec {
            sec: std::ffi::c_long,
            nsec: std::ffi::c_long,
        }
        unsafe extern "C" {
            fn clock_gettime(clock: i32, time: *mut TimeSpec) -> i32;
        }
        // CLOCK_THREAD_CPUTIME_ID (<time.h>).
        const THREAD_CPU: i32 = if cfg!(target_vendor = "apple") { 16 } else { 3 };
        let mut time = TimeSpec { sec: 0, nsec: 0 };
        // SAFETY: clock_gettime writes one timespec.
        if unsafe { clock_gettime(THREAD_CPU, &mut time) } != 0 {
            return 0;
        }
        time.sec as u64 * 1_000_000_000 + time.nsec as u64
    }

    #[cfg(not(unix))]
    fn thread_cpu_ns() -> u64 {
        0
    }

    /// The requests for free pages are left out (a measurement of what they
    /// are worth, and the stock behaviour where the base asks for none).
    static REQUESTS_OFF: AtomicBool = AtomicBool::new(false);
    /// Each request is timed and the resident set read around it.
    static TIMED: AtomicBool = AtomicBool::new(false);
    /// Requests made, their wall and thread CPU nanoseconds, the longest
    /// one's wall nanoseconds, and the resident bytes that left over them.
    static REQUESTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

    pub(crate) fn set_page_requests(on: bool) {
        REQUESTS_OFF.store(!on, Relaxed);
    }

    /// Android: sets the allocator's decay time as bionic's `M_DECAY_TIME`
    /// does (0: free pages go back as soon as the allocator's own rules
    /// allow; 1: about a second later, as the zygote sets it for an
    /// application). A process started from a shell has bionic's default.
    /// Returns whether the system took the setting.
    #[cfg(target_os = "android")]
    pub(crate) fn set_decay_time(seconds: i32) -> bool {
        unsafe extern "C" {
            fn mallopt(option: i32, value: i32) -> i32;
        }
        const M_DECAY_TIME: i32 = -100;
        // SAFETY: `mallopt` takes two integers.
        unsafe { mallopt(M_DECAY_TIME, seconds) != 0 }
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn set_decay_time(_: i32) -> bool {
        false
    }

    pub(crate) fn time_page_requests() {
        TIMED.store(true, Relaxed);
    }

    /// One request for free pages, as the switches above have it.
    pub(crate) fn page_request(request: fn()) {
        if REQUESTS_OFF.load(Relaxed) {
            return;
        }
        if !TIMED.load(Relaxed) {
            return request();
        }
        let before = sample().rss;
        let (wall, cpu) = (std::time::Instant::now(), thread_cpu_ns());
        request();
        let (wall, cpu) = (
            wall.elapsed().as_nanos() as u64,
            thread_cpu_ns().saturating_sub(cpu),
        );
        let returned = before.saturating_sub(sample().rss);
        REQUESTS[0].fetch_add(1, Relaxed);
        REQUESTS[1].fetch_add(wall, Relaxed);
        REQUESTS[2].fetch_add(cpu, Relaxed);
        REQUESTS[3].fetch_max(wall, Relaxed);
        REQUESTS[4].fetch_add(returned, Relaxed);
    }

    /// Sampled high-water marks since the last [`Reading::start`]: resident
    /// set, anonymous resident pages, swap, footprint.
    static PEAKS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static SAMPLER: std::sync::Once = std::sync::Once::new();

    fn note(sample: &Sample) {
        for (peak, now) in
            PEAKS
                .iter()
                .zip([sample.rss, sample.anon, sample.swap, sample.footprint])
        {
            peak.fetch_max(now, Relaxed);
        }
    }

    /// The process's memory over a stretch of work.
    pub(crate) struct Reading(Sample);

    impl Reading {
        pub(crate) fn start() -> Self {
            SAMPLER.call_once(|| {
                std::thread::spawn(|| {
                    loop {
                        note(&sample());
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                });
            });
            for count in &REQUESTS {
                count.store(0, Relaxed);
            }
            reset_peak();
            let start = sample();
            for (peak, now) in
                PEAKS
                    .iter()
                    .zip([start.rss, start.anon, start.swap, start.footprint])
            {
                peak.store(now, Relaxed);
            }
            Reading(start)
        }

        /// One line, in bytes and nanoseconds: the start, the peaks (the
        /// kernel's own where it keeps one, `0` where not), the end, and the
        /// requests for free pages made meanwhile.
        pub(crate) fn finish(self) -> String {
            let end = sample();
            note(&end);
            let [rss, anon, swap, footprint] = [0, 1, 2, 3].map(|i| PEAKS[i].load(Relaxed));
            let [requests, wall, cpu, longest, returned] =
                [0, 1, 2, 3, 4].map(|i| REQUESTS[i].load(Relaxed));
            let start = self.0;
            format!(
                "start_rss={} start_anon={} start_swap={} start_footprint={} peak_rss_kernel={} peak_rss_sampled={rss} peak_anon_sampled={anon} peak_swap_sampled={swap} peak_footprint_kernel={} peak_footprint_sampled={footprint} end_rss={} end_anon={} end_swap={} end_footprint={} page_requests={requests} request_wall_ns={wall} request_cpu_ns={cpu} request_longest_wall_ns={longest} request_returned_rss={returned}",
                start.rss,
                start.anon,
                start.swap,
                start.footprint,
                end.rss_peak,
                end.footprint_peak,
                end.rss,
                end.anon,
                end.swap,
                end.footprint,
            )
        }
    }
}

#[cfg(test)]
#[global_allocator]
static COUNTING: counted::Counting = counted::Counting;
