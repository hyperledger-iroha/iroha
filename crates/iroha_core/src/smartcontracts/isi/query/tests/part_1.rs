use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::{
        Arc, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    AccountId, ChainId, DomainId,
    isi::Log,
    query::{QueryRequest, SingularQueryBox, dsl::CompoundPredicate, prelude::FindParameters},
    transaction::TransactionBuilder,
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use nonzero_ext::nonzero;

use super::*;
use crate::{
    block::*,
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::{Execute, ValidQuery},
    state::{State, StateReadOnly, World, WorldReadOnly},
    sumeragi::network_topology::Topology,
    tx::AcceptedTransaction,
};

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("query algorithm-specific fixture key generation should succeed")
}

fn grant_full_ledger_read(world: &mut World) {
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::query::CanReadAllLedgerData.into();
    world.account_permissions.insert(
        ALICE_ID.clone(),
        std::collections::BTreeSet::from([permission]),
    );
}

fn state_for_iterable_parity(
    mut world: World,
) -> (State, crate::query::store::LiveQueryStoreHandle) {
    grant_full_ledger_read(&mut world);
    let handle = LiveQueryStore::start_test();
    let state = State::new(world, Kura::blank_kura_for_testing(), handle.clone());
    (state, handle)
}

fn state_for_iterable_dispatch(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) {
    let handle = configured_query_handle();
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        handle.clone(),
        ChainId::from("chain"),
    );
    (state, handle)
}

fn state_for_default_dispatch(world: World) -> (State, crate::query::store::LiveQueryStoreHandle) {
    let handle = configured_query_handle();
    let state = State::new(world, Kura::blank_kura_for_testing(), handle.clone());
    (state, handle)
}

fn configured_query_handle() -> crate::query::store::LiveQueryStoreHandle {
    use iroha_config::parameters::actual::LiveQueryStore as StoreCfg;
    use iroha_futures::supervisor::ShutdownSignal;

    let store = Arc::new(LiveQueryStore::from_config(
        StoreCfg::default(),
        ShutdownSignal::new(),
    ));
    crate::query::store::LiveQueryStoreHandle::new(store)
}

fn test_domain(name: &str) -> Domain {
    Domain::new(DomainId::try_new(name, "universal").unwrap()).build(&ALICE_ID)
}

fn unsorted_query_params(fetch_size: NonZeroU64) -> QueryParams {
    QueryParams {
        fetch_size: FetchSize::new(Some(fetch_size)),
        ..QueryParams::default()
    }
}

fn query_request_with_box(
    qbox: QueryBox<QueryOutputBatchBox>,
    params: QueryParams,
) -> QueryRequest {
    #[cfg(feature = "fast_dsl")]
    let query = iroha_data_model::query::QueryWithParams::new(&qbox, params);
    #[cfg(not(feature = "fast_dsl"))]
    let query = iroha_data_model::query::QueryWithParams::new(qbox, params);
    QueryRequest::Start(query)
}

fn execute_iterable_request(
    request: QueryRequest,
    state: &State,
    handle: &crate::query::store::LiveQueryStoreHandle,
) -> Result<QueryOutput> {
    let state_view = state.view();
    let validated = ValidQueryRequest::validate_for_client_parts(
        request,
        &ALICE_ID,
        &state_view,
        QueryLimits::default(),
    )?;
    let QueryResponse::Iterable(output) = validated.execute(handle, &state_view, &ALICE_ID)? else {
        panic!("expected iterable")
    };
    Ok(output)
}

fn execute_iterable_request_checked(
    request: QueryRequest,
    state: &State,
    handle: &crate::query::store::LiveQueryStoreHandle,
    expectations: (&str, &str, &'static str),
) -> QueryOutput {
    let (validation_expectation, execution_expectation, response_expectation) = expectations;
    let state_view = state.view();
    let validated = ValidQueryRequest::validate_for_client_parts(
        request,
        &ALICE_ID,
        &state_view,
        QueryLimits::default(),
    )
    .expect(validation_expectation);
    expect_iterable_response(
        validated
            .execute(handle, &state_view, &ALICE_ID)
            .expect(execution_expectation),
        response_expectation,
    )
}

fn execute_boxed_iterable(
    qbox: QueryBox<QueryOutputBatchBox>,
    params: QueryParams,
    state: &State,
    handle: &crate::query::store::LiveQueryStoreHandle,
) -> Result<QueryOutput> {
    execute_iterable_request(query_request_with_box(qbox, params), state, handle)
}

fn domains_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<Domain> {
    match batch.into_iter().next().expect("slice") {
        QueryOutputBatchBox::Domain(domains) => domains,
        other => panic!("unexpected batch variant: {other:?}"),
    }
}

fn accounts_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<Account> {
    match batch.into_iter().next().expect("slice") {
        QueryOutputBatchBox::Account(accounts) => accounts,
        other => panic!("unexpected batch variant: {other:?}"),
    }
}

fn account_ids_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<AccountId> {
    let accounts = match batch.into_iter().next().expect("single tuple element") {
        QueryOutputBatchBox::Account(accounts) => accounts,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    accounts
        .into_iter()
        .map(|account| account.id().clone())
        .collect()
}

fn expect_iterable_response(response: QueryResponse, expectation: &'static str) -> QueryOutput {
    let QueryResponse::Iterable(output) = response else {
        std::panic::panic_any(expectation)
    };
    output
}

fn nfts_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<Nft> {
    match batch.into_iter().next().expect("slice") {
        QueryOutputBatchBox::Nft(nfts) => nfts,
        other => panic!("unexpected batch variant: {other:?}"),
    }
}

fn block_headers_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<BlockHeader> {
    match batch.into_iter().next().expect("slice") {
        QueryOutputBatchBox::BlockHeader(headers) => headers,
        other => panic!("unexpected batch variant: {other:?}"),
    }
}

fn three_ranked_domains() -> [Domain; 3] {
    let mut d1 = test_domain("d1");
    let mut d2 = test_domain("d2");
    let d3 = test_domain("d3");
    d1.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));
    d2.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
    [d1, d2, d3]
}

fn ranked_domain_world() -> (World, [DomainId; 3]) {
    let [d1, d2, d3] = three_ranked_domains();
    let ids = [d1.id.clone(), d2.id.clone(), d3.id.clone()];
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    (World::with([d1, d2, d3], [account], []), ids)
}

fn nft_parity_world() -> (World, [NftId; 2]) {
    let domain = test_domain("w");
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let n1 = Nft::new("n1$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID);
    let n2 = Nft::new("n2$w.universal".parse().unwrap(), Metadata::default()).build(&ALICE_ID);
    let ids = [n1.id().clone(), n2.id().clone()];
    (
        World::with_assets([domain], [account], [], [], [n1, n2]),
        ids,
    )
}

fn find_transactions_request_with_filter(
    params: QueryParams,
    filter: CompoundPredicate<CommittedTransaction>,
) -> QueryRequest {
    let payload = norito::codec::Encode::encode(
        &iroha_data_model::query::transaction::prelude::FindTransactions,
    );
    let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<
        CommittedTransaction,
    >::new(filter, SelectorTuple::default(), payload));
    #[cfg(feature = "fast_dsl")]
    let query = iroha_data_model::query::QueryWithParams::new(&qbox, params);
    #[cfg(not(feature = "fast_dsl"))]
    let query = iroha_data_model::query::QueryWithParams::new(qbox, params);
    QueryRequest::Start(query)
}

fn validate_transaction_query(
    params: QueryParams,
    state_view: &crate::state::StateView<'_>,
    limits: QueryLimits,
    expectation: &str,
) -> ValidQueryRequest {
    validate_filtered_transaction_query(
        params,
        CompoundPredicate::PASS,
        state_view,
        limits,
        expectation,
    )
}

fn validate_filtered_transaction_query(
    params: QueryParams,
    filter: CompoundPredicate<CommittedTransaction>,
    state_view: &crate::state::StateView<'_>,
    limits: QueryLimits,
    expectation: &str,
) -> ValidQueryRequest {
    ValidQueryRequest::validate_for_client_parts(
        find_transactions_request_with_filter(params, filter),
        &ALICE_ID,
        state_view,
        limits,
    )
    .expect(expectation)
}

fn transactions_from_batch(batch: QueryOutputBatchBoxTuple) -> Vec<CommittedTransaction> {
    match batch.into_iter().next().expect("transaction batch") {
        QueryOutputBatchBox::CommittedTransaction(transactions) => transactions,
        other => panic!("unexpected transaction batch: {other:?}"),
    }
}

fn matching_transactions(
    filter: CompoundPredicate<CommittedTransaction>,
    state_view: &crate::state::StateView<'_>,
) -> Result<Vec<CommittedTransaction>> {
    Ok(ValidQuery::execute(FindTransactions, filter, state_view)?.collect())
}

fn iterable_request_with_box(qbox: QueryBox<QueryOutputBatchBox>) -> ValidQueryRequest {
    ValidQueryRequest {
        request: query_request_with_box(qbox, QueryParams::default()),
        limits: QueryLimits::default(),
    }
}

fn domain_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
    iterable_request_with_box(erased_domain_query(payload))
}

fn transaction_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
    iterable_request_with_box(Box::new(iroha_data_model::query::ErasedIterQuery::<
        CommittedTransaction,
    >::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    )))
}

fn block_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
    iterable_request_with_box(Box::new(iroha_data_model::query::ErasedIterQuery::<
        iroha_data_model::block::SignedBlock,
    >::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    )))
}

fn role_request_with_payload(payload: Vec<u8>) -> ValidQueryRequest {
    iterable_request_with_box(Box::new(iroha_data_model::query::ErasedIterQuery::<
        iroha_data_model::role::Role,
    >::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    )))
}

fn erased_domain_query(payload: Vec<u8>) -> QueryBox<QueryOutputBatchBox> {
    Box::new(iroha_data_model::query::ErasedIterQuery::<
        iroha_data_model::domain::Domain,
    >::new(
        CompoundPredicate::PASS, SelectorTuple::default(), payload
    ))
}

#[test]
fn iterable_query_payload_decode_is_canonical_and_variant_safe() {
    use iroha_data_model::query::{
        account::prelude::FindAccountsWithAsset,
        domain::prelude::{FindDomains, FindDomainsByAccountId},
    };

    let unit_payload = norito::codec::Encode::encode(&FindDomains);
    assert!(decode_iter_query_payload_exact::<FindDomains>(&unit_payload).is_some());

    let mut trailing_unit_payload = unit_payload;
    trailing_unit_payload.push(0xA5);
    assert!(
        decode_iter_query_payload_exact::<FindDomains>(&trailing_unit_payload).is_none(),
        "a unit query must not accept nonempty or trailing payload bytes"
    );

    let parameterized = FindDomainsByAccountId {
        id: ALICE_ID.clone(),
    };
    let parameterized_payload = norito::codec::Encode::encode(&parameterized);
    assert!(
        decode_iter_query_payload_exact::<FindDomainsByAccountId>(&parameterized_payload).is_some()
    );
    assert!(
        decode_iter_query_payload_exact::<FindDomains>(&parameterized_payload).is_none(),
        "a parameterized payload must not collide with the global unit query"
    );

    let mut trailing_parameterized_payload = parameterized_payload;
    trailing_parameterized_payload.push(0x5A);
    assert!(
        decode_iter_query_payload_exact::<FindDomainsByAccountId>(&trailing_parameterized_payload)
            .is_none(),
        "a parameterized query must reject trailing payload bytes"
    );

    let other_parameterized_payload = norito::codec::Encode::encode(&FindAccountsWithAsset {
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect("valid domain"),
            "rose".parse().expect("valid asset name"),
        ),
    });
    assert!(
        decode_iter_query_payload_exact::<FindDomains>(&other_parameterized_payload).is_none(),
        "another query variant's payload must not become a global domain query"
    );
}

#[test]
fn stored_query_revalidation_archive_ignores_ambient_norito_layout() {
    let request = block_request_with_payload(Vec::new()).request;
    let canonical = encode_stored_query_revalidation_request(&request)
        .expect("encode canonical stored-query request");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    assert_ne!(
        norito::to_bytes(&request).expect("encode alternate-layout stored-query request"),
        canonical,
        "fixture must exercise a distinct ambient Norito layout"
    );
    assert_eq!(
        encode_stored_query_revalidation_request(&request)
            .expect("encode stored-query request under alternate ambient layout"),
        canonical
    );
}

#[tokio::test]
async fn iterable_query_engines_reject_noncanonical_payloads_before_global_execution() -> Result<()>
{
    use iroha_data_model::query::{
        account::prelude::FindAccountsWithAsset,
        domain::prelude::{FindDomains, FindDomainsByAccountId},
    };

    let state = state_with_test_blocks_and_transactions(1, 1, 0)?;
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();

    let mut trailing_unit = norito::codec::Encode::encode(&FindDomains);
    trailing_unit.push(0xA5);
    let mut trailing_parameterized = norito::codec::Encode::encode(&FindDomainsByAccountId {
        id: ALICE_ID.clone(),
    });
    trailing_parameterized.push(0x5A);
    let cross_variant = norito::codec::Encode::encode(&FindAccountsWithAsset {
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect("valid domain"),
            "rose".parse().expect("valid asset name"),
        ),
    });

    for (case, payload) in [
        ("trailing unit bytes", trailing_unit),
        ("trailing parameterized bytes", trailing_parameterized),
        ("cross-variant parameterized bytes", cross_variant),
        ("malformed bytes", vec![0xFF, 0x00, 0xA5]),
    ] {
        assert!(
            domain_request_with_payload(payload.clone())
                .execute(&query_handle, &state_view, &ALICE_ID)
                .is_err(),
            "stored execution accepted {case} as a global domain query"
        );
        assert!(
            domain_request_with_payload(payload.clone())
                .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
                .is_err(),
            "ephemeral execution accepted {case} as a global domain query"
        );
        assert!(
            <QueryBox<QueryOutputBatchBox> as ExecuteQueryBox>::execute(
                erased_domain_query(payload),
                &state_view,
                &QueryParams::default(),
            )
            .is_err(),
            "direct QueryBox execution accepted {case} as a global domain query"
        );
    }

    let cross_variant = norito::codec::Encode::encode(&FindAccountsWithAsset {
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect("valid domain"),
            "rose".parse().expect("valid asset name"),
        ),
    });
    let unit_query_cases: [(&str, fn(Vec<u8>) -> ValidQueryRequest); 3] = [
        ("transaction history", transaction_request_with_payload),
        ("signed blocks", block_request_with_payload),
        ("roles", role_request_with_payload),
    ];
    for (item, make_request) in unit_query_cases {
        assert!(
            make_request(cross_variant.clone())
                .execute(&query_handle, &state_view, &ALICE_ID)
                .is_err(),
            "stored execution treated FindAccountsWithAsset bytes as global {item}"
        );
        assert!(
            make_request(cross_variant.clone())
                .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
                .is_err(),
            "ephemeral execution treated FindAccountsWithAsset bytes as global {item}"
        );
    }

    let unsupported_request = || {
        iterable_request_with_box(Box::new(iroha_data_model::query::ErasedIterQuery::<
            QueryOutputBatchBox,
        >::new(
            CompoundPredicate::PASS,
            SelectorTuple::default(),
            Vec::new(),
        )))
    };
    assert!(
        unsupported_request()
            .execute(&query_handle, &state_view, &ALICE_ID)
            .is_err(),
        "the fast-DSL unknown-type carrier must not execute as a stored domain query"
    );
    assert!(
        unsupported_request()
            .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
            .is_err(),
        "the fast-DSL unknown-type carrier must not execute as an ephemeral domain query"
    );

    Ok(())
}

#[tokio::test]
async fn validate_for_client_world_parts_matches_state_view_path() {
    let state = State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let limits = QueryLimits::default();

    ValidQueryRequest::validate_for_client_parts(
        QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters)),
        &ALICE_ID,
        &state.view(),
        limits,
    )
    .expect("state-view validation should pass");

    let world = state.world_view();
    let latest_block = state.latest_block_header_fast();
    ValidQueryRequest::validate_for_client_world_parts(
        QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters)),
        &ALICE_ID,
        &world,
        latest_block,
        limits,
    )
    .expect("world validation should pass");
}

#[tokio::test]
async fn ephemeral_sorted_query_respects_offset_and_limit() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};
    use nonzero_ext::nonzero;

    let mut d1 = test_domain("d1");
    let mut d2 = test_domain("d2");
    let mut d3 = test_domain("d3");
    let d4 = test_domain("d4");
    d1.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
    d2.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));
    d3.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(3)));

    let params = QueryParams {
        pagination: Pagination {
            offset: 1,
            limit: Some(nonzero!(2_u64)),
        },
        sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
        fetch_size: FetchSize {
            fetch_size: Some(nonzero!(2_u64)),
        },
    };

    let selector = SelectorTuple::<Domain>::default();
    let (output, _processed_items) = apply_query_postprocessing_ephemeral_with_budget(
        vec![d4, d3.clone(), d1, d2.clone()].into_iter(),
        selector,
        &params,
        QueryLimits::default(),
        None,
    )
    .expect("postprocess");

    let (batch, remaining, cursor) = output.into_parts();
    assert!(cursor.is_none());
    assert_eq!(remaining, 0);
    let v = domains_from_batch(batch);
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].id, d2.id);
    assert_eq!(v[1].id, d3.id);
}

fn domain_with_query_payload(name: &str, payload_bytes: usize, rank: u64) -> Domain {
    let mut domain =
        Domain::new(DomainId::try_new(name, "universal").expect("domain id")).build(&ALICE_ID);
    domain.metadata_mut().insert(
        "payload".parse().expect("metadata key"),
        Json::new("x".repeat(payload_bytes)),
    );
    domain
        .metadata_mut()
        .insert("rank".parse().expect("metadata key"), Json::new(rank));
    domain
}

#[test]
fn query_budget_enforces_the_shared_item_and_byte_limit() {
    let value = Permission::new("query_budget".to_owned(), Json::new("small"));
    let bytes = bounded_bare_encoded_len(&value, u64::MAX).expect("measure permission");
    let budget = QueryExecutionBudget::from_weighted_limit(bytes, bytes, 1);
    assert_eq!(budget.max_items(), 1);
    assert_eq!(budget.max_bytes(), bytes);

    let error = QueryExecutionStats::default()
        .record_item(&value, Some(budget))
        .expect_err("item and byte work must share one budget");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

fn root_account_alias(label: &str) -> iroha_data_model::account::AccountAlias {
    iroha_data_model::account::AccountAlias::domainless(
        label.parse().expect("alias label"),
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
}

fn test_contract_manifest(
    code_hash: Hash,
    seiyaku_name: String,
) -> iroha_data_model::smart_contract::manifest::ContractManifest {
    iroha_data_model::smart_contract::manifest::ContractManifest {
        seiyaku_name: Some(seiyaku_name),
        code_hash: Some(code_hash),
        abi_hash: None,
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        error_codes: None,
        kotoba: None,
        provenance: None,
    }
}

fn state_with_contract_manifest(
    code_hash: Hash,
    manifest: iroha_data_model::smart_contract::manifest::ContractManifest,
) -> State {
    let mut world = World::default();
    world.contract_manifests.insert(code_hash, manifest);
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn contract_manifest_query(code_hash: Hash) -> SingularQueryBox {
    SingularQueryBox::FindContractManifestByCodeHash(
        iroha_data_model::query::smart_contract::prelude::FindContractManifestByCodeHash {
            code_hash,
        },
    )
}

fn assert_metered_sorafs_query_fails_closed(
    query: fn() -> SingularQueryBox,
    preflight_expectation: &str,
    preflight_message: &str,
    dispatch_expectation: &str,
    dispatch_message: &str,
) {
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let preflight_error = preflight_singular_source_materialization(
        &query(),
        &view,
        Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)),
    )
    .expect_err(preflight_expectation);
    assert!(
        matches!(
            &preflight_error,
            Error::Conversion(message) if message.contains(preflight_message)
        ),
        "unexpected preflight error: {preflight_error}"
    );

    let dispatch_error =
        ExecuteSingularQuery::execute(query(), &view).expect_err(dispatch_expectation);
    assert!(
        matches!(
            &dispatch_error,
            Error::Conversion(message) if message.contains(dispatch_message)
        ),
        "unexpected dispatch error: {dispatch_error}"
    );
}

#[test]
fn singular_alias_preflight_uses_the_index_and_rejects_large_account_before_clone() {
    let alias = root_account_alias("budgeted-alias");
    let account_id = ALICE_ID.clone();
    let mut metadata = iroha_data_model::metadata::Metadata::default();
    metadata.insert(
        "oversized".parse().expect("metadata key"),
        Json::new("x".repeat(128 * 1024)),
    );
    let account = Account::new(account_id.clone())
        .with_metadata(metadata)
        .build(&account_id);
    let mut world = World::with([], [account], []);
    let selector = crate::sns::selector_for_account_alias(
        &alias,
        &iroha_data_model::nexus::DataSpaceCatalog::default(),
    )
    .expect("SNS selector");
    let address = iroha_data_model::account::AccountAddress::from_account_id(&account_id)
        .expect("account address");
    let lease = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        account_id.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        iroha_data_model::metadata::Metadata::default(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&lease),
    );
    world
        .account_aliases
        .insert(alias.clone(), account_id.clone());
    world.account_rekey_records.insert(
        alias.clone(),
        iroha_data_model::account::rekey::AccountRekeyRecord::new(
            alias.clone(),
            account_id.clone(),
        ),
    );
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let query = SingularQueryBox::FindAccountByAlias(
        iroha_data_model::query::account::prelude::FindAccountByAlias { alias },
    );
    let budget = QueryExecutionBudget::from_weighted_limit(512, 0, 1);

    let error = preflight_singular_source_materialization(&query, &state.view(), Some(budget))
        .expect_err("large indexed account must fail before materialization");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

#[test]
fn singular_alias_preflight_never_falls_back_to_a_world_scan() {
    let alias = root_account_alias("unindexed-alias");
    let account_id = ALICE_ID.clone();
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([], [account], []);
    let (replacement_id, replacement_value) = iroha_data_model::IntoKeyValue::into_key_value(
        Account::new(account_id.clone())
            .with_label(Some(alias.clone()))
            .build(&account_id),
    );
    let mut block = world.block();
    {
        let mut transaction = block.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        transaction.insert_account_for_testing(replacement_id, replacement_value);
        transaction.apply();
    }
    block.commit();
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let query = SingularQueryBox::FindAccountByAlias(
        iroha_data_model::query::account::prelude::FindAccountByAlias { alias },
    );

    let error = preflight_singular_source_materialization(
        &query,
        &state.view(),
        Some(QueryExecutionBudget::from_weighted_limit(1_000_000, 1, 1)),
    )
    .expect_err("unindexed aliases must fail closed without scanning accounts");
    assert!(matches!(error, Error::Conversion(_)));
}

#[test]
fn proof_outcome_singular_query_is_dispatched_but_metered_ivm_fails_closed() {
    assert_metered_sorafs_query_fails_closed(
        || {
            SingularQueryBox::FindSorafsProofOutcomeEvents(
                iroha_data_model::query::sorafs::prelude::FindSorafsProofOutcomeEvents {
                    expected_finalized_cursor: None,
                    after: None,
                    limit: 1,
                },
            )
        },
        "metered IVM query must reject decode-heavy materialization",
        "SoraFS proof-outcome query",
        "empty test state has no finalized anchor",
        "require at least one committed block",
    );
}

#[test]
fn singular_manifest_preflight_rejects_large_record_before_clone() {
    let code_hash = Hash::new(b"large-manifest");
    let manifest = test_contract_manifest(code_hash, "x".repeat(128 * 1024));
    let state = state_with_contract_manifest(code_hash, manifest);
    let query = contract_manifest_query(code_hash);

    let error = preflight_singular_source_materialization(
        &query,
        &state.view(),
        Some(QueryExecutionBudget::from_weighted_limit(512, 0, 1)),
    )
    .expect_err("large manifest must fail before materialization");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

#[test]
fn singular_preflight_work_is_charged_and_exact_budget_passes() {
    let code_hash = Hash::new(b"metered-manifest");
    let manifest = test_contract_manifest(code_hash, "metered".repeat(32));
    let state = state_with_contract_manifest(code_hash, manifest.clone());
    let query = contract_manifest_query(code_hash);
    let output = SingularQueryOutputBox::ContractManifest(manifest.clone());
    let response = QueryResponse::Singular(output.clone());
    let source_bytes =
        bounded_bare_encoded_len(&manifest, u64::MAX).expect("measure borrowed manifest");
    let output_bytes = bounded_bare_encoded_len(&output, u64::MAX).expect("measure generic output");
    let response_bytes =
        bounded_framed_encoded_len(&response, u64::MAX).expect("measure framed response");
    let exact_units = 1_u64
        .saturating_add(source_bytes)
        .saturating_add(output_bytes)
        .saturating_add(response_bytes);

    let tight_budget = QueryExecutionBudget::from_weighted_limit(
        exact_units.saturating_sub(source_bytes).saturating_sub(1),
        1,
        1,
    );
    let measured =
        preflight_singular_source_materialization(&query, &state.view(), Some(tight_budget))
            .expect("borrowed source fits the initial preflight window");
    assert_eq!(measured, source_bytes);
    let mut tight_stats = QueryExecutionStats::default();
    tight_stats
        .record_preflighted_item(measured, Some(tight_budget))
        .expect("item and preflight source fit before owned materialization");
    tight_stats
        .record_value_bytes(&output, Some(tight_budget))
        .expect("generic output still fits");
    assert!(matches!(
        tight_stats.record_response(&response, Some(tight_budget)),
        Err(Error::GasBudgetExceeded)
    ));

    let exact_budget = QueryExecutionBudget::from_weighted_limit(exact_units, 1, 1);
    let measured =
        preflight_singular_source_materialization(&query, &state.view(), Some(exact_budget))
            .expect("exact budget admits borrowed source");
    let mut exact_stats = QueryExecutionStats::default();
    exact_stats
        .record_preflighted_item(measured, Some(exact_budget))
        .expect("charge borrowed source");
    exact_stats
        .record_value_bytes(&output, Some(exact_budget))
        .expect("charge generic output");
    exact_stats
        .record_response(&response, Some(exact_budget))
        .expect("charge framed response");
    assert_eq!(exact_stats.processed_items(), 1);
    assert_eq!(exact_stats.processed_bytes(), exact_units - 1);
}

#[test]
fn ephemeral_offset_charges_bytes_for_skipped_values() {
    let oversized = domain_with_query_payload("oversized", 128 * 1024, 0);
    let retained = domain_with_query_payload("retained", 8, 1);
    let oversized_bytes =
        bounded_bare_encoded_len(&oversized, u64::MAX).expect("measure oversized domain");
    let params = QueryParams {
        pagination: Pagination::new(None, 1),
        fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        ..QueryParams::default()
    };
    let budget = QueryExecutionBudget::from_weighted_limit(oversized_bytes.saturating_sub(1), 0, 1);

    let error = apply_query_postprocessing_ephemeral_with_budget(
        vec![oversized, retained].into_iter(),
        SelectorTuple::default(),
        &params,
        QueryLimits::new(2),
        Some(budget),
    )
    .expect_err("an oversized skipped value must exhaust the byte budget");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

#[test]
fn ephemeral_sort_rejects_oversized_values_before_retaining_them() {
    let oversized = domain_with_query_payload("oversized-sort", 128 * 1024, 2);
    let small = domain_with_query_payload("small-sort", 8, 1);
    let oversized_bytes =
        bounded_bare_encoded_len(&oversized, u64::MAX).expect("measure oversized domain");
    let params = QueryParams {
        sorting: Sorting::by_metadata_key("rank".parse().expect("sort key")),
        fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        ..QueryParams::default()
    };
    let budget = QueryExecutionBudget::from_weighted_limit(oversized_bytes, 1, 1);

    let error = apply_query_postprocessing_ephemeral_with_budget(
        vec![oversized, small].into_iter(),
        SelectorTuple::default(),
        &params,
        QueryLimits::new(2),
        Some(budget),
    )
    .expect_err("sorting must meter a value before inserting it into the heap");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

#[derive(norito::derive::NoritoSerialize)]
struct CountingTiebreakValue {
    id: u8,
}

static TIEBREAK_DERIVATIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

impl SortableQueryOutput for CountingTiebreakValue {
    type TiebreakKey = Vec<u8>;

    fn get_metadata_sorting_key(&self, _key: &Name) -> Option<&Json> {
        None
    }

    fn tiebreak_key(&self) -> Self::TiebreakKey {
        TIEBREAK_DERIVATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        vec![self.id; 16 * 1024]
    }

    fn bounded_tiebreak_key_len(&self, limit: u64) -> Result<u64, Error> {
        let encoded = 8_u64.saturating_add(16 * 1024);
        (encoded <= limit)
            .then_some(encoded)
            .ok_or(Error::GasBudgetExceeded)
    }
}

#[test]
fn ephemeral_sort_derives_and_charges_each_large_tiebreak_key_once() {
    TIEBREAK_DERIVATIONS.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut stats = QueryExecutionStats::default();
    let values = (0_u8..32).map(|id| CountingTiebreakValue { id });
    let budget = QueryExecutionBudget::from_weighted_limit(2_000_000, 1, 1);

    let (sorted, count) = collect_ephemeral_sorted_prefix(
        values,
        &"unused".parse().expect("sort key"),
        SortOrder::Asc,
        16,
        Some(budget),
        &mut stats,
    )
    .expect("sort values with precomputed keys");

    assert_eq!(count, 32);
    assert_eq!(sorted.len(), 16);
    assert_eq!(
        TIEBREAK_DERIVATIONS.load(std::sync::atomic::Ordering::Relaxed),
        32,
        "sorting comparisons must reuse the one admitted key per item",
    );
    assert!(stats.processed_bytes() >= 32 * 16 * 1024);
}

#[test]
fn ephemeral_sort_rejects_large_tiebreak_key_before_materialization() {
    TIEBREAK_DERIVATIONS.store(0, std::sync::atomic::Ordering::Relaxed);
    let value = CountingTiebreakValue { id: 7 };
    let item_bytes = bounded_bare_encoded_len(&value, u64::MAX).expect("measure item");
    let key_bytes = value
        .bounded_tiebreak_key_len(u64::MAX)
        .expect("measure tiebreak key");
    let budget = QueryExecutionBudget::from_weighted_limit(
        item_bytes.saturating_add(key_bytes).saturating_sub(1),
        0,
        1,
    );
    let mut stats = QueryExecutionStats::default();
    stats
        .record_item(&value, Some(budget))
        .expect("item fits before its large key");

    let error = materialize_admitted_tiebreak_key(&value, &mut stats, Some(budget))
        .expect_err("oversized key must fail its allocation-free preflight");
    assert!(matches!(error, Error::GasBudgetExceeded));
    assert_eq!(
        TIEBREAK_DERIVATIONS.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "rejected keys must never be constructed",
    );
}

#[test]
fn singular_response_is_measured_before_host_serialization() {
    let domain = domain_with_query_payload("singular-budget", 64 * 1024, 0);
    let output = SingularQueryOutputBox::Domain(domain);
    let response = QueryResponse::Singular(output.clone());
    let item_bytes = bounded_bare_encoded_len(&output, u64::MAX).expect("measure singular output");
    let response_bytes =
        bounded_framed_encoded_len(&response, u64::MAX).expect("measure query response");
    assert_eq!(
        response_bytes,
        u64::try_from(
            norito::to_bytes(&response)
                .expect("encode query response")
                .len()
        )
        .expect("response length fits u64"),
        "manual Norito framing measurement must match the canonical codec",
    );
    let budget = QueryExecutionBudget::from_weighted_limit(
        item_bytes.saturating_add(response_bytes).saturating_sub(1),
        0,
        1,
    );
    let mut stats = QueryExecutionStats::default();
    stats
        .record_item(&output, Some(budget))
        .expect("singular item alone fits");

    let error = stats
        .record_response(&response, Some(budget))
        .expect_err("framed response must be admitted before serialization");
    assert!(matches!(error, Error::GasBudgetExceeded));
}

#[test]
fn query_budget_allows_a_legitimate_offset_page() {
    let skipped = domain_with_query_payload("skip-ok", 16, 0);
    let first = domain_with_query_payload("first-ok", 16, 1);
    let second = domain_with_query_payload("second-ok", 16, 2);
    let byte_budget = [&skipped, &first, &second]
        .into_iter()
        .map(|value| bounded_bare_encoded_len(value, u64::MAX).expect("measure domain"))
        .fold(0_u64, u64::saturating_add);
    let params = QueryParams {
        pagination: Pagination::new(Some(nonzero!(2_u64)), 1),
        fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
        ..QueryParams::default()
    };
    let budget = QueryExecutionBudget::from_weighted_limit(byte_budget.saturating_add(2), 1, 1);

    let (output, stats) = apply_query_postprocessing_ephemeral_with_budget(
        vec![skipped, first.clone(), second.clone()].into_iter(),
        SelectorTuple::default(),
        &params,
        QueryLimits::new(3),
        Some(budget),
    )
    .expect("legitimate offset page should fit its exact budget");
    let iterable_response = QueryResponse::Iterable(output.clone());
    assert_eq!(
        bounded_framed_encoded_len(&iterable_response, u64::MAX)
            .expect("measure iterable response"),
        u64::try_from(
            norito::to_bytes(&iterable_response)
                .expect("encode iterable response")
                .len(),
        )
        .expect("response length fits u64"),
        "iterable framing measurement must match the canonical codec",
    );
    assert_eq!(stats.processed_items(), 2);
    assert_eq!(stats.processed_bytes(), byte_budget);
    assert_eq!(
        domain_ids_from_batch(output.batch),
        vec![first.id, second.id]
    );
}

#[tokio::test]
async fn ephemeral_unsorted_query_returns_first_batch_and_remaining_without_cursor() {
    let d1 = test_domain("d1");
    let d2 = test_domain("d2");
    let d3 = test_domain("d3");
    let params = unsorted_query_params(nonzero!(2_u64));
    let selector = SelectorTuple::<Domain>::default();

    let (output, stats) = apply_query_postprocessing_ephemeral_with_budget(
        vec![d1.clone(), d2.clone(), d3].into_iter(),
        selector,
        &params,
        QueryLimits::default(),
        None,
    )
    .expect("postprocess");

    let (batch, remaining, cursor) = output.into_parts();
    assert!(cursor.is_none());
    assert_eq!(remaining, 1);
    assert_eq!(stats.processed_items(), 3);
    assert_eq!(domain_ids_from_batch(batch), vec![d1.id, d2.id]);
}

#[tokio::test]
async fn ephemeral_unsorted_bounded_count_stops_after_probe_item() {
    let d1 = test_domain("d1");
    let d2 = test_domain("d2");
    let d3 = test_domain("d3");
    let d4 = test_domain("d4");
    let params = unsorted_query_params(nonzero!(2_u64));
    let selector = SelectorTuple::<Domain>::default();

    let (output, stats) = apply_query_postprocessing_ephemeral_with_budget(
        vec![d1.clone(), d2.clone(), d3, d4].into_iter(),
        selector,
        &params,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        None,
    )
    .expect("postprocess");

    assert_eq!(output.remaining_items, None);
    assert!(output.has_more);
    let (batch, remaining_hint, cursor) = output.into_parts();
    assert!(cursor.is_none());
    assert_eq!(remaining_hint, 0);
    assert_eq!(stats.processed_items(), 3);
    assert_eq!(domain_ids_from_batch(batch), vec![d1.id, d2.id]);
}

#[tokio::test]
async fn stored_unsorted_bounded_cursor_materializes_owned_tail_without_exact_count() {
    let domains = ["d1", "d2", "d3", "d4", "d5"]
        .into_iter()
        .map(test_domain)
        .collect::<Vec<_>>();
    let expected_ids = domains
        .iter()
        .map(|domain| domain.id.clone())
        .collect::<Vec<_>>();
    let visited = Arc::new(AtomicUsize::new(0));
    let visited_for_iter = Arc::clone(&visited);
    let iter = domains.into_iter().inspect(move |_| {
        visited_for_iter.fetch_add(1, Ordering::SeqCst);
    });

    let params = unsorted_query_params(nonzero!(2_u64));
    let prepared = prepare_stored_unsorted_bounded_start(
        iter,
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
    )
    .expect("bounded prepared start");

    assert_eq!(
        visited.load(Ordering::SeqCst),
        expected_ids.len(),
        "stored bounded start must own the continuation tail before inserting it into the shared live query store"
    );
    assert_eq!(prepared.remaining_items, None);
    assert!(prepared.deferred_continuation.is_some());

    let handle = LiveQueryStore::start_test();
    let first = handle
        .handle_iter_start_prepared(prepared, &ALICE_ID, None)
        .expect("store prepared");
    assert_eq!(first.remaining_items, None);
    assert!(first.has_more);
    let (first_batch, first_remaining_hint, cursor) = first.into_parts();
    assert_eq!(first_remaining_hint, 0);
    assert_eq!(
        domain_ids_from_batch(first_batch),
        expected_ids[0..2].to_vec()
    );

    let second = handle
        .handle_iter_continue(cursor.expect("first cursor"), &ALICE_ID)
        .expect("second page");
    assert_eq!(second.remaining_items, None);
    assert!(second.has_more);
    let (second_batch, _, cursor) = second.into_parts();
    assert_eq!(
        domain_ids_from_batch(second_batch),
        expected_ids[2..4].to_vec()
    );

    let third = handle
        .handle_iter_continue(cursor.expect("second cursor"), &ALICE_ID)
        .expect("third page");
    assert_eq!(third.remaining_items, None);
    assert!(!third.has_more);
    let (third_batch, _, cursor) = third.into_parts();
    assert!(cursor.is_none());
    assert_eq!(
        domain_ids_from_batch(third_batch),
        expected_ids[4..5].to_vec()
    );
    assert_eq!(
        visited.load(Ordering::SeqCst),
        expected_ids.len(),
        "continuations should not revisit the source iterator"
    );
}

#[tokio::test]
async fn stored_unsorted_bounded_cursor_rejects_tail_above_hard_item_bound() {
    let domain = test_domain("bounded");
    let params = unsorted_query_params(nonzero!(1_u64));

    let result = prepare_stored_unsorted_bounded_start(
        std::iter::repeat_n(domain, MAX_STORED_QUERY_RETAINED_ITEMS.saturating_add(2)),
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded),
    );
    let error = match result {
        Ok(_) => panic!("a generic cursor must not retain an unbounded state tail"),
        Err(error) => error,
    };

    assert_eq!(error, Error::CapacityLimit);
}

#[tokio::test]
async fn stored_unsorted_bounded_cursor_rejects_tail_above_hard_byte_bound() {
    let first = domain_with_query_payload("bounded-first", 8, 0);
    let oversized = domain_with_query_payload(
        "bounded-oversized",
        usize::try_from(MAX_STORED_QUERY_RETAINED_BYTES)
            .expect("retained-byte bound fits usize")
            .saturating_add(1),
        1,
    );
    let params = unsorted_query_params(nonzero!(1_u64));

    let result = prepare_stored_unsorted_bounded_start(
        [first, oversized].into_iter(),
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded),
    );
    let error = match result {
        Ok(_) => panic!("a generic cursor must not retain an oversized state tail"),
        Err(error) => error,
    };

    assert_eq!(error, Error::CapacityLimit);
}

#[tokio::test]
async fn stored_unsorted_bounded_replay_cursor_does_not_materialize_tail_on_start() {
    let params = unsorted_query_params(nonzero!(2_u64));
    let (prepared, expected_ids, visited) = prepare_counted_domain_replay(&params);

    assert_eq!(
        visited.load(Ordering::SeqCst),
        3,
        "replay-backed bounded start should consume only the first batch plus a probe"
    );

    let handle = LiveQueryStore::start_test();
    let first = handle
        .handle_iter_start_paged_prepared(prepared, &ALICE_ID, None)
        .expect("store prepared");
    assert_eq!(first.remaining_items, None);
    assert!(first.has_more);
    let (first_batch, first_remaining_hint, cursor) = first.into_parts();
    assert_eq!(first_remaining_hint, 0);
    assert_eq!(
        domain_ids_from_batch(first_batch),
        expected_ids[0..2].to_vec()
    );
    assert_eq!(
        visited.load(Ordering::SeqCst),
        3,
        "storing the cursor must not force tail materialization"
    );

    let err = handle
        .handle_iter_continue(cursor.expect("first cursor"), &ALICE_ID)
        .expect_err("missing replay state expires the cursor");
    assert!(matches!(err, Error::Expired));
}

#[tokio::test]
async fn stored_unsorted_bounded_replay_limit_boundary_does_not_probe_or_store_cursor() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};
    use nonzero_ext::nonzero;

    let params = QueryParams {
        pagination: Pagination {
            limit: Some(nonzero!(2_u64)),
            offset: 1,
        },
        sorting: Sorting::default(),
        fetch_size: FetchSize::new(Some(nonzero!(5_u64))),
    };
    let (prepared, expected_ids, visited) = prepare_counted_domain_replay(&params);

    assert_eq!(
        visited.load(Ordering::SeqCst),
        3,
        "explicit limit should consume offset plus the requested rows and skip the probe"
    );
    assert!(prepared.paged_continuation.is_none());

    let handle = LiveQueryStore::start_test();
    let first = handle
        .handle_iter_start_paged_prepared(prepared, &ALICE_ID, None)
        .expect("store prepared");
    assert_eq!(first.remaining_items, None);
    assert!(!first.has_more);
    let (first_batch, first_remaining_hint, cursor) = first.into_parts();
    assert_eq!(first_remaining_hint, 0);
    assert!(cursor.is_none());
    assert_eq!(
        domain_ids_from_batch(first_batch),
        expected_ids[1..3].to_vec()
    );
}

#[tokio::test]
async fn collect_unsorted_bounded_page_rejects_returned_offset_at_limit_without_reading() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use iroha_data_model::{
        domain::Domain,
        query::parameters::{FetchSize, Pagination, QueryParams, Sorting},
    };
    use nonzero_ext::nonzero;

    let visited = Arc::new(AtomicUsize::new(0));
    let visited_for_iter = Arc::clone(&visited);
    let iter = ["d1", "d2", "d3"].into_iter().map(move |name| {
        visited_for_iter.fetch_add(1, Ordering::SeqCst);
        test_domain(name)
    });
    let params = QueryParams {
        pagination: Pagination {
            limit: Some(nonzero!(2_u64)),
            offset: 0,
        },
        sorting: Sorting::default(),
        fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
    };

    let err = collect_unsorted_bounded_page(
        iter,
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        2,
    )
    .expect_err("cursor at the limit is done");

    assert!(matches!(err, Error::CursorDone));
    assert_eq!(
        visited.load(Ordering::SeqCst),
        0,
        "limit-exhausted continuations must fail before reading source rows"
    );
}

#[tokio::test]
async fn collect_unsorted_bounded_page_rejects_oversized_fetch_without_reading() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let visited = Arc::new(AtomicUsize::new(0));
    let visited_for_iter = Arc::clone(&visited);
    let iter = ["d1", "d2", "d3"].into_iter().map(move |name| {
        visited_for_iter.fetch_add(1, Ordering::SeqCst);
        test_domain(name)
    });
    let params = unsorted_query_params(nonzero!(2_u64));

    let err = collect_unsorted_bounded_page(
        iter,
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::new(1).with_count_mode(QueryCountMode::Bounded),
        0,
    )
    .expect_err("oversized fetch should fail");

    assert!(matches!(err, Error::FetchSizeTooBig));
    assert_eq!(
        visited.load(Ordering::SeqCst),
        0,
        "fetch-size abuse must fail before reading source rows"
    );
}

fn domain_ids_from_batch(
    batch: iroha_data_model::query::QueryOutputBatchBoxTuple,
) -> Vec<DomainId> {
    domains_from_batch(batch)
        .into_iter()
        .map(|domain| domain.id)
        .collect()
}

fn prepare_counted_domain_replay(
    params: &QueryParams,
) -> (
    crate::query::store::PreparedPagedQueryStart,
    Vec<DomainId>,
    Arc<AtomicUsize>,
) {
    use iroha_data_model::query::domain::prelude::FindDomains;

    let domains = ["d1", "d2", "d3", "d4", "d5"]
        .into_iter()
        .map(test_domain)
        .collect::<Vec<_>>();
    let expected_ids = domains
        .iter()
        .map(|domain| domain.id.clone())
        .collect::<Vec<_>>();
    let visited = Arc::new(AtomicUsize::new(0));
    let visited_for_iter = Arc::clone(&visited);
    let iter = domains.into_iter().inspect(move |_| {
        visited_for_iter.fetch_add(1, Ordering::SeqCst);
    });
    let prepared = prepare_stored_unsorted_bounded_replay_start(
        iter,
        FindDomains,
        CompoundPredicate::PASS,
        SelectorTuple::<Domain>::default(),
        params,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        Weak::<State>::new(),
    )
    .expect("bounded replay prepared start");
    (prepared, expected_ids, visited)
}

fn sample_sorted_domains() -> Vec<Domain> {
    let mut d1 = test_domain("d1");
    let mut d2 = test_domain("d2");
    let mut d3 = test_domain("d3");
    let mut d4 = test_domain("d4");
    let mut d5 = test_domain("d5");
    let d6 = test_domain("d6");

    d1.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));
    d2.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
    d3.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
    d4.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(3)));
    d5.metadata_mut()
        .insert("rank".parse().unwrap(), Json::from(norito::json!(2)));

    vec![d6, d5, d4, d3, d2, d1]
}

#[tokio::test]
async fn stored_sorted_fast_start_matches_legacy_first_batch_variants() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};
    use std::num::NonZeroU64;

    let cases = [
        (0_u64, None, 1_u64),
        (0_u64, None, 2_u64),
        (1_u64, None, 2_u64),
        (1_u64, Some(3_u64), 2_u64),
        (2_u64, Some(3_u64), 1_u64),
        (3_u64, Some(2_u64), 2_u64),
    ];

    for (offset, limit, fetch_size) in cases {
        let params = QueryParams {
            pagination: Pagination {
                offset,
                limit: limit.and_then(NonZeroU64::new),
            },
            sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
            fetch_size: FetchSize::new(Some(
                NonZeroU64::new(fetch_size).expect("non-zero fetch size"),
            )),
        };
        let selector = SelectorTuple::<Domain>::default();

        let mut historical = apply_query_postprocessing(
            sample_sorted_domains().into_iter(),
            selector.clone(),
            &params,
            QueryLimits::default(),
        )
        .expect("historical path");
        let (legacy_first_batch, legacy_next) = historical.next_batch(0).expect("historical first");
        let legacy_remaining = historical.remaining();

        let fast = stored_sorted_fast_start_params(&params, QueryLimits::default())
            .expect("fast path selection")
            .expect("fast path should be available for this test");
        let prepared =
            prepare_stored_sorted_start(sample_sorted_domains().into_iter(), selector, fast, None)
                .expect("prepared start");

        assert_eq!(
            domain_ids_from_batch(prepared.first_batch),
            domain_ids_from_batch(legacy_first_batch),
            "offset={offset} limit={limit:?} fetch={fetch_size}"
        );
        assert_eq!(
            prepared.remaining_items, legacy_remaining,
            "offset={offset} limit={limit:?} fetch={fetch_size}"
        );
        assert_eq!(
            prepared.deferred_continuation.is_some(),
            legacy_next.is_some(),
            "offset={offset} limit={limit:?} fetch={fetch_size}"
        );
    }
}

#[tokio::test]
async fn deferred_stored_start_first_continue_preserves_global_order() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};
    use nonzero_ext::nonzero;

    let params = QueryParams {
        pagination: Pagination::default(),
        sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
        fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
    };
    let selector = SelectorTuple::<Domain>::default();

    let mut historical = apply_query_postprocessing(
        sample_sorted_domains().into_iter(),
        selector.clone(),
        &params,
        QueryLimits::default(),
    )
    .expect("historical path");
    let (_legacy_first, legacy_cursor) = historical.next_batch(0).expect("historical first");
    let expected_cursor = legacy_cursor.expect("historical continuation");
    let (legacy_second, _legacy_next) = historical
        .next_batch(expected_cursor.get())
        .expect("historical second");
    let expected_second_ids = domain_ids_from_batch(legacy_second);

    let fast = stored_sorted_fast_start_params(&params, QueryLimits::default())
        .expect("fast path selection")
        .expect("fast path should be available");
    let prepared =
        prepare_stored_sorted_start(sample_sorted_domains().into_iter(), selector, fast, None)
            .expect("prepared start");

    let handle = LiveQueryStore::start_test();
    let (_batch, _remaining, cursor) = handle
        .handle_iter_start_prepared(prepared, &ALICE_ID, None)
        .expect("store prepared")
        .into_parts();
    let cursor = cursor.expect("cursor");
    let next = handle
        .handle_iter_continue(cursor, &ALICE_ID)
        .expect("first continuation")
        .into_parts();

    assert_eq!(domain_ids_from_batch(next.0), expected_second_ids);
}

#[tokio::test]
async fn validate_for_ivm_uses_validator() -> Result<()> {
    struct DummyValidator {
        authority: AccountId,
        validated: bool,
    }

    impl IvmQueryValidator for DummyValidator {
        fn authority(&self) -> &AccountId {
            &self.authority
        }

        fn validate_query(
            &mut self,
            authority: &AccountId,
            _query: &QueryRequest,
        ) -> Result<(), ValidationFail> {
            assert_eq!(authority, &self.authority);
            self.validated = true;
            Ok(())
        }
    }

    let mut validator = DummyValidator {
        authority: ALICE_ID.clone(),
        validated: false,
    };
    let query = QueryRequest::Singular(FindParameters.into());

    ValidQueryRequest::validate_for_ivm(query, &mut validator, QueryLimits::default())?;

    assert!(validator.validated);

    Ok(())
}

#[tokio::test]
async fn validate_for_ivm_rejects_continue() {
    use iroha_data_model::query::parameters::ForwardCursor;

    struct DummyValidator {
        authority: AccountId,
    }

    impl IvmQueryValidator for DummyValidator {
        fn authority(&self) -> &AccountId {
            &self.authority
        }

        fn validate_query(
            &mut self,
            _authority: &AccountId,
            _query: &QueryRequest,
        ) -> Result<(), ValidationFail> {
            Ok(())
        }
    }

    let mut validator = DummyValidator {
        authority: ALICE_ID.clone(),
    };
    let cursor = ForwardCursor {
        query: "ivm-cursor".to_string(),
        cursor: nonzero!(1_u64),
        gas_budget: None,
    };
    let request = QueryRequest::Continue(cursor);

    let err = match ValidQueryRequest::validate_for_ivm(
        request,
        &mut validator,
        QueryLimits::default(),
    ) {
        Ok(_) => panic!("IVM must reject query continuations"),
        Err(err) => err,
    };
    assert!(matches!(err, ValidationFail::NotPermitted(msg) if msg.contains("Continue")));
}

fn world_with_test_domains() -> World {
    let domain_id = DomainId::try_new("wonderland", "universal").expect("Valid");
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let asset_definition_id = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_definition = AssetDefinition::numeric(asset_definition_id).build(&ALICE_ID);
    World::with([domain], [account], [asset_definition])
}

#[cfg(feature = "bls")]
fn bls_test_keypair() -> KeyPair {
    checked_keypair_with_algorithm(Algorithm::BlsNormal)
}

#[cfg(not(feature = "bls"))]
fn bls_test_keypair() -> KeyPair {
    KeyPair::try_random().expect("query fixture key generation should succeed")
}

fn state_with_test_blocks_and_transactions(
    blocks: u64,
    valid_tx_per_block: usize,
    invalid_tx_per_block: usize,
) -> Result<State> {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world_with_test_domains(), kura.clone(), query_handle);
    {
        let (max_clock_drift, tx_limits) = {
            let state_view = state.world.view();
            let params = state_view.parameters();
            (params.sumeragi().max_clock_drift(), params.transaction())
        };
        let crypto_cfg = state.crypto();

        let valid_tx = {
            let ok_instruction = Log::new(iroha_logger::Level::INFO, "pass".into());
            let tx = TransactionBuilder::new(
                chain_id.clone(),
                ALICE_ID.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([ok_instruction])
            .sign(ALICE_KEYPAIR.private_key());
            AcceptedTransaction::accept(
                tx,
                &chain_id,
                max_clock_drift,
                tx_limits,
                crypto_cfg.as_ref(),
            )?
        };
        let invalid_tx = {
            let fail_isi = Unregister::domain(DomainId::try_new("dummy", "universal").unwrap());
            let tx = TransactionBuilder::new(
                chain_id.clone(),
                ALICE_ID.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([fail_isi.clone(), fail_isi])
            .sign(ALICE_KEYPAIR.private_key());
            AcceptedTransaction::accept(
                tx,
                &chain_id,
                max_clock_drift,
                tx_limits,
                crypto_cfg.as_ref(),
            )?
        };

        let mut transactions = vec![valid_tx; valid_tx_per_block];
        transactions.append(&mut vec![invalid_tx; invalid_tx_per_block]);

        let (peer_public_key, peer_private_key) = bls_test_keypair().into_parts();
        let peer_id = PeerId::new(peer_public_key);
        let topology = Topology::new(vec![peer_id]);
        let unverified_first_block = BlockBuilder::new(transactions.clone())
            .chain(0, state.view().latest_block().as_deref())
            .sign(&peer_private_key)
            .unpack(|_| {});
        let mut state_block = state.block(unverified_first_block.header());
        let first_block = unverified_first_block
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .commit(&topology)
            .unpack(|_| {})
            .unwrap();

        let _events = state_block.apply(&first_block, topology.as_ref().to_owned());
        kura.store_block(first_block).expect("store first block");
        state_block.commit().unwrap();

        for _ in 1u64..blocks {
            let unverified_block = BlockBuilder::new(transactions.clone())
                .chain(0, state.view().latest_block().as_deref())
                .sign(&peer_private_key)
                .unpack(|_| {});
            let mut state_block = state.block(unverified_block.header());

            let block = unverified_block
                .validate_and_record_transactions(&mut state_block)
                .unpack(|_| {})
                .commit(&topology)
                .unpack(|_| {})
                .expect("Block is valid");

            let _events = state_block.apply(&block, topology.as_ref().to_owned());
            kura.store_block(block).expect("store block");
            state_block.commit().unwrap();
        }
    }

    Ok(state)
}

#[tokio::test]
async fn iter_dispatch_sorts_and_paginates_end_to_end() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};

    let (world, [d1_id, d2_id, d3_id]) = ranked_domain_world();
    let (state, handle) = state_for_iterable_dispatch(world);

    // Build params: sort by metadata key asc, fetch_size=2
    let params = QueryParams {
        pagination: Pagination::default(),
        sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
        fetch_size: FetchSize::new(nonzero_ext::nonzero!(2_u64).into()),
    };

    // Build an erased iterable query for Domains and wrap with params
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains);
    let qbox: iroha_data_model::query::QueryBox<_> =
        Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<Domain>::PASS,
            SelectorTuple::<Domain>::default(),
            payload,
        ));
    let first = execute_boxed_iterable(qbox, params, &state, &handle).unwrap();
    let (batch, _remaining, cursor) = first.into_parts();
    let v = domains_from_batch(batch);
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].id, d2_id);
    assert_eq!(v[1].id, d1_id);

    // Continue for the remaining item
    let cursor = cursor.expect("should continue");
    let next = handle.handle_iter_continue(cursor, &ALICE_ID).unwrap();
    let (batch2, _rem2, cur2) = next.into_parts();
    let v2 = domains_from_batch(batch2);
    assert_eq!(v2.len(), 1);
    assert_eq!(v2[0].id, d3_id);
    assert!(cur2.is_none());
}

#[tokio::test]
async fn iter_dispatch_erased_and_fastdsl_parity_for_domains() {
    use iroha_data_model::query::{
        QueryBox, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::{QueryParams, SortOrder, Sorting},
    };

    let params = QueryParams {
        sorting: Sorting {
            sort_by_metadata_key: Some("rank".parse().unwrap()),
            order: Some(SortOrder::Asc),
        },
        ..Default::default()
    };

    // Erased query path using a boxed iterator payload.
    let (state_boxed, handle_boxed) = state_for_iterable_parity(ranked_domain_world().0);
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains);
    let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    ));
    let boxed_output =
        execute_boxed_iterable(qbox, params.clone(), &state_boxed, &handle_boxed).unwrap();
    let boxed_domains = domains_from_batch(boxed_output.batch);

    // fast_dsl-style path with encoded predicate/selector and no boxed payload.
    let (state_fast, handle_fast) = state_for_iterable_parity(ranked_domain_world().0);
    let fast_qwp = QueryWithParams {
        query: (),
        query_payload: Vec::new(),
        item: iroha_data_model::query::QueryItemKind::Domain,
        predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS),
        selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::default()),
        params,
    };
    let fast_output =
        execute_iterable_request(QueryRequest::Start(fast_qwp), &state_fast, &handle_fast).unwrap();
    let fast_domains = domains_from_batch(fast_output.batch);

    let boxed_ids: Vec<_> = boxed_domains.into_iter().map(|d| d.id).collect();
    let fast_ids: Vec<_> = fast_domains.into_iter().map(|d| d.id).collect();
    assert_eq!(boxed_ids, fast_ids);
}

#[tokio::test]
async fn iter_dispatch_erased_and_fastdsl_parity_for_block_headers() -> Result<()> {
    use iroha_data_model::query::{
        QueryBox, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::QueryParams,
    };

    // Build a small chain with a few blocks.
    let mut state = state_with_test_blocks_and_transactions(3, 1, 0)?;
    grant_full_ledger_read(&mut state.world);
    let handle = LiveQueryStore::start_test();

    let params = QueryParams::default();

    // Erased query path
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::block::prelude::FindBlockHeaders);
    let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<
        iroha_data_model::block::BlockHeader,
    >::new(
        CompoundPredicate::PASS,
        SelectorTuple::<iroha_data_model::block::BlockHeader>::default(),
        payload,
    ));
    let boxed_output = execute_boxed_iterable(qbox, params.clone(), &state, &handle)?;
    let boxed_headers = block_headers_from_batch(boxed_output.batch);

    // fast_dsl path
    let fast_qwp = QueryWithParams {
        query: (),
        query_payload: Vec::new(),
        item: iroha_data_model::query::QueryItemKind::BlockHeader,
        predicate_bytes: norito::codec::Encode::encode(
            &CompoundPredicate::<iroha_data_model::block::BlockHeader>::PASS,
        ),
        selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
            iroha_data_model::block::BlockHeader,
        >::default()),
        params,
    };
    let fast_output = execute_iterable_request(QueryRequest::Start(fast_qwp), &state, &handle)?;
    let fast_headers = block_headers_from_batch(fast_output.batch);

    let boxed_hashes: Vec<_> = boxed_headers
        .iter()
        .map(iroha_data_model::block::Header::hash)
        .collect();
    let fast_hashes: Vec<_> = fast_headers
        .iter()
        .map(iroha_data_model::block::Header::hash)
        .collect();
    assert_eq!(boxed_hashes, fast_hashes);
    Ok(())
}

#[tokio::test]
async fn iter_dispatch_nfts() {
    let (world, [n1_id, n2_id]) = nft_parity_world();
    let (state, handle) = state_for_iterable_dispatch(world);

    let params = QueryParams::default();
    // Build an erased iterable query over NFTs with a pass predicate and empty selector
    let payload = norito::codec::Encode::encode(&iroha_data_model::query::nft::prelude::FindNfts);
    let erased = iroha_data_model::query::ErasedIterQuery::<iroha_data_model::nft::Nft>::new(
        iroha_data_model::query::dsl::CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    );
    let qbox: iroha_data_model::query::QueryBox<iroha_data_model::query::QueryOutputBatchBox> =
        Box::new(erased);
    let output = execute_boxed_iterable(qbox, params, &state, &handle).unwrap();
    let v = nfts_from_batch(output.batch);
    assert_eq!(v.len(), 2);
    assert!(v.iter().any(|x| x.id() == &n1_id));
    assert!(v.iter().any(|x| x.id() == &n2_id));
}
