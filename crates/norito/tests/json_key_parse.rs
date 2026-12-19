#![cfg(feature = "json")]
//! Verify that `Parser::parse_key` consumes the trailing colon.
use norito::json::Parser;
#[test]
fn parse_key_consumes_colon() {
    let s = "{\"id\":123}";
    let mut p = Parser::new(s);
    // Enter object
    p.consume_char(b'{').unwrap();
    let k = p.parse_key().expect("key");
    assert_eq!(k.as_ref(), "id");
    // Should be positioned at the start of the value now
    let n = p.parse_u64().expect("u64");
    assert_eq!(n, 123);
}

#[test]
fn plain_and_escaped_keys_preserve_whitespace_and_error_positions() {
    for raw_key in [r#""id""#, r#""\u0069d""#] {
        for gap in ["", " \n\t"] {
            let prefix = format!(" \n  {raw_key}{gap}");
            let input = format!("{prefix}:42");
            let mut parser = Parser::new(&input);
            assert_eq!(parser.parse_key().unwrap().as_str(), "id");
            assert_eq!(parser.position(), prefix.len() + 1);
            assert_eq!(parser.parse_u64().unwrap(), 42);

            for tail in ["", "!"] {
                let input = format!("{prefix}{tail}");
                let mut parser = Parser::new(&input);
                assert!(matches!(
                    parser.parse_key(),
                    Err(norito::json::Error::WithPos { msg: "expected :", byte, .. })
                        if byte == input.len()
                ));
                assert_eq!(parser.position(), input.len());
            }
        }
    }
}
