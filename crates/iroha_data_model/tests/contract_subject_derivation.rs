//! Contract subject IDs: the protocol account of the address literal
//! (`specs/account_id_commitment.md` section 6.10), derived without heap
//! allocation.
// This separate test binary observes the production derivation through GlobalAlloc.
#![allow(unsafe_code)]

use iroha_data_model::{
    account::{AccountClass, AccountId, commitment, protocol_domains},
    smart_contract::ContractAddress,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};

const KNOWN_ADDRESS: &str = "irohac1qyqqqqqqqqqqqqpze5aq5vfxha4qlvu4q80e0ff4yesw50c37z96q";

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static REQUESTS: Cell<usize> = const { Cell::new(0) };
}

struct TrackingAllocator;
#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

fn record_request() {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        let _ = REQUESTS.try_with(|requests| requests.set(requests.get() + 1));
    }
}

// SAFETY: every operation forwards the original pointer and layout to System.
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_request();
        // SAFETY: the caller's allocation contract is passed through unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_request();
        // SAFETY: the caller's allocation contract is passed through unchanged.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record_request();
        // SAFETY: the live System allocation and requested size are forwarded.
        unsafe { System.realloc(pointer, layout, size) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the pointer and layout are from the matching System allocation.
        unsafe { System.dealloc(pointer, layout) }
    }
}

fn measured<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    struct StopTracking;
    impl Drop for StopTracking {
        fn drop(&mut self) {
            TRACKING.with(|tracking| tracking.set(false));
        }
    }
    assert!(!TRACKING.with(Cell::get), "nested measurement");
    REQUESTS.with(|requests| requests.set(0));
    TRACKING.with(|tracking| tracking.set(true));
    let stop = StopTracking;
    let result = operation();
    drop(stop);
    (result, REQUESTS.with(Cell::get))
}

fn pinned_address() -> ContractAddress {
    KNOWN_ADDRESS.parse().expect("existing V1 address vector")
}

/// The section 3 protocol preimage, framed by hand: header, the framed domain,
/// the field count and each framed field, every length a big-endian u64.
fn reference_preimage(literal: &str) -> Vec<u8> {
    let frame = |bytes: &[u8]| {
        let mut out = (bytes.len() as u64).to_be_bytes().to_vec();
        out.extend_from_slice(bytes);
        out
    };
    let mut preimage = vec![AccountClass::Protocol.header()];
    preimage.extend(frame(b"iroha:contract-subject:v1"));
    preimage.extend_from_slice(&1_u64.to_be_bytes());
    preimage.extend(frame(literal.as_bytes()));
    preimage
}

#[test]
fn subject_is_the_protocol_commitment_of_the_address_literal() {
    let address = pinned_address();
    let preimage = reference_preimage(KNOWN_ADDRESS);
    assert_eq!(
        commitment::protocol_preimage(
            protocol_domains::CONTRACT_SUBJECT,
            &[KNOWN_ADDRESS.as_bytes()]
        ),
        preimage
    );
    let subject = address.subject_id();
    assert_eq!(subject.class(), AccountClass::Protocol);
    assert_eq!(
        subject.id_bytes().digest(),
        commitment::commitment_digest(&preimage)
    );
    assert_eq!(
        subject,
        AccountId::protocol(
            protocol_domains::CONTRACT_SUBJECT,
            &[KNOWN_ADDRESS.as_bytes()]
        )
    );
}

#[test]
fn distinct_addresses_have_distinct_subjects() {
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"contract-subject-derivation",
        )),
    );
    let deployer = AccountId::new(
        iroha_crypto::KeyPair::from_seed(vec![0x31; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let subjects: Vec<_> = (0..8)
        .map(|nonce| {
            ContractAddress::derive(
                &network,
                &deployer,
                nonce,
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
            )
            .unwrap()
            .subject_id()
        })
        .collect();
    for (index, subject) in subjects.iter().enumerate() {
        assert!(!subjects[..index].contains(subject));
    }
}

#[test]
fn subject_derivation_has_no_heap_allocation() {
    let address = pinned_address();
    let expected = address.subject_id();
    let (subject, count) = measured(|| black_box(&address).subject_id());
    assert_eq!(subject, expected);
    assert_eq!(count, 0, "a protocol ID is hashed into its 50 inline bytes");
}

#[test]
fn allocator_observer_detects_real_backing_and_retires_after_unwind() {
    let (backing, count) = measured(|| black_box(vec![0x5a_u8; 73]));
    assert!(count > 0, "physical allocation must be visible");
    drop(backing);
    let panic = std::panic::catch_unwind(|| measured(|| panic!("allocation observer unwind")));
    assert!(panic.is_err());
    assert!(!TRACKING.with(Cell::get));
    assert_eq!(measured(|| ()).1, 0);
}
