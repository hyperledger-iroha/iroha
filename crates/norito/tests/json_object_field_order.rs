//! Fixed JSON schema metadata follows the same field rules as the writer.

#![cfg(feature = "json")]

use norito::json::{BoundedJsonError, FastJsonWrite, JsonSerialize, JsonWriteSink};

#[derive(norito::derive::JsonSerialize)]
#[norito(rename_all = "camelCase")]
struct Fixed {
    first_field: u8,
    #[norito(skip)]
    omitted: String,
    #[norito(rename = "exact_name")]
    last_field: bool,
}

#[test]
fn fixed_order_matches_emitted_keys_and_needs_no_value() {
    assert_eq!(
        Fixed::json_object_field_order(),
        Some(["firstField", "exact_name"].as_slice())
    );
    let value = Fixed {
        first_field: 7,
        omitted: "this skipped data must not appear in JSON".into(),
        last_field: true,
    };
    let mut encoded = String::new();
    value.json_serialize(&mut encoded);
    assert_eq!(encoded, r#"{"firstField":7,"exact_name":true}"#);
    assert_eq!(value.omitted, "this skipped data must not appear in JSON");
}

#[derive(norito::derive::JsonSerialize)]
struct Conditional {
    #[norito(skip_serializing_if = "Option::is_none")]
    value: Option<u8>,
}

#[derive(norito::derive::JsonSerialize)]
struct Flattened {
    #[norito(flatten)]
    values: std::collections::BTreeMap<String, u8>,
}

#[test]
fn dynamic_objects_do_not_claim_a_fixed_schema() {
    assert_eq!(Conditional::json_object_field_order(), None);
    assert_eq!(Flattened::json_object_field_order(), None);
}

#[test]
fn named_fields_preserve_each_fallible_sink_append() {
    #[derive(Debug, PartialEq)]
    enum Write<'a> {
        Char(char),
        Text(&'a str),
    }
    use Write::{Char, Text};

    struct ExpectedWrites<'a>(&'a [Write<'a>]);
    impl ExpectedWrites<'_> {
        fn accept(&mut self, write: Write<'_>) -> Result<(), BoundedJsonError> {
            let (next, rest) = self.0.split_first().ok_or(BoundedJsonError::BodyTooLarge)?;
            assert_eq!(next, &write);
            self.0 = rest;
            Ok(())
        }
    }
    impl JsonWriteSink for ExpectedWrites<'_> {
        fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
            self.accept(Char(value))
        }
        fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
            self.accept(Text(value))
        }
    }

    let record = Fixed {
        first_field: 7,
        omitted: String::new(),
        last_field: true,
    };
    let writes = [
        Char('{'),
        Char('"'),
        Text("firstField"),
        Text("\":"),
        Text("7"),
        Char(','),
        Char('"'),
        Text("exact_name"),
        Text("\":"),
        Text("true"),
        Char('}'),
    ];
    for limit in 0..=writes.len() {
        let mut sink = ExpectedWrites(&writes[..limit]);
        let result = record.json_serialize_to(&mut sink);
        assert_eq!(result.is_ok(), limit == writes.len());
        if limit < writes.len() {
            assert_eq!(result, Err(BoundedJsonError::BodyTooLarge));
        }
        assert!(sink.0.is_empty());
    }
}

#[test]
fn conditional_fields_only_separate_fields_actually_written() {
    #[derive(norito::derive::JsonSerialize)]
    struct Dynamic {
        #[norito(skip_serializing_if = "Option::is_none")]
        first: Option<u8>,
        tail: bool,
    }
    for (first, expected) in [
        (None, r#"{"tail":true}"#),
        (Some(9), r#"{"first":9,"tail":true}"#),
    ] {
        let record = Dynamic { first, tail: true };
        assert_eq!(norito::json::to_json(&record).unwrap(), expected);
        assert_eq!(
            norito::json::to_json_bounded(&record, expected.len()).unwrap(),
            expected
        );
    }
}

#[test]
fn ordinary_and_custom_named_fields_use_their_own_writers_in_order() {
    mod special {
        use super::*;

        pub fn serialize(_: &u8, output: &mut String) {
            output.push_str("11");
        }

        pub fn serialize_bounded(
            _: &u8,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            output.push_str("22")
        }
    }

    #[derive(norito::derive::JsonSerialize)]
    #[norito(tag = "kind", content = "data")]
    enum Event {
        Item {
            first: u8,
            #[norito(json = "special")]
            middle: u8,
            last: u8,
        },
    }
    let value = Event::Item {
        first: 1,
        middle: 2,
        last: 3,
    };
    let ordinary = r#"{"kind":"Item","data":{"first":1,"middle":11,"last":3}}"#;
    let checked = r#"{"kind":"Item","data":{"first":1,"middle":22,"last":3}}"#;
    assert_eq!(norito::json::to_json(&value).unwrap(), ordinary);
    assert_eq!(
        norito::json::to_json_bounded(&value, checked.len()).unwrap(),
        checked
    );
    assert_eq!(
        norito::json::to_json_bounded(&value, checked.len() - 1),
        Err(BoundedJsonError::BodyTooLarge)
    );
}

#[test]
fn flattened_fields_share_separator_state_with_the_next_named_field() {
    #[derive(norito::derive::JsonSerialize)]
    struct Record {
        #[norito(flatten)]
        values: std::collections::BTreeMap<String, u8>,
        tail: bool,
    }
    for (values, expected) in [
        (Default::default(), r#"{"tail":true}"#),
        (
            [("a".into(), 1), ("b".into(), 2)].into(),
            r#"{"a":1,"b":2,"tail":true}"#,
        ),
    ] {
        let record = Record { values, tail: true };
        assert_eq!(norito::json::to_json(&record).unwrap(), expected);
        assert_eq!(
            norito::json::to_json_bounded(&record, expected.len()),
            Err(BoundedJsonError::Unsupported)
        );
    }
}

#[test]
fn an_unsized_field_keeps_its_ordinary_and_checked_writer() {
    struct DifferentWriters;
    impl JsonSerialize for DifferentWriters {
        fn json_serialize(&self, output: &mut String) {
            output.push_str("11");
        }

        fn json_serialize_to(
            &self,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            output.push_str("22")
        }
    }

    #[derive(norito::derive::JsonSerialize)]
    struct Record<T: ?Sized> {
        value: T,
    }

    let record = Record {
        value: DifferentWriters,
    };
    let erased: &Record<dyn JsonSerialize> = &record;
    let mut ordinary = String::new();
    erased.write_json(&mut ordinary);
    assert_eq!(ordinary, r#"{"value":11}"#);

    let expected = r#"{"value":22}"#;
    assert_eq!(
        norito::json::to_json_bounded(&record, expected.len()).unwrap(),
        expected
    );
    assert_eq!(
        norito::json::to_json_bounded(&record, expected.len() - 1),
        Err(BoundedJsonError::BodyTooLarge),
    );
}
