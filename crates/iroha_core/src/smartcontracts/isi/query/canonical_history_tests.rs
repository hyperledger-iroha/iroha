use iroha_data_model::query::error::QueryExecutionFail;

#[tokio::test]
async fn block_and_header_queries_fail_on_hash_only_history_gap() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(3, 1, 1);
    state
        .kura()
        .corrupt_canonical_body_for_testing(nonzero!(2_usize))
        .expect("convert middle query fixture block to hash-only form");
    let state_view = state.view();
    let blocks_error = ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &state_view)
        .err()
        .expect("block query must reject a canonical history gap");
    let headers_error = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &state_view)
        .err()
        .expect("header query must reject a canonical history gap");
    assert!(matches!(
        &blocks_error,
        crate::execution_attempt::ExecutionAttemptError::Rejected(
            QueryExecutionFail::CanonicalHistory(
                iroha_data_model::query::error::CanonicalHistoryError::BodyUnavailable {
                    height: 2,
                    ..
                }
            )
        )
    ));
    assert_eq!(
        crate::execution_attempt::expect_completed_rejection(headers_error),
        crate::execution_attempt::expect_completed_rejection(blocks_error)
    );
    Ok(())
}

#[tokio::test]
async fn find_block_header_by_hash() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(1, 1, 1);
    let state_view = state.view();
    let block = state_view
        .all_blocks(nonzero!(1_usize))
        .last()
        .expect("state is empty")
        .expect("canonical block history must be available");
    let mut headers = FindBlockHeaders::new()
        .execute(CompoundPredicate::PASS, &state_view)
        .expect("Query execution should not fail");
    let found = headers.any(|header| header.hash() == block.hash());
    assert!(found, "Query should return the block header");
    let unexpected_hash = HashOf::from_untyped_unchecked(Hash::new([42]));
    let missing = FindBlockHeaders::new()
        .execute(CompoundPredicate::PASS, &state_view)
        .expect("Query execution should not fail")
        .any(|header| header.hash() == unexpected_hash);
    assert!(!missing, "Block header should not be found");
    Ok(())
}

/// A `FindBlockHeaders` start over the canonical encoded components, with exact counting.
fn find_block_headers_start(params: QueryParams) -> ValidQueryRequest {
    ValidQueryRequest {
        request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
            query: (),
            query_payload: norito::codec::Encode::encode(
                &iroha_data_model::query::block::prelude::FindBlockHeaders,
            ),
            item: iroha_data_model::query::QueryItemKind::BlockHeader,
            predicate_bytes: norito::codec::Encode::encode(
                &CompoundPredicate::<iroha_data_model::block::BlockHeader>::PASS,
            ),
            selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
                iroha_data_model::block::BlockHeader,
            >::default()),
            params,
        }),
        limits: QueryLimits::default().with_count_mode(QueryCountMode::Exact),
    }
}

/// A `FindBlocks` start over the canonical encoded components, with exact counting.
fn find_blocks_start(params: QueryParams) -> ValidQueryRequest {
    ValidQueryRequest {
        request: QueryRequest::Start(iroha_data_model::query::QueryWithParams {
            query: (),
            query_payload: norito::codec::Encode::encode(
                &iroha_data_model::query::block::prelude::FindBlocks,
            ),
            item: iroha_data_model::query::QueryItemKind::SignedBlock,
            predicate_bytes: norito::codec::Encode::encode(
                &CompoundPredicate::<iroha_data_model::block::SignedBlock>::PASS,
            ),
            selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<
                iroha_data_model::block::SignedBlock,
            >::default()),
            params,
        }),
        limits: QueryLimits::default().with_count_mode(QueryCountMode::Exact),
    }
}

#[tokio::test]
async fn block_header_rows_are_read_only_as_far_as_the_budget_admits() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};
    let state = state_with_test_blocks_and_transactions(8, 1, 0);
    let kura = state.kura();
    // Every body must come from storage, so that each pulled row is one counted read.
    for height in 1..=8_usize {
        kura.forget_cached_block_for_testing(
            std::num::NonZeroUsize::new(height).expect("nonzero height"),
        )
        .expect("forget one cached canonical body");
    }
    let view = state.view();
    let handle = view.query_handle().clone();
    let params = QueryParams {
        pagination: Pagination::default(),
        sorting: Sorting::default(),
        fetch_size: FetchSize::new(Some(nonzero!(1_u64))),
    };
    kura.reset_canonical_query_reads_for_test();
    let refused = find_block_headers_start(params)
        .execute_ephemeral_with_stats(
            &handle,
            &view,
            &ALICE_ID,
            Some(QueryExecutionBudget::from_weighted_limit(2, 1, 0)),
        )
        .expect_err("eight headers exceed a two-item budget");
    assert_eq!(
        crate::execution_attempt::expect_completed_rejection(refused.into_execution()),
        QueryExecutionFail::GasBudgetExceeded
    );
    let (bodies_read, _) = kura.canonical_query_reads_for_test();
    assert!(
        bodies_read <= 3,
        "the walk ends where the budget does, but read {bodies_read} bodies"
    );

    // Without a budget the same walk reads on, so the bound above is the budget's.
    kura.reset_canonical_query_reads_for_test();
    let (QueryResponse::Iterable(_), stats) = find_block_headers_start(QueryParams::default())
        .execute_ephemeral_with_stats(&handle, &view, &ALICE_ID, None)
        .expect("execute the unbudgeted header query")
    else {
        panic!("expected iterable header output");
    };
    assert_eq!(stats.processed_items(), 8);
    assert!(kura.canonical_query_reads_for_test().0 > 3);
}

#[tokio::test]
async fn ephemeral_block_queries_return_the_eager_rows_in_order() {
    let state = state_with_test_blocks_and_transactions(6, 1, 1);
    let view = state.view();
    let handle = view.query_handle().clone();
    let eager_blocks = ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view)
        .expect("canonical block history must be available")
        .collect::<Vec<_>>();
    let eager_headers = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
        .expect("canonical block history must be available")
        .collect::<Vec<_>>();
    assert_eq!(
        eager_headers
            .iter()
            .map(|header| header.height().get())
            .collect::<Vec<_>>(),
        vec![6, 5, 4, 3, 2, 1]
    );

    let (QueryResponse::Iterable(output), stats) = find_blocks_start(QueryParams::default())
        .execute_ephemeral_with_stats(&handle, &view, &ALICE_ID, None)
        .expect("execute the block query")
    else {
        panic!("expected iterable block output");
    };
    let (batch, ..) = output.into_parts_with_count_mode();
    let QueryOutputBatchBox::Block(blocks) = batch.into_iter().next().expect("block batch") else {
        panic!("expected a block batch");
    };
    assert_eq!(blocks, eager_blocks);
    assert_eq!(stats.processed_items(), 6);

    let (QueryResponse::Iterable(output), stats) = find_block_headers_start(QueryParams::default())
        .execute_ephemeral_with_stats(&handle, &view, &ALICE_ID, None)
        .expect("execute the header query")
    else {
        panic!("expected iterable header output");
    };
    let (batch, ..) = output.into_parts_with_count_mode();
    let QueryOutputBatchBox::BlockHeader(headers) = batch.into_iter().next().expect("header batch")
    else {
        panic!("expected a header batch");
    };
    assert_eq!(headers, eager_headers);
    assert_eq!(stats.processed_items(), 6);
}

#[tokio::test]
async fn block_header_walk_reports_an_unreadable_body_only_when_it_reaches_it() {
    use iroha_data_model::query::parameters::{FetchSize, Pagination, Sorting};
    let state = state_with_test_blocks_and_transactions(5, 1, 0);
    state
        .kura()
        .corrupt_canonical_body_for_testing(nonzero!(2_usize))
        .expect("convert block 2 to hash-only form");
    let view = state.view();
    let handle = view.query_handle().clone();

    // The whole walk reaches block 2 and fails as the eager form does, ahead of any page.
    let reached = find_block_headers_start(QueryParams::default())
        .execute_ephemeral_with_stats(&handle, &view, &ALICE_ID, None)
        .expect_err("a walk into the unreadable body fails");
    let eager = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
        .err()
        .expect("the eager form fails on the same body");
    assert_eq!(
        crate::execution_attempt::expect_completed_rejection(reached.into_execution()),
        crate::execution_attempt::expect_completed_rejection(eager)
    );

    // A page that ends above block 2 does not read it.
    let params = QueryParams {
        pagination: Pagination::new(Some(nonzero!(2_u64)), 0),
        sorting: Sorting::default(),
        fetch_size: FetchSize::new(Some(nonzero!(2_u64))),
    };
    let (QueryResponse::Iterable(output), _) = find_block_headers_start(params)
        .execute_ephemeral_with_stats(&handle, &view, &ALICE_ID, None)
        .expect("the page ends above the unreadable body")
    else {
        panic!("expected iterable header output");
    };
    let (batch, ..) = output.into_parts_with_count_mode();
    let QueryOutputBatchBox::BlockHeader(headers) = batch.into_iter().next().expect("header batch")
    else {
        panic!("expected a header batch");
    };
    assert_eq!(
        headers
            .iter()
            .map(|header| header.height().get())
            .collect::<Vec<_>>(),
        vec![5, 4]
    );
}

#[tokio::test]
async fn block_headers_by_a_list_of_hashes_skip_unknown_hashes() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(5, 1, 0);
    let view = state.view();
    let hash_at = |height: usize| *view.block_hashes().get(height - 1).expect("committed hash");
    let unknown =
        HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(Hash::new([42]));
    let heights = ValidQuery::execute(
        FindBlockHeaders,
        CompoundPredicate::<iroha_data_model::block::BlockHeader>::build(|p| {
            p.in_values("hash", [hash_at(2), unknown, hash_at(4)])
        }),
        &view,
    )?
    .map(|header| header.height().get())
    .collect::<Vec<_>>();
    assert_eq!(heights, vec![4, 2]);
    Ok(())
}

#[tokio::test]
async fn transactions_by_a_list_of_block_hashes_skip_unknown_hashes() -> Result<()> {
    let state = state_with_test_blocks_and_transactions(6, 1, 1);
    let view = state.view();
    let hash_at = |height: usize| *view.block_hashes().get(height - 1).expect("committed hash");
    let unknown =
        HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(Hash::new([42]));
    let filter = CompoundPredicate::<iroha_data_model::query::CommittedTransaction>::from_filters(
        iroha_data_model::query::CommittedTxFilters {
            block_in: vec![hash_at(5), unknown, hash_at(3)],
            ..Default::default()
        },
    );
    let carriers = crate::smartcontracts::isi::tx::execute_transactions_fixture(&filter, &view)?
        .map(|tx| tx.block_hash)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        carriers,
        std::collections::BTreeSet::from([hash_at(3), hash_at(5)])
    );
    Ok(())
}

#[tokio::test]
async fn a_stored_block_query_is_refused_by_the_pool_that_cannot_fund_its_bodies() {
    let state = state_with_test_blocks_and_transactions(6, 1, 0);
    let kura = state.kura();
    // Every body must come from storage: a cached body costs the pool nothing.
    for height in 1..=6_usize {
        kura.forget_cached_block_for_testing(
            std::num::NonZeroUsize::new(height).expect("nonzero height"),
        )
        .expect("forget one cached canonical body");
    }
    let view = state.view();
    let handle = view.query_handle().clone();
    let pool = view.execution_budget();
    let control = iroha_data_model::block::SharedSignedBlock::allocation_layout().size();
    let original_limit = pool.limit_bytes();

    // Room for two of the six bodies: the start is deferred by the view's own pool.
    pool.set_limit_bytes(pool.reserved_bytes() + 2 * control);
    let refused = find_blocks_start(QueryParams::default())
        .execute(&handle, &view, &ALICE_ID)
        .err()
        .expect("six bodies exceed a pool with room for two");
    pool.set_limit_bytes(original_limit);
    let QueryAttemptError::Deferred(local) = refused else {
        panic!("the pool's refusal became a completed rejection");
    };
    assert!(matches!(
        local.allocation_refusal(),
        Some(iroha_allocation::AllocationRefusal::Capacity { release, .. })
            if pool.is_source_of(release)
    ));

    // With the pool's own limit the same start is served, newest block first.
    let QueryResponse::Iterable(output) = find_blocks_start(QueryParams::default())
        .execute(&handle, &view, &ALICE_ID)
        .expect("six bodies fit the pool")
    else {
        panic!("expected iterable block output");
    };
    let (batch, remaining, _cursor) = output.into_parts();
    let QueryOutputBatchBox::Block(blocks) = batch.into_iter().next().expect("block batch") else {
        panic!("expected a block batch");
    };
    assert_eq!(
        blocks.first().map(|block| block.header().height().get()),
        Some(6)
    );
    assert_eq!(blocks.len() as u64 + remaining, 6);
}
