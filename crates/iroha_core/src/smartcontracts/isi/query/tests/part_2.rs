#[tokio::test]
async fn iter_dispatch_offset_and_fetch_size_interplay() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, QueryParams, Sorting};

    // World with ordered domains a,b,c,d
    let a = test_domain("a");
    let b = test_domain("b");
    let c = test_domain("c");
    let d = test_domain("d");
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let world = World::with([a.clone(), b.clone(), c.clone(), d.clone()], [account], []);

    let (state, handle) = state_for_default_dispatch(world);

    // Pagination: offset 1, limit 3; fetch_size 2
    let params = QueryParams {
        pagination: Pagination::new(Some(nonzero_ext::nonzero!(3_u64)), 1),
        sorting: Sorting::default(),
        fetch_size: FetchSize::new(Some(nonzero_ext::nonzero!(2_u64))),
    };

    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::domain::prelude::FindDomains);
    let qbox: iroha_data_model::query::QueryBox<_> =
        Box::new(iroha_data_model::query::ErasedIterQuery::<Domain>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<Domain>::PASS,
            SelectorTuple::<Domain>::default(),
            payload,
        ));
    let first = execute_boxed_iterable(qbox, params, &state, &handle).unwrap();
    let (batch, remaining, cursor) = first.into_parts();
    let v = domains_from_batch(batch);
    assert_eq!(v.len(), 2); // fetch_size=2
    assert_eq!(v[0].id, b.id); // offset skips 'a'
    assert_eq!(v[1].id, c.id);
    assert_eq!(remaining, 1); // one more item within limit
    assert!(cursor.is_some());

    // Next batch should contain the last within limit: 'd'
    let next = handle
        .handle_iter_continue(cursor.unwrap(), &ALICE_ID)
        .unwrap();
    let (batch2, remaining2, cursor2) = next.into_parts();
    let v2 = domains_from_batch(batch2);
    assert_eq!(v2.len(), 1);
    assert_eq!(v2[0].id, d.id);
    assert_eq!(remaining2, 0);
    assert!(cursor2.is_none());
}

#[tokio::test]
async fn iter_dispatch_accounts_and_asset_definitions() {
    use iroha_data_model::{account::Account, asset::definition::AssetDefinition};

    // Build world with two accounts and two asset definitions
    let domain = test_domain("w");
    let (acc1_id, _) = iroha_test_samples::gen_account_in("w");
    let (acc2_id, _) = iroha_test_samples::gen_account_in("w");
    let acc1 = Account::new(acc1_id.clone()).build(&ALICE_ID);
    let acc2 = Account::new(acc2_id.clone()).build(&ALICE_ID);
    let ad1 = AssetDefinition::new(
        iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("w", "universal").unwrap(),
            "rose".parse().unwrap(),
        ),
        NumericSpec::default(),
    )
    .build(&ALICE_ID);
    let ad2 = AssetDefinition::new(
        iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("w", "universal").unwrap(),
            "tulip".parse().unwrap(),
        ),
        NumericSpec::default(),
    )
    .build(&ALICE_ID);
    let world = World::with(
        [domain],
        [acc1.clone(), acc2.clone()],
        [ad1.clone(), ad2.clone()],
    );

    let (state, handle) = state_for_default_dispatch(world);

    // Accounts: default params
    let params = QueryParams::default();
    let payload_acc =
        norito::codec::Encode::encode(&iroha_data_model::query::account::prelude::FindAccounts);
    let qbox_acc: iroha_data_model::query::QueryBox<_> =
        Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<Account>::PASS,
            SelectorTuple::<Account>::default(),
            payload_acc,
        ));
    let first_acc = execute_boxed_iterable(qbox_acc, params.clone(), &state, &handle).unwrap();
    let v_acc = accounts_from_batch(first_acc.batch);
    assert_eq!(v_acc.len(), 2);

    // AssetDefinitions: default params
    let payload_ad = norito::codec::Encode::encode(
        &iroha_data_model::query::asset::prelude::FindAssetsDefinitions,
    );
    let qbox_ad: iroha_data_model::query::QueryBox<_> = Box::new(
        iroha_data_model::query::ErasedIterQuery::<AssetDefinition>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<AssetDefinition>::PASS,
            SelectorTuple::<AssetDefinition>::default(),
            payload_ad,
        ),
    );
    let first_ad = execute_boxed_iterable(qbox_ad, params, &state, &handle).unwrap();
    let (batch_ad, _rem_ad, _cur_ad) = first_ad.into_parts();
    let v_ad = match batch_ad.into_iter().next().expect("slice") {
        iroha_data_model::query::QueryOutputBatchBox::AssetDefinition(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert_eq!(v_ad.len(), 2);
}

#[tokio::test]
async fn iter_dispatch_accounts_sort_ties_stable_by_id() {
    use iroha_data_model::query::parameters::{
        FetchSize, Pagination, QueryParams, SortOrder, Sorting,
    };
    use iroha_primitives::json::Json;

    // Prepare three accounts with identical sortable metadata key "rank"
    let (a_id, _) = iroha_test_samples::gen_account_in("w");
    let (b_id, _) = iroha_test_samples::gen_account_in("w");
    let (c_id, _) = iroha_test_samples::gen_account_in("w");

    let make = |id: &AccountId| {
        Account::new(id.clone())
            .with_metadata({
                let mut m = Metadata::default();
                m.insert("rank".parse().unwrap(), Json::from(norito::json!(1)));
                m
            })
            .build(id)
    };
    let a = make(&a_id);
    let b = make(&b_id);
    let c = make(&c_id);

    let params = QueryParams {
        pagination: Pagination::default(),
        sorting: Sorting {
            sort_by_metadata_key: Some("rank".parse().unwrap()),
            order: Some(SortOrder::Asc),
        },
        fetch_size: FetchSize::default(),
    };

    let selector = SelectorTuple::<Account>::default();
    // Run postprocessing on a local iterator; fetch_size=nonzero!(10)
    let mut it = apply_query_postprocessing(
        vec![a, b, c].into_iter(),
        selector,
        &params,
        QueryLimits::default(),
    )
    .expect("postprocess");
    let (batch, next) = it.next_batch(0).expect("first batch");
    assert!(next.is_none());
    let v = accounts_from_batch(batch);
    assert_eq!(v.len(), 3);
    let mut ids = [a_id.clone(), b_id.clone(), c_id.clone()];
    ids.sort();
    assert_eq!(v[0].id(), &ids[0]);
    assert_eq!(v[1].id(), &ids[1]);
    assert_eq!(v[2].id(), &ids[2]);
}

#[tokio::test]
async fn iter_dispatch_find_triggers_full() {
    use iroha_data_model::{
        events::time::{ExecutionTime, TimeEventFilter},
        prelude::*,
    };

    let domain = test_domain("w");
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let world = World::with([domain], [account], []);

    let (state, handle) = state_for_default_dispatch(world);

    // Insert two time triggers
    {
        let mut block = state.world.triggers.block();
        let mut tx = block.transaction();
        let exec = [Log::new(iroha_logger::Level::INFO, "x".into())];
        let filter = TimeEventFilter::new(ExecutionTime::PreCommit);
        let action = Action::new(exec, Repeats::Indefinitely, ALICE_ID.clone(), filter);
        let t1 = Trigger::new("t1".parse().unwrap(), action.clone())
            .try_into()
            .unwrap();
        let t2 = Trigger::new(
            "t2".parse().unwrap(),
            action.with_metadata(Metadata::default()),
        )
        .try_into()
        .unwrap();
        tx.add_time_trigger(t1).unwrap();
        tx.add_time_trigger(t2).unwrap();
        tx.apply();
        block.commit();
    }

    let params = QueryParams::default();
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::trigger::prelude::FindTriggers);
    let qbox: iroha_data_model::query::QueryBox<_> =
        Box::new(iroha_data_model::query::ErasedIterQuery::<Trigger>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<Trigger>::PASS,
            SelectorTuple::<Trigger>::default(),
            payload,
        ));
    let first = execute_boxed_iterable(qbox, params, &state, &handle).unwrap();
    let (batch, _rem, _cur) = first.into_parts();
    let v = match batch.into_iter().next().expect("slice") {
        iroha_data_model::query::QueryOutputBatchBox::Trigger(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert_eq!(v.len(), 2);
    let ids: std::collections::BTreeSet<_> = v.iter().map(|t| t.id().clone()).collect();
    assert!(ids.contains(&"t1".parse().unwrap()));
    assert!(ids.contains(&"t2".parse().unwrap()));
    // Basic field assertions on the fetched triggers
    for tr in v {
        match tr.action().filter() {
            iroha_data_model::events::EventFilterBox::Time(_) => {}
            other => panic!("unexpected filter: {other:?}"),
        }
    }
}

#[tokio::test]
async fn find_blocks_and_headers_by_height() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(10, 1, 1)?;
    let state_view = state.view();

    let blocks = ValidQuery::execute(
        FindBlocks,
        CompoundPredicate::<iroha_data_model::block::SignedBlock>::build(|p| {
            p.equals("height", 4_u64)
        }),
        &state_view,
    )?
    .collect::<Vec<_>>();

    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].header().height().get(), 4);
    let target_hash = blocks[0].hash();

    let header_by_hash = ValidQuery::execute(
        FindBlockHeaders,
        CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| {
            p.equals("hash", target_hash)
        }),
        &state_view,
    )?
    .collect::<Vec<_>>();

    assert_eq!(header_by_hash.len(), 1);
    assert_eq!(header_by_hash[0].height().get(), 4);

    let headers = ValidQuery::execute(
        FindBlockHeaders,
        CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| {
            p.in_values("height", [2_u64, 7_u64, 3_u64])
        }),
        &state_view,
    )?
    .map(|header| header.height().get())
    .collect::<Vec<_>>();

    assert_eq!(headers, vec![7, 3, 2]);

    let missing = ValidQuery::execute(
        FindBlockHeaders,
        CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| {
            p.equals("height", 42_u64)
        }),
        &state_view,
    )?
    .collect::<Vec<_>>();

    assert!(missing.is_empty());

    Ok(())
}

#[tokio::test]
async fn iter_dispatch_assets_non_empty_and_contains_minted() {
    // World with a domain, ALICE account, one asset definition, and a minted asset
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(ad_id.clone(), ALICE_ID.clone());

    // Build state and register domain/account/asset def; then mint
    let (state, handle) = state_for_default_dispatch(World::default());
    let header = ValidBlock::new_dummy(ALICE_KEYPAIR.private_key())
        .as_ref()
        .header();
    let mut sblock = state.block(header);
    let mut stx = sblock.transaction();
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&ALICE_ID, &mut stx)
        .expect("register domain");
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .expect("register account");
    Register::asset_definition(
        AssetDefinition::numeric(ad_id.clone()).with_name(ad_id.name().to_string()),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("register asset definition");
    Mint::asset_quantity(13_u32, asset_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("mint asset");
    stx.apply();
    let _ = sblock.commit();

    // Default params
    let params = QueryParams::default();

    // Build erased iterable FindAssets query
    let payload =
        norito::codec::Encode::encode(&iroha_data_model::query::asset::prelude::FindAssets);
    let qbox: iroha_data_model::query::QueryBox<_> =
        Box::new(iroha_data_model::query::ErasedIterQuery::<Asset>::new(
            iroha_data_model::query::dsl::CompoundPredicate::<Asset>::PASS,
            SelectorTuple::<Asset>::default(),
            payload,
        ));
    let first = execute_iterable_request_checked(
        query_request_with_box(qbox, params),
        &state,
        &handle,
        ("validate", "execute", "expected iterable"),
    );
    let (batch, _rem, _cur) = first.into_parts();
    let v = match batch.into_iter().next().expect("slice") {
        iroha_data_model::query::QueryOutputBatchBox::Asset(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert!(!v.is_empty(), "expected at least one asset");
    let rose = v
        .iter()
        .find(|a| a.id() == &asset_id)
        .expect("minted asset not found");
    assert_eq!(*rose.value(), Quantity::from(13_u32));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn iter_dispatch_accounts_with_asset_parity_and_continue() {
    use std::collections::BTreeSet;

    use iroha_data_model::query::{
        QueryBox, QueryItemKind, QueryRequest, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
    };

    fn build_state_with_holdings() -> (
        State,
        crate::query::store::LiveQueryStoreHandle,
        AssetDefinitionId,
    ) {
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
        let ad_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );

        let (state, handle) = state_for_default_dispatch(World::default());

        let header = ValidBlock::new_dummy(ALICE_KEYPAIR.private_key())
            .as_ref()
            .header();
        let mut sblock = state.block(header);
        let mut stx = sblock.transaction();

        Register::domain(Domain::new(domain_id.clone()))
            .execute(&ALICE_ID, &mut stx)
            .expect("register domain");
        Register::account(Account::new(ALICE_ID.clone()))
            .execute(&ALICE_ID, &mut stx)
            .expect("register ALICE");
        Register::account(Account::new(BOB_ID.clone()))
            .execute(&ALICE_ID, &mut stx)
            .expect("register BOB");
        Register::asset_definition(
            AssetDefinition::numeric(ad_id.clone()).with_name(ad_id.name().to_string()),
        )
        .execute(&ALICE_ID, &mut stx)
        .expect("register asset definition");
        Mint::asset_quantity(5_u32, AssetId::new(ad_id.clone(), ALICE_ID.clone()))
            .execute(&ALICE_ID, &mut stx)
            .expect("mint asset for ALICE");
        Mint::asset_quantity(7_u32, AssetId::new(ad_id.clone(), BOB_ID.clone()))
            .execute(&ALICE_ID, &mut stx)
            .expect("mint asset for BOB");
        stx.apply();
        let _ = sblock.commit();

        (state, handle, ad_id)
    }

    fn drain_accounts(
        first_batch: iroha_data_model::query::QueryOutput,
        handle: &crate::query::store::LiveQueryStoreHandle,
    ) -> Vec<AccountId> {
        let (batch, _remaining, mut cursor) = first_batch.into_parts();
        let mut ids = account_ids_from_batch(batch);

        while let Some(c) = cursor {
            let next = handle
                .handle_iter_continue(c, &ALICE_ID)
                .expect("continue cursor");
            let (next_batch, _next_remaining, next_cursor) = next.into_parts();
            ids.extend(account_ids_from_batch(next_batch));
            cursor = next_cursor;
        }

        ids
    }

    let params = unsorted_query_params(nonzero!(1_u64));

    // Erased QueryBox path with encoded FindAccountsWithAsset payload.
    let (state_boxed, handle_boxed, ad_id) = build_state_with_holdings();
    let payload = norito::codec::Encode::encode(
        &iroha_data_model::query::account::prelude::FindAccountsWithAsset::new(ad_id.clone()),
    );
    let qbox: QueryBox<_> = Box::new(iroha_data_model::query::ErasedIterQuery::<Account>::new(
        CompoundPredicate::PASS,
        SelectorTuple::default(),
        payload,
    ));
    let first_boxed = execute_iterable_request_checked(
        query_request_with_box(qbox, params.clone()),
        &state_boxed,
        &handle_boxed,
        (
            "validate boxed",
            "execute boxed",
            "expected iterable response",
        ),
    );
    let boxed_accounts = drain_accounts(first_boxed, &handle_boxed);

    // fast_dsl-style bundle using predicate/selector bytes and payload.
    let (state_fast, handle_fast, ad_id_fast) = build_state_with_holdings();
    let iter_query = QueryWithParams {
        query: (),
        query_payload: norito::codec::Encode::encode(
            &iroha_data_model::query::account::prelude::FindAccountsWithAsset::new(
                ad_id_fast.clone(),
            ),
        ),
        item: QueryItemKind::Account,
        predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Account>::PASS),
        selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Account>::default()),
        params,
    };
    let first_fast = execute_iterable_request_checked(
        QueryRequest::Start(iter_query),
        &state_fast,
        &handle_fast,
        (
            "validate fast",
            "execute fast",
            "expected iterable response",
        ),
    );
    let fast_accounts = drain_accounts(first_fast, &handle_fast);

    let expected: BTreeSet<_> = [ALICE_ID.clone(), BOB_ID.clone()].into_iter().collect();
    let boxed_set: BTreeSet<_> = boxed_accounts.into_iter().collect();
    let fast_set: BTreeSet<_> = fast_accounts.into_iter().collect();
    assert_eq!(boxed_set, expected);
    assert_eq!(fast_set, expected);
    assert_eq!(boxed_set, fast_set);
}

#[tokio::test]
async fn find_all_transactions() -> Result<()> {
    let num_blocks = 100;

    let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
    let txs = matching_transactions(CompoundPredicate::PASS, &state.view())?;

    assert_eq!(txs.len() as u64, num_blocks * 2);
    assert_eq!(
        txs.iter().filter(|txn| txn.result().is_err()).count() as u64,
        num_blocks
    );
    assert_eq!(
        txs.iter().filter(|txn| txn.result().is_err()).count() as u64,
        num_blocks
    );

    Ok(())
}

#[test]
fn find_transactions_bounded_ephemeral_scans_only_the_page_carriers() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded);
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(3_u64)),
        &state_view,
        limits,
        "validate bounded transaction query",
    );
    state_view.kura().reset_merge_query_read_counters_for_test();

    let output = expect_iterable_response(
        validated
            .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
            .expect("execute bounded transaction query"),
        "expected iterable transaction output",
    );
    let (batch, remaining_items, has_more, cursor) = output.into_parts_with_count_mode();
    assert_eq!(transactions_from_batch(batch).len(), 3);
    assert_eq!(remaining_items, None);
    assert!(has_more);
    assert!(cursor.is_none());
    assert_eq!(
        state_view.kura().merge_query_read_counters_for_test(),
        (0, 0, 2),
        "three transactions plus the bounded probe touch two two-entry carriers"
    );
}

#[test]
fn find_transactions_bounded_replay_ignores_blocks_appended_after_start() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view)
        .expect("bounded replay baseline");
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(3_u64)),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        "validate bounded replay query",
    );
    let first = expect_iterable_response(
        validated
            .execute_with_replay_state(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
            )
            .expect("start bounded replay query"),
        "expected iterable transaction output",
    );
    let mut collected = transactions_from_batch(first.batch);
    let mut cursor = first.continue_cursor;

    let latest_height = NonZeroUsize::new(state_view.height()).expect("seeded history");
    let latest = state_view
        .kura()
        .get_block(latest_height)
        .expect("latest seeded carrier");
    let (appended, entry) =
        crate::smartcontracts::isi::tx::tests::certified_query_carrier(&latest, 17, true);
    state_view
        .kura()
        .store_block_with_merge_entry(appended, &entry)
        .expect("append carrier after query start");

    while let Some(current) = cursor {
        let next = query_handle
            .handle_iter_continue(current, &ALICE_ID)
            .expect("continue bounded replay query");
        collected.extend(transactions_from_batch(next.batch));
        cursor = next.continue_cursor;
    }
    assert_eq!(collected, expected);
}

#[test]
fn find_transactions_exact_ephemeral_counts_without_complete_carrier_snapshot() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(3_u64)),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Exact),
        "validate exact transaction query",
    );
    state_view.kura().reset_merge_query_read_counters_for_test();

    let item_budget = QueryExecutionBudget::from_weighted_limit(64, 1, 0);
    let (response, stats) = validated
        .execute_ephemeral_with_stats(&query_handle, &state_view, &ALICE_ID, Some(item_budget))
        .expect("execute exact transaction query");
    let output = expect_iterable_response(response, "expected iterable transaction output");
    let (batch, remaining_items, has_more, cursor) = output.into_parts_with_count_mode();
    assert_eq!(transactions_from_batch(batch).len(), 3);
    assert_eq!(remaining_items, Some(29));
    assert!(has_more);
    assert!(cursor.is_none());
    assert_eq!(stats.processed_items(), 32);
    assert_eq!(
        state_view.kura().merge_query_read_counters_for_test(),
        (0, 0, 16),
        "exact query point-resolves every carrier without materializing a carrier snapshot"
    );
}

#[test]
fn find_transactions_exact_budget_charges_matches_outside_pagination_window() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};

    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact);

    for offset in [0, 31] {
        let params = QueryParams {
            pagination: Pagination::new(Some(nonzero!(1_u64)), offset),
            sorting: Sorting::default(),
            fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        };
        let validated = validate_transaction_query(
            params,
            &state_view,
            limits,
            "validate budgeted exact transaction query",
        );
        let item_budget = QueryExecutionBudget::from_weighted_limit(1, 1, 0);
        let err = validated
            .execute_ephemeral_with_stats(&query_handle, &state_view, &ALICE_ID, Some(item_budget))
            .expect_err("exact full-history scan must exceed a one-item budget");
        assert_eq!(err, Error::GasBudgetExceeded);
    }
}

#[test]
fn find_transactions_false_predicate_cannot_force_uncharged_projection() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};

    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let false_filter = CompoundPredicate::<CommittedTransaction>::build(|prototype| {
        prototype.equals("field_that_does_not_exist", true)
    });
    for (count_mode, sorting) in [
        (QueryCountMode::Bounded, Sorting::default()),
        (QueryCountMode::Exact, Sorting::default()),
        (
            QueryCountMode::Bounded,
            Sorting {
                sort_by_metadata_key: Some("rank".parse().expect("metadata key")),
                order: Some(SortOrder::Asc),
            },
        ),
        (
            QueryCountMode::Exact,
            Sorting {
                sort_by_metadata_key: Some("rank".parse().expect("metadata key")),
                order: Some(SortOrder::Desc),
            },
        ),
    ] {
        let params = QueryParams {
            pagination: Pagination::new(Some(nonzero!(1_u64)), 0),
            sorting,
            fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        };
        let validated = validate_filtered_transaction_query(
            params,
            false_filter.clone(),
            &state_view,
            QueryLimits::default().with_count_mode(count_mode),
            "validate false-predicate transaction query",
        );
        crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test();

        let item_budget = QueryExecutionBudget::from_weighted_limit(1, 1, 0);
        let err = validated
            .execute_ephemeral_with_stats(&query_handle, &state_view, &ALICE_ID, Some(item_budget))
            .expect_err("eager carrier projection must be precharged before proof work");
        assert_eq!(err, Error::GasBudgetExceeded);
        assert_eq!(
            crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(),
            0,
            "insufficient gas must reject before merge Merkle proof reconstruction"
        );
    }
}

#[test]
fn find_transactions_stored_start_precharges_before_false_predicate_or_sorted_projection() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};

    let mut fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    fixture.sandbox.state.pipeline.query_stored_min_gas_units = 1;
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let false_filter = CompoundPredicate::<CommittedTransaction>::build(|prototype| {
        prototype.equals("field_that_does_not_exist", true)
    });

    for (count_mode, sorting) in [
        (QueryCountMode::Bounded, Sorting::default()),
        (
            QueryCountMode::Exact,
            Sorting {
                sort_by_metadata_key: Some("rank".parse().expect("metadata key")),
                order: Some(SortOrder::Desc),
            },
        ),
    ] {
        let params = QueryParams {
            pagination: Pagination::new(Some(nonzero!(1_u64)), 0),
            sorting,
            fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        };
        let validated = validate_filtered_transaction_query(
            params,
            false_filter.clone(),
            &state_view,
            QueryLimits::default().with_count_mode(count_mode),
            "validate stored transaction query",
        );
        state_view.kura().reset_merge_query_read_counters_for_test();
        crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test();

        let err = validated
            .execute_with_replay_state_and_start_budget(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
                Some(1),
            )
            .expect_err("stored start must enforce its projection budget");
        assert_eq!(err, Error::GasBudgetExceeded);
        assert_eq!(
            crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(),
            0,
            "stored start must reject before merge Merkle proof reconstruction"
        );
        assert_eq!(
            state_view.kura().merge_query_read_counters_for_test(),
            (0, 0, 0),
            "stored start must reject before merge sidecar resolution or decode"
        );
    }

    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(1_u64)),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        "validate sufficiently budgeted stored transaction query",
    );
    let output = expect_iterable_response(
        validated
            .execute_with_replay_state_and_start_budget(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
                Some(2),
            )
            .expect("client budget above the server minimum covers one carrier"),
        "expected iterable transaction output",
    );
    assert_eq!(
        output
            .continue_cursor
            .expect("stored continuation")
            .gas_budget,
        Some(2),
        "the actual validated Start budget must be carried into the cursor"
    );
}

#[test]
fn find_transactions_stored_continue_precharges_and_underfunded_retry_does_not_advance() {
    let mut fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    // A one-item continuation replays its current two-entry carrier and
    // probes the next two-entry carrier to establish `has_more`.
    fixture.sandbox.state.pipeline.query_stored_min_gas_units = 4;
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(1_u64)),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        "validate stored transaction query",
    );
    let first = expect_iterable_response(
        validated
            .execute_with_replay_state(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
            )
            .expect("start budgeted stored transaction query"),
        "expected iterable transaction output",
    );
    let original_cursor = first.continue_cursor.expect("stored continuation");
    assert_eq!(original_cursor.gas_budget, Some(4));

    let mut underfunded = original_cursor.clone();
    underfunded.gas_budget = Some(1);
    state_view.kura().reset_merge_query_read_counters_for_test();
    crate::smartcontracts::isi::tx::reset_certified_merge_projection_calls_for_test();
    let err = query_handle
        .handle_iter_continue(underfunded, &ALICE_ID)
        .expect_err("continuation must enforce its current request budget");
    assert_eq!(err, Error::GasBudgetExceeded);
    assert_eq!(
        crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test(),
        0,
        "underfunded continuation must reject before merge Merkle proof reconstruction"
    );
    assert_eq!(
        state_view.kura().merge_query_read_counters_for_test(),
        (0, 0, 0),
        "underfunded continuation must reject before merge sidecar resolution or decode"
    );

    let next = query_handle
        .handle_iter_continue(original_cursor, &ALICE_ID)
        .expect("the same cursor remains retryable with sufficient budget");
    assert_eq!(transactions_from_batch(next.batch).len(), 1);
    assert!(
        crate::smartcontracts::isi::tx::certified_merge_projection_calls_for_test() > 0,
        "successful retry should reconstruct the selected carrier proof"
    );
}

#[test]
fn find_transactions_exact_stored_replay_preserves_count_cursor_and_order() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view)
        .expect("exact transaction baseline");
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact);
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(5_u64)),
        &state_view,
        limits,
        "validate exact stored transaction query",
    );
    state_view.kura().reset_merge_query_read_counters_for_test();

    let first = expect_iterable_response(
        validated
            .execute_with_replay_state(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
            )
            .expect("start exact stored transaction query"),
        "expected iterable transaction output",
    );
    assert_eq!(first.remaining_items, Some(27));
    let mut collected = transactions_from_batch(first.batch);
    let mut cursor = first.continue_cursor;
    let mut expected_remaining = 27_u64;
    while let Some(current) = cursor {
        let next = query_handle
            .handle_iter_continue(current, &ALICE_ID)
            .expect("continue exact transaction query");
        let page = transactions_from_batch(next.batch);
        expected_remaining = expected_remaining
            .saturating_sub(u64::try_from(page.len()).expect("page length fits u64"));
        assert_eq!(next.remaining_items, Some(expected_remaining));
        collected.extend(page);
        cursor = next.continue_cursor;
    }

    assert_eq!(collected, expected);
    assert_eq!(expected_remaining, 0);
    let (_, complete_scans, indexed_lookups) =
        state_view.kura().merge_query_read_counters_for_test();
    assert_eq!(complete_scans, 0);
    assert_eq!(
        indexed_lookups,
        16 * 2,
        "exact replay validates every carrier once, then resumes through each carrier once"
    );
}

#[test]
fn find_transactions_sorted_prefix_matches_deterministic_full_order_across_pages() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};

    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let mut expected = crate::smartcontracts::isi::tx::committed_transactions_snapshot(&state_view)
        .expect("sorted transaction baseline");
    expected.sort_unstable_by(|left, right| left.tiebreak_cmp(right));
    let expected = expected.into_iter().skip(2).take(7).collect::<Vec<_>>();
    let params = QueryParams {
        pagination: Pagination::new(Some(nonzero!(7_u64)), 2),
        sorting: Sorting {
            sort_by_metadata_key: Some("rank".parse().expect("metadata key")),
            order: Some(SortOrder::Asc),
        },
        fetch_size: FetchSize::new(Some(nonzero!(3_u64))),
    };
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Exact);

    let ephemeral = validate_transaction_query(
        params.clone(),
        &state_view,
        limits,
        "validate sorted ephemeral transaction query",
    );
    let first_ephemeral = expect_iterable_response(
        ephemeral
            .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
            .expect("execute sorted ephemeral transaction query"),
        "expected sorted iterable transaction output",
    );
    assert_eq!(first_ephemeral.remaining_items, Some(4));
    assert_eq!(
        transactions_from_batch(first_ephemeral.batch),
        expected[..3]
    );

    let stored = validate_transaction_query(
        params,
        &state_view,
        limits,
        "validate sorted stored transaction query",
    );
    let first = expect_iterable_response(
        stored
            .execute_with_replay_state(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
            )
            .expect("start sorted stored transaction query"),
        "expected sorted iterable transaction output",
    );
    let mut collected = transactions_from_batch(first.batch);
    let mut cursor = first.continue_cursor;
    while let Some(current) = cursor {
        let next = query_handle
            .handle_iter_continue(current, &ALICE_ID)
            .expect("continue sorted transaction query");
        collected.extend(transactions_from_batch(next.batch));
        cursor = next.continue_cursor;
    }
    assert_eq!(collected, expected);
}

#[test]
fn find_transactions_exact_replay_fails_closed_on_sidecar_corruption() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let target_entry_hash = fixture.target_entry_hash;
    let state = Arc::new(fixture.sandbox.state);
    let state_view = state.view();
    let query_handle = state_view.query_handle().clone();
    let validated = validate_transaction_query(
        unsorted_query_params(nonzero!(2_u64)),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Exact),
        "validate exact replay corruption query",
    );
    let first = expect_iterable_response(
        validated
            .execute_with_replay_state(
                &query_handle,
                &state_view,
                &ALICE_ID,
                Arc::downgrade(&state),
            )
            .expect("start exact replay corruption query"),
        "expected iterable transaction output",
    );
    let mut cursor = first.continue_cursor.expect("exact query continuation");

    state
        .kura()
        .remove_merge_entry_payload_for_test(target_entry_hash);
    loop {
        match query_handle.handle_iter_continue(cursor, &ALICE_ID) {
            Ok(next) => {
                cursor = next.continue_cursor.expect(
                    "replay must encounter selected corruption before exhausting the cursor",
                );
            }
            Err(err) => {
                assert!(matches!(err, Error::Conversion(_)));
                break;
            }
        }
    }
}

#[test]
fn find_transactions_stored_without_replay_rejects_required_continuation() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded);
    let params = unsorted_query_params(nonzero!(2_u64));
    let validated = validate_transaction_query(
        params.clone(),
        &state_view,
        limits,
        "validate stored transaction query",
    );
    let err = validated
        .execute(&query_handle, &state_view, &ALICE_ID)
        .expect_err("borrowed stored execution cannot safely retain a transaction tail");
    assert!(matches!(err, Error::Conversion(message) if message.contains("replay-capable")));

    let terminal_params = QueryParams {
        pagination: Pagination::new(Some(nonzero!(2_u64)), 0),
        ..params
    };
    let terminal = validate_transaction_query(
        terminal_params,
        &state_view,
        limits,
        "validate terminal stored transaction query",
    );
    let output = expect_iterable_response(
        terminal
            .execute(&query_handle, &state_view, &ALICE_ID)
            .expect("one-page bounded query does not need replay state"),
        "expected iterable transaction output",
    );
    assert_eq!(transactions_from_batch(output.batch).len(), 2);
    assert!(!output.has_more);
    assert!(output.continue_cursor.is_none());
}

#[test]
fn find_transactions_bounded_defers_old_corruption_but_exact_fails() {
    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    fixture
        .sandbox
        .state
        .kura()
        .remove_merge_entry_payload_for_test(fixture.unrelated_entry_hash);
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let params = unsorted_query_params(nonzero!(2_u64));

    let bounded = validate_transaction_query(
        params.clone(),
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Bounded),
        "validate bounded query",
    );
    let output = expect_iterable_response(
        bounded
            .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
            .expect("bounded first page avoids corrupt oldest carrier"),
        "expected bounded transaction output",
    );
    assert_eq!(transactions_from_batch(output.batch).len(), 2);

    let exact = validate_transaction_query(
        params,
        &state_view,
        QueryLimits::default().with_count_mode(QueryCountMode::Exact),
        "validate exact query",
    );
    let err = exact
        .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
        .expect_err("exact query must validate corrupt selected history");
    assert!(matches!(err, Error::Conversion(_)));
}

#[test]
fn find_transactions_rejects_unbounded_or_oversized_sorted_prefix() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};

    let fixture = crate::smartcontracts::isi::tx::tests::merge_query_fixture();
    let state_view = fixture.sandbox.state.view();
    let query_handle = state_view.query_handle().clone();
    let sorted = Sorting {
        sort_by_metadata_key: Some("rank".parse().expect("metadata key")),
        order: Some(SortOrder::Asc),
    };
    let limits = QueryLimits::default().with_count_mode(QueryCountMode::Bounded);

    for pagination in [
        Pagination::default(),
        Pagination::new(Some(nonzero!(4_097_u64)), 0),
        Pagination::new(Some(nonzero!(1_u64)), 4_096),
    ] {
        let params = QueryParams {
            pagination,
            sorting: sorted.clone(),
            fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
        };
        let validated = validate_transaction_query(
            params,
            &state_view,
            limits,
            "materialization budget is enforced during execution",
        );
        let err = validated
            .execute_ephemeral(&query_handle, &state_view, &ALICE_ID)
            .expect_err("unsafe sorted prefix must be rejected");
        assert_eq!(err, Error::GasBudgetExceeded);
    }
}

#[tokio::test]
async fn find_transactions_by_block_hash_uses_block_index() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(8, 1, 1)?;
    let state_view = state.view();
    let block = state_view
        .kura()
        .get_block(nonzero!(4_usize))
        .expect("block available");
    let block_hash = block.hash();

    let txs = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("block_hash", block_hash.to_string())
        }),
        &state_view,
    )?;

    assert_eq!(txs.len(), 2);
    assert!(txs.iter().all(|tx| tx.block_hash == block_hash));
    assert_eq!(
        txs.iter().map(|tx| tx.entrypoint_hash).collect::<Vec<_>>(),
        block.entrypoint_hashes().rev().collect::<Vec<_>>()
    );

    let unknown_hash =
        iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
            Hash::new("missing block"),
        );
    let missing = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("block_hash", unknown_hash.to_string())
        }),
        &state_view,
    )?;

    assert!(missing.is_empty());

    Ok(())
}

#[tokio::test]
async fn find_transactions_by_entrypoint_hash_uses_kura_index() -> Result<()> {
    let num_blocks = 8;
    let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
    let state_view = state.view();
    let block = state_view
        .kura()
        .get_block(nonzero!(4_usize))
        .expect("block available");
    let entrypoint_hash = block
        .entrypoint_hashes()
        .next()
        .expect("test block has transactions");
    let indexed_heights = state_view
        .kura()
        .get_block_heights_by_entrypoint_hash(entrypoint_hash)
        .expect("test Kura transaction index is complete");

    assert_eq!(
        indexed_heights,
        (1..=num_blocks)
            .filter_map(|height| std::num::NonZeroUsize::new(height as usize))
            .collect()
    );

    let txs = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("entrypoint_hash", entrypoint_hash.to_string())
        }),
        &state_view,
    )?;

    assert_eq!(txs.len() as u64, num_blocks);
    assert!(txs.iter().all(|tx| tx.entrypoint_hash == entrypoint_hash));
    assert_eq!(
        txs.iter().map(|tx| tx.block_hash).collect::<Vec<_>>(),
        (1..=num_blocks)
            .rev()
            .map(|height| {
                state_view
                    .kura()
                    .get_block(std::num::NonZeroUsize::new(height as usize).unwrap())
                    .expect("block available")
                    .hash()
            })
            .collect::<Vec<_>>()
    );

    let unknown_hash = iroha_crypto::HashOf::<
        iroha_data_model::transaction::signed::TransactionEntrypoint,
    >::from_untyped_unchecked(Hash::new("missing transaction entrypoint"));
    let missing = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("entrypoint_hash", unknown_hash.to_string())
        }),
        &state_view,
    )?;

    assert!(missing.is_empty());

    state_view
        .kura()
        .prune_to_height(4)
        .expect("prune test blocks");
    assert_eq!(
        state_view
            .kura()
            .get_block_heights_by_entrypoint_hash(entrypoint_hash)
            .expect("test Kura transaction index is complete"),
        (1..=4)
            .filter_map(|height| std::num::NonZeroUsize::new(height as usize))
            .collect()
    );

    Ok(())
}

#[tokio::test]
async fn find_transactions_by_authority_timestamp_and_result_use_kura_indexes() -> Result<()> {
    let num_blocks = 8;
    let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
    let state_view = state.view();
    let all_txs = matching_transactions(CompoundPredicate::PASS, &state_view)?;
    let first_tx = all_txs.first().expect("test state has transactions");
    let authority = first_tx
        .entrypoint
        .authority_opt()
        .expect("test transaction has authority")
        .clone();
    let timestamp_ms = first_tx
        .entrypoint
        .creation_time_ms()
        .expect("test transaction has timestamp");

    assert_eq!(
        state_view
            .kura()
            .get_block_heights_by_transaction_authority(&authority)
            .expect("test Kura transaction index is complete")
            .len() as u64,
        num_blocks
    );
    assert_eq!(
        state_view
            .kura()
            .get_block_heights_by_transaction_timestamp_ms(timestamp_ms)
            .expect("test Kura transaction index is complete")
            .len() as u64,
        num_blocks
    );
    assert_eq!(
        state_view
            .kura()
            .get_block_heights_by_transaction_result_status(false)
            .expect("test Kura transaction index is complete")
            .len() as u64,
        num_blocks
    );

    let by_authority = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("authority", authority.to_string())
        }),
        &state_view,
    )?;
    let expected_by_authority = all_txs
        .iter()
        .filter(|tx| tx.entrypoint.authority_opt() == Some(&authority))
        .count();
    assert_eq!(by_authority.len(), expected_by_authority);
    assert!(
        by_authority
            .iter()
            .all(|tx| tx.entrypoint.authority_opt() == Some(&authority))
    );

    let by_timestamp = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("timestamp_ms", timestamp_ms)
        }),
        &state_view,
    )?;
    let expected_by_timestamp = all_txs
        .iter()
        .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
        .count();
    assert_eq!(by_timestamp.len(), expected_by_timestamp);
    assert!(
        by_timestamp
            .iter()
            .all(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
    );

    let failed = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("result_ok", false)
        }),
        &state_view,
    )?;
    assert_eq!(failed.len() as u64, num_blocks);
    assert!(failed.iter().all(|tx| tx.result.as_ref().is_err()));

    let missing_authority = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("authority", BOB_ID.to_string())
        }),
        &state_view,
    )?;
    assert!(missing_authority.is_empty());

    let contradictory_authority = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::build(|p| {
            p.equals("authority", authority.to_string())
                .equals("authority", BOB_ID.to_string())
        }),
        &state_view,
    )?;
    assert!(contradictory_authority.is_empty());

    Ok(())
}

#[tokio::test]
async fn find_transactions_by_filter_timestamp_range_uses_kura_index() -> Result<()> {
    let num_blocks = 8;
    let state = state_with_test_blocks_and_transactions(num_blocks, 1, 1)?;
    let state_view = state.view();
    let all_txs = matching_transactions(CompoundPredicate::PASS, &state_view)?;
    let first_tx = all_txs.first().expect("test state has transactions");
    let timestamp_ms = first_tx
        .entrypoint
        .creation_time_ms()
        .expect("test transaction has timestamp");
    let result_ok = first_tx.result.as_ref().is_ok();

    let expected_heights = all_txs
        .iter()
        .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
        .filter_map(|tx| state_view.kura().get_block_height_by_hash(tx.block_hash))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        state_view
            .kura()
            .get_block_heights_by_transaction_timestamp_range(
                Some(timestamp_ms),
                Some(timestamp_ms)
            )
            .expect("test Kura transaction index is complete"),
        expected_heights
    );

    let by_timestamp_range = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
            iroha_data_model::query::CommittedTxFilters {
                ts_ge: Some(timestamp_ms),
                ts_le: Some(timestamp_ms),
                ..Default::default()
            },
        ),
        &state_view,
    )?;
    let expected_by_range = all_txs
        .iter()
        .filter(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
        .count();
    assert_eq!(by_timestamp_range.len(), expected_by_range);
    assert!(
        by_timestamp_range
            .iter()
            .all(|tx| tx.entrypoint.creation_time_ms() == Some(timestamp_ms))
    );

    let by_timestamp_and_result = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
            iroha_data_model::query::CommittedTxFilters {
                ts_ge: Some(timestamp_ms),
                ts_le: Some(timestamp_ms),
                result_ok: Some(result_ok),
                ..Default::default()
            },
        ),
        &state_view,
    )?;
    let expected_by_timestamp_and_result = all_txs
        .iter()
        .filter(|tx| {
            tx.entrypoint.creation_time_ms() == Some(timestamp_ms)
                && tx.result.as_ref().is_ok() == result_ok
        })
        .count();
    assert_eq!(
        by_timestamp_and_result.len(),
        expected_by_timestamp_and_result
    );
    assert!(by_timestamp_and_result.iter().all(|tx| {
        tx.entrypoint.creation_time_ms() == Some(timestamp_ms)
            && tx.result.as_ref().is_ok() == result_ok
    }));

    let impossible_lower_bound = timestamp_ms + 1;
    assert!(
        state_view
            .kura()
            .get_block_heights_by_transaction_timestamp_range(
                Some(impossible_lower_bound),
                Some(timestamp_ms)
            )
            .expect("test Kura transaction index is complete")
            .is_empty()
    );
    let impossible_range = matching_transactions(
        CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
            iroha_data_model::query::CommittedTxFilters {
                ts_ge: Some(impossible_lower_bound),
                ts_le: Some(timestamp_ms),
                ..Default::default()
            },
        ),
        &state_view,
    )?;
    assert!(impossible_range.is_empty());

    assert_eq!(expected_heights.len() as u64, num_blocks);

    Ok(())
}

#[tokio::test]
async fn find_proof_records_intersects_backend_and_status_indexes() -> Result<()> {
    fn proof_record(
        backend: &str,
        proof_byte: u8,
        status: iroha_data_model::proof::ProofStatus,
    ) -> iroha_data_model::proof::ProofRecord {
        iroha_data_model::proof::ProofRecord {
            id: iroha_data_model::proof::ProofId {
                backend: backend.into(),
                proof_hash: [proof_byte; 32],
            },
            vk_ref: None,
            vk_commitment: None,
            status,
            verified_at_height: Some(1),
            bridge: None,
        }
    }

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::default(), kura, query_handle);
    let target = proof_record(
        "halo2/test",
        1,
        iroha_data_model::proof::ProofStatus::Verified,
    );
    let same_backend_wrong_status = proof_record(
        "halo2/test",
        2,
        iroha_data_model::proof::ProofStatus::Rejected,
    );
    let wrong_backend_same_status = proof_record(
        "stark/test",
        3,
        iroha_data_model::proof::ProofStatus::Verified,
    );
    let mut proof_status_index = std::collections::BTreeMap::<
        iroha_data_model::proof::ProofStatus,
        std::collections::BTreeSet<iroha_data_model::proof::ProofId>,
    >::new();
    for record in [
        target.clone(),
        same_backend_wrong_status.clone(),
        wrong_backend_same_status.clone(),
    ] {
        state.world.proofs.insert(record.id.clone(), record.clone());
        proof_status_index
            .entry(record.status)
            .or_default()
            .insert(record.id);
    }
    for (status, proof_ids) in proof_status_index {
        state.world.proofs_by_status.insert(status, proof_ids);
    }

    let state_view = state.view();
    assert_eq!(
        state_view
            .world()
            .proofs_by_backend_iter("halo2/test")
            .count(),
        2,
        "fixture should populate the backend range used by the query planner",
    );

    let matching = ValidQuery::execute(
        iroha_data_model::query::proof::prelude::FindProofRecords,
        CompoundPredicate::<iroha_data_model::proof::ProofRecord>::build(|p| {
            p.equals("backend", "halo2/test")
                .equals("status", iroha_data_model::proof::ProofStatus::Verified)
        }),
        &state_view,
    )?
    .collect::<Vec<_>>();
    assert_eq!(matching, vec![target.clone()]);

    let backend_only = ValidQuery::execute(
        iroha_data_model::query::proof::prelude::FindProofRecordsByBackend {
            backend: "halo2/test".into(),
        },
        CompoundPredicate::<iroha_data_model::proof::ProofRecord>::PASS,
        &state_view,
    )?
    .collect::<Vec<_>>();
    assert_eq!(
        backend_only,
        vec![target.clone(), same_backend_wrong_status.clone()],
        "backend-specific proof query must not leak records from another backend",
    );

    let missing_backend = ValidQuery::execute(
        iroha_data_model::query::proof::prelude::FindProofRecordsByBackend {
            backend: "missing/backend".into(),
        },
        CompoundPredicate::<iroha_data_model::proof::ProofRecord>::PASS,
        &state_view,
    )?
    .collect::<Vec<_>>();
    assert!(missing_backend.is_empty());

    let contradictory_backend = ValidQuery::execute(
        iroha_data_model::query::proof::prelude::FindProofRecords,
        CompoundPredicate::<iroha_data_model::proof::ProofRecord>::build(|p| {
            p.equals("backend", "halo2/test")
                .equals("backend", "stark/test")
        }),
        &state_view,
    )?
    .collect::<Vec<_>>();
    assert!(contradictory_backend.is_empty());

    Ok(())
}

#[cfg(feature = "ids_projection")]
#[tokio::test]
async fn iter_dispatch_domains_ids_only_projection() {
    use iroha_data_model::query::{
        self, QueryItemKind, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
    };

    // Build world with two domains and ALICE account
    let d1 = test_domain("w1");
    let d2 = test_domain("w2");
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let world = World::with([d1.clone(), d2.clone()], [account], []);

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle.clone());
    let qwp = QueryWithParams {
        query: (),
        query_payload: Vec::new(),
        item: QueryItemKind::Domain,
        predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS),
        selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::ids_only()),
        params: query::parameters::QueryParams::default(),
    };
    let first = execute_iterable_request(QueryRequest::Start(qwp), &state, &query_handle).unwrap();
    let (batch, _rem, _cur) = first.into_parts();
    let ids = match batch.into_iter().next().expect("slice") {
        query::QueryOutputBatchBox::DomainId(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().any(|id| id == d1.id()));
    assert!(ids.iter().any(|id| id == d2.id()));
}
