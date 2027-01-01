//! Test probe of the identity work done on the signed transactions of watched authorities.
//!
//! This module exists only in this crate's own test build and with the `identity-probe`
//! feature, which test crates enable through a dev-dependency edge. Without either, the
//! entry points below carry no counter, no lock and no branch.
//!
//! A [`Watch`] counts, for one authority, every call of a [`SignedTransaction`] identity
//! entry point: [`SignedTransaction::hash`], [`SignedTransaction::hash_as_entrypoint`],
//! [`SignedTransaction::try_hash_as_entrypoint`],
//! [`SignedTransaction::prepare_entrypoint_identity`],
//! [`SignedTransaction::prepare_signed_intent`] and
//! [`SignedTransaction::canonical_identities`]. A call counts whether or not the
//! transaction's memo already holds the hash, so a test sees any identity request made before
//! a check, even on an envelope whose memo another path filled. Each call counts once: an
//! entry point does not count again through the entry points it is built from.
//! [`Watch::computations`] separately counts the serializations: each call that found no
//! memo and so encoded the intent, and every `prepare_signed_intent` and
//! `canonical_identities` call, which always encode the payload.
//!
//! Isolation under the parallel test runner: counts are kept per watched authority in one
//! process-wide table, so work on any thread (rayon, blocking pools) counts, and a test
//! isolates its count by watching an authority that no other test signs for, for example
//! one built from its own key seed. Two watches of one authority, nested or concurrent, each
//! count the calls made since that watch was created; the row is removed when the last of
//! them is dropped.
//!
//! Lock order: the table's mutex is a leaf lock. It is held only inside this module's
//! functions, never while calling code outside it (only the authority's comparison and clone
//! run under it), so it can be held alongside any other probe's lock, such as Core's
//! `admission_work` table, in either order without deadlock. A poisoned lock is recovered,
//! so a failing test does not disturb the counts of the others.
use std::{
    collections::BTreeMap,
    sync::{LazyLock, Mutex, PoisonError},
};

use crate::{account::AccountId, transaction::SignedTransaction};

/// The counts of one watched authority since its row was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Row {
    /// Live watches of this authority.
    watchers: usize,
    /// Identity entry point calls.
    calls: usize,
    /// Identity serializations.
    computations: usize,
}

static WATCHED: LazyLock<Mutex<BTreeMap<AccountId, Row>>> = LazyLock::new(Mutex::default);

fn with_table<T>(f: impl FnOnce(&mut BTreeMap<AccountId, Row>) -> T) -> T {
    f(&mut WATCHED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Count one identity entry point call on `transaction` if its authority is watched.
pub(super) fn note_call(transaction: &SignedTransaction) {
    with_table(|table| {
        if let Some(row) = table.get_mut(transaction.authority()) {
            row.calls += 1;
        }
    });
}

/// Count one identity serialization of `transaction` if its authority is watched.
pub(super) fn note_computation(transaction: &SignedTransaction) {
    with_table(|table| {
        if let Some(row) = table.get_mut(transaction.authority()) {
            row.computations += 1;
        }
    });
}

/// Counts the identity work on one authority's signed transactions until dropped.
#[derive(Debug)]
pub struct Watch {
    authority: AccountId,
    calls_at_start: usize,
    computations_at_start: usize,
}

impl Watch {
    /// Start counting the identity work on `authority`'s transactions, from zero.
    pub fn new(authority: &AccountId) -> Self {
        with_table(|table| {
            let row = table.entry(authority.clone()).or_default();
            row.watchers += 1;
            Self {
                authority: authority.clone(),
                calls_at_start: row.calls,
                computations_at_start: row.computations,
            }
        })
    }

    fn row(&self) -> Row {
        with_table(|table| table.get(&self.authority).copied())
            .expect("a live watch keeps its authority's row")
    }

    /// Identity entry point calls on the watched authority's transactions since this watch
    /// was created, memo hits included.
    #[must_use]
    pub fn hashes(&self) -> usize {
        self.row().calls - self.calls_at_start
    }

    /// Identity serializations of the watched authority's transactions since this watch was
    /// created: entry point calls that found no memo, and every `prepare_signed_intent` and
    /// `canonical_identities` call.
    #[must_use]
    pub fn computations(&self) -> usize {
        self.row().computations - self.computations_at_start
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        with_table(|table| {
            if let Some(row) = table.get_mut(&self.authority) {
                row.watchers -= 1;
                if row.watchers == 0 {
                    table.remove(&self.authority);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};

    use super::{
        super::{
            ExternalEntrypointRef, FeePaymentIntent, TransactionBuilder, TransactionEntrypoint,
            TransactionPayload, test_network_id,
        },
        *,
    };
    use crate::{Level, prelude::Log};

    type Identities = (
        HashOf<TransactionPayload>,
        HashOf<SignedTransaction>,
        usize,
        HashOf<TransactionEntrypoint>,
    );

    /// A transaction signed by an authority that only the calling test uses.
    fn signed_by(seed: u8) -> SignedTransaction {
        let key_pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        TransactionBuilder::new(
            test_network_id(0x51),
            AccountId::new(key_pair.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "identity probe".into())])
        .sign(key_pair.private_key())
    }

    fn identities(transaction: &SignedTransaction) -> Identities {
        let identities = transaction.canonical_identities().expect("identities");
        (
            identities.payload_hash,
            identities.envelope_hash,
            identities.envelope_len,
            identities.entrypoint.hash(),
        )
    }

    fn watched(authority: &AccountId) -> bool {
        with_table(|table| table.contains_key(authority))
    }

    #[test]
    fn each_entry_point_counts_one_call_and_memo_hits_count() {
        let transaction = signed_by(0xA1);
        let watch = Watch::new(transaction.authority());
        assert_eq!((watch.hashes(), watch.computations()), (0, 0));

        let _ = transaction.hash();
        assert_eq!(watch.hashes(), 1, "hash counts once, not per inner step");
        assert_eq!(watch.computations(), 1, "the cold memo is filled once");

        let _ = transaction.hash_as_entrypoint();
        assert_eq!(watch.hashes(), 2, "a memo hit still counts as a call");
        let _ = transaction.try_hash_as_entrypoint();
        assert_eq!(watch.hashes(), 3);
        let _ = transaction.prepare_entrypoint_identity();
        assert_eq!(watch.hashes(), 4);
        assert_eq!(watch.computations(), 1, "memo hits serialize nothing");

        let _ = transaction.canonical_identities();
        assert_eq!(watch.hashes(), 5);
        assert_eq!(
            watch.computations(),
            2,
            "canonical identities always encode the envelope"
        );

        let _ = transaction.prepare_signed_intent();
        assert_eq!(watch.hashes(), 6);
        assert_eq!(watch.computations(), 3, "the payload hash always encodes");
    }

    #[test]
    fn a_cold_memo_counts_one_computation_per_call_that_finds_it_empty() {
        let transaction = signed_by(0xA2);
        let watch = Watch::new(transaction.authority());
        let _ = transaction.prepare_entrypoint_identity();
        let _ = transaction.clone().try_hash_as_entrypoint();
        assert_eq!(watch.hashes(), 2);
        assert_eq!(
            watch.computations(),
            2,
            "preparation leaves the memo cold and a clone starts cold"
        );
    }

    #[test]
    fn an_unwatched_authority_counts_nothing() {
        let watched_transaction = signed_by(0xA3);
        let other = signed_by(0xA4);
        let watch = Watch::new(watched_transaction.authority());
        let _ = other.hash();
        let _ = other.canonical_identities();
        assert_eq!((watch.hashes(), watch.computations()), (0, 0));
        assert!(!watched(other.authority()));
    }

    #[test]
    fn nested_watches_count_from_their_own_start_and_the_last_drop_removes_the_row() {
        let transaction = signed_by(0xA5);
        let authority = transaction.authority().clone();
        let outer = Watch::new(&authority);
        let _ = transaction.hash();
        let inner = Watch::new(&authority);
        assert_eq!(inner.hashes(), 0, "a new watch starts from zero");
        let _ = transaction.hash();
        assert_eq!((outer.hashes(), inner.hashes()), (2, 1));
        drop(inner);
        let _ = transaction.hash();
        assert_eq!(
            outer.hashes(),
            3,
            "dropping the inner watch keeps the outer count"
        );
        drop(outer);
        assert!(!watched(&authority), "the last drop removes the row");
        let _ = transaction.hash();
        let again = Watch::new(&authority);
        assert_eq!(
            again.hashes(),
            0,
            "calls made while unwatched are not counted"
        );
    }

    #[test]
    fn calls_on_other_threads_count_exactly() {
        const THREADS: usize = 8;
        const CALLS: usize = 25;
        let transaction = signed_by(0xA6);
        let neighbour = signed_by(0xA7);
        let watch = Watch::new(transaction.authority());
        let neighbour_watch = Watch::new(neighbour.authority());
        let barrier = Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for thread in 0..THREADS {
                let (transaction, neighbour, barrier) = (&transaction, &neighbour, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..CALLS {
                        let _ = transaction.hash_as_entrypoint();
                        if thread % 2 == 0 {
                            let _ = neighbour.hash();
                        }
                    }
                });
            }
        });
        assert_eq!(watch.hashes(), THREADS * CALLS);
        assert_eq!(neighbour_watch.hashes(), THREADS / 2 * CALLS);
        assert!(watch.computations() >= 1);
    }

    #[test]
    fn results_are_unchanged_while_watched() {
        let transaction = signed_by(0xA8);
        let expected_entrypoint = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(
            Hash::from(HashOf::new(&ExternalEntrypointRef(transaction.payload()))),
        );
        let unwatched = transaction.clone();
        let before = (
            unwatched.hash(),
            unwatched.hash_as_entrypoint(),
            unwatched.try_hash_as_entrypoint().expect("hash"),
            unwatched
                .prepare_entrypoint_identity()
                .expect("prepare")
                .hash(),
            identities(&unwatched),
        );
        let watch = Watch::new(transaction.authority());
        let after = (
            transaction.hash(),
            transaction.hash_as_entrypoint(),
            transaction.try_hash_as_entrypoint().expect("hash"),
            transaction
                .prepare_entrypoint_identity()
                .expect("prepare")
                .hash(),
            identities(&transaction),
        );
        assert_eq!(before, after);
        assert_eq!(after.1, expected_entrypoint);
        assert_eq!(Hash::from(after.0), Hash::from(expected_entrypoint));
        assert_eq!(watch.hashes(), 5);
    }
}
