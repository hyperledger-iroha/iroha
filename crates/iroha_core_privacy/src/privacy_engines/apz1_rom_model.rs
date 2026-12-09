//! In-memory, test-only classical oracle for the single APZ1 simulation experiment.
//! The only defined entries are the four exact final compression inputs of this fixture.
#![cfg(test)]
use super::transparent_stark::{PrivacyOuterDigestV1 as Digest, TransparentStarkDigestContextV1};
use std::sync::Mutex;

pub(super) struct Entry {
    pub(super) context: TransparentStarkDigestContextV1,
    pub(super) role: Vec<u8>,
    pub(super) level: u64,
    pub(super) left: Digest,
    pub(super) right: Digest,
    pub(super) value: Digest,
}
// Global, not thread-local: the verifier hashes the four roots on rayon workers.
// No other test can observe it: an entry matches only at level 17, index 0, with the
// exact context, role and the simulator's random 48-byte children. `with_fixture`
// refuses a non-empty table, so two concurrent experiments panic instead of sharing,
// and its guard clears the table on return and on unwind; no lock is held meanwhile.
static INPUTS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
pub(super) fn lookup(
    context: TransparentStarkDigestContextV1,
    role: &[u8],
    level: u64,
    index: u64,
    left: Digest,
    right: Digest,
) -> Option<Digest> {
    if level != 17 || index != 0 {
        return None;
    }
    INPUTS
        .lock()
        .unwrap()
        .iter()
        .find(|e| {
            e.context == context
                && e.role == role
                && e.level == level
                && e.left == left
                && e.right == right
        })
        .map(|e| e.value)
}
pub(super) fn with_fixture<R>(entries: Vec<Entry>, experiment: impl FnOnce() -> R) -> R {
    let mut roles: Vec<_> = entries.iter().map(|e| e.role.as_slice()).collect();
    roles.sort();
    roles.dedup();
    assert_eq!(roles.len(), 4);
    assert_eq!(entries.len(), 4);
    let mut lock = INPUTS.lock().unwrap();
    assert!(lock.is_empty());
    *lock = entries;
    drop(lock);
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            INPUTS.lock().unwrap().clear();
        }
    }
    let _cleanup = Cleanup;
    experiment()
}
