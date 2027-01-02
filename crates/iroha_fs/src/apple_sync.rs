//! Apple sync classes for publications that need ordering at every step and durability only
//! at their commit points (fcntl(2)).
//!
//! `F_FULLFSYNC` asks the drive to flush its cache: everything fsync'd on that device before it
//! is persisted when it returns, and it costs milliseconds. `F_BARRIERFSYNC` is fsync plus a
//! barrier: I/O flushed before it is persisted before any I/O after it, and nothing is known
//! persisted when it returns. Apple SSDs implement the barrier. An ordered sync records its device;
//! [`fence`] flushes each device with ordered syncs since its last fence once. [`commit`] does the
//! same for the syncs of one closure on one thread.
//!
//! `fsync` alone hands I/O to the drive, which may persist it in any order until the next barrier
//! or flush of that device orders or persists it. A barrier drains the drive's queue and costs
//! about half a flush, fsync(2) almost nothing. A [`deferred`] sync is that fsync(2), recorded
//! like an ordered one.
#![allow(
    unsafe_code,
    reason = "F_BARRIERFSYNC is reached through fcntl, which rustix does not wrap"
)]

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs::File,
    io,
    os::{fd::AsRawFd as _, unix::fs::MetadataExt as _},
    path::Path,
    sync::{Mutex, PoisonError},
};

// sys/fcntl.h.
const F_BARRIERFSYNC: i32 = 85;

unsafe extern "C" {
    fn fcntl(descriptor: i32, command: i32, ...) -> i32;
}

/// One device with unflushed syncs: a retained descriptor to flush it and its sync epochs.
struct Device {
    file: File,
    directory: bool,
    ordered: u64,
    fenced: u64,
}

static DEVICES: Mutex<BTreeMap<u64, Device>> = Mutex::new(BTreeMap::new());

std::thread_local! {
    /// The commit this thread is running: one descriptor per device its syncs wrote to.
    static COMMIT: RefCell<Option<BTreeMap<u64, File>>> = const { RefCell::new(None) };
    /// Whether this thread's syncs are [`deferred`] ones ([`defer`]).
    static DEFERRED: Cell<bool> = const { Cell::new(false) };
    #[cfg(test)]
    pub(super) static COMMIT_FLUSHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Steps that a commit ordered with a barrier.
    #[cfg(test)]
    pub(super) static COMMIT_BARRIERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn barrier(file: &File) -> io::Result<()> {
    loop {
        // SAFETY: the descriptor stays open for the call; F_BARRIERFSYNC reads no argument.
        if unsafe { fcntl(file.as_raw_fd(), F_BARRIERFSYNC) } != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// A same-device directory sync completes this write without a process-wide fence.
pub(crate) fn before_rename(file: &File) -> io::Result<()> {
    barrier_or_flush(file)
}

/// Order `file` before later I/O on its device, or flush it where the device has no barrier.
fn barrier_or_flush(file: &File) -> io::Result<()> {
    match barrier(file) {
        Err(error)
            if matches!(
                rustix::io::Errno::from_io_error(&error),
                Some(
                    rustix::io::Errno::NOTSUP
                        | rustix::io::Errno::OPNOTSUPP
                        | rustix::io::Errno::INVAL
                        | rustix::io::Errno::NOTTY
                )
            ) =>
        {
            file.sync_all()
        }
        result => result,
    }
}

/// Order `file`'s data and metadata before any later I/O on its device without waiting for
/// media, and record the device for the next [`fence`].
pub(super) fn ordered(file: &File) -> io::Result<()> {
    barrier_or_flush(file)?;
    record(file)
}

/// Hand `file`'s data and metadata to its device, for a later barrier there to order and for the
/// [`commit`] this thread is running, or the next [`fence`], to persist.
pub(super) fn deferred(file: &File) -> io::Result<()> {
    rustix::io::retry_on_intr(|| rustix::fs::fsync(file))?;
    if COMMIT.with_borrow(Option::is_some) {
        return join_commit(file);
    }
    record(file)
}

/// Record the device of `file` for the next [`fence`].
fn record(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
    match devices.get_mut(&metadata.dev()) {
        Some(device) => {
            device.ordered += 1;
            // Prefer a directory: a retained staged file would keep its unlinked inode alive.
            if !device.directory && metadata.is_dir() {
                device.file = file.try_clone()?;
                device.directory = true;
            }
        }
        None => {
            devices.insert(
                metadata.dev(),
                Device {
                    file: file.try_clone()?,
                    directory: metadata.is_dir(),
                    ordered: 1,
                    fenced: 0,
                },
            );
        }
    }
    Ok(())
}

/// Persist every ordered or deferred sync made so far: one `F_FULLFSYNC` per device with such
/// syncs since its last fence. Returns the number of devices flushed.
pub(super) fn fence() -> io::Result<u64> {
    flush_pending(None)
}

/// [`fence`] every device but the one that holds `path`.
pub(super) fn fence_others(path: &Path) -> io::Result<u64> {
    flush_pending(Some(std::fs::metadata(path)?.dev()))
}

fn flush_pending(except: Option<u64>) -> io::Result<u64> {
    let mut pending = Vec::new();
    {
        let devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
        for (id, device) in devices.iter() {
            if device.ordered != device.fenced && Some(*id) != except {
                pending.push((*id, device.file.try_clone()?, device.ordered));
            }
        }
    }
    let mut flushed = 0;
    for (id, file, ordered) in pending {
        // Never hold the registry across the flush: ordered syncs continue meanwhile and stay
        // recorded for the next fence.
        rustix::fs::fcntl_fullfsync(&file)?;
        let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(device) = devices.get_mut(&id) {
            device.fenced = device.fenced.max(ordered);
        }
        flushed += 1;
    }
    Ok(flushed)
}

/// Make `file` durable, or order it and leave the flush to the [`commit`] this thread is running,
/// or leave both to later syncs inside [`defer`].
pub(super) fn sync(file: &File) -> io::Result<()> {
    if DEFERRED.get() {
        return deferred(file);
    }
    if COMMIT.with_borrow(Option::is_none) {
        return file.sync_all();
    }
    #[cfg(test)]
    COMMIT_BARRIERS.set(COMMIT_BARRIERS.get() + 1);
    barrier_or_flush(file)?;
    join_commit(file)
}

/// Leave the flush of `file`'s device to the [`commit`] this thread is running.
fn join_commit(file: &File) -> io::Result<()> {
    let device = file.metadata()?.dev();
    let file = file.try_clone()?;
    COMMIT.with_borrow_mut(|commit| {
        commit
            .as_mut()
            .expect("the commit outlives its syncs")
            .insert(device, file);
    });
    Ok(())
}

/// Restores this thread's choice of deferred syncs, also when the work unwinds.
struct Syncs(bool);

impl Syncs {
    fn set(deferred: bool) -> Self {
        Self(DEFERRED.replace(deferred))
    }
}

impl Drop for Syncs {
    fn drop(&mut self) {
        DEFERRED.set(self.0);
    }
}

/// Run `work` with this thread's syncs [`deferred`].
pub(super) fn defer<T>(work: impl FnOnce() -> T) -> T {
    let _syncs = Syncs::set(true);
    work()
}

/// Ends the outermost commit of this thread, also when its work unwinds.
struct Commit;

impl Commit {
    fn flush() -> io::Result<()> {
        let mut result = Ok(());
        // Attempt every device: a failure on one must not leave another unflushed.
        for file in COMMIT.take().unwrap_or_default().into_values() {
            #[cfg(test)]
            COMMIT_FLUSHES.set(COMMIT_FLUSHES.get() + 1);
            let flushed = rustix::fs::fcntl_fullfsync(&file).map_err(io::Error::from);
            result = result.and(flushed);
        }
        result
    }
}

impl Drop for Commit {
    fn drop(&mut self) {
        let _ = Self::flush();
    }
}

/// Run `work` with this thread's syncs ordered, then flush each device they wrote to once.
pub(super) fn commit<T, E>(
    work: impl FnOnce() -> Result<T, E>,
    flush_error: impl FnOnce(io::Error) -> E,
) -> Result<T, E> {
    // A commit orders its own steps, wherever it runs.
    let syncs = Syncs::set(false);
    if COMMIT.with_borrow(Option::is_some) {
        return work();
    }
    COMMIT.set(Some(BTreeMap::new()));
    let commit = Commit;
    let result = work();
    drop(syncs);
    let flushed = Commit::flush();
    drop(commit);
    // A partial write can leave earlier publications with uncertain durability.
    // Notify their owner even when the caller will receive the work error.
    let flushed = flushed.map_err(flush_error);
    let value = result?;
    flushed?;
    Ok(value)
}

/// Add a pending device, as a sync on another volume would; false if it is known.
#[cfg(test)]
pub(super) fn register(id: u64, file: File) -> bool {
    let device = Device {
        file,
        directory: true,
        ordered: 1,
        fenced: 0,
    };
    let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
    devices.insert(id, device).is_none()
}

/// Remove a device added by [`register`].
#[cfg(test)]
pub(super) fn forget(id: u64) {
    let mut devices = DEVICES.lock().unwrap_or_else(PoisonError::into_inner);
    devices.remove(&id);
}

#[test]
fn failed_work_still_reports_a_failed_flush_to_the_store() {
    let mut poisoned = false;
    let result = commit(
        || {
            // A pipe cannot be flushed with F_FULLFSYNC. Supply it at the flush
            // boundary so the failure is independent of the host filesystem.
            let (reader, _writer) = io::pipe().unwrap();
            let fd = std::os::fd::OwnedFd::from(reader);
            COMMIT.with_borrow_mut(|devices| {
                devices.as_mut().unwrap().insert(0, File::from(fd));
            });
            Err::<(), _>("write failed")
        },
        |_| {
            poisoned = true;
            "flush failed"
        },
    );
    assert_eq!(result, Err("write failed"));
    assert!(poisoned);
}
