//! JSON derive coverage for enums using tag/content encoding.
use norito::json;
#[derive(Debug, PartialEq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(tag = "kind", content = "payload", no_fast_from_json)]
enum Message {
    Ping,
    Data(u32),
    Pair(u32, bool),
    Record { id: u32, label: Option<String> },
}
#[derive(Debug, PartialEq, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(tag = "type", content = "body", no_fast_from_json)]
enum Renamed {
    #[norito(rename = "pong")]
    Pong,
    #[norito(rename = "data")]
    Data(u64),
}
#[test]
fn message_roundtrip() {
    let cases = [
        Message::Ping,
        Message::Data(7),
        Message::Pair(3, true),
        Message::Record {
            id: 42,
            label: Some("iroha".into()),
        },
    ];
    for case in cases {
        let json = json::to_json(&case).expect("serialize enum");
        let decoded: Message = json::from_json(&json).expect("deserialize enum");
        assert_eq!(decoded, case);
    }
}
#[test]
fn renamed_variants() {
    let value = Renamed::Data(10);
    let json = json::to_json(&value).expect("serialize renamed");
    assert_eq!(json, "{\"type\":\"data\",\"body\":10}");
    let decoded: Renamed =
        json::from_json("{\"type\":\"pong\",\"body\":null}").expect("deserialize renamed");
    assert_eq!(decoded, Renamed::Pong);
}

#[test]
fn tagged_fields_borrow_the_payload_and_preserve_the_enclosing_cursor() {
    let input = r#"[ { "p\u0061yload": [3, true], "extra": {"nested":[null]}, "kind": "Pa\u0069r" }, {"kind":"Ping","payload":null} ]"#;
    let mut parser = json::Parser::new(input);
    parser.expect(b'[').unwrap();
    let (tag, raw) = parser
        .parse_tagged_fields("kind", "payload", false)
        .unwrap();
    assert_eq!(tag, "Pair");
    assert_eq!(raw, "[3, true]");
    assert_eq!(
        raw.as_ptr(),
        input[input.find("[3, true]").unwrap()..].as_ptr()
    );
    parser.expect(b',').unwrap();
    assert_eq!(
        <Message as json::JsonDeserialize>::json_deserialize(&mut parser).unwrap(),
        Message::Ping
    );
    parser.expect(b']').unwrap();
    parser.finish_document().unwrap();
}

#[test]
fn tagged_envelope_errors_keep_field_and_payload_precedence() {
    let error = |input| json::from_json::<Message>(input).unwrap_err();
    assert!(matches!(error("{}"), json::Error::Message(msg) if msg == "missing `kind` field"));
    assert!(matches!(
        error(r#"{"kind":"unknown"}"#), json::Error::MissingField { field } if field == "payload"
    ));
    assert!(matches!(
        error(r#"{"kind":"unknown","payload":true}"#),
        json::Error::Message(msg) if msg == "unknown JSON enum variant"
    ));
    assert!(matches!(
        error(r#"{"payload":true,"kind":"Ping"}"#),
        json::Error::ExpectedNull { byte: 0, .. }
    ));
    assert!(matches!(
        error(r#"{"kind":"Ping","kind":false,"payload":0}"#),
        json::Error::DuplicateField { field } if field == "kind"
    ));
    assert!(matches!(
        error(r#"{"payload":false,"p\u0061yload":[],"kind":"Ping"}"#),
        json::Error::DuplicateField { field } if field == "payload"
    ));
    let mut parser = json::Parser::new(r#"{"extra":true}"#);
    assert!(matches!(
        parser.parse_tagged_fields("kind", "payload", true),
        Err(json::Error::UnknownField { field }) if field == "extra"
    ));
}

#[test]
fn unit_variant_checks_the_whole_payload_with_its_own_positions() {
    assert!(json::Parser::parse_unit_variant(" \n null \t", "Ping").is_ok());
    assert!(matches!(
        json::Parser::parse_unit_variant(" false", "Ping"),
        Err(json::Error::ExpectedNull { byte: 1, .. })
    ));
    assert!(matches!(
        json::Parser::parse_unit_variant("null false", "Ping"),
        Err(json::Error::Message(msg)) if msg == "unexpected content for unit variant `Ping`"
    ));
}

#[test]
fn tagged_envelope_preflights_entries_before_dispatching_any_field() {
    use norito::core::{DecodeLimits, DecodeResourceError, with_decode_limits_scope};

    let input = r#"{"kind":false,"payload":null}"#;
    let limits = DecodeLimits::new(1, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    let error = with_decode_limits_scope(limits, || json::from_json::<Message>(input)).unwrap_err();
    assert_eq!(
        error.into_core_error().decode_resource_error(),
        Some(DecodeResourceError::SequenceLengthExceeded {
            length: 2,
            limit: 1
        })
    );
}

#[test]
fn tagged_variant_headers_and_payload_shapes_match_in_both_writers() {
    #[derive(norito::JsonSerialize)]
    #[norito(tag = "kind", content = "data")]
    enum Event {
        #[norito(rename = "say\"hi")]
        Unit,
        EmptyTuple(),
        EmptyObject {},
        Tuple(bool, u8, u8),
        Named {
            out: u8,
            first: bool,
        },
    }
    let cases = [
        (Event::Unit, r#"{"kind":"say\"hi","data":null}"#),
        (Event::EmptyTuple(), r#"{"kind":"EmptyTuple","data":null}"#),
        (Event::EmptyObject {}, r#"{"kind":"EmptyObject","data":{}}"#),
        (
            Event::Tuple(true, 2, 3),
            r#"{"kind":"Tuple","data":[true,2,3]}"#,
        ),
        (
            Event::Named {
                out: 5,
                first: true,
            },
            r#"{"kind":"Named","data":{"out":5,"first":true}}"#,
        ),
    ];
    for (value, expected) in cases {
        assert_eq!(json::to_json(&value).unwrap(), expected);
        assert_eq!(
            json::to_json_bounded(&value, expected.len()).unwrap(),
            expected
        );
    }
}
