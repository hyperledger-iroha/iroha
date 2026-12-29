//! Tests for the `client` module's offline client tests surface.

use std::sync::{Arc, Mutex};

use norito::derive::NoritoSerialize;

use super::{evidence_http_tests::*, *};
use crate::{http::Response as HttpResponse, http_default::RequestSnapshot};

#[derive(NoritoSerialize)]
struct CommandFixture {
    nonce: u64,
}

const TEST_RECURSIVE_PROOF_MAX_BYTES: u32 =
    iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4;

fn asset_definition_id(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("asset domain id"),
        name.parse().expect("asset definition name"),
    )
}

fn header<'a>(snapshot: &'a RequestSnapshot, name: &str) -> Option<&'a str> {
    snapshot
        .headers
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn operation_reference(
    operation_id: &str,
    kind: OfflineOperationKind,
) -> OfflineOperationReference {
    OfflineOperationReference {
        operation_id: operation_id.to_owned(),
        kind,
        state: OfflineOperationState::Pending,
        transaction_hash: "22".repeat(32),
        status_uri: format!("/v1/offline/operations/{operation_id}"),
        submitted_at_ms: 42,
    }
}

fn accepted_response(reference: &OfflineOperationReference) -> HttpResponse<Vec<u8>> {
    HttpResponse::builder()
        .status(StatusCode::ACCEPTED)
        .header("content-type", APPLICATION_NORITO)
        .header("location", &reference.status_uri)
        .header("retry-after", "1")
        .body(norito::to_bytes(reference).expect("encode operation reference"))
        .expect("response")
}

fn active_verifier(
    role: &str,
    circuit_id: &str,
    schema_hash: String,
    commitment_byte: &str,
    max_proof_bytes: u32,
) -> iroha_torii_shared::offline_api::OfflineActiveTransferVerifier {
    iroha_torii_shared::offline_api::OfflineActiveTransferVerifier {
        id: iroha_torii_shared::offline_api::OfflineVerifierId {
            backend: "halo2/ipa".to_owned(),
            name: role.to_owned(),
        },
        version: 1,
        circuit_id: circuit_id.to_owned(),
        commitment: commitment_byte.repeat(32),
        public_inputs_schema_hash: schema_hash,
        max_proof_bytes,
        activation_height: 1,
        withdrawal_height: None,
    }
}

fn readiness_blocker(
    code: &str,
    message: &str,
) -> iroha_torii_shared::offline_api::OfflineReadinessBlocker {
    iroha_torii_shared::offline_api::OfflineReadinessBlocker {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn active_transfer_verifier() -> iroha_torii_shared::offline_api::OfflineActiveTransferVerifier {
    active_verifier(
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
        "halo2/pasta/ipa/confidential-transfer-2x2-merkle16-axiom-poseidon-v3",
        "22".repeat(32),
        "11",
        65_536,
    )
}

fn active_topup_shield_verifier()
-> iroha_torii_shared::offline_api::OfflineActiveTopUpShieldVerifier {
    active_verifier(
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
        "halo2/pasta/ipa/kagemusha-topup-shield-merkle16-axiom-poseidon-v3",
        "44".repeat(32),
        "33",
        196_608,
    )
}

fn active_unshield_verifier() -> iroha_torii_shared::offline_api::OfflineActiveUnshieldVerifier {
    active_verifier(
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
        "halo2/pasta/ipa/confidential-unshield-change-merkle16-axiom-poseidon-v4",
        "66".repeat(32),
        "55",
        196_608,
    )
}

fn active_recursive_step_eq_verifier()
-> iroha_torii_shared::offline_api::OfflineActiveRecursiveStepEqVerifier {
    let mut verifier = active_verifier(
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4,
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
        "99".repeat(32),
        "77",
        TEST_RECURSIVE_PROOF_MAX_BYTES,
    );
    verifier.withdrawal_height = Some(80);
    verifier
}

fn active_recursive_step_ep_verifier()
-> iroha_torii_shared::offline_api::OfflineActiveRecursiveStepEpVerifier {
    let mut verifier = active_verifier(
        iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        "aa".repeat(32),
        "88",
        TEST_RECURSIVE_PROOF_MAX_BYTES,
    );
    verifier.withdrawal_height = Some(80);
    verifier
}

fn authenticated_artifact_set() -> iroha_torii_shared::offline_api::OfflineAuthenticatedArtifactSet
{
    iroha_torii_shared::offline_api::OfflineAuthenticatedArtifactSet {
        generation: "release-v4".to_owned(),
        manifest_sha256: "b1".repeat(32),
        release_policy_sha256: "b2".repeat(32),
        release_attestation_sha256: "b3".repeat(32),
        activation_height: 1,
        withdrawal_height: 80,
        max_proof_bytes: TEST_RECURSIVE_PROOF_MAX_BYTES,
        asset_scale: 9,
    }
}

fn first_release_readiness(asset_definition_id: &AssetDefinitionId) -> OfflineReadiness {
    OfflineReadiness {
        cash_handoff_capability: iroha_data_model::offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1
            .to_owned(),
        required_bridge_abi_version:
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        max_hops: iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        asset_definition_id: asset_definition_id.to_string(),
        asset_scale: Some(9),
        evaluated_block_height: 19,
        evaluated_block_hash: "ab".repeat(32),
        active_transfer_verifier: Some(active_transfer_verifier()),
        active_topup_shield_verifier: Some(active_topup_shield_verifier()),
        active_unshield_verifier: Some(active_unshield_verifier()),
        active_recursive_step_eq_verifier: Some(active_recursive_step_eq_verifier()),
        active_recursive_step_ep_verifier: Some(active_recursive_step_ep_verifier()),
        artifact_set: Some(authenticated_artifact_set()),
        proof_backend_available: true,
        recursive_lineage_supported: true,
        ready: true,
        blockers: Vec::new(),
    }
}

#[test]
fn readiness_request_is_typed_negotiated_and_asset_bound() {
    let asset_definition_id = asset_definition_id("xor");
    let mut readiness = first_release_readiness(&asset_definition_id);
    readiness.ready = false;
    readiness.blockers.push(readiness_blocker(
        "issuer_unavailable",
        "The issuer is unavailable.",
    ));
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json; charset=utf-8")
        .body(norito::json::to_vec(&readiness).expect("encode readiness"))
        .expect("response");
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let result = with_mock_http(respond_with(&snapshots, response), || {
        client_with_base_url(base_url()).get_offline_readiness(&asset_definition_id)
    })
    .expect("readiness response");

    assert!(!result.ready);
    assert!(result.proof_backend_available);
    assert!(result.recursive_lineage_supported);
    assert!(
        result
            .blockers
            .iter()
            .any(|blocker| blocker.code == "issuer_unavailable")
    );
    let snapshots = snapshots.lock().expect("snapshots");
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(snapshot.url.path(), torii_uri::OFFLINE_READINESS);
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "asset_definition_id")
            .map(|(_, value)| value.into_owned()),
        Some(asset_definition_id.to_string())
    );
    assert_single_accept_header(snapshot, ACCEPT_NORITO_PREFERRED);
}

#[test]
fn readiness_rejects_cross_asset_and_inconsistent_states() {
    let requested = asset_definition_id("xor");
    let other_asset = asset_definition_id("rose");
    let cross_asset = first_release_readiness(&other_asset);
    let mut inconsistent = first_release_readiness(&requested);
    inconsistent.ready = false;
    let mut uppercase_hash = first_release_readiness(&requested);
    uppercase_hash.evaluated_block_hash = "AB".repeat(32);
    for readiness in [cross_asset, inconsistent, uppercase_hash] {
        let response = HttpResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(norito::to_bytes(&readiness).expect("encode readiness"))
            .expect("response");
        let error = with_mock_http(
            respond_with(&Arc::new(Mutex::new(Vec::new())), response),
            || client_with_base_url(base_url()).get_offline_readiness(&requested),
        )
        .expect_err("forged readiness response must fail closed");
        assert!(
            error.to_string().contains("offline readiness response")
                || error.to_string().contains("evaluated_block_hash"),
            "unexpected error: {error:#}"
        );
    }
}

#[test]
fn readiness_rejects_unbound_scale_and_verifier_snapshots() {
    let requested = asset_definition_id("xor");
    let unrelated_blocker = || iroha_torii_shared::offline_api::OfflineReadinessBlocker {
        code: "issuer_unavailable".to_owned(),
        message: "issuer is unavailable".to_owned(),
    };
    let mut future_verifier = active_transfer_verifier();
    future_verifier.activation_height = 20;
    let mut missing_scale_blocker = first_release_readiness(&requested);
    missing_scale_blocker.asset_scale = None;
    missing_scale_blocker.blockers.push(unrelated_blocker());
    let mut missing_transfer_blocker = first_release_readiness(&requested);
    missing_transfer_blocker.active_transfer_verifier = None;
    missing_transfer_blocker.blockers.push(unrelated_blocker());
    let mut future_transfer = first_release_readiness(&requested);
    future_transfer.active_transfer_verifier = Some(future_verifier);
    future_transfer.blockers.push(unrelated_blocker());
    let mut null_scale_with_conflicting_blockers = first_release_readiness(&requested);
    null_scale_with_conflicting_blockers.asset_scale = None;
    null_scale_with_conflicting_blockers.blockers.extend([
        readiness_blocker("asset_scale_unavailable", "The asset scale is unavailable."),
        readiness_blocker("asset_scale_unsupported", "The asset scale is unsupported."),
    ]);
    let mut unsupported_scale_with_conflicting_blockers = first_release_readiness(&requested);
    unsupported_scale_with_conflicting_blockers.asset_scale = Some(29);
    unsupported_scale_with_conflicting_blockers
        .blockers
        .extend([
            readiness_blocker("asset_scale_unavailable", "The asset scale is unavailable."),
            readiness_blocker("asset_scale_unsupported", "The asset scale is unsupported."),
        ]);
    for readiness in [
        missing_scale_blocker,
        missing_transfer_blocker,
        future_transfer,
        null_scale_with_conflicting_blockers,
        unsupported_scale_with_conflicting_blockers,
    ] {
        let response = HttpResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(norito::to_bytes(&readiness).expect("encode readiness"))
            .expect("response");
        let error = with_mock_http(
            respond_with(&Arc::new(Mutex::new(Vec::new())), response),
            || client_with_base_url(base_url()).get_offline_readiness(&requested),
        )
        .expect_err("unbound readiness metadata must fail closed");
        assert!(
            error.to_string().contains("asset scale")
                || error.to_string().contains("active_transfer_verifier"),
            "unexpected error: {error:#}"
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the readiness test keeps the complete fail-closed verifier, artifact, and lineage substitution matrix together"
)]
fn readiness_rejects_contract_verifier_and_lineage_substitution() {
    let requested = asset_definition_id("xor");
    let mut wrong_abi = first_release_readiness(&requested);
    wrong_abi.required_bridge_abi_version -= 1;
    let mut wrong_hops = first_release_readiness(&requested);
    wrong_hops.max_hops -= 1;
    let mut substituted_topup = first_release_readiness(&requested);
    substituted_topup
        .active_topup_shield_verifier
        .as_mut()
        .expect("fixture top-up verifier")
        .id
        .name = iroha_data_model::offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2.to_owned();
    let mut substituted_unshield = first_release_readiness(&requested);
    substituted_unshield
        .active_unshield_verifier
        .as_mut()
        .expect("fixture unshield verifier")
        .circuit_id =
        "halo2/pasta/ipa/confidential-transfer-2x2-merkle16-axiom-poseidon-v3".to_owned();
    let mut zero_step_eq_schema = first_release_readiness(&requested);
    zero_step_eq_schema
        .active_recursive_step_eq_verifier
        .as_mut()
        .expect("fixture StepEq verifier")
        .public_inputs_schema_hash = "00".repeat(32);
    let mut zero_transfer_version = first_release_readiness(&requested);
    zero_transfer_version
        .active_transfer_verifier
        .as_mut()
        .expect("fixture transfer verifier")
        .version = 0;
    let mut zero_topup_commitment = first_release_readiness(&requested);
    zero_topup_commitment
        .active_topup_shield_verifier
        .as_mut()
        .expect("fixture top-up verifier")
        .commitment = "00".repeat(32);
    let mut mismatched_step_ep_proof = first_release_readiness(&requested);
    let artifact_proof_limit = mismatched_step_ep_proof
        .artifact_set
        .as_ref()
        .expect("fixture artifact set")
        .max_proof_bytes;
    mismatched_step_ep_proof
        .active_recursive_step_ep_verifier
        .as_mut()
        .expect("fixture StepEp verifier")
        .max_proof_bytes = artifact_proof_limit - 1;
    let mut reused_commitment = first_release_readiness(&requested);
    let transfer_commitment = reused_commitment
        .active_transfer_verifier
        .as_ref()
        .expect("fixture transfer verifier")
        .commitment
        .clone();
    reused_commitment
        .active_topup_shield_verifier
        .as_mut()
        .expect("fixture top-up verifier")
        .commitment = transfer_commitment;
    let mut reused_schema = first_release_readiness(&requested);
    let transfer_schema = reused_schema
        .active_transfer_verifier
        .as_ref()
        .expect("fixture transfer verifier")
        .public_inputs_schema_hash
        .clone();
    reused_schema
        .active_topup_shield_verifier
        .as_mut()
        .expect("fixture top-up verifier")
        .public_inputs_schema_hash = transfer_schema;
    let mut forged_lineage = first_release_readiness(&requested);
    forged_lineage.recursive_lineage_supported = false;
    let mut duplicate_blockers = first_release_readiness(&requested);
    duplicate_blockers.ready = false;
    duplicate_blockers.blockers = vec![
        iroha_torii_shared::offline_api::OfflineReadinessBlocker {
            code: "proof_backend_unavailable".to_owned(),
            message: "first".to_owned(),
        },
        iroha_torii_shared::offline_api::OfflineReadinessBlocker {
            code: "proof_backend_unavailable".to_owned(),
            message: "second".to_owned(),
        },
    ];

    for readiness in [
        wrong_abi,
        wrong_hops,
        substituted_topup,
        substituted_unshield,
        zero_step_eq_schema,
        zero_transfer_version,
        zero_topup_commitment,
        mismatched_step_ep_proof,
        reused_commitment,
        reused_schema,
        forged_lineage,
        duplicate_blockers,
    ] {
        let response = HttpResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(norito::to_bytes(&readiness).expect("encode readiness"))
            .expect("response");
        let _ = with_mock_http(
            respond_with(&Arc::new(Mutex::new(Vec::new())), response),
            || client_with_base_url(base_url()).get_offline_readiness(&requested),
        )
        .expect_err("substituted Kagemusha readiness must fail closed");
    }
}

#[test]
fn readiness_accepts_exact_authenticated_backend_and_lineage() {
    let requested = asset_definition_id("xor");
    let readiness = first_release_readiness(&requested);
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_NORITO)
        .body(norito::to_bytes(&readiness).expect("encode readiness"))
        .expect("response");

    let decoded = with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || client_with_base_url(base_url()).get_offline_readiness(&requested),
    )
    .expect("the exact authenticated release is a valid ready state");

    assert!(decoded.artifact_set.is_some());
    assert!(decoded.proof_backend_available);
    assert!(decoded.recursive_lineage_supported);
    assert!(decoded.ready);
    assert!(decoded.blockers.is_empty());
}

#[test]
fn readiness_accepts_nullable_unavailable_v4_artifact_set() {
    let requested = asset_definition_id("xor");
    let mut readiness = first_release_readiness(&requested);
    readiness.active_recursive_step_eq_verifier = None;
    readiness.active_recursive_step_ep_verifier = None;
    readiness.artifact_set = None;
    readiness.proof_backend_available = false;
    readiness.recursive_lineage_supported = false;
    readiness.ready = false;
    readiness.blockers = vec![
        readiness_blocker(
            "recursive_v4_registry_unavailable",
            "No active authenticated V4 registry release is installed.",
        ),
        readiness_blocker(
            "recursive_step_eq_verifier_unavailable",
            "The recursive StepEq verifier is unavailable.",
        ),
        readiness_blocker(
            "recursive_step_ep_verifier_unavailable",
            "The recursive StepEp verifier is unavailable.",
        ),
        readiness_blocker(
            "proof_backend_unavailable",
            "The proof backend is unavailable.",
        ),
        readiness_blocker(
            "recursive_lineage_unavailable",
            "Recursive lineage transaction verification and redemption are not implemented.",
        ),
    ];
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_NORITO)
        .body(norito::to_bytes(&readiness).expect("encode readiness"))
        .expect("response");

    let decoded = with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || client_with_base_url(base_url()).get_offline_readiness(&requested),
    )
    .expect("an unavailable authenticated V4 release is a valid domain state");

    assert!(decoded.artifact_set.is_none());
    assert!(!decoded.proof_backend_available);
    assert!(!decoded.recursive_lineage_supported);
    assert!(!decoded.ready);
}

#[test]
fn readiness_rejects_malformed_or_unbound_v4_artifact_set() {
    let requested = asset_definition_id("xor");
    let mut invalid_generation = first_release_readiness(&requested);
    invalid_generation
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .generation = "con.release".to_owned();
    let mut invalid_manifest_digest = first_release_readiness(&requested);
    invalid_manifest_digest
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .manifest_sha256 = "B1".repeat(32);
    let mut invalid_policy_digest = first_release_readiness(&requested);
    invalid_policy_digest
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .release_policy_sha256 = "b2".repeat(31);
    let mut invalid_attestation_digest = first_release_readiness(&requested);
    invalid_attestation_digest
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .release_attestation_sha256 = "00".repeat(32);
    let mut reused_artifact_digest = first_release_readiness(&requested);
    let manifest_digest = reused_artifact_digest
        .artifact_set
        .as_ref()
        .expect("fixture artifact set")
        .manifest_sha256
        .clone();
    reused_artifact_digest
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .release_policy_sha256 = manifest_digest;
    let mut zero_activation = first_release_readiness(&requested);
    zero_activation
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .activation_height = 0;
    let mut invalid_withdrawal = first_release_readiness(&requested);
    invalid_withdrawal
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .withdrawal_height = 1;
    let mut zero_proof_limit = first_release_readiness(&requested);
    zero_proof_limit
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .max_proof_bytes = 0;
    let mut cross_scale = first_release_readiness(&requested);
    cross_scale
        .artifact_set
        .as_mut()
        .expect("fixture artifact set")
        .asset_scale = 8;
    let mut missing_artifact = first_release_readiness(&requested);
    missing_artifact.artifact_set = None;
    let mut mismatched_window = first_release_readiness(&requested);
    mismatched_window
        .active_recursive_step_eq_verifier
        .as_mut()
        .expect("fixture StepEq verifier")
        .withdrawal_height = Some(79);

    for readiness in [
        invalid_generation,
        invalid_manifest_digest,
        invalid_policy_digest,
        invalid_attestation_digest,
        reused_artifact_digest,
        zero_activation,
        invalid_withdrawal,
        zero_proof_limit,
        cross_scale,
        missing_artifact,
        mismatched_window,
    ] {
        let response = HttpResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_NORITO)
            .body(norito::to_bytes(&readiness).expect("encode readiness"))
            .expect("response");
        let _ = with_mock_http(
            respond_with(&Arc::new(Mutex::new(Vec::new())), response),
            || client_with_base_url(base_url()).get_offline_readiness(&requested),
        )
        .expect_err("malformed or unbound artifact metadata must fail closed");
    }
}

#[test]
fn command_submission_uses_direct_norito_and_signed_idempotency_key() {
    let fixture = CommandFixture { nonce: 7 };
    let operation_bytes = [0x11; 32];
    let operation_id = bytes_to_hex(&operation_bytes);
    for (path, kind) in [
        (torii_uri::OFFLINE_TOP_UP, OfflineOperationKind::TopUp),
        (torii_uri::OFFLINE_REDEEM, OfflineOperationKind::Redeem),
    ] {
        let reference = operation_reference(&operation_id, kind);
        let response = accepted_response(&reference);
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let returned = with_mock_http(respond_with(&snapshots, response), || {
            client_with_base_url(base_url()).submit_offline_operation(
                path,
                &fixture,
                operation_bytes,
                42,
                kind,
            )
        })
        .expect("accepted operation");
        assert_eq!(returned, reference);

        let snapshots = snapshots.lock().expect("snapshots");
        assert_eq!(snapshots.len(), 1);
        let snapshot = &snapshots[0];
        assert_eq!(snapshot.method, HttpMethod::POST);
        assert_eq!(snapshot.url.path(), path);
        assert_eq!(header(snapshot, "content-type"), Some(APPLICATION_NORITO));
        assert_eq!(
            header(snapshot, "idempotency-key"),
            Some(operation_id.as_str())
        );
        assert_single_accept_header(snapshot, ACCEPT_NORITO_PREFERRED);
        assert_eq!(
            snapshot.body,
            norito::to_bytes(&fixture).expect("encode command fixture")
        );
    }
}

#[test]
fn command_submission_rejects_zero_ids_and_forged_response_binding() {
    let fixture = CommandFixture { nonce: 7 };
    let client = client_with_base_url(base_url());
    let zero_error = client
        .submit_offline_operation(
            torii_uri::OFFLINE_TOP_UP,
            &fixture,
            [0; 32],
            42,
            OfflineOperationKind::TopUp,
        )
        .expect_err("zero operation id must fail before transport");
    assert!(zero_error.to_string().contains("must not be zero"));

    let operation_bytes = [0x11; 32];
    let operation_id = bytes_to_hex(&operation_bytes);
    let mut forged = operation_reference(&operation_id, OfflineOperationKind::Redeem);
    forged.submitted_at_ms = 43;
    let response = accepted_response(&forged);
    let error = with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || {
            client_with_base_url(base_url()).submit_offline_operation(
                torii_uri::OFFLINE_TOP_UP,
                &fixture,
                operation_bytes,
                42,
                OfflineOperationKind::TopUp,
            )
        },
    )
    .expect_err("cross-kind forged response must fail closed");
    assert!(error.to_string().contains("kind or initial state"));
}

#[test]
fn operation_status_request_validates_path_id_and_payload_binding() {
    let operation_id = "11".repeat(32);
    let status = OfflineOperationStatus::Pending {
        operation_id: operation_id.clone(),
        kind: OfflineOperationKind::TopUp,
        transaction_hash: "22".repeat(32),
        submitted_at_ms: 42,
    };
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_NORITO)
        .body(norito::to_bytes(&status).expect("encode status"))
        .expect("response");
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    with_mock_http(respond_with(&snapshots, response), || {
        client_with_base_url(base_url()).get_offline_operation_status(&operation_id)
    })
    .expect("operation status");
    let snapshots = snapshots.lock().expect("snapshots");
    assert_eq!(
        snapshots[0].url.path(),
        format!("/v1/offline/operations/{operation_id}")
    );
    assert_single_accept_header(&snapshots[0], ACCEPT_NORITO_PREFERRED);

    let malformed = client_with_base_url(base_url())
        .get_offline_operation_status("../redeem")
        .expect_err("path injection must fail locally");
    assert!(malformed.to_string().contains("64 lowercase hexadecimal"));
}

#[test]
fn applied_operation_status_rejects_zero_finality_fields() {
    let operation_id = "11".repeat(32);
    for (finalized_block_height, server_time_ms, field) in
        [(0, 1, "finalized_block_height"), (1, 0, "server_time_ms")]
    {
        let status = OfflineOperationStatus::Applied {
            operation_id: operation_id.clone(),
            result: OfflineOperationResult::Redeem(
                iroha_torii_shared::offline_api::OfflineRedeemResult {
                    transaction_hash: "22".repeat(32),
                    finalized_block_height,
                    server_time_ms,
                },
            ),
        };
        let error = Client::validate_offline_operation_status(&status, &operation_id)
            .expect_err("zero applied finality field must fail closed");
        assert!(
            error.to_string().contains(field),
            "unexpected error: {error}"
        );
    }
}

#[test]
fn negotiated_decoder_rejects_retired_and_missing_media_types() {
    let readiness = first_release_readiness(&asset_definition_id("xor"));
    let body = norito::json::to_vec(&readiness).expect("encode readiness");
    for content_type in [Some("text/json"), Some("application/octet-stream"), None] {
        let response = mk_response(StatusCode::OK, body.clone(), content_type);
        let error = Client::parse_negotiated_typed_response::<OfflineReadiness>(
            &response,
            StatusCode::OK,
            "offline response",
        )
        .expect_err("unadvertised representation must fail closed");
        assert!(error.to_string().contains("invalid content-type"));
    }
}
