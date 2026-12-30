//! Allocator refusal and deallocation ordering for key custody, and SM hot-path allocations.

use iroha_allocation::{
    AllocationBudget, AllocationCharge, ChargedBuffer, ChargedBufferFromChargeError,
    RetainedPayload,
};
use iroha_crypto::{Algorithm, KeyPair, PublicKey, PublicKeyAllocationError};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, RefCell},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
};

struct Observer;
static SERIAL: Mutex<()> = Mutex::new(());
static CALLS: AtomicUsize = AtomicUsize::new(0);
static POINTER: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
static RESERVED_AT_ALLOC: AtomicUsize = AtomicUsize::new(0);
static RESERVED_AT_FREE: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static POOL: RefCell<Option<AllocationBudget>> = const { RefCell::new(None) };
}

fn reserved() -> usize {
    POOL.try_with(|pool| {
        pool.borrow()
            .as_ref()
            .map_or(0, AllocationBudget::reserved_bytes)
    })
    .unwrap_or(0)
}

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Observer {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let enabled = ENABLED.try_with(Cell::get).unwrap_or(false);
        if enabled {
            CALLS.fetch_add(1, SeqCst);
            RESERVED_AT_ALLOC.store(reserved(), SeqCst);
            if FAIL.with(Cell::get) {
                return std::ptr::null_mut();
            }
        }
        // SAFETY: unchanged exact request to the system allocator.
        let pointer = unsafe { System.alloc(layout) };
        if enabled {
            POINTER.store(pointer as usize, SeqCst);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let tracked = POINTER
            .compare_exchange(pointer as usize, 0, SeqCst, SeqCst)
            .is_ok();
        // SAFETY: return the original allocation with its unchanged layout.
        unsafe { System.dealloc(pointer, layout) };
        if tracked {
            RESERVED_AT_FREE.store(reserved(), SeqCst);
            FREES.fetch_add(1, SeqCst);
        }
    }
}
#[global_allocator]
static ALLOCATOR: Observer = Observer;

fn arm(pool: &AllocationBudget, fail: bool) {
    assert_eq!(POINTER.load(SeqCst), 0);
    CALLS.store(0, SeqCst);
    FREES.store(0, SeqCst);
    RESERVED_AT_ALLOC.store(0, SeqCst);
    RESERVED_AT_FREE.store(0, SeqCst);
    POOL.with(|stored| *stored.borrow_mut() = Some(pool.clone()));
    FAIL.with(|flag| flag.set(fail));
    ENABLED.with(|flag| flag.set(true));
}
fn disarm() {
    ENABLED.with(|flag| flag.set(false));
}
fn key() -> KeyPair {
    #[cfg(feature = "bls")]
    let algorithm = Algorithm::BlsNormal;
    #[cfg(not(feature = "bls"))]
    let algorithm = Algorithm::Ed25519;
    KeyPair::try_from_seed(vec![0x61; 32], algorithm).unwrap()
}
fn charge(pool: &AllocationBudget, layout: Layout) -> AllocationCharge {
    pool.try_reserve(layout).unwrap().try_split(layout).unwrap()
}

#[test]
fn exact_key_refusal_preserves_source_and_original_prepaid_charge_for_retry() {
    let _serial = SERIAL.lock().unwrap();
    let pair = key();
    let source = pair.public_key();
    let source_pointer = source.try_to_bytes().unwrap().1.as_ptr();
    let layout = source.retained_allocation_layout();
    let pool = AllocationBudget::new(layout.size());
    let original = charge(&pool, layout);
    arm(&pool, true);
    let result = source.try_clone_from_charge(&pool, original);
    disarm();
    let (original, error) = match result {
        Err(error) => error,
        Ok(_) => panic!("the physical allocator was instructed to refuse"),
    };
    assert!(matches!(error, PublicKeyAllocationError::Allocation(
        ChargedBufferFromChargeError::Allocator { layout: refused }) if refused == layout));
    assert_eq!(CALLS.load(SeqCst), 1);
    assert_eq!(original.layout(), layout);
    assert!(original.belongs_to(&pool));
    assert_eq!(pool.reserved_bytes(), layout.size());
    assert_eq!(source.try_to_bytes().unwrap().1.as_ptr(), source_pointer);
    // Already prepaid ownership does not re-enter admission after policy shrinks.
    pool.set_limit_bytes(0);
    arm(&pool, false);
    let copied = source.try_clone_from_charge(&pool, original).unwrap();
    disarm();
    assert_eq!(CALLS.load(SeqCst), 1);
    assert_eq!(copied.get(), source);
    assert_ne!(
        copied.get().try_to_bytes().unwrap().1.as_ptr(),
        source_pointer
    );
    assert_eq!(RESERVED_AT_ALLOC.load(SeqCst), layout.size());
    drop(copied);
    assert_eq!(FREES.load(SeqCst), 1);
    assert_eq!(RESERVED_AT_FREE.load(SeqCst), layout.size());
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn wrong_source_and_layout_are_rejected_before_any_allocation_or_refund() {
    let _serial = SERIAL.lock().unwrap();
    let pair = key();
    let source = pair.public_key();
    let layout = source.retained_allocation_layout();
    let pool = AllocationBudget::new(4096);
    let foreign = AllocationBudget::new(4096);
    let original = charge(&foreign, layout);
    arm(&pool, true);
    let result = source.try_clone_from_charge(&pool, original);
    disarm();
    let (original, error) = match result {
        Err(error) => error,
        Ok(_) => panic!("equal limits cannot relabel original source custody"),
    };
    assert_eq!(error, PublicKeyAllocationError::ForeignPool);
    assert_eq!(CALLS.load(SeqCst), 0);
    assert!(original.belongs_to(&foreign));
    assert_eq!(foreign.reserved_bytes(), layout.size());
    drop(original);
    assert_eq!(foreign.reserved_bytes(), 0);
    for wrong in [
        Layout::from_size_align(layout.size() + 1, 1).unwrap(),
        Layout::from_size_align(layout.size(), 2).unwrap(),
    ] {
        let original = charge(&pool, wrong);
        arm(&pool, true);
        let result = source.try_clone_from_charge(&pool, original);
        disarm();
        let (original, error) = match result {
            Err(error) => error,
            Ok(_) => panic!("exact size and alignment must match before allocation"),
        };
        assert!(matches!(error, PublicKeyAllocationError::Allocation(
            ChargedBufferFromChargeError::LayoutMismatch { expected, actual })
            if expected == layout && actual == wrong));
        assert_eq!(CALLS.load(SeqCst), 0);
        assert_eq!(original.layout(), wrong);
        assert_eq!(pool.reserved_bytes(), wrong.size());
        drop(original);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
#[allow(unsafe_code)]
fn original_compact_allocation_survives_canonical_field_moves_until_final_owner_drop() {
    struct Canonical {
        key: PublicKey,
    }
    let _serial = SERIAL.lock().unwrap();
    let pair = key();
    let source = pair.public_key();
    let layout = source.retained_allocation_layout();
    let ledger_layout = Layout::array::<AllocationCharge>(1).unwrap();
    let pool = AllocationBudget::new(layout.size() + ledger_layout.size());
    let mut ledger = ChargedBuffer::new(1, &pool).unwrap();
    let original = charge(&pool, layout);
    arm(&pool, false);
    let copied = source.try_clone_from_charge(&pool, original).unwrap();
    disarm();
    let pointer = copied.get().try_to_bytes().unwrap().1.as_ptr();
    // SAFETY: the exact compact key and its one charge are immediately moved
    // into the private canonical payload and same-pool ledger without failure.
    let (key, original) = unsafe { copied.into_allocation_parts() };
    ledger.push_reserved(original);
    let payload = unsafe { RetainedPayload::try_new(Canonical { key }, ledger, &pool) }
        .unwrap_or_else(|refusal| {
            panic!(
                "every exact allocation belongs to the original execution pool: {}",
                refusal.2
            )
        });
    // SAFETY: the only field is moved unchanged into a new inline record. No
    // allocation, mutation, clone, drop or sharing of its compact bytes occurs.
    let published = unsafe { payload.map_payload(|canonical| (canonical, 7_u64)) };
    assert_eq!(CALLS.load(SeqCst), 1);
    assert_eq!(
        published.get().0.key.try_to_bytes().unwrap().1.as_ptr(),
        pointer
    );
    assert_eq!(&published.get().0.key, source);
    assert_eq!(pool.reserved_bytes(), layout.size() + ledger_layout.size());
    drop(published);
    assert_eq!(FREES.load(SeqCst), 1);
    assert_eq!(
        RESERVED_AT_FREE.load(SeqCst),
        layout.size() + ledger_layout.size()
    );
    assert_eq!(pool.reserved_bytes(), 0);
}

#[cfg(any(feature = "sm", feature = "gost"))]
fn observe_allocations<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    struct EndObservation;
    impl Drop for EndObservation {
        fn drop(&mut self) {
            disarm();
        }
    }
    // Observe actual allocation calls only. Retained compact bytes, owned SM2
    // identifiers, and public error Strings are not funded by this observation pool.
    let observation = AllocationBudget::new(0);
    arm(&observation, false);
    let guard = EndObservation;
    let result = operation();
    drop(guard);
    (result, CALLS.load(SeqCst))
}

#[cfg(feature = "sm")]
#[test]
fn sm2_derives_directly_into_one_compact_key_allocation() {
    use iroha_crypto::{
        PrivateKey, Sm2PrivateKey, Sm2PublicKey, sm::encode_sm2_private_key_payload,
    };

    let _serial = SERIAL.lock().unwrap();
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(8191),
    ] {
        let raw = [0x23; 32];
        let key = Sm2PrivateKey::from_bytes(id, &raw).unwrap();
        let (cloned, calls) = observe_allocations(|| key.clone());
        assert_eq!(
            calls,
            usize::from(!id.is_empty() && id != Sm2PublicKey::DEFAULT_DISTID)
        );
        drop(cloned);
        let payload = encode_sm2_private_key_payload(id, &raw).unwrap();
        let (decoded, calls) = observe_allocations(|| {
            iroha_crypto::sm::decode_sm2_private_key_payload(&payload).unwrap()
        });
        assert_eq!(
            calls,
            usize::from(!id.is_empty() && id != Sm2PublicKey::DEFAULT_DISTID)
        );
        assert_eq!(decoded.distid(), id);
        assert_eq!(decoded.secret_bytes()[..], raw);
        drop(decoded);
        let private = PrivateKey::from_bytes(Algorithm::Sm2, &payload).unwrap();
        let (compact, calls) =
            observe_allocations(|| PublicKey::from_private_key(&private).unwrap());
        assert_eq!(calls, 1);
        assert_eq!(compact.try_to_bytes().unwrap().1.len(), 2 + id.len() + 65);
        drop(compact);
        assert_eq!(FREES.load(SeqCst), 1);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_text_export_allocates_only_the_returned_string() {
    use iroha_crypto::{Sm2PrivateKey, Sm2PublicKey, sm::encode_sm2_public_key_payload};
    let _serial = SERIAL.lock().unwrap();
    let key = Sm2PrivateKey::from_seed("export", b"SM2 export allocations")
        .unwrap()
        .public_key();
    let sec1 = key.to_sec1_bytes(false);
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(8191),
    ] {
        let public = Sm2PublicKey::from_sec1_bytes(id, &sec1).unwrap();
        let (text, calls) = observe_allocations(|| public.try_to_prefixed_string().unwrap());
        assert_eq!(calls, 1);
        assert_eq!(text.capacity(), text.len());
        let compact = text.parse::<PublicKey>().unwrap();
        assert_eq!(
            compact.to_bytes().1,
            encode_sm2_public_key_payload(id, &sec1).unwrap()
        );
        drop(text);
        assert_eq!(FREES.load(SeqCst), 1);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_raw_private_hex_allocates_scratch_only_above_64_bytes() {
    use iroha_crypto::{PrivateKey, Sm2PublicKey, sm::encode_sm2_private_key_payload};
    let _serial = SERIAL.lock().unwrap();
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(30),
        &"a".repeat(31),
        &"a".repeat(8191),
    ] {
        let envelope = encode_sm2_private_key_payload(id, &[0x35; 32]).unwrap();
        let text = hex::encode_upper(&envelope);
        let (decoded, calls) =
            observe_allocations(|| PrivateKey::from_hex(Algorithm::Sm2, &text).unwrap());
        let retained_id = usize::from(!id.is_empty() && id != Sm2PublicKey::DEFAULT_DISTID);
        assert_eq!(calls, 1 + retained_id + usize::from(envelope.len() > 64));
        assert_eq!(decoded.to_bytes().1, envelope);
        drop(decoded);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_raw_envelope_and_signature_hex_allocate_only_the_retained_bytes() {
    use iroha_crypto::{Signature, Sm2PrivateKey, Sm2PublicKey, sm::encode_sm2_public_key_payload};
    let _serial = SERIAL.lock().unwrap();
    let private = Sm2PrivateKey::from_seed("hex", b"raw SM2 hex allocations").unwrap();
    let point = private.public_key().to_sec1_bytes(false);
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(8191),
    ] {
        let envelope = encode_sm2_public_key_payload(id, &point).unwrap();
        let hex = format!("0X{}", hex::encode_upper(&envelope));
        let expected = PublicKey::from_bytes(Algorithm::Sm2, &envelope).unwrap();
        let (decoded, calls) =
            observe_allocations(|| PublicKey::from_hex(Algorithm::Sm2, &hex).unwrap());
        assert_eq!(decoded, expected);
        assert_eq!(calls, 1);
        drop(decoded);
        assert_eq!(FREES.load(SeqCst), 1);
    }
    let sig = private.sign(b"raw signature").as_bytes();
    let text = format!("0x{}", hex::encode(sig));
    for checked in [false, true] {
        let (decoded, calls) = observe_allocations(|| {
            if checked {
                Signature::try_from_hex(&text).unwrap()
            } else {
                Signature::from_hex(&text).unwrap()
            }
        });
        assert_eq!(decoded.payload(), sig);
        assert_eq!(calls, 1);
        drop(decoded);
        assert_eq!(FREES.load(SeqCst), 1);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_sec1_hex_allocates_only_the_owned_identifier() {
    use iroha_crypto::{Sm2PrivateKey, Sm2PublicKey};
    let _serial = SERIAL.lock().unwrap();
    let public = Sm2PrivateKey::from_seed("hex", b"SEC1 import allocations")
        .unwrap()
        .public_key();
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(8191),
    ] {
        for compressed in [false, true] {
            let sec1 = public.to_sec1_bytes(compressed);
            let expected = Sm2PublicKey::from_sec1_bytes(id, &sec1).unwrap();
            let hex = hex::encode_upper(&sec1);
            let (decoded, calls) =
                observe_allocations(|| Sm2PublicKey::from_hex(id, &hex).unwrap());
            assert_eq!(decoded, expected);
            assert_eq!(calls, usize::from(!id.is_empty()));
        }
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_text_import_allocates_one_decode_buffer_and_one_compact_key() {
    use iroha_crypto::{Sm2PrivateKey, Sm2PublicKey};
    let _serial = SERIAL.lock().unwrap();
    let key = Sm2PrivateKey::from_seed("import", b"SM2 import allocations")
        .unwrap()
        .public_key();
    let point = key.to_sec1_bytes(false);
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"a".repeat(8191),
    ] {
        let public = Sm2PublicKey::from_sec1_bytes(id, &point).unwrap();
        let prefixed = public.try_to_prefixed_string().unwrap();
        let bare = prefixed.split_once(':').unwrap().1;
        for text in [bare, prefixed.as_str()] {
            let (compact, calls) = observe_allocations(|| text.parse::<PublicKey>().unwrap());
            assert_eq!(calls, 2);
            assert_eq!(compact.to_string(), bare);
            drop(compact);
            assert_eq!(FREES.load(SeqCst), 1);
        }
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_private_text_export_only_allocates_the_returned_string() {
    use iroha_crypto::{
        ExposedPrivateKey, PrivateKey, Sm2PublicKey, sm::encode_sm2_private_key_payload,
    };
    let _serial = SERIAL.lock().unwrap();
    for id in [
        "",
        Sm2PublicKey::DEFAULT_DISTID,
        "署名者-é",
        &"z".repeat(8191),
    ] {
        let payload = encode_sm2_private_key_payload(id, &[0x52; 32]).unwrap();
        let key = ExposedPrivateKey(PrivateKey::from_bytes(Algorithm::Sm2, &payload).unwrap());
        for prefixed in [false, true] {
            let (text, calls) = observe_allocations(|| {
                if prefixed {
                    key.try_to_prefixed_string().unwrap()
                } else {
                    key.try_to_multihash_string().unwrap()
                }
            });
            assert_eq!(calls, 1);
            assert_eq!(text.capacity(), text.len());
            assert_eq!(text.starts_with("sm2:"), prefixed);
            let decoded: PrivateKey = text.parse().unwrap();
            assert_eq!(decoded.try_payload().unwrap(), payload);
            drop(text);
            assert_eq!(FREES.load(SeqCst), 1);
        }
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_hex_signature_parsing_uses_fixed_storage_and_preserves_errors() {
    use iroha_crypto::Sm2Signature;
    let _serial = SERIAL.lock().unwrap();
    let raw = [0x2a; Sm2Signature::LENGTH];
    for text in [hex::encode(raw), hex::encode_upper(raw), "2a2A".repeat(32)] {
        let (signature, calls) = observe_allocations(|| Sm2Signature::from_hex(&text).unwrap());
        assert_eq!(calls, 0);
        assert_eq!(signature.as_bytes(), raw);
    }
    for text in ["", "00", &"0".repeat(130), "!", "00x!", &"!0".repeat(65)] {
        let expected = match hex::decode(text) {
            Ok(_) => "expected 64 bytes for SM2 signature".to_owned(),
            Err(err) => format!("invalid hex: {err}"),
        };
        assert_eq!(
            Sm2Signature::from_hex(text).unwrap_err(),
            iroha_crypto::error::ParseError::Invalid(expected)
        );
    }
    assert!(Sm2Signature::from_hex("00".repeat(64)).is_err());
    assert!(Sm2Signature::from_hex("ff".repeat(64)).is_err());
}

#[cfg(feature = "sm")]
#[test]
fn sm2_der_export_allocates_only_the_encoded_signature() {
    let _serial = SERIAL.lock().unwrap();
    for (r, s) in [([0x81; 32], [0x82; 32]), ([0; 32], [1; 32])] {
        let signature = iroha_crypto::Sm2Signature { r, s };
        let (der, calls) = observe_allocations(|| signature.try_as_der().unwrap());
        assert_eq!(calls, 1);
        assert_eq!(der.capacity(), der.len());
        drop(der);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm3_hash_uses_no_heap_for_message_blocks_or_padding() {
    use sm3::{Digest, Sm3};

    let _serial = SERIAL.lock().unwrap();
    let message = [0x52; 65_536];
    for len in [0, 55, 56, 64, message.len() - 1, message.len()] {
        let input = &message[..len];
        let expected: [u8; 32] = Sm3::digest(input).into();
        let (digest, calls) = observe_allocations(|| iroha_crypto::Sm3Digest::hash(input));
        assert_eq!(digest.as_bytes(), &expected);
        assert_eq!(calls, 0, "heap allocation while hashing {len} bytes");
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm4_gcm_allocates_only_the_returned_payload() {
    let _serial = SERIAL.lock().unwrap();
    let key = iroha_crypto::Sm4Key::new([0x19; 16]);
    let message = [0x52; 65536];
    for len in [0, 1, 16, 17, message.len()] {
        let mut nonce = [0; 12];
        nonce[8..].copy_from_slice(&(len as u32).to_be_bytes());
        let (sealed, calls) =
            observe_allocations(|| key.encrypt_gcm(&nonce, b"aad", &message[..len]));
        let (ciphertext, tag) = sealed.unwrap();
        assert_eq!(calls, usize::from(len != 0));
        assert_eq!(ciphertext.capacity(), len);
        // Release the allocation tracked by the seal observation before arming
        // the observer for open. The input copy is outside both measurements.
        let input = ciphertext.clone();
        drop(ciphertext);
        let (opened, calls) = observe_allocations(|| key.decrypt_gcm(&nonce, b"aad", &input, &tag));
        let plaintext = opened.unwrap();
        assert_eq!(calls, usize::from(len != 0));
        assert_eq!(plaintext.capacity(), len);
        assert_eq!(plaintext, &message[..len]);
    }
}

#[cfg(feature = "sm")]
#[test]
fn sm2_public_payload_allocates_only_its_retained_identifier() {
    use iroha_crypto::sm::{
        Sm2PrivateKey, decode_sm2_public_key_payload, encode_sm2_public_key_payload,
    };

    let _serial = SERIAL.lock().unwrap();
    let private = Sm2PrivateKey::from_seed("署名者-é", b"SM2 payload custody").unwrap();
    let public = private.public_key();
    let envelope =
        encode_sm2_public_key_payload(public.distid(), &public.to_sec1_bytes(false)).unwrap();
    let (result, calls) = observe_allocations(|| decode_sm2_public_key_payload(&envelope));
    let decoded = result.unwrap();
    assert_eq!(calls, 1, "only the dependency-owned identifier remains");
    assert_eq!(FREES.load(SeqCst), 0);
    assert_eq!(decoded, public);
    assert_eq!(decoded.distid(), public.distid());
    drop(decoded);
    assert_eq!(FREES.load(SeqCst), 1);
    assert_eq!(POINTER.load(SeqCst), 0);
}

#[cfg(feature = "sm")]
#[test]
fn sm2_equality_compares_exact_identity_and_point_without_allocation() {
    use iroha_crypto::sm::{Sm2PrivateKey, Sm2PublicKey};

    let _serial = SERIAL.lock().unwrap();
    let key = Sm2PrivateKey::from_seed("署名者-é", b"SM2 equality custody")
        .unwrap()
        .public_key();
    let same = Sm2PublicKey::from_sec1_bytes(key.distid(), &key.to_sec1_bytes(false)).unwrap();
    let different_identity =
        Sm2PublicKey::from_sec1_bytes("署名者-e\u{301}", &key.to_sec1_bytes(false)).unwrap();
    let different_point = Sm2PrivateKey::from_seed(key.distid(), b"distinct SM2 point")
        .unwrap()
        .public_key();
    let (comparisons, calls) = observe_allocations(|| {
        std::hint::black_box([
            key == same,
            key == different_identity,
            key == different_point,
            same == key,
        ])
    });
    assert_eq!(comparisons, [true, false, false, true]);
    assert_eq!(calls, 0);
}

#[cfg(feature = "sm")]
#[test]
fn compact_sm2_constructor_retains_only_its_original_envelope_allocation() {
    use iroha_crypto::sm::{Sm2PrivateKey, encode_sm2_public_key_payload};
    let _serial = SERIAL.lock().unwrap();
    let id = "x".repeat(8191);
    let owned = Sm2PrivateKey::from_seed(&id, b"compact SM2 custody")
        .unwrap()
        .public_key();
    let envelope = encode_sm2_public_key_payload(&id, &owned.to_sec1_bytes(false)).unwrap();
    let (result, calls) = observe_allocations(|| PublicKey::from_bytes(Algorithm::Sm2, &envelope));
    let key = result.unwrap();
    assert_eq!(calls, 1, "only the final compact envelope is retained");
    assert_eq!(FREES.load(SeqCst), 0);
    assert_eq!(key.to_bytes(), (Algorithm::Sm2, envelope.as_slice()));
    drop(key);
    assert_eq!(FREES.load(SeqCst), 1);
}

#[cfg(feature = "sm")]
#[test]
fn ordinary_typed_and_admission_sm2_verification_allocate_nothing() {
    use iroha_crypto::sm::{Sm2PrivateKey, encode_sm2_public_key_payload};
    use iroha_crypto::{
        Error, Hash, HashOf, Signature, SignatureOf, verify_signature_for_admission,
    };
    let _serial = SERIAL.lock().unwrap();
    let private = Sm2PrivateKey::from_seed("署名者-é", b"SM2 borrowed verification").unwrap();
    let owned = private.public_key();
    let envelope =
        encode_sm2_public_key_payload(owned.distid(), &owned.to_sec1_bytes(false)).unwrap();
    let key = PublicKey::from_bytes(Algorithm::Sm2, &envelope).unwrap();
    let hash = HashOf::<()>::from_untyped_unchecked(Hash::prehashed([0x61; 32]));
    let raw = private.sign(hash.as_ref());
    let signature = Signature::from_bytes(&raw.as_bytes());
    let typed = SignatureOf::<()>::from_signature(signature.clone());
    for _ in 0..3 {
        let (results, allocations) = observe_allocations(|| {
            [
                signature.verify(&key, hash.as_ref()),
                typed.verify_hash(&key, hash),
                verify_signature_for_admission(&signature, &key, hash.as_ref()),
                owned.verify(hash.as_ref(), &raw),
            ]
        });
        assert_eq!(allocations, 0);
        for result in results {
            result.unwrap();
        }
    }
    for index in 0..32 {
        let mut bytes = *hash.as_ref();
        bytes[index] ^= 2;
        let changed = HashOf::<()>::from_untyped_unchecked(Hash::prehashed(bytes));
        let (results, allocations) = observe_allocations(|| {
            [
                signature.verify(&key, changed.as_ref()),
                typed.verify_hash(&key, changed),
                verify_signature_for_admission(&signature, &key, changed.as_ref()),
            ]
        });
        assert_eq!(allocations, 0);
        for result in results {
            assert!(matches!(result, Err(Error::BadSignature)));
        }
    }
    for bytes in [
        &[][..],
        &[0; 63][..],
        &[0; 64][..],
        &[0xff; 64][..],
        &[1; 65][..],
    ] {
        let bad = Signature::from_bytes(bytes);
        let (results, allocations) = observe_allocations(|| {
            [
                bad.verify(&key, hash.as_ref()),
                verify_signature_for_admission(&bad, &key, hash.as_ref()),
            ]
        });
        assert_eq!(allocations, 0);
        for result in results {
            assert!(matches!(result, Err(Error::BadSignature)));
        }
    }
}

#[cfg(feature = "gost")]
struct GostFixture {
    algorithm: Algorithm,
    public: Vec<u8>,
    message: [u8; 32],
    valid: Vec<u8>,
    invalid: Vec<u8>,
}

#[cfg(feature = "gost")]
fn gost_fixtures() -> Vec<GostFixture> {
    // These are the repository's locally generated deterministic vectors. The
    // fixture filename is not evidence of independent upstream vector provenance.
    let root: norito::json::Value =
        norito::json::from_str(include_str!("fixtures/wycheproof_gost.json")).unwrap();
    let groups = root["testGroups"].as_array().unwrap();
    let algorithms = [
        Algorithm::Gost3410_2012_256ParamSetA,
        Algorithm::Gost3410_2012_256ParamSetB,
        Algorithm::Gost3410_2012_256ParamSetC,
        Algorithm::Gost3410_2012_512ParamSetA,
        Algorithm::Gost3410_2012_512ParamSetB,
    ];
    assert_eq!(groups.len(), algorithms.len());
    groups
        .iter()
        .zip(algorithms)
        .enumerate()
        .map(|(index, (group, algorithm))| {
            assert_eq!(
                group["algorithm"].as_str().unwrap(),
                format!("{algorithm:?}")
            );
            let cases = group["tests"].as_array().unwrap();
            assert_eq!(cases.len(), 2);
            assert_eq!(cases[0]["tcId"].as_u64().unwrap(), (index * 2 + 1) as u64);
            assert_eq!(cases[1]["tcId"].as_u64().unwrap(), (index * 2 + 2) as u64);
            assert_eq!(cases[0]["result"].as_str().unwrap(), "valid");
            assert_eq!(cases[1]["result"].as_str().unwrap(), "invalid");
            assert_eq!(cases[0]["msg"], cases[1]["msg"]);
            GostFixture {
                algorithm,
                public: hex::decode(group["public"].as_str().unwrap()).unwrap(),
                message: hex::decode(cases[0]["msg"].as_str().unwrap())
                    .unwrap()
                    .try_into()
                    .unwrap(),
                valid: hex::decode(cases[0]["sig"].as_str().unwrap()).unwrap(),
                invalid: hex::decode(cases[1]["sig"].as_str().unwrap()).unwrap(),
            }
        })
        .collect()
}

#[cfg(feature = "gost")]
#[test]
fn compact_gost_constructor_retains_only_its_original_payload_allocation() {
    let _serial = SERIAL.lock().unwrap();
    for fixture in gost_fixtures() {
        let (result, calls) =
            observe_allocations(|| PublicKey::from_bytes(fixture.algorithm, &fixture.public));
        let key = result.unwrap();
        assert_eq!(calls, 1, "only the final compact payload is retained");
        assert_eq!(FREES.load(SeqCst), 0);
        assert_eq!(
            key.to_bytes(),
            (fixture.algorithm, fixture.public.as_slice())
        );
        drop(key);
        assert_eq!(FREES.load(SeqCst), 1);
        assert_eq!(POINTER.load(SeqCst), 0);
    }
}

#[cfg(feature = "gost")]
#[test]
fn ordinary_typed_and_admission_gost_verification_allocate_nothing() {
    use iroha_crypto::{
        Error, Hash, HashOf, Signature, SignatureOf, verify_signature_for_admission,
    };
    let _serial = SERIAL.lock().unwrap();
    for fixture in gost_fixtures() {
        let key = PublicKey::from_bytes(fixture.algorithm, &fixture.public).unwrap();
        let owned =
            iroha_crypto::gost::parse_public_key(fixture.algorithm, &fixture.public).unwrap();
        let hash = HashOf::<()>::from_untyped_unchecked(Hash::prehashed(fixture.message));
        // Hash's canonical low-bit marker must not alter this fixture's message.
        assert_eq!(hash.as_ref(), &fixture.message);
        let signature = Signature::from_bytes(&fixture.valid);
        let typed = SignatureOf::<()>::from_signature(signature.clone());
        for _ in 0..3 {
            let (results, calls) = observe_allocations(|| {
                [
                    signature.verify(&key, hash.as_ref()),
                    typed.verify_hash(&key, hash),
                    verify_signature_for_admission(&signature, &key, hash.as_ref()),
                    iroha_crypto::gost::verify(
                        fixture.algorithm,
                        hash.as_ref(),
                        &fixture.valid,
                        &owned,
                    ),
                ]
            });
            assert_eq!(calls, 0);
            for result in results {
                result.unwrap();
            }
        }
        let mut changed = fixture.message;
        changed[0] ^= 2;
        let changed = HashOf::<()>::from_untyped_unchecked(Hash::prehashed(changed));
        let (results, calls) = observe_allocations(|| {
            [
                signature.verify(&key, changed.as_ref()),
                typed.verify_hash(&key, changed),
                verify_signature_for_admission(&signature, &key, changed.as_ref()),
                iroha_crypto::gost::verify(
                    fixture.algorithm,
                    changed.as_ref(),
                    &fixture.valid,
                    &owned,
                ),
            ]
        });
        assert_eq!(calls, 0);
        for result in results {
            assert!(matches!(result, Err(Error::BadSignature)));
        }
        let expected = fixture.valid.len();
        for bytes in [
            vec![],
            vec![0; expected - 1],
            vec![0; expected],
            vec![0xff; expected],
            vec![1; expected + 1],
            fixture.invalid,
        ] {
            let bad = Signature::from_bytes(&bytes);
            let typed_bad = SignatureOf::<()>::from_signature(bad.clone());
            let (results, calls) = observe_allocations(|| {
                [
                    bad.verify(&key, hash.as_ref()),
                    typed_bad.verify_hash(&key, hash),
                    verify_signature_for_admission(&bad, &key, hash.as_ref()),
                    iroha_crypto::gost::verify(fixture.algorithm, hash.as_ref(), &bytes, &owned),
                ]
            });
            assert_eq!(calls, 0);
            for result in results {
                assert!(matches!(result, Err(Error::BadSignature)));
            }
        }
    }
}

#[cfg(feature = "gost")]
#[test]
fn malformed_gost_public_key_diagnostics_still_materialize_unfunded_strings() {
    let _serial = SERIAL.lock().unwrap();
    for fixture in gost_fixtures() {
        for bytes in [
            vec![],
            vec![0; fixture.public.len()],
            vec![0xff; fixture.public.len()],
        ] {
            let (result, calls) =
                observe_allocations(|| PublicKey::from_bytes(fixture.algorithm, &bytes));
            assert!(result.is_err());
            assert!(
                calls > 0,
                "the fixed validator does not erase public error funding"
            );
            drop(result);
            assert_eq!(POINTER.load(SeqCst), 0);
        }
    }
}

#[cfg(feature = "gost")]
#[test]
fn owned_gost_public_parser_allocates_only_its_retained_payload() {
    let _serial = SERIAL.lock().unwrap();
    for fixture in gost_fixtures() {
        let (result, calls) = observe_allocations(|| {
            iroha_crypto::gost::parse_public_key(fixture.algorithm, &fixture.public)
        });
        let owned = result.unwrap();
        assert_eq!(
            calls, 1,
            "only the owned public facade's payload is retained"
        );
        assert_eq!(FREES.load(SeqCst), 0);
        assert_eq!(owned.as_bytes(), fixture.public);
        drop(owned);
        assert_eq!(FREES.load(SeqCst), 1);
        assert_eq!(POINTER.load(SeqCst), 0);
    }
}

#[path = "signature_allocation_custody.rs"]
mod signature_allocation_custody;

#[test]
fn repeated_equations_survive_table_refusal_without_changing_individual_evidence() {
    let _serial = SERIAL.lock().unwrap();
    let pair = KeyPair::try_from_seed(vec![0x6e; 32], Algorithm::Ed25519).unwrap();
    let parsed =
        iroha_crypto::ed25519_parse_public_key(pair.public_key().try_to_bytes().unwrap().1)
            .unwrap();
    let messages: [[u8; 32]; 33] = std::array::from_fn(|i| [i as u8; 32]);
    let signatures = messages
        .each_ref()
        .map(|message| iroha_crypto::Signature::try_new(pair.private_key(), message).unwrap());
    let verify = |out: &mut [Option<iroha_crypto::Ed25519EquationEvidence>]| {
        parsed.verify_equations_for_evidence(out.iter_mut().enumerate().map(|(i, slot)| {
            // Refusals on both sides of a normalization boundary and in the tail.
            let signer_input = if matches!(i, 15 | 16 | 32) { 0 } else { i };
            (
                messages[i].as_slice(),
                signatures[signer_input].payload(),
                slot,
            )
        }));
    };
    // Initialize the process-wide base table before refusing the per-key table.
    let mut expected = [None; 33];
    verify(&mut expected);
    assert_eq!(expected.iter().filter(|p| p.is_some()).count(), 30);
    let mut actual = [expected[0]; 33];
    let pool = AllocationBudget::new(0);
    arm(&pool, true);
    verify(&mut actual);
    disarm();
    assert_eq!(CALLS.load(SeqCst), 1, "one table reservation for the run");
    assert_eq!(actual, expected);
}
