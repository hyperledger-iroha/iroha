use http_body_util::BodyExt as _;
use iroha_core::zk::test_utils::{FixtureEnvelope, halo2_ivm_execution_envelope};
use iroha_data_model::proof::{ProofAttachment, ProofBox};

use super::*;
use crate::test_utils::TestDataDirGuard;

const TEST_SCAN_BUDGET_MARGIN_BYTES: u64 = 1024;

fn configure_test_cfg(allowed_circuits: Vec<String>) {
    let fixture_len = fixture_attachment_bytes().len() as u64;
    let max_scan_bytes = fixture_len.saturating_add(TEST_SCAN_BUDGET_MARGIN_BYTES);
    let _ = super::configure(
        true,
        1,
        7 * 24 * 60 * 60,
        2,
        max_scan_bytes,
        5_000,
        iroha_config::parameters::defaults::torii::zk_prover_keys_dir(),
        iroha_config::parameters::defaults::torii::zk_prover_allowed_backends(),
        allowed_circuits,
        Some(fixture_state()),
        MaybeTelemetry::disabled(),
    );
    super::TEST_PROCESSING_DELAY_MS.store(0, AtomicOrdering::SeqCst);
    super::TEST_SNAPSHOT_LOAD_DELAY_MS.store(0, AtomicOrdering::SeqCst);
    super::MAX_INFLIGHT_OBSERVED.store(0, AtomicOrdering::SeqCst);
}

fn init_test_cfg() {
    configure_test_cfg(iroha_config::parameters::defaults::torii::zk_prover_allowed_circuits());
}

struct SnapshotLoadDelayReset;

impl Drop for SnapshotLoadDelayReset {
    fn drop(&mut self) {
        super::TEST_SNAPSHOT_LOAD_DELAY_MS.store(0, AtomicOrdering::SeqCst);
        super::TEST_MAX_SCAN_MILLIS_OVERRIDE.store(0, AtomicOrdering::SeqCst);
    }
}

fn attachment_body_id(body: &[u8]) -> String {
    hex::encode::<[u8; 32]>(Hash::new(body).into())
}

fn fixture_attachment_provenance(
    body: &[u8],
    content_type: &str,
) -> super::super::zk_attachments::AttachmentProvenance {
    super::super::zk_attachments::AttachmentProvenance {
        declared_type: Some(content_type.to_owned()),
        sniffed_type: content_type.to_owned(),
        hashes: super::super::zk_attachments::AttachmentHashes {
            blake2b_256: attachment_body_id(body),
            sha256: hex::encode(Sha256::digest(body)),
        },
        sanitizer: super::super::zk_attachments::AttachmentSanitizerVerdict {
            verdict: "accepted".to_owned(),
            expanded_bytes: body.len() as u64,
            archive_depth: 0,
            sandboxed: false,
        },
    }
}

fn corrupt_report_summary(id: &str) {
    fs::create_dir_all(report_index_dir()).expect("create report summary directory");
    fs::write(report_summary_path_from_sanitized(id), "{not json")
        .expect("write malformed report summary");
}

fn init_report_test() -> TestDataDirGuard {
    init_test_cfg();
    TestDataDirGuard::new()
}

async fn ok_response_text(response: axum::response::Response) -> String {
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    std::str::from_utf8(&bytes).expect("utf8").to_owned()
}

async fn ok_response_value(response: axum::response::Response) -> norito::json::Value {
    norito::json::from_json(&ok_response_text(response).await).expect("json")
}

async fn ok_response_ids(response: axum::response::Response) -> Vec<String> {
    norito::json::from_json(&ok_response_text(response).await).expect("json")
}

async fn ok_response_reports(response: axum::response::Response) -> Vec<norito::json::Value> {
    norito::json::from_json(&ok_response_text(response).await).expect("json")
}

async fn request_report_count(query: ProverListQuery) -> norito::json::Value {
    let response = super::handle_count_reports(NoritoQuery(query))
        .await
        .into_response();
    ok_response_value(response).await
}

async fn report_list_response(query: ProverListQuery) -> axum::response::Response {
    super::handle_list_reports(NoritoQuery(query))
        .await
        .into_response()
}

async fn request_report_ids(query: ProverListQuery) -> Vec<String> {
    ok_response_ids(report_list_response(query).await).await
}

async fn request_report_values(query: ProverListQuery) -> Vec<norito::json::Value> {
    ok_response_reports(report_list_response(query).await).await
}

async fn request_report_messages(query: ProverListQuery) -> norito::json::Value {
    ok_response_value(report_list_response(query).await).await
}

async fn request_delete_reports(query: ProverListQuery) -> norito::json::Value {
    let response = super::handle_delete_reports(NoritoQuery(query))
        .await
        .into_response();
    ok_response_value(response).await
}

#[test]
fn prover_backend_allowlist_rejects_trusted_setup_labels() {
    let broad_halo2 = ["halo2/".to_owned()];
    for backend in [
        "groth16/bn254",
        "kzg",
        "KZG",
        " kzg ",
        "kzg/ceremony-v1",
        "KZG/ceremony-v1",
        "bn254",
        "BN254",
        "\tBN254\n",
        "bn256",
        "bls12_381",
        "halo2/bn254",
        "halo2/kzg",
        "halo2/ipa:kzg",
        "halo2/ipa:KZG",
        "halo2/ipa: KZG",
    ] {
        assert!(
            !backend_allowed(backend, &broad_halo2),
            "trusted-setup backend {backend} must not pass broad prover allowlists"
        );
    }
    assert!(backend_allowed("halo2/ipa", &broad_halo2));
}

#[test]
fn prover_backend_allowlist_rejects_developer_only_labels() {
    for backend in [
        "debug",
        "Debug",
        "debug-proof",
        "Debug-Proof",
        "debug/ok",
        "halo2/debug",
        "halo2/ipa:debug-proof",
        "halo2/ipa:DEBUG-Proof",
        "stark/fri/debug",
        "stark/fri/Debug",
        "mock",
        "Mock",
        "mock-proof",
        "Mock-Proof",
        "halo2/mock",
        "halo2/ipa:mock-proof",
        "halo2/ipa:Mock-Proof",
        "miden-stark:dev-fixture",
        "zk-trace/mock-proof",
    ] {
        assert!(
            !backend_allowed(backend, &[]),
            "developer-only backend {backend} must not pass even an empty prover allowlist"
        );
    }
    assert!(backend_allowed("halo2/ipa", &[]));
}

#[test]
fn prover_backend_allowlist_rejects_protocol_claimed_and_unregistered_stark_labels() {
    let broad_backends = [
        "halo2/ipa".to_owned(),
        "halo2/pasta".to_owned(),
        "stark/fri".to_owned(),
    ];
    for backend in [
        "halo2/ipa/orchard",
        "halo2-ipa-orchard",
        "groth16/bls12-377",
        "stark/fri/miden",
        "stark/fri/pq-masp-stark-fri",
        "halo2/ipa:release-ready",
        "halo2/ipa:certified-mainnet",
        "halo2/ipa/orchard:production-ready",
        "orchard:mainnet-ready",
        "penumbra-masp:external-security-review",
        "jindo-lattice-pcs-zk:release-ready",
        "sis-hints-anoncred-pq-v0",
        "sis-with-hints",
        "sis-with-hints:s-e-c-u-r-i-t-y-a-u-d-i-t-e-d",
        "stark/fri/boi-audited",
        "stark/fri/external-security-review",
        "stark/fri/latest",
        "stark/fri/random-profile",
        "stark/fri/sha512-goldilocks",
        "stark/fri/poseidon2-goldilocks/extra",
        "stark/fri-v2",
        "halo2/unknown-native-v1",
        "halo2/ipa:tiny-add-public",
        "halo2/pasta/tiny-add",
        "halo2/pasta/ivm-execution-v2",
        "halo2/pasta/unknown-native-v1",
    ] {
        assert!(
            !backend_allowed(backend, &[]),
            "unsafe backend {backend} must not pass an empty prover allowlist"
        );
        assert!(
            !backend_allowed(backend, &broad_backends),
            "unsafe backend {backend} must not pass broad prover allowlists"
        );
    }

    for backend in [
        "halo2/ipa",
        "halo2/ipa:ivm-execution-v1",
        "halo2/pasta/ivm-execution-v1",
        "stark/fri",
        "stark/fri/sha256-goldilocks",
        "stark/fri/poseidon2-goldilocks",
        "stark/fri/sha256_goldilocks.v1",
    ] {
        assert!(
            backend_allowed(backend, &[]),
            "registry backend {backend} should pass an empty prover allowlist"
        );
        assert!(
            backend_allowed(backend, &broad_backends),
            "registry backend {backend} should pass matching broad prover allowlists"
        );
    }
}

fn fixture_envelope() -> FixtureEnvelope {
    static FIXTURE: OnceLock<FixtureEnvelope> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            halo2_ivm_execution_envelope(
                Hash::new(b"torii-prover-fixture/code"),
                Hash::new(b"torii-prover-fixture/overlay"),
                Hash::new(b"torii-prover-fixture/events"),
                Hash::new(b"torii-prover-fixture/gas-policy"),
            )
        })
        .clone()
}

fn fixture_attachment() -> ProofAttachment {
    let fixture = fixture_envelope();
    let vk = fixture.vk_box("halo2/ipa").expect("fixture vk bytes");
    let vk_commitment = hash_vk(&vk);
    let proof = fixture.proof_box("halo2/ipa");
    let vk_id = VerifyingKeyId::new("halo2/ipa", iroha_core::zk::IVM_EXECUTION_V1_CIRCUIT_ID);
    let mut attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof, vk_id);
    attachment.vk_commitment = Some(vk_commitment);
    attachment
}

fn fixture_attachment_bytes() -> Vec<u8> {
    norito::encode_canonical(&fixture_attachment()).expect("canonical proof attachment bytes")
}

#[test]
fn json_attachment_ingress_rejects_legacy_array_surface() {
    let attachment = fixture_attachment();
    let single_json =
        norito::json::to_json(&attachment).expect("serialize single proof attachment");
    assert_eq!(
        decode_proof_attachments("application/json", single_json.as_bytes())
            .expect("single proof attachment object must remain accepted"),
        vec![attachment]
    );

    let array_json = format!("[{single_json}]");
    let error = decode_proof_attachments("application/json", array_json.as_bytes())
        .expect_err("legacy JSON proof-attachment arrays must be rejected");
    assert!(
        error.contains("canonical list") && error.contains("single"),
        "unexpected JSON array rejection: {error}"
    );
    assert!(
        !error.contains("vec:"),
        "legacy Vec decoder leaked into the accepted JSON surface: {error}"
    );
}

#[test]
fn attachment_ingress_uses_exact_media_types_and_canonical_norito() {
    let attachment = fixture_attachment();
    let canonical =
        norito::encode_canonical(&attachment).expect("canonical proof attachment bytes");

    for content_type in ["application/x-norito", " Application/X-Norito\t"] {
        assert_eq!(
            decode_proof_attachments(content_type, &canonical)
                .expect("canonical Norito attachment must decode"),
            vec![attachment.clone()],
            "content type {content_type}"
        );
    }

    for content_type in [
        "",
        "application/octet-stream",
        "text/application/x-norito",
        "application/x-norito-suffix",
        "application/x-norito; charset=binary",
        "application/json, application/x-norito",
        "application/json;",
        "application/json; charset=utf-16",
        "application/json; charset=utf-8; charset=utf-8",
        "application/json; q=1, text/plain",
        "text/plain",
    ] {
        let error = decode_proof_attachments(content_type, &canonical)
            .expect_err("ambiguous or unsupported media type must fail closed");
        assert!(
            error.contains("unsupported proof attachment content type"),
            "unexpected {content_type} rejection: {error}"
        );
    }

    let mut noncanonical = canonical.clone();
    let last = noncanonical
        .last_mut()
        .expect("canonical attachment frame is non-empty");
    *last ^= 1;
    let error = decode_proof_attachments("application/x-norito", &noncanonical)
        .expect_err("mutated canonical frame must fail closed");
    assert!(
        error.contains("norito decode error"),
        "unexpected error: {error}"
    );

    let list = ProofAttachmentList::try_from(vec![attachment.clone(), attachment.clone()])
        .expect("two attachments are a valid bounded proof list");
    let list_frame =
        norito::encode_canonical(&list).expect("canonical proof attachment list bytes");
    assert_eq!(
        decode_proof_attachments("application/x-norito", &list_frame)
            .expect("canonical binary list must decode"),
        vec![attachment.clone(), attachment.clone()]
    );
    let list_json = norito::json::to_json(&list).expect("canonical list JSON");
    assert_eq!(
        decode_proof_attachments("application/json; charset=UTF-8", list_json.as_bytes())
            .expect("canonical base64 JSON list must decode"),
        vec![attachment.clone(), attachment]
    );

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate_single = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::core::to_bytes(&fixture_attachment())
            .expect("valid alternate-layout single attachment")
    };
    assert_ne!(alternate_single, canonical);
    norito::decode_from_bytes::<ProofAttachment>(&alternate_single)
        .expect("permissive decoder establishes alternate frame validity");
    let error = decode_proof_attachments("application/x-norito", &alternate_single)
        .expect_err("alternate-layout single attachment must be rejected");
    assert!(
        error.contains("norito decode error"),
        "unexpected error: {error}"
    );

    let alternate_list = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::core::to_bytes(&list).expect("valid alternate-layout attachment list")
    };
    assert_ne!(alternate_list, list_frame);
    norito::decode_from_bytes::<ProofAttachmentList>(&alternate_list)
        .expect("permissive decoder establishes alternate list validity");
    let error = decode_proof_attachments("application/x-norito", &alternate_list)
        .expect_err("alternate-layout attachment list must be rejected");
    assert!(
        error.contains("norito decode error"),
        "unexpected error: {error}"
    );

    for (label, compressed) in [
        ("single", {
            let mut bytes = Vec::new();
            norito::serialize_into(&mut bytes, &fixture_attachment(), norito::Compression::Zstd)
                .expect("compress single attachment");
            bytes
        }),
        ("list", {
            let mut bytes = Vec::new();
            norito::serialize_into(&mut bytes, &list, norito::Compression::Zstd)
                .expect("compress attachment list");
            bytes
        }),
    ] {
        let error = decode_proof_attachments("application/x-norito", &compressed)
            .expect_err("compressed Norito must be rejected as non-canonical");
        assert!(
            error.contains("norito decode error"),
            "unexpected compressed-{label} rejection: {error}"
        );
    }

    let oversized = vec![0_u8; PROOF_ATTACHMENT_BODY_MAX_BYTES_V1 as usize + 1];
    let error = decode_proof_attachments("application/x-norito", &oversized)
        .expect_err("oversized proof body must fail before decoding");
    assert!(
        error.contains("first-release limit"),
        "unexpected oversized-body rejection: {error}"
    );
}

fn fixture_state() -> Arc<CoreState> {
    let fixture = fixture_envelope();
    let vk = fixture.vk_box("halo2/ipa").expect("fixture vk bytes");
    let vk_id = VerifyingKeyId::new("halo2/ipa", iroha_core::zk::IVM_EXECUTION_V1_CIRCUIT_ID);
    let vk_commitment = hash_vk(&vk);
    let mut record = iroha_data_model::proof::VerifyingKeyRecord::new_with_owner(
        1,
        iroha_core::zk::IVM_EXECUTION_V1_CIRCUIT_ID,
        None,
        "test",
        iroha_data_model::zk::BackendTag::Halo2IpaPasta,
        "pasta",
        iroha_core::zk::ivm_execution_public_inputs_schema_hash(),
        vk_commitment,
    );
    record.vk_len = u32::try_from(vk.bytes.len()).expect("fixture vk length fits");
    record.max_proof_bytes = 1024 * 1024;
    record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    record.key = Some(vk);

    let mut world = iroha_core::state::World::new();
    world
        .verifying_keys_mut_for_testing()
        .insert(vk_id.clone(), record);
    world.verifying_keys_by_circuit_mut_for_testing().insert(
        (iroha_core::zk::IVM_EXECUTION_V1_CIRCUIT_ID.into(), 1),
        vk_id,
    );
    let mut state = iroha_core::state::State::new_for_testing(
        world,
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    let mut zk = state.zk_snapshot();
    zk.halo2.enabled = true;
    state
        .set_zk(zk)
        .expect("empty SCCP outbox accepts prover test configuration");
    Arc::new(state)
}

#[test]
fn prover_worker_does_not_classify_profileless_stark_prefix_as_stark() {
    let ctx = ProverContext {
        keys_dir: PathBuf::new(),
        allowed_backends: Vec::new(),
        allowed_circuits: Vec::new(),
        state: Some(fixture_state()),
    };
    let attachment = ProofAttachment::new_ref(
        "stark/fri/".to_owned(),
        ProofBox::new("stark/fri/".to_owned(), vec![0x42]),
        VerifyingKeyId::new("stark/fri/", "profileless"),
    );

    let report = process_proof_attachment(&ctx, &attachment);
    let error = report
        .error
        .expect("profile-less STARK/Fri prefix must reject");
    assert!(
        !error.contains("stark verification is disabled"),
        "profile-less STARK/Fri prefix must not be classified as a STARK backend"
    );
    assert!(error.contains("backend `stark/fri/` not allowed"));
    assert!(
        !error.contains("verifying key not found"),
        "profile-less STARK/Fri prefix must stop before registry lookup: {error}"
    );
    assert!(report.circuit_id.is_none());
}

#[test]
fn prover_worker_rejects_trusted_setup_backend_before_registry_lookup() {
    let ctx = ProverContext {
        keys_dir: PathBuf::new(),
        allowed_backends: vec!["halo2/".to_owned()],
        allowed_circuits: Vec::new(),
        state: Some(fixture_state()),
    };
    for backend in ["halo2/kzg", "halo2/ipa:KZG", "halo2/ipa: KZG"] {
        let attachment = ProofAttachment::new_ref(
            backend.to_owned(),
            ProofBox::new(backend.to_owned(), vec![0x42]),
            VerifyingKeyId::new(backend, "trusted-setup"),
        );

        let report = process_proof_attachment(&ctx, &attachment);
        let error = report
            .error
            .expect("trusted-setup backend must reject before verification");
        assert!(error.contains("trusted-setup backend"), "case {backend}");
        assert!(
            !error.contains("verifying key not found"),
            "trusted-setup backend must stop before registry lookup: {error}"
        );
        assert!(report.circuit_id.is_none(), "case {backend}");
    }
}

#[test]
fn prover_worker_rejects_developer_only_backend_before_registry_lookup() {
    let ctx = ProverContext {
        keys_dir: PathBuf::new(),
        allowed_backends: Vec::new(),
        allowed_circuits: Vec::new(),
        state: Some(fixture_state()),
    };
    for backend in ["debug/ok", "halo2/ipa:Mock-Proof"] {
        let attachment = ProofAttachment::new_ref(
            backend.to_owned(),
            ProofBox::new(backend.to_owned(), vec![0x42]),
            VerifyingKeyId::new(backend, "developer-only"),
        );

        let report = process_proof_attachment(&ctx, &attachment);
        let error = report
            .error
            .expect("developer-only backend must reject before verification");
        assert!(error.contains("developer-only backend"), "case {backend}");
        assert!(
            !error.contains("verifying key not found"),
            "developer-only backend must stop before registry lookup: {error}"
        );
        assert!(report.circuit_id.is_none(), "case {backend}");
    }
}

#[test]
fn prover_worker_rejects_attachment_backend_mismatch_before_registry_lookup() {
    let ctx = ProverContext {
        keys_dir: PathBuf::new(),
        allowed_backends: Vec::new(),
        allowed_circuits: Vec::new(),
        state: Some(fixture_state()),
    };
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".to_owned(),
        ProofBox::new("stark/fri".to_owned(), vec![0x42]),
        VerifyingKeyId::new("halo2/ipa", "tiny-add"),
    );

    let report = process_proof_attachment(&ctx, &attachment);
    let error = report
        .error
        .expect("backend mismatch must reject before registry lookup");
    assert!(error.contains("proof backend does not match attachment backend"));
    assert!(
        !error.contains("verifying key not found"),
        "backend mismatch must stop before registry lookup: {error}"
    );
    assert!(report.circuit_id.is_none());
}

#[test]
fn prover_worker_still_reports_missing_registry_for_supported_backend() {
    let ctx = ProverContext {
        keys_dir: PathBuf::new(),
        allowed_backends: Vec::new(),
        allowed_circuits: Vec::new(),
        state: Some(fixture_state()),
    };
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".to_owned(),
        ProofBox::new("halo2/ipa".to_owned(), vec![0x42]),
        VerifyingKeyId::new("halo2/ipa", "missing-vk"),
    );

    let report = process_proof_attachment(&ctx, &attachment);
    let error = report
        .error
        .expect("supported missing verifier must report registry miss");
    assert!(error.contains("verifying key not found"));
    assert!(report.circuit_id.is_none());
}

fn anon_tenant_key() -> String {
    super::super::zk_attachments::AttachmentTenant::anonymous()
        .as_str()
        .to_string()
}

fn ensure_tenant_dir(tenant_key: &str) {
    fs::create_dir_all(attachments_root_dir().join(tenant_key)).expect("attachments tenant dir");
}

fn sample_report(
    id: String,
    ok: bool,
    error: Option<&str>,
    content_type: &str,
    processed_ms: u64,
) -> ProverReport {
    ProverReport {
        id,
        ok,
        error: error.map(str::to_owned),
        content_type: content_type.to_owned(),
        size: 64,
        created_ms: processed_ms.saturating_sub(1),
        processed_ms,
        latency_ms: 1,
        zk1_tags: None,
        backend: None,
        vk_ref: None,
        proof_hash: None,
        circuit_id: None,
        proofs: Vec::new(),
    }
}

fn save_ok_and_failed_reports(ok_id: &str, failed_id: &str) -> (ProverReport, ProverReport) {
    let ok = sample_report(ok_id.repeat(32), true, None, "application/json", now_ms());
    let failed = sample_report(
        failed_id.repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        ok.processed_ms.saturating_add(1),
    );
    save_report(&ok).expect("save ok report");
    save_report(&failed).expect("save failed report");
    (ok, failed)
}

fn save_filtered_report_triplet(
    ids: [&str; 3],
    target_has_ipak: bool,
) -> (ProverReport, ProverReport, ProverReport) {
    let mut target = sample_report(
        ids[0].repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1+json",
        now_ms(),
    );
    target.zk1_tags = Some(if target_has_ipak {
        vec!["PROF".to_string(), "IPAK".to_string()]
    } else {
        vec!["PROF".to_string()]
    });
    let mut wrong_tag = sample_report(
        ids[1].repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1+json",
        target.processed_ms.saturating_add(1),
    );
    wrong_tag.zk1_tags = Some(vec!["IPAK".to_string()]);
    let mut wrong_time = sample_report(
        ids[2].repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1+json",
        target.processed_ms.saturating_add(10),
    );
    wrong_time.zk1_tags = Some(vec!["PROF".to_string()]);
    save_report(&target).expect("save target report");
    save_report(&wrong_tag).expect("save wrong-tag report");
    save_report(&wrong_time).expect("save wrong-time report");
    (target, wrong_tag, wrong_time)
}

fn assert_only_report_summary(expected_id: &str) {
    let summaries = load_report_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, expected_id);
}

#[tokio::test(flavor = "current_thread")]
async fn get_report_rejects_invalid_id() {
    let response = axum::response::IntoResponse::into_response(
        super::handle_get_report(axum::extract::Path("../bad".to_string())).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_rejects_invalid_id() {
    let response = super::handle_list_reports(NoritoQuery(ProverListQuery {
        id: Some("../bad".to_string()),
        ..Default::default()
    }))
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_rejects_invalid_id() {
    let response = super::handle_count_reports(NoritoQuery(ProverListQuery {
        id: Some("../bad".to_string()),
        ..Default::default()
    }))
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_rejects_invalid_id() {
    let response = super::handle_delete_reports(NoritoQuery(ProverListQuery {
        id: Some("../bad".to_string()),
        ..Default::default()
    }))
    .await
    .into_response();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "current_thread")]
async fn get_report_returns_not_found_for_missing_report() {
    let _env = init_report_test();

    let response = axum::response::IntoResponse::into_response(
        super::handle_get_report(axum::extract::Path("fd".repeat(32))).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "current_thread")]
async fn get_report_returns_saved_report_payload() {
    let _env = init_report_test();

    let report = sample_report(
        "0f".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        now_ms(),
    );
    save_report(&report).expect("save report");

    let response = axum::response::IntoResponse::into_response(
        super::handle_get_report(axum::extract::Path(report.id.to_ascii_uppercase())).await,
    );
    let loaded: ProverReport =
        norito::json::from_json(&ok_response_text(response).await).expect("json");
    assert_eq!(loaded.id, report.id);
    assert!(!loaded.ok);
    assert_eq!(loaded.error.as_deref(), Some("verification failed"));
    assert_eq!(loaded.content_type, "application/x-zk1");
}

#[tokio::test(flavor = "current_thread")]
async fn delete_report_rejects_invalid_id() {
    let response = axum::response::IntoResponse::into_response(
        super::handle_delete_report(axum::extract::Path("../bad".to_string())).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "current_thread")]
async fn delete_report_returns_not_found_for_missing_report() {
    let _env = init_report_test();

    let response = axum::response::IntoResponse::into_response(
        super::handle_delete_report(axum::extract::Path("fe".repeat(32))).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "current_thread")]
async fn delete_report_removes_existing_report_and_index() {
    let _env = init_report_test();

    let report = sample_report("1f".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let response = axum::response::IntoResponse::into_response(
        super::handle_delete_report(axum::extract::Path(report.id.to_ascii_uppercase())).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
    assert!(
        load_report(&report.id).is_none(),
        "report should be deleted"
    );
    assert!(
        load_report_summaries()
            .iter()
            .all(|summary| summary.id != report.id),
        "deleted report should be removed from the index"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_report_rebuilds_malformed_index_and_preserves_other_reports() {
    let _env = init_report_test();

    let first = sample_report("2f".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "3f".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        first.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");
    corrupt_report_summary(&first.id);

    let response = axum::response::IntoResponse::into_response(
        super::handle_delete_report(axum::extract::Path(first.id.clone())).await,
    );
    assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
    assert!(
        load_report(&first.id).is_none(),
        "deleted report should be gone"
    );
    assert!(
        load_report(&second.id).is_some(),
        "other report should remain"
    );

    assert_only_report_summary(&second.id);
}

#[test]
fn report_index_tracks_save_and_delete() {
    let _env = init_report_test();
    let id = "f00df00d".repeat(8);
    let report = ProverReport {
        id: id.clone(),
        ok: true,
        error: None,
        content_type: "application/x-norito".to_string(),
        size: 128,
        created_ms: now_ms(),
        processed_ms: now_ms(),
        latency_ms: 0,
        zk1_tags: Some(vec!["PROF".to_string()]),
        backend: Some("halo2/ipa".to_string()),
        vk_ref: None,
        proof_hash: None,
        circuit_id: None,
        proofs: Vec::new(),
    };
    save_report(&report).expect("save report");
    let summaries = load_report_summaries();
    assert!(
        summaries.iter().any(|summary| summary.id == id),
        "saved report should appear in index"
    );

    delete_report_files(&id);
    let summaries = load_report_summaries();
    assert!(
        summaries.iter().all(|summary| summary.id != id),
        "deleted report should be removed from index"
    );
}

#[test]
fn report_summary_upserts_touch_only_the_matching_shard() {
    let _env = init_report_test();

    let first = sample_report("a1".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "a2".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        first.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    let first_path = report_summary_path_from_sanitized(&first.id);
    let first_bytes = fs::read(&first_path).expect("read first summary shard");

    save_report(&second).expect("save second report");

    assert_eq!(
        fs::read(&first_path).expect("read unchanged first summary shard"),
        first_bytes,
        "saving another report must not rewrite existing summary shards"
    );
    assert!(report_summary_path_from_sanitized(&second.id).is_file());
    assert!(
        !prover_dir().join("reports_index.json").exists(),
        "the quadratic monolithic report index must not be recreated"
    );
}

#[test]
fn report_summary_bounds_untrusted_variable_length_fields() {
    let mut report = sample_report("a3".repeat(32), false, None, "application/json", now_ms());
    report.error = Some("é".repeat(REPORT_SUMMARY_ERROR_MAX_BYTES));
    report.content_type = "x".repeat(REPORT_SUMMARY_CONTENT_TYPE_MAX_BYTES + 1);
    report.zk1_tags = Some(
        (0..(ZK1_MAX_TLV_COUNT + 1))
            .map(|index| format!("{index:04}-{}", "x".repeat(REPORT_SUMMARY_TAG_MAX_BYTES)))
            .collect(),
    );

    let summary = report_summary_from_report(&report);
    assert!(
        summary.error.as_deref().expect("bounded error").len() <= REPORT_SUMMARY_ERROR_MAX_BYTES
    );
    assert!(summary.content_type.len() <= REPORT_SUMMARY_CONTENT_TYPE_MAX_BYTES);
    let tags = summary.zk1_tags.as_ref().expect("bounded tags");
    assert_eq!(tags.len(), ZK1_MAX_TLV_COUNT);
    assert!(
        tags.iter()
            .all(|tag| tag.len() <= REPORT_SUMMARY_TAG_MAX_BYTES)
    );
    let encoded = norito::json::to_json(&summary).expect("encode bounded summary");
    assert!(encoded.len() as u64 <= REPORT_SUMMARY_FILE_MAX_BYTES);
}

#[test]
fn delete_report_files_prunes_stale_index_entry_when_file_is_missing() {
    let _env = init_report_test();

    let id = "f1".repeat(32);
    persist_report_summaries_locked(&[ProverReportSummary {
        id: id.clone(),
        ok: true,
        error: None,
        content_type: "application/json".to_string(),
        processed_ms: now_ms(),
        zk1_tags: None,
    }])
    .expect("persist stale index");

    delete_report_files(&id);

    let persisted = read_report_summaries_locked().expect("read report index");
    assert!(persisted.is_empty(), "stale summary should be removed");
}

#[test]
fn delete_report_files_ignores_invalid_id_and_preserves_existing_reports() {
    let _env = init_report_test();

    let report = sample_report("f2".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    delete_report_files("../bad");

    assert!(
        load_report(&report.id).is_some(),
        "invalid delete should not remove valid reports"
    );
    assert_only_report_summary(&report.id);
}

#[test]
fn remove_report_summary_ignores_invalid_and_missing_ids() {
    let _env = init_report_test();

    let report = sample_report("f3".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    remove_report_summary("../bad");
    remove_report_summary(&"f4".repeat(32));

    assert_only_report_summary(&report.id);
}

#[test]
fn load_report_rejects_oversized_report_file() {
    let _env = init_report_test();
    ensure_dirs();
    let id = "ab".repeat(32);
    let path = report_path_from_sanitized(&id);
    std::fs::write(&path, vec![b'x'; (REPORT_FILE_MAX_BYTES as usize) + 1])
        .expect("write oversized report");
    assert!(
        load_report(&id).is_none(),
        "oversized report must be rejected"
    );
}

#[test]
fn load_report_rejects_non_utf8_report_file() {
    let _env = init_report_test();
    ensure_dirs();

    let id = "ac".repeat(32);
    fs::write(report_path_from_sanitized(&id), [0xff, 0xfe, 0xfd]).expect("write report");
    assert!(
        load_report(&id).is_none(),
        "non-utf8 report payload must be rejected"
    );
}

#[test]
fn load_report_rejects_malformed_report_json() {
    let _env = init_report_test();
    ensure_dirs();

    let id = "ad".repeat(32);
    fs::write(report_path_from_sanitized(&id), "{not json").expect("write report");
    assert!(
        load_report(&id).is_none(),
        "malformed report json must be rejected"
    );
}

#[test]
fn load_report_returns_none_for_invalid_id() {
    assert!(load_report("../bad").is_none());
}

#[test]
fn normalize_report_summaries_drops_invalid_ids_and_keeps_last_duplicate() {
    let dup_id = "cd".repeat(32);
    let normalized = normalize_report_summaries(vec![
        ProverReportSummary {
            id: "bad".to_string(),
            ok: false,
            error: Some("invalid".to_string()),
            content_type: "application/json".to_string(),
            processed_ms: 1,
            zk1_tags: None,
        },
        ProverReportSummary {
            id: dup_id.to_ascii_uppercase(),
            ok: true,
            error: None,
            content_type: "application/json".to_string(),
            processed_ms: 2,
            zk1_tags: None,
        },
        ProverReportSummary {
            id: dup_id.clone(),
            ok: false,
            error: Some("latest".to_string()),
            content_type: "application/x-zk1".to_string(),
            processed_ms: 3,
            zk1_tags: Some(vec!["PROF".to_string()]),
        },
    ]);

    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized[0].id, dup_id);
    assert!(!normalized[0].ok);
    assert_eq!(normalized[0].error.as_deref(), Some("latest"));
    assert_eq!(normalized[0].content_type, "application/x-zk1");
    assert_eq!(
        normalized[0].zk1_tags.as_deref(),
        Some(&["PROF".to_string()][..])
    );
}

#[test]
fn load_report_summaries_rebuilds_when_report_summary_is_malformed() {
    let _env = init_report_test();

    let report = sample_report("bb".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");
    corrupt_report_summary(&report.id);

    assert_only_report_summary(&report.id);

    let persisted = read_report_summaries_locked().expect("rebuilt index");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, report.id);
}

#[test]
fn load_report_summaries_rebuilds_empty_index_when_no_reports_exist() {
    let _env = init_report_test();

    let summaries = load_report_summaries();
    assert!(summaries.is_empty());

    let persisted = read_report_summaries_locked().expect("persisted empty index");
    assert!(persisted.is_empty());
}

#[test]
fn load_report_summaries_prunes_missing_report_files_from_index() {
    let _env = init_report_test();

    let keep_id = "33".repeat(32);
    let missing_id = "44".repeat(32);
    let keep = sample_report(keep_id.clone(), true, None, "application/json", now_ms());
    save_report(&keep).expect("save kept report");

    persist_report_summaries_locked(&[
        report_summary_from_report(&keep),
        ProverReportSummary {
            id: missing_id,
            ok: false,
            error: Some("missing".to_string()),
            content_type: "application/x-zk1".to_string(),
            processed_ms: keep.processed_ms.saturating_add(1),
            zk1_tags: Some(vec!["PROF".to_string()]),
        },
    ])
    .expect("persist stale index");

    assert_only_report_summary(&keep_id);

    let persisted = read_report_summaries_locked().expect("read cleaned index");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, keep_id);
}

#[test]
fn load_report_summaries_normalizes_valid_index_entries_and_deduplicates_ids() {
    let _env = init_report_test();

    let id = "45".repeat(32);
    let report = sample_report(id.clone(), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    persist_report_summaries_locked(&[
        ProverReportSummary {
            id: "bad".to_string(),
            ok: false,
            error: Some("invalid".to_string()),
            content_type: "application/x-zk1".to_string(),
            processed_ms: report.processed_ms.saturating_sub(1),
            zk1_tags: Some(vec!["BAD".to_string()]),
        },
        ProverReportSummary {
            id: id.to_ascii_uppercase(),
            ok: true,
            error: None,
            content_type: "application/json".to_string(),
            processed_ms: report.processed_ms,
            zk1_tags: None,
        },
        ProverReportSummary {
            id: id.clone(),
            ok: false,
            error: Some("latest".to_string()),
            content_type: "application/x-zk1".to_string(),
            processed_ms: report.processed_ms.saturating_add(1),
            zk1_tags: Some(vec!["PROF".to_string()]),
        },
    ])
    .expect("persist duplicated report index");

    assert_only_report_summary(&id);
    let summaries = load_report_summaries();
    assert!(!summaries[0].ok);
    assert_eq!(summaries[0].error.as_deref(), Some("latest"));
    assert_eq!(summaries[0].content_type, "application/x-zk1");
    assert_eq!(
        summaries[0].zk1_tags.as_deref(),
        Some(&["PROF".to_string()][..])
    );

    let persisted = read_report_summaries_locked().expect("read normalized index");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, id);
}

#[test]
fn save_report_recovers_when_existing_summary_is_malformed() {
    let _env = init_report_test();

    let first = sample_report("d1".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "d2".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        first.processed_ms.saturating_add(1),
    );

    save_report(&first).expect("save first report");
    corrupt_report_summary(&first.id);
    save_report(&second).expect("save second report");

    let summaries = load_report_summaries();
    assert_eq!(summaries.len(), 2);
    assert!(summaries.iter().any(|summary| summary.id == first.id));
    assert!(summaries.iter().any(|summary| summary.id == second.id));
}

#[test]
fn load_report_normalizes_persisted_uppercase_id() {
    let _env = init_report_test();
    ensure_dirs();

    let id = "ef".repeat(32);
    let persisted = sample_report(
        id.to_ascii_uppercase(),
        true,
        None,
        "application/json",
        now_ms(),
    );
    fs::write(
        report_path_from_sanitized(&id),
        norito::json::to_json_pretty(&persisted).expect("report json"),
    )
    .expect("write report");

    let loaded = load_report(&id.to_ascii_uppercase()).expect("load report");
    assert_eq!(loaded.id, id);
}

#[test]
fn save_report_rejects_invalid_id() {
    let _env = init_report_test();

    let err = save_report(&sample_report(
        "bad".to_string(),
        true,
        None,
        "application/json",
        now_ms(),
    ))
    .expect_err("invalid report id should be rejected");
    assert_eq!(err.kind(), IoErrorKind::InvalidInput);
}

#[test]
fn save_report_updates_existing_summary_without_duplicates() {
    let _env = init_report_test();

    let id = "ca".repeat(32);
    let first = sample_report(id.clone(), true, None, "application/json", now_ms());
    let mut updated = sample_report(
        id.clone(),
        false,
        Some("verification failed"),
        "application/x-zk1",
        first.processed_ms.saturating_add(10),
    );
    updated.zk1_tags = Some(vec!["PROF".to_string()]);

    save_report(&first).expect("save initial report");
    save_report(&updated).expect("save updated report");

    assert_only_report_summary(&id);
    let summaries = load_report_summaries();
    assert!(!summaries[0].ok);
    assert_eq!(summaries[0].error.as_deref(), Some("verification failed"));
    assert_eq!(summaries[0].content_type, "application/x-zk1");
    assert_eq!(summaries[0].processed_ms, updated.processed_ms);
    assert_eq!(
        summaries[0].zk1_tags.as_deref(),
        Some(&["PROF".to_string()][..])
    );

    let loaded = load_report(&id).expect("load updated report");
    assert!(!loaded.ok);
    assert_eq!(loaded.error.as_deref(), Some("verification failed"));
    assert_eq!(loaded.processed_ms, updated.processed_ms);
    assert_eq!(loaded.zk1_tags.as_deref(), Some(&["PROF".to_string()][..]));
}

#[test]
fn list_report_ids_ignores_invalid_entries_and_normalizes_case() {
    let _env = init_report_test();
    ensure_dirs();

    let uppercase_id = "AB".repeat(32);
    let clean_id = uppercase_id.to_ascii_lowercase();
    fs::write(report_path_from_sanitized(&clean_id), b"{}").expect("write report file");
    fs::write(reports_dir().join("bad.json"), b"{}").expect("write invalid report id");
    fs::write(reports_dir().join("not-a-report.txt"), b"{}").expect("write non-report file");

    let ids = list_report_ids();
    assert_eq!(ids, vec![clean_id]);
}

#[test]
fn filter_report_summary_applies_requested_id_content_type_tag_and_time_bounds() {
    let id = "db".repeat(32);
    let summary = ProverReportSummary {
        id: id.clone(),
        ok: false,
        error: Some("verification failed".to_string()),
        content_type: "application/x-zk1+json".to_string(),
        processed_ms: 42,
        zk1_tags: Some(vec!["PROF".to_string(), "IPAK".to_string()]),
    };
    let query = ProverListQuery {
        content_type: Some("x-zk1".to_string()),
        has_tag: Some("PROF".to_string()),
        since_ms: Some(42),
        before_ms: Some(42),
        ..Default::default()
    };

    assert!(filter_report_summary(
        &summary,
        &query,
        Some(&id),
        false,
        false,
    ));
    assert!(!filter_report_summary(
        &summary,
        &query,
        Some(&"ef".repeat(32)),
        false,
        false,
    ));
    assert!(!filter_report_summary(
        &summary,
        &ProverListQuery {
            content_type: Some("text/plain".to_string()),
            ..query.clone()
        },
        Some(&id),
        false,
        false,
    ));
    assert!(!filter_report_summary(
        &summary,
        &ProverListQuery {
            has_tag: Some("KIND".to_string()),
            ..query.clone()
        },
        Some(&id),
        false,
        false,
    ));
    assert!(!filter_report_summary(
        &summary,
        &ProverListQuery {
            since_ms: Some(43),
            ..query.clone()
        },
        Some(&id),
        false,
        false,
    ));
    assert!(!filter_report_summary(
        &summary,
        &ProverListQuery {
            before_ms: Some(41),
            ..query
        },
        Some(&id),
        false,
        false,
    ));
}

#[test]
fn validate_zk1_tag_filter_rejects_malformed_tags() {
    assert!(
        validate_zk1_tag_filter(&ProverListQuery {
            has_tag: Some("PROF".to_string()),
            ..Default::default()
        })
        .is_ok()
    );
    for malformed in ["", "ABC", "ABCDE", "AB C", "A\nBC", "éééé"] {
        let err = validate_zk1_tag_filter(&ProverListQuery {
            has_tag: Some(malformed.to_string()),
            ..Default::default()
        })
        .expect_err("malformed tag filter should fail closed");
        assert!(err.contains("invalid ZK1 tag filter"));
    }
}

#[test]
fn filter_report_summary_status_flags_follow_ok_failed_matrix() {
    let ok = ProverReportSummary {
        id: "01".repeat(32),
        ok: true,
        error: None,
        content_type: "application/json".to_string(),
        processed_ms: 10,
        zk1_tags: None,
    };
    let failed = ProverReportSummary {
        id: "02".repeat(32),
        ok: false,
        error: Some("verification failed".to_string()),
        content_type: "application/x-zk1".to_string(),
        processed_ms: 11,
        zk1_tags: Some(vec!["PROF".to_string()]),
    };
    let query = ProverListQuery::default();

    assert!(filter_report_summary(&ok, &query, None, false, false));
    assert!(filter_report_summary(&failed, &query, None, false, false));
    assert!(filter_report_summary(&ok, &query, None, true, false));
    assert!(!filter_report_summary(&failed, &query, None, true, false));
    assert!(!filter_report_summary(&ok, &query, None, false, true));
    assert!(filter_report_summary(&failed, &query, None, false, true));
    assert!(filter_report_summary(&ok, &query, None, true, true));
    assert!(filter_report_summary(&failed, &query, None, true, true));
}

#[test]
fn gc_reports_once_deletes_only_expired_reports_and_retains_fresh_index() {
    let _env = init_report_test();

    let ttl_ms = Duration::from_secs(cfg_reports_ttl_secs()).as_millis() as u64;
    let now = now_ms();
    let fresh_processed_ms = now.saturating_sub(ttl_ms.saturating_div(2));
    let expired = sample_report(
        "10".repeat(32),
        false,
        Some("old"),
        "application/x-zk1",
        now.saturating_sub(ttl_ms.saturating_add(10)),
    );
    let fresh = sample_report(
        "20".repeat(32),
        true,
        None,
        "application/json",
        fresh_processed_ms,
    );
    save_report(&expired).expect("save expired report");
    save_report(&fresh).expect("save fresh report");

    let deleted = gc_reports_once();
    assert_eq!(deleted, 1);
    assert!(
        load_report(&expired.id).is_none(),
        "expired report should be removed"
    );
    assert!(
        load_report(&fresh.id).is_some(),
        "fresh report should remain"
    );
    assert_only_report_summary(&fresh.id);
}

#[test]
fn gc_reports_once_keeps_reports_when_none_are_expired() {
    let _env = init_report_test();

    let ttl_ms = Duration::from_secs(cfg_reports_ttl_secs()).as_millis() as u64;
    let fresh = sample_report(
        "21".repeat(32),
        true,
        None,
        "application/json",
        now_ms().saturating_sub(ttl_ms.saturating_div(2)),
    );
    save_report(&fresh).expect("save fresh report");

    let deleted = gc_reports_once();
    assert_eq!(deleted, 0);
    assert!(
        load_report(&fresh.id).is_some(),
        "fresh report should remain after gc"
    );
    assert_only_report_summary(&fresh.id);
}

#[test]
fn gc_reports_once_rebuilds_when_report_summary_is_malformed() {
    let _env = init_report_test();

    let fresh = sample_report("31".repeat(32), true, None, "application/json", now_ms());
    save_report(&fresh).expect("save fresh report");
    corrupt_report_summary(&fresh.id);

    let deleted = gc_reports_once();
    assert_eq!(deleted, 0);
    assert!(
        load_report(&fresh.id).is_some(),
        "fresh report should remain after gc rebuild"
    );
    assert_only_report_summary(&fresh.id);
}

#[test]
fn gc_reports_once_deletes_expired_index_entries_even_when_report_file_is_missing() {
    let _env = init_report_test();

    let ttl_ms = Duration::from_secs(cfg_reports_ttl_secs()).as_millis() as u64;
    persist_report_summaries_locked(&[ProverReportSummary {
        id: "32".repeat(32),
        ok: false,
        error: Some("expired".to_string()),
        content_type: "application/x-zk1".to_string(),
        processed_ms: now_ms().saturating_sub(ttl_ms.saturating_add(10)),
        zk1_tags: Some(vec!["PROF".to_string()]),
    }])
    .expect("persist stale index");

    let deleted = gc_reports_once();
    assert_eq!(deleted, 1);
    assert!(load_report_summaries().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_filters_using_report_summaries() {
    let _env = init_report_test();
    let report_with_tag = ProverReport {
        id: "11".repeat(32),
        ok: true,
        error: None,
        content_type: "application/x-zk1".to_string(),
        size: 64,
        created_ms: now_ms(),
        processed_ms: now_ms(),
        latency_ms: 0,
        zk1_tags: Some(vec!["PROF".to_string()]),
        backend: None,
        vk_ref: None,
        proof_hash: None,
        circuit_id: None,
        proofs: Vec::new(),
    };
    let report_without_tag = ProverReport {
        id: "22".repeat(32),
        ok: false,
        error: Some("verification failed".to_string()),
        content_type: "application/x-zk1".to_string(),
        size: 64,
        created_ms: now_ms(),
        processed_ms: now_ms(),
        latency_ms: 0,
        zk1_tags: Some(vec!["IPAK".to_string()]),
        backend: None,
        vk_ref: None,
        proof_hash: None,
        circuit_id: None,
        proofs: Vec::new(),
    };
    save_report(&report_with_tag).expect("save tagged report");
    save_report(&report_without_tag).expect("save untagged report");

    let query = ProverListQuery {
        has_tag: Some("PROF".to_string()),
        ..Default::default()
    };
    let parsed = request_report_count(query).await;
    assert_eq!(parsed["count"].as_u64(), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_failed_only_alias_counts_failed_reports() {
    let _env = init_report_test();

    let _ = save_ok_and_failed_reports("14", "15");

    let parsed = request_report_count(ProverListQuery {
        failed_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_ok_and_errors_filters_together_count_all_reports() {
    let _env = init_report_test();

    let _ = save_ok_and_failed_reports("16", "17");

    let parsed = request_report_count(ProverListQuery {
        ok_only: Some(true),
        errors_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(2));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_errors_only_alias_counts_failed_reports() {
    let _env = init_report_test();

    let _ = save_ok_and_failed_reports("12", "34");

    let parsed = request_report_count(ProverListQuery {
        errors_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_id_filter_accepts_uppercase_hex() {
    let _env = init_report_test();

    let report = sample_report("13".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let parsed = request_report_count(ProverListQuery {
        id: Some(report.id.to_ascii_uppercase()),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_returns_zero_when_no_reports_match() {
    let _env = init_report_test();

    let report = sample_report("18".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let parsed = request_report_count(ProverListQuery {
        content_type: Some("application/x-zk1".to_string()),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(0));
}

#[tokio::test(flavor = "current_thread")]
async fn count_reports_filters_by_content_type_tag_and_time_bounds() {
    let _env = init_report_test();

    let (target, _wrong_tag, _wrong_time) = save_filtered_report_triplet(["19", "1a", "1b"], false);

    let parsed = request_report_count(ProverListQuery {
        content_type: Some("x-zk1".to_string()),
        has_tag: Some("PROF".to_string()),
        since_ms: Some(target.processed_ms),
        before_ms: Some(target.processed_ms),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["count"].as_u64(), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_ids_only_takes_precedence_over_messages_only() {
    let _env = init_report_test();

    let failed = sample_report(
        "55".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        now_ms(),
    );
    let ok = sample_report(
        "66".repeat(32),
        true,
        None,
        "application/json",
        failed.processed_ms.saturating_add(1),
    );
    save_report(&failed).expect("save failed report");
    save_report(&ok).expect("save ok report");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        messages_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![failed.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_failed_only_alias_returns_only_failed_ids() {
    let _env = init_report_test();

    let (_ok, failed) = save_ok_and_failed_reports("67", "68");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        failed_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![failed.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_id_filter_accepts_uppercase_hex() {
    let _env = init_report_test();

    let report = sample_report("6c".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        id: Some(report.id.to_ascii_uppercase()),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![report.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_filters_by_content_type_tag_and_time_bounds() {
    let _env = init_report_test();

    let (target, _wrong_tag, _wrong_time) = save_filtered_report_triplet(["69", "6a", "6b"], true);

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        content_type: Some("x-zk1".to_string()),
        has_tag: Some("PROF".to_string()),
        since_ms: Some(target.processed_ms),
        before_ms: Some(target.processed_ms),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![target.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_messages_only_preserves_null_error_field() {
    let _env = init_report_test();

    let report = sample_report("77".repeat(32), false, None, "application/x-zk1", now_ms());
    save_report(&report).expect("save report");

    let parsed = request_report_messages(ProverListQuery {
        messages_only: Some(true),
        ..Default::default()
    })
    .await;
    let arr = parsed.as_array().expect("message array");
    assert_eq!(arr.len(), 1);
    assert_eq!(
        arr[0].get("id").and_then(|v| v.as_str()),
        Some(report.id.as_str())
    );
    assert!(matches!(
        arr[0].get("error"),
        Some(norito::json::Value::Null)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_messages_only_excludes_successful_reports() {
    let _env = init_report_test();

    let (_ok, failed) = save_ok_and_failed_reports("79", "7a");

    let parsed = request_report_messages(ProverListQuery {
        ok_only: Some(true),
        messages_only: Some(true),
        ..Default::default()
    })
    .await;
    let arr = parsed.as_array().expect("message array");
    assert_eq!(arr.len(), 1);
    assert_eq!(
        arr[0].get("id").and_then(|v| v.as_str()),
        Some(failed.id.as_str())
    );
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_latest_messages_only_returns_latest_failed_message() {
    let _env = init_report_test();

    let failed_old = sample_report(
        "7b".repeat(32),
        false,
        Some("first failure"),
        "application/x-zk1",
        now_ms(),
    );
    let failed_new = sample_report(
        "7c".repeat(32),
        false,
        Some("second failure"),
        "application/x-zk1",
        failed_old.processed_ms.saturating_add(1),
    );
    let ok_latest = sample_report(
        "7d".repeat(32),
        true,
        None,
        "application/json",
        failed_new.processed_ms.saturating_add(1),
    );
    save_report(&failed_old).expect("save first failed report");
    save_report(&failed_new).expect("save second failed report");
    save_report(&ok_latest).expect("save latest ok report");

    let parsed = request_report_messages(ProverListQuery {
        messages_only: Some(true),
        latest: Some(true),
        ..Default::default()
    })
    .await;
    let arr = parsed.as_array().expect("message array");
    assert_eq!(arr.len(), 1);
    assert_eq!(
        arr[0].get("id").and_then(|v| v.as_str()),
        Some(failed_new.id.as_str())
    );
    assert_eq!(
        arr[0].get("error").and_then(|v| v.as_str()),
        Some("second failure")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_desc_order_accepts_uppercase_desc() {
    let _env = init_report_test();

    let first = sample_report("56".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "78".repeat(32),
        true,
        None,
        "application/json",
        first.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        order: Some("DESC".to_string()),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![second.id, first.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_desc_order_accepts_mixed_case_desc() {
    let _env = init_report_test();

    let first = sample_report("59".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "5d".repeat(32),
        true,
        None,
        "application/json",
        first.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        order: Some("Desc".to_string()),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![second.id, first.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_latest_returns_latest_full_report() {
    let _env = init_report_test();

    let first = sample_report("57".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "58".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        first.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");

    let reports = request_report_values(ProverListQuery {
        latest: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(reports.len(), 1);
    assert_eq!(
        reports[0].get("id").and_then(|v| v.as_str()),
        Some(second.id.as_str())
    );
    assert_eq!(reports[0].get("ok").and_then(|v| v.as_bool()), Some(false));
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_latest_overrides_order_offset_and_limit() {
    let _env = init_report_test();

    let first = sample_report("5a".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "5b".repeat(32),
        true,
        None,
        "application/json",
        first.processed_ms.saturating_add(1),
    );
    let third = sample_report(
        "5c".repeat(32),
        true,
        None,
        "application/json",
        second.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");
    save_report(&third).expect("save third report");

    let ids = request_report_ids(ProverListQuery {
        latest: Some(true),
        ids_only: Some(true),
        order: Some("DESC".to_string()),
        offset: Some(2),
        limit: Some(1),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![third.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_returns_deleted_ids_and_keeps_non_matching_reports() {
    let _env = init_report_test();

    let keep = sample_report("88".repeat(32), true, None, "application/json", now_ms());
    let delete = sample_report(
        "99".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        keep.processed_ms.saturating_add(1),
    );
    save_report(&keep).expect("save kept report");
    save_report(&delete).expect("save deleted report");

    let parsed = request_delete_reports(ProverListQuery {
        id: Some(delete.id.clone()),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(1));
    assert_eq!(
        parsed["ids"].as_array(),
        Some(&vec![norito::json::Value::from(delete.id.clone())])
    );
    assert!(
        load_report(&delete.id).is_none(),
        "matched report should be deleted"
    );
    assert!(
        load_report(&keep.id).is_some(),
        "non-matching report should remain"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_id_filter_accepts_uppercase_hex() {
    let _env = init_report_test();

    let report = sample_report(
        "8a".repeat(32),
        false,
        Some("verification failed"),
        "application/x-zk1",
        now_ms(),
    );
    save_report(&report).expect("save report");

    let parsed = request_delete_reports(ProverListQuery {
        id: Some(report.id.to_ascii_uppercase()),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(1));
    assert_eq!(
        parsed["ids"].as_array(),
        Some(&vec![norito::json::Value::from(report.id.clone())])
    );
    assert!(
        load_report(&report.id).is_none(),
        "report should be deleted"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_errors_only_alias_deletes_only_failed_reports() {
    let _env = init_report_test();

    let (ok, failed) = save_ok_and_failed_reports("9a", "bc");

    let parsed = request_delete_reports(ProverListQuery {
        errors_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(1));
    assert_eq!(
        parsed["ids"].as_array(),
        Some(&vec![norito::json::Value::from(failed.id.clone())])
    );
    assert!(load_report(&ok.id).is_some(), "ok report should remain");
    assert!(
        load_report(&failed.id).is_none(),
        "failed report should be deleted"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_failed_only_alias_deletes_only_failed_reports() {
    let _env = init_report_test();

    let (ok, failed) = save_ok_and_failed_reports("bf", "c0");

    let parsed = request_delete_reports(ProverListQuery {
        failed_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(1));
    assert_eq!(
        parsed["ids"].as_array(),
        Some(&vec![norito::json::Value::from(failed.id.clone())])
    );
    assert!(load_report(&ok.id).is_some(), "ok report should remain");
    assert!(
        load_report(&failed.id).is_none(),
        "failed report should be deleted"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_filters_by_content_type_tag_and_time_bounds() {
    let _env = init_report_test();

    let (target, wrong_tag, wrong_time) = save_filtered_report_triplet(["c1", "c2", "c3"], false);

    let parsed = request_delete_reports(ProverListQuery {
        content_type: Some("x-zk1".to_string()),
        has_tag: Some("PROF".to_string()),
        since_ms: Some(target.processed_ms),
        before_ms: Some(target.processed_ms),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(1));
    assert_eq!(
        parsed["ids"].as_array(),
        Some(&vec![norito::json::Value::from(target.id.clone())])
    );
    assert!(
        load_report(&target.id).is_none(),
        "target should be deleted"
    );
    assert!(
        load_report(&wrong_tag.id).is_some(),
        "wrong-tag report should remain"
    );
    assert!(
        load_report(&wrong_time.id).is_some(),
        "wrong-time report should remain"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_ok_and_errors_filters_together_delete_all_reports() {
    let _env = init_report_test();

    let (ok, failed) = save_ok_and_failed_reports("bd", "be");

    let parsed = request_delete_reports(ProverListQuery {
        ok_only: Some(true),
        errors_only: Some(true),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(2));
    let ids = parsed["ids"].as_array().expect("ids array");
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&norito::json::Value::from(ok.id.clone())));
    assert!(ids.contains(&norito::json::Value::from(failed.id.clone())));
    assert!(load_report(&ok.id).is_none(), "ok report should be deleted");
    assert!(
        load_report(&failed.id).is_none(),
        "failed report should be deleted"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn delete_reports_with_no_matches_returns_zero_and_empty_ids() {
    let _env = init_report_test();

    let report = sample_report("ce".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let parsed = request_delete_reports(ProverListQuery {
        id: Some("cf".repeat(32)),
        ..Default::default()
    })
    .await;
    assert_eq!(parsed["deleted"].as_u64(), Some(0));
    assert_eq!(parsed["ids"].as_array(), Some(&vec![]));
    assert!(
        load_report(&report.id).is_some(),
        "unmatched report should remain"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_offset_past_end_returns_empty_array() {
    let _env = init_report_test();

    let report = sample_report("aa".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let reports = request_report_values(ProverListQuery {
        offset: Some(5),
        ..Default::default()
    })
    .await;
    assert!(reports.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_offset_and_limit_select_expected_window() {
    let _env = init_report_test();

    let first = sample_report("ab".repeat(32), true, None, "application/json", now_ms());
    let second = sample_report(
        "ac".repeat(32),
        true,
        None,
        "application/json",
        first.processed_ms.saturating_add(1),
    );
    let third = sample_report(
        "ad".repeat(32),
        true,
        None,
        "application/json",
        second.processed_ms.saturating_add(1),
    );
    let fourth = sample_report(
        "ae".repeat(32),
        true,
        None,
        "application/json",
        third.processed_ms.saturating_add(1),
    );
    save_report(&first).expect("save first report");
    save_report(&second).expect("save second report");
    save_report(&third).expect("save third report");
    save_report(&fourth).expect("save fourth report");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        offset: Some(1),
        limit: Some(2),
        ..Default::default()
    })
    .await;
    assert_eq!(ids, vec![second.id, third.id]);
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_skips_unloadable_report_bodies_in_full_projection() {
    let _env = init_report_test();
    ensure_dirs();

    let id = "ae".repeat(32);
    fs::write(report_path_from_sanitized(&id), "{not json").expect("write report");
    persist_report_summaries_locked(&[ProverReportSummary {
        id: id.clone(),
        ok: true,
        error: None,
        content_type: "application/json".to_string(),
        processed_ms: now_ms(),
        zk1_tags: None,
    }])
    .expect("persist report index");

    let reports = request_report_values(ProverListQuery::default()).await;
    assert!(reports.is_empty(), "unloadable reports should be skipped");
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_latest_with_no_matches_returns_empty_ids_array() {
    let _env = init_report_test();

    let report = sample_report("de".repeat(32), true, None, "application/json", now_ms());
    save_report(&report).expect("save report");

    let ids = request_report_ids(ProverListQuery {
        latest: Some(true),
        ids_only: Some(true),
        has_tag: Some("PROF".to_string()),
        ..Default::default()
    })
    .await;
    assert!(ids.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn list_reports_limit_is_capped_to_one_thousand() {
    let _env = init_report_test();
    ensure_dirs();

    let mut reports = Vec::with_capacity(1001);
    let base_ms = now_ms();
    for idx in 0..1001u64 {
        let id = format!("{:064x}", idx + 1_000);
        let report = sample_report(
            id,
            true,
            None,
            "application/json",
            base_ms.saturating_add(idx),
        );
        fs::write(
            report_path_from_sanitized(&report.id),
            norito::json::to_json_pretty(&report).expect("report json"),
        )
        .expect("write report file");
        reports.push(report);
    }
    let summaries: Vec<ProverReportSummary> =
        reports.iter().map(report_summary_from_report).collect();
    persist_report_summaries_locked(&summaries).expect("persist report index");

    let ids = request_report_ids(ProverListQuery {
        ids_only: Some(true),
        limit: Some(5_000),
        ..Default::default()
    })
    .await;
    assert_eq!(ids.len(), 1000);
    assert_eq!(ids.first(), Some(&reports[0].id));
    assert_eq!(ids.last(), Some(&reports[999].id));
    assert!(!ids.contains(&reports[1000].id));
}

#[test]
fn scan_and_report_single_attachment() {
    configure_test_cfg(Vec::new());
    let _env = TestDataDirGuard::new();
    // Create an attachment manually
    let body = fixture_attachment_bytes();
    let id = attachment_body_id(&body);
    let tenant_key = anon_tenant_key();
    let meta = super::super::zk_attachments::AttachmentMeta {
        id: id.clone(),
        content_type: "application/x-norito".to_string(),
        size: body.len() as u64,
        created_ms: now_ms(),
        tenant: Some(tenant_key.clone()),
        provenance: Some(fixture_attachment_provenance(&body, "application/x-norito")),
        zk1_tags: None,
    };
    ensure_tenant_dir(&tenant_key);
    fs::write(attachment_bin_path(&tenant_key, &id), &body).unwrap();
    fs::write(
        attachment_meta_path(&tenant_key, &id),
        norito::json::to_json_pretty(&meta).unwrap(),
    )
    .unwrap();
    // Run one scan
    let stats = super::block_on_scan();
    assert_eq!(stats.processed_reports, 1, "one report created");
    assert_eq!(stats.budget_exhausted, None);
    let rep = load_report(&id).expect("report exists");
    assert!(rep.ok);
    assert_eq!(rep.content_type, "application/x-norito");
    assert_eq!(rep.size, body.len() as u64);
    assert_eq!(rep.backend.as_deref(), Some("halo2/ipa"));
    assert!(rep.proof_hash.is_some());
    assert!(rep.proofs.is_empty());
    assert_eq!(
        rep.latency_ms,
        rep.processed_ms.saturating_sub(rep.created_ms)
    );
}
