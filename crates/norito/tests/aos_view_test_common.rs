//! Shared AoS borrowed-view fixtures.

use norito::columnar::{ADAPTIVE_TAG_AOS, view_aos_u64_bytes_u32_bool};

pub fn tagged_payload(body: Vec<u8>, tag: u8) -> Vec<u8> {
    let mut payload = Vec::with_capacity(1 + body.len());
    payload.push(tag);
    payload.extend_from_slice(&body);
    payload
}

pub fn assert_bytes_u32_bool_view() {
    let rows: Vec<(u64, &[u8], u32, bool)> =
        vec![(10, b"xx" as &[u8], 7, true), (11, b"", 9, false)];
    let body = norito::aos::encode_rows_u64_bytes_u32_bool(&rows);
    let payload = tagged_payload(body, ADAPTIVE_TAG_AOS);
    let view = view_aos_u64_bytes_u32_bool(&payload[1..]).expect("view");
    assert_eq!(view.len(), 2);
    assert_eq!(
        (view.id(0), view.data(0), view.val(0), view.flag(0)),
        (10, b"xx" as &[u8], 7, true)
    );
    assert_eq!(
        (view.id(1), view.data(1), view.val(1), view.flag(1)),
        (11, b"" as &[u8], 9, false)
    );
}
