//! Exact operator-authentication client boundary tests.
use super::evidence_http_tests::{
    SnapshotStore, base_url, client_with_base_url, respond_with, with_mock_http,
};
use super::{
    HEADER_OPERATOR_NONCE, HEADER_OPERATOR_PUBLIC_KEY, HEADER_OPERATOR_SIGNATURE,
    HEADER_OPERATOR_TIMESTAMP_MS, IdentityRequestSignerV1, IdentityRequestSigningErrorV1,
    checked_random_keypair,
};
use crate::http::{Method as HttpMethod, Response, StatusCode};
use iroha_crypto::{KeyPair, PublicKey, Signature};
use std::sync::{Arc, Mutex};

struct SubstitutingIdentityRequestSignerV1 {
    advertised: KeyPair,
    actual: KeyPair,
}

impl IdentityRequestSignerV1 for SubstitutingIdentityRequestSignerV1 {
    fn public_key(&self) -> &PublicKey {
        self.advertised.public_key()
    }

    fn sign_identity_request(
        &self,
        message: &[u8],
    ) -> core::result::Result<Signature, IdentityRequestSigningErrorV1> {
        Signature::try_new(self.actual.private_key(), message)
            .map_err(|_| IdentityRequestSigningErrorV1)
    }
}

#[test]
fn identity_request_signer_cannot_substitute_its_advertised_public_key() {
    let signer = SubstitutingIdentityRequestSignerV1 {
        advertised: checked_random_keypair(),
        actual: checked_random_keypair(),
    };
    let error = match client_with_base_url(base_url()).identity_signed_request_with_signer(
        &signer,
        HttpMethod::GET,
        base_url(),
        Vec::new(),
    ) {
        Ok(_) => panic!("substituted signer output must fail before transport"),
        Err(error) => error,
    };
    assert_eq!(error.to_string(), "identity-bound request signing failed");
}

#[test]
fn operator_endpoint_requires_a_signing_key_before_dispatch() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let mut client = client_with_base_url(base_url());
    client.operator_key_pair = None;
    let error = with_mock_http(
        respond_with(
            &snapshots,
            Response::builder()
                .status(StatusCode::OK)
                .body(Vec::new())
                .expect("response build"),
        ),
        |mock_transport| {
            let client = client
                .clone()
                .with_test_http_transport(mock_transport.clone());
            client.operator_signed_request(
                HttpMethod::GET,
                super::join_torii_url(
                    &client.torii_url,
                    iroha_torii_shared::route_catalog::core::CONFIGURATION_GET.path(),
                ),
                Vec::new(),
            )
        },
    )
    .expect_err("operator endpoint must reject a missing local signer");
    assert!(
        error
            .to_string()
            .contains("operator signing key is required before request dispatch")
    );
    assert!(
        snapshots.lock().expect("lock snapshots").is_empty(),
        "missing operator credentials must fail before transport"
    );
}
#[test]
fn runtime_reads_require_exact_network_and_path_bound_operator_signatures() {
    use base64::Engine as _;

    for release in [false, true] {
        let path = if release {
            "/v1/runtime/release"
        } else {
            "/v1/runtime/upgrades"
        };
        for with_signer in [false, true] {
            let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
            let mut client = client_with_base_url(base_url());
            let operator = checked_random_keypair();
            client.operator_key_pair = with_signer.then(|| operator.clone());
            let network = client.network_id;
            let result = with_mock_http(
                respond_with(
                    &snapshots,
                    Response::builder()
                        .status(StatusCode::OK)
                        .body(b"{}".to_vec())
                        .expect("runtime response"),
                ),
                |mock_transport| {
                    let client = client
                        .clone()
                        .with_test_http_transport(mock_transport.clone());
                    if release {
                        client.get_runtime_release_json()
                    } else {
                        client.get_runtime_upgrades_json()
                    }
                },
            );
            let snapshots = snapshots.lock().expect("lock runtime snapshots");
            if !with_signer {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("operator signing key")
                );
                assert!(
                    snapshots.is_empty(),
                    "{path} requires a signer before dispatch"
                );
                continue;
            }
            result.expect("signed runtime read");
            assert_eq!(snapshots.len(), 1, "runtime reads are one-shot");
            let request = &snapshots[0];
            let header = |name: &str| {
                let values = request
                    .headers
                    .iter()
                    .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                    .collect::<Vec<_>>();
                assert_eq!(values.len(), 1, "one fresh {name}");
                values[0].1.as_str()
            };
            assert_eq!(request.method, HttpMethod::GET);
            assert_eq!(request.url.path(), path);
            assert!(request.url.query().is_none());
            assert!(request.body.is_empty());
            assert_eq!(header("accept"), "application/json");
            assert_eq!(
                header(HEADER_OPERATOR_PUBLIC_KEY)
                    .parse::<PublicKey>()
                    .unwrap(),
                *operator.public_key()
            );
            let timestamp = header(HEADER_OPERATOR_TIMESTAMP_MS).parse().unwrap();
            let nonce = header(HEADER_OPERATOR_NONCE);
            let signature = Signature::from_bytes(
                &base64::engine::general_purpose::STANDARD
                    .decode(header(HEADER_OPERATOR_SIGNATURE))
                    .unwrap(),
            );
            let message = super::Client::operator_network_request_message(
                &network,
                &request.method,
                &request.url,
                &request.body,
                timestamp,
                nonce,
            )
            .unwrap();
            signature.verify(operator.public_key(), &message).unwrap();
            let mut other_path = request.url.clone();
            other_path.set_path(if release {
                "/v1/runtime/upgrades"
            } else {
                "/v1/runtime/release"
            });
            let changed = super::Client::operator_network_request_message(
                &network,
                &request.method,
                &other_path,
                &request.body,
                timestamp,
                nonce,
            )
            .unwrap();
            assert!(signature.verify(operator.public_key(), &changed).is_err());
            let other_network = iroha_data_model::id::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                    b"other runtime operator network",
                )),
            );
            assert_ne!(network, other_network);
            let changed = super::Client::operator_network_request_message(
                &other_network,
                &request.method,
                &request.url,
                &request.body,
                timestamp,
                nonce,
            )
            .unwrap();
            assert!(signature.verify(operator.public_key(), &changed).is_err());
        }
    }
}
#[test]
fn operator_context_is_independent_of_account_authority() {
    let mut client = client_with_base_url(base_url());
    client.account =
        iroha_data_model::account::AccountId::new(checked_random_keypair().public_key().clone());
    let operator = client
        .operator_client(checked_random_keypair())
        .expect("operator binding must not depend on account credentials");
    assert_eq!(operator.network_id(), &client.network_id);
}
#[tokio::test]
async fn proof_retention_uses_one_exact_signed_empty_body_get() {
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let client = client_with_base_url(base_url());
    let operator_key = checked_random_keypair();
    let error = with_mock_http(
        respond_with(
            &snapshots,
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Vec::new())
                .expect("response build"),
        ),
        |mock_transport| async move {
            let client = client
                .clone()
                .with_test_http_transport(mock_transport.clone());
            client
                .operator_client(operator_key)
                .expect("valid operator context")
                .get_proof_retention_status()
                .await
        },
    )
    .await
    .expect_err("mocked unauthorized response must fail");
    assert!(error.to_string().contains("proof retention"));
    let snapshots = snapshots.lock().expect("lock snapshots");
    assert_eq!(snapshots.len(), 1, "operator reads are one-shot");
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert_eq!(snapshot.url.path(), "/v1/proofs/retention");
    assert!(snapshot.url.query().is_none());
    assert!(snapshot.body.is_empty());
    for header in [
        HEADER_OPERATOR_PUBLIC_KEY,
        HEADER_OPERATOR_TIMESTAMP_MS,
        HEADER_OPERATOR_NONCE,
        HEADER_OPERATOR_SIGNATURE,
    ] {
        assert!(
            snapshot
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(header)),
            "missing {header}"
        );
    }
}

fn configured_listener_builder() -> super::ClientBuilder {
    let seed = client_with_base_url(base_url());
    let configuration = crate::config::Config {
        chain: seed.chain.clone(),
        network_id: seed.network_id,
        key_pair: seed.key_pair.clone(),
        account: seed.account.clone(),
        account_chain_discriminant: seed.account_chain_discriminant,
        torii_api_url: seed.torii_url.clone(),
        torii_request_timeout: seed.torii_request_timeout,
        basic_auth: None,
        api_token: Some(crate::secrecy::SecretString::new(
            "configured-listener-owner-test-token".to_owned(),
        )),
        transaction_add_nonce: seed.add_transaction_nonce,
        transaction_ttl: seed.transaction_ttl.unwrap(),
        transaction_status_timeout: seed.transaction_status_timeout,
        sorafs_alias_cache: seed.alias_cache_policy,
        sorafs_anonymity_policy: seed.default_anonymity_policy,
        http_transport_policy: seed.http_transport_policy(),
        sorafs_rollout_phase: seed.rollout_phase,
    };
    let mut builder = super::Client::builder(configuration);
    builder.operator_key_pair = seed.operator_key_pair.clone();
    builder
}

fn assert_status_listener_and_signature(
    client: super::Client,
    expected_token: Option<&'static str>,
) {
    use base64::Engine as _;
    let network = client.network_id;
    let expected_url = super::join_torii_url(
        &client.torii_url,
        iroha_torii_shared::route_catalog::sumeragi::STATUS.path(),
    );
    let operator = client
        .operator_key_pair
        .as_ref()
        .unwrap()
        .public_key()
        .clone();
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&snapshots);
    let expected = super::tests::sample_sumeragi_status();
    let wire = norito::to_bytes(&expected).unwrap();
    let result = with_mock_http(
        move |request| {
            let header = |name: &str| {
                let values = request
                    .headers
                    .iter()
                    .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                    .collect::<Vec<_>>();
                assert_eq!(values.len(), 1, "one fresh {name}");
                values[0].1.as_str()
            };
            assert_eq!(request.method, HttpMethod::GET);
            assert_eq!(request.url, expected_url, "exact rebound origin and target");
            assert_eq!(request.url.path(), "/v1/sumeragi/status");
            assert!(request.url.query().is_none());
            assert!(request.body.is_empty());
            let advertised: PublicKey = header(HEADER_OPERATOR_PUBLIC_KEY).parse().unwrap();
            assert_eq!(advertised, operator);
            let timestamp = header(HEADER_OPERATOR_TIMESTAMP_MS).parse().unwrap();
            let nonce = header(HEADER_OPERATOR_NONCE);
            let raw = base64::engine::general_purpose::STANDARD
                .decode(header(HEADER_OPERATOR_SIGNATURE))
                .unwrap();
            let signature = Signature::from_bytes(&raw);
            let message = super::Client::operator_network_request_message(
                &network,
                &request.method,
                &request.url,
                &request.body,
                timestamp,
                nonce,
            )
            .unwrap();
            signature.verify(&operator, &message).unwrap();
            let mut changed_target = request.url.clone();
            changed_target.set_path("/v1/configuration");
            let changed = super::Client::operator_network_request_message(
                &network,
                &request.method,
                &changed_target,
                &request.body,
                timestamp,
                nonce,
            )
            .unwrap();
            assert!(signature.verify(&operator, &changed).is_err());
            for reserved in [
                "authorization",
                "x-iroha-account",
                "x-iroha-signature",
                "x-iroha-timestamp-ms",
                "x-iroha-nonce",
                "x-iroha-witness",
            ] {
                assert!(
                    request
                        .headers
                        .iter()
                        .all(|(name, _)| !name.eq_ignore_ascii_case(reserved))
                );
            }
            let tokens = request
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("x-api-token"))
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>();
            let allowed = expected_token.map_or(tokens.is_empty(), |token| tokens == [token]);
            captured.lock().unwrap().push(request);
            // This models only the already-established listener credential gate; the signature
            // above is independently verified, not inferred from a successful mock response.
            Ok(if allowed {
                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", super::APPLICATION_NORITO)
                    .body(wire.clone())
                    .unwrap()
            } else {
                Response::builder().status(StatusCode::UNAUTHORIZED).header("content-type", "application/json").body(br#"{"code":"api_token_required","message":"A valid Torii API token is required for this request."}"#.to_vec()).unwrap()
            })
        },
        |transport| {
            client
                .with_test_http_transport(transport)
                .get_sumeragi_status()
        },
    );
    assert_eq!(
        result.expect(
            "typed listener credential and operator signature must both reach status dispatch"
        ),
        expected
    );
    assert_eq!(
        snapshots.lock().unwrap().len(),
        1,
        "one original signed request, no fallback or retries"
    );
}

#[test]
fn operator_status_carries_typed_listener_token_and_exact_signature() {
    let client = configured_listener_builder().build().unwrap();
    assert_status_listener_and_signature(client, Some("configured-listener-owner-test-token"));
}

#[test]
fn operator_listener_token_survives_builder_overrides_and_context_rebuild() {
    let mut builder = configured_listener_builder();
    for (name, value) in [
        ("x-api-token", "caller-substitution"),
        ("X-API-TOKEN", "case-duplicate"),
        ("authorization", "Bearer stale"),
        ("X-Iroha-Operator-Signature", "stale"),
        ("X-Iroha-Account", "stale-account"),
    ] {
        builder.headers.insert(name.to_owned(), value.to_owned());
    }
    assert!(!format!("{builder:?}").contains("configured-listener-owner-test-token"));
    let client = builder
        .build()
        .expect("typed credential replaces every ambient spelling");
    assert!(!format!("{client:?}").contains("configured-listener-owner-test-token"));
    assert_status_listener_and_signature(
        client.clone(),
        Some("configured-listener-owner-test-token"),
    );
    let mut rebuilt = client.to_builder();
    rebuilt
        .headers
        .insert("X-Api-Token".into(), "rebuild-substitution".into());
    assert_status_listener_and_signature(
        rebuilt.build().unwrap(),
        Some("configured-listener-owner-test-token"),
    );
}

#[test]
fn operator_listener_token_provenance_cannot_come_from_ambient_headers() {
    let mut builder = client_with_base_url(base_url()).to_builder();
    builder
        .headers
        .insert("X-Api-Token".into(), "ambient-only".into());
    let client = builder.build().unwrap();
    assert_eq!(
        client.headers.get("x-api-token").map(String::as_str),
        Some("ambient-only"),
        "ordinary configured-header behavior stays unchanged"
    );
    assert_status_listener_and_signature(client.to_builder().build().unwrap(), None);
    let mut missing = configured_listener_builder().build().unwrap();
    missing.headers.remove("x-api-token");
    missing
        .headers
        .insert("X-API-TOKEN".into(), "unproven-case-substitution".into());
    assert_status_listener_and_signature(missing.to_builder().build().unwrap(), None);
}

#[test]
fn configured_listener_token_cannot_replace_missing_operator_signer() {
    let mut builder = configured_listener_builder();
    builder.operator_key_pair = None;
    let client = builder.build().unwrap();
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let result = with_mock_http(
        respond_with(
            &snapshots,
            Response::builder()
                .status(StatusCode::OK)
                .body(Vec::new())
                .unwrap(),
        ),
        |transport| {
            client
                .with_test_http_transport(transport)
                .get_sumeragi_status()
        },
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("operator signing key is required before request dispatch")
    );
    assert!(snapshots.lock().unwrap().is_empty());
}

fn assert_ordinary_listener_dispatch(client: super::Client, expected_token: Option<&'static str>) {
    let url = super::join_torii_url(&client.torii_url, "/status");
    let expected_url = url.clone();
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&snapshots);
    let response = with_mock_http(
        move |request| {
            assert_eq!(request.method, HttpMethod::GET);
            assert_eq!(
                request.url, expected_url,
                "ordinary dispatch binds the rebound origin"
            );
            let tokens = request
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("x-api-token"))
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>();
            match expected_token {
                Some(token) => assert_eq!(tokens, [token], "only the chosen listener credential"),
                None => assert!(
                    tokens.is_empty(),
                    "cleared listener credential must not be sent"
                ),
            }
            assert!(
                request
                    .headers
                    .iter()
                    .all(|(name, _)| !name.eq_ignore_ascii_case(HEADER_OPERATOR_SIGNATURE))
            );
            captured.lock().unwrap().push(request);
            Ok(Response::builder()
                .status(StatusCode::OK)
                .body(Vec::new())
                .unwrap())
        },
        |transport| {
            let client = client.with_test_http_transport(transport);
            client.send_builder(client.default_request(HttpMethod::GET, url))
        },
    )
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(snapshots.lock().unwrap().len(), 1);
}

#[test]
fn operator_listener_token_can_be_cleared_for_a_different_origin() {
    let original = configured_listener_builder().build().unwrap();
    let original_url = original.torii_url.clone();
    let mut builder = original.to_builder();
    builder.torii_url = "http://cleared.mock.local/".parse().unwrap();
    builder.headers.clear();
    builder
        .headers
        .insert("X-Api-Token".into(), "ambient-old-token".into());
    builder
        .headers
        .insert("x-API-token".into(), "ambient-duplicate".into());
    let rebound = builder.api_token(None).build().unwrap();
    assert_ne!(rebound.torii_url.origin(), original_url.origin());
    assert!(
        rebound
            .headers
            .keys()
            .all(|name| !name.eq_ignore_ascii_case("x-api-token"))
    );
    assert_ordinary_listener_dispatch(rebound.clone(), None);
    assert_status_listener_and_signature(rebound.clone(), None);
    assert_status_listener_and_signature(rebound.to_builder().build().unwrap(), None);
    // Changing the new builder does not clear the original immutable context.
    assert_status_listener_and_signature(original, Some("configured-listener-owner-test-token"));
}

#[test]
fn operator_listener_token_can_be_replaced_for_a_different_origin() {
    let original = configured_listener_builder().build().unwrap();
    let original_url = original.torii_url.clone();
    let mut builder = original.to_builder();
    builder.torii_url = "http://replacement.mock.local/".parse().unwrap();
    builder
        .headers
        .insert("X-API-TOKEN".into(), "ambient-old-token".into());
    builder
        .headers
        .insert("x-api-token".into(), "ambient-duplicate".into());
    let rebound = builder
        .api_token(Some(crate::secrecy::SecretString::new(
            "replacement-listener-owner-test-token".into(),
        )))
        .build()
        .unwrap();
    assert_ne!(rebound.torii_url.origin(), original_url.origin());
    assert_eq!(
        rebound.headers.get("x-api-token").map(String::as_str),
        Some("replacement-listener-owner-test-token")
    );
    assert!(!format!("{rebound:?}").contains("replacement-listener-owner-test-token"));
    assert_ordinary_listener_dispatch(
        rebound.clone(),
        Some("replacement-listener-owner-test-token"),
    );
    assert_status_listener_and_signature(
        rebound.clone(),
        Some("replacement-listener-owner-test-token"),
    );
    assert_status_listener_and_signature(
        rebound.to_builder().build().unwrap(),
        Some("replacement-listener-owner-test-token"),
    );
    assert_status_listener_and_signature(original, Some("configured-listener-owner-test-token"));
}

#[test]
fn client_debug_reports_listener_token_provenance_without_secret() {
    let client = client_with_base_url(base_url());
    let absent = format!("{client:?}");
    assert!(absent.contains("has_configured_api_token: false"));
    let client = client
        .to_builder()
        .api_token(Some(crate::secrecy::SecretString::new(
            "sdk-debug-token-sentinel".into(),
        )))
        .build()
        .unwrap();
    let configured = format!("{client:?}");
    assert!(configured.contains("has_configured_api_token: true"));
    assert!(configured.contains("<redacted>"));
    assert!(!configured.contains("sdk-debug-token-sentinel"));
}

/// The request and response recorded from Torii's own handler. The Torii test
/// `protected_namespaces_draft_matches_the_shared_client_fixture` fails when the handler differs.
fn protected_namespaces_golden() -> (norito::json::Value, norito::json::Value) {
    let golden: norito::json::Value = norito::json::from_str(include_str!(
        "../../../../fixtures/governance/protected_namespaces_draft_v1.json"
    ))
    .expect("protected-namespaces draft fixture");
    (golden["request"].clone(), golden["response"].clone())
}

fn protected_namespaces_list() -> Vec<String> {
    vec!["apps".to_owned(), "system".to_owned()]
}

/// Answer one draft call with `response` and return the client's result and the sent request.
fn draft_protected_namespaces_against(
    response: &norito::json::Value,
    authority: Option<&iroha_data_model::account::AccountId>,
) -> (
    eyre::Result<super::ProtectedNamespacesDraftV1>,
    crate::http_default::RequestSnapshot,
) {
    let body = norito::json::to_json(response).expect("encode draft response");
    super::evidence_http_tests::capture_request(
        super::evidence_http_tests::json_response(StatusCode::OK, &body),
        |mock_transport| {
            let client = client_with_base_url(base_url()).with_test_http_transport(mock_transport);
            crate::blocking::Client::from_client(client)
                .expect("blocking client")
                .operator_client(checked_random_keypair())
                .expect("operator client")
                .draft_protected_namespaces(&protected_namespaces_list(), authority)
        },
    )
}

#[test]
fn protected_namespaces_draft_is_operator_signed_and_returned_in_full() {
    let (request, response) = protected_namespaces_golden();
    let (draft, snapshot) = draft_protected_namespaces_against(&response, None);
    let draft = draft.expect("the handler's own draft must be accepted");
    assert!(draft.ok && !draft.submitted);
    assert_eq!(draft.namespace_count, 2);
    assert_eq!(draft.tx_instructions.len(), 1);
    assert_eq!(draft.tx_instructions[0].wire_id, "iroha.set_parameter");
    assert!(draft.signable_transaction_b64.is_none());
    assert_eq!(
        norito::json::to_value(&draft).expect("encode typed draft"),
        response,
        "the typed draft must keep every field the handler returned"
    );

    assert_eq!(snapshot.method, HttpMethod::POST);
    assert_eq!(snapshot.url.path(), "/v1/gov/protected-namespaces");
    assert_eq!(
        norito::json::from_slice::<norito::json::Value>(&snapshot.body).expect("request JSON"),
        request
    );
    for header in [
        HEADER_OPERATOR_PUBLIC_KEY,
        HEADER_OPERATOR_TIMESTAMP_MS,
        HEADER_OPERATOR_NONCE,
        HEADER_OPERATOR_SIGNATURE,
    ] {
        assert!(
            snapshot
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(header)),
            "missing operator header {header}"
        );
    }
}

#[test]
fn protected_namespaces_draft_rejects_anything_but_the_requested_change() {
    type Mutation = fn(&mut norito::json::Map);
    let mutations: [(&str, Mutation); 10] = [
        ("the retired applied response", |draft| {
            draft.clear();
            draft.insert("ok".into(), true.into());
            draft.insert("applied".into(), 2_u64.into());
        }),
        ("an extra applied field", |draft| {
            draft.insert("applied".into(), 2_u64.into());
        }),
        ("a missing signable field", |draft| {
            draft.remove("signable_transaction_b64");
        }),
        ("a failed draft", |draft| {
            draft.insert("ok".into(), false.into());
        }),
        ("a claimed submission", |draft| {
            draft.insert("submitted".into(), true.into());
        }),
        ("another list length", |draft| {
            draft.insert("namespace_count".into(), 1_u64.into());
        }),
        ("no instruction", |draft| {
            draft.insert("tx_instructions".into(), Vec::new().into());
        }),
        ("a second instruction", |draft| {
            let instructions = draft["tx_instructions"].as_array().expect("instructions");
            let doubled = [instructions.clone(), instructions.clone()].concat();
            draft.insert("tx_instructions".into(), doubled.into());
        }),
        ("another namespace in the instruction", |draft| {
            let instruction = &draft["tx_instructions"].as_array().expect("instructions")[0];
            let payload = instruction["payload_hex"].as_str().expect("payload");
            // The payload carries the list as JSON text: `apps` becomes `appz`.
            let altered = payload.replacen("61707073", "6170707a", 1);
            assert_ne!(altered, payload);
            let mut altered_instruction = norito::json::Map::new();
            altered_instruction.insert("wire_id".into(), instruction["wire_id"].clone());
            altered_instruction.insert("payload_hex".into(), altered.into());
            draft.insert(
                "tx_instructions".into(),
                vec![norito::json::Value::from(altered_instruction)].into(),
            );
        }),
        ("an unrequested signable transaction", |draft| {
            draft.insert("signable_transaction_b64".into(), "AAAA".into());
        }),
    ];
    for (case, mutate) in mutations {
        let (_, response) = protected_namespaces_golden();
        let norito::json::Value::Object(mut fields) = response else {
            panic!("draft fixture must be an object");
        };
        mutate(&mut fields);
        let (result, _) =
            draft_protected_namespaces_against(&norito::json::Value::Object(fields), None);
        assert!(result.is_err(), "{case} must be refused: {result:?}");
    }
}

/// The JavaScript and Python clients compare a signable payload with this fixture case. Only here
/// does the real transaction builder produce it.
#[test]
fn protected_namespaces_signable_fixture_is_the_transaction_builders_payload() {
    use base64::Engine as _;
    use iroha_data_model::{
        account::AccountId,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };

    let golden: norito::json::Value = norito::json::from_str(include_str!(
        "../../../../fixtures/governance/protected_namespaces_draft_v1.json"
    ))
    .expect("protected-namespaces draft fixture");
    let text = |key: &str| {
        golden["signable"][key]
            .as_str()
            .expect("signable fixture text")
            .to_owned()
    };
    let authority = AccountId::parse_encoded(&text("authority")).expect("fixture authority");
    let network: iroha_data_model::NetworkId =
        text("network_id").parse().expect("fixture network ID");
    let created = golden["signable"]["creation_time_ms"]
        .as_u64()
        .expect("fixture creation time");
    let draft: super::ProtectedNamespacesDraftV1 =
        norito::json::from_value(golden["response"].clone()).expect("typed draft fixture");
    let instruction =
        super::decode_governance_proposal_instruction_draft(&draft.tx_instructions[0], "test")
            .expect("fixture instruction");

    let mut builder = TransactionBuilder::new(
        network,
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([instruction]);
    builder.set_creation_time(std::time::Duration::from_millis(created));
    assert_eq!(
        text("signable_transaction_b64"),
        base64::engine::general_purpose::STANDARD.encode(builder.encode_payload())
    );
}

#[test]
fn protected_namespaces_signable_transaction_must_match_the_request_exactly() {
    use base64::Engine as _;
    use iroha_data_model::{
        account::AccountId,
        isi::InstructionBox,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };

    let (_, golden) = protected_namespaces_golden();
    let expected: super::ProtectedNamespacesDraftV1 =
        norito::json::from_value(golden).expect("typed draft fixture");
    let instruction: InstructionBox =
        super::decode_governance_proposal_instruction_draft(&expected.tx_instructions[0], "test")
            .expect("fixture instruction");
    let network = client_with_base_url(base_url()).network_id;
    let other_network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"another network")),
    );
    let authority = AccountId::new(checked_random_keypair().public_key().clone());
    let other_authority = AccountId::new(checked_random_keypair().public_key().clone());
    let no_limits = || FeePaymentIntent::authority(Vec::new(), None);
    let build = |network, authority: &AccountId, fee, instructions: Vec<InstructionBox>| {
        TransactionBuilder::new(network, authority.clone(), fee).with_instructions(instructions)
    };
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert("note".parse().expect("metadata key"), "extra");

    let respond = |builder: Option<TransactionBuilder>| {
        let mut draft = expected.clone();
        draft.signable_transaction_b64 = builder.map(|builder| {
            base64::engine::general_purpose::STANDARD.encode(builder.encode_payload())
        });
        let response = norito::json::to_value(&draft).expect("encode draft");
        draft_protected_namespaces_against(&response, Some(&authority))
    };

    let exact = build(network, &authority, no_limits(), vec![instruction.clone()]);
    let (accepted, snapshot) = respond(Some(exact.clone()));
    accepted.expect("the exact signable transaction must be accepted");
    let sent: norito::json::Value = norito::json::from_slice(&snapshot.body).expect("request JSON");
    assert!(
        sent["authority"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "the request must name the authority: {sent:?}"
    );

    let (missing, _) = respond(None);
    assert!(
        missing
            .expect_err("a missing signable transaction must be refused")
            .to_string()
            .contains("exactly when an authority is requested")
    );
    for (case, builder) in [
        (
            "another network",
            build(
                other_network,
                &authority,
                no_limits(),
                vec![instruction.clone()],
            ),
        ),
        (
            "another authority",
            build(
                network,
                &other_authority,
                no_limits(),
                vec![instruction.clone()],
            ),
        ),
        (
            "added fee terms",
            build(
                network,
                &authority,
                FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(1)),
                vec![instruction.clone()],
            ),
        ),
        (
            "a second instruction",
            build(
                network,
                &authority,
                no_limits(),
                vec![instruction.clone(), instruction.clone()],
            ),
        ),
        ("added metadata", exact.with_metadata(metadata)),
    ] {
        let (result, _) = respond(Some(builder));
        let error = result.expect_err(case).to_string();
        assert!(
            error.contains("does not match the request in its network, authority, instructions"),
            "{case} must be refused by the comparison: {error}"
        );
    }
}
