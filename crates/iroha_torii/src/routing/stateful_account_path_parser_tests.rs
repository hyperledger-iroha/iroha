use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{
    account::Account,
    domain::{Domain, DomainId},
};
use iroha_test_samples::ALICE_ID;
use std::sync::Arc;
#[tokio::test]
async fn stateful_account_path_parser_resolves_bound_alias_literal() {
    let domain_id: DomainId = DomainId::try_new("banka", "universal").unwrap();
    let authority = ALICE_ID.clone();
    let scoped_account_id = authority.clone();
    let world = World::with(
        [Domain::new(domain_id).build(&authority)],
        [Account::new(scoped_account_id.account().clone()).build(&authority)],
        [],
    );
    let state = Arc::new(State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    bind_account_alias_for_test(&state, &scoped_account_id, "operator@banka.universal");
    let telemetry = MaybeTelemetry::for_tests();
    let (resolved, canonical) = parse_account_path_segment_with_state(
        &state,
        "operator@banka.universal",
        &telemetry,
        ENDPOINT_ACCOUNTS_TRANSACTIONS_QUERY,
    )
    .unwrap();
    assert_eq!(resolved, authority);
    assert_eq!(canonical, authority.to_string());
}
