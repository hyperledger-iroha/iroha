//! Tests covering `json_from_map_key` fast-path validation and duplicate detection.

use std::collections::HashMap;

use norito::json::{self, JsonDeserialize};

fn assert_message_error(error: json::Error, expected: &str) {
    match error {
        json::Error::Message(message) => assert_eq!(message, expected),
        other => panic!("expected message error, got {other:?}"),
    }
}

fn duplicate_field(error: json::Error) -> String {
    match error {
        json::Error::DuplicateField { field } => field,
        other => panic!("expected duplicate-field error, got {other:?}"),
    }
}

#[test]
fn json_map_key_fast_path_rejects_invalid_keys() {
    let invalid = norito::json!({ "truthy": 1 });
    let err = HashMap::<bool, u32>::json_from_value(&invalid).expect_err("expected bool rejection");
    assert_message_error(err, "expected bool");

    let err = json::from_json::<HashMap<bool, u32>>(r#"{"truthy":1}"#)
        .expect_err("parser path should reject invalid bool keys");
    assert_message_error(err, "expected bool");
    let dup = norito::json!({ "1": 0, "01": 1 });
    let err = HashMap::<u64, u32>::json_from_value(&dup)
        .expect_err("duplicate numeric keys should be rejected");
    let field = duplicate_field(err);
    assert!(
        field == "1" || field == "01",
        "unexpected duplicate key: {field}"
    );

    let err = json::from_json::<HashMap<u64, u32>>(r#"{"1":0,"01":1}"#)
        .expect_err("parser path should detect duplicate numeric keys");
    assert_eq!(duplicate_field(err), "01");
}

#[test]
fn json_map_key_rejects_invalid_numeric_keys() {
    let invalid = norito::json!({ "not_an_int": 1 });
    let err = HashMap::<u64, u32>::json_from_value(&invalid)
        .expect_err("value path should reject non-numeric map keys");
    assert_message_error(err, "expected u64");

    let err = json::from_json::<HashMap<u64, u32>>(r#"{"not_an_int":1}"#)
        .expect_err("parser path should reject non-numeric map keys");
    assert_message_error(err, "expected u64");
}

#[test]
fn json_map_key_rejects_negative_numbers() {
    let invalid = norito::json!({ "-1": 1 });
    let err = HashMap::<u64, u32>::json_from_value(&invalid)
        .expect_err("value path should reject negative keys for unsigned map");
    assert_message_error(err, "expected u64");

    let err = json::from_json::<HashMap<u64, u32>>(r#"{"-1":1}"#)
        .expect_err("parser path should reject negative keys for unsigned map");
    assert_message_error(err, "expected u64");
}

#[test]
fn json_set_fast_path_rejects_duplicates() {
    let dup = norito::json!([1, 1]);
    let err = std::collections::HashSet::<u32>::json_from_value(&dup)
        .expect_err("value path should reject duplicate set elements");
    assert_message_error(err, "duplicate element in set");

    let err = json::from_json::<std::collections::HashSet<u32>>(r#"[1,1]"#)
        .expect_err("parser path should reject duplicate set elements");
    assert_message_error(err, "duplicate element in set");
}

#[test]
fn json_btreeset_fast_path_rejects_duplicates() {
    let dup = norito::json!([1, 1]);
    let err = std::collections::BTreeSet::<u32>::json_from_value(&dup)
        .expect_err("value path should reject duplicate BTreeSet elements");
    assert_message_error(err, "duplicate element in set");

    let err = json::from_json::<std::collections::BTreeSet<u32>>(r#"[1,1]"#)
        .expect_err("parser path should reject duplicate BTreeSet elements");
    assert_message_error(err, "duplicate element in set");
}

#[test]
fn json_map_bool_duplicate_detection() {
    let err = json::from_json::<HashMap<bool, u32>>(r#"{"true":0,"true":1}"#)
        .expect_err("parser path should detect duplicate bool keys");
    assert_eq!(duplicate_field(err), "true");
}

#[test]
fn json_btreemap_duplicate_detection() {
    let dup = norito::json!({ "1": 0, "01": 1 });
    let err = std::collections::BTreeMap::<u64, u32>::json_from_value(&dup)
        .expect_err("value path should reject duplicate numeric keys");
    let field = duplicate_field(err);
    assert!(field == "1" || field == "01");

    let err = json::from_json::<std::collections::BTreeMap<u64, u32>>(r#"{"1":0,"01":1}"#)
        .expect_err("parser path should detect duplicate numeric keys");
    assert_eq!(duplicate_field(err), "01");
}

#[test]
fn json_map_key_rejects_numeric_overflow() {
    let overflow = norito::json!({ "300": 1 });
    let err = HashMap::<u8, u32>::json_from_value(&overflow)
        .expect_err("value path should reject u8 overflow");
    assert_message_error(err, "u8 overflow");

    let err = json::from_json::<HashMap<u8, u32>>(r#"{"300":1}"#)
        .expect_err("parser path should reject u8 overflow");
    assert_message_error(err, "u8 overflow");
}

#[test]
fn json_map_key_rejects_nonzero_zero_key() {
    let zeroish = norito::json!({ "0": 1 });
    let err = HashMap::<core::num::NonZeroU32, u32>::json_from_value(&zeroish)
        .expect_err("value path should reject zero for NonZero keys");
    assert_message_error(err, "expected non-zero u32");

    let err = json::from_json::<HashMap<core::num::NonZeroU32, u32>>(r#"{"0":1}"#)
        .expect_err("parser path should reject zero for NonZero keys");
    assert_message_error(err, "expected non-zero u32");
}

#[test]
fn bool_map_key_rejects_non_bool_inputs() {
    for key in ["", "truthy", "False", "0", "yes", " true "] {
        let mut map = norito::json::Map::new();
        map.insert(key.to_owned(), norito::json!(1));
        let value = norito::json::Value::Object(map);

        let err = HashMap::<bool, u8>::json_from_value(&value)
            .expect_err("value path should reject non-bool keys");
        assert_message_error(err, "expected bool");

        let json_text = norito::json::to_json(&value).expect("serialize test map");
        let err = json::from_json::<HashMap<bool, u8>>(&json_text)
            .expect_err("parser path should reject non-bool keys");
        assert_message_error(err, "expected bool");
    }
}

#[test]
fn hashset_rejects_duplicate_elements_for_deterministic_values() {
    for value in [0_u32, 1, 42, u32::MAX] {
        let arr = norito::json!([value, value]);
        let err = std::collections::HashSet::<u32>::json_from_value(&arr)
            .expect_err("value path should reject duplicate set elements");
        assert_message_error(err, "duplicate element in set");

        let json_text = norito::json::to_json(&arr).expect("serialize duplicate set");
        let err = json::from_json::<std::collections::HashSet<u32>>(&json_text)
            .expect_err("parser path should reject duplicate set elements");
        assert_message_error(err, "duplicate element in set");
    }
}

#[test]
fn btreeset_rejects_duplicate_elements_for_deterministic_values() {
    for value in [0_u32, 1, 42, u32::MAX] {
        let arr = norito::json!([value, value]);
        let err = std::collections::BTreeSet::<u32>::json_from_value(&arr)
            .expect_err("value path should reject duplicate BTreeSet elements");
        assert_message_error(err, "duplicate element in set");

        let json_text = norito::json::to_json(&arr).expect("serialize duplicate set");
        let err = json::from_json::<std::collections::BTreeSet<u32>>(&json_text)
            .expect_err("parser path should reject duplicate BTreeSet elements");
        assert_message_error(err, "duplicate element in set");
    }
}

#[test]
fn numeric_duplicate_strings_canonicalise_for_deterministic_values() {
    for (value, pad) in [(0_u64, 1_usize), (1, 2), (42, 3), (u64::MAX, 4)] {
        let canonical = value.to_string();
        let padded = format!("{:0width$}", value, width = canonical.len() + pad);
        assert_ne!(canonical, padded);

        let mut map = norito::json::Map::new();
        map.insert(canonical.clone(), norito::json!(0));
        map.insert(padded.clone(), norito::json!(1));
        let json_map = norito::json::Value::Object(map);

        let err = HashMap::<u64, u32>::json_from_value(&json_map)
            .expect_err("value path should reject duplicate numeric key encodings");
        let field = duplicate_field(err);
        assert!(
            field == canonical || field == padded,
            "unexpected duplicate field: {field}"
        );

        let json_text = norito::json::to_json(&json_map).expect("serialize duplicate numeric map");
        let err = json::from_json::<HashMap<u64, u32>>(&json_text)
            .expect_err("parser path should reject duplicate numeric key encodings");
        let field = duplicate_field(err);
        assert!(
            field == canonical || field == padded,
            "unexpected duplicate field: {field}"
        );
    }
}

#[test]
fn numeric_map_keys_roundtrip_for_deterministic_values() {
    for values in [
        Vec::new(),
        vec![0_u64],
        vec![1, 1, 2, 3, 3],
        vec![u64::MAX, 0, 42, u64::MAX],
    ] {
        use std::collections::HashSet;

        let mut seen = HashSet::new();
        let mut json_map = norito::json::Map::new();
        for v in values {
            if seen.insert(v) {
                json_map.insert(v.to_string(), norito::json!(v));
            }
        }

        let value = norito::json::Value::Object(json_map.clone());
        let parsed = HashMap::<u64, u64>::json_from_value(&value)
            .expect("value path should decode canonical numeric keys");
        assert_eq!(parsed.len(), json_map.len());
        for (k, v) in &parsed {
            let expected = json_map
                .get(&k.to_string())
                .and_then(|val| val.as_u64())
                .expect("stored numeric value");
            assert_eq!(expected, *v);
        }

        let json_text = norito::json::to_json(&value).expect("serialize numeric map");
        let parsed_from_str = json::from_json::<HashMap<u64, u64>>(&json_text)
            .expect("parser path should decode canonical numeric keys");
        assert_eq!(parsed_from_str, parsed);
    }
}
