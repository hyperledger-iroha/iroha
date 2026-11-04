//! Native signing frames and witness encoding for one-member Ed25519 wallets.
//!
//! The maintained SDK supplies its exact network-bound canonical HTTP message.
//! Torii independently reconstructs that message, checks the actual network,
//! freshness and replay admission. This module does not grant those authorities.
//! Private signing keys never cross either FFI entry point.

use crate::write_bytes_bridge;
use iroha_crypto::{Algorithm, Hash, PublicKey, ed25519_parse_signature};
use iroha_data_model::{
    account::address::AccountAddress,
    soracloud::{
        CANONICAL_REQUEST_WITNESS_VERSION_V1, CanonicalRequestSignatureWitnessV1,
        CanonicalRequestWitnessV1,
    },
};
use libc::{c_int, c_uchar, c_ulong};
use std::{panic::AssertUnwindSafe, ptr, slice};

const NETWORK_DOMAIN: &[u8] = b"iroha.app.request.network.v1\0";
const MAX_SUBJECT_BYTES: usize = 36 * 1024;
// A 64KiB raw query can expand threefold under the existing form codec,
// alongside a 64KiB path, method, network domain and body digest.
const MAX_NETWORK_MESSAGE_BYTES: usize = 4 * 64 * 1024 + 1024;
const MAX_WITNESS_BYTES: usize = 4096; // one Ed25519 member and at most 256 nonce bytes
const INVALID: c_int = 1;
const NULL: c_int = -1;
const UTF8: c_int = -2;
const PANIC: c_int = -3;

fn witness(
    subject: &[u8],
    network_message: &[u8],
    timestamp_ms: u64,
    nonce: &str,
) -> Result<(CanonicalRequestWitnessV1, PublicKey), c_int> {
    if subject.is_empty()
        || subject.len() > MAX_SUBJECT_BYTES
        || network_message.len() < NETWORK_DOMAIN.len() + Hash::LENGTH + 69
        || network_message.len() > MAX_NETWORK_MESSAGE_BYTES
        || !network_message.starts_with(NETWORK_DOMAIN)
        || nonce.is_empty()
        || nonce.len() > 256
        || !nonce.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(INVALID);
    }
    let address = AccountAddress::from_canonical_bytes(subject).map_err(|_| INVALID)?;
    if address.canonical_bytes().map_err(|_| INVALID)? != subject {
        return Err(INVALID);
    }
    let account = address.to_account_id().map_err(|_| INVALID)?;
    let policy = account.multisig_policy().ok_or(INVALID)?;
    if policy.version() != 1
        || policy.threshold() != 1
        || policy.total_weight() != 1
        || policy.members().len() != 1
        || policy.members()[0].weight() != 1
        || policy.members()[0].public_key().algorithm() != Algorithm::Ed25519
    {
        return Err(INVALID);
    }
    let signer = policy.members()[0].public_key().clone();
    Ok((
        CanonicalRequestWitnessV1 {
            schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
            subject_account: account,
            timestamp_ms,
            nonce: nonce.to_owned(),
            canonical_request_hash: Hash::new(network_message),
            signatures: Vec::new(),
        },
        signer,
    ))
}

fn signing_frame(value: &CanonicalRequestWitnessV1) -> Result<Vec<u8>, c_int> {
    iroha_torii_shared::canonical_request_witness::encode_signing_message(value, MAX_WITNESS_BYTES)
        .map_err(|_| INVALID)
}

fn finalize(
    mut value: CanonicalRequestWitnessV1,
    signer: PublicKey,
    signature: &[u8],
) -> Result<Vec<u8>, c_int> {
    if signature.len() != 64 {
        return Err(INVALID);
    }
    let signature = ed25519_parse_signature(signature).map_err(|_| INVALID)?;
    signature
        .verify(&signer, &signing_frame(&value)?)
        .map_err(|_| INVALID)?;
    value
        .signatures
        .push(CanonicalRequestSignatureWitnessV1 { signer, signature });
    let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::to_bytes_bounded(&value, MAX_WITNESS_BYTES).map_err(|_| INVALID)
}

#[allow(clippy::too_many_arguments)]
unsafe fn from_c(
    subject_ptr: *const c_uchar,
    subject_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    timestamp_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
) -> Result<(CanonicalRequestWitnessV1, PublicKey), c_int> {
    let subject_len = usize::try_from(subject_len).map_err(|_| INVALID)?;
    let message_len = usize::try_from(message_len).map_err(|_| INVALID)?;
    let nonce_len = usize::try_from(nonce_len).map_err(|_| INVALID)?;
    // Reject every size before dereferencing an input or allocating a decoder.
    if subject_len == 0
        || subject_len > MAX_SUBJECT_BYTES
        || message_len < NETWORK_DOMAIN.len() + Hash::LENGTH + 69
        || message_len > MAX_NETWORK_MESSAGE_BYTES
        || nonce_len == 0
        || nonce_len > 256
    {
        return Err(INVALID);
    }
    if subject_ptr.is_null() || message_ptr.is_null() || nonce_ptr.is_null() {
        return Err(NULL);
    }
    let subject = unsafe { slice::from_raw_parts(subject_ptr, subject_len) };
    let message = unsafe { slice::from_raw_parts(message_ptr, message_len) };
    let nonce = unsafe { slice::from_raw_parts(nonce_ptr, nonce_len) };
    let nonce = std::str::from_utf8(nonce).map_err(|_| UTF8)?;
    witness(subject, message, timestamp_ms, nonce)
}

unsafe fn output(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    operation: impl FnOnce() -> Result<Vec<u8>, c_int>,
) -> c_int {
    if !out_ptr.is_null() {
        unsafe { *out_ptr = ptr::null_mut() };
    }
    if !out_len.is_null() {
        unsafe { *out_len = 0 };
    }
    if out_ptr.is_null() || out_len.is_null() {
        return NULL;
    }
    match std::panic::catch_unwind(AssertUnwindSafe(operation)) {
        Ok(Ok(bytes)) => match unsafe { write_bytes_bridge(out_ptr, out_len, &bytes) } {
            Ok(()) => 0,
            Err(error) => error.code(),
        },
        Ok(Err(code)) => code,
        Err(_) => PANIC,
    }
}

/// Prepare the native signing frame for an exact one-member wallet request.
///
/// `subject` is the canonical account-address byte payload, obtained from the
/// maintained native address API. The caller separately binds its textual
/// address prefix and configured network. `message` is the existing SDK's
/// network-bound canonical request, without timestamp/nonce suffix. Its HTTP
/// target/body construction stays with that SDK and Torii's verifier.
/// Returns zero on success, one for invalid/unsupported input, -1 for null
/// pointers, -2 for nonce UTF-8, -3 for a caught panic, or the bridge allocation
/// error. Failure leaves outputs empty. Release output with `connect_norito_free`.
///
/// # Safety
/// Bounded input buffers must be readable and unchanged throughout the call.
/// Output slots must be writable, distinct and not alias input buffers.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn connect_norito_canonical_request_witness_prepare_v1(
    subject_ptr: *const c_uchar,
    subject_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    timestamp_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        output(out_ptr, out_len, || {
            let (value, _) = from_c(
                subject_ptr,
                subject_len,
                message_ptr,
                message_len,
                timestamp_ms,
                nonce_ptr,
                nonce_len,
            )?;
            signing_frame(&value)
        })
    }
}

/// Verify the app-owned detached signature and encode the native witness.
///
/// Supply exactly the immutable arguments used by `prepare_v1` plus its 64-byte
/// Ed25519 signature. The private key never enters Native. The returned bytes
/// are canonical `CanonicalRequestWitnessV1`, to be standard-Base64 encoded in
/// `X-Iroha-Witness`; send only account+witness headers, without Signature,
/// Timestamp-Ms or Nonce headers. Freshness is inside the witness. Return/error/buffer
/// ownership rules match `prepare_v1`. Torii still owns actual HTTP-message,
/// configured-network, freshness, replay and permission verification.
///
/// # Safety
/// Input and output pointer rules are the same as `prepare_v1`; a 64-byte
/// signature buffer must additionally be readable for the duration of the call.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn connect_norito_canonical_request_witness_finalize_v1(
    subject_ptr: *const c_uchar,
    subject_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    timestamp_ms: u64,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        output(out_ptr, out_len, || {
            if signature_len != 64 {
                return Err(INVALID);
            }
            if signature_ptr.is_null() {
                return Err(NULL);
            }
            let (value, signer) = from_c(
                subject_ptr,
                subject_len,
                message_ptr,
                message_len,
                timestamp_ms,
                nonce_ptr,
                nonce_len,
            )?;
            finalize(value, signer, slice::from_raw_parts(signature_ptr, 64))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect_norito_free;
    use iroha_crypto::{KeyPair, Signature};
    use iroha_data_model::account::{AccountId, MultisigMember, MultisigPolicy};

    fn new_key() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("checked test-only key")
    }
    fn subject(key: &KeyPair, threshold: u16, weight: u16) -> Vec<u8> {
        let policy = MultisigPolicy::new(
            threshold,
            vec![MultisigMember::new(key.public_key().clone(), weight).unwrap()],
        )
        .unwrap();
        AccountAddress::from_account_id(&AccountId::new_multisig(policy))
            .unwrap()
            .canonical_bytes()
            .unwrap()
    }
    fn message() -> Vec<u8> {
        let mut value = NETWORK_DOMAIN.to_vec();
        value.extend_from_slice(Hash::new(b"structural test network").as_ref());
        value.extend_from_slice(b"GET\n/v1/accounts\nlimit=1\n");
        value
            .extend_from_slice(b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
        value
    }
    #[test]
    fn shared_frame_preserves_existing_sdk_capture_and_canonical_flags() {
        let public_key: PublicKey =
            "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
                .parse()
                .unwrap();
        // Historical fixture is a codec/frame original, not an authorized
        // wallet or hardware witness. Exact wallet admission is tested below.
        let value = CanonicalRequestWitnessV1 {
            schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
            subject_account: AccountId::new(public_key),
            timestamp_ms: 42,
            nonce: "borrowed-wire-parity".to_owned(),
            canonical_request_hash: Hash::new(b"borrowed witness payload parity"),
            signatures: Vec::new(),
        };
        let expected = include_bytes!(
            "../../iroha_torii_shared/tests/fixtures/canonical_request_witness_sdk_v1.bin"
        );
        for flags in [0, 2, 4, 5, 6, 7, 0x20, 0x22, 0x26, 0x27] {
            let _guard = norito::core::DecodeFlagsGuard::enter(flags);
            let before = norito::core::effective_decode_flags();
            assert_eq!(signing_frame(&value).unwrap(), expected);
            assert_eq!(norito::core::effective_decode_flags(), before);
        }
    }

    #[test]
    fn final_witness_encoding_restores_ambient_flags() {
        let key = new_key();
        let (value, signer) =
            witness(&subject(&key, 1, 1), &message(), u64::MAX, &"n".repeat(256)).unwrap();
        let frame = signing_frame(&value).unwrap();
        let signature = Signature::try_new(key.private_key(), &frame).unwrap();
        let expected = finalize(value.clone(), signer.clone(), signature.payload()).unwrap();
        assert!(expected.len() < MAX_WITNESS_BYTES);
        for flags in [0, 2, 4, 5, 6, 7, 0x20, 0x22, 0x26, 0x27] {
            let _guard = norito::core::DecodeFlagsGuard::enter(flags);
            let before = norito::core::effective_decode_flags();
            assert_eq!(
                finalize(value.clone(), signer.clone(), signature.payload()).unwrap(),
                expected
            );
            assert_eq!(norito::core::effective_decode_flags(), before);
        }
    }

    #[test]
    fn output_clears_null_slots_and_catches_panics() {
        let mut bytes = ptr::dangling_mut::<u8>();
        let mut length = 99;
        assert_eq!(
            unsafe { output(ptr::null_mut(), &mut length, || panic!("must not run")) },
            NULL
        );
        assert_eq!(length, 0);
        assert_eq!(
            unsafe { output(&mut bytes, ptr::null_mut(), || panic!("must not run")) },
            NULL
        );
        assert!(bytes.is_null());
        assert_eq!(
            unsafe { output(&mut bytes, &mut length, || panic!("test-only caught panic")) },
            PANIC
        );
        assert!(bytes.is_null());
        assert_eq!(length, 0);
    }

    #[test]
    fn native_frame_and_member_signature_roundtrip() {
        let key = new_key();
        let (value, signer) = witness(&subject(&key, 1, 1), &message(), 42, "test-nonce").unwrap();
        let frame = signing_frame(&value).unwrap();
        let signature = Signature::try_new(key.private_key(), &frame).unwrap();
        let encoded = finalize(value.clone(), signer, signature.payload()).unwrap();
        let decoded: CanonicalRequestWitnessV1 = norito::decode_from_bytes(&encoded).unwrap();
        assert_eq!(decoded.subject_account, value.subject_account);
        assert_eq!(decoded.canonical_request_hash, Hash::new(message()));
        assert_eq!(decoded.signatures.len(), 1);
        assert_eq!(decoded.signatures[0].signer, *key.public_key());
        decoded.signatures[0]
            .signature
            .verify(key.public_key(), &frame)
            .unwrap();
        assert_eq!(signing_frame(&decoded).unwrap(), frame);
    }
    #[test]
    fn changed_subject_message_and_freshness_refuse_original_signature() {
        let key = new_key();
        let (value, _) = witness(&subject(&key, 1, 1), &message(), 42, "original").unwrap();
        let signature =
            Signature::try_new(key.private_key(), &signing_frame(&value).unwrap()).unwrap();
        let mut changed = message();
        changed.push(b'x');
        let other = new_key();
        for (s, m, timestamp, nonce) in [
            (subject(&other, 1, 1), message(), 42, "original"),
            (subject(&key, 1, 1), changed, 42, "original"),
            (subject(&key, 1, 1), message(), 43, "original"),
            (subject(&key, 1, 1), message(), 42, "changed"),
        ] {
            let (candidate, signer) = witness(&s, &m, timestamp, nonce).unwrap();
            assert_eq!(
                finalize(candidate, signer, signature.payload()),
                Err(INVALID)
            );
        }
    }
    #[test]
    fn wrong_signature_and_noncanonical_lengths_refuse() {
        let key = new_key();
        let (value, signer) = witness(&subject(&key, 1, 1), &message(), 42, "nonce").unwrap();
        let other = new_key();
        let wrong =
            Signature::try_new(other.private_key(), &signing_frame(&value).unwrap()).unwrap();
        assert_eq!(
            finalize(value.clone(), signer.clone(), wrong.payload()),
            Err(INVALID)
        );
        for length in [0, 1, 63, 64, 65] {
            assert_eq!(
                finalize(value.clone(), signer.clone(), &vec![0; length]),
                Err(INVALID)
            );
        }
    }
    #[test]
    fn direct_and_different_policy_are_not_downgraded() {
        let key = new_key();
        let direct = AccountAddress::from_account_id(&AccountId::new(key.public_key().clone()))
            .unwrap()
            .canonical_bytes()
            .unwrap();
        assert!(witness(&direct, &message(), 42, "nonce").is_err());
        assert!(witness(&subject(&key, 1, 2), &message(), 42, "nonce").is_err());
        assert!(witness(&subject(&key, 2, 2), &message(), 42, "nonce").is_err());
    }
    #[test]
    fn nonce_and_network_frame_bounds_are_enforced() {
        let key = new_key();
        let subject = subject(&key, 1, 1);
        for nonce in ["", "has space", "line\nfeed", "nonascii-あ"] {
            assert!(witness(&subject, &message(), 42, nonce).is_err());
        }
        assert!(witness(&subject, &message(), u64::MAX, &"n".repeat(256)).is_ok());
        assert!(witness(&subject, &message(), 42, &"n".repeat(257)).is_err());
        assert!(witness(&subject, b"not the network domain", 42, "nonce").is_err());
        assert!(
            witness(
                &subject,
                &vec![0; MAX_NETWORK_MESSAGE_BYTES + 1],
                42,
                "nonce"
            )
            .is_err()
        );
    }
    #[test]
    fn ffi_rejects_sizes_before_reading_and_clears_outputs() {
        let one = [1_u8];
        let mut output_ptr = ptr::dangling_mut::<u8>();
        let mut output_len = 999;
        let result = unsafe {
            connect_norito_canonical_request_witness_prepare_v1(
                one.as_ptr(),
                c_ulong::MAX,
                one.as_ptr(),
                c_ulong::MAX,
                1,
                one.as_ptr(),
                c_ulong::MAX,
                &mut output_ptr,
                &mut output_len,
            )
        };
        assert_eq!(result, INVALID);
        assert!(output_ptr.is_null());
        assert_eq!(output_len, 0);
    }
    #[test]
    fn ffi_buffers_use_existing_bridge_allocator_and_current_native_frame() {
        let key = new_key();
        let subject = subject(&key, 1, 1);
        let message = message();
        let nonce = b"ffi-nonce";
        let mut bytes = ptr::null_mut();
        let mut length = 0;
        let status = unsafe {
            connect_norito_canonical_request_witness_prepare_v1(
                subject.as_ptr(),
                subject.len() as c_ulong,
                message.as_ptr(),
                message.len() as c_ulong,
                42,
                nonce.as_ptr(),
                nonce.len() as c_ulong,
                &mut bytes,
                &mut length,
            )
        };
        assert_eq!(status, 0);
        let frame = unsafe { slice::from_raw_parts(bytes, length as usize).to_vec() };
        connect_norito_free(bytes);
        let signature = Signature::try_new(key.private_key(), &frame).unwrap();
        let status = unsafe {
            connect_norito_canonical_request_witness_finalize_v1(
                subject.as_ptr(),
                subject.len() as c_ulong,
                message.as_ptr(),
                message.len() as c_ulong,
                42,
                nonce.as_ptr(),
                nonce.len() as c_ulong,
                signature.payload().as_ptr(),
                64,
                &mut bytes,
                &mut length,
            )
        };
        assert_eq!(status, 0);
        let encoded = unsafe { slice::from_raw_parts(bytes, length as usize).to_vec() };
        connect_norito_free(bytes);
        let decoded: CanonicalRequestWitnessV1 = norito::decode_from_bytes(&encoded).unwrap();
        assert_eq!(decoded.signatures.len(), 1);
        assert_eq!(signing_frame(&decoded).unwrap(), frame);
    }
}
