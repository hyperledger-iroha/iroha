//! Faucet checks and pages of headers run on admitted blocking workers and leave the threads of
//! the runtime to other requests.
use std::{future::Future, task::Poll};

use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};

use crate::routing::*;

/// A node with two committed blocks and a faucet whose difficulty no answer reaches.
fn faucet_app() -> (crate::SharedAppState, CertifiedTestChain) {
    use crate::tests_runtime_handlers::{
        checked_torii_test_ed25519_keypair, mk_app_state_for_tests,
    };
    use iroha_data_model::{
        account::Account,
        asset::{AssetDefinition, AssetDefinitionId},
        domain::Domain,
    };

    let signer = checked_torii_test_ed25519_keypair(0x63, "blocking read faucet signer");
    let authority = AccountId::new(signer.public_key().clone());
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let definition_id = AssetDefinitionId::derive_from_components(
        domain_id.clone(),
        Name::from_str("xor").expect("asset name"),
    );
    let world = iroha_core::state::World::with_assets(
        [Domain::new(domain_id).build(&authority)],
        [Account::new(authority.clone()).build(&authority)],
        [AssetDefinition::numeric(
            definition_id.clone(),
            "xor".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&authority)],
        [],
        [],
    );
    let mut chain =
        CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).expect("certified chain");
    chain.commit(Vec::new());
    let mut app = mk_app_state_for_tests();
    let unique = Arc::get_mut(&mut app).expect("unique app");
    unique.state = chain.state().clone();
    unique.kura = chain.kura().clone();
    unique.account_faucet = Some(iroha_config::parameters::actual::ToriiFaucet {
        authority,
        private_key_file: "/runtime-only/blocking-read-faucet.key".into(),
        signer,
        asset_definition_id: definition_id.to_string(),
        amount: Quantity::from(5_u32),
        pow_difficulty_bits: std::num::NonZeroU8::MAX,
        pow_scrypt_log_n: 1,
        pow_scrypt_r: 1,
        pow_scrypt_p: 1,
        pow_max_anchor_age_blocks: std::num::NonZeroU64::MIN,
        pow_adaptive_lookback_blocks: 0,
        pow_adaptive_claims_per_extra_bit: 0,
        pow_adaptive_max_extra_bits: 0,
        pow_beacon_seed_enabled: false,
    });
    (app, chain)
}

/// Answer a request on a runtime with one thread whose only blocking worker is taken at first.
/// Until the worker is free the request has to wait with its admission, and another request has
/// to be answered.
fn answer_beside_another<F, T>(request: impl FnOnce(crate::SharedAppState) -> F) -> T
where
    F: Future<Output = T>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .expect("runtime with one thread");
    runtime.block_on(async {
        let (app, _chain) = faucet_app();
        let (entered, running) = tokio::sync::oneshot::channel();
        let (release, parked) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            entered.send(()).expect("the test waits for the worker");
            let _ = parked.recv();
        });
        running.await.expect("the worker is taken");

        let free = app.query_heavy_inflight.available_permits();
        let mut request = std::pin::pin!(request(app.clone()));
        let first = std::future::poll_fn(|cx| Poll::Ready(request.as_mut().poll(cx))).await;
        assert!(
            first.is_pending(),
            "the request did its work on a thread of the runtime"
        );
        assert_eq!(app.query_heavy_inflight.available_permits(), free - 1);

        let Ok(other) = handle_v1_accounts_faucet_policy(app.clone()).await else {
            panic!("another request has to be answered meanwhile");
        };
        assert_eq!(other.into_response().status(), StatusCode::OK);

        drop(release);
        blocker.await.expect("the worker is free again");
        let answer = request.await;
        assert_eq!(app.query_heavy_inflight.available_permits(), free);
        answer
    })
}

fn json_body(response: Response) -> norito::json::Value {
    assert_eq!(response.status(), StatusCode::OK);
    let body = futures::executor::block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
        .expect("response body");
    norito::json::from_slice::<norito::json::Value>(&body).expect("JSON body")
}

#[test]
fn a_wrong_faucet_answer_is_checked_beside_other_requests() {
    let claim = AccountFaucetRequestDto {
        account_id: iroha_test_samples::ALICE_ID.to_string(),
        pow_anchor_height: 2,
        pow_nonce_hex: "00".repeat(32),
    };
    let request = AccountFaucetPrepareRequestDto {
        schema: AccountFaucetPrepareRequestDto::SCHEMA.to_owned(),
        binding: PreparedOperationBindingV1 {
            schema: PreparedOperationBindingV1::SCHEMA.to_owned(),
            semantic_hash_hex: hex::encode(faucet_claim_hash(&claim).as_ref()),
            kind: AccountFaucetPreparedTransactionDto::OPERATION.to_owned(),
            request_id: "63".repeat(32),
            execution_expires_at_unix_ms: u64::MAX,
        },
        claim,
        fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    };
    let answer = answer_beside_another(|app| {
        handle_v1_accounts_faucet_prepare(app, crate::JsonOnly(request))
    });
    match answer.map(|_| ()) {
        Err(Error::AppQueryValidation { message, .. }) => {
            assert_eq!(message, "invalid faucet pow solution");
        }
        other => panic!("a wrong answer has to be refused by name: {other:?}"),
    }
}

#[test]
fn the_faucet_puzzle_is_read_beside_other_requests() {
    let Ok(answer) = answer_beside_another(handle_v1_accounts_faucet_puzzle) else {
        panic!("the puzzle has to be answered");
    };
    let puzzle = json_body(answer.into_response());
    let number = |key: &str| puzzle.get(key).and_then(norito::json::Value::as_u64);
    assert_eq!(number("anchor_height"), Some(2));
    assert_eq!(number("difficulty_bits"), Some(255));
}

#[test]
fn a_page_of_headers_is_read_beside_other_requests() {
    let window = HistoryWindowQuery {
        from: None,
        limit: None,
    };
    let mut accept = axum::http::HeaderMap::new();
    accept.insert(
        header::ACCEPT,
        header::HeaderValue::from_static("application/json"),
    );
    let answer = answer_beside_another(|app| {
        crate::handler_ledger_headers(
            axum::extract::State(app),
            crate::NoritoQuery(window),
            axum::extract::ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 0))),
            accept,
        )
    });
    let page = json_body(answer.expect("a page of headers"));
    assert_eq!(page.as_array().map(Vec::len), Some(2));
}
