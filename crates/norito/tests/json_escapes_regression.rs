//! Regression tests for canonical JSON strings and their bounded writers.

use std::{collections::BTreeMap, fmt};

use norito::json::{self, BoundedJsonError, JsonSerialize, JsonWriteSink};
#[test]
fn escaped_string_parses_and_roundtrips() {
    // This exact sample matches the fixed string in json_golden.rs.
    // It contains: newline, tab, backslash, and quotes inside the JSON string.
    let s = r#""escapes\n\t\"\"""#;
    // Parse via Norito and ensure stringify/parse roundtrips cleanly.
    let v: norito::json::Value = norito::json::parse_value(s).expect("parse norito");
    let out = norito::json::to_json(&v).expect("stringify");
    let v2: norito::json::Value = norito::json::parse_value(&out).expect("parse roundtrip");
    assert_eq!(v, v2, "roundtrip value mismatch");
}

fn assert_exact_encoding(value: &(impl JsonSerialize + ?Sized), expected: &str) {
    assert_eq!(json::to_string(value).unwrap(), expected);
    assert_eq!(
        json::to_json_bounded_boxed(value, expected.len())
            .unwrap()
            .as_ref(),
        expected.as_bytes()
    );
    assert_eq!(
        json::to_json_bounded_boxed(value, expected.len() - 1),
        Err(BoundedJsonError::BodyTooLarge)
    );
}

#[test]
fn bounded_escapes_cover_control_bytes_and_utf8_at_scan_boundaries() {
    const CONTROLS: &str = concat!(
        r"\u0000\u0001\u0002\u0003\u0004\u0005\u0006\u0007",
        r"\b\t\n\u000b\f\r\u000e\u000f",
        r"\u0010\u0011\u0012\u0013\u0014\u0015\u0016\u0017",
        r"\u0018\u0019\u001a\u001b\u001c\u001d\u001e\u001f",
    );
    let controls = (0_u8..32).map(char::from).collect::<String>();
    assert_exact_encoding("", r#""""#);
    for padding in 0..=65 {
        let prefix = "x".repeat(padding);
        let source = format!("{prefix}🦀é漢{controls}\"\\/ \u{7f}\u{80}");
        let expected = format!("\"{prefix}🦀é漢{CONTROLS}\\\"\\\\/ \u{7f}\u{80}\"");
        assert_exact_encoding(&source, &expected);
        let map = BTreeMap::from([(source.clone(), source)]);
        assert_exact_encoding(&map, &format!("{{{expected}:{expected}}}"));
    }
}

#[test]
fn bounded_display_and_custom_sink_preserve_chunk_escaping_and_first_error() {
    struct Chunks<'a>(&'a [&'a str]);
    impl fmt::Display for Chunks<'_> {
        fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            for chunk in self.0 {
                output.write_str(chunk)?;
            }
            Ok(())
        }
    }
    impl JsonSerialize for Chunks<'_> {
        fn json_serialize(&self, out: &mut String) {
            json::write_json_string(&self.to_string(), out);
        }
        fn json_serialize_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            json::write_json_display_to(self, out)
        }
    }

    let chunks = Chunks(&["ab", "", "🦀", "\u{1b}", "é\""]);
    assert_exact_encoding(&chunks, r#""ab🦀\u001bé\"""#);

    // External sinks may refuse an individual scalar, even in a run of plain text.
    #[derive(Default)]
    struct RefuseOne(String);
    impl JsonWriteSink for RefuseOne {
        fn push(&mut self, character: char) -> Result<(), BoundedJsonError> {
            if character == '1' {
                return Err(BoundedJsonError::Unsupported);
            }
            self.0.push(character);
            Ok(())
        }
        fn push_str(&mut self, text: &str) -> Result<(), BoundedJsonError> {
            self.0.push_str(text);
            Ok(())
        }
    }
    for (display, prefix) in [
        (chunks, r#""ab🦀\u00"#),
        (Chunks(&["é\t", "\u{01}after"]), r#""é\t\u000"#),
        (Chunks(&["ab1more", "next"]), r#""ab"#),
    ] {
        let mut sink = RefuseOne::default();
        assert_eq!(
            json::write_json_display_to(&display, &mut sink),
            Err(BoundedJsonError::Unsupported)
        );
        assert_eq!(sink.0, prefix);
    }
}

#[test]
fn bounded_string_content_preserves_the_accepted_prefix_on_refusal() {
    struct TruncatingString<'a>(&'a str);
    impl JsonSerialize for TruncatingString<'_> {
        fn json_serialize(&self, out: &mut String) {
            json::write_json_string(self.0, out);
        }
        fn json_serialize_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            out.push('"')?;
            // A caller may recover after a refused scalar if the closing quote still fits.
            let _ = json::write_json_string_content_to(self.0, out);
            out.push('"')
        }
    }

    // The next four-byte scalar leaves room for the closing quote in both writer passes.
    assert_eq!(
        json::to_json_bounded(&TruncatingString("prefix🦀remaining"), 8).unwrap(),
        r#""prefix""#
    );
    // The initial \u00 span cannot fit under four bytes and leaves the contents empty.
    assert_eq!(
        json::to_json_bounded(&TruncatingString("\u{1b}"), 4).unwrap(),
        r#""""#
    );
    // At these limits the same span fits. Its two hex digits have individual budgets.
    for cap in [5, 6] {
        assert_eq!(
            json::to_json_bounded_boxed(&TruncatingString("\u{1b}"), cap),
            Err(BoundedJsonError::BodyTooLarge)
        );
    }
}
