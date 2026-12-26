//! Wire order and escaping for collection queries and binary filters.

use super::*;
use norito::codec::{decode_adaptive, encode_adaptive};

#[test]
fn compact_query_preserves_typed_aggregate_order_and_omits_defaults() {
    assert_eq!(json::to_json(&ListQuery::default()).unwrap(), "{}");
    let query = ListQuery::new()
        .filter(field("metadata.label").eq("x\"y\\z\n雪"))
        .aggregate(AggregateSpec {
            group_by: vec!["metadata.ui-order".into()],
            metrics: vec![AggregateMetric {
                alias: "total".into(),
                r#fn: AggregateFn::Sum,
                field: Some("quantity".into()),
            }],
            having: Some(field("total").gt(1)),
        })
        .sort_by(field("total").desc())
        .sort_by(field("metadata.ui-order").asc())
        .limit(7)
        .cursor("q1_abc-DEF")
        .include_total();

    // Cursor digests depend on the typed aggregate bytes, including member order.
    let wire = concat!(
        r#"{"aggregate":{"group_by":["metadata.ui-order"],"#,
        r#""metrics":[{"alias":"total","fn":"sum","field":"quantity"}],"#,
        r#""having":{"args":["total",1],"op":"gt"}},"cursor":"q1_abc-DEF","#,
        r#""filter":{"args":["metadata.label","x\"y\\z\n雪"],"op":"eq"},"#,
        r#""include_total":true,"limit":7,"sort":["-total","metadata.`ui-order`"]}"#,
    );
    assert_eq!(json::to_json(&query).unwrap(), wire);
    assert_eq!(json::to_json_bounded(&query, wire.len()).unwrap(), wire);
    assert_eq!(json::from_json::<ListQuery>(wire).unwrap(), query);
}

#[test]
fn nested_binary_filter_matches_canonical_json_string_bytes() {
    let metadata =
        json::parse_value(r#"{"z":[-1,18446744073709551615],"a\"b":"tab\tand\\slash"}"#).unwrap();
    let filter = field("metadata.entry").eq(metadata)
        & !(field("quantity").gte(u128::MAX) | field("status").is_in(["A", "B"]));
    let canonical = json::to_json(&filter.to_json_value()).unwrap();
    let bytes = encode_adaptive(&filter);
    assert_eq!(json::to_json(&filter).unwrap(), canonical);
    assert_eq!(bytes, encode_adaptive(&canonical));
    assert_eq!(decode_adaptive::<FilterExpr>(&bytes).unwrap(), filter);
}

#[test]
fn deeply_nested_metadata_preserves_the_checked_depth_limit() {
    let nested = (0..json::MAX_JSON_VALUE_NESTING_DEPTH)
        .fold(Value::Null, |value, _| Value::Array(vec![value]));
    for filter in [
        field("metadata.entry").eq(nested.clone()),
        field("metadata.entry").is_in([nested]),
    ] {
        let ordinary = json::to_json(&filter.to_json_value()).unwrap();
        assert_eq!(json::to_json(&filter).unwrap(), ordinary);
        assert_eq!(
            json::to_json_bounded(&filter, ordinary.len()),
            Err(json::BoundedJsonError::Unsupported)
        );
    }
}
