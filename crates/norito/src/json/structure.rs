//! Allocation-free structural scans of JSON text. These tolerate malformed
//! input so that the parser can report syntax errors at the original offset.

use super::{
    MAX_JSON_VALUE_NESTING_DEPTH,
    preflight::{is_json_whitespace, plain_string_prefix, skip_json_whitespace},
};

/// Skip string contents after an opening quote without interpreting escapes.
/// A malformed or unfinished string is left to the validating parser.
fn after_quoted_string(bytes: &[u8], mut pos: usize) -> usize {
    pos += plain_string_prefix(&bytes[pos..]);
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            b'"' => return pos + 1,
            b'\\' => pos += 2,
            _ => pos += 1,
        }
    }
    bytes.len()
}

pub(super) enum Boundary {
    Open { empty: bool },
    Close,
}

/// Report only container boundaries. Empty containers need no child level.
pub(super) fn container_boundaries(input: &str) -> impl Iterator<Item = (usize, Boundary)> {
    let bytes = input.as_bytes();
    let mut pos = 0;
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(pos) {
            let index = pos;
            pos += 1;
            let close = match byte {
                b'"' => {
                    pos = after_quoted_string(bytes, pos);
                    continue;
                }
                b'{' => b'}',
                b'[' => b']',
                b'}' | b']' => return Some((index, Boundary::Close)),
                _ => continue,
            };
            pos = skip_json_whitespace(bytes, pos);
            let empty = bytes.get(pos) == Some(&close);
            return Some((index, Boundary::Open { empty }));
        }
        None
    })
}

pub(super) fn document_json_value_depth(input: &str) -> usize {
    let mut deepest = usize::from(skip_json_whitespace(input.as_bytes(), 0) < input.len());
    let mut open = 0usize;
    for (_, boundary) in container_boundaries(input) {
        match boundary {
            Boundary::Open { empty } => {
                open += 1;
                deepest = deepest.max(open + usize::from(!empty));
                if deepest > MAX_JSON_VALUE_NESTING_DEPTH {
                    return MAX_JSON_VALUE_NESTING_DEPTH + 1;
                }
            }
            Boundary::Close => open = open.saturating_sub(1),
        }
    }
    deepest
}

/// Copy strings and literals verbatim, replacing only external whitespace
/// and punctuation. A custom writer may already include whitespace.
pub(super) fn pretty_format_minified_json(input: &str) -> String {
    fn newline(out: &mut String, indent: usize) {
        out.push('\n');
        for _ in 0..indent {
            out.push_str("  ");
        }
    }

    let mut out = String::with_capacity(input.len() + input.len() / 4);
    let mut indent = 0usize;
    let bytes = input.as_bytes();
    let mut pos = 0;
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        match byte {
            b'"' => {
                let start = pos - 1;
                pos = after_quoted_string(bytes, pos);
                out.push_str(&input[start..pos]);
            }
            b'{' | b'[' => {
                let close = if byte == b'{' { b'}' } else { b']' };
                out.push(char::from(byte));
                if bytes.get(pos) == Some(&close) {
                    out.push(char::from(close));
                    pos += 1;
                } else {
                    indent += 1;
                    newline(&mut out, indent);
                }
            }
            b'}' | b']' => {
                indent = indent.saturating_sub(1);
                newline(&mut out, indent);
                out.push(char::from(byte));
            }
            b',' => {
                out.push(',');
                newline(&mut out, indent);
            }
            b':' => out.push_str(": "),
            _ if is_json_whitespace(byte) => {}
            _ => out.push(char::from(byte)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_depth_ignore_escaped_punctuation_across_word_boundaries() {
        for length in 0..=32 {
            let quoted = format!(r#""{}雪\\\"[ , ]{{}}\t\\ ""#, "x".repeat(length));
            let input = format!(" \r[ {quoted},\n{{}}\t] ");
            assert_eq!(document_json_value_depth(&input), 2);
            assert_eq!(
                pretty_format_minified_json(&input),
                format!("[\n  {quoted},\n  {{}}\n]")
            );
            assert_eq!(container_boundaries(&input).count(), 4);
        }
    }

    #[test]
    fn unclosed_strings_consume_the_remainder_until_validation() {
        for input in ["\"[", "\"\\", "\"雪\\\"{", "\"\0[", "\"\\\\\\"] {
            assert_eq!(after_quoted_string(input.as_bytes(), 1), input.len());
            assert_eq!(document_json_value_depth(input), 1);
            assert_eq!(pretty_format_minified_json(input), input);
            assert!(super::super::validate_json(input).is_err());
        }
    }
}
