#![cfg(feature = "json")]
//! Validate that from_json_fast_smart parses small inputs via the typed parser.

use norito::json::from_json_fast_smart;

use super::json_item_test_common::Item;

#[test]
fn smart_prefers_small_typed_parser() {
    let s = "{\"id\":1,\"name\":\"x\",\"flag\":true}";
    let it: Item = from_json_fast_smart(s).expect("parse");
    assert_eq!(
        it,
        Item {
            id: 1,
            name: "x".to_string(),
            flag: true
        }
    );
}
