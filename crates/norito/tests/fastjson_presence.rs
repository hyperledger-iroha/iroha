//! Field dispatch and presence rules for the explicit FastJson derive.
#![cfg(feature = "json")]

use norito::json::{Arena, FastFromJson, TapeWalker, from_json_fast};

#[derive(
    Debug,
    PartialEq,
    norito::derive::FastJson,
    norito::derive::FastJsonWrite,
    norito::derive::JsonDeserialize,
)]
#[norito(no_fast_from_json)]
struct Demo {
    id: u64,
    name: String,
    opt: Option<u64>,
}

#[test]
fn optional_field_defaults_to_none_when_absent() {
    let s = r#"{"id":1,"name":"x"}"#;
    let got: Demo = from_json_fast(s).expect("parse");
    assert_eq!(
        got,
        Demo {
            id: 1,
            name: "x".to_string(),
            opt: None,
        }
    );
}

#[test]
fn missing_required_field_errors() {
    let s = r#"{"id":1}"#;
    let err = from_json_fast::<Demo>(s).expect_err("should error");
    let msg = format!("{err}");
    assert!(msg.contains("missing field `name`"), "msg was: {msg}");
}

#[test]
fn duplicate_field_detection() {
    for (s, key) in [
        (r#"{"id":1,"id":2,"name":"a"}"#, "id"),
        (r#"{"id":1,"\u0069d":2,"name":"a"}"#, "id"),
        (r#"{"id":1,"name":"a","\u006fpt":null,"opt":7}"#, "opt"),
    ] {
        let err = from_json_fast::<Demo>(s).expect_err("should detect duplicate");
        let msg = format!("{err}");
        assert!(
            msg.contains(&format!("duplicate field `{key}`")),
            "msg was: {msg}"
        );
    }
}

#[test]
fn escaped_field_names_match_the_typed_parser() {
    let s = r#"{"\u0069d":42,"nam\u0065":"x","op\u0074":17}"#;
    assert_eq!(
        from_json_fast::<Demo>(s).unwrap(),
        norito::json::from_json::<Demo>(s).unwrap()
    );
}

#[test]
fn collision_candidates_are_distinguished_by_the_decoded_name() {
    #[derive(Debug, PartialEq, norito::derive::FastJson)]
    #[norito(deny_unknown_fields)]
    struct Pair {
        #[norito(rename = "field_mrdetccmu")]
        first: u64,
        #[norito(rename = "field_dtedoqsjs")]
        second: u64,
    }
    // Both names yield the raw Castagnoli register 0x4e91dcfb.
    #[cfg(feature = "crc-key-hash")]
    assert_eq!(
        norito::json::key_hash_const("field_mrdetccmu"),
        norito::json::key_hash_const("field_dtedoqsjs")
    );
    let mut walker = TapeWalker::new(r#"{"\u0066ield_dtedoqsjs":2,"field_mrdetccmu":1}"#);
    let pair = Pair::parse(&mut walker, &mut Arena::new()).unwrap();
    assert_eq!(
        pair,
        Pair {
            first: 1,
            second: 2
        }
    );

    let mut unknown = TapeWalker::new(r#"{"\u0066uture":3}"#);
    let error = Pair::parse(&mut unknown, &mut Arena::new()).unwrap_err();
    assert!(error.to_string().contains(r#"\u0066uture"#));
}

#[test]
fn field_names_cannot_shadow_the_walker_arena_or_parse_temporaries() {
    #[derive(Debug, PartialEq, norito::derive::FastJson)]
    struct Names {
        w: u32,
        arena: String,
        v: bool,
        tmp: Vec<u32>,
        hash: Option<String>,
        #[norito(default)]
        values: i32,
    }
    let mut walker = TapeWalker::new(r#"{"w":3,"arena":"a","v":true,"tmp":[4,5],"hash":"x"}"#);
    assert_eq!(
        Names::parse(&mut walker, &mut Arena::new()).unwrap(),
        Names {
            w: 3,
            arena: "a".into(),
            v: true,
            tmp: vec![4, 5],
            hash: Some("x".into()),
            values: 0
        }
    );
}

#[test]
fn generated_objects_and_arrays_require_exact_separators() {
    #[derive(norito::derive::FastJson)]
    struct List {
        items: Vec<bool>,
    }
    for input in [
        r#"{"items":[true false]}"#,
        r#"{"items":[true,]}"#,
        r#"{"items":[] "extra":0}"#,
        r#"{"items":[],}"#,
        r#"{"items":[false]junk}"#,
    ] {
        let mut walker = TapeWalker::new(input);
        assert!(
            List::parse(&mut walker, &mut Arena::new()).is_err(),
            "{input}"
        );
    }
    let mut walker = TapeWalker::new(r#"{"items": [ true , false ] }"#);
    assert_eq!(
        List::parse(&mut walker, &mut Arena::new()).unwrap().items,
        [true, false]
    );
}
