use super::{clamp_history_window, pagination_bounds};
#[test]
fn pagination_bounds_limit_zero_returns_empty() {
    let (start, end) = pagination_bounds(10, 0, Some(0), Some(5));
    assert_eq!((start, end), (0, 0));
}
#[test]
fn clamp_history_window_limit_zero_returns_empty() {
    let items = vec![3u64, 2, 1];
    let windowed = clamp_history_window(items, None, Some(0), 10, |v| *v);
    assert!(windowed.is_empty());
}
