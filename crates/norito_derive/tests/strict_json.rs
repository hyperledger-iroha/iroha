//! Runtime coverage for strict Norito JSON derives.
use norito::json::JsonDeserialize as _;
use norito::json::{self, Arena, Error, FastFromJson, TapeWalker};
use norito_derive::{JsonDeserialize, JsonSerialize};
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictInner {
    value: u32,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictGeneric<'a, 'arena, '__norito_json, '__norito_arena, T, const N: usize> {
    value: T,
    #[norito(skip)]
    marker: core::marker::PhantomData<(
        &'a (),
        &'arena (),
        &'__norito_json (),
        &'__norito_arena (),
        [u8; N],
    )>,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictEmpty {}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictOuter {
    child: StrictInner,
    children: Vec<StrictInner>,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
struct Permissive {
    value: u32,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictOptional {
    optional: Option<u32>,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
struct RequiredOptional {
    #[norito(required)]
    optional: Option<u32>,
}
macro_rules! required_record {
    ($name:ident, $derive:path, $ty:ty) => {
        #[derive(Debug, PartialEq, Eq, $derive)]
        struct $name {
            #[norito(required)]
            required: $ty,
            optional: $ty,
        }
    };
}
required_record!(MacroRequiredOptional, JsonDeserialize, Option<u32>);
required_record!(
    FastMacroRequiredOptional,
    norito_derive::FastJson,
    ::core::option::Option<u32>
);
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
struct FlattenedFields {
    label: String,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct StrictFlattened {
    id: u32,
    #[norito(flatten)]
    fields: FlattenedFields,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
struct RequiredWithFlatten {
    #[norito(required)]
    optional: Option<u32>,
    #[norito(flatten)]
    fields: FlattenedFields,
}
#[derive(Debug, PartialEq, Eq, norito_derive::FastJson)]
struct FastRequiredOptional {
    #[norito(required)]
    optional: Option<u32>,
}
#[derive(Debug, PartialEq, Eq, norito_derive::FastJson)]
struct FastRenamedRequired {
    #[norito(rename = "wire_value")]
    value: u32,
}
#[derive(Debug, PartialEq, Eq, norito_derive::FastJson)]
struct FastRequiredWithFlatten {
    #[norito(required)]
    optional: Option<u32>,
    #[norito(flatten)]
    fields: FlattenedFields,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(tag = "kind", content = "payload", deny_unknown_fields)]
enum StrictEvent {
    Unit,
    Record { id: u32 },
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(tag = "kind", content = "payload")]
enum RequiredEvent {
    Record {
        #[norito(required)]
        optional: Option<u32>,
    },
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(
    tag = "kind",
    content = "payload",
    rename_all = "SCREAMING_SNAKE_CASE",
    deny_unknown_fields
)]
enum RenamedVariants {
    FirstCase {
        plain_field: u32,
        #[norito(rename = "explicitName")]
        renamed_field: u32,
    },
}
fn decode_fast<'a, T: FastFromJson<'a>>(input: &'a str) -> Result<T, norito::Error> {
    let mut walker = TapeWalker::new(input);
    let mut arena = Arena::new();
    T::parse(&mut walker, &mut arena)
}

#[test]
fn string_writer_and_tape_reader_preserve_nested_strict_values() {
    use norito::json::FastJsonWrite as _;

    let value = StrictOuter {
        child: StrictInner { value: 7 },
        children: vec![StrictInner { value: 11 }],
    };
    let mut output = String::from("prefix:");
    value.write_json(&mut output);
    let written = output.strip_prefix("prefix:").unwrap();
    assert_eq!(
        written,
        r#"{"child":{"value":7},"children":[{"value":11}]}"#
    );
    assert_eq!(decode_fast::<StrictOuter>(written).unwrap(), value);
    let unknown = written.replace(r#""value":11"#, r#""value":11,"extra":0"#);
    assert!(decode_fast::<StrictOuter>(&unknown).is_err());
}

fn assert_missing_field(error: impl core::fmt::Display, field: &str) {
    let message = error.to_string();
    assert!(
        message.contains(&format!("missing field `{field}`")),
        "unexpected error: {message}"
    );
}
fn assert_structured_missing_field(error: Error, expected: &str) {
    match error {
        Error::MissingField { field } => assert_eq!(field, expected),
        other => panic!("expected missing field `{expected}`, got {other:?}"),
    }
}
fn assert_fast_structured_missing_field(error: norito::Error, expected: &str) {
    match error {
        norito::Error::Json(Error::MissingField { field }) => assert_eq!(field, expected),
        other => panic!("expected missing field `{expected}`, got {other:?}"),
    }
}
fn assert_unknown_field(error: Error, expected: &str) {
    match error {
        Error::UnknownField { field } => assert_eq!(field, expected),
        other => panic!("expected unknown field `{expected}`, got {other:?}"),
    }
}
fn assert_duplicate_field(error: Error, expected: &str) {
    match error {
        Error::DuplicateField { field } => assert_eq!(field, expected),
        other => panic!("expected duplicate field `{expected}`, got {other:?}"),
    }
}
#[test]
fn generic_json_fallback_preserves_roundtrip_and_closed_schema() {
    type Envelope = StrictGeneric<'static, 'static, 'static, 'static, StrictInner, 4>;
    let value = Envelope {
        value: StrictInner { value: 7 },
        marker: core::marker::PhantomData,
    };
    let text = json::to_json(&value).expect("serialize generic strict envelope");
    assert_eq!(
        json::from_slice::<Envelope>(text.as_bytes()).unwrap(),
        value
    );
    assert_eq!(decode_fast::<Envelope>(&text).unwrap(), value);
    for (input, expected) in [
        (r#"{}"#, "missing field `value`"),
        (
            r#"{"value":{"value":7},"future":1}"#,
            "unknown field `future`",
        ),
        (
            r#"{"value":{"value":7},"value":{"value":8}}"#,
            "duplicate field `value`",
        ),
        (
            r#"{"value":{"value":7,"future":1}}"#,
            "unknown field `future`",
        ),
    ] {
        let ordinary = json::from_slice::<Envelope>(input.as_bytes()).unwrap_err();
        let fast = decode_fast::<Envelope>(input).unwrap_err();
        assert!(ordinary.to_string().contains(expected), "{ordinary}");
        assert!(fast.to_string().contains(expected), "{fast}");
    }
}
#[test]
fn named_struct_rejects_unknown_fields_without_changing_permissive_default() {
    let error = json::from_slice::<StrictInner>(br#"{"value":1,"future":2}"#)
        .expect_err("strict struct must reject unknown field");
    assert_unknown_field(error, "future");
    let permissive = json::from_slice::<Permissive>(br#"{"value":1,"future":2}"#)
        .expect("unannotated struct remains permissive");
    assert_eq!(permissive, Permissive { value: 1 });
}
#[test]
fn empty_named_struct_accepts_only_an_empty_object() {
    assert_eq!(
        json::from_slice::<StrictEmpty>(br#"{}"#).expect("empty strict object"),
        StrictEmpty {}
    );
    assert_eq!(
        json::to_json(&StrictEmpty {}).expect("serialize empty strict object"),
        "{}"
    );
    let error = json::from_slice::<StrictEmpty>(br#"{"retired":true}"#)
        .expect_err("empty strict object must reject every field");
    assert_unknown_field(error, "retired");
}

#[test]
fn object_fields_keep_borrowed_and_escaped_keys_at_the_enclosing_cursor() {
    let input = r#"[{"plain":{"v\u0061lue":7},"e\u0073caped":{}},false]"#;
    let mut parser = json::Parser::new(input);
    parser.expect(b'[').unwrap();
    let mut count = 0;
    parser
        .visit_object_fields(&mut |parser, key| {
            match key {
                json::KeyRef::Borrowed("plain") => {
                    assert_eq!(count, 0);
                    assert_eq!(StrictInner::json_deserialize(parser)?.value, 7);
                }
                json::KeyRef::Owned(key) if key == "escaped" => {
                    assert_eq!(count, 1);
                    StrictEmpty::json_deserialize(parser)?;
                }
                key => panic!("unexpected key {}", key.as_str()),
            }
            count += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(parser.input_from_pos(), ",false]");

    let input = r#"{"child":{"value":1,"v\u0061lue":false},"children":[]}"#;
    let mut parser = json::Parser::new(input);
    assert_duplicate_field(
        StrictOuter::json_deserialize(&mut parser).unwrap_err(),
        "value",
    );
    assert_eq!(parser.input_from_pos(), r#"false},"children":[]}"#);
}

#[test]
#[allow(non_upper_case_globals)]
fn named_decode_allows_a_const_parameter_named_like_the_first_field_flag() {
    #[derive(JsonDeserialize)]
    struct Record<const __norito_first: bool> {
        value: u8,
    }

    let record = json::from_json::<Record<true>>(r#"{"value":7}"#).unwrap();
    assert_eq!(record.value, 7);
}

#[test]
fn wide_objects_dispatch_exact_names_before_decoding_the_value() {
    #[derive(Debug, PartialEq, JsonDeserialize)]
    #[norito(deny_unknown_fields)]
    struct Wide {
        z: u8,
        ab: u8,
        #[norito(rename = "π")]
        pi: u8,
        #[norito(rename = "")]
        empty: u8,
        abc: u8,
        a: u8,
        b: u8,
        aa: u8,
    }

    let input = r#"{"\u03c0":3,"":4,"aa":8,"ab":2,"a":6,"abc":5,"z":1,"b":7}"#;
    assert_eq!(
        json::from_json::<Wide>(input).unwrap(),
        Wide {
            z: 1,
            ab: 2,
            pi: 3,
            empty: 4,
            abc: 5,
            a: 6,
            b: 7,
            aa: 8
        }
    );
    for unknown in ["aaa", "abcd", "zz"] {
        let input = format!(r#"{{"{unknown}":false}}"#);
        assert_unknown_field(json::from_json::<Wide>(&input).unwrap_err(), unknown);
    }
    let mut parser = json::Parser::new(r#"{"ab":1,"a\u0062":false}"#);
    assert_duplicate_field(Wide::json_deserialize(&mut parser).unwrap_err(), "ab");
    assert_eq!(parser.input_from_pos(), "false}");
}

#[test]
fn indexed_duplicate_checks_span_words_and_precede_custom_decoding() {
    mod counted {
        use core::sync::atomic::{AtomicUsize, Ordering};
        use norito::json::{Error, JsonDeserialize, Parser};

        pub(super) static CALLS: AtomicUsize = AtomicUsize::new(0);
        pub(super) fn deserialize(parser: &mut Parser<'_>) -> Result<u8, Error> {
            CALLS.fetch_add(1, Ordering::Relaxed);
            u8::json_deserialize(parser)
        }
    }

    macro_rules! record {
        ($($name:ident),+) => {
            #[derive(Debug, JsonDeserialize)]
            struct Record {
                $(#[norito(default)] $name: u8,)+
                #[norito(default, with = "counted")] last: u8,
            }
            impl Record {
                fn total(&self) -> u8 { self.last $(+ self.$name)+ }
            }
        };
    }
    record!(
        a00, a01, a02, a03, a04, a05, a06, a07, a08, a09, a10, a11, a12, a13, a14, a15, a16, a17,
        a18, a19, a20, a21, a22, a23, a24, a25, a26, a27, a28, a29, a30, a31, a32, a33, a34, a35,
        a36, a37, a38, a39, a40, a41, a42, a43, a44, a45, a46, a47, a48, a49, a50, a51, a52, a53,
        a54, a55, a56, a57, a58, a59, a60, a61, a62, a63
    );
    let value = json::from_json::<Record>(r#"{"a63":1,"last":2,"a00":3}"#).unwrap();
    assert_eq!(value.total(), 6);
    for key in ["a00", "a63", "last"] {
        let input = format!(r#"{{"last":1,"a00":2,"unknown":[],"a63":3,"{key}":false}}"#);
        let mut parser = json::Parser::new(&input);
        assert_duplicate_field(Record::json_deserialize(&mut parser).unwrap_err(), key);
        assert_eq!(parser.input_from_pos(), "false}");
    }
    assert_eq!(
        counted::CALLS.load(core::sync::atomic::Ordering::Relaxed),
        4
    );
}

#[test]
fn indexed_fields_resume_after_unknown_missing_and_out_of_order_names() {
    #[derive(Debug, PartialEq, JsonDeserialize)]
    struct Wide {
        #[norito(rename = "π")]
        first: u8,
        #[norito(rename = "π", default)]
        shadowed: u8,
        b: u8,
        c: u8,
        #[norito(default)]
        d: u8,
        e: u8,
        f: u8,
        g: u8,
    }
    let expected = Wide {
        first: 1,
        shadowed: 0,
        b: 2,
        c: 3,
        d: 0,
        e: 5,
        f: 6,
        g: 7,
    };
    for input in [
        r#"{"π":1,"future":{"π":99},"b":2,"c":3,"e":5,"f":6,"g":7}"#,
        r#"{"g":7,"e":5,"f":6,"future":[],"\u03c0":1,"b":2,"c":3}"#,
    ] {
        assert_eq!(json::from_json::<Wide>(input).unwrap(), expected);
    }
    let mut parser = json::Parser::new(r#"{"π":1,"future":[],"\u03c0":false}"#);
    assert_duplicate_field(Wide::json_deserialize(&mut parser).unwrap_err(), "π");
    assert_eq!(parser.input_from_pos(), "false}");
}

#[test]
fn unit_enum_validates_payload_after_resolving_the_tag() {
    #[derive(Debug, PartialEq, JsonDeserialize)]
    #[norito(tag = "kind", content = "payload")]
    enum Unit {
        Alpha,
        #[norito(rename = "β")]
        Beta,
    }
    assert_eq!(
        json::from_json::<Unit>(r#"{"kind":"Alpha","payload":null}"#).unwrap(),
        Unit::Alpha
    );
    assert_eq!(
        json::from_json::<Unit>(r#"{"payload": null ,"kind":"\u03b2"}"#).unwrap(),
        Unit::Beta
    );
    assert!(matches!(
        json::from_json::<Unit>(r#"{"kind":"β","payload":true}"#),
        Err(Error::ExpectedNull { .. })
    ));
    assert!(
        matches!(json::from_json::<Unit>(r#"{"kind":"other","payload":true}"#),
        Err(Error::Message(text)) if text == "unknown JSON enum variant")
    );
}

#[test]
fn unit_tags_follow_declaration_order_with_explicit_discriminants() {
    #[derive(Debug, PartialEq, JsonDeserialize)]
    #[repr(u16)]
    #[norito(tag = "kind", content = "payload")]
    enum Unit {
        #[norito(rename = "shared")]
        First = 65535,
        Other = 0,
        #[norito(rename = "shared")]
        Shadowed = 1,
        Last = 2,
    }
    for (tag, expected) in [
        ("shared", Unit::First),
        ("Other", Unit::Other),
        ("Last", Unit::Last),
    ] {
        let input = format!(r#"{{"kind":"{tag}","payload":null}}"#);
        assert_eq!(json::from_json::<Unit>(&input).unwrap(), expected);
    }
    assert_ne!(Unit::First, Unit::Shadowed);
}

#[test]
fn unit_variant_constructor_allows_a_caller_named_str() {
    use std::ffi::CStr as str;
    #[derive(Debug, PartialEq, JsonDeserialize)]
    #[norito(tag = "kind", content = "payload")]
    enum Unit {
        Alpha,
    }
    let input: &str = c"{\"kind\":\"Alpha\",\"payload\":null}";
    assert_eq!(
        json::from_json::<Unit>(input.to_str().unwrap()).unwrap(),
        Unit::Alpha
    );
}

#[test]
fn malformed_unit_payload_does_not_drop_an_unaccepted_enum() {
    use core::sync::atomic::{AtomicUsize, Ordering};

    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[derive(JsonDeserialize)]
    #[norito(tag = "kind", content = "payload")]
    enum Unit {
        Alpha,
        Beta,
    }
    impl Drop for Unit {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    for kind in ["Alpha", "Beta", "Unknown"] {
        let input = format!(r#"{{"kind":"{kind}","payload":false}}"#);
        assert!(json::from_json::<Unit>(&input).is_err());
        assert_eq!(DROPS.load(Ordering::Relaxed), 0);
    }
    let value = json::from_json::<Unit>(r#"{"kind":"Beta","payload":null}"#).unwrap();
    assert_eq!(DROPS.load(Ordering::Relaxed), 0);
    drop(value);
    assert_eq!(DROPS.load(Ordering::Relaxed), 1);
}

#[test]
fn plain_unicode_key_borrows_the_original_utf8_after_a_nonzero_start() {
    let text = r#"π"long field λ name" : 0"#;
    let (key, suffix) = {
        let mut parser = json::Parser::new_at(text, "π".len());
        let key = parser.parse_key().unwrap();
        (key, parser.input_from_pos())
    };
    let json::KeyRef::Borrowed(key) = key else {
        panic!("unescaped key should be borrowed");
    };
    assert_eq!(key, "long field λ name");
    assert_eq!(key.as_ptr(), text["π\"".len()..].as_ptr());
    assert_eq!(suffix, " 0");
}

#[test]
fn strict_empty_objects_preflight_before_reporting_the_first_unknown_field() {
    use norito::core::{DecodeLimits, DecodeResourceError, with_decode_limits_scope};

    let mut parser = json::Parser::new(r#" {"unknown":0,"other":1}"#);
    let limits = DecodeLimits::new(1, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    let error = with_decode_limits_scope(limits, || StrictEmpty::json_deserialize(&mut parser))
        .unwrap_err();
    assert_eq!(
        error.into_core_error().decode_resource_error(),
        Some(DecodeResourceError::SequenceLengthExceeded {
            length: 2,
            limit: 1
        })
    );
    assert_eq!(parser.position(), 1);

    let input = r#" {"unknown":0,"other":?}"#;
    let mut parser = json::Parser::new(input);
    assert!(matches!(
        StrictEmpty::json_deserialize(&mut parser),
        Err(Error::UnexpectedCharacter { found: json::UnexpectedToken::Char('?'), byte, .. })
            if byte == input.find('?').unwrap()
    ));
    assert_eq!(parser.position(), 1);

    let mut parser = json::Parser::new(r#"{"\u0075nknown": 0,}"#);
    assert_unknown_field(
        StrictEmpty::json_deserialize(&mut parser).unwrap_err(),
        "unknown",
    );
    assert_eq!(parser.input_from_pos(), " 0,}");
}

#[test]
fn object_delimiter_errors_point_to_the_value_left_by_a_custom_decoder() {
    mod digit {
        use norito::json::{Error, Parser};

        pub(super) fn deserialize(parser: &mut Parser<'_>) -> Result<u8, Error> {
            parser.expect(b'1')?;
            Ok(1)
        }
    }
    #[derive(Debug, JsonDeserialize)]
    struct Record {
        #[norito(with = "digit")]
        number: u8,
    }

    assert_eq!(
        json::from_json::<Record>(r#"{"number":1}"#).unwrap().number,
        1
    );
    let mut parser = json::Parser::new("{\n\"number\":12}");
    assert!(matches!(
        Record::json_deserialize(&mut parser),
        Err(Error::UnexpectedCharacter {
            found: json::UnexpectedToken::Char('2'),
            byte: 12,
            line: 2,
            col: 11
        })
    ));
    assert_eq!(parser.input_from_pos(), "2}");
}

#[test]
fn tagged_unit_enum_requires_explicit_content_member() {
    let canonical = json::from_slice::<StrictEvent>(br#"{"kind":"Unit","payload":null}"#)
        .expect("explicit unit payload");
    assert_eq!(canonical, StrictEvent::Unit);
    let error = json::from_slice::<StrictEvent>(br#"{"kind":"Unit"}"#)
        .expect_err("unit enum content must not be inferred");
    assert_structured_missing_field(error, "payload");
}
#[test]
fn strictness_applies_to_nested_objects_and_array_elements() {
    for input in [
        br#"{"child":{"value":1,"future":2},"children":[]}"#.as_slice(),
        br#"{"child":{"value":1},"children":[{"value":2,"future":3}]}"#.as_slice(),
    ] {
        let error = json::from_slice::<StrictOuter>(input)
            .expect_err("nested strict struct must reject unknown field");
        assert_unknown_field(error, "future");
    }
}
#[test]
fn strict_struct_keeps_optional_absence_and_explicit_null_semantics() {
    assert_eq!(
        json::from_slice::<StrictOptional>(br#"{}"#).expect("omitted option"),
        StrictOptional { optional: None }
    );
    assert_eq!(
        json::from_slice::<StrictOptional>(br#"{"optional":null}"#).expect("explicit null option"),
        StrictOptional { optional: None }
    );
}
#[test]
fn required_fields_report_the_first_absent_wire_key_in_declaration_order() {
    #[derive(Debug, JsonDeserialize)]
    #[norito(no_fast_from_json)]
    struct Record {
        #[norito(required, rename = "left")]
        first: Option<String>,
        #[norito(rename = "right")]
        second: String,
    }

    for (input, missing) in [(r#"{}"#, "left"), (r#"{"left":null}"#, "right")] {
        assert_structured_missing_field(json::from_json::<Record>(input).unwrap_err(), missing);
    }
    let record: Record = json::from_json(r#"{"right":"value","left":null}"#).unwrap();
    assert_eq!(record.first, None);
    assert_eq!(record.second, "value");
}

#[test]
fn derived_missing_fields_remain_structured_on_every_object_decode_path() {
    assert_structured_missing_field(
        json::from_slice::<StrictInner>(br#"{}"#).expect_err("direct omission must reject"),
        "value",
    );
    let empty: json::Value = json::from_slice(br#"{}"#).expect("empty JSON object");
    assert_structured_missing_field(
        json::from_value::<StrictInner>(empty).expect_err("value omission must reject"),
        "value",
    );
    assert_structured_missing_field(
        json::from_str::<RequiredWithFlatten>(r#"{"label":"known"}"#)
            .expect_err("flatten omission must reject"),
        "optional",
    );
    assert_fast_structured_missing_field(
        decode_fast::<FastRequiredOptional>(r#"{}"#).expect_err("fast omission must reject"),
        "optional",
    );
    assert_fast_structured_missing_field(
        decode_fast::<FastRenamedRequired>(r#"{}"#).expect_err("renamed fast omission must reject"),
        "wire_value",
    );
    assert_fast_structured_missing_field(
        decode_fast::<FastRequiredWithFlatten>(r#"{"label":"known"}"#)
            .expect_err("fast flatten omission must reject"),
        "optional",
    );
    assert_structured_missing_field(
        json::from_str::<RequiredEvent>(r#"{"kind":"Record","payload":{}}"#)
            .expect_err("enum omission must reject"),
        "optional",
    );
    assert_fast_structured_missing_field(
        decode_fast::<RequiredEvent>(r#"{"kind":"Record","payload":{}}"#)
            .expect_err("fast enum omission must reject"),
        "optional",
    );
}
#[test]
fn macro_forwarded_option_types_preserve_required_keys_and_explicit_null() {
    for (input, required) in [
        (r#"{"required":null}"#, None),
        (r#"{"required":7}"#, Some(7)),
    ] {
        let expected = MacroRequiredOptional {
            required,
            optional: None,
        };
        assert_eq!(
            json::from_str::<MacroRequiredOptional>(input).unwrap(),
            expected
        );
        assert_eq!(
            json::from_json_fast::<MacroRequiredOptional>(input).unwrap(),
            expected
        );
        assert_eq!(
            decode_fast::<FastMacroRequiredOptional>(input).unwrap(),
            FastMacroRequiredOptional {
                required,
                optional: None,
            }
        );
    }
    assert_structured_missing_field(
        json::from_str::<MacroRequiredOptional>(r#"{}"#)
            .expect_err("macro-forwarded required key cannot be omitted"),
        "required",
    );
    assert_missing_field(
        json::from_json_fast::<MacroRequiredOptional>(r#"{}"#)
            .expect_err("fallback macro-forwarded required key cannot be omitted"),
        "required",
    );
    assert_fast_structured_missing_field(
        decode_fast::<FastMacroRequiredOptional>(r#"{}"#)
            .expect_err("fast macro-forwarded required key cannot be omitted"),
        "required",
    );
}
#[test]
fn required_option_distinguishes_omission_from_explicit_null_on_normal_and_fallback_paths() {
    let expected = RequiredOptional { optional: None };
    assert_eq!(
        json::from_slice::<RequiredOptional>(br#"{"optional":null}"#)
            .expect("explicit null on normal path"),
        expected
    );
    assert_missing_field(
        json::from_slice::<RequiredOptional>(br#"{}"#).expect_err("omission must reject"),
        "optional",
    );
    assert_eq!(
        json::from_json_fast::<RequiredOptional>(r#"{"optional":null}"#)
            .expect("explicit null on fallback fast path"),
        expected
    );
    assert_missing_field(
        json::from_json_fast::<RequiredOptional>(r#"{}"#)
            .expect_err("fallback omission must reject"),
        "optional",
    );
}
#[test]
fn required_option_is_enforced_by_direct_fast_and_flatten_paths() {
    assert_eq!(
        decode_fast::<FastRequiredOptional>(r#"{"optional":null}"#)
            .expect("explicit null on direct fast path"),
        FastRequiredOptional { optional: None }
    );
    assert_missing_field(
        decode_fast::<FastRequiredOptional>(r#"{}"#).expect_err("fast omission must reject"),
        "optional",
    );
    let normal = r#"{"optional":null,"label":"known"}"#;
    assert_eq!(
        json::from_str::<RequiredWithFlatten>(normal).expect("normal flatten path"),
        RequiredWithFlatten {
            optional: None,
            fields: FlattenedFields {
                label: "known".to_owned(),
            },
        }
    );
    assert_missing_field(
        json::from_str::<RequiredWithFlatten>(r#"{"label":"known"}"#)
            .expect_err("normal flatten omission must reject"),
        "optional",
    );
    assert_eq!(
        decode_fast::<FastRequiredWithFlatten>(normal).expect("fast flatten path"),
        FastRequiredWithFlatten {
            optional: None,
            fields: FlattenedFields {
                label: "known".to_owned(),
            },
        }
    );
    assert_missing_field(
        decode_fast::<FastRequiredWithFlatten>(r#"{"label":"known"}"#)
            .expect_err("fast flatten omission must reject"),
        "optional",
    );
}
#[test]
fn required_option_is_enforced_in_tagged_enum_named_fields() {
    let explicit = r#"{"kind":"Record","payload":{"optional":null}}"#;
    assert_eq!(
        json::from_str::<RequiredEvent>(explicit).expect("normal enum explicit null"),
        RequiredEvent::Record { optional: None }
    );
    assert_missing_field(
        json::from_str::<RequiredEvent>(r#"{"kind":"Record","payload":{}}"#)
            .expect_err("normal enum omission must reject"),
        "optional",
    );
    assert_eq!(
        decode_fast::<RequiredEvent>(explicit).expect("fast enum explicit null"),
        RequiredEvent::Record { optional: None }
    );
    assert_missing_field(
        decode_fast::<RequiredEvent>(r#"{"kind":"Record","payload":{}}"#)
            .expect_err("fast enum omission must reject"),
        "optional",
    );
}
#[test]
fn strict_flatten_rejects_fields_not_consumed_by_flattened_value() {
    let decoded = json::from_slice::<StrictFlattened>(br#"{"id":7,"label":"known"}"#)
        .expect("known flattened fields");
    assert_eq!(
        decoded,
        StrictFlattened {
            id: 7,
            fields: FlattenedFields {
                label: "known".to_owned(),
            },
        }
    );
    let error =
        json::from_slice::<StrictFlattened>(br#"{"id":7,"label":"known","unclaimed":true}"#)
            .expect_err("unclaimed flattened field must reject");
    assert_unknown_field(error, "unclaimed");
}
#[test]
fn tagged_enum_rejects_unknown_envelope_and_variant_fields() {
    let direct_envelope =
        json::from_json::<StrictEvent>(r#"{"kind":"Unit","payload":null,"future":false}"#)
            .expect_err("strict enum envelope must reject unknown field on direct parser path");
    assert_unknown_field(direct_envelope, "future");
    let envelope =
        json::from_slice::<StrictEvent>(br#"{"kind":"Unit","payload":null,"future":false}"#)
            .expect_err("strict enum envelope must reject unknown field");
    assert_unknown_field(envelope, "future");
    let payload =
        json::from_slice::<StrictEvent>(br#"{"kind":"Record","payload":{"id":1,"future":false}}"#)
            .expect_err("strict enum payload must reject unknown field");
    assert_unknown_field(payload, "future");
}
#[test]
fn enum_rename_all_names_variants_and_leaves_their_fields_alone() {
    let value = RenamedVariants::FirstCase {
        plain_field: 1,
        renamed_field: 2,
    };
    let text = r#"{"kind":"FIRST_CASE","payload":{"plain_field":1,"explicitName":2}}"#;
    assert_eq!(json::to_json(&value).expect("write"), text);
    assert_eq!(json::from_json::<RenamedVariants>(text).unwrap(), value);
    assert_eq!(decode_fast::<RenamedVariants>(text).unwrap(), value);
    let renamed = r#"{"kind":"FIRST_CASE","payload":{"PLAIN_FIELD":1,"explicitName":2}}"#;
    assert_unknown_field(
        json::from_json::<RenamedVariants>(renamed).expect_err("the container rule must not apply"),
        "PLAIN_FIELD",
    );
}
#[test]
fn tagged_enum_rejects_duplicate_tag_and_content_on_direct_parser_path() {
    let duplicate_tag =
        json::from_json::<StrictEvent>(r#"{"kind":"Unit","kind":"Unit","payload":null}"#)
            .expect_err("duplicate tag must reject");
    assert_duplicate_field(duplicate_tag, "kind");
    let duplicate_content =
        json::from_json::<StrictEvent>(r#"{"kind":"Unit","payload":null,"payload":null}"#)
            .expect_err("duplicate content must reject");
    assert_duplicate_field(duplicate_content, "payload");
}
#[test]
fn value_conversion_path_enforces_unknown_fields() {
    let value: json::Value =
        json::from_slice(br#"{"value":1,"future":2}"#).expect("generic JSON value");
    let error = json::from_value::<StrictInner>(value)
        .expect_err("strict json_from_value must reject unknown field");
    assert_unknown_field(error, "future");
}
#[test]
fn preparse_rejects_escaped_duplicate_keys_recursively() {
    let error =
        json::from_slice::<StrictOuter>(br#"{"child":{"value":1,"\u0076alue":2},"children":[]}"#)
            .expect_err("escaped duplicate key must reject before typed decode");
    assert_duplicate_field(error, "value");
}

// This type deliberately has no JSON traits: the helper must own both directions and the
// derive must not add a default JsonDeserialize bound for the named enum field.
#[derive(Debug, PartialEq, Eq)]
struct HelperBytes([u8; 4]);

mod helper_bytes {
    use super::HelperBytes;
    use norito::json::{self, JsonDeserialize as _, JsonSerialize as _};

    pub(super) fn serialize(value: &HelperBytes, out: &mut String) {
        value.0.to_vec().json_serialize(out);
    }

    pub(super) fn serialize_bounded(
        value: &HelperBytes,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        value.0.to_vec().json_serialize_to(out)
    }

    pub(super) fn deserialize(parser: &mut json::Parser<'_>) -> Result<HelperBytes, json::Error> {
        let bytes = Vec::<u8>::json_deserialize(parser)?;
        let bytes = bytes.try_into().map_err(|_: Vec<u8>| {
            json::Error::Message("expected exactly four helper bytes".into())
        })?;
        Ok(HelperBytes(bytes))
    }
}

#[test]
fn named_fields_track_presence_per_key_before_decoding_a_duplicate() {
    #[derive(Debug, PartialEq, Eq, JsonDeserialize)]
    struct Record {
        #[norito(rename = "wire")]
        first: Option<u32>,
        second: Option<u32>,
        #[norito(with = "helper_bytes")]
        bytes: HelperBytes,
    }

    let input = r#"{"second":7,"bytes":[1,2,3,4],"wire":null}"#;
    assert_eq!(
        Record::json_deserialize(&mut json::Parser::new(input)).unwrap(),
        Record {
            first: None,
            second: Some(7),
            bytes: HelperBytes([1, 2, 3, 4]),
        },
    );
    for (input, key) in [
        (r#"{"wire":null,"\u0077ire":false}"#, "wire"),
        (r#"{"bytes":[1,2,3,4],"bytes":false}"#, "bytes"),
    ] {
        let mut parser = json::Parser::new(input);
        assert_duplicate_field(Record::json_deserialize(&mut parser).unwrap_err(), key);
        assert_eq!(parser.input_from_pos(), "false}");
    }
}

#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(tag = "kind", content = "payload", deny_unknown_fields)]
enum StrictHelperEvent {
    Combined {
        #[norito(json = "helper_bytes")]
        bytes: HelperBytes,
    },
    Separate {
        #[norito(
            with = "helper_bytes",
            bounded_with = "helper_bytes::serialize_bounded"
        )]
        bytes: HelperBytes,
    },
}

#[test]
fn named_enum_helpers_roundtrip_without_default_field_traits_and_remain_strict() {
    for (kind, value) in [
        (
            "Combined",
            StrictHelperEvent::Combined {
                bytes: HelperBytes([1, 2, 3, 4]),
            },
        ),
        (
            "Separate",
            StrictHelperEvent::Separate {
                bytes: HelperBytes([1, 2, 3, 4]),
            },
        ),
    ] {
        let expected = format!(r#"{{"kind":"{kind}","payload":{{"bytes":[1,2,3,4]}}}}"#);
        assert_eq!(json::to_json(&value).unwrap(), expected);
        assert_eq!(
            json::to_json_bounded(&value, expected.len()).unwrap(),
            expected
        );
        assert!(json::to_json_bounded(&value, expected.len() - 1).is_err());
        assert_eq!(
            json::from_str::<StrictHelperEvent>(&expected).unwrap(),
            value
        );
        assert_eq!(decode_fast::<StrictHelperEvent>(&expected).unwrap(), value);
        assert_eq!(
            json::from_slice::<StrictHelperEvent>(expected.as_bytes()).unwrap(),
            value
        );
        let parsed = json::from_str::<json::Value>(&expected).unwrap();
        assert_eq!(
            json::from_value::<StrictHelperEvent>(parsed).unwrap(),
            value
        );
        for payload in [
            r#"{}"#,
            r#"{"bytes":[1,2,3]}"#,
            r#"{"bytes":[1,2,3,4,5]}"#,
            r#"{"bytes":[1,2,3,256]}"#,
            r#"{"bytes":"01020304"}"#,
            r#"{"bytes":[1,2,3,4],"bytes":[1,2,3,4]}"#,
            r#"{"bytes":[1,2,3,4],"unexpected":true}"#,
        ] {
            let wrong = format!(r#"{{"kind":"{kind}","payload":{payload}}}"#);
            assert!(
                json::from_str::<StrictHelperEvent>(&wrong).is_err(),
                "{wrong}"
            );
            assert!(decode_fast::<StrictHelperEvent>(&wrong).is_err(), "{wrong}");
        }
        let unknown = expected.replacen('{', r#"{"unexpected":true,"#, 1);
        assert!(json::from_str::<StrictHelperEvent>(&unknown).is_err());
        assert!(decode_fast::<StrictHelperEvent>(&unknown).is_err());
    }
}

// A macro's ty fragment reaches derives as an invisible Type::Group. Both fields must retain
// Option semantics, while only the explicitly required key must be present in JSON.
macro_rules! forwarded_normal_options {
    ($name:ident, $ty:ty) => {
        #[derive(
            Debug,
            PartialEq,
            Eq,
            JsonDeserialize,
            JsonSerialize,
            norito::Encode,
            norito::Decode,
            norito::NoritoSchema,
        )]
        #[norito_schema(name = "norito_derive::strict_json::ForwardedNormalOptions")]
        #[norito(deny_unknown_fields)]
        struct $name {
            #[norito(required)]
            required: $ty,
            optional: $ty,
        }
    };
}
macro_rules! forwarded_fast_options {
    ($name:ident, $ty:ty) => {
        #[derive(Debug, PartialEq, Eq, norito_derive::FastJson)]
        #[norito(deny_unknown_fields)]
        struct $name {
            #[norito(required)]
            required: $ty,
            optional: $ty,
        }
    };
}
forwarded_normal_options!(ForwardedNormalOptions, Option<u32>);
forwarded_fast_options!(ForwardedFastOptions, Option<u32>);

#[test]
fn macro_forwarded_required_option_retains_explicit_key_on_normal_and_direct_fast_paths() {
    let expected = ForwardedNormalOptions {
        required: None,
        optional: None,
    };
    let original = r#"{"required":null}"#;
    assert_eq!(
        json::from_json::<ForwardedNormalOptions>(original).unwrap(),
        expected
    );
    assert_eq!(
        json::from_json_fast::<ForwardedNormalOptions>(original).unwrap(),
        expected
    );
    assert_eq!(
        decode_fast::<ForwardedFastOptions>(original).unwrap(),
        ForwardedFastOptions {
            required: None,
            optional: None
        }
    );
    assert_structured_missing_field(
        json::from_json::<ForwardedNormalOptions>(r#"{}"#).unwrap_err(),
        "required",
    );
    assert_missing_field(
        json::from_json_fast::<ForwardedNormalOptions>(r#"{}"#).unwrap_err(),
        "required",
    );
    assert_fast_structured_missing_field(
        decode_fast::<ForwardedFastOptions>(r#"{}"#).unwrap_err(),
        "required",
    );
    let canonical = r#"{"required":null,"optional":null}"#;
    assert_eq!(json::to_json(&expected).unwrap(), canonical);
    let bytes = norito::to_bytes(&expected).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<ForwardedNormalOptions>(&bytes).unwrap(),
        expected
    );
}

#[test]
fn macro_forwarded_optional_option_keeps_absence_null_and_values_on_both_json_paths() {
    for (original, required, optional) in [
        (r#"{"required":null}"#, None, None),
        (r#"{"required":null,"optional":null}"#, None, None),
        (r#"{"required":7}"#, Some(7), None),
        (r#"{"required":7,"optional":8}"#, Some(7), Some(8)),
    ] {
        let expected = ForwardedNormalOptions { required, optional };
        assert_eq!(
            json::from_json::<ForwardedNormalOptions>(original).unwrap(),
            expected
        );
        assert_eq!(
            json::from_json_fast::<ForwardedNormalOptions>(original).unwrap(),
            expected
        );
        assert_eq!(
            decode_fast::<ForwardedFastOptions>(original).unwrap(),
            ForwardedFastOptions { required, optional }
        );
        let bytes = norito::to_bytes(&expected).unwrap();
        assert_eq!(
            norito::decode_from_bytes::<ForwardedNormalOptions>(&bytes).unwrap(),
            expected
        );
    }
}

macro_rules! forwarded_option_record {
    ($required:ty, $optional:ty) => {
        #[derive(
            Debug,
            PartialEq,
            Eq,
            JsonDeserialize,
            JsonSerialize,
            norito_derive::FastJson,
            norito::Encode,
            norito::Decode,
            norito::NoritoSchema,
        )]
        #[norito(no_fast_from_json, deny_unknown_fields)]
        #[norito_schema(name = "norito.test.ForwardedOptionRecord")]
        struct ForwardedOptionRecord {
            #[norito(required)]
            required: $required,
            optional: $optional,
        }
    };
}
forwarded_option_record!(Option<u32>, ::core::option::Option<u32>);

#[test]
fn forwarded_macro_option_preserves_required_null_and_optional_omission_on_every_json_path() {
    for (input, expected) in [
        (
            r#"{"required":null}"#,
            ForwardedOptionRecord {
                required: None,
                optional: None,
            },
        ),
        (
            r#"{"required":7,"optional":9}"#,
            ForwardedOptionRecord {
                required: Some(7),
                optional: Some(9),
            },
        ),
    ] {
        assert_eq!(
            json::from_slice::<ForwardedOptionRecord>(input.as_bytes()).unwrap(),
            expected
        );
        assert_eq!(
            json::from_value::<ForwardedOptionRecord>(json::from_str(input).unwrap()).unwrap(),
            expected
        );
        assert_eq!(
            decode_fast::<ForwardedOptionRecord>(input).unwrap(),
            expected
        );
        let binary = norito::encode_canonical(&expected).unwrap();
        assert_eq!(
            norito::decode_canonical::<ForwardedOptionRecord>(&binary).unwrap(),
            expected
        );
        let encoded = json::to_json(&expected).unwrap();
        assert!(encoded.contains("\"required\":"));
        assert_eq!(
            json::from_str::<ForwardedOptionRecord>(&encoded).unwrap(),
            expected
        );
    }
    for input in [r#"{}"#, r#"{"optional":9}"#] {
        assert_missing_field(
            json::from_slice::<ForwardedOptionRecord>(input.as_bytes()).unwrap_err(),
            "required",
        );
        assert_missing_field(
            json::from_value::<ForwardedOptionRecord>(json::from_str(input).unwrap()).unwrap_err(),
            "required",
        );
        assert_missing_field(
            decode_fast::<ForwardedOptionRecord>(input).unwrap_err(),
            "required",
        );
    }
    for input in [
        r#"{"required":null,"required":7}"#,
        r#"{"required":null,"extra":7}"#,
    ] {
        assert!(json::from_slice::<ForwardedOptionRecord>(input.as_bytes()).is_err());
        assert!(decode_fast::<ForwardedOptionRecord>(input).is_err());
    }
}
