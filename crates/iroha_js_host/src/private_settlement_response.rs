//! Native authentication for restricted atomic-private-settlement responses.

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
    PrivateSettlementCommitteeProofResponseV1, PrivateSettlementRetainedCapsuleRequestV1,
    PrivateSettlementRetainedCapsuleResponseV1, PrivateSettlementRetainedProofRequestV1,
    PrivateSettlementRetainedProofResponseV1,
    validate_private_settlement_audit_approval_response_v1,
    validate_private_settlement_auditor_capsule_response_v1,
    validate_private_settlement_auditor_identity_v1,
    validate_private_settlement_committee_proof_response_v1,
    validate_private_settlement_retained_capsule_response_v1,
    validate_private_settlement_retained_proof_response_v1,
};
use napi::bindgen_prelude::{Buffer, Uint8Array};
use napi_derive::napi;
use norito::json;
use std::str::FromStr;

const RESPONSE_JSON_MAX_BYTES_V1: usize = 32 * 1024 * 1024;
const RETAINED_REQUEST_JSON_MAX_BYTES_V1: usize = 12 * 1024 * 1024;
const APPROVAL_REQUEST_JSON_MAX_BYTES_V1: usize = 1024 * 1024;
const AUDITOR_SIGNING_KEY_MAX_BYTES_V1: usize = 1024;

fn invalid() -> napi::Error {
    napi::Error::new(
        napi::Status::InvalidArg,
        "atomic private settlement response is invalid".to_owned(),
    )
}

fn bounded_json(bytes: &Uint8Array, maximum: usize) -> napi::Result<&[u8]> {
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(invalid());
    }
    Ok(bytes.as_ref())
}

fn decode_json<T: json::JsonDeserialize>(bytes: &Uint8Array, maximum: usize) -> napi::Result<T> {
    json::from_slice(bounded_json(bytes, maximum)?).map_err(|_| invalid())
}

fn marked_hash(bytes: &Uint8Array) -> napi::Result<Hash> {
    Hash::from_marked_bytes(bytes.as_ref().try_into().map_err(|_| invalid())?).ok_or_else(invalid)
}

fn expected_network(bytes: &Uint8Array) -> napi::Result<NetworkId> {
    Ok(NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(marked_hash(bytes)?),
    ))
}

fn requested_payload(bytes: &Uint8Array) -> napi::Result<Hash> {
    marked_hash(bytes)
}

fn auditor_signing_key(literal: &str) -> napi::Result<PublicKey> {
    if literal.is_empty()
        || literal.trim() != literal
        || literal.len() > AUDITOR_SIGNING_KEY_MAX_BYTES_V1
        || literal.contains('\0')
    {
        return Err(invalid());
    }
    let key = PublicKey::from_str(literal).map_err(|_| invalid())?;
    if key.to_string() != literal {
        return Err(invalid());
    }
    Ok(key)
}

/// Verify a committee-only proof response against its exact network and leg.
#[napi(js_name = "privateSettlementVerifyCommitteeProofResponseV1")]
pub fn verify_committee_proof_response_v1(
    response_json: Uint8Array,
    expected_network_id: Uint8Array,
    requested_payload_digest: Uint8Array,
) -> napi::Result<()> {
    let response: PrivateSettlementCommitteeProofResponseV1 =
        json::from_slice(bounded_json(&response_json, RESPONSE_JSON_MAX_BYTES_V1)?)
            .map_err(|_| invalid())?;
    validate_private_settlement_committee_proof_response_v1(
        &expected_network(&expected_network_id)?,
        requested_payload(&requested_payload_digest)?,
        &response,
    )
    .map_err(|_| invalid())
}

/// Verify a retained proof against the signed request, network and payload digest.
#[napi(js_name = "privateSettlementVerifyRetainedProofResponseV1")]
pub fn verify_retained_proof_response_v1(
    response_json: Uint8Array,
    request_json: Uint8Array,
    expected_network_id: Uint8Array,
    requested_payload_digest: Uint8Array,
) -> napi::Result<()> {
    let request: PrivateSettlementRetainedProofRequestV1 =
        decode_json(&request_json, RETAINED_REQUEST_JSON_MAX_BYTES_V1)?;
    let response: PrivateSettlementRetainedProofResponseV1 =
        decode_json(&response_json, RESPONSE_JSON_MAX_BYTES_V1)?;
    validate_private_settlement_retained_proof_response_v1(
        &expected_network(&expected_network_id)?,
        requested_payload(&requested_payload_digest)?,
        &request,
        &response,
    )
    .map_err(|_| invalid())
}

/// Verify a retained capsule against the signed auditor request, network and payload digest.
#[napi(js_name = "privateSettlementVerifyRetainedCapsuleResponseV1")]
pub fn verify_retained_capsule_response_v1(
    response_json: Uint8Array,
    request_json: Uint8Array,
    expected_network_id: Uint8Array,
    requested_payload_digest: Uint8Array,
) -> napi::Result<()> {
    let request: PrivateSettlementRetainedCapsuleRequestV1 =
        decode_json(&request_json, RETAINED_REQUEST_JSON_MAX_BYTES_V1)?;
    let response: PrivateSettlementRetainedCapsuleResponseV1 =
        decode_json(&response_json, RESPONSE_JSON_MAX_BYTES_V1)?;
    validate_private_settlement_retained_capsule_response_v1(
        &expected_network(&expected_network_id)?,
        requested_payload(&requested_payload_digest)?,
        &request,
        &response,
    )
    .map_err(|_| invalid())
}

/// Verify an auditor-only capsule response and the requesting auditor identity.
#[napi(js_name = "privateSettlementVerifyAuditorCapsuleResponseWithRequestV1")]
pub fn verify_auditor_capsule_response_with_request_v1(
    response_json: Uint8Array,
    request_json: Uint8Array,
    expected_network_id: Uint8Array,
    requested_payload_digest: Uint8Array,
    auditor_signing_key_literal: String,
) -> napi::Result<()> {
    let request: PrivateSettlementAuditorCapsuleRequestV1 = json::from_slice(bounded_json(
        &request_json,
        APPROVAL_REQUEST_JSON_MAX_BYTES_V1,
    )?)
    .map_err(|_| invalid())?;
    let response: PrivateSettlementAuditorCapsuleResponseV1 =
        json::from_slice(bounded_json(&response_json, RESPONSE_JSON_MAX_BYTES_V1)?)
            .map_err(|_| invalid())?;
    validate_private_settlement_auditor_capsule_response_v1(
        &expected_network(&expected_network_id)?,
        requested_payload(&requested_payload_digest)?,
        &request,
        &response,
    )
    .map_err(|_| invalid())?;
    validate_private_settlement_auditor_identity_v1(
        &auditor_signing_key(&auditor_signing_key_literal)?,
        &response,
    )
    .map_err(|_| invalid())
}

/// Report the purpose domain this module's approval verifier requires.
///
/// A module built before approvals carried this domain verified a bare body
/// hash and lacks this export; the JavaScript wrapper compares the returned
/// bytes with its own constant and refuses the module otherwise.
#[napi(js_name = "privateSettlementAuditApprovalSignatureDomainV1")]
pub fn audit_approval_signature_domain_v1() -> Buffer {
    Buffer::from(PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1.to_vec())
}

/// Verify an approval acknowledgement against the exact signed approval request.
#[napi(js_name = "privateSettlementVerifyAuditApprovalResponseV1")]
pub fn verify_audit_approval_response_v1(
    response_json: Uint8Array,
    request_json: Uint8Array,
    expected_network_id: Uint8Array,
    requested_payload_digest: Uint8Array,
    auditor_signing_key_literal: String,
) -> napi::Result<()> {
    let request: PrivateSettlementAuditApprovalRequestV1 = json::from_slice(bounded_json(
        &request_json,
        APPROVAL_REQUEST_JSON_MAX_BYTES_V1,
    )?)
    .map_err(|_| invalid())?;
    let network = expected_network(&expected_network_id)?;
    let auditor_key = auditor_signing_key(&auditor_signing_key_literal)?;
    if request.approval.body.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || request.approval.body.network_id != network
        || request.approval.verify_signature(&auditor_key).is_err()
    {
        return Err(invalid());
    }
    let response: PrivateSettlementAuditApprovalResponseV1 =
        json::from_slice(bounded_json(&response_json, RESPONSE_JSON_MAX_BYTES_V1)?)
            .map_err(|_| invalid())?;
    validate_private_settlement_audit_approval_response_v1(
        requested_payload(&requested_payload_digest)?,
        &request,
        &response,
    )
    .map(|_| ())
    .map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_and_leg_bind_the_exact_marked_bytes() {
        let marked = Uint8Array::from(vec![0x31; 32]);
        assert_eq!(
            expected_network(&marked).unwrap().as_bytes().as_slice(),
            marked.as_ref()
        );
        assert_eq!(
            requested_payload(&marked).unwrap().as_ref().as_slice(),
            marked.as_ref()
        );
        let unmarked = Uint8Array::from(vec![0x30; 32]);
        assert!(expected_network(&unmarked).is_err());
        assert!(requested_payload(&unmarked).is_err());
    }

    #[test]
    fn retained_verifiers_authenticate_the_frozen_requests_and_reject_substitution() {
        type Verify = fn(Uint8Array, Uint8Array, Uint8Array, Uint8Array) -> napi::Result<()>;
        let fixture: json::Value = json::from_slice(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json"
        )))
        .expect("settlement transport fixture");
        let vector = &fixture["retained_vectors"];
        let hash = |name: &str| {
            Uint8Array::from(
                hex::decode(vector[name].as_str().expect("hash text")).expect("marked hash"),
            )
        };
        let cases: [(Verify, &str, &str); 2] = [
            (
                verify_retained_proof_response_v1,
                "proof_request",
                "proof_response",
            ),
            (
                verify_retained_capsule_response_v1,
                "capsule_request",
                "capsule_response",
            ),
        ];
        for (verify, request, response) in cases {
            let verify_with = |request: &json::Value, network, payload| {
                verify(
                    Uint8Array::from(json::to_vec(&vector[response]).expect("response JSON")),
                    Uint8Array::from(json::to_vec(request).expect("request JSON")),
                    network,
                    payload,
                )
            };
            let original = &vector[request];
            verify_with(original, hash("network_hex"), hash("payload_hex")).expect("exact request");
            let other = Uint8Array::from(Hash::new(b"other network").as_ref().to_vec());
            assert!(verify_with(original, other, hash("payload_hex")).is_err());
            let other = Uint8Array::from(Hash::new(b"other leg").as_ref().to_vec());
            assert!(verify_with(original, hash("network_hex"), other).is_err());
            let mut other = original.clone();
            *other
                .get_mut("manifest")
                .and_then(|manifest| manifest.get_mut("expiry_height"))
                .expect("manifest expiry") = json::Value::from(0_u64);
            assert!(verify_with(&other, hash("network_hex"), hash("payload_hex")).is_err());
        }
    }

    #[test]
    fn exported_signature_domain_is_the_approval_domain() {
        assert_eq!(
            audit_approval_signature_domain_v1().as_ref(),
            b"iroha:nexus:private-settlement:audit-approval-signature:v1\0"
        );
    }

    /// The frozen Rust-generated approval vector, passed through this exact
    /// N-API entry point as the JavaScript client passes it.
    #[test]
    fn frozen_approval_vector_verifies_and_altered_and_retired_requests_fail() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json");
        let vector: json::Value =
            json::from_str(&std::fs::read_to_string(path).expect("known-answer fixture"))
                .expect("known-answer JSON");
        let text = |key: &str| {
            vector[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} is a string"))
                .to_owned()
        };
        let bytes = |key: &str| hex::decode(text(key)).expect("fixture hex");
        let verify_with = |request: &str, response: &str| {
            verify_audit_approval_response_v1(
                Uint8Array::from(response.as_bytes().to_vec()),
                Uint8Array::from(request.as_bytes().to_vec()),
                Uint8Array::from(bytes("network_id_hex")),
                Uint8Array::from(bytes("requested_payload_digest_hex")),
                text("auditor_signing_key"),
            )
        };
        let verify = |request: &str| verify_with(request, &text("response_json"));
        verify(&text("request_json")).expect("frozen approval verifies");
        for key in ["altered_request_json", "retired_bare_hash_request_json"] {
            let error = verify(&text(key)).expect_err("altered or retired request must fail");
            assert_eq!(error.status, napi::Status::InvalidArg, "{key}");
        }
        // Each negative with its own acknowledgement, genuinely attested over
        // its approval: only the approval signature is invalid. The typed
        // reason is asserted on the same bytes in `iroha_torii_shared`.
        for (request, own_response) in [
            ("altered_request_json", "altered_response_json"),
            (
                "retired_bare_hash_request_json",
                "retired_bare_hash_response_json",
            ),
        ] {
            let error = verify_with(&text(request), &text(own_response))
                .expect_err("only the approval signature is invalid, and it must fail");
            assert_eq!(error.status, napi::Status::InvalidArg, "{request}");
        }
        assert_eq!(
            bytes("signature_domain_hex"),
            audit_approval_signature_domain_v1().to_vec()
        );
    }

    #[test]
    fn exported_verifiers_reject_untrusted_inputs_without_details() {
        for error in [
            verify_committee_proof_response_v1(
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(vec![0; 31]),
                Uint8Array::from(vec![1; 32]),
            )
            .expect_err("short network must fail"),
            verify_retained_proof_response_v1(
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(vec![1; 32]),
                Uint8Array::from(vec![1; 32]),
            )
            .expect_err("incomplete retained proof request must fail"),
            verify_retained_capsule_response_v1(
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(vec![1; 32]),
                Uint8Array::from(vec![1; 32]),
            )
            .expect_err("incomplete retained capsule request must fail"),
            verify_auditor_capsule_response_with_request_v1(
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(vec![0; 31]),
                Uint8Array::from(vec![1; 32]),
                "not-a-key".to_owned(),
            )
            .expect_err("short network must fail"),
            verify_audit_approval_response_v1(
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(b"{}".to_vec()),
                Uint8Array::from(vec![0; 31]),
                Uint8Array::from(vec![1; 32]),
                "not-a-key".to_owned(),
            )
            .expect_err("invalid request must fail"),
        ] {
            assert_eq!(error.status, napi::Status::InvalidArg);
            assert_eq!(
                error.reason,
                "atomic private settlement response is invalid"
            );
        }
    }
}
