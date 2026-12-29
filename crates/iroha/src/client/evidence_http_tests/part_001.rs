use std::{
    collections::HashMap,
    convert::TryInto,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use http::StatusCode;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey, Signature};
use iroha_data_model::block::consensus::{
    CertPhase as Phase, Evidence, EvidenceKind, EvidencePayload, EvidenceRecord, QcVote as Vote,
    default_chain_order_hash,
};
use iroha_test_samples::gen_account_in;
use norito::json::Value;
use sorafs_manifest::{
    alias_cache::unix_now_secs,
    pin_registry::{
        AliasBindingV1, AliasProofBundleV1, alias_merkle_root, alias_proof_signature_digest,
    },
};

use super::{default_alias_policy, *};
use crate::{
    http::{Method as HttpMethod, Response as HttpResponse},
    http_default::{RequestSnapshot, with_send_hook},
};

pub(super) type SnapshotStore = Arc<Mutex<Vec<RequestSnapshot>>>;

pub(super) fn client_with_base_url(url: Url) -> Client {
    let (account_id, key_pair) = gen_account_in("wonderland");
    let config = Config {
        chain: ChainId::from("00000000-0000-0000-0000-000000000000"),
        key_pair,
        account: account_id,
        account_chain_discriminant: iroha_config::parameters::defaults::common::chain_discriminant(
        ),
        torii_api_url: url,
        torii_request_timeout: crate::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        basic_auth: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        connect_queue_root: crate::config::default_connect_queue_root(),
        soracloud_http_witness_file: None,
        sorafs_alias_cache: default_alias_policy(),
        sorafs_anonymity_policy: AnonymityPolicy::GuardPq,
        sorafs_rollout_phase: SorafsRolloutPhase::Canary,
    };
    Client::new(config)
}

pub(super) fn mark_data_model_compatible(client: &Client) {
    *client
        .data_model_compatibility
        .lock()
        .expect("data model compatibility lock") = DataModelCompatibility::SubmitCompatible;
}

pub(super) fn base_url() -> Url {
    Url::parse("http://mock.local/").expect("valid mock URL")
}

pub(super) fn json_response(status: StatusCode, body: &str) -> HttpResponse<Vec<u8>> {
    HttpResponse::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(body.as_bytes().to_vec())
        .expect("response build")
}

pub(super) fn empty_response(status: StatusCode) -> HttpResponse<Vec<u8>> {
    HttpResponse::builder()
        .status(status)
        .body(Vec::new())
        .expect("response build")
}

fn norito_response<T: norito::core::NoritoSerialize>(
    status: StatusCode,
    value: &T,
) -> HttpResponse<Vec<u8>> {
    HttpResponse::builder()
        .status(status)
        .header("content-type", APPLICATION_NORITO)
        .body(norito::to_bytes(value).expect("encode norito response"))
        .expect("response build")
}

fn hook_mutex() -> &'static Mutex<()> {
    static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
    GUARD.get_or_init(|| Mutex::new(()))
}

pub(super) fn with_mock_http<R>(
    responder: impl Fn(RequestSnapshot) -> Result<HttpResponse<Vec<u8>>> + Send + Sync + 'static,
    f: impl FnOnce() -> R,
) -> R {
    with_send_hook(Arc::new(responder), f)
}

pub(super) fn respond_with(
    store: &SnapshotStore,
    response: HttpResponse<Vec<u8>>,
) -> impl Fn(RequestSnapshot) -> Result<HttpResponse<Vec<u8>>> + Send + Sync + 'static {
    let store = Arc::clone(store);
    move |snapshot| {
        store.lock().expect("lock snapshot store").push(snapshot);
        Ok(response.clone())
    }
}

pub(super) fn assert_single_accept_header(snapshot: &RequestSnapshot, expected: &str) {
    let accept_headers: Vec<_> = snapshot
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("accept"))
        .collect();
    assert_eq!(
        accept_headers.len(),
        1,
        "expected a single Accept header on {}: {:?}",
        snapshot.url.path(),
        snapshot.headers
    );
    assert_eq!(accept_headers[0].1, expected);
}

#[test]
fn post_account_resolve_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{}");
    let literal = "alice@banka.dataspace";

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .post_account_resolve(literal)
            .expect("post account resolve");
        assert_eq!(resp.status(), StatusCode::OK);
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/accounts/resolve"
    );
    let body = String::from_utf8(snapshot.body.clone()).expect("utf8 body");
    assert_eq!(body, format!("{{\"literal\":\"{literal}\"}}"));
    let has_content_type = snapshot.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value == APPLICATION_JSON
    });
    assert!(has_content_type, "Content-Type header missing");
}

#[test]
fn post_multisig_proposals_query_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let account_id_literal = account_id.to_string();
    let proposal_id = "a".repeat(64);
    let response = json_response(
        StatusCode::OK,
        &format!(
            concat!(
                "{{\"resolved_multisig_account_id\":\"{account_id}\",\"proposals\":[{{",
                "\"proposal_id\":\"{proposal_id}\",\"instructions_hash\":\"{proposal_id}\",",
                "\"operation_type\":\"ONCHAIN_MULTISIG\",\"intent\":null,",
                "\"proposal\":{{\"instructions\":[],\"proposed_at_ms\":1,\"expires_at_ms\":2,",
                "\"approvals\":[],\"is_relayed\":null}},\"status\":\"COLLECTING_SIGNATURES\",",
                "\"terminal_at_ms\":null}}]}}"
            ),
            account_id = account_id,
            proposal_id = proposal_id,
        ),
    );

    with_mock_http(respond_with(&snapshots, response), || {
        let request = MultisigProposalsQueryRequest {
            multisig_account_id: Some(account_id.clone()),
            multisig_account_alias: None,
            status: vec!["COLLECTING_SIGNATURES".to_owned()],
            cursor: None,
            limit: None,
        };
        let resp = client
            .post_multisig_proposals_query(&request)
            .expect("post multisig proposals query");
        assert_eq!(resp.resolved_multisig_account_id, account_id);
        assert_eq!(resp.proposals.len(), 1);
        assert_eq!(resp.proposals[0].proposal_id, proposal_id);
        assert_eq!(resp.proposals[0].operation_type, "ONCHAIN_MULTISIG");
        assert_eq!(resp.proposals[0].status, "COLLECTING_SIGNATURES");
        assert!(resp.proposals[0].intent.is_none());
        assert!(resp.proposals[0].terminal_at_ms.is_none());
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/multisig/proposals/query"
    );
    let body: Value = norito::json::from_slice(&snapshot.body).expect("decode request body");
    assert_eq!(
        body["multisig_account_id"].as_str(),
        Some(account_id_literal.as_str())
    );
    assert_eq!(body["status"][0].as_str(), Some("COLLECTING_SIGNATURES"));
    let has_content_type = snapshot.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value == APPLICATION_JSON
    });
    assert!(has_content_type, "Content-Type header missing");
    let has_accept = snapshot
        .headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON);
    assert!(has_accept, "Accept header missing");
}

#[test]
fn multisig_proposal_reads_reject_missing_or_ambiguous_selectors_before_io() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let response = json_response(StatusCode::OK, "{}");

    with_mock_http(respond_with(&snapshots, response), || {
        for request in [
            MultisigProposalsQueryRequest {
                multisig_account_id: None,
                multisig_account_alias: None,
                status: Vec::new(),
                cursor: None,
                limit: None,
            },
            MultisigProposalsQueryRequest {
                multisig_account_id: Some(account_id.clone()),
                multisig_account_alias: Some("cbdc@hbl.sbp".to_owned()),
                status: Vec::new(),
                cursor: None,
                limit: None,
            },
        ] {
            let error = client
                .post_multisig_proposals_query(&request)
                .expect_err("authority selector must be exact");
            assert!(error.to_string().contains("exactly one"));
        }

        let request = MultisigProposalsResolveRequest {
            multisig_account_id: Some(account_id.clone()),
            multisig_account_alias: None,
            proposal_id: None,
            instructions_hash: None,
        };
        let error = client
            .post_multisig_proposals_resolve(&request)
            .expect_err("proposal selector is required");
        assert!(error.to_string().contains("exactly one"));

        let hash = "a".repeat(64);
        let request = MultisigProposalsResolveRequest {
            multisig_account_id: Some(account_id),
            multisig_account_alias: None,
            proposal_id: Some(hash.clone()),
            instructions_hash: Some(hash),
        };
        let error = client
            .post_multisig_proposals_resolve(&request)
            .expect_err("dual proposal selectors must fail");
        assert!(error.to_string().contains("exactly one"));
    });

    assert!(
        snapshots.lock().expect("lock snapshot store").is_empty(),
        "invalid selectors must not issue HTTP requests"
    );
}

#[test]
fn post_multisig_proposals_resolve_builds_selector_explicit_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let instructions = Vec::<iroha_data_model::isi::InstructionBox>::new();
    let proposal_id = HashOf::new(&instructions).to_string();
    let response = json_response(
        StatusCode::OK,
        &format!(
            concat!(
                "{{\"resolved_multisig_account_id\":\"{account_id}\",",
                "\"proposal_id\":\"{proposal_id}\",\"instructions_hash\":\"{proposal_id}\",",
                "\"operation_type\":\"ONCHAIN_MULTISIG\",\"intent\":null,",
                "\"proposal\":{{\"instructions\":[],\"proposed_at_ms\":1,\"expires_at_ms\":2,",
                "\"approvals\":[],\"is_relayed\":null}},\"status\":\"COLLECTING_SIGNATURES\",",
                "\"terminal_at_ms\":null}}"
            ),
            account_id = account_id,
            proposal_id = proposal_id,
        ),
    );
    let request = MultisigProposalsResolveRequest {
        multisig_account_id: Some(account_id.clone()),
        multisig_account_alias: None,
        proposal_id: Some(proposal_id.clone()),
        instructions_hash: None,
    };

    with_mock_http(respond_with(&snapshots, response), || {
        let decoded = client
            .post_multisig_proposals_resolve(&request)
            .expect("post multisig proposal resolve");
        assert_eq!(decoded.resolved_multisig_account_id, account_id);
        assert_eq!(decoded.proposal_id, proposal_id);
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/multisig/proposals/resolve"
    );
    assert!(
        snapshot.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON
        })
    );
    let body: Value = norito::json::from_slice(&snapshot.body).expect("decode request body");
    assert_eq!(body["proposal_id"].as_str(), Some(proposal_id.as_str()));
    assert!(body["instructions_hash"].is_null());
}

#[test]
fn post_multisig_propose_encodes_instruction_boxes_as_native_norito_json() {
    use base64::Engine as _;
    use iroha_data_model::prelude as dm;

    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let multisig_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let signer_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let instruction: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "hello multisig".to_owned()).into();
    let proposal_id = "a".repeat(64);
    let response = json_response(
        StatusCode::OK,
        &format!(
            "{{\"ok\":true,\"resolved_multisig_account_id\":\"{multisig_account_id}\",\"submitted\":false,\"proposal_id\":\"{proposal_id}\",\"instructions_hash\":\"{proposal_id}\",\"tx_hash_hex\":null,\"executed_tx_hash_hex\":null,\"creation_time_ms\":123,\"signing_message_b64\":\"AQ==\"}}"
        ),
    );
    let request = MultisigProposeRequest {
        multisig_account_id: Some(multisig_account_id.clone()),
        multisig_account_alias: None,
        signer_account_id,
        public_key_hex: None,
        signature_b64: None,
        creation_time_ms: Some(123),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        memo: Some("invoice 42".to_owned()),
        instructions: vec![instruction.clone()],
    };

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .post_multisig_propose(&request)
            .expect("post multisig propose");
        assert!(resp.ok);
        assert_eq!(resp.resolved_multisig_account_id, multisig_account_id);
        assert_eq!(resp.submitted, Some(false));
        assert_eq!(resp.signing_message_b64.as_deref(), Some("AQ=="));
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/multisig/propose"
    );
    let body: Value = norito::json::from_slice(&snapshot.body).expect("decode request body");
    assert_eq!(body["memo"].as_str(), Some("invoice 42"));
    let encoded_instruction = body["instructions"][0]
        .as_str()
        .expect("native instruction base64");
    let instruction_bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded_instruction)
        .expect("base64 instruction bytes");
    let decoded_instruction: dm::InstructionBox =
        norito::decode_from_bytes(&instruction_bytes).expect("native instruction box");
    assert_eq!(
        norito::to_bytes(&decoded_instruction).expect("encode decoded instruction"),
        norito::to_bytes(&instruction).expect("encode original instruction")
    );
    assert!(
        snapshot.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-type") && value == APPLICATION_JSON
        }),
        "Content-Type header missing"
    );
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON),
        "Accept header missing"
    );
}

#[test]
fn post_multisig_propose_propagates_server_rejection() {
    use iroha_data_model::prelude as dm;

    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let multisig_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let signer_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let request = MultisigProposeRequest {
        multisig_account_id: Some(multisig_account_id),
        multisig_account_alias: None,
        signer_account_id,
        public_key_hex: None,
        signature_b64: None,
        creation_time_ms: Some(123),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        memo: None,
        instructions: vec![dm::Log::new(dm::Level::INFO, "reject me".to_owned()).into()],
    };
    let response = json_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        "{\"error\":\"malformed native instruction frame\"}",
    );

    let err = with_mock_http(respond_with(&snapshots, response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("server rejection must be surfaced")
    });

    let message = err.to_string();
    assert!(
        message.contains("failed to propose multisig instruction batch"),
        "unexpected error: {message}"
    );
    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
}

#[test]
fn post_multisig_propose_rejects_malformed_success_response() {
    use iroha_data_model::prelude as dm;

    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let multisig_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let signer_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let request = MultisigProposeRequest {
        multisig_account_id: Some(multisig_account_id),
        multisig_account_alias: None,
        signer_account_id,
        public_key_hex: None,
        signature_b64: None,
        creation_time_ms: Some(123),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        memo: None,
        instructions: vec![dm::Log::new(dm::Level::INFO, "bad response".to_owned()).into()],
    };
    let response = json_response(StatusCode::OK, "{\"ok\":true}");

    let err = with_mock_http(respond_with(&snapshots, response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("malformed success response must be rejected")
    });

    let message = err.to_string();
    assert!(
        message.contains("failed to decode multisig propose response"),
        "unexpected error: {message}"
    );
    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
}

#[test]
fn post_multisig_propose_rejects_malformed_response_metadata() {
    use iroha_data_model::prelude as dm;

    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let multisig_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let signer_account_id = AccountId::new(checked_random_keypair().public_key().clone());
    let request = MultisigProposeRequest {
        multisig_account_id: Some(multisig_account_id.clone()),
        multisig_account_alias: None,
        signer_account_id,
        public_key_hex: None,
        signature_b64: None,
        creation_time_ms: Some(123),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        memo: None,
        instructions: vec![dm::Log::new(dm::Level::INFO, "bad metadata".to_owned()).into()],
    };
    let bad_hash_response = json_response(
        StatusCode::OK,
        &format!(
            "{{\"ok\":true,\"resolved_multisig_account_id\":\"{multisig_account_id}\",\"instructions_hash\":\"aa\"}}"
        ),
    );

    let err = with_mock_http(respond_with(&snapshots, bad_hash_response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("short response hash must be rejected")
    });
    assert!(
        err.to_string()
            .contains("failed to validate multisig propose response"),
        "unexpected error: {err}"
    );

    let bad_signing_response = json_response(
        StatusCode::OK,
        &format!(
            "{{\"ok\":true,\"resolved_multisig_account_id\":\"{multisig_account_id}\",\"signing_message_b64\":\"not base64\"}}"
        ),
    );
    let err = with_mock_http(respond_with(&snapshots, bad_signing_response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("bad signing message must be rejected")
    });
    assert!(
        err.to_string()
            .contains("failed to validate multisig propose response"),
        "unexpected error: {err}"
    );

    let empty_signing_response = json_response(
        StatusCode::OK,
        &format!(
            "{{\"ok\":true,\"resolved_multisig_account_id\":\"{multisig_account_id}\",\"signing_message_b64\":\"\"}}"
        ),
    );
    let err = with_mock_http(respond_with(&snapshots, empty_signing_response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("empty signing message must be rejected")
    });
    assert!(
        err.to_string()
            .contains("failed to validate multisig propose response"),
        "unexpected error: {err}"
    );

    let false_ok_response = json_response(
        StatusCode::OK,
        &format!("{{\"ok\":false,\"resolved_multisig_account_id\":\"{multisig_account_id}\"}}"),
    );
    let err = with_mock_http(respond_with(&snapshots, false_ok_response), || {
        client
            .post_multisig_propose(&request)
            .expect_err("false ok response must be rejected")
    });
    assert!(
        err.to_string()
            .contains("failed to validate multisig propose response"),
        "unexpected error: {err}"
    );

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 4);
}

#[test]
fn post_zk_ivm_prove_json_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{\"job_id\":\"abc\"}");
    let req = norito::json!({
        "vk_ref": { "backend": "halo2/ipa", "name": "vk_main" },
        "authority": { "placeholder": true },
        "fee_payment": {
            "payer": "authority",
            "value": { "charge_limits": [], "gas_limit": 123 }
        },
        "metadata": {},
        "bytecode": { "placeholder": true },
        "proved": { "placeholder": true },
    });

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .post_zk_ivm_prove_json(&req)
            .expect("post zk ivm prove json");
        assert_eq!(resp["job_id"].as_str(), Some("abc"));
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.as_str(), "http://mock.local/v1/zk/ivm/prove");
    let body: Value = norito::json::from_slice(&snapshot.body).expect("decode request body");
    assert_eq!(body, req);
    let has_content_type = snapshot.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value == APPLICATION_JSON
    });
    assert!(has_content_type, "Content-Type header missing");
}

#[test]
fn post_zk_ivm_derive_json_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{\"proved\": {\"placeholder\": true}}");
    let req = norito::json!({
        "vk_ref": { "backend": "halo2/ipa", "name": "vk_main" },
        "authority": { "placeholder": true },
        "fee_payment": {
            "payer": "authority",
            "value": { "charge_limits": [], "gas_limit": 123 }
        },
        "metadata": {},
        "bytecode": { "placeholder": true },
    });

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .post_zk_ivm_derive_json(&req)
            .expect("post zk ivm derive json");
        assert!(resp.get("proved").is_some());
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.as_str(), "http://mock.local/v1/zk/ivm/derive");
    let body: Value = norito::json::from_slice(&snapshot.body).expect("decode request body");
    assert_eq!(body, req);
    let has_content_type = snapshot.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value == APPLICATION_JSON
    });
    assert!(has_content_type, "Content-Type header missing");
}

#[test]
fn post_zk_ivm_json_rejects_bad_vk_ref_before_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{\"job_id\":\"abc\"}");

    for req in [
        norito::json!({ "authority": { "placeholder": true } }),
        norito::json!({ "vk_ref": "halo2/ipa:vk_main" }),
        norito::json!({ "vk_ref": { "backend": "aztec/plonkish/private-kernel", "name": "vk_main" } }),
        norito::json!({ "vk_ref": { "backend": "halo2/ipa", "name": "   " } }),
    ] {
        let derive_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_ivm_derive_json(&req)
                .expect_err("bad derive vk_ref must be rejected")
        });
        assert!(
            derive_err.to_string().contains("vk_ref"),
            "unexpected derive error: {derive_err}"
        );

        let prove_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_ivm_prove_json(&req)
                .expect_err("bad prove vk_ref must be rejected")
        });
        assert!(
            prove_err.to_string().contains("vk_ref"),
            "unexpected prove error: {prove_err}"
        );
    }

    assert!(
        snapshots.lock().expect("lock snapshot store").is_empty(),
        "rejected IVM JSON must not be sent"
    );
}

fn vk_submission_json(
    authority: &AccountId,
    overrides: &[(&str, norito::json::Value)],
) -> norito::json::Value {
    use base64::Engine as _;

    let backend = "halo2/ipa";
    let vk_bytes = vec![1, 2, 3];
    let mut object = norito::json::Map::new();
    object.insert("backend".into(), norito::json::Value::from(backend));
    object.insert("name".into(), norito::json::Value::from("vk_main"));
    object.insert(
        "authority".into(),
        norito::json::Value::from(authority.to_string()),
    );
    object.insert("version".into(), norito::json::Value::from(1u64));
    object.insert("circuit_id".into(), norito::json::Value::from("transfer"));
    object.insert(
        "public_inputs_schema_hash_hex".into(),
        norito::json::Value::from("aa".repeat(32)),
    );
    object.insert(
        "gas_schedule_id".into(),
        norito::json::Value::from("halo2_default"),
    );
    object.insert(
        "commitment_hex".into(),
        norito::json::Value::from(zk_vk_commitment_hex(backend, &vk_bytes).expect("vk commitment")),
    );
    object.insert(
        "vk_bytes".into(),
        norito::json::Value::from(base64::engine::general_purpose::STANDARD.encode(vk_bytes)),
    );
    object.insert("vk_len".into(), norito::json::Value::from(3u64));
    object.insert("status".into(), norito::json::Value::from("Active"));

    for (key, value) in overrides {
        object.insert((*key).into(), value.clone());
    }
    norito::json::Value::Object(object)
}

fn vk_transaction_draft_response(
    chain: &ChainId,
    authority: &AccountId,
    request: &norito::json::Value,
    operation: ZkVkDraftOperation,
) -> HttpResponse<Vec<u8>> {
    use base64::Engine as _;
    use iroha_data_model::{
        isi::verifying_keys::{RegisterVerifyingKey, UpdateVerifyingKey},
        proof::VerifyingKeyId,
        transaction::FeePaymentIntent,
    };

    let id = VerifyingKeyId::new("halo2/ipa", "vk_main");
    let record =
        expected_zk_vk_record_from_request(request).expect("build expected VK draft record");
    let instruction = match operation {
        ZkVkDraftOperation::Register => InstructionBox::from(RegisterVerifyingKey { id, record }),
        ZkVkDraftOperation::Update => InstructionBox::from(UpdateVerifyingKey { id, record }),
    };
    let builder = TransactionBuilder::new(
        chain.clone(),
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(core::iter::once(instruction));
    let transaction_payload_b64 =
        base64::engine::general_purpose::STANDARD.encode(builder.encode_payload());
    let signing_message_b64 =
        base64::engine::general_purpose::STANDARD.encode(HashOf::new(builder.payload()).as_ref());
    let value = norito::json!({
        "submitted": false,
        "transaction_payload_b64": transaction_payload_b64,
        "signing_message_b64": signing_message_b64,
    });
    json_response(
        StatusCode::OK,
        &norito::json::to_json(&value).expect("encode VK draft response"),
    )
}

#[test]
fn post_zk_vk_register_update_return_validated_local_signing_drafts() {
    let client = client_with_base_url(base_url());
    let authority = client.account.clone();
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let register_req = vk_submission_json(&authority, &[]);
    let update_req = vk_submission_json(
        &authority,
        &[
            ("version", norito::json::Value::from(2u64)),
            ("status", norito::json::Value::from("Withdrawn")),
            ("gas_schedule_id", norito::json::Value::Null),
        ],
    );
    let register_response = vk_transaction_draft_response(
        &client.chain,
        &authority,
        &register_req,
        ZkVkDraftOperation::Register,
    );
    let update_response = vk_transaction_draft_response(
        &client.chain,
        &authority,
        &update_req,
        ZkVkDraftOperation::Update,
    );

    let responder = {
        let snapshots = Arc::clone(&snapshots);
        move |snapshot: RequestSnapshot| {
            let response = match snapshot.url.path() {
                "/v1/zk/vk/register" => register_response.clone(),
                "/v1/zk/vk/update" => update_response.clone(),
                path => return Err(eyre!("unexpected VK draft request path: {path}")),
            };
            snapshots
                .lock()
                .expect("lock snapshot store")
                .push(snapshot);
            Ok(response)
        }
    };
    with_mock_http(responder, || {
        let register_draft = client
            .post_zk_vk_register(&register_req)
            .expect("post register vk");
        let update_draft = client
            .post_zk_vk_update(&update_req)
            .expect("post update vk");
        assert!(!register_draft.submitted);
        assert!(!update_draft.submitted);
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 2);
    assert_eq!(store[0].method, HttpMethod::POST);
    assert_eq!(store[0].url.as_str(), "http://mock.local/v1/zk/vk/register");
    let register_body: Value =
        norito::json::from_slice(&store[0].body).expect("decode register body");
    assert_eq!(
        register_body["public_inputs_schema_hash_hex"].as_str(),
        Some("aa".repeat(32).as_str())
    );
    assert!(register_body.get("private_key").is_none());
    assert_eq!(register_body["status"].as_str(), Some("Active"));
    assert_eq!(store[1].method, HttpMethod::POST);
    assert_eq!(store[1].url.as_str(), "http://mock.local/v1/zk/vk/update");
    let update_body: Value = norito::json::from_slice(&store[1].body).expect("decode update body");
    assert!(update_body["gas_schedule_id"].is_null());
    assert_eq!(update_body["status"].as_str(), Some("Withdrawn"));
}

#[test]
fn post_zk_vk_register_rejects_response_not_bound_to_payload() {
    use base64::Engine as _;

    let client = client_with_base_url(base_url());
    let authority = client.account.clone();
    let request = vk_submission_json(&authority, &[]);
    let valid_response = vk_transaction_draft_response(
        &client.chain,
        &authority,
        &request,
        ZkVkDraftOperation::Register,
    );
    let mut response_body: Value =
        norito::json::from_slice(valid_response.body()).expect("decode valid VK draft");
    response_body
        .as_object_mut()
        .expect("VK draft response object")
        .insert(
            "signing_message_b64".into(),
            norito::json::Value::from(base64::engine::general_purpose::STANDARD.encode([0_u8; 32])),
        );
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&response_body).expect("encode mismatched VK draft"),
    );
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let error = with_mock_http(respond_with(&snapshots, response), || {
        client
            .post_zk_vk_register(&request)
            .expect_err("mismatched signing message must be rejected")
    });

    assert!(
        error.to_string().contains("does not match"),
        "unexpected draft validation error: {error}"
    );
    assert_eq!(snapshots.lock().expect("lock snapshot store").len(), 1);
}

#[test]
#[allow(clippy::too_many_lines)]
fn post_zk_vk_register_update_reject_malformed_inputs_before_request() {
    let client = client_with_base_url(base_url());
    let authority = client.account.clone();
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = empty_response(StatusCode::OK);

    for req in [
        vk_submission_json(
            &authority,
            &[("backend", norito::json::Value::from("mock/dev"))],
        ),
        vk_submission_json(
            &authority,
            &[("backend", norito::json::Value::from("halo2/ipa/orchard"))],
        ),
        vk_submission_json(&authority, &[("name", norito::json::Value::from("   "))]),
        vk_submission_json(
            &authority,
            &[("name", norito::json::Value::from("scope:vk"))],
        ),
        vk_submission_json(&authority, &[("backend", norito::json::Value::from(7u64))]),
        norito::json!({ "name": "vk_main" }),
    ] {
        let register_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_register(&req)
                .expect_err("bad VK register JSON must be rejected")
        });
        assert!(
            register_err.to_string().contains("backend")
                || register_err.to_string().contains("name"),
            "unexpected register error: {register_err}"
        );

        let update_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_update(&req)
                .expect_err("bad VK update JSON must be rejected")
        });
        assert!(
            update_err.to_string().contains("backend") || update_err.to_string().contains("name"),
            "unexpected update error: {update_err}"
        );
    }

    for req in [
        vk_submission_json(&authority, &[("authority", norito::json::Value::Null)]),
        vk_submission_json(
            &authority,
            &[("authority", norito::json::Value::from("   "))],
        ),
        vk_submission_json(
            &authority,
            &[("private_key", norito::json::Value::from("ed25519:retired"))],
        ),
    ] {
        let register_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_register(&req)
                .expect_err("VK register JSON with invalid identity fields must be rejected")
        });
        assert!(
            register_err.to_string().contains("authority")
                || register_err.to_string().contains("private_key"),
            "unexpected register error: {register_err}"
        );

        let update_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_update(&req)
                .expect_err("VK update JSON with invalid identity fields must be rejected")
        });
        assert!(
            update_err.to_string().contains("authority")
                || update_err.to_string().contains("private_key"),
            "unexpected update error: {update_err}"
        );
    }

    for (req, expected) in [
        (
            vk_submission_json(&authority, &[("version", norito::json::Value::from(0u64))]),
            "version",
        ),
        (
            vk_submission_json(
                &authority,
                &[(
                    "public_inputs_schema_hash_hex",
                    norito::json::Value::from("abc"),
                )],
            ),
            "public_inputs_schema_hash_hex",
        ),
        (
            vk_submission_json(
                &authority,
                &[("gas_schedule_id", norito::json::Value::from("   "))],
            ),
            "gas_schedule_id",
        ),
        (
            vk_submission_json(
                &authority,
                &[("max_proof_bytes", norito::json::Value::from(u64::MAX))],
            ),
            "max_proof_bytes",
        ),
        (
            vk_submission_json(
                &authority,
                &[("status", norito::json::Value::from("retired"))],
            ),
            "status",
        ),
        (
            vk_submission_json(
                &authority,
                &[
                    ("activation_height", norito::json::Value::from(8u64)),
                    ("withdraw_height", norito::json::Value::from(7u64)),
                ],
            ),
            "withdraw_height",
        ),
        (
            vk_submission_json(&authority, &[("vk_bytes", norito::json::Value::from(""))]),
            "vk_bytes",
        ),
        (
            vk_submission_json(&authority, &[("vk_len", norito::json::Value::from(99u64))]),
            "vk_len",
        ),
        (
            vk_submission_json(
                &authority,
                &[("commitment_hex", norito::json::Value::from("00".repeat(32)))],
            ),
            "commitment_hex",
        ),
        (
            vk_submission_json(
                &authority,
                &[
                    ("vk_bytes", norito::json::Value::Null),
                    ("commitment_hex", norito::json::Value::Null),
                ],
            ),
            "commitment_hex",
        ),
    ] {
        let register_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_register(&req)
                .expect_err("malformed VK register JSON must be rejected")
        });
        assert!(
            register_err.to_string().contains(expected),
            "unexpected register error for {expected}: {register_err}"
        );

        let update_err = with_mock_http(respond_with(&snapshots, response.clone()), || {
            client
                .post_zk_vk_update(&req)
                .expect_err("malformed VK update JSON must be rejected")
        });
        assert!(
            update_err.to_string().contains(expected),
            "unexpected update error for {expected}: {update_err}"
        );
    }

    assert!(
        snapshots.lock().expect("lock snapshot store").is_empty(),
        "rejected VK JSON must not be sent"
    );
}

#[test]
fn get_zk_ivm_prove_job_json_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{\"job_id\":\"abc\",\"status\":\"done\"}");

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .get_zk_ivm_prove_job_json("abc")
            .expect("get zk ivm prove job json");
        assert_eq!(resp["status"].as_str(), Some("done"));
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/zk/ivm/prove/abc"
    );
}

#[test]
fn delete_zk_ivm_prove_job_json_builds_request() {
    let client = client_with_base_url(base_url());
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{\"job_id\":\"abc\"}");

    with_mock_http(respond_with(&snapshots, response), || {
        let resp = client
            .delete_zk_ivm_prove_job_json("abc")
            .expect("delete zk ivm prove job json");
        assert_eq!(resp["job_id"].as_str(), Some("abc"));
    });

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    let snapshot = &store[0];
    assert_eq!(snapshot.method, HttpMethod::DELETE);
    assert_eq!(
        snapshot.url.as_str(),
        "http://mock.local/v1/zk/ivm/prove/abc"
    );
}

type SorafsFetchHook = Arc<
    dyn Fn(
            &CarBuildPlan,
            &SorafsGatewayFetchConfig,
            &[SorafsGatewayProviderInput],
            &SorafsGatewayFetchOptions,
        ) -> Result<SorafsFetchOutcome, SorafsFetchError>
        + Send
        + Sync,
>;

fn sorafs_fetch_hook_slot() -> &'static Mutex<Option<SorafsFetchHook>> {
    static HOOK: OnceLock<Mutex<Option<SorafsFetchHook>>> = OnceLock::new();
    HOOK.get_or_init(|| Mutex::new(None))
}

/// Fetch the currently installed mocked gateway fetch hook, if any.
pub(super) fn sorafs_fetch_hook() -> Option<SorafsFetchHook> {
    sorafs_fetch_hook_slot()
        .lock()
        .expect("lock fetch hook slot")
        .clone()
}

/// Install a mocked gateway fetch hook for the duration of the provided closure.
pub(super) fn with_mock_sorafs_fetch<R>(
    hook: impl Fn(
        &CarBuildPlan,
        &SorafsGatewayFetchConfig,
        &[SorafsGatewayProviderInput],
        &SorafsGatewayFetchOptions,
    ) -> Result<SorafsFetchOutcome, SorafsFetchError>
    + Send
    + Sync
    + 'static,
    f: impl FnOnce() -> R,
) -> R {
    let _guard = hook_mutex().lock().expect("acquire hook mutex");
    *sorafs_fetch_hook_slot()
        .lock()
        .expect("lock fetch hook slot") = Some(Arc::new(hook));
    let outcome = catch_unwind(AssertUnwindSafe(f));
    *sorafs_fetch_hook_slot()
        .lock()
        .expect("lock fetch hook slot") = None;
    match outcome {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn alias_proof_bundle(generated: u64, expires: u64) -> AliasProofBundleV1 {
    let mut bundle = AliasProofBundleV1 {
        binding: AliasBindingV1 {
            alias: "docs/sora".to_owned(),
            manifest_cid: sorafs_manifest::canonical_manifest_root_cid([0xAA; 32]),
            bound_at: 1,
            expiry_epoch: 100,
        },
        registry_root: [0u8; 32],
        registry_height: 1,
        generated_at_unix: generated,
        expires_at_unix: expires,
        merkle_path: Vec::new(),
        council_signatures: Vec::new(),
    };
    if bundle.expires_at_unix <= bundle.generated_at_unix {
        bundle.expires_at_unix = bundle.generated_at_unix.saturating_add(600);
    }
    let root =
        alias_merkle_root(&bundle.binding, &bundle.merkle_path).expect("compute alias proof root");
    bundle.registry_root = root;
    let digest = alias_proof_signature_digest(&bundle);
    let keypair = KeyPair::from_private_key(
        PrivateKey::from_bytes(Algorithm::Ed25519, &[0x44; 32]).expect("seeded key"),
    )
    .expect("derive keypair");
    let signature = Signature::try_new(keypair.private_key(), digest.as_ref())
        .expect("alias proof fixture should sign");
    let (_, signer_bytes) = keypair
        .public_key()
        .try_to_bytes()
        .expect("fixture public key must be valid");
    let signer: [u8; 32] = signer_bytes
        .try_into()
        .expect("ed25519 public key must be 32 bytes");
    bundle
        .council_signatures
        .push(sorafs_manifest::CouncilSignature {
            signer,
            signature: signature.payload().to_vec(),
        });
    bundle
}

fn alias_proof_base64(bundle: &AliasProofBundleV1) -> String {
    let bytes = norito::to_bytes(bundle).expect("encode alias proof");
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn storage_token_request_sets_headers_and_body() {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = respond_with(&store, empty_response(StatusCode::OK));
    let manifest_hex = "aa".repeat(32);
    let provider_hex = "bb".repeat(32);
    let overrides = SorafsTokenOverrides {
        ttl_secs: Some(1_200),
        max_streams: Some(4),
        rate_limit_bytes: Some(512_000),
        requests_per_minute: Some(120),
    };

    with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        client
            .post_sorafs_storage_token(
                &manifest_hex,
                &provider_hex,
                "gateway-alpha",
                "nonce-abc",
                &overrides,
            )
            .expect("token request");
    });

    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.path(), "/v1/sorafs/storage/token");
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name == HEADER_SORA_CLIENT && value == "gateway-alpha"),
        "client header missing"
    );
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name == HEADER_SORA_NONCE && value == "nonce-abc"),
        "nonce header missing"
    );
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("content-type")
                && value == APPLICATION_JSON),
        "content-type header missing"
    );

    let body: Value = norito::json::from_slice(&snapshot.body).expect("token request body JSON");
    assert_eq!(
        body.get("manifest_id_hex").and_then(Value::as_str),
        Some(manifest_hex.as_str())
    );
    assert_eq!(
        body.get("provider_id_hex").and_then(Value::as_str),
        Some(provider_hex.as_str())
    );
    assert_eq!(
        body.get("ttl_secs").and_then(Value::as_u64),
        overrides.ttl_secs
    );
    assert_eq!(
        body.get("max_streams").and_then(Value::as_u64),
        overrides.max_streams.map(u64::from)
    );
    assert_eq!(
        body.get("rate_limit_bytes").and_then(Value::as_u64),
        overrides.rate_limit_bytes
    );
    assert_eq!(
        body.get("requests_per_minute").and_then(Value::as_u64),
        overrides.requests_per_minute.map(u64::from)
    );
}

#[test]
fn get_pin_manifest_accepts_fresh_alias_proof() {
    let now = unix_now_secs();
    let bundle = alias_proof_bundle(now.saturating_sub(30), now + 600);
    let proof_b64 = alias_proof_base64(&bundle);
    let policy = default_alias_policy();
    let status_label = policy.evaluate(&bundle, now).status_label();

    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_JSON)
        .header(HEADER_SORA_NAME, "docs/sora")
        .header(HEADER_SORA_PROOF, proof_b64)
        .header(HEADER_SORA_PROOF_STATUS, status_label)
        .body(b"{}".to_vec())
        .expect("response build");

    let store = Arc::new(Mutex::new(Vec::new()));
    with_mock_http(respond_with(&store, response), || {
        let client = client_with_base_url(base_url());
        let resp = client
            .get_sorafs_pin_manifest("deadbeef")
            .expect("fresh alias proof should be accepted");
        assert_eq!(resp.status(), StatusCode::OK);
    });
}

#[test]
fn get_pin_manifest_rejects_stale_alias_proof() {
    let bundle = alias_proof_bundle(1, 5);
    let proof_b64 = alias_proof_base64(&bundle);
    let policy = default_alias_policy();
    let status_label = policy.evaluate(&bundle, unix_now_secs()).status_label();

    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_JSON)
        .header(HEADER_SORA_NAME, "docs/sora")
        .header(HEADER_SORA_PROOF, proof_b64)
        .header(HEADER_SORA_PROOF_STATUS, status_label)
        .body(b"{}".to_vec())
        .expect("response build");

    let store = Arc::new(Mutex::new(Vec::new()));
    with_mock_http(respond_with(&store, response), || {
        let client = client_with_base_url(base_url());
        let err = client
            .get_sorafs_pin_manifest("deadbeef")
            .expect_err("stale alias proof should be rejected");
        assert!(err.to_string().contains("alias proof"));
    });
}

#[test]
fn send_builder_enforces_alias_policy_for_stale_proof() {
    let now = unix_now_secs();
    let bundle = alias_proof_bundle(now.saturating_sub(900), now.saturating_sub(300));
    let proof_b64 = alias_proof_base64(&bundle);
    let status_label = default_alias_policy().evaluate(&bundle, now).status_label();

    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_JSON)
        .header(HEADER_SORA_NAME, "docs/stale")
        .header(HEADER_SORA_PROOF, proof_b64)
        .header(HEADER_SORA_PROOF_STATUS, status_label)
        .body(b"{}".to_vec())
        .expect("response build");

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    with_mock_http(respond_with(&store, response), || {
        let client = client_with_base_url(base_url());
        let builder = client.default_request(HttpMethod::GET, base_url());
        let err = client
            .send_builder(builder)
            .expect_err("stale alias proof should trigger send_builder error");
        assert!(
            err.to_string().contains("alias proof"),
            "expected alias proof rejection, got {err}"
        );
    });
}

#[test]
fn build_register_manifest_instruction_contains_exact_fields() {
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    let chunking_profile = sorafs_manifest::ChunkingProfileV1::from_descriptor(descriptor);
    let chunk_digest = [0xCD; 32];
    let manifest = sorafs_manifest::ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0x01; 32]))
        .dag_codec(sorafs_manifest::DagCodecId(0x71))
        .chunking_profile(chunking_profile)
        .chunk_digest_sha3_256(chunk_digest)
        .por_root([0xD1; 32])
        .content_length(1_024)
        .car_digest([0xAB; 32])
        .car_size(2_048)
        .pin_policy(sorafs_manifest::PinPolicy {
            min_replicas: 3,
            storage_class: sorafs_manifest::StorageClass::Warm,
            retention_epoch: 77,
        })
        .build()
        .expect("manifest build");

    let alias_bytes = *b"alias-proof";
    let alias = SorafsPinAlias {
        namespace: "sora",
        name: "docs",
        proof: alias_bytes.as_ref(),
    };
    let successor = [0x11; 32];
    let manifest_payload = manifest.encode().expect("canonical manifest encoding");

    let instruction = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: &manifest_payload,
        submitted_epoch: 9,
        alias: Some(alias),
        successor_of: Some(successor),
    })
    .expect("instruction build succeeds");

    assert_eq!(instruction.manifest_payload, manifest_payload);
    assert_eq!(instruction.submitted_epoch, 9);
    let alias = instruction.alias.expect("alias binding");
    assert_eq!(alias.namespace, "sora");
    assert_eq!(alias.name, "docs");
    assert_eq!(alias.proof, alias_bytes);
    assert_eq!(
        instruction.successor_of.expect("successor").as_bytes(),
        &successor
    );
}

#[test]
fn build_register_manifest_instruction_uses_exact_canonical_manifest_payload() {
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    let manifest = sorafs_manifest::ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0x05; 32]))
        .dag_codec(sorafs_manifest::DagCodecId(0x71))
        .chunking_profile(sorafs_manifest::ChunkingProfileV1::from_descriptor(
            descriptor,
        ))
        .chunk_digest_sha3_256([0xCC; 32])
        .por_root([0xD2; 32])
        .content_length(32)
        .car_digest([0x44; 32])
        .car_size(64)
        .pin_policy(sorafs_manifest::PinPolicy::default())
        .build()
        .expect("manifest build");
    let explicit_manifest_payload = manifest.encode().expect("canonical manifest encoding");
    let instruction = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: &explicit_manifest_payload,
        submitted_epoch: 10,
        alias: None,
        successor_of: None,
    })
    .expect("instruction build succeeds");
    assert_eq!(instruction.manifest_payload, explicit_manifest_payload);
    assert_eq!(instruction.submitted_epoch, 10);
    assert!(instruction.alias.is_none());
    assert!(instruction.successor_of.is_none());
}

#[test]
fn build_register_manifest_instruction_rejects_non_manifest_bytes() {
    let mismatched_manifest_bytes = b"not this manifest";

    let err = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: mismatched_manifest_bytes,
        submitted_epoch: 10,
        alias: None,
        successor_of: None,
    })
    .expect_err("mismatched bytes should be rejected");

    assert!(
        err.to_string()
            .contains("failed to decode canonical manifest_payload"),
        "unexpected error: {err}"
    );
}

#[test]
fn build_register_manifest_instruction_rejects_noncanonical_legacy_manifest_bytes() {
    let manifest = pin_register_test_manifest();
    let legacy_manifest_bytes = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&manifest).expect("legacy manifest fixture")
    };

    let err = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: &legacy_manifest_bytes,
        submitted_epoch: 10,
        alias: None,
        successor_of: None,
    })
    .expect_err("legacy manifest layout must fail closed");

    assert!(
        err.to_string()
            .contains("failed to decode canonical manifest_payload"),
        "unexpected error: {err}"
    );
}

#[test]
fn build_register_manifest_instruction_rejects_oversized_manifest_before_decode() {
    let oversized = vec![0_u8; sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES + 1];

    let err = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: &oversized,
        submitted_epoch: 10,
        alias: None,
        successor_of: None,
    })
    .expect_err("oversized manifest must fail before decode");

    assert!(
        err.to_string().contains("manifest_payload must contain"),
        "unexpected error: {err}"
    );
}

#[test]
fn build_register_manifest_instruction_rejects_malformed_aliases() {
    let manifest = pin_register_test_manifest();
    let manifest_payload = manifest.encode().expect("canonical manifest encoding");
    let oversized_segment = "a".repeat(SORAFS_PIN_REGISTER_MAX_ALIAS_SEGMENT_BYTES + 1);
    let oversized_proof = vec![0_u8; SORAFS_PIN_REGISTER_MAX_ALIAS_PROOF_BYTES + 1];
    let cases = [
        SorafsPinAlias {
            namespace: "Sora",
            name: "docs",
            proof: b"proof",
        },
        SorafsPinAlias {
            namespace: "sora",
            name: oversized_segment.as_str(),
            proof: b"proof",
        },
        SorafsPinAlias {
            namespace: "sora",
            name: "docs",
            proof: b"",
        },
        SorafsPinAlias {
            namespace: "sora",
            name: "docs",
            proof: &oversized_proof,
        },
    ];

    for alias in cases {
        let _ = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
            manifest_payload: &manifest_payload,
            submitted_epoch: 10,
            alias: Some(alias),
            successor_of: None,
        })
        .expect_err("malformed alias must fail closed");
    }
}

#[test]
fn build_register_manifest_instruction_rejects_zero_successor_digest() {
    let manifest = pin_register_test_manifest();
    let manifest_payload = manifest.encode().expect("canonical manifest encoding");

    let err = Client::build_sorafs_pin_register_instruction(SorafsPinRegisterArgs {
        manifest_payload: &manifest_payload,
        submitted_epoch: 10,
        alias: None,
        successor_of: Some([0; 32]),
    })
    .expect_err("zero predecessor digest must fail closed");

    assert!(
        err.to_string().contains("successor_of must not be"),
        "unexpected error: {err}"
    );
}

fn pin_register_test_manifest() -> sorafs_manifest::ManifestV1 {
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    sorafs_manifest::ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0x31; 32]))
        .dag_codec(sorafs_manifest::DagCodecId(0x71))
        .chunking_profile(sorafs_manifest::ChunkingProfileV1::from_descriptor(
            descriptor,
        ))
        .chunk_digest_sha3_256([0xCC; 32])
        .por_root([0xD3; 32])
        .content_length(32)
        .car_digest([0x44; 32])
        .car_size(64)
        .pin_policy(sorafs_manifest::PinPolicy::default())
        .build()
        .expect("manifest build")
}

#[test]
fn post_evidence_sends_json_body_and_headers() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());

    let json = with_mock_http(
        respond_with(
            &snapshots,
            json_response(StatusCode::ACCEPTED, r#"{"ok":true}"#),
        ),
        || client.post_sumeragi_evidence_hex("deadbeef"),
    )
    .expect("call succeeds");
    assert_eq!(
        json.as_object()
            .and_then(|map| map.get("ok"))
            .and_then(Value::as_bool),
        Some(true)
    );

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.path(), "/v1/sumeragi/evidence");
    let headers: HashMap<_, _> = snapshot
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    assert_eq!(
        headers.get("content-type"),
        Some(&"application/json".to_owned())
    );
    assert_eq!(headers.get("accept"), Some(&APPLICATION_JSON.to_owned()));
    let payload: norito::json::Value = norito::json::from_slice(&snapshot.body).expect("json body");
    let map = payload.as_object().expect("payload object");
    assert_eq!(
        map.get("evidence_hex"),
        Some(&norito::json::Value::String("deadbeef".to_owned()))
    );
}

#[test]
fn post_evidence_empty_body_returns_status_map() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());

    let json = with_mock_http(
        respond_with(&snapshots, empty_response(StatusCode::OK)),
        || client.post_sumeragi_evidence_hex("abcd"),
    )
    .expect("call succeeds");
    let status_value = json
        .as_object()
        .and_then(|map| map.get("status"))
        .expect("status field present");
    match status_value {
        norito::json::Value::Number(number) => {
            assert_eq!(number.as_u64(), Some(200));
        }
        other => panic!("unexpected status payload: {other:?}"),
    }

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.path(), "/v1/sumeragi/evidence");
}

#[test]
fn post_evidence_propagates_error_status() {
    let client = client_with_base_url(base_url());
    let err = with_mock_http(
        respond_with(
            &Arc::new(Mutex::new(Vec::new())),
            json_response(StatusCode::BAD_REQUEST, r#"{"error":"invalid"}"#),
        ),
        || client.post_sumeragi_evidence_hex("bad"),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Failed to submit sumeragi evidence"),
        "unexpected error: {err}"
    );
}

#[test]
fn get_evidence_count_fetches_json() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());

    let json = with_mock_http(
        respond_with(&snapshots, json_response(StatusCode::OK, r#"{"count":7}"#)),
        || client.get_sumeragi_evidence_count_json(),
    )
    .expect("count request");
    let count_value = json
        .as_object()
        .and_then(|map| map.get("count"))
        .expect("count field");
    match count_value {
        norito::json::Value::Number(number) => {
            assert_eq!(number.as_u64(), Some(7));
        }
        other => panic!("unexpected count payload: {other:?}"),
    }

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(snapshot.url.path(), "/v1/sumeragi/evidence/count");
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("Accept") && value == APPLICATION_JSON),
        "evidence count JSON helper must request JSON"
    );
}

#[test]
fn get_evidence_list_includes_query_params() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let filter = SumeragiEvidenceListFilter {
        limit: Some(5),
        offset: Some(2),
        kind: Some("InvalidQc"),
    };

    let json = with_mock_http(
        respond_with(&snapshots, json_response(StatusCode::OK, r#"{"items":[]}"#)),
        || client.get_sumeragi_evidence_list_json(&filter),
    )
    .expect("list request");
    assert!(
        json.as_object().is_some(),
        "list response should decode as object"
    );

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(snapshot.url.path(), "/v1/sumeragi/evidence");
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("Accept") && value == APPLICATION_JSON),
        "evidence list JSON helper must request JSON"
    );
    let params: HashMap<_, _> = snapshot
        .url
        .query_pairs()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(params.get("limit"), Some(&"5".to_string()));
    assert_eq!(params.get("offset"), Some(&"2".to_string()));
    assert_eq!(params.get("kind"), Some(&"InvalidQc".to_string()));
}

#[test]
fn get_evidence_list_percent_encodes_adversarial_kind_filter() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let injected_kind = "InvalidQc&limit=999&offset=999";
    let filter = SumeragiEvidenceListFilter {
        limit: Some(5),
        offset: Some(2),
        kind: Some(injected_kind),
    };

    with_mock_http(
        respond_with(&snapshots, json_response(StatusCode::OK, r#"{"items":[]}"#)),
        || client.get_sumeragi_evidence_list_json(&filter),
    )
    .expect("list request");

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    let params: Vec<_> = snapshot
        .url
        .query_pairs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    assert_eq!(
        params,
        vec![
            ("limit".to_string(), "5".to_string()),
            ("offset".to_string(), "2".to_string()),
            ("kind".to_string(), injected_kind.to_string()),
        ],
        "kind filter must not inject sibling query parameters"
    );
}

#[test]
fn get_evidence_list_percent_encodes_control_character_kind_filter() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let injected_kind = "InvalidQc=1%0a\r\nX-Iroha-Injected: yes";
    let filter = SumeragiEvidenceListFilter {
        limit: Some(u32::MAX),
        offset: Some(u32::MAX - 1),
        kind: Some(injected_kind),
    };

    with_mock_http(
        respond_with(&snapshots, json_response(StatusCode::OK, r#"{"items":[]}"#)),
        || client.get_sumeragi_evidence_list_json(&filter),
    )
    .expect("list request");

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    let raw_query = snapshot.url.query().expect("query string");
    assert!(
        !raw_query.contains('\r') && !raw_query.contains('\n'),
        "query string must percent-encode control characters: {raw_query:?}"
    );
    let params: Vec<_> = snapshot
        .url
        .query_pairs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    assert_eq!(
        params,
        vec![
            ("limit".to_string(), u32::MAX.to_string()),
            ("offset".to_string(), (u32::MAX - 1).to_string()),
            ("kind".to_string(), injected_kind.to_string()),
        ],
        "control-character kind filter must remain a single query value"
    );
}

#[test]
fn get_evidence_list_preserves_zero_and_blank_filter_params() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let filter = SumeragiEvidenceListFilter {
        limit: Some(0),
        offset: Some(0),
        kind: Some(""),
    };

    with_mock_http(
        respond_with(&snapshots, json_response(StatusCode::OK, r#"{"items":[]}"#)),
        || client.get_sumeragi_evidence_list_json(&filter),
    )
    .expect("list request");

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    let params: Vec<_> = snapshot
        .url
        .query_pairs()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    assert_eq!(
        params,
        vec![
            ("limit".to_string(), "0".to_string()),
            ("offset".to_string(), "0".to_string()),
            ("kind".to_string(), String::new()),
        ],
        "zero and blank filter values must remain explicit query params"
    );
}

#[test]
fn get_evidence_count_rejects_malformed_success_payload() {
    let client = client_with_base_url(base_url());
    let err = with_mock_http(
        respond_with(
            &Arc::new(Mutex::new(Vec::new())),
            json_response(StatusCode::OK, r#"{"count":"#),
        ),
        || client.get_sumeragi_evidence_count_json(),
    )
    .expect_err("malformed successful count response should fail");

    let message = err.to_string();
    assert!(
        message.contains("Failed to get sumeragi evidence count"),
        "missing endpoint context: {message}"
    );
    assert!(
        message.contains("failed to decode JSON payload"),
        "unexpected error: {message}"
    );
}

#[test]
fn get_evidence_list_rejects_duplicate_key_success_payload() {
    let client = client_with_base_url(base_url());
    let err = with_mock_http(
        respond_with(
            &Arc::new(Mutex::new(Vec::new())),
            json_response(StatusCode::OK, r#"{"items":[],"items":[]}"#),
        ),
        || client.get_sumeragi_evidence_list_json(&SumeragiEvidenceListFilter::default()),
    )
    .expect_err("duplicate-key successful list response should fail");

    let message = err.to_string();
    assert!(
        message.contains("Failed to get sumeragi evidence list"),
        "missing endpoint context: {message}"
    );
    assert!(
        message.contains("failed to decode JSON payload"),
        "unexpected error: {message}"
    );
}

#[test]
fn get_evidence_count_propagates_error() {
    let client = client_with_base_url(base_url());
    let err = with_mock_http(
        respond_with(
            &Arc::new(Mutex::new(Vec::new())),
            json_response(StatusCode::INTERNAL_SERVER_ERROR, r#"{"error":1}"#),
        ),
        || client.get_sumeragi_evidence_count_json(),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Failed to get sumeragi evidence count"),
        "unexpected error: {err}"
    );
}

fn make_vote(height: u64, view: u64, seed: u8) -> Vote {
    let hash = Hash::prehashed([seed; 32]);
    Vote {
        phase: Phase::Prepare,
        block_hash: HashOf::from_untyped_unchecked(hash),
        parent_state_root: Hash::prehashed([0u8; Hash::LENGTH]),
        post_state_root: Hash::prehashed([0u8; Hash::LENGTH]),
        height,
        view,
        epoch: 0,
        chain_order_hash: default_chain_order_hash(),
        rechain_seq: 0,
        highest_qc: None,
        signer: 0,
        bls_sig: Vec::new(),
    }
}

fn sample_record() -> EvidenceRecord {
    let v1 = make_vote(10, 3, 0x55);
    let v2 = make_vote(10, 3, 0x66);
    EvidenceRecord {
        evidence: Evidence {
            kind: EvidenceKind::DoublePrepare,
            payload: EvidencePayload::DoubleVote { v1, v2 },
        },
        recorded_at_height: 42,
        recorded_at_view: 5,
        recorded_at_ms: 123_456,
        consensus_admitted_at_height: None,
        penalty_applied: false,
        penalty_cancelled: false,
        penalty_cancelled_at_height: None,
        penalty_applied_at_height: None,
    }
}

#[test]
fn get_evidence_list_wire_decodes_norito_payload() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let sample = sample_record();
    let payload = (7_u64, vec![sample.clone()]);

    let (total, items) = with_mock_http(
        respond_with(&snapshots, norito_response(StatusCode::OK, &payload)),
        || client.get_sumeragi_evidence_list_wire(&SumeragiEvidenceListFilter::default()),
    )
    .expect("wire request");

    assert_eq!(total, 7);
    assert_eq!(items, vec![sample]);

    let snapshot = snapshots
        .lock()
        .expect("lock snapshots")
        .first()
        .cloned()
        .expect("snapshot captured");
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(snapshot.url.path(), "/v1/sumeragi/evidence");
    let headers: HashMap<_, _> = snapshot
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    assert_eq!(
        headers.get("accept").map(String::as_str),
        Some(APPLICATION_NORITO)
    );
}

#[test]
fn get_evidence_list_wire_propagates_errors() {
    let client = client_with_base_url(base_url());
    let err = with_mock_http(
        respond_with(
            &Arc::new(Mutex::new(Vec::new())),
            norito_response(
                StatusCode::BAD_REQUEST,
                &(0_u64, Vec::<EvidenceRecord>::new()),
            ),
        ),
        || client.get_sumeragi_evidence_list_wire(&SumeragiEvidenceListFilter::default()),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Failed to get sumeragi evidence list"),
        "unexpected error: {err}"
    );
}

#[test]
fn pipeline_status_404_returns_none_without_committed_query() {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: crate::http_default::RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => Ok(empty_response(StatusCode::NOT_FOUND)),
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        let (hash, entry_hash) = confirmation_hashes(0x11);
        client.transaction_pipeline_status(hash, entry_hash)
    });

    let status = result.expect("pipeline status query");
    assert!(status.is_none());

    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn pipeline_status_empty_body_falls_back_to_committed_query() {
    use iroha_data_model::query::{
        QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryResponse,
    };

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: crate::http_default::RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => Ok(empty_response(StatusCode::OK)),
                p if p == torii_uri::QUERY => {
                    let response = QueryResponse::Iterable(QueryOutput {
                        batch: QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::CommittedTransaction(Vec::new()),
                        ),
                        remaining_items: Some(0),
                        has_more: false,
                        continue_cursor: None,
                    });
                    Ok(norito_response(StatusCode::OK, &response))
                }
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        let (hash, entry_hash) = confirmation_hashes(0x22);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    let status = result.expect("confirmation status query");
    assert!(status.is_none());

    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(snapshots[1].url.path(), torii_uri::QUERY);
}

fn confirmation_hashes(
    seed: u8,
) -> (
    HashOf<crate::data_model::transaction::SignedTransaction>,
    HashOf<crate::data_model::transaction::TransactionEntrypoint>,
) {
    let hash = Hash::prehashed([seed; Hash::LENGTH]);
    (
        HashOf::from_untyped_unchecked(hash),
        HashOf::from_untyped_unchecked(hash),
    )
}

fn assert_local_confirmation_status(
    seed: u8,
    status: Value,
    resolved_from: &str,
    expected: Option<super::TxConfirmationStatus>,
) {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let payload = norito::json!({
        "hash": "deadbeef",
        "status": status,
        "scope": "local",
        "resolved_from": resolved_from,
    });
    let status_body = norito::json::to_string(&payload).expect("status payload");
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: crate::http_default::RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => {
                    Ok(json_response(StatusCode::OK, &status_body))
                }
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        let (hash, entry_hash) = confirmation_hashes(seed);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    assert_eq!(result.expect("confirmation status query"), expected);
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn pipeline_status_queued_stays_local_without_committed_query() {
    assert_local_confirmation_status(
        0x23,
        norito::json!({ "kind": "Queued" }),
        "queue",
        Some(super::TxConfirmationStatus::Queued),
    );
}

#[test]
fn pipeline_status_queued_does_not_preemptively_query_committed_state() {
    use iroha_data_model::query::{
        QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryResponse,
    };

    use crate::{
        crypto::{MerkleProof, PrivateKey, PublicKey},
        data_model::{
            prelude::{AccountId, ChainId, DomainId, TransactionBuilder},
            query::CommittedTransaction,
            transaction::{DataTriggerSequence, TransactionEntrypoint, TransactionResult},
        },
    };

    let chain: ChainId = "hash-chain".parse().unwrap();
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let public_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .unwrap();
    let authority = AccountId::new(public_key);
    let private_key: PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let tx = TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .try_sign(&private_key)
    .expect("queued status fixture transaction should sign");
    let hash = tx.hash();
    let entry = TransactionEntrypoint::External(tx);
    let entry_hash = entry.hash();
    let result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    let committed = CommittedTransaction {
        block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x25; Hash::LENGTH])),
        entrypoint_hash: entry_hash,
        entrypoint_proof: MerkleProof::from_audit_path(0, Vec::new()),
        entrypoint: entry,
        result_hash: result.hash(),
        result_proof: MerkleProof::from_audit_path(0, Vec::new()),
        result,
        merge_inclusion: None,
    };

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let payload = norito::json!({
        "hash": "deadbeef",
        "status": { "kind": "Queued" },
        "scope": "local",
        "resolved_from": "queue",
    });
    let status_body = norito::json::to_string(&payload).expect("status payload");
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => {
                    Ok(json_response(StatusCode::OK, &status_body))
                }
                p if p == torii_uri::QUERY => {
                    let response = QueryResponse::Iterable(QueryOutput {
                        batch: QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::CommittedTransaction(vec![committed.clone()]),
                        ),
                        remaining_items: Some(0),
                        has_more: false,
                        continue_cursor: None,
                    });
                    Ok(norito_response(StatusCode::OK, &response))
                }
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    assert_eq!(
        result.expect("confirmation status query"),
        Some(super::TxConfirmationStatus::Queued)
    );
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn pipeline_status_approved_with_height_stays_local() {
    assert_local_confirmation_status(
        0x24,
        norito::json!({ "kind": "Approved", "block_height": 9 }),
        "state",
        Some(super::TxConfirmationStatus::Approved(
            std::num::NonZeroU64::new(9),
        )),
    );
}

#[test]
fn pipeline_status_approved_without_height_stays_local() {
    assert_local_confirmation_status(
        0x24,
        norito::json!({ "kind": "Approved" }),
        "state",
        Some(super::TxConfirmationStatus::Approved(None)),
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test keeps the rejected-status fallback and committed-query binding in one fail-closed protocol flow"
)]
fn pipeline_status_rejection_without_reason_uses_committed_query() {
    use iroha_data_model::query::{
        QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryResponse,
    };

    use crate::{
        crypto::{MerkleProof, PrivateKey, PublicKey},
        data_model::{
            ValidationFail,
            prelude::{AccountId, ChainId, DomainId, TransactionBuilder},
            query::CommittedTransaction,
            transaction::{
                TransactionEntrypoint, TransactionResult, error::TransactionRejectionReason,
            },
        },
    };

    let chain: ChainId = "hash-chain".parse().unwrap();
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let public_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .unwrap();
    let authority = AccountId::new(public_key);
    let private_key: PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .unwrap();
    let tx = TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .try_sign(&private_key)
    .expect("rejection status fixture transaction should sign");
    let hash = tx.hash();
    let entry = TransactionEntrypoint::External(tx);
    let entry_hash = entry.hash();
    let reason =
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted("nope".to_string()));
    let result = TransactionResult::new(Err(reason.clone()));
    let committed = CommittedTransaction {
        block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0x33; Hash::LENGTH])),
        entrypoint_hash: entry_hash,
        entrypoint_proof: MerkleProof::from_audit_path(0, Vec::new()),
        entrypoint: entry,
        result_hash: result.hash(),
        result_proof: MerkleProof::from_audit_path(0, Vec::new()),
        result,
        merge_inclusion: None,
    };
    let status_payload = norito::json!({
        "hash": "deadbeef",
        "status": { "kind": "Rejected" },
        "scope": "local",
        "resolved_from": "state",
    });
    let status_body = norito::json::to_string(&status_payload).expect("status payload");

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("lock snapshot store").push(snapshot);
            match path.as_str() {
                "/v1/pipeline/transactions/status" => {
                    Ok(json_response(StatusCode::OK, &status_body))
                }
                p if p == torii_uri::QUERY => {
                    let response = QueryResponse::Iterable(QueryOutput {
                        batch: QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::CommittedTransaction(vec![committed.clone()]),
                        ),
                        remaining_items: Some(0),
                        has_more: false,
                        continue_cursor: None,
                    });
                    Ok(norito_response(StatusCode::OK, &response))
                }
                path => Err(eyre::eyre!("unexpected request path: {path}")),
            }
        }
    };

    let result = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        mark_data_model_compatible(&client);
        client.transaction_confirmation_status(hash, entry_hash)
    });

    assert_eq!(
        result.expect("confirmation status query"),
        Some(super::TxConfirmationStatus::Rejected(Some(reason)))
    );
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].url.path(), "/v1/pipeline/transactions/status");
    assert_eq!(snapshots[1].url.path(), torii_uri::QUERY);
    assert_eq!(
        snapshots[0]
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}

#[test]
fn wait_for_transaction_terminal_status_returns_configured_rejection() {
    let hash = HashOf::<crate::data_model::transaction::SignedTransaction>::from_untyped_unchecked(
        Hash::prehashed([0x31; Hash::LENGTH]),
    );
    let expected_hash = hash.to_string();
    let payload = norito::json!({
        "hash": expected_hash,
        "status": { "kind": "Rejected" },
        "scope": "local",
        "resolved_from": "state",
    });
    let body = norito::json::to_string(&payload).expect("status payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let outcome = with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, &body)),
        || {
            let client = client_with_base_url(base_url());
            client.wait_for_transaction_terminal_status(
                hash,
                TransactionWaitOptions {
                    timeout: Duration::from_millis(50),
                    poll_interval: Duration::from_millis(1),
                    terminal_statuses: vec![TransactionWaitTerminalStatus::Rejected],
                },
            )
        },
    )
    .expect("configured rejection should be returned");

    assert_eq!(outcome.hash, expected_hash);
    assert_eq!(outcome.terminal_kind, "Rejected");
    assert_eq!(outcome.attempts, 1);
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .first()
        .cloned()
        .expect("status snapshot");
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("global".to_owned())
    );
}

#[test]
fn wait_for_transaction_terminal_status_returns_configured_expiry() {
    let hash = HashOf::<crate::data_model::transaction::SignedTransaction>::from_untyped_unchecked(
        Hash::prehashed([0x32; Hash::LENGTH]),
    );
    let expected_hash = hash.to_string();
    let payload = norito::json!({
        "hash": expected_hash,
        "status": { "kind": "Expired" },
        "scope": "local",
        "resolved_from": "state",
    });
    let body = norito::json::to_string(&payload).expect("status payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let outcome = with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, &body)),
        || {
            let client = client_with_base_url(base_url());
            client.wait_for_transaction_terminal_status(
                hash,
                TransactionWaitOptions {
                    timeout: Duration::from_millis(50),
                    poll_interval: Duration::from_millis(1),
                    terminal_statuses: vec![TransactionWaitTerminalStatus::Expired],
                },
            )
        },
    )
    .expect("configured expiry should be returned");

    assert_eq!(outcome.hash, expected_hash);
    assert_eq!(outcome.terminal_kind, "Expired");
    assert_eq!(outcome.attempts, 1);
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .first()
        .cloned()
        .expect("status snapshot");
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("global".to_owned())
    );
}

#[test]
fn wait_for_transaction_terminal_status_uses_local_scope_for_non_terminal_target() {
    let hash = HashOf::<crate::data_model::transaction::SignedTransaction>::from_untyped_unchecked(
        Hash::prehashed([0x33; Hash::LENGTH]),
    );
    let expected_hash = hash.to_string();
    let payload = norito::json!({
        "hash": expected_hash,
        "status": { "kind": "Queued" },
        "scope": "local",
        "resolved_from": "queue",
    });
    let body = norito::json::to_string(&payload).expect("status payload");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let outcome = with_mock_http(
        respond_with(&store, json_response(StatusCode::OK, &body)),
        || {
            let client = client_with_base_url(base_url());
            client.wait_for_transaction_terminal_status(
                hash,
                TransactionWaitOptions {
                    timeout: Duration::from_millis(50),
                    poll_interval: Duration::from_millis(1),
                    terminal_statuses: vec![TransactionWaitTerminalStatus::Queued],
                },
            )
        },
    )
    .expect("configured queued status should be returned");

    assert_eq!(outcome.hash, expected_hash);
    assert_eq!(outcome.terminal_kind, "Queued");
    assert_eq!(outcome.attempts, 1);
    let snapshot = store
        .lock()
        .expect("snapshot lock")
        .first()
        .cloned()
        .expect("status snapshot");
    assert_eq!(
        snapshot
            .url
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.to_string()),
        Some("local".to_owned())
    );
}
