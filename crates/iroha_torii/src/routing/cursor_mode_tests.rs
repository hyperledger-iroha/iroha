use super::*;
use iroha_core::{
    kura::Kura,
    query::snapshot::{CursorMode, run_on_snapshot_with_mode_arc_and_start_budget},
    query::store::LiveQueryStore,
    smartcontracts::isi::query::QueryLimits,
    state::{State, World},
};
use iroha_data_model::prelude::*;
use iroha_data_model::query::{
    ErasedIterQuery, QueryBox, QueryOutputBatchBox, QueryRequest, QueryWithParams,
    dsl::{CompoundPredicate, SelectorTuple},
    parameters::{FetchSize, QueryParams},
};
use nonzero_ext::nonzero;
use std::sync::Arc;
fn make_minimal_state(authority: &AccountId) -> State {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let domains = (0..3).map(|index| {
        Domain::new(DomainId::try_new(format!("cursor{index}"), "world").unwrap()).build(authority)
    });
    let world = World::with(
        domains,
        [Account::new(authority.clone()).build(authority)],
        [],
    );
    State::new_for_testing(world, kura, query)
}
fn seed_stored_cursor(
    state: &Arc<State>,
    authority: &AccountId,
    gas_budget: u64,
) -> iroha_data_model::query::parameters::ForwardCursor {
    let query_params = QueryParams {
        fetch_size: FetchSize {
            fetch_size: Some(nonzero!(1_u64)),
        },
        ..QueryParams::default()
    };
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains);
    let query_box: QueryBox<QueryOutputBatchBox> = Box::new(ErasedIterQuery::<Domain>::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    ));
    let request = QueryRequest::Start(QueryWithParams::new(&query_box, query_params));
    let response = run_on_snapshot_with_mode_arc_and_start_budget(
        state,
        &state.query_handle,
        authority,
        request,
        CursorMode::Stored,
        QueryLimits::default(),
        Some(gas_budget),
    )
    .unwrap();
    let iroha_data_model::query::QueryResponse::Iterable(response) = response else {
        panic!("FindDomains must produce an iterable response");
    };
    let (_batch, _remaining, cursor) = response.into_parts();
    cursor.unwrap()
}
fn signed_singular_find_active_abi(
    authority: &AccountId,
    signer: &iroha_crypto::KeyPair,
) -> iroha_data_model::query::SignedQuery {
    use iroha_data_model::query::QueryRequest;
    let req = QueryRequest::Singular(
        iroha_data_model::query::prelude::SingularQueryBox::FindAbiVersion(
            iroha_data_model::query::runtime::prelude::FindAbiVersion,
        ),
    )
    .with_authority(authority.clone());
    req.sign(signer)
}
fn checked_cursor_mode_keypair(seed: u8) -> iroha_crypto::KeyPair {
    checked_routing_fixture_keypair(
        seed,
        iroha_crypto::Algorithm::Ed25519,
        "cursor test fixture",
    )
}
#[derive(Clone, Copy)]
enum CursorQueryCase {
    StoredStart { seed: u8, gas_units: u64 },
    StoredContinue,
    Ephemeral,
}
async fn assert_cursor_query(case: CursorQueryCase, permitted: bool) {
    let seed = match case {
        CursorQueryCase::StoredStart { seed, .. } => seed,
        CursorQueryCase::StoredContinue => 0x98,
        CursorQueryCase::Ephemeral => 0x99,
    };
    let keypair = checked_cursor_mode_keypair(seed);
    let authority = AccountId::new(keypair.public_key().clone());
    let mut state = make_minimal_state(&authority);
    state.pipeline.query_default_cursor_mode = match case {
        CursorQueryCase::Ephemeral => iroha_config::parameters::actual::QueryCursorMode::Ephemeral,
        _ => iroha_config::parameters::actual::QueryCursorMode::Stored,
    };
    state.pipeline.query_stored_min_gas_units = 200;
    let state = Arc::new(state);
    let signed = match case {
        CursorQueryCase::StoredContinue => {
            QueryRequest::Continue(seed_stored_cursor(&state, &authority, 250))
                .with_authority(authority)
                .sign(&keypair)
        }
        _ => signed_singular_find_active_abi(&authority, &keypair),
    };
    let options = match case {
        CursorQueryCase::StoredStart { gas_units, .. } => QueryOptions {
            cursor_mode: Some("stored".to_owned()),
            gas_units: Some(gas_units),
            ..QueryOptions::default()
        },
        CursorQueryCase::StoredContinue => QueryOptions {
            cursor_mode: Some("stored".to_owned()),
            ..QueryOptions::default()
        },
        CursorQueryCase::Ephemeral => QueryOptions::default(),
    };
    #[cfg(feature = "telemetry")]
    let telemetry = MaybeTelemetry::for_tests();
    #[cfg(not(feature = "telemetry"))]
    let telemetry = MaybeTelemetry::disabled();
    let result = handle_queries_with_opts(
        state.query_handle.clone(),
        state,
        signed,
        telemetry,
        crate::NoritoQuery(options),
        crate::utils::ResponseFormat::Json,
    )
    .await;
    if permitted {
        assert!(result.is_ok());
    } else {
        assert!(matches!(
            result,
            Err(crate::Error::Query(ValidationFail::NotPermitted(_)))
        ));
    }
}
#[tokio::test]
async fn cursor_modes_enforce_their_gas_budget_rules() {
    for (case, permitted) in [
        (
            CursorQueryCase::StoredStart {
                seed: 0x96,
                gas_units: 100,
            },
            false,
        ),
        (
            CursorQueryCase::StoredStart {
                seed: 0x97,
                gas_units: 250,
            },
            true,
        ),
        (CursorQueryCase::StoredContinue, true),
        (CursorQueryCase::Ephemeral, true),
    ] {
        assert_cursor_query(case, permitted).await;
    }
}
