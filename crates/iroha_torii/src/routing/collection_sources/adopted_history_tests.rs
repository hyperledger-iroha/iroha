//! What Torii answers about history on the original Taira network after its cut.
//!
//! Heights of the fixture: 1 to 3 are archived, 4 has one unrelated transaction, 5 the transfer
//! with a contract event, 6 (the tip) a multisig proposal. State knows two archived transactions,
//! at the heights 2 and 3.

use super::*;
use axum::response::IntoResponse as _;
use iroha_core::sumeragi::{
    certified_chain::AdoptedTairaStore,
    test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail,
    isi::{InstructionBox, Log, Register},
    query::error::QueryExecutionFail,
    transaction::SignedTransaction,
};
use iroha_torii_shared::list_query::{FilterExpr, field};
use std::num::NonZeroU64;

/// Answer of the native readers for the archived transaction of the fixture.
const ARCHIVED_BLOCK: &str =
    "block 2 was committed before the cut and is archived; history starts at block 4";

fn app(store: &AdoptedTairaStore) -> crate::SharedAppState {
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let unique = Arc::get_mut(&mut app).expect("unique fixture app");
    unique.state = Arc::clone(store.state());
    unique.kura = Arc::clone(store.kura());
    app
}

async fn page(
    state: &Arc<CoreState>,
    target: &CollectionTarget,
    query: ListQuery,
) -> Result<RowPage> {
    execute_collection_local(
        None,
        state,
        target,
        query,
        &MaybeTelemetry::for_tests(),
        &DataspaceReadVisibility::all_for_tests(),
    )
    .await
}

async fn transactions(state: &Arc<CoreState>, filter: FilterExpr) -> Result<RowPage> {
    let query = ListQuery::new().filter(filter).limit(10);
    page(state, &CollectionTarget::Transactions, query).await
}

/// One collection page as HTTP sends it, under one admitted request owner.
async fn response(state: &Arc<CoreState>, target: &CollectionTarget, query: ListQuery) -> Response {
    let working = 48 * 1024 * 1024;
    let pool = crate::ByteWeightedMemoryPool::new(working).unwrap();
    let reservation = crate::QueryFanoutMemoryReservation::from_admitted_fanout(
        pool.try_acquire_parts([working as u64]).unwrap(),
        crate::QueryFanoutMemoryEnvelope::for_body_admission(working).unwrap(),
        pool.generation(),
    )
    .unwrap();
    crate::COLLECTION_READ_MEMORY_RESERVATION
        .scope(
            reservation,
            execute_collection_response(
                None,
                state,
                target,
                query,
                &MaybeTelemetry::for_tests(),
                &DataspaceReadVisibility::all_for_tests(),
            ),
        )
        .await
        .expect("an admitted history page")
}

fn history_start(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(HISTORY_START_HEADER)
        .map(|value| value.to_str().unwrap())
}

async fn json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    norito::json::from_slice(&bytes).unwrap()
}

fn heights(rows: &[Map]) -> Vec<u64> {
    rows.iter()
        .map(|row| row["block_height"].as_u64().unwrap())
        .collect()
}

/// The native refusal text of an exact question about an archived block, sent as HTTP 400.
fn assert_archived(error: crate::Error) {
    match &error {
        crate::Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(text))) => {
            assert_eq!(text, ARCHIVED_BLOCK);
        }
        other => panic!("an old transaction is named with its height: {other:?}"),
    }
    assert_eq!(
        error.into_response().status(),
        axum::http::StatusCode::BAD_REQUEST
    );
}

/// A height filter must stop before reading the predecessor, even when the
/// account has no matching rows. A second source read can exhaust admission.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn exact_account_queries_never_read_the_previous_block() {
    let (store, history) = AdoptedTairaStore::with_history();
    let sender = history.sender.to_string();
    for target in [
        CollectionTarget::AccountTransactions(sender.clone()),
        CollectionTarget::AccountHistory(sender),
        CollectionTarget::Transactions,
        CollectionTarget::ContractActivity,
    ] {
        store.kura().reset_canonical_query_reads_for_test();
        let result = page(
            store.state(),
            &target,
            ListQuery::new().filter(
                field("block_height")
                    .gte(6_u64)
                    .and(field("block_height").lte(6_u64)),
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            store.kura().canonical_query_reads_for_test().0,
            1,
            "{target:?}"
        );
        assert!(result.next_cursor.is_none());
        if matches!(
            target,
            CollectionTarget::AccountTransactions(_) | CollectionTarget::Transactions
        ) {
            assert_eq!(heights(&result.items), [6]);
            assert_eq!(
                result.items[0]["block_hash"].as_str().unwrap(),
                store.block(6).hash().to_string()
            );
        } else {
            assert!(result.items.is_empty());
        }
    }
}

/// Limit the actual source decoder to one complete carrier. A movement page
/// with zero matches must advance just as a nonempty transaction page does.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn account_history_resumes_after_the_last_fully_decoded_carrier() {
    use crate::history_producer::HistoryProducerOwner as Owner;
    // The server already owns these before admitting a request. Constructing the
    // telemetry World inside the one-byte scope would fail before the first read.
    let telemetry = MaybeTelemetry::for_tests();
    let visibility = DataspaceReadVisibility::all_for_tests();
    for movements in [false, true] {
        let (store, history) = AdoptedTairaStore::with_history();
        let sender = history.sender.to_string();
        let target = if movements {
            CollectionTarget::AccountHistory(sender)
        } else {
            CollectionTarget::AccountTransactions(sender)
        };
        let read_page = |query| {
            execute_collection_local(None, store.state(), &target, query, &telemetry, &visibility)
        };
        let read = |owner: &Owner, query| {
            owner.physical_scope(|| futures::FutureExt::now_or_never(read_page(query)).unwrap())
        };
        let measured = Owner::for_test();
        let exact = read(
            &measured,
            ListQuery::new().filter(field("block_height").gte(6_u64)),
        )
        .unwrap();
        let spent =
            usize::try_from(measured.allocation_context().consumed_allocated_bytes()).unwrap();
        let query = ListQuery::new().filter(field("block_height").gte(5_u64));
        let request = Owner::for_test();
        // Leave exactly enough source capacity for block 6. Even the small
        // JSON cursor key must come out of the separate output allowance.
        let burn = request.allocation_limit_for_test() - HISTORY_CONTINUATION_RESERVE - spent;
        request
            .scope(|| norito::core::reserve_decode_allocation(burn))
            .unwrap();
        let first = read(&request, query.clone()).unwrap();
        assert_eq!(first.items, exact.items);
        assert!(
            request.allocation_context().consumed_allocated_bytes()
                <= (request.allocation_limit_for_test() - HISTORY_CONTINUATION_RESERVE + 32) as u64
        );
        let cursor = first
            .next_cursor
            .clone()
            .expect("must preserve the unexamined carrier");
        let limits = collection_limits();
        let next = query.clone().cursor(cursor);
        let prepared = collections::prepare(target.spec(), target.scope(), &next, &limits).unwrap();
        match target {
            CollectionTarget::AccountHistory(_) => {
                assert_eq!(prepared.resume_before_block(), Some(6))
            }
            _ => assert_eq!(prepared.resume_position(), Some((6, 0))),
        }
        store.kura().reset_canonical_query_reads_for_test();
        let tail = read_page(next).await.unwrap();
        assert_eq!(store.kura().canonical_query_reads_for_test().0, 1);
        let expected = read_page(query).await.unwrap();
        assert!(tail.next_cursor.is_none());
        assert_eq!(heights(&tail.items), [5]);
        assert_eq!([first.items.clone(), tail.items].concat(), expected.items);
        row_page_response_owned(first, limits.bytes, &request).unwrap();

        let starved = Owner::for_test();
        // Exhaust the admitted query, not the fixture that constructs telemetry.
        let burn = starved.allocation_limit_for_test() - HISTORY_CONTINUATION_RESERVE - 1;
        starved
            .scope(|| norito::core::reserve_decode_allocation(burn))
            .unwrap();
        assert!(
            read(&starved, ListQuery::new()).is_err(),
            "no cursor and no apparent success when even the first read failed"
        );
    }
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn history_pages_end_normally_at_the_first_block_after_the_cut() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let sender = history.sender.to_string();
    let transactions = page(
        state,
        &CollectionTarget::AccountTransactions(sender.clone()),
        ListQuery::new().limit(10),
    )
    .await
    .expect("an account with fewer rows than one page");
    assert_eq!(heights(&transactions.items), [6, 5]);
    assert_eq!(transactions.next_cursor, None);

    let movements = page(
        state,
        &CollectionTarget::AccountHistory(sender),
        ListQuery::new().filter(field("amount").eq(7_u64)).limit(10),
    )
    .await
    .expect("an account with fewer movements than one page");
    assert_eq!(heights(&movements.items), [5]);
    assert_eq!(movements.next_cursor, None);

    let all = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new().limit(10),
    )
    .await
    .expect("every transaction that this release can read");
    assert_eq!(heights(&all.items), [6, 5, 4]);
    assert_eq!(all.next_cursor, None);

    let old = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new()
            .filter(field("block_height").lt(4_u64))
            .limit(10),
    )
    .await
    .expect("a range below the cut is an empty page, not a storage error");
    assert!(old.items.is_empty());
    assert_eq!(old.next_cursor, None);
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_contract_event_after_the_cut_is_found_and_the_page_names_its_first_height() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let response = response(
        state,
        &CollectionTarget::ContractEvents,
        ListQuery::new().limit(10),
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    assert_eq!(history_start(&response), Some("4"));
    let body = json(response).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["event_kind"].as_str(), Some("Accepted"));
    assert_eq!(items[0]["block_height"].as_u64(), Some(5));
    assert!(body.get("next_cursor").is_none_or(Value::is_null));

    let index = crate::history_producer::HistoryProducerOwner::for_test()
        .scope(|| build_contract_event_index(state, &contract_event_index_cache_key(state)))
        .expect("the index starts at the first block after the cut");
    assert_eq!(index.items.len(), 1);
    assert_eq!(index.items[0].block_height, 5);
    assert_eq!(
        index.items[0].authority.as_deref(),
        Some(history.sender.to_string().as_str())
    );
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn explorer_lists_end_at_the_first_block_after_the_cut() {
    let (store, history) = AdoptedTairaStore::with_history();
    let query = || crate::explorer::ExplorerCursorQuery {
        cursor: None,
        limit: 10,
    };
    let all = DataspaceReadVisibility::all_for_tests;
    let response = handle_v1_explorer_transactions(
        Arc::clone(store.state()),
        MaybeTelemetry::disabled(),
        all(),
        query(),
        None,
        None,
        None,
    )
    .await
    .expect("the explorer lists every block that this release can read");
    assert_eq!(history_start(&response), Some("4"));
    let body = json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    assert_eq!(body["pagination"]["has_more"].as_bool(), Some(false));

    let refused = handle_v1_explorer_transactions(
        Arc::clone(store.state()),
        MaybeTelemetry::disabled(),
        all(),
        query(),
        None,
        Some(2),
        None,
    )
    .await
    .expect_err("the transactions of an archived block cannot be listed");
    assert_archived(refused);

    let refused = handle_v1_explorer_transaction_detail(
        Arc::clone(store.state()),
        MaybeTelemetry::disabled(),
        all(),
        history.archived.to_string(),
    )
    .await
    .expect_err("an old transaction is not a missing one");
    assert_archived(refused);
}

/// The block list goes on below the cut, unlike the lists of transactions: it names each old block
/// by its height and hash, with an empty time. The block page says "not found" only for a hash.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn the_block_list_names_old_blocks_and_the_block_page_knows_no_block_above_the_tip() {
    let (store, _) = AdoptedTairaStore::with_history();
    let response = handle_v1_explorer_blocks(
        Arc::clone(store.state()),
        MaybeTelemetry::disabled(),
        DataspaceReadVisibility::all_for_tests(),
        crate::explorer::ExplorerCursorQuery {
            cursor: None,
            limit: 10,
        },
        EXPLORER_BLOCK_HEIGHTS_ALL,
    )
    .await
    .expect("old blocks are rows of the block list");
    let body = json(response).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    for (item, height) in items.iter().zip((1..=6_u64).rev()) {
        assert_eq!(item["height"].as_u64(), Some(height));
        let hash = norito::json::to_value(&store.hash(height)).unwrap();
        assert_eq!(item["hash"], hash);
        assert_eq!(item["created_at"].as_str() == Some(""), height <= 3);
    }

    for (identifier, status) in [
        ("7".to_owned(), axum::http::StatusCode::SERVICE_UNAVAILABLE),
        (
            Hash::new(b"no such block").to_string(),
            axum::http::StatusCode::NOT_FOUND,
        ),
    ] {
        let error = handle_v1_explorer_block_detail(
            Arc::clone(store.state()),
            MaybeTelemetry::disabled(),
            DataspaceReadVisibility::all_for_tests(),
            identifier.clone(),
        )
        .await
        .expect_err("no such block");
        assert_eq!(error.into_response().status(), status, "{identifier}");
    }
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn an_exact_old_transaction_is_answered_with_its_height_in_every_history_collection() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let account = || history.sender.to_string();
    let archived = history.archived.to_string();
    for (target, name) in [
        (CollectionTarget::Transactions, "entrypoint_hash"),
        (
            CollectionTarget::AccountTransactions(account()),
            "entrypoint_hash",
        ),
        (CollectionTarget::AccountHistory(account()), "tx_hash"),
        (
            CollectionTarget::AssetMovements(history.definition.to_string()),
            "tx_hash",
        ),
        (CollectionTarget::ContractActivity, "entrypoint_hash"),
    ] {
        let error = page(
            state,
            &target,
            ListQuery::new().filter(field(name).eq(archived.as_str())),
        )
        .await
        .expect_err("an old transaction is not an empty page");
        let crate::Error::CollectionQuery(refusal) = &error else {
            panic!("{target:?}: {error:?}");
        };
        assert_eq!(refusal.code, "transaction_before_history_start");
        assert_eq!(refusal.actual.as_deref(), Some("2"));
        assert_eq!(
            &*refusal.message,
            format!(
                "transaction {archived} was committed at height 2, before the cut; \
                 history starts at height 4"
            )
        );
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
    }
    // A current transaction and an unknown one keep their ordinary answers.
    let current = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new().filter(field("entrypoint_hash").eq(history.transfer.to_string())),
    )
    .await
    .unwrap();
    assert_eq!(heights(&current.items), [5]);
    let unknown =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(b"never committed"));
    let absent = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new().filter(field("entrypoint_hash").eq(unknown.to_string())),
    )
    .await
    .unwrap();
    assert!(absent.items.is_empty());
    assert_eq!(absent.next_cursor, None);
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn an_old_transaction_is_named_inside_every_shape_of_filter() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let hash = || field("entrypoint_hash");
    let (old, new) = (history.archived.to_string(), history.transfer.to_string());
    let (old, new) = (old.as_str(), new.as_str());
    let sent = || field("authority").eq(history.sender.to_string());
    for filter in [
        hash().is_in([new, old]),
        FilterExpr::Or(vec![hash().eq(new), hash().eq(old)]),
        FilterExpr::Or(vec![hash().eq(old), sent()]),
        FilterExpr::And(vec![hash().eq(old), sent()]),
        FilterExpr::Not(Box::new(hash().ne(old))),
        FilterExpr::Not(Box::new(hash().not_in([new, old]))),
    ] {
        let error = transactions(state, filter.clone())
            .await
            .expect_err("a page would leave the old transaction out");
        let crate::Error::CollectionQuery(refusal) = &error else {
            panic!("{filter:?}: {error:?}");
        };
        assert_eq!(refusal.code, "transaction_before_history_start");
        assert!(refusal.message.contains(old), "{filter:?}");
    }
    // A filter that only excludes the old transaction asks nothing about it.
    for filter in [
        hash().ne(old),
        FilterExpr::Not(Box::new(hash().is_in([old]))),
    ] {
        assert_eq!(
            heights(&transactions(state, filter).await.unwrap().items),
            [6, 5, 4]
        );
    }
}

#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn trigger_completions_and_issuance_figures_name_the_first_height() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    // The walk visits every block down to the first one that this release can read.
    let completions = response(
        state,
        &CollectionTarget::TriggerCompletions,
        ListQuery::new().limit(10),
    )
    .await;
    assert_eq!(completions.status(), axum::http::StatusCode::OK);
    assert_eq!(history_start(&completions), Some("4"));
    assert!(
        json(completions).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let figures = crate::history_producer::HistoryProducerOwner::for_test()
        .scope(|| {
            futures::FutureExt::now_or_never(handle_v1_explorer_asset_definition_econometrics(
                Arc::clone(state),
                DataspaceReadVisibility::all_for_tests(),
                history.definition.clone(),
            ))
            .expect("the figures need no wait")
        })
        .expect("figures from the readable blocks");
    assert_eq!(history_start(&figures), Some("4"));
}

/// Both reads look back over a fixed number of blocks. Right after the cut that window reaches
/// archived blocks, and then the faucet puzzle and the explorer metrics answered 503.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn short_look_backs_stop_at_the_first_block_after_the_cut() {
    let (store, history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let owner = crate::history_producer::HistoryProducerOwner::for_test();
    let budget = owner.canonical_history_budget();
    let time = |height| {
        let time = store.block(height).header().creation_time();
        u64::try_from(time.as_millis()).unwrap()
    };
    // Two steps between the three readable blocks; one readable block has no average.
    assert_eq!(
        average_block_time_ms(state, 6, 20, &budget).unwrap(),
        Some((time(6) - time(4)) / 2)
    );
    assert_eq!(average_block_time_ms(state, 4, 20, &budget).unwrap(), None);

    // The transfer in block 5 has the shape of a faucet claim of its sender.
    let faucet = iroha_config::parameters::actual::ToriiFaucet {
        authority: history.sender.clone(),
        private_key_file: "/runtime-only/unused-faucet.key".into(),
        signer: crate::tests_runtime_handlers::checked_torii_test_ed25519_keypair(
            0x66,
            "unused faucet signer",
        ),
        asset_definition_id: history.definition.to_string(),
        amount: iroha_primitives::numeric::Quantity::from(7_u32),
        pow_difficulty_bits: std::num::NonZeroU8::MIN,
        pow_scrypt_log_n: 1,
        pow_scrypt_r: 1,
        pow_scrypt_p: 1,
        pow_max_anchor_age_blocks: NonZeroU64::MIN,
        pow_adaptive_lookback_blocks: 64,
        pow_adaptive_claims_per_extra_bit: 1,
        pow_adaptive_max_extra_bits: 1,
        pow_beacon_seed_enabled: false,
    };
    let app = app(&store);
    assert_eq!(faucet_pow_recent_claims(&app, &faucet, 6).unwrap(), 1);
    // One block looks back no further than itself.
    assert_eq!(faucet_pow_recent_claims(&app, &faucet, 4).unwrap(), 0);
}

/// A payment service that asks about an old, committed payment must never hear "status absent"
/// or `404 transaction_details_not_found`: it would pay again.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn status_and_details_of_an_old_transaction_never_report_it_absent() {
    let (store, history) = AdoptedTairaStore::with_history();
    let app = app(&store);
    let entrypoint = iroha_core::tx::external_entrypoint_hash_from_signed_hash;

    let status = crate::pipeline_status_local_entry_checked(&app, &history.archived)
        .expect_err("an old transaction has a height, so its status is not absent");
    assert_archived(status);
    let details = crate::pipeline_transaction_details_response(
        &app,
        &history.sender,
        entrypoint(history.archived),
    )
    .expect_err("this release cannot read the details of an old transaction");
    assert_archived(details);

    let (current, source) = crate::pipeline_status_local_entry_checked(&app, &history.transfer)
        .unwrap()
        .expect("a current transaction has a status");
    assert_eq!(current.kind, crate::PipelineStatusKind::Applied);
    assert_eq!(current.block_height, NonZeroU64::new(5));
    assert_eq!(source, "state");
    let details = crate::pipeline_transaction_details_response(
        &app,
        &history.sender,
        entrypoint(history.transfer),
    )
    .expect("a current transaction has details");
    assert_eq!(details.hash, history.transfer.to_string());

    let unknown =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(b"never committed"));
    assert!(
        crate::pipeline_status_local_entry_checked(&app, &unknown)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        crate::pipeline_transaction_details_response(&app, &history.sender, entrypoint(unknown)),
        Err(crate::Error::AppNotFound {
            code: "transaction_details_not_found",
            ..
        })
    ));
}

/// A network without a boundary: genesis stays readable, exact questions get their row, and no
/// page carries the header.
#[tokio::test]
async fn a_network_without_a_cut_answers_from_genesis_and_sends_no_header() {
    let mut config = TestChainConfig::new(iroha_core::state::World::new(), 1_000);
    let genesis_key = config.genesis_key.clone();
    let domain = iroha_model_base::domain::DomainId::try_new("ordinary", "universal").unwrap();
    config.genesis_instructions =
        vec![Register::domain(iroha_data_model::domain::Domain::new(domain)).into()];
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let log: InstructionBox = Log::new(iroha_data_model::Level::INFO, "ordinary".into()).into();
    let logged = chain.sign(&genesis_key, [log], 2_000);
    assert_eq!(chain.commit_at(2_000, vec![logged]), [true]);
    let state = chain.state();
    assert_eq!(history_start_height(state), 1);

    let all = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new().limit(100),
    )
    .await
    .unwrap();
    assert_eq!(all.items.first().unwrap()["block_height"].as_u64(), Some(2));
    let genesis = all.items.last().unwrap();
    assert_eq!(genesis["block_height"].as_u64(), Some(1));
    assert_eq!(all.next_cursor, None);
    let exact = page(
        state,
        &CollectionTarget::Transactions,
        ListQuery::new()
            .filter(field("entrypoint_hash").eq(genesis["entrypoint_hash"].as_str().unwrap())),
    )
    .await
    .unwrap();
    assert_eq!(heights(&exact.items), [1]);

    for target in [
        CollectionTarget::Transactions,
        CollectionTarget::ContractEvents,
    ] {
        let response = response(state, &target, ListQuery::new()).await;
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(history_start(&response), None);
    }
}

#[test]
fn only_collections_of_committed_blocks_report_a_first_height() {
    let text = String::new;
    for target in [
        CollectionTarget::AssetMovements(text()),
        CollectionTarget::AccountTransactions(text()),
        CollectionTarget::AccountHistory(text()),
        CollectionTarget::Transactions,
        CollectionTarget::ContractActivity,
        CollectionTarget::ContractEvents,
        CollectionTarget::TriggerCompletions,
    ] {
        assert!(target.reads_history(), "{target:?}");
    }
    for target in [
        CollectionTarget::Domains,
        CollectionTarget::Accounts,
        CollectionTarget::AssetDefinitions,
        CollectionTarget::AccountAssets(text()),
        CollectionTarget::AssetHolders(text()),
    ] {
        assert!(!target.reads_history(), "{target:?}");
    }
}
