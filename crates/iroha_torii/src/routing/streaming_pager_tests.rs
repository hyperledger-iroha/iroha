use super::{
    AppCountMode, MultiSortKey, PageResult, SortKeyComponent, collect_page_linear,
    collect_page_streaming, json_page_response,
};
use std::{cell::Cell, rc::Rc};
#[test]
fn json_page_response_sets_json_content_type() {
    let page = PageResult {
        items: vec![()],
        total: Some(1),
        has_more: false,
    };
    let response = json_page_response(
        vec![norito::json::Value::from("item")],
        &page,
        AppCountMode::Exact,
    )
    .unwrap();
    assert_eq!(
        response.headers().get(axum::http::header::CONTENT_TYPE),
        Some(&axum::http::HeaderValue::from_static("application/json"))
    );
}
#[test]
fn collects_expected_page_with_limit() {
    let (items, total) = collect_page_streaming((0..10).map(|i| (i, i)), 2, Some(3), None);
    assert_eq!(total, 10);
    assert_eq!(items, vec![2, 3, 4]);
}
#[test]
fn respects_large_offset() {
    let (items, total) = collect_page_streaming((0..5).map(|i| (i, i)), 10, Some(2), None);
    assert_eq!(total, 5);
    assert!(items.is_empty());
}
#[test]
fn collects_all_when_limit_absent() {
    let (items, total) = collect_page_streaming((0..3).map(|i| (i, i)), 1, None, None);
    assert_eq!(total, 3);
    assert_eq!(items, vec![1, 2]);
}
#[test]
fn orders_multi_key_with_mixed_directions() {
    let data = vec![
        (
            MultiSortKey::new(vec![
                SortKeyComponent::asc("alpha".to_string()),
                SortKeyComponent::desc("2".to_string()),
            ]),
            "alpha-2",
        ),
        (
            MultiSortKey::new(vec![
                SortKeyComponent::asc("alpha".to_string()),
                SortKeyComponent::desc("3".to_string()),
            ]),
            "alpha-3",
        ),
        (
            MultiSortKey::new(vec![
                SortKeyComponent::asc("beta".to_string()),
                SortKeyComponent::desc("1".to_string()),
            ]),
            "beta-1",
        ),
    ];
    let (items, total) = collect_page_streaming(data, 0, None, None);
    assert_eq!(total, 3);
    assert_eq!(items, vec!["alpha-3", "alpha-2", "beta-1"]);
}
#[test]
fn preserves_insertion_order_when_keys_equal() {
    let key = MultiSortKey::new(vec![SortKeyComponent::asc("same".to_string())]);
    let data = vec![(key.clone(), 1usize), (key.clone(), 2usize), (key, 3usize)];
    let (items, _) = collect_page_streaming(data, 0, None, None);
    assert_eq!(items, vec![1, 2, 3]);
}
#[test]
fn linear_collects_expected_window() {
    let (items, total) = collect_page_linear(0..5, 1, Some(2), None);
    assert_eq!(total, 5);
    assert_eq!(items, vec![1, 2]);
}
#[test]
fn linear_respects_fetch_cap_after_page_fill() {
    let counter = Rc::new(Cell::new(0usize));
    let iter_counter = counter.clone();
    let iter = (0..10).inspect(move |_| {
        let seen = iter_counter.get();
        iter_counter.set(seen + 1);
    });
    let (items, total) = collect_page_linear(iter, 0, Some(2), Some(3));
    assert_eq!(items, vec![0, 1]);
    assert_eq!(total, 5);
    assert_eq!(counter.get(), 5);
}
