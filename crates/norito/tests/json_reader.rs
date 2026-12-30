//! Tests for the input-borrowing JSON token stream.
#![cfg(feature = "json")]
use norito::json::{Reader, Token};
fn collect_tokens(input: &str) -> Vec<Token<'_>> {
    Reader::new(input)
        .tokens()
        .collect::<Result<_, _>>()
        .expect("tokenize")
}
#[test]
fn reader_tokens_basic() {
    let s = r#"{"a":1,"b":"x","c":null,"d":true,"e":[1,2]}"#;
    let toks = collect_tokens(s);
    use Token::*;
    // Expected token sequence
    let expect = vec![
        StartObject,
        KeyBorrowed("a"),
        Number("1"),
        KeyBorrowed("b"),
        StringBorrowed("x"),
        KeyBorrowed("c"),
        Null,
        KeyBorrowed("d"),
        Bool(true),
        KeyBorrowed("e"),
        StartArray,
        Number("1"),
        Number("2"),
        EndArray,
        EndObject,
    ];
    assert_eq!(toks, expect);
}
#[test]
fn reader_tokens_cover_every_object_in_an_array() {
    use Token::*;
    let payload = "x".repeat(64);
    let input = (0..8)
        .map(|i| format!(r#"{{"payload":"{payload}","other":{i}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let input = format!("[{input}]");
    let values: Vec<norito::json::Value> = norito::json::from_json(&input).unwrap();
    assert_eq!(values.len(), 8);
    let mut reader = Reader::new(&input);
    let mut tokens = reader.tokens();
    assert_eq!(tokens.next().transpose().unwrap(), Some(StartArray));
    for (i, value) in values.iter().enumerate() {
        let number = i.to_string();
        assert_eq!(value["payload"].as_str(), Some(payload.as_str()));
        for expected in [
            StartObject,
            KeyBorrowed("payload"),
            StringBorrowed(&payload),
            KeyBorrowed("other"),
            Number(&number),
            EndObject,
        ] {
            assert_eq!(tokens.next().unwrap().unwrap(), expected);
        }
    }
    assert_eq!(tokens.next().transpose().unwrap(), Some(EndArray));
    assert!(tokens.next().is_none());
}
#[test]
fn reader_tokens_with_ws() {
    // Whitespace around colon and commas should not affect tokenization order.
    let s = r#"{ "a" : 1 , "b" : [ 2 , 3 ] }"#;
    let toks = collect_tokens(s);
    use Token::*;
    let expect = vec![
        StartObject,
        KeyBorrowed("a"),
        Number("1"),
        KeyBorrowed("b"),
        StartArray,
        Number("2"),
        Number("3"),
        EndArray,
        EndObject,
    ];
    assert_eq!(toks, expect);
}
#[test]
fn unescape_json_string_works() {
    let raw = r#"a\n\t\"z:\u0041\uD834\uDD1E"#; // A + surrogate pair
    let s = norito::json::unescape_json_string(raw).expect("unescape");
    let expected = format!("a\n\t\"z:{}{}", 'A', char::from_u32(0x1D11E).unwrap());
    assert_eq!(s, expected);
}
#[test]
fn reader_value_with_surrogate_pair_unescapes() {
    // The Reader yields a borrowed slice; verify unescape to owned scalar.
    let s = r#"{"k":"\uD834\uDD1E"}"#;
    let mut rdr = Reader::new(s);
    // {, key, value, }
    let _ = rdr.next().expect("tok"); // StartObject
    let key = match rdr.next().expect("tok").unwrap() {
        Token::KeyBorrowed(k) => k,
        _ => panic!("key"),
    };
    assert_eq!(key, "k");
    let val = match rdr.next().expect("tok").unwrap() {
        Token::StringBorrowed(v) => v,
        _ => panic!("val"),
    };
    let owned = norito::json::unescape_json_string(val).expect("unescape");
    assert_eq!(owned, char::from_u32(0x1D11E).unwrap().to_string());
}
#[test]
fn reader_handles_commas_and_colons() {
    let s = r#"{"a":1,"b":2}"#;
    let toks = collect_tokens(s);
    assert!(!toks.is_empty());
    assert!(matches!(toks[0], Token::StartObject));
    assert!(matches!(toks[toks.len() - 1], Token::EndObject));
}
