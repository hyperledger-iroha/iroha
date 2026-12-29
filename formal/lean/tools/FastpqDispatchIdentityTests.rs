//! Replay the Appendix C transfer with the selector's pinned Rust dependencies.
//! These tests observe the payload displacement by borrowing a live Some.
//! They never inspect padding or the uninitialized payload of a None.
#![forbid(unsafe_code)]

use base64::{Engine, engine::general_purpose::STANDARD};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    account::AccountId,
    transaction::{
        SignedTransaction, TransactionEntrypoint,
        signed::{EncodeRefusal, TransactionSignatureError},
    },
};
use iroha_version::codec::{DecodeVersioned, EncodeVersioned};
use norito::core::{
    BoundedEncodeWorkError, EncodeWorkLimits, EncodeWorkRefusal, with_bounded_encode_work,
};
use std::{hint::black_box, mem::size_of, ptr, sync::Barrier, thread};

const VECTOR: &str =
    include_str!("../../../fixtures/norito_rpc/iroha_compact_hash_vector.properties");

fn field(name: &str) -> &'static str {
    VECTOR
        .lines()
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| *k == name)
        .unwrap()
        .1
}

fn transfer() -> SignedTransaction {
    let wire = STANDARD.decode(field("versioned.base64")).unwrap();
    assert_eq!(wire.len(), 607);
    let tx = SignedTransaction::decode_all_versioned(&wire).unwrap();
    assert_eq!(tx.encode_versioned(), wire);
    tx
}

#[test]
fn signed_payload_and_external_identity() {
    let tx = transfer();
    tx.verify_signature().unwrap();
    let payload = Hash::from(HashOf::new(tx.payload()));
    assert_eq!(payload, field("payload.prehash").parse().unwrap());
    let expected: Hash = field("canonical.hash").parse().unwrap();
    assert_ne!(payload, expected);
    let authority = tx.bound_authority_witness().unwrap();
    let key = authority.view().single_public_key().unwrap();
    let signature = &tx.signature().0;
    iroha_crypto::verify_signature_for_admission(signature, &key, payload.as_ref()).unwrap();
    assert!(
        iroha_crypto::verify_signature_for_admission(signature, &key, expected.as_ref()).is_err()
    );
    assert_eq!(Hash::from(tx.try_hash_as_entrypoint().unwrap()), expected);
    assert_eq!(Hash::from(tx.hash_as_entrypoint()), expected);
    assert_eq!(Hash::from(tx.hash()), expected);
    assert_eq!(Hash::from(tx.clone().hash()), expected);
    assert_eq!(
        Hash::from(TransactionEntrypoint::External(tx).hash()),
        expected
    );
}

#[test]
fn exact_versioned_envelope() {
    let wire = STANDARD.decode(field("versioned.base64")).unwrap();
    let mut trailing = wire.clone();
    trailing.push(0);
    assert!(SignedTransaction::decode_all_versioned(&trailing).is_err());
    assert!(SignedTransaction::decode_all_versioned(&wire[..wire.len() - 1]).is_err());
    let mut overlong = wire;
    assert_eq!(overlong[1..3], [0x8a, 0x01]);
    overlong.splice(2..3, [0x81, 0x00]);
    assert!(SignedTransaction::decode_all_versioned(&overlong).is_err());
}

fn check_option<T: Copy + Eq + std::fmt::Debug>(
    digest: Hash,
    tag: impl Fn(Hash) -> T,
    strip: impl Fn(T) -> Hash,
) {
    assert_eq!(size_of::<T>(), 32);
    assert_eq!(size_of::<Option<T>>(), 33);
    let live = black_box(Some(tag(digest)));
    let payload = live.as_ref().unwrap();
    assert_eq!(
        ptr::from_ref(payload).addr() - ptr::from_ref(&live).addr(),
        1
    );
    assert_eq!(strip(*payload), digest);
    assert_eq!(live, black_box(Some(tag(digest))));
    assert_eq!(black_box(None::<T>), black_box(None::<T>));
    assert_ne!(live, black_box(None));
    assert_ne!(black_box(None), live);
    for i in 0..32 {
        let mut bytes: [u8; 32] = digest.into();
        bytes[i] ^= 2; // Preserve the marker, including at byte 31.
        let other = Hash::from_marked_bytes(bytes).unwrap();
        let changed = black_box(Some(tag(other)));
        assert_eq!(strip(changed.unwrap()), other);
        assert_ne!(live, changed);
        assert_ne!(changed, live);
    }
}

#[test]
fn entrypoint_option() {
    check_option(
        transfer().hash_as_entrypoint().into(),
        HashOf::<TransactionEntrypoint>::from_untyped_unchecked,
        Hash::from,
    );
}

#[test]
fn call_option() {
    check_option(
        transfer().hash_as_entrypoint().into(),
        std::convert::identity,
        std::convert::identity,
    );
}

#[test]
fn transaction_option() {
    check_option(
        transfer().hash().into(),
        HashOf::<SignedTransaction>::from_untyped_unchecked,
        Hash::from,
    );
}

#[test]
fn concurrent_entrypoint_and_transaction_reads() {
    let tx = transfer();
    let expected: Hash = field("canonical.hash").parse().unwrap();
    let gate = Barrier::new(6);
    thread::scope(|s| {
        for k in 0..6 {
            let (tx, gate) = (&tx, &gate);
            s.spawn(move || {
                gate.wait();
                let reply = match k % 3 {
                    0 => Hash::from(tx.hash()),
                    1 => Hash::from(tx.hash_as_entrypoint()),
                    _ => Hash::from(tx.try_hash_as_entrypoint().unwrap()),
                };
                assert_eq!(reply, expected);
            });
        }
    });
    assert_eq!(Hash::from(tx.hash()), expected);
}

// A cold identity needs a serialization. An installed one can be read
// even when the next codec operation would be refused.
fn without_encoding<T>(
    run: impl FnOnce() -> Result<T, norito::Error>,
) -> Result<T, BoundedEncodeWorkError> {
    with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: usize::MAX,
        },
        run,
    )
}

fn assert_cold(tx: &SignedTransaction) {
    let refused = without_encoding(|| {
        let result = tx.try_hash_as_entrypoint();
        assert!(result.is_err());
        result
    });
    assert!(matches!(
        refused,
        Err(BoundedEncodeWorkError::Refused(
            EncodeWorkRefusal::Operations
        ))
    ));
}

#[test]
fn prepared_identity_publishes_only_to_its_owner() {
    let tx = transfer();
    let expected: Hash = field("canonical.hash").parse().unwrap();
    let wire = tx.encode_versioned();
    let prepared = tx.prepare_entrypoint_identity().unwrap();
    let before = tx.clone();
    assert!(prepared.is_of(&tx));
    assert!(!prepared.is_of(&before));
    assert_eq!(Hash::from(prepared.hash()), expected);
    assert_cold(&tx);
    prepared.install();
    prepared.install();
    assert_cold(&before);
    let after = tx.clone();
    assert!(!prepared.is_of(&after));
    for object in [&tx, &after] {
        let warm = without_encoding(|| object.prepare_entrypoint_identity()).unwrap();
        assert!(warm.is_of(object));
        assert_eq!(warm.hash(), prepared.hash());
        assert_eq!(
            without_encoding(|| object.try_hash_as_entrypoint()).unwrap(),
            prepared.hash()
        );
        assert_eq!(object, &before);
        assert_eq!(object.encode_versioned(), wire);
    }
    let decoded = SignedTransaction::decode_all_versioned(&wire).unwrap();
    assert_eq!(decoded, tx);
    assert_cold(&decoded);
}

#[test]
fn canonical_identities_defer_publication_and_keep_hash_domains_separate() {
    let tx = transfer();
    let wire = tx.encode_versioned();
    let ids = tx.canonical_identities().unwrap();
    assert_eq!(ids.envelope_len, wire.len() - 1);
    assert_eq!(Hash::from(ids.envelope_hash), Hash::new(&wire[1..]));
    assert_eq!(
        Hash::from(ids.payload_hash),
        field("payload.prehash").parse::<Hash>().unwrap()
    );
    assert_eq!(
        Hash::from(ids.entrypoint.hash()),
        field("canonical.hash").parse::<Hash>().unwrap()
    );
    assert!(ids.entrypoint.is_of(&tx));
    assert_cold(&tx);
    ids.entrypoint.install();
    assert_eq!(
        without_encoding(|| tx.try_hash_as_entrypoint()).unwrap(),
        ids.entrypoint.hash()
    );
    let warm = tx.canonical_identities().unwrap();
    assert_eq!(warm.envelope_hash, ids.envelope_hash);
    assert_eq!(warm.payload_hash, ids.payload_hash);
    assert_eq!(warm.entrypoint.hash(), ids.entrypoint.hash());
}

#[test]
fn failed_preparation_and_lookup_leave_the_memo_retryable() {
    let tx = transfer();
    let refused = without_encoding(|| {
        let result = tx.prepare_entrypoint_identity();
        assert!(result.is_err());
        result
    });
    assert!(matches!(
        refused,
        Err(BoundedEncodeWorkError::Refused(
            EncodeWorkRefusal::Operations
        ))
    ));
    // The first failed lookup must also leave the next lookup cold.
    assert_cold(&tx);
    assert_cold(&tx);
    let hash = tx.try_hash_as_entrypoint().unwrap();
    assert_eq!(
        Hash::from(hash),
        field("canonical.hash").parse::<Hash>().unwrap()
    );
    assert_eq!(
        without_encoding(|| tx.try_hash_as_entrypoint()).unwrap(),
        hash
    );
}

#[test]
fn prepared_writers_and_direct_lookups_share_one_identity() {
    let tx = transfer();
    let expected: Hash = field("canonical.hash").parse().unwrap();
    let prepared = tx.prepare_entrypoint_identity().unwrap();
    let derived = tx.canonical_identities().unwrap().entrypoint;
    assert_cold(&tx);
    let gate = Barrier::new(4);
    thread::scope(|scope| {
        for id in [prepared, derived] {
            let (tx, gate) = (&tx, &gate);
            scope.spawn(move || {
                gate.wait();
                id.install();
                let published = without_encoding(|| tx.try_hash_as_entrypoint()).unwrap();
                assert_eq!(published, id.hash());
                assert_eq!(Hash::from(published), expected);
            });
        }
        for fallible in [false, true] {
            let (tx, gate) = (&tx, &gate);
            scope.spawn(move || {
                gate.wait();
                let hash = if fallible {
                    Hash::from(tx.try_hash_as_entrypoint().unwrap())
                } else {
                    Hash::from(tx.hash())
                };
                assert_eq!(hash, expected);
            });
        }
    });
    assert_eq!(
        without_encoding(|| tx.try_hash_as_entrypoint()).unwrap(),
        prepared.hash()
    );
}

#[test]
fn replacing_the_authority_invalidates_a_published_identity() {
    let tx = transfer();
    let id = tx.prepare_entrypoint_identity().unwrap();
    id.install();
    let other = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).unwrap();
    let changed = tx
        .clone()
        .with_authority(AccountId::new(other.public_key().clone()));
    // Derive the new identity independently before the getter can cache it.
    let independent = changed.canonical_identities().unwrap().entrypoint.hash();
    assert_cold(&changed);
    assert_eq!(
        changed.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    let updated = changed.try_hash_as_entrypoint().unwrap();
    assert_ne!(updated, id.hash());
    assert_eq!(updated, independent);
    assert_eq!(
        changed.verify_signature(),
        Err(TransactionSignatureError::AuthorityWitnessMismatch)
    );
    assert_eq!(
        without_encoding(|| tx.try_hash_as_entrypoint()).unwrap(),
        id.hash()
    );
    tx.verify_signature().unwrap();
}

#[test]
fn published_intent_cannot_replace_signature_message_encoding() {
    let tx = transfer();
    let id = tx.prepare_entrypoint_identity().unwrap();
    id.install();
    let refusal = without_encoding(|| {
        assert_eq!(tx.try_hash_as_entrypoint()?, id.hash());
        assert_eq!(
            tx.verify_signature(),
            Err(TransactionSignatureError::MessageUnencoded(
                EncodeRefusal::EncodeWork
            ))
        );
        Ok(())
    });
    assert!(matches!(
        refusal,
        Err(BoundedEncodeWorkError::Refused(
            EncodeWorkRefusal::Operations
        ))
    ));
    tx.verify_signature().unwrap();
}
