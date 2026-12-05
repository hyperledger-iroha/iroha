//! Rust-generated known-answer vector for auditor approval signatures.
//!
//! `fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json`
//! freezes one signed approval request with its public key, canonical body,
//! complete signing preimage and raw signature, the committee responder's
//! genuinely signed acknowledgement, a request with one altered signed field,
//! and a request carrying the retired bare-body-hash signature. The C, N-API
//! and Python native entry points that the SDK clients call check the same
//! file in their own Rust tests.
//!
//! The vector was written by the ignored generator below from the shared
//! response fixture and is never edited by hand. It is frozen rather than
//! regenerated on each run: the fixture's hybrid ML-KEM key generation is not
//! reproducible from its seed, so a fresh run yields other digests and
//! signatures. The non-ignored tests instead decode the frozen objects and
//! require the current source to re-encode, re-frame and verify them
//! byte for byte.

use super::tests::{ResponseValidationFixtureV1, response_validation_fixture_v1};
use super::*;
use iroha_crypto::HashOf;
use iroha_data_model::nexus::{
    PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1, PrivateSettlementAuditApprovalBodyV1,
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::path::PathBuf;

const KNOWN_ANSWER_PATH: &str =
    "fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json";
const REGENERATE_COMMAND: &str = "cargo test -p iroha_torii_shared --lib \
     private_settlement_api::approval_known_answer_tests::regenerate_audit_approval_known_answer \
     -- --ignored";

/// The frozen vector. Every byte string is lowercase hex; every JSON payload
/// is the exact byte string a client passes to its native verifier.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AuditApprovalKnownAnswerV1 {
    fixture_kind: String,
    version: u32,
    regenerate: String,
    network_id_hex: String,
    requested_payload_digest_hex: String,
    auditor_signing_key: String,
    signature_domain_hex: String,
    canonical_body_hex: String,
    signature_preimage_hex: String,
    signature_hex: String,
    request_json: String,
    response_json: String,
    altered_request_json: String,
    retired_bare_hash_signature_hex: String,
    retired_bare_hash_request_json: String,
}

fn repository_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

fn request_json(request: &PrivateSettlementAuditApprovalRequestV1) -> String {
    norito::json::to_json(request).expect("approval request JSON")
}

fn generate(fixture: &ResponseValidationFixtureV1) -> AuditApprovalKnownAnswerV1 {
    let request = &fixture.approval_request;
    let body: &PrivateSettlementAuditApprovalBodyV1 = &request.approval.body;
    let preimage = body.signature_preimage().expect("approval preimage");
    let canonical_body = norito::encode_canonical(body).expect("canonical approval body");
    let mut altered = request.clone();
    altered.approval.body.expiry_height += 1;
    let retired = iroha_crypto::Signature::try_new(
        fixture.auditor_signing.private_key(),
        HashOf::new(body).as_ref(),
    )
    .expect("retired bare-hash signature");
    let mut retired_request = request.clone();
    retired_request.approval.signature = retired.clone();
    AuditApprovalKnownAnswerV1 {
        fixture_kind: "atomic_private_settlement_audit_approval_known_answer".to_owned(),
        version: 1,
        regenerate: REGENERATE_COMMAND.to_owned(),
        network_id_hex: hex::encode(fixture.network_id.as_bytes()),
        requested_payload_digest_hex: hex::encode(fixture.payload_digest.as_ref()),
        auditor_signing_key: fixture.auditor_signing.public_key().to_string(),
        signature_domain_hex: hex::encode(PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1),
        canonical_body_hex: hex::encode(&canonical_body),
        signature_preimage_hex: hex::encode(&preimage),
        signature_hex: hex::encode(request.approval.signature.payload()),
        request_json: request_json(request),
        response_json: norito::json::to_json(&fixture.approval_response)
            .expect("acknowledgement JSON"),
        altered_request_json: request_json(&altered),
        retired_bare_hash_signature_hex: hex::encode(retired.payload()),
        retired_bare_hash_request_json: request_json(&retired_request),
    }
}

fn frozen() -> AuditApprovalKnownAnswerV1 {
    let text = std::fs::read_to_string(repository_path(KNOWN_ANSWER_PATH))
        .unwrap_or_else(|error| panic!("{KNOWN_ANSWER_PATH}: {error}; run {REGENERATE_COMMAND}"));
    norito::json::from_str(&text).expect("known-answer fixture decodes")
}

fn decode_hex(text: &str) -> Vec<u8> {
    hex::decode(text).expect("fixture hex")
}

fn verify(
    vector: &AuditApprovalKnownAnswerV1,
    request_json: &str,
) -> Result<usize, PrivateSettlementResponseValidationErrorV1> {
    let invalid = PrivateSettlementResponseValidationErrorV1::AuditApprovalAcknowledgement;
    let request: PrivateSettlementAuditApprovalRequestV1 =
        norito::json::from_str(request_json).map_err(|_| invalid)?;
    let response: PrivateSettlementAuditApprovalResponseV1 =
        norito::json::from_str(&vector.response_json).map_err(|_| invalid)?;
    let key: PublicKey = vector.auditor_signing_key.parse().map_err(|_| invalid)?;
    let network = decode_hex(&vector.network_id_hex);
    if request.approval.body.network_id.as_bytes().as_slice() != network.as_slice()
        || request.approval.verify_signature(&key).is_err()
    {
        return Err(invalid);
    }
    let payload: [u8; 32] = decode_hex(&vector.requested_payload_digest_hex)
        .try_into()
        .map_err(|_| invalid)?;
    validate_private_settlement_audit_approval_response_v1(
        Hash::prehashed(payload),
        &request,
        &response,
    )
}

#[test]
#[ignore = "writes the audit-approval known-answer fixture; run it to accept an intended change"]
fn regenerate_audit_approval_known_answer() {
    let vector = generate(&response_validation_fixture_v1());
    let mut text = norito::json::to_json_pretty(&vector).expect("known-answer JSON");
    text.push('\n');
    std::fs::write(repository_path(KNOWN_ANSWER_PATH), text).expect("write known-answer fixture");
}

#[test]
fn frozen_audit_approval_known_answer_reencodes_byte_for_byte_with_the_current_source() {
    let vector = frozen();
    let drift = format!(
        "{KNOWN_ANSWER_PATH} differs from the current encoder; \
         review the change, then run {REGENERATE_COMMAND}"
    );
    assert_eq!(
        vector.fixture_kind,
        "atomic_private_settlement_audit_approval_known_answer"
    );
    assert_eq!(vector.version, 1);
    assert_eq!(vector.regenerate, REGENERATE_COMMAND);
    let decode = |json: &str| -> PrivateSettlementAuditApprovalRequestV1 {
        norito::json::from_str(json).expect("frozen request decodes")
    };
    let request = decode(&vector.request_json);
    for json in [
        &vector.request_json,
        &vector.altered_request_json,
        &vector.retired_bare_hash_request_json,
    ] {
        assert_eq!(&request_json(&decode(json.as_str())), json, "{drift}");
    }
    let response: PrivateSettlementAuditApprovalResponseV1 =
        norito::json::from_str(&vector.response_json).expect("frozen response decodes");
    assert_eq!(
        norito::json::to_json(&response).expect("acknowledgement JSON"),
        vector.response_json,
        "{drift}"
    );
    assert_eq!(
        hex::encode(norito::encode_canonical(&request.approval.body).expect("body encodes")),
        vector.canonical_body_hex,
        "{drift}"
    );
    assert_eq!(
        hex::encode(
            request
                .approval
                .body
                .signature_preimage()
                .expect("approval preimage")
        ),
        vector.signature_preimage_hex,
        "{drift}"
    );
    assert_eq!(
        request.approval.body.network_id.as_bytes().as_slice(),
        decode_hex(&vector.network_id_hex).as_slice()
    );
    assert_eq!(
        request.approval.signature.payload(),
        decode_hex(&vector.signature_hex).as_slice()
    );

    // Each negative differs from the signed request in exactly one place.
    let mut altered = request.clone();
    altered.approval.body.expiry_height += 1;
    assert_eq!(decode(&vector.altered_request_json), altered);
    let retired = decode(&vector.retired_bare_hash_request_json);
    assert_eq!(
        retired.approval.signature.payload(),
        decode_hex(&vector.retired_bare_hash_signature_hex).as_slice()
    );
    let mut expected_retired = request;
    expected_retired.approval.signature = retired.approval.signature.clone();
    assert_eq!(retired, expected_retired);
}

#[test]
fn frozen_audit_approval_known_answer_is_internally_exact() {
    let vector = frozen();
    let domain = decode_hex(&vector.signature_domain_hex);
    assert_eq!(
        domain,
        PRIVATE_SETTLEMENT_AUDIT_APPROVAL_SIGNATURE_DOMAIN_V1
    );
    let body = decode_hex(&vector.canonical_body_hex);
    let preimage = decode_hex(&vector.signature_preimage_hex);
    let mut expected = domain.clone();
    expected.extend_from_slice(&u64::try_from(body.len()).expect("length").to_le_bytes());
    expected.extend_from_slice(&body);
    assert_eq!(
        preimage, expected,
        "preimage = domain || u64-LE length || body"
    );

    let request: PrivateSettlementAuditApprovalRequestV1 =
        norito::json::from_str(&vector.request_json).expect("request decodes");
    assert_eq!(
        norito::encode_canonical(&request.approval.body).expect("body encodes"),
        body
    );
    let decoded: PrivateSettlementAuditApprovalBodyV1 =
        norito::decode_canonical(&body).expect("frozen body decodes");
    assert_eq!(decoded, request.approval.body);
    assert_eq!(
        hex::encode(request.approval.signature.payload()),
        vector.signature_hex
    );
    let key: PublicKey = vector.auditor_signing_key.parse().expect("key");
    request
        .approval
        .signature
        .verify(&key, &preimage)
        .expect("raw signature verifies over the frozen preimage");
}

#[test]
fn frozen_audit_approval_known_answer_verifies_and_rejects_altered_and_retired_requests() {
    let vector = frozen();
    assert_eq!(verify(&vector, &vector.request_json), Ok(0));
    for (label, request_json) in [
        ("altered expiry height", &vector.altered_request_json),
        (
            "retired bare-hash signature",
            &vector.retired_bare_hash_request_json,
        ),
    ] {
        assert_eq!(
            verify(&vector, request_json),
            Err(PrivateSettlementResponseValidationErrorV1::AuditApprovalAcknowledgement),
            "{label} must be rejected"
        );
    }
    let retired: PrivateSettlementAuditApprovalRequestV1 =
        norito::json::from_str(&vector.retired_bare_hash_request_json).expect("decodes");
    assert_eq!(
        hex::encode(retired.approval.signature.payload()),
        vector.retired_bare_hash_signature_hex
    );
    let key: PublicKey = vector.auditor_signing_key.parse().expect("key");
    assert!(
        retired
            .approval
            .signature
            .verify(&key, HashOf::new(&retired.approval.body).as_ref())
            .is_ok(),
        "the retired signature is genuine over the bare body hash"
    );
}
