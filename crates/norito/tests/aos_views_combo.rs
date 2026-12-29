//! AoS view tests for combo shapes: (u64, &str, u32, bool) and (u64, &[u8], u32, bool).

use norito::columnar::{ADAPTIVE_TAG_AOS, view_aos_u64_str_u32_bool};

#[test]
fn aos_view_str_u32_bool() {
    let rows: Vec<(u64, &str, u32, bool)> = vec![(1, "a", 7, true), (2, "bc", 9, false)];
    let body = norito::aos::encode_rows_u64_str_u32_bool(&rows);
    let payload = crate::aos_view_test_common::tagged_payload(body, ADAPTIVE_TAG_AOS);
    let view = view_aos_u64_str_u32_bool(&payload[1..]).expect("view");
    assert_eq!(view.len(), 2);
    assert_eq!(view.id(0), 1);
    assert_eq!(view.name(0).unwrap(), "a");
    assert_eq!(view.val(0), 7);
    assert!(view.flag(0));
    assert_eq!(view.id(1), 2);
    assert_eq!(view.name(1).unwrap(), "bc");
    assert_eq!(view.val(1), 9);
    assert!(!view.flag(1));
}

#[test]
fn aos_view_bytes_u32_bool() {
    crate::aos_view_test_common::assert_bytes_u32_bool_view();
}
