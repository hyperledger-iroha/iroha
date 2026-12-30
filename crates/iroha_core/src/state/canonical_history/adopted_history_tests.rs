//! History readers over an adopted Taira store: they start at the first block after A.

use super::*;
use crate::{
    query::{
        snapshot::{CursorMode, SnapshotQueryError, run_on_snapshot_with_mode_arc},
        store::LiveQueryStore,
    },
    smartcontracts::{
        ValidQuery,
        isi::{
            query::QueryLimits,
            tx::{
                TransactionHistoryAnchor, execute_transactions_fixture,
                visit_committed_transactions,
            },
        },
        ivm::host::CoreHostImpl,
    },
    state::{State, StateReadOnly, World, native_execution_tip::taira_fixture::AdoptedTairaStore},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::{
    account::AccountId,
    block::SignedBlock,
    prelude::{FindBlockHeaders, FindBlocks},
    query::{
        CommittedTransaction, CommittedTxFilters, QueryItemKind, QueryOutputBatchBox, QueryRequest,
        QueryResponse, QueryWithParams,
        dsl::{CommittedTxPredicate as P, CompoundPredicate, SelectorTuple},
        parameters::QueryParams,
        transaction::prelude::FindTransactions,
    },
    transaction::signed::SignedTransaction,
};
use iroha_primitives::json::Json;
use ivm::{IVM, PointerType, VMError, error::VmTrap, host::IVMHost as _};
use norito::codec::Encode as _;
use std::{ops::ControlFlow, sync::Arc};

/// Last archived height of the fixture.
const A: u64 = 3;

fn index(height: u64) -> NonZeroUsize {
    NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap()
}

fn entrypoint(hash: HashOf<SignedTransaction>) -> HashOf<TransactionEntrypoint> {
    crate::tx::external_entrypoint_hash_from_signed_hash(hash)
}

fn exact(hash: HashOf<SignedTransaction>) -> CompoundPredicate<CommittedTransaction> {
    CompoundPredicate::from_filters(CommittedTxFilters {
        entry_eq: Some(entrypoint(hash)),
        ..CommittedTxFilters::default()
    })
}

fn not(predicate: P) -> P {
    P::Not(Box::new(predicate))
}

fn asked(tree: &P, view: &impl StateReadOnly) -> Result<usize, QueryExecutionFail> {
    execute_transactions_fixture(
        &CompoundPredicate::from_committed_tx_predicate(tree.clone()),
        view,
    )
    .map(Iterator::count)
}

fn archived_text(height: u64) -> String {
    format!(
        "block {height} was committed before the cut and is archived; history starts at block {}",
        A + 1
    )
}

fn archived_transaction_text(hash: HashOf<TransactionEntrypoint>, height: u64) -> String {
    format!(
        "transaction {hash} was committed at height {height}, before the cut, and is archived; do not send it again; history starts at block {}, so this node cannot tell whether it succeeded: ask the network's archive for the result",
        A + 1
    )
}

/// A transaction that no block holds: wrong, still in a queue or not yet sent.
fn unknown(seed: u8) -> HashOf<TransactionEntrypoint> {
    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([seed]))
}

fn next_header(state: &State) -> BlockHeader {
    let parent = state.view().latest_block().unwrap().unwrap().header();
    BlockHeader::new(
        parent.height().checked_add(1).unwrap(),
        Some(parent.hash()),
        None,
        u64::try_from(parent.creation_time().as_millis()).unwrap() + 1,
        0,
    )
}

/// Ask each of the four readers of State for the archived height of `hash`.
fn archived_heights(
    state: &State,
    hash: HashOf<TransactionEntrypoint>,
) -> [Option<NonZeroUsize>; 4] {
    let in_view = state.view().archived_transaction_height(&hash);
    let in_query_view = state.query_view().archived_transaction_height(&hash);
    let mut block = state.block(next_header(state));
    let in_block = block.archived_transaction_height(&hash);
    let in_transaction = block.transaction().archived_transaction_height(&hash);
    [in_view, in_query_view, in_block, in_transaction]
}

/// [`asked`] of each of the four readers of State.
fn asked_everywhere(tree: &P, state: &State) -> [Result<usize, QueryExecutionFail>; 4] {
    let in_view = asked(tree, &state.view());
    let in_query_view = asked(tree, &state.query_view());
    let mut block = state.block(next_header(state));
    let in_block = asked(tree, &block);
    let in_transaction = asked(tree, &block.transaction());
    [in_view, in_query_view, in_block, in_transaction]
}

/// The only typed transaction query that an ordinary account may send: itself and one hash.
fn own_transaction(account: &AccountId, hash: HashOf<TransactionEntrypoint>) -> QueryRequest {
    let filter = CompoundPredicate::from_filters(CommittedTxFilters {
        authority_eq: Some(account.clone()),
        entry_eq: Some(hash),
        ..CommittedTxFilters::default()
    });
    QueryRequest::Start(QueryWithParams {
        query: (),
        query_payload: FindTransactions.encode(),
        item: QueryItemKind::CommittedTransaction,
        predicate_bytes: filter.encode(),
        selector_bytes: SelectorTuple::<CommittedTransaction>::default().encode(),
        params: QueryParams::default(),
    })
}

fn hashes_of(response: QueryResponse) -> Vec<HashOf<TransactionEntrypoint>> {
    let QueryResponse::Iterable(page) = response else {
        panic!("a transaction query answers with a list")
    };
    page.batch
        .into_iter()
        .flat_map(|slice| {
            let QueryOutputBatchBox::CommittedTransaction(rows) = slice else {
                panic!("a transaction query lists transactions")
            };
            rows
        })
        .map(|row| *row.entrypoint_hash())
        .collect()
}

/// Run [`own_transaction`] on a snapshot, as an in-process caller does. Torii's `POST /v1/query`
/// refuses every `FindTransactions` before it gets here.
fn in_process_answer(
    state: &Arc<State>,
    mode: CursorMode,
    account: &AccountId,
    hash: HashOf<TransactionEntrypoint>,
) -> Result<Vec<HashOf<TransactionEntrypoint>>, SnapshotQueryError> {
    run_on_snapshot_with_mode_arc(
        state,
        &LiveQueryStore::start_test(),
        account,
        own_transaction(account, hash),
        mode,
        QueryLimits::default(),
    )
    .map(hashes_of)
}

/// Send [`own_transaction`] from a contract in the next block, through the host call.
fn contract_answer(
    state: &State,
    account: &AccountId,
    hash: HashOf<TransactionEntrypoint>,
) -> Result<Vec<HashOf<TransactionEntrypoint>>, VMError> {
    let mut block = state.block(next_header(state));
    let transaction = block.transaction();
    let mut host = CoreHostImpl::new(account.clone());
    host.set_query_state(&transaction);
    let mut vm = IVM::new(100_000_000);
    let request = norito::to_bytes(&own_transaction(account, hash)).unwrap();
    let request = crate::state::tests::make_tlv(PointerType::NoritoBytes, &request);
    let pointer = vm.alloc_host_tlv(&request).unwrap();
    vm.set_register(10, pointer);
    host.syscall(ivm::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)?;
    let answer = vm.memory.validate_tlv(vm.register(10)).unwrap();
    Ok(hashes_of(
        norito::decode_from_bytes(answer.payload).unwrap(),
    ))
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn only_an_adopted_network_starts_its_history_after_genesis() {
    let store = AdoptedTairaStore::new(2, 2);
    assert_eq!(store.kura().first_readable_height(), index(A + 1));
    for height in 1..=A {
        assert_eq!(
            store.kura().require_readable(index(height)),
            Err(QueryExecutionFail::Conversion(archived_text(height)))
        );
    }
    store.kura().require_readable(index(A + 1)).unwrap();

    let ordinary = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    assert_eq!(ordinary.kura().first_readable_height(), NonZeroUsize::MIN);
    ordinary.kura().require_readable(NonZeroUsize::MIN).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_walk_that_needs_an_archived_block_is_refused_and_not_retried() {
    let store = AdoptedTairaStore::new(3, 3);
    let view = store.state().view();
    let mut read = Vec::new();
    view.canonical_history()
        .visit_executed_backwards(
            index(A + 1),
            index(A + 3),
            |_, _| Ok(()),
            |receipt| {
                read.push(receipt.height());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(read, [A + 3, A + 2, A + 1]);

    for first in 1..=A {
        let mut frames = 0;
        let error = view
            .canonical_history()
            .visit_executed_backwards(
                index(first),
                index(A + 3),
                |_, _| {
                    frames += 1;
                    Ok(())
                },
                |_| Ok(()),
            )
            .unwrap_err();
        // An unavailable body would be asked for again. This answer is final.
        assert!(
            matches!(&error, ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(text)) if *text == archived_text(first)),
            "{error:?}"
        );
        assert_eq!(frames, 0, "the refusal comes before any read");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_transaction_list_ends_at_the_first_current_block() {
    let (store, history) = AdoptedTairaStore::with_history();
    let view = store.state().view();
    let listed = execute_transactions_fixture(&CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|transaction| *transaction.block_hash())
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        [store.hash(A + 3), store.hash(A + 2), store.hash(A + 1)]
    );

    let found = execute_transactions_fixture(&exact(history.transfer), &view)
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 1);
    assert_eq!(*found[0].block_hash(), store.hash(A + 2));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_exact_old_transaction_is_refused_and_never_reported_absent() {
    let (store, history) = AdoptedTairaStore::with_history();
    assert_eq!(
        store
            .state()
            .committed_entrypoint_height(&entrypoint(history.archived)),
        Some(index(2))
    );
    let view = store.state().view();
    let filters = [
        exact(history.archived),
        CompoundPredicate::from_filters(CommittedTxFilters {
            entry_in: vec![entrypoint(history.archived)],
            ..CommittedTxFilters::default()
        }),
    ];
    for filter in filters {
        assert_eq!(
            execute_transactions_fixture(&filter, &view).map(Iterator::count),
            Err(QueryExecutionFail::Conversion(archived_transaction_text(
                entrypoint(history.archived),
                2
            )))
        );
    }
    // A question that names no transaction still ends normally without a match.
    let nobody = CompoundPredicate::from_filters(CommittedTxFilters {
        authority_eq: Some(history.recipient),
        ..CommittedTxFilters::default()
    });
    assert_eq!(
        execute_transactions_fixture(&nobody, &view)
            .unwrap()
            .count(),
        0
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_shape_that_asks_for_an_old_transaction_is_refused_by_its_hash() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    let metadata = P::MetadataEq {
        key: "invoice".parse().unwrap(),
        value: Json::new(7_u32),
    };
    let shapes = [
        P::EntryEq(old),
        P::EntryIn(vec![old]),
        // One new and one old hash, in both orders.
        P::EntryIn(vec![new, old]),
        P::EntryIn(vec![old, new]),
        P::Or(vec![P::EntryEq(new), P::EntryEq(old)]),
        P::Or(vec![
            P::EntryEq(old),
            P::AuthorityEq(history.sender.clone()),
        ]),
        P::Or(vec![P::EntryEq(old), P::BlockEq(store.hash(A + 2))]),
        P::And(vec![P::EntryEq(old), metadata.clone()]),
        P::And(vec![P::EntryEq(old), not(metadata)]),
        P::And(vec![P::EntryEq(old), P::TsIn(vec![1, 2])]),
        P::And(vec![P::EntryEq(old), P::TsExists(true)]),
        P::And(vec![P::EntryEq(old), P::ResultEq(true)]),
        not(P::EntryNe(old)),
        not(P::EntryNin(vec![new, old])),
        not(not(P::EntryEq(old))),
        not(P::Or(vec![P::EntryNe(old), P::ResultEq(false)])),
        P::And(vec![
            P::ResultExists(true),
            P::Or(vec![P::TsLt(1), not(P::EntryNe(old))]),
        ]),
    ];
    let view = store.state().view();
    let refused = Err(QueryExecutionFail::Conversion(archived_transaction_text(
        old, 2,
    )));
    for shape in shapes {
        assert_eq!(asked(&shape, &view), refused, "{shape:?}");
    }

    // A list of unknown hashes is an empty answer. One old hash among them is still refused.
    let mut hashes = (0..10).map(unknown).collect::<Vec<_>>();
    assert_eq!(asked(&P::EntryIn(hashes.clone()), &view), Ok(0));
    hashes.push(old);
    assert_eq!(asked(&P::EntryIn(hashes), &view), refused);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_in_process_query_is_empty_for_an_unknown_hash_and_refused_only_for_an_old_one() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    for mode in [CursorMode::Ephemeral, CursorMode::Stored] {
        let answer = |hash| in_process_answer(store.state(), mode, &history.sender, hash);
        assert!(answer(unknown(1)).unwrap().is_empty(), "{mode:?}");
        assert_eq!(answer(new).unwrap(), [new], "{mode:?}");
        let error = answer(old).unwrap_err();
        assert!(
            matches!(&error, SnapshotQueryError::Execution(QueryExecutionFail::Conversion(text))
                if *text == archived_transaction_text(old, 2)),
            "{mode:?}: {error:?}"
        );
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_contract_query_for_an_unknown_hash_is_an_empty_page_and_no_trap() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    let answer = |hash| contract_answer(store.state(), &history.sender, hash);
    assert!(answer(unknown(1)).unwrap().is_empty());
    assert_eq!(answer(new).unwrap(), [new]);
    // The host passes no text to a contract, so the refusal of an old hash is the plain trap.
    let refused = answer(old);
    assert!(
        matches!(&refused, Err(VMError::Trap(VmTrap::DecodeError))),
        "{refused:?}"
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_reader_of_state_refuses_an_archived_hash_with_its_height_and_no_other_hash() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    // State's table holds the new transaction too, at a height that this release reads.
    assert_eq!(
        store.state().committed_entrypoint_height(&new),
        Some(index(A + 2))
    );
    for (hash, height, rows) in [
        (old, Some(index(2)), None),
        (new, None, Some(1)),
        (unknown(1), None, Some(0)),
    ] {
        assert_eq!(archived_heights(store.state(), hash), [height; 4]);
        let expected =
            rows.ok_or_else(|| QueryExecutionFail::Conversion(archived_transaction_text(hash, 2)));
        for answer in asked_everywhere(&P::EntryEq(hash), store.state()) {
            assert_eq!(answer, expected);
        }
    }
}

/// The two heights beside the cut: the last payments of the old release and the first of this one.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_transaction_at_the_last_archived_height_is_refused_and_one_at_the_next_height_is_found() {
    let (store, history) = AdoptedTairaStore::with_history();
    let last = entrypoint(history.last_archived);
    let first = store
        .block(A + 1)
        .network_entrypoints()
        .next()
        .unwrap()
        .hash();
    for (hash, height) in [(last, A), (first, A + 1)] {
        assert_eq!(
            store.state().committed_entrypoint_height(&hash),
            Some(index(height))
        );
    }

    assert_eq!(archived_heights(store.state(), last), [Some(index(A)); 4]);
    for answer in asked_everywhere(&P::EntryEq(last), store.state()) {
        assert_eq!(
            answer,
            Err(QueryExecutionFail::Conversion(archived_transaction_text(
                last, A
            )))
        );
    }

    assert_eq!(archived_heights(store.state(), first), [None; 4]);
    for answer in asked_everywhere(&P::EntryEq(first), store.state()) {
        assert_eq!(answer, Ok(1));
    }
    let view = store.state().view();
    let filter = CompoundPredicate::from_committed_tx_predicate(P::EntryEq(first));
    let found = execute_transactions_fixture(&filter, &view)
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(*found[0].block_hash(), store.hash(A + 1));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_filter_whose_hashes_the_library_dropped_is_refused_and_not_empty() {
    let (store, history) = AdoptedTairaStore::with_history();
    let view = store.state().view();
    let old = entrypoint(history.archived);
    // One list holds 1,024 values at most, each of them once.
    let too_many = std::iter::once(old)
        .chain((0..1_024_u32).map(|seed| {
            HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(seed.to_le_bytes()))
        }))
        .collect::<Vec<_>>();
    for entry_in in [too_many, vec![old, old]] {
        let filter = CompoundPredicate::from_filters(CommittedTxFilters {
            entry_in,
            ..CommittedTxFilters::default()
        });
        assert_eq!(filter.committed_tx_predicate(), Some(&P::Const(false)));
        let error = execute_transactions_fixture(&filter, &view)
            .map(Iterator::count)
            .unwrap_err();
        assert!(
            matches!(&error, QueryExecutionFail::Conversion(text)
                if text.contains("could hide an archived transaction")),
            "{error:?}"
        );
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_filter_that_only_excludes_an_old_hash_is_an_ordinary_list() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    let view = store.state().view();
    for (shape, rows) in [
        (P::EntryNe(old), 3),
        (P::EntryNin(vec![old]), 3),
        (not(P::EntryEq(old)), 3),
        (not(P::EntryIn(vec![old, new])), 2),
        (P::EntryNin(vec![old, new]), 2),
        (P::BlockNe(store.hash(2)), 3),
        (not(P::BlockIn(vec![store.hash(1), store.hash(A + 1)])), 2),
    ] {
        assert_eq!(asked(&shape, &view), Ok(rows), "{shape:?}");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn readable_transactions_are_answered_in_every_shape() {
    let (store, history) = AdoptedTairaStore::with_history();
    let view = store.state().view();
    let new = entrypoint(history.transfer);
    let tip = *execute_transactions_fixture(&CompoundPredicate::PASS, &view)
        .unwrap()
        .next()
        .unwrap()
        .entrypoint_hash();
    assert_ne!(tip, new);
    for (shape, rows) in [
        (P::EntryIn(vec![new, tip]), 2),
        (P::Or(vec![P::EntryEq(new), P::EntryEq(tip)]), 2),
        (not(P::EntryNe(new)), 1),
        (P::BlockEq(store.hash(A + 2)), 1),
        // A hash that no block holds yet adds no row and hides none.
        (P::EntryIn(vec![new, unknown(1)]), 1),
        (P::Or(vec![P::EntryEq(unknown(1)), P::EntryEq(tip)]), 1),
        (not(P::EntryNe(unknown(1))), 0),
        // The transaction is readable, so a second condition that it fails is no secret.
        (P::And(vec![P::EntryEq(new), P::ResultEq(false)]), 0),
        (P::And(vec![P::EntryEq(new), P::EntryEq(tip)]), 0),
    ] {
        assert_eq!(asked(&shape, &view), Ok(rows), "{shape:?}");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn every_shape_that_asks_for_an_old_block_is_refused_by_its_height() {
    let (store, history) = AdoptedTairaStore::with_history();
    let view = store.state().view();
    let (old, new) = (store.hash(2), entrypoint(history.transfer));
    for shape in [
        P::BlockEq(old),
        P::BlockIn(vec![store.hash(A + 2), old]),
        P::And(vec![P::BlockEq(old), P::EntryEq(new)]),
        P::And(vec![P::BlockEq(old), P::TsIn(vec![1, 2])]),
        P::Or(vec![P::BlockEq(old), P::EntryEq(new)]),
        not(P::BlockNe(old)),
        not(P::BlockNin(vec![old])),
    ] {
        assert_eq!(
            asked(&shape, &view),
            Err(QueryExecutionFail::Conversion(archived_text(2))),
            "{shape:?}"
        );
    }
    // The committed hashes of every height are known, so an unknown block is an empty answer.
    let nowhere = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"unknown"));
    assert_eq!(asked(&P::BlockEq(nowhere), &view), Ok(0));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_old_hash_is_refused_before_the_first_row_of_the_first_page() {
    let (store, history) = AdoptedTairaStore::with_history();
    let view = store.state().view();
    let either = CompoundPredicate::from_committed_tx_predicate(P::EntryIn(vec![
        entrypoint(history.transfer),
        entrypoint(history.archived),
    ]));
    let mut rows = 0;
    // A page of one row would stop at the new transaction and never reach the end.
    let error = visit_committed_transactions(
        &view,
        &either,
        TransactionHistoryAnchor::capture(&view),
        None,
        1 << 20,
        |_, _| Ok(()),
        |_, _, _| {
            rows += 1;
            Ok(ControlFlow::Break(()))
        },
    )
    .unwrap_err();
    assert!(
        matches!(&error, QueryExecutionFail::Conversion(text) if text.contains(&entrypoint(history.archived).to_string())),
        "{error:?}"
    );
    assert_eq!(rows, 0);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_partial_index_gives_the_same_answer_as_a_complete_one() {
    let (store, history) = AdoptedTairaStore::with_history();
    let (old, new) = (entrypoint(history.archived), entrypoint(history.transfer));
    let shapes = [
        P::EntryEq(new),
        P::EntryIn(vec![new, old]),
        P::Or(vec![P::EntryEq(new), P::EntryEq(old)]),
        P::EntryNe(old),
        P::EntryEq(unknown(1)),
    ];
    let answers = |store: &AdoptedTairaStore| {
        let view = store.state().view();
        shapes
            .iter()
            .map(|shape| asked(shape, &view))
            .collect::<Vec<_>>()
    };
    assert!(
        store
            .kura()
            .get_block_heights_by_entrypoint_hash(new)
            .is_some()
    );
    let complete = answers(&store);
    assert_eq!(complete[0], Ok(1));
    assert!(complete[1].is_err() && complete[2].is_err());
    assert_eq!(complete[4], Ok(0));
    store
        .kura()
        .mark_transaction_entrypoint_index_incomplete(index(A + 2).get(), index(A + 3).get());
    assert_eq!(store.kura().get_block_heights_by_entrypoint_hash(new), None);
    assert_eq!(answers(&store), complete);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn block_and_header_lists_start_at_the_first_current_block() {
    let store = AdoptedTairaStore::new(3, 3);
    let view = store.state().view();
    let expected = [store.hash(A + 3), store.hash(A + 2), store.hash(A + 1)];
    let blocks = ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|block: SignedBlock| block.hash())
        .collect::<Vec<_>>();
    assert_eq!(blocks, expected);
    let headers = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|header: BlockHeader| header.hash())
        .collect::<Vec<_>>();
    assert_eq!(headers, expected);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_exact_old_block_is_refused_for_good_and_not_called_unavailable() {
    let store = AdoptedTairaStore::new(3, 3);
    let view = store.state().view();
    let refused = |filter: CompoundPredicate<SignedBlock>| {
        ValidQuery::execute(FindBlocks, filter, &view)
            .map(Iterator::count)
            .unwrap_err()
    };
    for error in [
        refused(CompoundPredicate::<SignedBlock>::build(|p| {
            p.equals("height", 2_u64)
        })),
        // One old and one current height.
        refused(CompoundPredicate::<SignedBlock>::build(|p| {
            p.in_values("height", [A + 1, 2])
        })),
        refused(CompoundPredicate::<SignedBlock>::build(|p| {
            p.equals("hash", store.hash(2))
        })),
        ValidQuery::execute(
            FindBlockHeaders,
            CompoundPredicate::<BlockHeader>::build(|p| p.equals("height", 2_u64)),
            &view,
        )
        .map(Iterator::count)
        .unwrap_err(),
    ] {
        assert!(
            matches!(&error, ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(text)) if *text == archived_text(2)),
            "{error:?}"
        );
    }
    let current = CompoundPredicate::<SignedBlock>::build(|p| p.equals("height", A + 1));
    let blocks = ValidQuery::execute(FindBlocks, current, &view)
        .unwrap()
        .map(|block: SignedBlock| block.hash())
        .collect::<Vec<_>>();
    assert_eq!(blocks, [store.hash(A + 1)]);
}

#[test]
fn a_network_without_a_boundary_keeps_every_answer() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let view = chain.state().view();
    let expected = [chain.committed(2).block_hash(), chain.genesis().hash()];
    let blocks = ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|block: SignedBlock| block.hash())
        .collect::<Vec<_>>();
    assert_eq!(blocks, expected);
    let headers = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|header: BlockHeader| header.hash())
        .collect::<Vec<_>>();
    assert_eq!(headers, expected);

    let listed = execute_transactions_fixture(&CompoundPredicate::PASS, &view)
        .unwrap()
        .collect::<Vec<_>>();
    assert!(
        listed
            .iter()
            .any(|transaction| *transaction.block_hash() == chain.genesis().hash()),
        "the list still reaches genesis"
    );
    drop(view);
    let in_genesis = listed
        .iter()
        .filter(|transaction| *transaction.block_hash() == chain.genesis().hash())
        .map(|transaction| *transaction.entrypoint_hash())
        .collect::<Vec<_>>();
    let first = in_genesis[0];
    // An unknown transaction is an empty answer there, as before.
    let either = P::Or(vec![
        P::EntryEq(unknown(1)),
        P::BlockEq(chain.genesis().hash()),
    ]);
    for (shape, rows) in [
        (P::EntryEq(first), 1),
        (P::EntryEq(unknown(1)), 0),
        (either, in_genesis.len()),
        (P::Const(false), 0),
    ] {
        for answer in asked_everywhere(&shape, chain.state()) {
            assert_eq!(answer, Ok(rows), "{shape:?}");
        }
    }
    // State's table holds genesis, but no height is archived there.
    assert_eq!(
        chain.state().committed_entrypoint_height(&first),
        Some(NonZeroUsize::MIN)
    );
    for hash in [first, unknown(1)] {
        assert_eq!(archived_heights(chain.state(), hash), [None; 4]);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_strict_scan_indexes_every_current_transaction_and_no_archived_one() {
    // The fixture installs the index that the strict startup scan of its journal builds.
    let (store, history) = AdoptedTairaStore::with_history();
    let heights = |hash| {
        store
            .kura()
            .get_block_heights_by_entrypoint_hash(entrypoint(hash))
            .expect("the archived heights do not make the index partial")
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(heights(history.transfer), [index(A + 2)]);
    // Only State's own table knows the old transaction.
    assert!(heights(history.archived).is_empty());
}
