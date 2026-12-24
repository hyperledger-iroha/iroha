//! Local Parliament credential and ballot preparation for C and JNI callers.
//! Registration and submission use separate network clients outside this module.
//! No caller ever receives a credential, tape, intent or pointer to a Rust job.

use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice, str,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
};

use iroha_data_model::governance::anonymous_ballot::{
    BALLOT_BOARD_RECORD_MAX_BYTES_V1 as BOARD, BALLOT_CONTEXT_MAX_BYTES_V1 as BODY,
};
use iroha_parliament_ballot::wallet::local::{self, LocalWalletJobV1};

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    windows
))]
mod java;

const DIRECTORY: usize = 4096;
const NETWORK: usize = 128;
const ACCOUNT: usize = 4096;
const ASSIGNMENT: usize = 64;
const CHOICE: usize = 7;
const DISCLOSURE: usize = 4096;
const REGISTRATION_JSON: usize = 1_048_576;

// Bound live workers including construction, cancellation, and a concurrent finish
// still holding the last reference after close. Never recycle an issued handle.
const MAX_JOBS: usize = 4;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicI64 = AtomicI64::new(1);
static JOBS: Mutex<BTreeMap<i64, Arc<Job>>> = Mutex::new(BTreeMap::new());

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Release);
    }
}

struct Job {
    worker: LocalWalletJobV1,
    finishing: AtomicBool,
    // Last to drop, after the worker has joined.
    _permit: Permit,
}

fn start(make: impl FnOnce() -> Option<LocalWalletJobV1>) -> Option<i64> {
    LIVE.try_update(Ordering::Acquire, Ordering::Relaxed, |n| {
        (n < MAX_JOBS).then_some(n + 1)
    })
    .ok()?;
    let permit = Permit;
    let worker = make()?;
    let id = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .ok()?;
    let job = Arc::new(Job {
        worker,
        finishing: AtomicBool::new(false),
        _permit: permit,
    });
    JOBS.lock().ok()?.insert(id, job);
    Some(id)
}

fn find(id: i64) -> Option<Arc<Job>> {
    JOBS.lock().ok()?.get(&id).cloned()
}

fn finish(id: i64) -> Option<Vec<u8>> {
    let job = find(id)?;
    if job.finishing.swap(true, Ordering::AcqRel) {
        return None;
    }
    // Keep cancellation reachable while waiting. A second finisher must never
    // evict the first finisher's cancellation handle, even on an error.
    let result = catch_unwind(AssertUnwindSafe(|| job.worker.finish()));
    JOBS.lock().ok()?.remove(&id);
    result.ok()?.ok()
}

fn cancel(id: i64) -> bool {
    find(id).is_some_and(|job| job.worker.cancel())
}

fn close(id: i64) {
    let job = JOBS.lock().ok().and_then(|mut jobs| jobs.remove(&id));
    if let Some(job) = job {
        job.worker.cancel();
        // Last reference joins on drop. A concurrent finish owns its own join.
    }
}

fn registration(
    directory: &[u8],
    network: &[u8],
    account: &[u8],
    body: &[u8],
    assignment: &[u8],
) -> Option<i64> {
    start(|| {
        local::start_registration_v1(
            str::from_utf8(directory).ok()?,
            str::from_utf8(network).ok()?,
            str::from_utf8(account).ok()?,
            body,
            str::from_utf8(assignment).ok()?,
        )
        .ok()
    })
}

fn disclosure(network: &[u8], seal: &[u8], board: &[u8]) -> Option<Vec<u8>> {
    local::disclosure_v1(str::from_utf8(network).ok()?, seal, board)
        .ok()
        .map(String::into_bytes)
}

fn ballot(
    directory: &[u8],
    network: &[u8],
    seal: &[u8],
    board: &[u8],
    choice: &[u8],
    acknowledgement: &[u8],
) -> Option<i64> {
    start(|| {
        local::start_ballot_v1(
            str::from_utf8(directory).ok()?,
            str::from_utf8(network).ok()?,
            seal,
            board,
            str::from_utf8(choice).ok()?,
            str::from_utf8(acknowledgement).ok()?,
        )
        .ok()
    })
}

fn guarded<T: Default>(action: impl FnOnce() -> Option<T>) -> T {
    catch_unwind(AssertUnwindSafe(action))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// # Safety
/// Non-null, in-bound inputs must be valid and immutable throughout the call.
unsafe fn borrow<'a>(p: *const u8, len: usize, max: usize) -> Option<&'a [u8]> {
    if p.is_null() || len == 0 || len > max {
        return None;
    }
    Some(unsafe { slice::from_raw_parts(p, len) })
}

/// # Safety
/// The caller supplies disjoint, writable pointer and length slots.
unsafe fn publish(
    out: *mut *mut u8,
    len: *mut usize,
    action: impl FnOnce() -> Option<Vec<u8>>,
) -> i32 {
    if out.is_null() || len.is_null() {
        return -1;
    }
    unsafe {
        out.write(ptr::null_mut());
        len.write(0);
    }
    let Some(Some(bytes)) = catch_unwind(AssertUnwindSafe(action)).ok() else {
        return -1;
    };
    unsafe { crate::write_bytes_usize(out, len, &bytes) }.map_or_else(|err| err, |()| 0)
}

/// Revision of the local wallet contract. The bridge ABI is checked separately.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_parliament_wallet_revision_v1() -> u32 {
    1
}

/// Reserve one create-only native enrollment job.
/// # Safety
/// Every input must be readable and immutable for the indicated length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_parliament_wallet_register_v1(
    directory: *const u8,
    directory_len: usize,
    network: *const u8,
    network_len: usize,
    account: *const u8,
    account_len: usize,
    body: *const u8,
    body_len: usize,
    assignment: *const u8,
    assignment_len: usize,
) -> i64 {
    guarded(|| unsafe {
        registration(
            borrow(directory, directory_len, DIRECTORY)?,
            borrow(network, network_len, NETWORK)?,
            borrow(account, account_len, ACCOUNT)?,
            borrow(body, body_len, BODY)?,
            borrow(assignment, assignment_len, ASSIGNMENT)?,
        )
    })
}

/// Re-encode the public registration as the expected draft instruction frame.
/// # Safety
/// The input is readable for its length and the two outputs are writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_parliament_wallet_registration_frame_v1(
    json: *const u8,
    json_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    unsafe {
        publish(out, out_len, || {
            local::registration_frame_v1(borrow(json, json_len, REGISTRATION_JSON)?).ok()
        })
    }
}

/// Verify the board against the caller's authenticated seal and render the local disclosure.
/// # Safety
/// Each input is readable for its length and the two outputs are writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_parliament_wallet_disclosure_v1(
    network: *const u8,
    network_len: usize,
    seal: *const u8,
    seal_len: usize,
    board: *const u8,
    board_len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    unsafe {
        publish(out, out_len, || {
            disclosure(
                borrow(network, network_len, NETWORK)?,
                borrow(seal, seal_len, BOARD)?,
                borrow(board, board_len, BOARD)?,
            )
        })
    }
}

/// Prepare one explicitly acknowledged choice with native proving and stamp mining.
/// # Safety
/// Every input must be readable and immutable for the indicated length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_parliament_wallet_vote_v1(
    directory: *const u8,
    directory_len: usize,
    network: *const u8,
    network_len: usize,
    seal: *const u8,
    seal_len: usize,
    board: *const u8,
    board_len: usize,
    choice: *const u8,
    choice_len: usize,
    ack: *const u8,
    ack_len: usize,
) -> i64 {
    guarded(|| unsafe {
        ballot(
            borrow(directory, directory_len, DIRECTORY)?,
            borrow(network, network_len, NETWORK)?,
            borrow(seal, seal_len, BOARD)?,
            borrow(board, board_len, BOARD)?,
            borrow(choice, choice_len, CHOICE)?,
            borrow(ack, ack_len, DISCLOSURE)?,
        )
    })
}

/// Consume a job and return public JSON or the canonical ballot frame.
/// # Safety
/// The two output slots must be writable and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_parliament_wallet_finish_v1(
    id: i64,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    unsafe { publish(out, out_len, || finish(id)) }
}

/// A nonzero result means the request suppresses native publication.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_parliament_wallet_cancel_v1(id: i64) -> i32 {
    guarded(|| Some(i32::from(cancel(id))))
}

/// Idempotently discard the handle. No worker or result ownership crosses this boundary.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_parliament_wallet_close_v1(id: i64) {
    guarded(|| {
        close(id);
        Some(())
    });
}

#[cfg(test)]
mod tests;
