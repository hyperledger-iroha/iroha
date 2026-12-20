//! Test-only classical oracle for one or two simulated note proofs.
//! Only the four exact final compression inputs per proof are programmed.
#![cfg(test)]
use super::transparent_stark::{PrivacyOuterDigestV1 as Digest, TransparentStarkDigestContextV1};
use std::sync::Mutex;

pub(super) mod history;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) context: TransparentStarkDigestContextV1,
    pub(super) role: Vec<u8>,
    pub(super) level: u64,
    pub(super) left: Digest,
    pub(super) right: Digest,
    pub(super) value: Digest,
}
// Every programmed compression is a node at index zero. The context
// includes profile, protocol and proof scope. Answers never enter a key.
impl Entry {
    pub(super) fn key(
        &self,
    ) -> (
        TransparentStarkDigestContextV1,
        Vec<u8>,
        u64,
        Digest,
        Digest,
    ) {
        (
            self.context,
            self.role.clone(),
            self.level,
            self.left,
            self.right,
        )
    }
}

// The verifier hashes roots on Rayon workers. Serialize the entire experiment,
// including its ordinary-hash controls, but never hold INPUTS during verification.
// A panic drops the installed answers before the next experiment can enter.
static EXPERIMENT: Mutex<()> = Mutex::new(());
static INPUTS: Mutex<Vec<(Entry, bool)>> = Mutex::new(Vec::new());

pub(super) struct Experiment {
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Experiment {
    pub(super) fn begin() -> Self {
        Self {
            _guard: EXPERIMENT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        }
    }
}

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
        .iter_mut()
        .find(|(e, _)| {
            e.context == context
                && e.role == role
                && e.level == level
                && e.left == left
                && e.right == right
        })
        .map(|(e, touched)| {
            *touched = true;
            e.value
        })
}
impl Experiment {
    /// Count distinct final compressions observed during the supplied verification.
    pub(super) fn with_fixture(&mut self, entries: Vec<Entry>, verify: impl FnOnce()) -> usize {
        assert!(matches!(entries.len(), 4 | 8));
        for proof in entries.chunks_exact(4) {
            let mut roles: Vec<_> = proof.iter().map(|e| e.role.as_slice()).collect();
            roles.sort();
            roles.dedup();
            assert_eq!(roles.len(), 4);
        }
        // Never replace a previous oracle answer, even if the desired roots match.
        for (index, entry) in entries.iter().enumerate() {
            assert_eq!(entry.level, 17);
            assert!(
                !entries[..index].iter().any(|prev| {
                    prev.context == entry.context
                        && prev.role == entry.role
                        && prev.left == entry.left
                        && prev.right == entry.right
                }),
                "duplicate programmed compression"
            );
        }
        let mut lock = INPUTS.lock().unwrap();
        assert!(lock.is_empty());
        *lock = entries.into_iter().map(|e| (e, false)).collect();
        drop(lock);
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                INPUTS.lock().unwrap().clear();
            }
        }
        let _cleanup = Cleanup;
        verify();
        let inputs = INPUTS.lock().unwrap();
        inputs.iter().filter(|(_, used)| *used).count()
    }
}

#[test]
#[should_panic(expected = "duplicate programmed compression")]
fn duplicate_compression_cannot_reprogram_an_earlier_proof() {
    let context = super::ivm_private_note::stark::private_note_protocol_v1()
        .domains
        .digest_context;
    let entries = (0..8u8)
        .map(|i| Entry {
            context,
            role: vec![i % 4],
            level: 17,
            left: Digest::from_bytes([1; 48]),
            right: Digest::from_bytes([2; 48]),
            value: Digest::from_bytes([i; 48]),
        })
        .collect();
    Experiment::begin().with_fixture(entries, || ());
}

#[test]
fn programmed_compressions_count_distinct_hits_and_clear_on_unwind() {
    let context = super::ivm_private_note::stark::private_note_protocol_v1()
        .domains
        .digest_context;
    let entries: Vec<_> = (0..4u8)
        .map(|i| Entry {
            context,
            role: vec![i],
            level: 17,
            left: Digest::from_bytes([1; 48]),
            right: Digest::from_bytes([2; 48]),
            value: Digest::from_bytes([i; 48]),
        })
        .collect();
    let mut session = Experiment::begin();
    let read = |role: u8| lookup(context, &[role], 17, 0, entries[0].left, entries[0].right);
    let touched = session.with_fixture(entries.clone(), || {
        for role in [0, 0, 3] {
            assert_eq!(read(role), Some(entries[usize::from(role)].value));
        }
        assert_eq!(read(4), None);
    });
    assert_eq!(touched, 2);
    assert_eq!(read(3), None);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.with_fixture(entries.clone(), || {
            assert!(read(3).is_some());
            panic!("interrupted model replay");
        });
    }));
    assert!(failed.is_err());
    assert_eq!(read(3), None);
    assert_eq!(session.with_fixture(entries.clone(), || ()), 0);
}
