//! Allocation-free structural scans of JSON text. These tolerate malformed
//! input so that the parser can report syntax errors at the original offset.

use super::{
    MAX_JSON_VALUE_NESTING_DEPTH,
    preflight::{COUNT_SLOTS, is_json_whitespace, plain_string_prefix, skip_json_whitespace},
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

// Scanning a shorter container again costs less than 64 bytes for each of the
// window's counts, about as much as a separate scan of every child it holds.
const RECORDED_SPAN_BYTES: usize = COUNT_SLOTS * 64;

/// The entry count of a container that an enclosing scan has already covered.
#[derive(Clone, Copy)]
pub(super) struct CountedContainer {
    pub(super) start: usize,
    pub(super) entries: usize,
    span: usize,
}

impl CountedContainer {
    pub(super) const NONE: Self = Self {
        start: 0,
        entries: 0,
        span: 0,
    };
}

/// Refill the native parser's opening-order counts after lexical preflight
/// has validated the entire immutable subtree. A nonempty container has one
/// entry plus one per direct comma. Ignore punctuation in strings and keep
/// tracking the outer counts even when nested containers exceed the window.
///
/// `start` points at the opening delimiter. `largest[n]` retains the
/// longest container worth recording `n` levels below it. Any records from
/// an earlier scan must precede `start`. Return the count of filled slots
/// and the byte offset immediately after this subtree.
pub(super) fn validated_container_counts(
    bytes: &[u8],
    start: usize,
    counts: &mut [usize],
    largest: &mut [CountedContainer],
) -> Option<(usize, usize)> {
    // Opening offset, number of direct entries and opening-order slot.
    let mut frames = [(0usize, 0usize, 0usize); MAX_JSON_VALUE_NESTING_DEPTH];
    let mut depth = 0usize;
    let mut recorded = 0;
    let mut pos = start;
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        match byte {
            b'"' => pos = after_quoted_string(bytes, pos),
            b'{' | b'[' => {
                let opening = pos - 1;
                pos = skip_json_whitespace(bytes, pos);
                let entries = usize::from(!matches!(bytes.get(pos)?, b'}' | b']'));
                *frames.get_mut(depth)? = (opening, entries, recorded);
                depth += 1;
                if recorded < counts.len() {
                    recorded += 1;
                }
            }
            b',' => frames[depth.checked_sub(1)?].1 += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                let (opening, entries, index) = frames[depth];
                if let Some(count) = counts.get_mut(index) {
                    *count = entries;
                }
                let span = pos - opening;
                if span >= RECORDED_SPAN_BYTES
                    && let Some(slot) = largest.get_mut(depth)
                    && (slot.start < start || slot.span < span)
                {
                    *slot = CountedContainer {
                        start: opening,
                        entries,
                        span,
                    };
                }
                if depth == 0 {
                    #[cfg(test)]
                    super::preflight::PREFIX_BYTES_SCANNED.with(|total| {
                        total.set(total.get() + (pos - start));
                    });
                    return Some((recorded, pos));
                }
            }
            _ => {}
        }
    }
    None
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
    fn longest_container_at_each_depth_is_recorded_until_a_later_scan_passes_it() {
        let array = |ones: usize| format!("[{}1]", "1,".repeat(ones));
        let long = array(RECORDED_SPAN_BYTES);
        let longer = array(2 * RECORDED_SPAN_BYTES);
        let input = format!(" [[1,2],{long},[{longer}],[3]] {long}");
        let recorded = |largest: &[CountedContainer]| {
            largest
                .iter()
                .map(|counted| (counted.start, counted.entries))
                .collect::<Vec<_>>()
        };

        let mut largest = [CountedContainer::NONE; 4];
        let (_, end) =
            validated_container_counts(input.as_bytes(), 1, &mut [], &mut largest).unwrap();
        let wrapped = input.find("[[1,1,").unwrap();
        let nested = [
            (wrapped, 1),
            (wrapped + 1, 2 * RECORDED_SPAN_BYTES + 1),
            (0, 0),
        ];
        assert_eq!(recorded(&largest[..1]), [(1, 4)]);
        assert_eq!(recorded(&largest[1..]), nested);

        validated_container_counts(input.as_bytes(), end + 1, &mut [], &mut largest).unwrap();
        assert_eq!(
            recorded(&largest[..1]),
            [(end + 1, RECORDED_SPAN_BYTES + 1)]
        );
        assert_eq!(recorded(&largest[1..]), nested);
    }

    #[test]
    fn refill_counts_match_preflight_across_window_and_string_boundaries() {
        use super::super::preflight::{COUNT_SLOTS, value_profile_at_depth};

        for n in 0..=COUNT_SLOTS * 2 {
            let row = r#"{ "雪\\\",[]": [ "\u002c", { }, [  ], {}, 3.4e-1 ] }"#;
            let input = format!(r#"[{}[{{"x":0}},1],2], [3,4]"#, format!("{row},").repeat(n));
            let mut expected = [usize::MAX; COUNT_SLOTS];
            let mut actual = expected;
            let scan = value_profile_at_depth(&input, 0, 1, &mut expected).unwrap();
            let len = (scan.profile.arrays() + scan.profile.objects()).min(COUNT_SLOTS);
            assert_eq!(
                validated_container_counts(input.as_bytes(), 0, &mut actual, &mut []),
                Some((len, scan.end))
            );
            assert_eq!(actual, expected);
        }
    }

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
