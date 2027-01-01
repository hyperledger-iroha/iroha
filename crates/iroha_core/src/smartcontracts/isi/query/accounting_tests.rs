//! Source rows, retained keys and pagination share one exact work budget.

use iroha_data_model::domain::Domain;
use iroha_test_samples::ALICE_ID;

use super::*;

fn domains() -> Vec<Domain> {
    [Some(3), None, Some(1), Some(2)]
        .into_iter()
        .enumerate()
        .map(|(id, rank)| {
            let mut domain =
                Domain::new(DomainId::try_new(format!("accounting{id}"), "universal").unwrap())
                    .build(&ALICE_ID);
            if let Some(rank) = rank {
                domain
                    .metadata_mut()
                    .insert("rank".parse().unwrap(), Json::new(rank));
            }
            domain
        })
        .collect()
}

#[test]
fn query_charges_match_canonical_rows_and_responses_inside_another_layout() {
    use norito::core::{DecodeFlagsGuard, default_encode_flags, header_flags};

    let row = domains().remove(0);
    let bare = norito::codec::Encode::encode(&row);
    let response = QueryResponse::Singular(SingularQueryOutputBox::Domain(row.clone()));
    let frame = norito::encode_canonical(&response).unwrap();
    let bare_len = u64::try_from(bare.len()).unwrap();
    let frame_len = u64::try_from(frame.len()).unwrap();

    let _ambient = DecodeFlagsGuard::enter(default_encode_flags() ^ header_flags::COMPACT_LEN);
    let alternate = norito::to_bytes(&response).unwrap();
    assert_ne!(alternate.len(), frame.len());
    assert_eq!(bounded_bare_encoded_len(&row, bare_len), Ok(bare_len));
    assert_eq!(
        bounded_framed_encoded_len(&response, frame_len),
        Ok(frame_len)
    );
    assert_eq!(
        bounded_bare_encoded_len(&row, bare_len - 1),
        Err(Error::GasBudgetExceeded)
    );
    assert_eq!(
        bounded_framed_encoded_len(&response, frame_len - 1),
        Err(Error::GasBudgetExceeded)
    );
    let mut stats = QueryExecutionStats::default();
    let budget = Some(QueryExecutionBudget::from_weighted_limit(
        bare_len + frame_len,
        0,
        1,
    ));
    stats.record_item(&row, budget).unwrap();
    stats.record_response(&response, budget).unwrap();
    assert_eq!(stats.processed_bytes(), bare_len + frame_len);
    assert_eq!(norito::to_bytes(&response).unwrap(), alternate);
}

#[test]
fn sorted_paths_charge_each_source_once_and_retain_exact_key_byte_costs() {
    let values = domains();
    let key: Name = "rank".parse().unwrap();
    let bytes: u64 = values
        .iter()
        .map(|value| {
            bounded_bare_encoded_len(value, u64::MAX).unwrap()
                + value
                    .get_metadata_sorting_key(&key)
                    .map_or(0, |key| bounded_bare_encoded_len(key, u64::MAX).unwrap())
                + value.bounded_tiebreak_key_len(u64::MAX).unwrap()
        })
        .sum();
    // Offset + fetch selects the heap path at 3 and materialized path at 4,097.
    for fetch in [2, STREAMING_SORTED_PREFIX_LIMIT as u64] {
        let fetch = NonZeroU64::new(fetch).unwrap();
        let params = QueryParams {
            pagination: Pagination::new(Some(fetch), 1),
            sorting: iroha_data_model::query::parameters::Sorting::by_metadata_key(key.clone()),
            fetch_size: FetchSize::new(Some(fetch)),
        };
        let exact_units = 4 * 7 + bytes * 3;
        let run = |units| {
            apply_query_postprocessing_ephemeral_with_budget(
                values.clone().into_iter(),
                SelectorTuple::<Domain>::default(),
                &params,
                QueryLimits::new(fetch.get()),
                Some(QueryExecutionBudget::from_weighted_limit(units, 7, 3)),
            )
        };
        let (output, execution_stats) = run(exact_units).expect("exact source and key work fits");
        assert_eq!(execution_stats.processed_items(), 4);
        assert_eq!(execution_stats.processed_bytes(), bytes);
        let expected = [
            values[3].id.clone(),
            values[0].id.clone(),
            values[1].id.clone(),
        ];
        let QueryOutputBatchBox::Domain(batch) = output.batch.into_iter().next().unwrap() else {
            panic!("expected domain batch");
        };
        assert_eq!(
            batch
                .into_iter()
                .map(|domain| domain.id)
                .collect::<Vec<_>>(),
            expected[..usize::try_from(fetch.get()).unwrap().min(3)]
        );
        assert!(matches!(
            run(exact_units - 1),
            Err(Error::GasBudgetExceeded)
        ));
    }
}

#[test]
fn bounded_offset_charges_skipped_rows_and_the_probe_once() {
    let values = domains();
    let bytes = values
        .iter()
        .map(|value| bounded_bare_encoded_len(value, u64::MAX).unwrap())
        .sum::<u64>();
    let fetch = NonZeroU64::new(2).unwrap();
    let params = QueryParams {
        pagination: Pagination::new(None, 1),
        fetch_size: FetchSize::new(Some(fetch)),
        ..QueryParams::default()
    };
    let run = |units| {
        apply_query_postprocessing_ephemeral_with_budget(
            values.clone().into_iter(),
            SelectorTuple::<Domain>::default(),
            &params,
            QueryLimits::new(2).with_count_mode(QueryCountMode::Bounded),
            Some(QueryExecutionBudget::from_weighted_limit(units, 7, 3)),
        )
    };
    let exact_units = 4 * 7 + bytes * 3;
    let (output, execution_stats) = run(exact_units).expect("offset, page and probe fit exactly");
    assert_eq!(execution_stats.processed_items(), 4);
    assert_eq!(execution_stats.processed_bytes(), bytes);
    assert_eq!(output.remaining_items, None);
    assert!(output.has_more);
    assert!(matches!(
        run(exact_units - 1),
        Err(Error::GasBudgetExceeded)
    ));
}

#[test]
fn bounded_sort_omits_counts_on_every_page_and_preserves_has_more() {
    use crate::query::store::LiveQueryStore;

    let limits = QueryLimits::new(2).with_count_mode(QueryCountMode::Bounded);
    // Exercise the heap, the materialized fallback and a single-page limit.
    for (offset, limit, more) in [
        (1, 3, true),
        (STREAMING_SORTED_PREFIX_LIMIT, 3, true),
        (1, 2, false),
    ] {
        let mut rows = domains();
        rows.resize(offset + 3, rows[0].clone());
        let params = QueryParams {
            pagination: Pagination::new(NonZeroU64::new(limit), offset as u64),
            fetch_size: FetchSize::new(NonZeroU64::new(2)),
            sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
        };
        let selector = SelectorTuple::<Domain>::default();
        let (page, stats) = apply_query_postprocessing_ephemeral_with_budget(
            rows.clone().into_iter(),
            selector.clone(),
            &params,
            limits,
            None,
        )
        .unwrap();
        assert_eq!(stats.processed_items(), rows.len() as u64);
        assert_eq!(page.remaining_items, None);
        assert_eq!(page.has_more, more);
        assert!(page.continue_cursor.is_none());

        let store = LiveQueryStore::start_test();
        let first = handle_iter_start_stored(
            rows.into_iter(),
            selector,
            &params,
            limits,
            &store,
            &ALICE_ID,
            None,
        )
        .unwrap();
        assert_eq!(first.batch, page.batch);
        assert_eq!(first.remaining_items, None);
        assert_eq!(first.has_more, more);
        assert_eq!(first.continue_cursor.is_some(), more);
        if let Some(cursor) = first.continue_cursor {
            let last = store.handle_iter_continue(cursor, &ALICE_ID).unwrap();
            assert_eq!(last.batch.len(), 1);
            assert_eq!(last.remaining_items, None);
            assert!(!last.has_more);
            assert!(last.continue_cursor.is_none());
        }
    }
}

#[test]
fn sorted_window_preserves_count_mode_across_the_deferred_page() {
    use crate::query::store::LiveQueryStore;

    let params = QueryParams {
        pagination: Pagination::new(NonZeroU64::new(3), 1),
        fetch_size: FetchSize::new(NonZeroU64::new(2)),
        sorting: Sorting::by_metadata_key("rank".parse().unwrap()),
    };
    for (mode, first_count, last_count) in [
        (QueryCountMode::Exact, Some(1), Some(0)),
        (QueryCountMode::Bounded, None, None),
    ] {
        let prepared = prepare_ordinary_stored_sorted_start(
            domains().into_iter(),
            SelectorTuple::<Domain>::default(),
            &params,
            QueryLimits::new(2).with_count_mode(mode),
        )
        .unwrap();
        let store = LiveQueryStore::start_test();
        let first = store
            .handle_iter_start_prepared(prepared, &ALICE_ID, None)
            .unwrap();
        assert_eq!(first.remaining_items, first_count);
        assert!(first.has_more);
        let last = store
            .handle_iter_continue(first.continue_cursor.unwrap(), &ALICE_ID)
            .unwrap();
        assert_eq!(last.remaining_items, last_count);
        assert!(!last.has_more);
    }
}

#[test]
fn exact_unsorted_offset_preserves_preflight_work() {
    let initial = QueryExecutionStats {
        processed_items: 5,
        processed_bytes: 13,
    };
    let params = QueryParams {
        pagination: Pagination::new(NonZeroU64::new(2), 1),
        fetch_size: FetchSize::new(NonZeroU64::new(1)),
        ..QueryParams::default()
    };
    let (page, stats) = apply_query_postprocessing_ephemeral_with_budget_from_stats(
        domains().into_iter(),
        SelectorTuple::<Domain>::default(),
        &params,
        QueryLimits::new(1),
        None,
        initial,
    )
    .unwrap();
    assert_eq!(page.remaining_items, Some(1));
    assert_eq!(stats.processed_items(), 8);
    assert_eq!(stats.processed_bytes(), 13);
}

#[test]
fn ephemeral_postprocessing_preserves_preflight_work_and_budget() {
    for sorted in [false, true] {
        let values = domains();
        let params = QueryParams {
            pagination: Pagination::new(None, 1),
            fetch_size: FetchSize::new(NonZeroU64::new(2)),
            sorting: if sorted {
                iroha_data_model::query::parameters::Sorting::by_metadata_key(
                    "rank".parse().unwrap(),
                )
            } else {
                iroha_data_model::query::parameters::Sorting::default()
            },
        };
        let limits = QueryLimits::new(2).with_count_mode(QueryCountMode::Bounded);
        let (_, source_stats) = apply_query_postprocessing_ephemeral_with_budget(
            values.clone().into_iter(),
            SelectorTuple::<Domain>::default(),
            &params,
            limits,
            Some(QueryExecutionBudget::from_weighted_limit(u64::MAX, 1, 1)),
        )
        .expect("measure source work");
        let initial = QueryExecutionStats {
            processed_items: 5,
            processed_bytes: 13,
        };
        let exact_units = initial.processed_items
            + initial.processed_bytes
            + source_stats.processed_items
            + source_stats.processed_bytes;
        let run = |units| {
            apply_query_postprocessing_ephemeral_with_budget_from_stats(
                values.clone().into_iter(),
                SelectorTuple::<Domain>::default(),
                &params,
                limits,
                Some(QueryExecutionBudget::from_weighted_limit(units, 1, 1)),
                initial,
            )
        };
        let (_, execution_stats) = run(exact_units).expect("preflight and source work fit exactly");
        assert_eq!(
            execution_stats.processed_items,
            initial.processed_items + source_stats.processed_items
        );
        assert_eq!(
            execution_stats.processed_bytes,
            initial.processed_bytes + source_stats.processed_bytes
        );
        assert!(matches!(
            run(exact_units - 1),
            Err(Error::GasBudgetExceeded)
        ));
    }
}
