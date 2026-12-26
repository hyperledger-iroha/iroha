//! Native fail-closed verification boundary for private-settlement Torii views.
//!
//! The bridge accepts the exact bounded JSON bytes received from Torii and
//! delegates typed binding, digest, roster, proof-of-possession, and BLS
//! verification to `iroha_torii_shared`.  It returns only a redacted status
//! code: restricted response material is never copied into a second output
//! buffer or included in an error string.

use core::str::FromStr as _;

use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1,
    },
};
use iroha_torii_shared::private_settlement_api::{
    PrivateSettlementAuditApprovalRequestV1, PrivateSettlementAuditApprovalResponseV1,
    PrivateSettlementAuditorCapsuleRequestV1, PrivateSettlementAuditorCapsuleResponseV1,
    PrivateSettlementCommitteeProofResponseV1, PrivateSettlementResponseValidationErrorV1,
    validate_private_settlement_audit_approval_response_v1,
    validate_private_settlement_auditor_capsule_response_v1,
    validate_private_settlement_auditor_identity_v1,
    validate_private_settlement_committee_proof_response_v1,
    validate_private_settlement_retained_capsule_response_v1,
    validate_private_settlement_retained_proof_response_v1,
};
use libc::{c_char, c_int, c_uchar, c_ulong};

use super::{BridgeError, BridgeResult, bridge_result_to_code, read_fixed_array, read_vec_bytes};

/// Maximum accepted JSON bytes for one private-settlement Torii response.
pub const CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1: usize = 32 * 1024 * 1024;
/// Maximum accepted JSON bytes for one exact governed-auditor request.
pub const CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1: usize = 1024 * 1024;
/// Maximum accepted JSON bytes for a retained-leg request with its manifest and certificate.
pub const CONNECT_NORITO_PRIVATE_SETTLEMENT_RETAINED_REQUEST_MAX_BYTES_V1: usize = 12 * 1024 * 1024;
const PRIVATE_SETTLEMENT_PUBLIC_KEY_LITERAL_MAX_BYTES_V1: usize = 1024;

unsafe fn read_bounded_public_bytes(
    pointer: *const c_uchar,
    length: c_ulong,
    maximum: usize,
) -> BridgeResult<Vec<u8>> {
    let length = usize::try_from(length).map_err(|_| BridgeError::PrivateSettlementResponse)?;
    if pointer.is_null() || length == 0 || length > maximum {
        return Err(BridgeError::PrivateSettlementResponse);
    }
    unsafe { read_vec_bytes(pointer, length as c_ulong) }
}

unsafe fn expected_network_id(pointer: *const c_uchar, length: c_ulong) -> BridgeResult<NetworkId> {
    let bytes =
        unsafe { read_fixed_array::<32>(pointer, length, BridgeError::PrivateSettlementResponse) }?;
    Ok(NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(Hash::prehashed(bytes)),
    ))
}

unsafe fn requested_payload_digest(pointer: *const c_uchar, length: c_ulong) -> BridgeResult<Hash> {
    unsafe { read_fixed_array::<32>(pointer, length, BridgeError::PrivateSettlementResponse) }
        .map(Hash::prehashed)
}

unsafe fn auditor_signing_key(pointer: *const c_char, length: c_ulong) -> BridgeResult<PublicKey> {
    let bytes = unsafe {
        read_bounded_public_bytes(
            pointer.cast(),
            length,
            PRIVATE_SETTLEMENT_PUBLIC_KEY_LITERAL_MAX_BYTES_V1,
        )
    }?;
    let literal =
        core::str::from_utf8(&bytes).map_err(|_| BridgeError::PrivateSettlementResponse)?;
    if literal.trim() != literal {
        return Err(BridgeError::PrivateSettlementResponse);
    }
    let key = PublicKey::from_str(literal).map_err(|_| BridgeError::PrivateSettlementResponse)?;
    if key.to_string() != literal {
        return Err(BridgeError::PrivateSettlementResponse);
    }
    Ok(key)
}

fn decode_committee_proof_response(
    response_json: &[u8],
) -> BridgeResult<PrivateSettlementCommitteeProofResponseV1> {
    norito::json::from_slice(response_json).map_err(|_| BridgeError::PrivateSettlementResponse)
}

fn decode_auditor_capsule_response(
    response_json: &[u8],
) -> BridgeResult<PrivateSettlementAuditorCapsuleResponseV1> {
    norito::json::from_slice(response_json).map_err(|_| BridgeError::PrivateSettlementResponse)
}

fn decode_auditor_capsule_request(
    request_json: &[u8],
) -> BridgeResult<PrivateSettlementAuditorCapsuleRequestV1> {
    norito::json::from_slice(request_json).map_err(|_| BridgeError::PrivateSettlementResponse)
}

fn decode_audit_approval_request(
    request_json: &[u8],
) -> BridgeResult<PrivateSettlementAuditApprovalRequestV1> {
    norito::json::from_slice(request_json).map_err(|_| BridgeError::PrivateSettlementResponse)
}

fn decode_audit_approval_response(
    response_json: &[u8],
) -> BridgeResult<PrivateSettlementAuditApprovalResponseV1> {
    norito::json::from_slice(response_json).map_err(|_| BridgeError::PrivateSettlementResponse)
}

/// Verify one exact committee proof response using the production Rust rules.
///
/// The caller supplies the configured network genesis hash and requested
/// payload digest as exact 32-byte values.  Zero means success; every failure
/// maps to the same redacted private-settlement bridge error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_committee_proof_response_verify_v1(
    response_json_ptr: *const c_uchar,
    response_json_len: c_ulong,
    expected_network_id_ptr: *const c_uchar,
    expected_network_id_len: c_ulong,
    requested_payload_digest_ptr: *const c_uchar,
    requested_payload_digest_len: c_ulong,
) -> c_int {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let response_json = unsafe {
            read_bounded_public_bytes(
                response_json_ptr,
                response_json_len,
                CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
            )
        }?;
        let expected_network =
            unsafe { expected_network_id(expected_network_id_ptr, expected_network_id_len) }?;
        let requested = unsafe {
            requested_payload_digest(requested_payload_digest_ptr, requested_payload_digest_len)
        }?;
        let response = decode_committee_proof_response(&response_json)?;
        validate_private_settlement_committee_proof_response_v1(
            &expected_network,
            requested,
            &response,
        )
        .map_err(|_| BridgeError::PrivateSettlementResponse)
    }));
    result.map_or_else(
        |_| BridgeError::PrivateSettlementResponse.code(),
        bridge_result_to_code,
    )
}

unsafe fn verify_retained_json<
    Request: norito::json::JsonDeserialize,
    Response: norito::json::JsonDeserialize,
>(
    response: (*const c_uchar, c_ulong),
    request: (*const c_uchar, c_ulong),
    network: (*const c_uchar, c_ulong),
    payload: (*const c_uchar, c_ulong),
    verify: fn(
        &NetworkId,
        Hash,
        &Request,
        &Response,
    ) -> Result<(), PrivateSettlementResponseValidationErrorV1>,
) -> c_int {
    let result = std::panic::catch_unwind(|| {
        let invalid = || BridgeError::PrivateSettlementResponse;
        let bytes = |(ptr, length): (*const c_uchar, c_ulong), limit| {
            let length = usize::try_from(length).map_err(|_| invalid())?;
            if ptr.is_null() || length == 0 || length > limit {
                return Err(invalid());
            }
            // SAFETY: the C caller retains this initialized input for the duration of verification.
            Ok(unsafe { core::slice::from_raw_parts(ptr, length) })
        };
        let marked_hash = |input| {
            let raw: [u8; 32] = bytes(input, 32)?.try_into().map_err(|_| invalid())?;
            Hash::from_marked_bytes(raw).ok_or_else(invalid)
        };
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(marked_hash(network)?));
        let payload = marked_hash(payload)?;
        let request = bytes(
            request,
            CONNECT_NORITO_PRIVATE_SETTLEMENT_RETAINED_REQUEST_MAX_BYTES_V1,
        )?;
        let response = bytes(
            response,
            CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
        )?;
        let request = norito::json::from_slice(request).map_err(|_| invalid())?;
        let response = norito::json::from_slice(response).map_err(|_| invalid())?;
        verify(&network, payload, &request, &response).map_err(|_| invalid())
    });
    result.map_or_else(
        |_| BridgeError::PrivateSettlementResponse.code(),
        bridge_result_to_code,
    )
}

/// Verify the retained proof against the exact identity-signed request and network.
///
/// # Safety
/// Each non-null input must point to its stated number of readable bytes until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_retained_proof_response_verify_v1(
    response_json_ptr: *const c_uchar,
    response_json_len: c_ulong,
    request_json_ptr: *const c_uchar,
    request_json_len: c_ulong,
    expected_network_id_ptr: *const c_uchar,
    expected_network_id_len: c_ulong,
    requested_payload_digest_ptr: *const c_uchar,
    requested_payload_digest_len: c_ulong,
) -> c_int {
    unsafe {
        verify_retained_json(
            (response_json_ptr, response_json_len),
            (request_json_ptr, request_json_len),
            (expected_network_id_ptr, expected_network_id_len),
            (requested_payload_digest_ptr, requested_payload_digest_len),
            validate_private_settlement_retained_proof_response_v1,
        )
    }
}

/// Verify the retained capsule against the exact identity-signed request and network.
///
/// # Safety
/// Each non-null input must point to its stated number of readable bytes until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_retained_capsule_response_verify_v1(
    response_json_ptr: *const c_uchar,
    response_json_len: c_ulong,
    request_json_ptr: *const c_uchar,
    request_json_len: c_ulong,
    expected_network_id_ptr: *const c_uchar,
    expected_network_id_len: c_ulong,
    requested_payload_digest_ptr: *const c_uchar,
    requested_payload_digest_len: c_ulong,
) -> c_int {
    unsafe {
        verify_retained_json(
            (response_json_ptr, response_json_len),
            (request_json_ptr, request_json_len),
            (expected_network_id_ptr, expected_network_id_len),
            (requested_payload_digest_ptr, requested_payload_digest_len),
            validate_private_settlement_retained_capsule_response_v1,
        )
    }
}

/// Verify one exact auditor capsule request/response pair and governed identity.
///
/// The request bytes are the exact bounded JSON bytes signed and sent in the
/// policy-bearing POST. The auditor key is a canonical public-key literal.
/// Plaintext capsule contents and spending witnesses never cross this boundary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_auditor_capsule_response_verify_with_request_v1(
    response_json_ptr: *const c_uchar,
    response_json_len: c_ulong,
    request_json_ptr: *const c_uchar,
    request_json_len: c_ulong,
    expected_network_id_ptr: *const c_uchar,
    expected_network_id_len: c_ulong,
    requested_payload_digest_ptr: *const c_uchar,
    requested_payload_digest_len: c_ulong,
    auditor_signing_key_ptr: *const c_char,
    auditor_signing_key_len: c_ulong,
) -> c_int {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let response_json = unsafe {
            read_bounded_public_bytes(
                response_json_ptr,
                response_json_len,
                CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
            )
        }?;
        let request_json = unsafe {
            read_bounded_public_bytes(
                request_json_ptr,
                request_json_len,
                CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1,
            )
        }?;
        let expected_network =
            unsafe { expected_network_id(expected_network_id_ptr, expected_network_id_len) }?;
        let requested = unsafe {
            requested_payload_digest(requested_payload_digest_ptr, requested_payload_digest_len)
        }?;
        let auditor_key =
            unsafe { auditor_signing_key(auditor_signing_key_ptr, auditor_signing_key_len) }?;
        let request = decode_auditor_capsule_request(&request_json)?;
        let response = decode_auditor_capsule_response(&response_json)?;
        validate_private_settlement_auditor_capsule_response_v1(
            &expected_network,
            requested,
            &request,
            &response,
        )
        .map_err(|_| BridgeError::PrivateSettlementResponse)?;
        validate_private_settlement_auditor_identity_v1(&auditor_key, &response)
            .map_err(|_| BridgeError::PrivateSettlementResponse)
    }));
    result.map_or_else(
        |_| BridgeError::PrivateSettlementResponse.code(),
        bridge_result_to_code,
    )
}

/// Report the purpose domain this bridge's approval verifier requires.
///
/// Approval signatures cover this domain, the canonical body length and the
/// body. A bridge built before that rule verified a bare body hash and has no
/// such export, so a wrapper that resolves this symbol and compares the bytes
/// with its own constant refuses that bridge instead of trusting it.
///
/// When `out_capacity` is at least the domain length, the exact domain bytes
/// are written to `out_ptr` and their length is returned. Otherwise the call
/// writes nothing and returns the redacted private-settlement status (-507).
///
/// TODO: rebuild and pin every native artifact from this source: the
/// NoritoBridge xcframework (Swift), the Android and JVM `connect_norito_bridge`
/// JNI libraries (Kotlin), the `iroha_js_host` Node module and the
/// `iroha_python` wheel. Until then the wrappers refuse the pinned artifacts.
/// Add `privateSettlementAuditApprovalSignatureDomainV1` and
/// `private_settlement_audit_approval_signature_domain_v1` to the node and
/// python inventories in `scripts/check_native_sdk_artifact.py` (and the
/// hash-pinned JavaScript child-session ABI list) with those rebuilt artifacts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_audit_approval_signature_domain_v1(
    out_ptr: *mut c_uchar,
    out_capacity: c_ulong,
) -> c_int {
    let domain = PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1;
    let Ok(capacity) = usize::try_from(out_capacity) else {
        return BridgeError::PrivateSettlementResponse.code();
    };
    let Ok(length) = c_int::try_from(domain.len()) else {
        return BridgeError::PrivateSettlementResponse.code();
    };
    if out_ptr.is_null() || capacity < domain.len() {
        return BridgeError::PrivateSettlementResponse.code();
    }
    // SAFETY: the caller provides `out_capacity` writable bytes at `out_ptr`,
    // and at most `domain.len() <= out_capacity` of them are written.
    unsafe { core::ptr::copy_nonoverlapping(domain.as_ptr(), out_ptr, domain.len()) };
    length
}

/// Verify one exact approval request/acknowledgement pair.
///
/// This verifies the locally prepared approval signature with the advertised
/// auditor key before validating the responder's roster membership, PoP,
/// recomputed acknowledgement digest, and BLS signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_private_settlement_audit_approval_response_verify_v1(
    response_json_ptr: *const c_uchar,
    response_json_len: c_ulong,
    request_json_ptr: *const c_uchar,
    request_json_len: c_ulong,
    expected_network_id_ptr: *const c_uchar,
    expected_network_id_len: c_ulong,
    requested_payload_digest_ptr: *const c_uchar,
    requested_payload_digest_len: c_ulong,
    auditor_signing_key_ptr: *const c_char,
    auditor_signing_key_len: c_ulong,
) -> c_int {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let response_json = unsafe {
            read_bounded_public_bytes(
                response_json_ptr,
                response_json_len,
                CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
            )
        }?;
        let request_json = unsafe {
            read_bounded_public_bytes(
                request_json_ptr,
                request_json_len,
                CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1,
            )
        }?;
        let expected_network =
            unsafe { expected_network_id(expected_network_id_ptr, expected_network_id_len) }?;
        let requested = unsafe {
            requested_payload_digest(requested_payload_digest_ptr, requested_payload_digest_len)
        }?;
        let auditor_key =
            unsafe { auditor_signing_key(auditor_signing_key_ptr, auditor_signing_key_len) }?;
        let request = decode_audit_approval_request(&request_json)?;
        if request.approval.body.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            || request.approval.body.network_id != expected_network
            || request.approval.verify_signature(&auditor_key).is_err()
        {
            return Err(BridgeError::PrivateSettlementResponse);
        }
        let response = decode_audit_approval_response(&response_json)?;
        validate_private_settlement_audit_approval_response_v1(requested, &request, &response)
            .map(|_| ())
            .map_err(|_| BridgeError::PrivateSettlementResponse)
    }));
    result.map_or_else(
        |_| BridgeError::PrivateSettlementResponse.code(),
        bridge_result_to_code,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPECTED_ERROR: c_int = -507;

    #[test]
    fn retained_bridges_verify_shared_vectors_and_reject_substitution() {
        type Verify = unsafe extern "C" fn(
            *const c_uchar,
            c_ulong,
            *const c_uchar,
            c_ulong,
            *const c_uchar,
            c_ulong,
            *const c_uchar,
            c_ulong,
        ) -> c_int;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json");
        let vectors: norito::json::Value =
            norito::json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let vectors = &vectors["retained_vectors"];
        let network = hex::decode(vectors["network_hex"].as_str().unwrap()).unwrap();
        let payload = hex::decode(vectors["payload_hex"].as_str().unwrap()).unwrap();

        let cases: [(&str, Verify); 2] = [
            (
                "proof",
                connect_norito_private_settlement_retained_proof_response_verify_v1,
            ),
            (
                "capsule",
                connect_norito_private_settlement_retained_capsule_response_verify_v1,
            ),
        ];
        for (kind, verify) in cases {
            let request = &vectors[format!("{kind}_request").as_str()];
            let response =
                norito::json::to_vec(&vectors[format!("{kind}_response").as_str()]).unwrap();
            let check = |request: &[u8], network: &[u8], payload: &[u8]| unsafe {
                verify(
                    response.as_ptr(),
                    response.len() as c_ulong,
                    request.as_ptr(),
                    request.len() as c_ulong,
                    network.as_ptr(),
                    network.len() as c_ulong,
                    payload.as_ptr(),
                    payload.len() as c_ulong,
                )
            };
            let mut original = norito::json::to_vec(request).unwrap();
            assert_eq!(check(&original, &network, &payload), 0);

            let mut wrong = request.clone();
            *wrong
                .get_mut("manifest")
                .unwrap()
                .get_mut("bundle_id")
                .unwrap() = norito::json::to_value(&Hash::new(b"another retained bundle")).unwrap();
            assert_eq!(
                check(&norito::json::to_vec(&wrong).unwrap(), &network, &payload),
                EXPECTED_ERROR
            );
            let mut unmarked = payload.clone();
            unmarked[31] &= !1;
            assert_eq!(check(&original, &network, &unmarked), EXPECTED_ERROR);
            let mut unmarked = network.clone();
            unmarked[31] &= !1;
            assert_eq!(check(&original, &unmarked, &payload), EXPECTED_ERROR);
            original.resize(
                CONNECT_NORITO_PRIVATE_SETTLEMENT_RETAINED_REQUEST_MAX_BYTES_V1,
                b' ',
            );
            assert_eq!(check(&original, &network, &payload), 0);
            original.push(b' ');
            assert_eq!(check(&original, &network, &payload), EXPECTED_ERROR);
        }
    }

    #[test]
    fn committee_proof_bridge_rejects_untyped_json() {
        let json = b"{}";
        let digest = [7_u8; 32];
        let code = unsafe {
            connect_norito_private_settlement_committee_proof_response_verify_v1(
                json.as_ptr(),
                json.len() as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
            )
        };
        assert_eq!(code, EXPECTED_ERROR);
    }

    #[test]
    fn auditor_capsule_bridge_rejects_noncanonical_key() {
        let json = b"{}";
        let digest = [8_u8; 32];
        let key = b" not-a-key ";
        let code = unsafe {
            connect_norito_private_settlement_auditor_capsule_response_verify_with_request_v1(
                json.as_ptr(),
                json.len() as c_ulong,
                json.as_ptr(),
                json.len() as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
                key.as_ptr().cast(),
                key.len() as c_ulong,
            )
        };
        assert_eq!(code, EXPECTED_ERROR);
    }

    #[test]
    fn approval_bridge_reports_its_exact_signature_domain() {
        let mut buffer = [0xAA_u8; 64];
        let length = unsafe {
            connect_norito_private_settlement_audit_approval_signature_domain_v1(
                buffer.as_mut_ptr(),
                buffer.len() as c_ulong,
            )
        };
        assert_eq!(
            usize::try_from(length).expect("domain length"),
            PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.len()
        );
        assert_eq!(
            &buffer[..PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.len()],
            b"iroha:nexus:private-settlement:audit-approval-signature:v1\0"
        );
        assert!(
            buffer[PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.len()..]
                .iter()
                .all(|byte| *byte == 0xAA)
        );

        let mut short = [0xAA_u8; 58];
        let code = unsafe {
            connect_norito_private_settlement_audit_approval_signature_domain_v1(
                short.as_mut_ptr(),
                short.len() as c_ulong,
            )
        };
        assert_eq!(code, EXPECTED_ERROR);
        assert!(short.iter().all(|byte| *byte == 0xAA));
        let code = unsafe {
            connect_norito_private_settlement_audit_approval_signature_domain_v1(
                core::ptr::null_mut(),
                64,
            )
        };
        assert_eq!(code, EXPECTED_ERROR);
    }

    /// The frozen Rust-generated approval vector, passed through this exact
    /// C entry point as a foreign client passes it.
    #[test]
    fn approval_bridge_accepts_the_frozen_vector_and_rejects_altered_and_retired_requests() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json");
        let vector: norito::json::Value =
            norito::json::from_str(&std::fs::read_to_string(path).expect("known-answer fixture"))
                .expect("known-answer JSON");
        let text = |key: &str| {
            vector[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} is a string"))
                .to_owned()
        };
        let network = hex::decode(text("network_id_hex")).expect("network hex");
        let payload = hex::decode(text("requested_payload_digest_hex")).expect("payload hex");
        let key = text("auditor_signing_key");
        let response = text("response_json");
        let verify_with = |request: &str, response: &str| unsafe {
            connect_norito_private_settlement_audit_approval_response_verify_v1(
                response.as_ptr(),
                response.len() as c_ulong,
                request.as_ptr(),
                request.len() as c_ulong,
                network.as_ptr(),
                network.len() as c_ulong,
                payload.as_ptr(),
                payload.len() as c_ulong,
                key.as_ptr().cast(),
                key.len() as c_ulong,
            )
        };
        let verify = |request: &str| verify_with(request, &response);
        assert_eq!(verify(&text("request_json")), 0);
        assert_eq!(verify(&text("altered_request_json")), EXPECTED_ERROR);
        assert_eq!(
            verify(&text("retired_bare_hash_request_json")),
            EXPECTED_ERROR
        );
        // Each negative with its own acknowledgement, genuinely attested over
        // its approval: only the approval signature is invalid, so a bridge
        // that skipped the approval signature check would accept these. The
        // typed reason is asserted on the same bytes in `iroha_torii_shared`.
        for (request, own_response) in [
            ("altered_request_json", "altered_response_json"),
            (
                "retired_bare_hash_request_json",
                "retired_bare_hash_response_json",
            ),
        ] {
            assert_eq!(
                verify_with(&text(request), &text(own_response)),
                EXPECTED_ERROR,
                "{request}"
            );
        }
        assert_eq!(
            hex::decode(text("signature_domain_hex")).expect("domain hex"),
            PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1
        );
    }

    #[test]
    fn approval_bridge_rejects_oversized_request_before_decode() {
        let json = b"{}";
        let digest = [9_u8; 32];
        let key = b"not-a-key";
        let code = unsafe {
            connect_norito_private_settlement_audit_approval_response_verify_v1(
                json.as_ptr(),
                json.len() as c_ulong,
                json.as_ptr(),
                (CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1 + 1) as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
                digest.as_ptr(),
                digest.len() as c_ulong,
                key.as_ptr().cast(),
                key.len() as c_ulong,
            )
        };
        assert_eq!(code, EXPECTED_ERROR);
    }
}
