use super::*;
use crate::filter::{FieldPath, FilterExpr};
#[test]
fn sse_filter_rejects_unknown_field() {
    let expr = FilterExpr::Eq(
        FieldPath("unknown_field".into()),
        norito::json::Value::String("nope".into()),
    );
    let err = parse_sse_filters(&expr).unwrap_err();
    assert!(err.contains("unsupported filter field"));
}
#[test]
fn sse_filter_rejects_invalid_proof_hash() {
    let expr = FilterExpr::Eq(
        FieldPath("proof_call_hash".into()),
        norito::json::Value::String("deadbeef".into()),
    );
    let err = parse_sse_filters(&expr).unwrap_err();
    assert!(err.contains("proof_call_hash"));
}
#[test]
fn sse_filter_rejects_incompatible_and() {
    let expr = FilterExpr::And(vec![
        FilterExpr::Eq(
            FieldPath("tx_status".into()),
            norito::json::Value::String("Queued".into()),
        ),
        FilterExpr::Eq(
            FieldPath("block_status".into()),
            norito::json::Value::String("Committed".into()),
        ),
    ]);
    let err = parse_sse_filters(&expr).unwrap_err();
    assert_eq!(err, "filter does not match any SSE events");
}
#[test]
fn sse_filter_accepts_proof_only_filter() {
    let expr = FilterExpr::Eq(
        FieldPath("proof_backend".into()),
        norito::json::Value::String("halo2/ipa".into()),
    );
    let spec = parse_sse_filters(&expr).unwrap();
    assert!(spec.filters.is_none());
    assert_eq!(spec.proof_backend.unwrap(), vec!["halo2/ipa".to_string()]);
}
#[test]
fn sse_filter_params_rejects_invalid_json() {
    let err = parse_sse_filter_params(Some("not-json")).unwrap_err();
    let _ = err;
}
#[test]
fn sse_handler_rejects_invalid_filter() {
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(1).0;
    let params = EventsSseParams {
        filter: Some("not-json".to_string()),
    };
    let res = handle_v1_events_sse(events, crate::NoritoQuery(params));
    assert!(res.is_err());
}
