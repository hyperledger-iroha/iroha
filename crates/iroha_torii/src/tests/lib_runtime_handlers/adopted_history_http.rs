/// The original Taira network after its cut, as clients see it: complete requests through the
/// real HTTP router.
///
/// Heights of the fixture: 1 to 3 are archived (the public original blocks), 4 has one unrelated
/// transaction, 5 a transfer of 7, 6 (the tip) a multisig proposal. State knows two archived
/// transactions, at the heights 2 and 3.
#[cfg(feature = "app_api")]
mod adopted_history_http {
    use super::RuntimeApiRouterFixture;
    use crate::routing::MaybeTelemetry;
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode, header},
        response::Response,
    };
    use iroha_core::{
        kura::Kura,
        state::{State, World},
        sumeragi::{
            certified_chain::AdoptedTairaStore,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_crypto::{Algorithm, Hash};
    use iroha_data_model::{
        block::BlockHeader,
        isi::{InstructionBox, Log, Register},
        sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
    };
    use iroha_torii_shared::list_query::{ListQuery, field};
    use norito::json::Value;
    use std::{fmt::Write as _, sync::Arc, time::Duration};
    use tower::ServiceExt as _;

    /// The block 1 hash of the original network in the form of the explorer's JSON.
    const TAIRA_BLOCK_1: &str =
        "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774";
    /// The explorer lists of transactions and instructions. Each has a `GET` and a `POST` route.
    const EXPLORER_LISTS: [&str; 4] = [
        "transactions",
        "transactions/latest",
        "instructions",
        "instructions/latest",
    ];

    fn router(
        chain_id: &'static str,
        kura: &Arc<Kura>,
        state: &Arc<State>,
        telemetry: MaybeTelemetry,
    ) -> RuntimeApiRouterFixture {
        RuntimeApiRouterFixture::with_runtime(
            chain_id,
            Arc::clone(kura),
            Arc::clone(state),
            crate::ToriiRuntimeDeps::new(
                crate::build_identity_test_fixture::build_identity(),
                telemetry,
            ),
        )
    }

    /// The router of a node on `store`, for callers without a signature.
    ///
    /// Such a caller sees the public data spaces of the root that State names, and discovery needs
    /// a signing policy. The imported Taira State has both parameters.
    fn taira(store: &AdoptedTairaStore) -> RuntimeApiRouterFixture {
        taira_with(store, MaybeTelemetry::disabled())
    }

    fn taira_with(store: &AdoptedTairaStore, telemetry: MaybeTelemetry) -> RuntimeApiRouterFixture {
        use iroha_data_model::{
            block::consensus::{SumeragiGenesisContextParameters, SumeragiRootScope},
            crypto_admission_policy::CryptoAdmissionPolicyV1,
            parameter::{
                Parameter,
                custom::CustomParameter,
                system::{
                    ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
                    consensus_metadata,
                },
            },
        };
        let mut context = SumeragiGenesisContextParameters::recommended();
        context.root_scope = SumeragiRootScope::Global;
        let metadata = ConsensusHandshakeMetadata {
            mode: SumeragiConsensusMode::Permissioned,
            block_cadence_ms: std::num::NonZeroU64::new(1_000).unwrap(),
            wire_protocol_version: u32::from(iroha_data_model::sumeragi::PROTOCOL_VERSION),
            consensus_fingerprint: ConsensusFingerprint::new([0xC7; 32]),
            sumeragi_context: context,
        };
        metadata.validate().unwrap();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let mut world = store.state().world.block();
        for parameter in [
            Parameter::Custom(CustomParameter::new(
                consensus_metadata::handshake_meta_id(),
                iroha_primitives::json::Json::new(metadata),
            )),
            policy.into_parameter().unwrap(),
        ] {
            world.set_parameter_for_testing(parameter).unwrap();
        }
        world.commit();
        router(TAIRA_CHAIN_ID_V1, store.kura(), store.state(), telemetry)
    }

    /// An ordinary network with its genesis and one more block. It has no archived height.
    fn ordinary() -> (CertifiedTestChain, RuntimeApiRouterFixture) {
        ordinary_with(MaybeTelemetry::disabled())
    }

    fn ordinary_with(telemetry: MaybeTelemetry) -> (CertifiedTestChain, RuntimeApiRouterFixture) {
        const CHAIN: &str = "ordinary-history-http";
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.chain_id = CHAIN.into();
        let genesis_key = config.genesis_key.clone();
        let domain = iroha_model_base::domain::DomainId::try_new("ordinary", "universal").unwrap();
        config.genesis_instructions =
            vec![Register::domain(iroha_data_model::domain::Domain::new(domain)).into()];
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let log: InstructionBox = Log::new(iroha_data_model::Level::INFO, "ordinary".into()).into();
        let logged = chain.sign(&genesis_key, [log], 2_000);
        assert_eq!(chain.commit_at(2_000, vec![logged]), [true]);
        let fixture = router(CHAIN, chain.kura(), chain.state(), telemetry);
        (chain, fixture)
    }

    /// `GET path`, or `POST path` with a JSON body.
    async fn send(fixture: &RuntimeApiRouterFixture, path: &str, body: Option<String>) -> Response {
        let builder = Request::builder().uri(path);
        let request = match body {
            Some(body) => builder
                .method(Method::POST)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body)),
            None => builder.body(Body::empty()),
        };
        answer(fixture, request.unwrap()).await
    }

    /// The answer to a request of a client that reads JSON.
    async fn answer(fixture: &RuntimeApiRouterFixture, mut request: Request<Body>) -> Response {
        request.headers_mut().insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        );
        request
            .extensions_mut()
            .insert(crate::loopback_connect_info());
        fixture.router.clone().oneshot(request).await.unwrap()
    }

    async fn json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        norito::json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&bytes)))
    }

    /// The JSON answer of a `GET` that succeeds.
    async fn get(fixture: &RuntimeApiRouterFixture, path: &str) -> Value {
        let response = send(fixture, path, None).await;
        let status = response.status();
        let body = json(response).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body:?}");
        body
    }

    /// Status and error code of a refused request, with its text.
    async fn refused(
        fixture: &RuntimeApiRouterFixture,
        path: &str,
        body: Option<String>,
    ) -> (StatusCode, String, String) {
        refusal(path, send(fixture, path, body).await).await
    }

    async fn refusal(path: &str, response: Response) -> (StatusCode, String, String) {
        let status = response.status();
        let body = json(response).await;
        let text = |name: &str| {
            body.get(name)
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("{path}: {body:?}"))
                .to_owned()
        };
        (status, text("code"), text("message"))
    }

    fn history_start(response: &Response) -> Option<&str> {
        response
            .headers()
            .get("x-iroha-history-starts-at")
            .map(|value| value.to_str().unwrap())
    }

    fn archived_block(height: u64) -> String {
        format!(
            "block {height} was committed before the cut and is archived; history starts at block 4"
        )
    }

    async fn assert_explorer_lists(fixture: &RuntimeApiRouterFixture, start: Option<&str>) {
        for list in EXPLORER_LISTS {
            for (path, body) in [
                (format!("/v1/explorer/{list}?limit=10"), None),
                (
                    format!("/v1/explorer/{list}/query"),
                    Some(r#"{"limit":10}"#.to_owned()),
                ),
            ] {
                let response = send(fixture, &path, body).await;
                assert_eq!(response.status(), StatusCode::OK, "{path}");
                assert_eq!(history_start(&response), start, "{path}");
                let page = json(response).await;
                assert!(!page["items"].as_array().unwrap().is_empty(), "{path}");
                assert!(
                    page.get("next_cursor").is_none_or(Value::is_null),
                    "{path}: the list ends normally"
                );
            }
        }
    }

    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn every_explorer_list_route_names_the_first_block_after_the_cut() {
        let (store, _) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        assert_explorer_lists(&fixture, Some("4")).await;
        fixture.shutdown().await;
    }

    #[tokio::test]
    async fn no_explorer_list_route_of_an_ordinary_network_sends_the_header() {
        let (_chain, fixture) = ordinary();
        assert_explorer_lists(&fixture, None).await;
        fixture.shutdown().await;
    }

    async fn assert_rollup(fixture: RuntimeApiRouterFixture, start: Option<&str>) {
        let response = send(&fixture, "/v1/contracts/rollups/trader/activity", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(history_start(&response), start);
        fixture.shutdown().await;
    }

    /// The contract rollups count the readable blocks only, so they name the first one.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn a_contract_rollup_names_the_first_block_after_the_cut() {
        let (store, _) = AdoptedTairaStore::with_history();
        assert_rollup(taira(&store), Some("4")).await;
    }

    #[tokio::test]
    async fn a_contract_rollup_on_an_ordinary_network_sends_no_header() {
        let (_chain, fixture) = ordinary();
        assert_rollup(fixture, None).await;
    }

    async fn ledger_headers(
        fixture: &RuntimeApiRouterFixture,
        query: &str,
        start: Option<&str>,
    ) -> Vec<BlockHeader> {
        let path = format!("/v1/ledger/headers{query}");
        let response = send(fixture, &path, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(history_start(&response), start, "{path}");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        norito::json::from_slice(&bytes).unwrap()
    }

    /// A page across the cut holds the headers above it and says where they start. A page that
    /// names only archived heights is refused by name, never answered as empty.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn ledger_headers_end_at_the_first_block_after_the_cut() {
        let (store, _) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        for (query, expected) in [
            ("", vec![6, 5, 4]),
            ("?from=6&limit=2", vec![6, 5]),
            ("?from=5&limit=10", vec![5, 4]),
            ("?from=4&limit=1", vec![4]),
        ] {
            let headers = ledger_headers(&fixture, query, Some("4")).await;
            let heights: Vec<u64> = headers.iter().map(|row| row.height().get()).collect();
            assert_eq!(heights, expected, "{query}");
            for row in &headers {
                assert_eq!(row.hash(), store.hash(row.height().get()));
            }
        }
        for height in 1..=3 {
            let path = format!("/v1/ledger/headers?from={height}&limit=10");
            assert_eq!(
                refused(&fixture, &path, None).await,
                (
                    StatusCode::BAD_REQUEST,
                    "query_validation_failed".to_owned(),
                    archived_block(height),
                )
            );
        }
        fixture.shutdown().await;
    }

    #[tokio::test]
    async fn ledger_headers_of_an_ordinary_network_reach_genesis_without_the_header() {
        let (chain, fixture) = ordinary();
        for (query, expected) in [("", vec![2, 1]), ("?from=1", vec![1])] {
            let headers = ledger_headers(&fixture, query, None).await;
            let heights: Vec<u64> = headers.iter().map(|row| row.height().get()).collect();
            assert_eq!(heights, expected, "{query}");
            assert_eq!(headers.last().unwrap().hash(), chain.genesis().hash());
        }
        fixture.shutdown().await;
    }

    /// A client recognises the network by the hash of block 1. That hash, the height and the
    /// parent are exact for every old block. Its time, counts and transactions root are unknown.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn the_block_page_recognises_the_original_network_by_block_1() {
        let (store, _) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        let hash = |height| norito::json::to_value(&store.hash(height)).unwrap();
        assert_eq!(hash(1).as_str(), Some(TAIRA_BLOCK_1));
        for (identifier, height) in [
            ("1".to_owned(), 1),
            (store.hash(1).to_string(), 1),
            ("3".to_owned(), 3),
            ("4".to_owned(), 4),
            ("5".to_owned(), 5),
        ] {
            let block = get(&fixture, &format!("/v1/explorer/blocks/{identifier}")).await;
            assert_eq!(block["height"].as_u64(), Some(height), "{identifier}");
            assert_eq!(block["hash"], hash(height), "{identifier}");
            let parent = block
                .get("prev_block_hash")
                .filter(|value| !value.is_null());
            let expected = (height > 1).then(|| hash(height - 1));
            assert_eq!(parent, expected.as_ref(), "{identifier}");
            let archived = height <= 3;
            assert_eq!(
                block["created_at"].as_str() == Some(""),
                archived,
                "{identifier}"
            );
            let root = block
                .get("transactions_hash")
                .filter(|value| !value.is_null());
            assert_eq!(root.is_none(), archived, "{identifier}");
        }
        fixture.shutdown().await;
    }

    /// The three routes by which a wallet backend confirms a payment, without a signature.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn a_payment_after_the_cut_is_confirmed_and_an_old_one_is_never_absent() {
        let (store, history) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        let transfer = history.transfer.to_string();
        let unknown = Hash::new(b"never committed").to_string();

        // The index is one per process: another test may use it, and the answer is then `503`.
        let path = format!("/v1/assets/{}/movements/query", history.definition);
        let filter = |hash: &str| {
            let query = ListQuery::new().filter(field("tx_hash").eq(hash)).limit(10);
            Some(norito::json::to_json(&query).unwrap())
        };
        let mut response = send(&fixture, &path, filter(&transfer)).await;
        for _ in 0..200 {
            if response.status() != StatusCode::SERVICE_UNAVAILABLE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            response = send(&fixture, &path, filter(&transfer)).await;
        }
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(history_start(&response), Some("4"));
        let page = json(response).await;
        let [row] = page["items"].as_array().unwrap().as_slice() else {
            panic!("one movement: {page:?}");
        };
        assert_eq!(row["block_height"].as_u64(), Some(5));
        assert_eq!(row["amount"].as_str(), Some("7"));
        assert_eq!(row["tx_hash"].as_str(), Some(transfer.as_str()));

        let status = |hash: &str| format!("/v1/pipeline/transactions/status?hash={hash}");
        let applied = get(&fixture, &status(&transfer)).await;
        assert_eq!(applied["status"]["kind"].as_str(), Some("Applied"));
        assert_eq!(applied["status"]["block_height"].as_u64(), Some(5));
        assert_eq!(
            refused(&fixture, &status(&history.archived.to_string()), None).await,
            (
                StatusCode::BAD_REQUEST,
                "query_validation_failed".to_owned(),
                archived_block(2),
            )
        );
        let absent = refused(&fixture, &(status(&unknown) + "&scope=local"), None).await;
        assert_eq!(absent.0, StatusCode::NOT_FOUND);
        assert_eq!(
            absent.1,
            iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE
        );

        let detail = |hash: &str| format!("/v1/explorer/transactions/{hash}");
        let current = get(&fixture, &detail(&transfer)).await;
        assert_eq!(current["block"].as_u64(), Some(5));
        for (hash, expected) in [
            (history.archived.to_string(), StatusCode::BAD_REQUEST),
            (unknown, StatusCode::NOT_FOUND),
        ] {
            assert_eq!(refused(&fixture, &detail(&hash), None).await.0, expected);
        }
        fixture.shutdown().await;
    }

    /// The exact bytes of a transaction that the original network committed, and of its payload.
    ///
    /// Heights 2 and 3 are archived in this fixture too. A public block frame holds the signed
    /// transaction once, as the only one of its block. On the wire one version byte precedes it.
    fn signed_before_the_cut(height: u64) -> (Vec<u8>, &'static [u8]) {
        let (frame, signed, payload): (&'static [u8], _, _) = match height {
            2 => (
                iroha_data_model::archive_fixture::proof(2),
                774..2_406,
                916..2_404,
            ),
            3 => (
                iroha_data_model::archive_fixture::proof(3),
                840..2_474,
                982..2_472,
            ),
            _ => unreachable!("no public transaction of height {height} is named here"),
        };
        let wire = [&[1_u8][..], &frame[signed]].concat();
        (wire, &frame[payload])
    }

    /// A client that sends the bytes of an old payment again is refused by the reader of the body,
    /// before any look at State. The account in the bytes has the layout before the cut: its first
    /// eight bytes read as a length far above the size of the body, so the refusal is a limit of
    /// the decoder. The payment is not queued, and the refusal says nothing about its old result.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn a_transaction_signed_before_the_cut_is_refused_before_it_is_read() {
        let (store, _) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        let path = iroha_torii_shared::route_catalog::pipeline::TRANSACTION.path();
        for (height, hash) in [
            (
                2,
                "7f72bb48498bf712842e4f506bbec8e93b4aa56689b14cdd9f3c626c7bdd7fc9",
            ),
            (
                3,
                "d3c1cf0da67bae845ce848ab4efd404b687b902e3be84486ac459c79a63c1b9d",
            ),
        ] {
            let (wire, payload) = signed_before_the_cut(height);
            // The original signature covers this hash, so the bytes are cut at the right places.
            assert_eq!(Hash::new(payload).to_string(), hash);
            let request = Request::post(path)
                .header(header::CONTENT_TYPE, crate::utils::NORITO_MIME_TYPE)
                .body(Body::from(wire))
                .unwrap();
            let (status, code, _) = refusal(path, answer(&fixture, request).await).await;
            assert_eq!(
                (status, code.as_str()),
                (StatusCode::PAYLOAD_TOO_LARGE, "request_payload_too_large"),
                "height {height}"
            );
            let status = format!("/v1/pipeline/transactions/status?hash={hash}&scope=local");
            assert_eq!(
                refused(&fixture, &status, None).await.0,
                StatusCode::NOT_FOUND,
                "height {height}: neither queued nor recorded"
            );
        }
        fixture.shutdown().await;
    }

    #[cfg(feature = "telemetry")]
    async fn assert_height(fixture: RuntimeApiRouterFixture, height: usize) {
        let response = send(&fixture, "/status/blocks", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(&body[..], height.to_string().as_bytes());
        fixture.shutdown().await;
    }

    /// A block watcher reads the true height: the archived blocks count.
    #[cfg(feature = "telemetry")]
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn the_committed_height_counts_the_archived_blocks() {
        let (store, _) = AdoptedTairaStore::with_history();
        let height = store.state().committed_height();
        assert_eq!((store.last_archived(), height), (3, 6));
        assert_height(taira_with(&store, MaybeTelemetry::for_tests()), height).await;
    }

    #[cfg(feature = "telemetry")]
    #[tokio::test]
    async fn the_committed_height_of_an_ordinary_network_counts_from_genesis() {
        let (_chain, fixture) = ordinary_with(MaybeTelemetry::for_tests());
        assert_height(fixture, 2).await;
    }

    /// Discovery uses State alone, so the cut does not change it. An account address in the old text
    /// form is refused by name before any read, not taken for an unknown account.
    #[tokio::test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    async fn discovery_answers_and_an_old_account_address_is_refused_by_name() {
        // An Ed25519 account of the layout before the cut (`specs/account_id_commitment.md`, N7).
        const OLD_ADDRESS: &str = "sorauﾛ1PｺfMﾇﾘｾﾄoﾂﾊﾔH7ZdﾘhﾚmAｸdnｳu1ｱﾄ1ｺﾋuSﾑﾀﾇﾐuHEB5DP";
        let (store, _) = AdoptedTairaStore::with_history();
        let fixture = taira(&store);
        for path in ["/v1/node/capabilities", "/v1/accounts/capabilities"] {
            get(&fixture, path).await;
        }
        let mut segment = String::with_capacity(3 * OLD_ADDRESS.len());
        for byte in OLD_ADDRESS.bytes() {
            write!(segment, "%{byte:02X}").expect("writing to a String");
        }
        for list in ["assets", "permissions"] {
            let path = format!("/v1/accounts/{segment}/{list}/query");
            let body = Some(r#"{"limit":10}"#.to_owned());
            let (status, code, message) = refused(&fixture, &path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{list}");
            assert_eq!(code, "query_validation_failed", "{list}");
            assert!(message.contains("ERR_INVALID_NORM_VERSION"), "{message}");
        }
        fixture.shutdown().await;
    }
}
