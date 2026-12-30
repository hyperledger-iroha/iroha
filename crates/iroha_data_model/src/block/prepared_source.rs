//! Share one whole-input identity across child decoders during the same immutable block borrow.

use std::cell::Cell;

use iroha_crypto::Hash;

#[derive(Clone, Copy)]
struct BorrowedSource {
    address: usize,
    len: usize,
    digest: Option<Hash>,
}

impl BorrowedSource {
    fn matches(&self, bytes: &[u8]) -> bool {
        self.address == bytes.as_ptr().addr() && self.len == bytes.len()
    }
}

thread_local! {
    static ACTIVE: Cell<Option<BorrowedSource>> = const { Cell::new(None) };
}

/// Limit reuse to this synchronous immutable whole-buffer borrow on this thread.
/// Separate calls, including retries, authenticate their current original bytes anew.
/// Nested field APIs retain their original pool, span and allocation ownership checks.
/// No address is dereferenced or retained beyond the borrow.
#[inline]
pub(crate) fn with_borrow<T>(bytes: &[u8], operation: impl FnOnce() -> T) -> T {
    with_source_digest(bytes, None, operation)
}

/// Only the parent reader seeds this borrow, after the fresh original
/// source has matched every byte of the earlier whole-input measurement.
/// An already active borrow retains its own digest and controls.
pub(super) fn with_source_digest<T>(
    bytes: &[u8],
    digest: Option<Hash>,
    operation: impl FnOnce() -> T,
) -> T {
    struct Restore<'a> {
        active: &'a Cell<Option<BorrowedSource>>,
        previous: Option<BorrowedSource>,
        _source: &'a [u8],
    }
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.active.set(self.previous);
        }
    }

    ACTIVE.with(|active| {
        if active.get().is_some_and(|source| source.matches(bytes)) {
            return operation();
        }
        let _restore = Restore {
            previous: active.replace(Some(BorrowedSource {
                address: bytes.as_ptr().addr(),
                len: bytes.len(),
                digest,
            })),
            active,
            _source: bytes,
        };
        operation()
    })
}

/// Exact BLAKE2b-256 over the complete original input. Standalone child operations
/// and different slices keep the ordinary whole-input computation.
#[inline]
pub(crate) fn hash(bytes: &[u8]) -> Hash {
    hash_with(bytes, |bytes| Hash::new(bytes))
}

#[inline]
fn hash_with(bytes: &[u8], compute: impl FnOnce(&[u8]) -> Hash) -> Hash {
    ACTIVE.with(|active| {
        let Some(mut source) = active.get().filter(|source| source.matches(bytes)) else {
            return compute(bytes);
        };
        if let Some(digest) = source.digest {
            return digest;
        }
        let digest = compute(bytes);
        source.digest = Some(digest);
        active.set(Some(source));
        digest
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_digest_stays_bound_to_the_complete_borrow() {
        let original = vec![1, 2, 3, 4, 5];
        let copy = original.clone();
        let digest = Hash::new(&original);
        let observed = Cell::new(0);
        let compute = |bytes: &[u8]| {
            hash_with(bytes, |v| {
                observed.set(observed.get() + 1);
                Hash::new(v)
            })
        };
        with_source_digest(&original, Some(digest), || {
            assert_eq!(compute(&original), digest);
            assert_eq!(observed.get(), 0);
            assert_eq!(compute(&copy), digest);
            assert_eq!(observed.get(), 1);
            assert_eq!(compute(&original[..3]), Hash::new(&original[..3]));
            assert_eq!(observed.get(), 2);
        });
        assert_eq!(compute(&original), digest);
        assert_eq!(observed.get(), 3);
    }

    #[test]
    fn only_complete_original_borrow_shares_a_single_digest() {
        let bytes = vec![17, 23, 9, 1];
        let copy = bytes.clone();
        let computes = Cell::new(0);
        let measured = |source: &[u8]| {
            hash_with(source, |input| {
                computes.set(computes.get() + 1);
                Hash::new(input)
            })
        };
        with_borrow(&bytes, || {
            for _ in 0..16 {
                assert_eq!(measured(&bytes), Hash::new(&bytes));
            }
            with_borrow(&bytes, || assert_eq!(measured(&bytes), Hash::new(&bytes)));
            assert_eq!(computes.get(), 1);
            assert_eq!(measured(&bytes[..3]), Hash::new(&bytes[..3]));
            assert_eq!(measured(&copy), Hash::new(&copy));
            assert_eq!(computes.get(), 3);
            with_borrow(&copy, || {
                assert_eq!(measured(&copy), Hash::new(&copy));
                assert_eq!(measured(&copy), Hash::new(&copy));
            });
            assert_eq!(measured(&bytes), Hash::new(&bytes));
            assert_eq!(computes.get(), 4);
        });
        assert_eq!(measured(&bytes), Hash::new(&bytes));
        assert_eq!(computes.get(), 5);
    }

    #[test]
    fn retry_after_in_place_mutation_authenticates_again() {
        let mut bytes = vec![1, 2, 3, 4];
        let address = bytes.as_ptr();
        let original = with_borrow(&bytes, || hash(&bytes));
        bytes[3] ^= 1;
        assert_eq!(address, bytes.as_ptr());
        let retry = with_borrow(&bytes, || hash(&bytes));
        assert_ne!(original, retry);
        assert_eq!(retry, Hash::new(&bytes));
    }

    #[test]
    fn refusal_and_unwind_restore_the_previous_borrow() {
        let outer = [1, 2, 3];
        let inner = [9, 8, 7];
        with_borrow(&outer, || {
            assert_eq!(hash(&outer), Hash::new(outer));
            let refused: Result<(), ()> = with_borrow(&inner, || Err(()));
            assert_eq!(refused, Err(()));
            assert!(
                std::panic::catch_unwind(|| {
                    with_borrow(&inner, || {
                        assert_eq!(hash(&inner), Hash::new(inner));
                        panic!("unwind nested decoder");
                    });
                })
                .is_err()
            );
            hash_with(&outer, |_| panic!("lost the outer borrow"));
        });
        assert!(ACTIVE.get().is_none());
    }
}
