//! Native carrier and cached event page parity, visibility and cursors.
use super::*;
use iroha_core::sumeragi::certified_chain::AdoptedTairaStore;
use iroha_torii_shared::list_query::field;

fn prepare_events(query: &ListQuery) -> collections::Prepared<'_> {
    collections::prepare(&specs::CONTRACT_EVENTS, "", query, &collection_limits()).unwrap()
}

#[tokio::test]
async fn cached_events_match_native_pages_and_recheck_reader_visibility() {
    let (store, _history) = AdoptedTairaStore::with_history();
    let state = store.state();
    let query = ListQuery::new().limit(10);
    let prepared = prepare_events(&query);
    let allowed = DataspaceReadVisibility::all_for_tests();
    let denied = DataspaceReadVisibility::new(std::collections::BTreeSet::new(), false);
    let page = |visibility| {
        HistoryProducerOwner::for_test()
            .scope(|| contract_emission_page(state, &prepared, visibility))
            .unwrap()
    };
    let native = page(&allowed);
    assert_eq!(native.items.len(), 1);
    assert!(cached_contract_event_index(state).unwrap().is_none());

    let index = HistoryProducerOwner::for_test()
        .scope(|| contract_event_index_snapshot(state))
        .unwrap();
    // Hold our own snapshot so concurrent tests publishing another fixture
    // cannot make the parity assertion silently compare two native walks.
    let cached = |visibility| {
        let reads = HistoryVisibilityReads::new(Arc::clone(state));
        let result = indexed_contract_emission_page(&prepared, &index.items, 4, 6, |row| {
            reads.allows_contract_event(visibility, row)
        });
        reads.finish().unwrap();
        result.unwrap()
    };
    assert_eq!(cached(&allowed), native);
    assert_eq!(page(&allowed), native);
    let hidden = cached(&denied);
    assert!(hidden.items.is_empty());
    assert_eq!(hidden.next_cursor, None);
    assert_eq!(hidden.total, None);
    assert_eq!(page(&denied), hidden);
}

#[tokio::test]
async fn indexed_cursor_seeks_inside_an_output_without_exposing_hidden_coordinates() {
    let (store, _history) = AdoptedTairaStore::with_history();
    let index = HistoryProducerOwner::for_test()
        .scope(|| contract_event_index_snapshot(store.state()))
        .unwrap();
    // Synthetic coordinates exercise the seek independently of source authorization.
    let event = |height, emission, kind: &str| {
        let mut projection = index.items[0].clone();
        let row = Arc::make_mut(&mut projection.record);
        row.block_height = height;
        row.output_index = 0;
        row.emission_index = emission;
        row.event_kind = kind.to_owned();
        projection
    };
    let rows = [
        event(4, 0, "Accepted"),
        event(5, 0, "Accepted"),
        event(5, 1, "Accepted"),
        event(5, 2, "Skipped"),
        event(5, 3, "Accepted"),
        event(6, 0, "Accepted"),
    ];
    let query = ListQuery::new()
        .filter(field("event_kind").eq("Accepted"))
        .limit(1);
    let first = indexed_contract_emission_page(&prepare_events(&query), &rows, 5, 5, |row| {
        assert_eq!(row.block_height, 5);
        row.emission_index != 1
    })
    .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0]["emission_index"].as_u64(), Some(3));
    let query = query.cursor(first.next_cursor.unwrap());
    let prepared = prepare_events(&query);
    assert_eq!(prepared.resume_subrow_position(), Some((5, 0, 2)));
    let mut visited = Vec::new();
    let second = indexed_contract_emission_page(&prepared, &rows, 5, 5, |row| {
        visited.push((row.block_height, row.emission_index));
        row.emission_index != 1
    })
    .unwrap();
    assert_eq!(visited, [(5, 1), (5, 0)]);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0]["emission_index"].as_u64(), Some(0));
    assert_eq!(second.next_cursor, None);
}
