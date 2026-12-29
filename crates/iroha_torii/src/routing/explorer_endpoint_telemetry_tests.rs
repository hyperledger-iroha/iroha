use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use std::sync::Arc;
fn blank_state() -> Arc<State> {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    Arc::new(State::new_for_testing(World::default(), kura, query))
}
#[tokio::test]
async fn explorer_transactions_record_ok_metrics() {
    let telemetry = MaybeTelemetry::for_tests();
    let state = blank_state();
    let before_count = telemetry
        .metrics()
        .await
        .torii_explorer_requests_total
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTIONS, "ok"])
        .get();
    let before_samples = telemetry
        .metrics()
        .await
        .torii_explorer_request_duration_seconds
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTIONS, "ok"])
        .get_sample_count();
    let response = handle_v1_explorer_transactions(
        state,
        telemetry.clone(),
        crate::explorer::ExplorerPaginationQuery {
            page: 1,
            per_page: 1,
        },
        None,
        None,
        None,
        None,
    )
    .await;
    assert!(response.is_ok());
    let after_count = telemetry
        .metrics()
        .await
        .torii_explorer_requests_total
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTIONS, "ok"])
        .get();
    let after_samples = telemetry
        .metrics()
        .await
        .torii_explorer_request_duration_seconds
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTIONS, "ok"])
        .get_sample_count();
    assert_eq!(after_count, before_count + 1);
    assert_eq!(after_samples, before_samples + 1);
}
#[tokio::test]
async fn explorer_transaction_detail_records_error_metrics() {
    let telemetry = MaybeTelemetry::for_tests();
    let state = blank_state();
    let before_count = telemetry
        .metrics()
        .await
        .torii_explorer_requests_total
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTION_DETAIL, "error"])
        .get();
    let before_samples = telemetry
        .metrics()
        .await
        .torii_explorer_request_duration_seconds
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTION_DETAIL, "error"])
        .get_sample_count();
    let response = handle_v1_explorer_transaction_detail(
        state,
        telemetry.clone(),
        "not-a-valid-hash".to_owned(),
    )
    .await;
    assert!(response.is_err());
    let after_count = telemetry
        .metrics()
        .await
        .torii_explorer_requests_total
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTION_DETAIL, "error"])
        .get();
    let after_samples = telemetry
        .metrics()
        .await
        .torii_explorer_request_duration_seconds
        .with_label_values(&[ENDPOINT_EXPLORER_TRANSACTION_DETAIL, "error"])
        .get_sample_count();
    assert_eq!(after_count, before_count + 1);
    assert_eq!(after_samples, before_samples + 1);
}
