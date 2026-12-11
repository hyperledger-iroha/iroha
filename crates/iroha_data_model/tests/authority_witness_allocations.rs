//! Heap requests of the witness steps a transaction passes before step A
//! (`specs/account_id_commitment.md` section 5.3): the structure check (W3),
//! the commitment over a witness, the binding (W1 to W4) and the borrowed keys
//! of section 5.4 read in place, and the counting lengths, observed on the
//! calling thread. Every request is forwarded unchanged to `System`.
#![allow(
    unsafe_code,
    reason = "isolated test allocator forwards every original System allocation contract"
)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId,
    account::{
        AccountController, AccountId, AuthorityWitness, AuthorityWitnessRef, MultisigMember,
        MultisigPolicy,
    },
    block::BlockHeader,
    isi::Log,
    transaction::{
        FeePaymentIntent, ReferencedKeys, SignedTransaction, signed::TransactionBuilder,
    },
};

struct ObservedAllocator;
thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
}
#[global_allocator]
static ALLOCATOR: ObservedAllocator = ObservedAllocator;
fn record() {
    let _ = ENABLED.try_with(|enabled| {
        if enabled.get() {
            let _ = COUNT.try_with(|count| count.set(count.get().saturating_add(1)));
        }
    });
}
// SAFETY: only fixed thread-local integers are recorded; every allocator input
// and pointer is forwarded unchanged.
unsafe impl GlobalAlloc for ObservedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record();
        // SAFETY: forward the original allocator request unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record();
        // SAFETY: forward the original allocator request unchanged.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record();
        // SAFETY: forward the caller's original allocation and new size unchanged.
        unsafe { System.realloc(pointer, layout, size) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: forward the caller's matching pointer and layout unchanged.
        unsafe { System.dealloc(pointer, layout) }
    }
}

/// Run `operation` and count the heap requests it makes on this thread.
fn measured<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ENABLED.with(|enabled| enabled.set(false));
        }
    }
    ENABLED.with(|enabled| assert!(!enabled.get(), "nested measurement"));
    COUNT.with(|count| count.set(0));
    ENABLED.with(|enabled| enabled.set(true));
    let reset = Reset;
    let value = operation();
    drop(reset);
    (value, COUNT.with(Cell::get))
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed([0x75; Hash::LENGTH]),
    ))
}

/// Sixteen members of two algorithms, so the members' canonical order mixes
/// algorithm names and key bytes.
fn signers() -> Vec<KeyPair> {
    (1..=16_u8)
        .map(|seed| {
            let algorithm = if seed % 2 == 0 {
                Algorithm::Secp256k1
            } else {
                Algorithm::Ed25519
            };
            KeyPair::from_seed(vec![seed; 32], algorithm)
        })
        .collect()
}

fn policy(signers: &[KeyPair], threshold: u16) -> MultisigPolicy {
    MultisigPolicy::new(
        threshold,
        signers
            .iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap()
}

fn builder(authority: AccountId) -> TransactionBuilder {
    TransactionBuilder::new(
        network(),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "witness allocations".into())])
}

#[test]
fn observer_counts_a_collected_vector() {
    let members = [1_u8, 2, 3];
    let (collected, count) = measured(|| black_box(members.iter().copied().collect::<Vec<_>>()));
    assert_eq!(collected, members);
    assert_eq!(count, 1);
}

#[test]
fn w3_and_the_commitment_read_the_members_in_place() {
    let signers = signers();
    let controller = AccountController::multisig(policy(&signers, 9));
    let owned = AuthorityWitness::try_from_controller(&controller).unwrap();
    let views = [
        ("the carried witness", owned.view()),
        (
            "the controller's view",
            AuthorityWitnessRef::try_from_controller(&controller).unwrap(),
        ),
    ];
    for (case, view) in views {
        // One pass outside the measurement, so lazily initialized state is
        // not counted against the checks.
        view.check_structure().unwrap();
        view.commitment_id_bytes().unwrap();
        let (structure, count) = measured(|| view.check_structure());
        assert!(structure.is_ok(), "{case}: {structure:?}");
        assert_eq!(count, 0, "{case}: W3 allocated");
        let (commitment, count) = measured(|| view.commitment_id_bytes());
        assert_eq!(commitment, controller.commitment_id_bytes(), "{case}");
        assert_eq!(count, 0, "{case}: the commitment allocated");
    }
}

#[test]
fn a_bound_authority_yields_its_referenced_keys_without_allocating() {
    let signers = signers();
    let policy = policy(&signers, 3);
    // Members 1, 4 and 9 in canonical order sign.
    let chosen: Vec<&KeyPair> = [1_usize, 4, 9]
        .into_iter()
        .map(|index| {
            let key = policy.members()[index].public_key();
            signers
                .iter()
                .find(|signer| signer.public_key() == key)
                .unwrap()
        })
        .collect();
    let multisig = builder(AccountId::new_multisig(policy.clone()))
        .sign_multisig_with_policy(&policy, chosen.iter().map(|signer| signer.private_key()));
    multisig.verify_signature().unwrap();
    let single_signer = KeyPair::from_seed(vec![40; 32], Algorithm::Ed25519);
    let single = builder(AccountId::new(single_signer.public_key().clone()))
        .sign(single_signer.private_key());
    single.verify_signature().unwrap();

    let read = |transaction: &SignedTransaction| {
        let keys = transaction
            .bound_authority_witness()
            .and_then(|bound| bound.referenced_keys())
            .unwrap();
        // Step A's algorithm half reads each referenced algorithm in place.
        match keys {
            ReferencedKeys::Single { algorithm, key } => (ed25519_count([algorithm]), key.len()),
            ReferencedKeys::Multisig(members) => (
                ed25519_count(members.iter().map(|member| member.algorithm)),
                members.len(),
            ),
        }
    };
    for (case, transaction, referenced) in [
        ("a single key", &single, 32),
        ("three of sixteen members", &multisig, 3),
    ] {
        let expected = read(transaction);
        assert_eq!(expected.1, referenced, "{case}");
        let (keys, count) = measured(|| read(transaction));
        assert_eq!(keys, expected, "{case}");
        assert_eq!(count, 0, "{case}: W1 to W4 or the bundle checks allocated");
    }
}

/// How many of `algorithms` are Ed25519, counted without a heap.
fn ed25519_count(algorithms: impl IntoIterator<Item = Algorithm>) -> usize {
    algorithms
        .into_iter()
        .filter(|algorithm| *algorithm == Algorithm::Ed25519)
        .count()
}

#[test]
fn witness_and_frame_lengths_are_counted_without_an_output_buffer() {
    let signers = signers();
    let policy = policy(&signers, 16);
    let transaction = builder(AccountId::new_multisig(policy.clone()))
        .sign_multisig_with_policy(&policy, signers.iter().map(KeyPair::private_key));
    let carried = transaction.carried_authority_witness();
    let witness_len = carried.encoded_len().unwrap();
    let frame_len = transaction.canonical_frame_len().unwrap();
    assert_eq!(witness_len, carried.encode().len());
    assert_eq!(
        frame_len,
        norito::encode_canonical(&transaction).unwrap().len()
    );
    let ((witness, frame), count) =
        measured(|| (carried.encoded_len(), transaction.canonical_frame_len()));
    assert_eq!(witness.ok(), Some(witness_len));
    assert_eq!(frame.ok(), Some(frame_len));
    assert_eq!(count, 0, "a counting length allocated");
}
