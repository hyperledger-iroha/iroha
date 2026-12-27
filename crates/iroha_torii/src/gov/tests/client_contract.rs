//! The Rust SDK's governance calls against Torii's production router, in process.
//!
//! The router is the one [`crate::Torii`] serves, so each call crosses the mounted route, its
//! authentication guard and the real handler. A client that expects a response the handler no
//! longer sends fails here, and so does a route mounted without its guard.

use super::*;
use crate::tests_runtime_handlers::{
    RuntimeApiRouterFixture, app_auth_test_guard, world_with_account,
};
use axum::http::{Request, StatusCode};
use iroha::http::{HttpTransport, TransportFuture, TransportRequest};
use iroha_torii_shared::route_catalog::runtime_governance::GOV_PROTECTED_POST;
use std::sync::Mutex;
use tower::ServiceExt as _;

const CHAIN: &str = "governance-client-contract";

/// One request as the SDK sent it, with the status and body the route returned.
struct Exchange {
    request_body: Vec<u8>,
    status: StatusCode,
    response_body: Vec<u8>,
}

/// SDK transport that hands every request to an in-process Torii router.
struct RouterTransport {
    router: axum::Router,
    runtime: tokio::runtime::Handle,
    exchanges: Mutex<Vec<Exchange>>,
}

impl std::fmt::Debug for RouterTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RouterTransport")
    }
}

impl RouterTransport {
    async fn serve(
        &self,
        request: TransportRequest,
    ) -> eyre::Result<axum::http::Response<Vec<u8>>> {
        let mut builder = Request::builder()
            .method(request.method)
            .uri(request.url[url::Position::BeforePath..].to_owned());
        for (name, value) in request.headers {
            builder = builder.header(name, value);
        }
        let response = self
            .router
            .clone()
            .oneshot(builder.body(axum::body::Body::from(request.body.clone()))?)
            .await?;
        let (parts, body) = response.into_parts();
        let body = axum::body::to_bytes(body, 1024 * 1024).await?.to_vec();
        self.exchanges.lock().expect("exchange log").push(Exchange {
            request_body: request.body,
            status: parts.status,
            response_body: body.clone(),
        });
        Ok(axum::http::Response::from_parts(parts, body))
    }
}

impl HttpTransport for RouterTransport {
    fn send_blocking(
        &self,
        request: TransportRequest,
    ) -> eyre::Result<axum::http::Response<Vec<u8>>> {
        self.runtime.block_on(self.serve(request))
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(self.serve(request))
    }
}

/// A Torii server and an SDK client whose requests all reach its production router.
///
/// The tests are synchronous because the SDK's remaining synchronous calls block on the runtime.
/// Each holds [`app_auth_test_guard`]: building the router installs the process-wide account
/// authentication settings.
struct Harness {
    runtime: tokio::runtime::Runtime,
    fixture: RuntimeApiRouterFixture,
    transport: Arc<RouterTransport>,
    client: iroha::client::Client,
    /// The node's own key, which Torii trusts as an operator without further configuration.
    node_key: KeyPair,
}

impl Harness {
    /// Start Torii over a chain that knows the account of `key_pair`.
    fn start(key_pair: KeyPair) -> Self {
        let account = AccountId::new(key_pair.public_key().clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("router runtime");
        let mut node_key = None;
        let (fixture, network_id) = runtime.block_on(async {
            let (kura, state) =
                RuntimeApiRouterFixture::native_state(CHAIN, world_with_account(&account));
            let network_id = *state.network_id_ref();
            let fixture = RuntimeApiRouterFixture::with_configured_runtime(
                CHAIN,
                kura,
                state,
                crate::ToriiRuntimeDeps::new(
                    crate::build_identity_test_fixture::build_identity(),
                    MaybeTelemetry::disabled(),
                ),
                |config| node_key = Some(config.common.key_pair.clone()),
            );
            (fixture, network_id)
        });
        let transport = Arc::new(RouterTransport {
            router: fixture.router.router(),
            runtime: runtime.handle().clone(),
            exchanges: Mutex::new(Vec::new()),
        });
        let client = iroha::client::Client::builder(iroha::config::Config {
            chain: ChainId::from(CHAIN),
            network_id,
            account,
            account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
            key_pair,
            basic_auth: None,
            api_token: None,
            http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
            torii_api_url: "http://torii.test/".parse().expect("base URL"),
            torii_request_timeout: std::time::Duration::from_secs(30),
            transaction_ttl: std::time::Duration::from_secs(30),
            transaction_status_timeout: std::time::Duration::from_secs(30),
            transaction_add_nonce: true,
            sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
            sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
            sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
        })
        .http_transport(transport.clone())
        .build()
        .expect("SDK client");
        Self {
            runtime,
            fixture,
            transport,
            client,
            node_key: node_key.expect("node key"),
        }
    }

    /// Draft as the operator holding `key`.
    fn draft(
        &self,
        key: &KeyPair,
        namespaces: &[String],
        authority: Option<&AccountId>,
    ) -> eyre::Result<iroha::client::ProtectedNamespacesDraftV1> {
        let operator = self
            .client
            .operator_client(key.clone())
            .expect("operator client");
        self.runtime
            .block_on(operator.draft_protected_namespaces(namespaces, authority))
    }

    /// Stop the server's workers, which the fixture requires after the last request.
    fn stop(self) {
        self.runtime.block_on(self.fixture.shutdown());
    }
}

/// The fixture that the Rust, JavaScript and Python client tests read is what the handler sends.
#[test]
fn protected_namespaces_draft_matches_the_shared_client_fixture() {
    let golden: json::Value = json::from_str(include_str!(
        "../../../../../fixtures/governance/protected_namespaces_draft_v1.json"
    ))
    .expect("protected-namespaces draft fixture");
    let signer = checked_governance_ed25519_keypair(0x51);
    let _auth = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let harness = Harness::start(signer.clone());
    let namespaces = ["apps".to_owned(), "system".to_owned()];

    let draft = harness
        .draft(&harness.node_key, &namespaces, None)
        .expect("the SDK must accept the handler's own draft");
    {
        let exchanges = harness.transport.exchanges.lock().expect("exchange log");
        let [exchange] = exchanges.as_slice() else {
            panic!("one draft is one request");
        };
        assert_eq!(exchange.status, StatusCode::OK);
        assert_eq!(
            json::from_slice::<json::Value>(&exchange.request_body).expect("request JSON"),
            golden["request"]
        );
        assert_eq!(
            json::from_slice::<json::Value>(&exchange.response_body).expect("response JSON"),
            golden["response"],
            "regenerate the shared fixture from the handler and rerun every client's tests"
        );
    }
    assert_eq!(
        json::to_value(&draft).expect("encode typed draft"),
        golden["response"]
    );

    let authority = AccountId::new(signer.public_key().clone());
    let signable = harness
        .draft(&harness.node_key, &namespaces, Some(&authority))
        .expect("the SDK must accept the handler's signable draft");
    assert!(signable.signable_transaction_b64.is_some());
    assert_eq!(signable.tx_instructions, draft.tx_instructions);

    let committed = harness
        .client
        .get_gov_protected_namespaces_json()
        .expect("read the committed policy");
    assert_eq!(committed["found"].as_bool(), Some(false));
    assert_eq!(
        committed["namespaces"].as_array().map(Vec::len),
        Some(0),
        "drafting must not change the committed policy"
    );
    harness.stop();
}

/// Without a trusted operator signature the route refuses before the handler runs.
#[test]
fn protected_namespaces_draft_requires_a_trusted_operator_signature() {
    let _auth = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let harness = Harness::start(checked_governance_ed25519_keypair(0x52));
    let error = harness
        .draft(
            &checked_governance_ed25519_keypair(0x53),
            &["apps".to_owned()],
            None,
        )
        .expect_err("an untrusted operator key must be refused");
    assert!(
        error.to_string().contains("operator_key_not_allowed"),
        "unexpected refusal: {error}"
    );

    let unsigned = Request::post(GOV_PROTECTED_POST.path())
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(axum::http::header::ACCEPT, "application/json")
        .body(axum::body::Body::from(r#"{"namespaces":["apps"]}"#))
        .expect("unsigned request");
    let (status, body) = harness.runtime.block_on(async {
        let response = harness
            .fixture
            .router
            .router()
            .oneshot(unsigned)
            .await
            .expect("unsigned response");
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("refusal body");
        (status, body)
    });
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refusal: json::Value = json::from_slice(&body).expect("refusal JSON");
    assert_eq!(refusal["code"].as_str(), Some("operator_signature_missing"));
    harness.stop();
}

/// The route takes `duration_blocks` as a decimal string. `iroha app gov vote` used to send a
/// number, which the route refuses; the command now builds its ballot without this route.
#[test]
fn plain_ballot_draft_takes_its_duration_as_a_decimal_string() {
    use iroha_data_model::isi::governance::CastPlainBallot;

    let _auth = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let signer = checked_governance_ed25519_keypair(0x54);
    let voter = AccountId::new(signer.public_key().clone());
    let harness = Harness::start(signer);
    let client = &harness.client;
    let mut ballot = json::Map::new();
    for (field, value) in [
        ("authority", json::Value::from(client.account().to_string())),
        (
            "network_id",
            json::to_value(client.network_id()).expect("network id"),
        ),
        ("referendum_id", "ref-1".into()),
        ("owner", client.account().to_string().into()),
        ("amount", "500".into()),
        ("duration_blocks", 128_u64.into()),
        ("direction", "Nay".into()),
    ] {
        ballot.insert(field.into(), value);
    }

    let _ = client
        .post_gov_ballot_plain_json(&json::Value::Object(ballot.clone()))
        .expect_err("a numeric duration must be refused");
    assert_eq!(
        harness
            .transport
            .exchanges
            .lock()
            .expect("exchange log")
            .last()
            .map(|exchange| exchange.status),
        Some(StatusCode::BAD_REQUEST),
        "the refusal must come from the request body, not from authentication"
    );

    ballot.insert("duration_blocks".into(), "128".into());
    let draft = client
        .post_gov_ballot_plain_json(&json::Value::Object(ballot))
        .expect("a decimal-string duration must be accepted");
    let instruction = &draft["tx_instructions"][0];
    let payload =
        hex::decode(instruction["payload_hex"].as_str().expect("payload")).expect("payload hex");
    let drafted = iroha_data_model::isi::decode_instruction_from_pair(
        instruction["wire_id"].as_str().expect("wire id"),
        &payload,
    )
    .expect("drafted instruction");
    assert_eq!(
        drafted,
        InstructionBox::from(CastPlainBallot {
            referendum_id: "ref-1".into(),
            owner: voter,
            amount: 500_u64.into(),
            duration_blocks: 128,
            direction: 1,
        })
    );
    harness.stop();
}
