//! The `Value` decoder's container counts against the decoder it replaced.
//!
//! The earlier decoder scanned a subtree again each time its window of counts ran
//! out. Skipping repeated scans must not change a value, an error, the cursor or
//! any charge to an active decode budget.

use super::{preflight::PREFIX_BYTES_SCANNED, *};
use crate::core::{DecodeLimits, DecodeResourceError, with_decode_limits_measured};
use std::fmt::Write as _;

/// The decoder before counts were kept across scans, unchanged except for the
/// arguments of `preflight_value`.
mod original {
    use super::*;

    struct ContainerCounts {
        slots: [usize; preflight::COUNT_SLOTS],
        unread: std::ops::Range<usize>,
    }

    impl ContainerCounts {
        fn scan(&mut self, p: &mut Parser<'_>) -> Result<JsonPreflightProfile, Error> {
            let (profile, _) = p.preflight_value(1, &mut self.slots, &mut [])?;
            self.unread = 0..self.slots.len().min(profile.arrays() + profile.objects());
            Ok(profile)
        }

        fn next_entries(&mut self, p: &mut Parser<'_>) -> Result<usize, Error> {
            if self.unread.is_empty() {
                // Beyond the window, scan only the next unrecorded subtree.
                self.scan(p)?;
            }
            let slot = self.unread.next().ok_or_else(|| p.err_unexpected_char())?;
            let entries = self.slots[slot];
            charge_json_entries(entries)?;
            Ok(entries)
        }
    }

    pub(super) fn parse_value_container(p: &mut Parser<'_>) -> Result<Value, Error> {
        use std::collections::btree_map::Entry;

        let mut counts = ContainerCounts {
            slots: [0; preflight::COUNT_SLOTS],
            unread: 0..0,
        };
        let profile = counts.scan(p)?;
        let frame_capacity = profile.max_nesting_depth().saturating_sub(1);
        let mut state = ValueParseState::with_frame_capacity(frame_capacity)?;
        let mut next_depth = 1;
        'parse: loop {
            ensure_json_value_depth(next_depth)?;
            p.skip_ws();
            state.completed = match p.peek() {
                Some(b'[') => {
                    let entries = counts.next_entries(p)?;
                    let values = try_decode_vec_with_capacity(entries)?;
                    p.bump();
                    if p.try_consume_char(b']')? {
                        Value::Array(values)
                    } else {
                        let child_depth = next_depth.saturating_add(1);
                        state.frames.push(ValueParseFrame::Array {
                            values,
                            child_depth,
                        });
                        next_depth = child_depth;
                        continue 'parse;
                    }
                }
                Some(b'{') => {
                    let entries = counts.next_entries(p)?;
                    crate::core::reserve_decode_btree_allocation::<String, Value>(entries)
                        .map_err(Error::from_decode_resource)?;
                    p.bump();
                    if p.try_consume_char(b'}')? {
                        Value::Object(Map::new())
                    } else {
                        let key = p.parse_object_key()?;
                        let child_depth = next_depth.saturating_add(1);
                        state.frames.push(ValueParseFrame::Object {
                            values: Map::new(),
                            key,
                            child_depth,
                        });
                        next_depth = child_depth;
                        continue 'parse;
                    }
                }
                _ => p.parse_scalar_value()?,
            };
            loop {
                let Some(frame) = state.frames.last_mut() else {
                    return Ok(state.completed.take());
                };
                match frame {
                    ValueParseFrame::Array {
                        values,
                        child_depth,
                    } => {
                        values.push(state.completed.take());
                        if p.consume_separator_or_end(b']')? {
                            next_depth = *child_depth;
                            continue 'parse;
                        }
                    }
                    ValueParseFrame::Object {
                        values,
                        key,
                        child_depth,
                    } => {
                        match values.entry(std::mem::take(key)) {
                            Entry::Vacant(slot) => {
                                slot.insert(state.completed.take());
                            }
                            Entry::Occupied(slot) => {
                                let (name, previous) = slot.remove_entry();
                                drop_json_value_iteratively(previous);
                                return Err(Error::duplicate_field(name));
                            }
                        }
                        if p.consume_separator_or_end(b'}')? {
                            *key = p.parse_object_key()?;
                            next_depth = *child_depth;
                            continue 'parse;
                        }
                    }
                }
                let frame = state.frames.pop().expect("completed JSON container");
                state.completed = frame.finish();
            }
        }
    }
}

type Decode = fn(&mut Parser<'_>) -> Result<Value, Error>;

const DECODERS: [Decode; 2] = [parse_value_container, original::parse_value_container];

/// Everything a caller can observe of one decode attempt.
#[derive(Debug, PartialEq)]
struct Outcome {
    result: Result<Value, (String, Option<DecodeResourceError>)>,
    position: usize,
    elements: usize,
    allocated_bytes: usize,
}

fn attempt(source: &str, decode: Decode) -> (Outcome, usize) {
    PREFIX_BYTES_SCANNED.set(0);
    let mut parser = Parser::new(source);
    let result = decode(&mut parser).map_err(|error| {
        let message = error.to_string();
        (message, error.into_core_error().decode_resource_error())
    });
    let outcome = Outcome {
        result,
        position: parser.position(),
        elements: 0,
        allocated_bytes: 0,
    };
    (outcome, PREFIX_BYTES_SCANNED.get())
}

/// Decode with both implementations under one budget and require the same outcome.
fn compare(source: &str, limits: DecodeLimits) -> Outcome {
    let [current, original] = DECODERS.map(|decode| {
        let ((mut outcome, _), usage) =
            with_decode_limits_measured(limits, || attempt(source, decode));
        outcome.elements = usage.total_elements();
        outcome.allocated_bytes = usage.total_allocated_bytes();
        outcome
    });
    assert!(current == original, "{source} under {limits:?}");
    current
}

/// Bytes scanned by the current and by the original decoder, with no active budget.
fn bytes_scanned(source: &str) -> [usize; 2] {
    let [(current, scanned), (original, rescanned)] =
        DECODERS.map(|decode| attempt(source, decode));
    assert!(current == original, "{source}");
    [scanned, rescanned]
}

/// `levels` arrays around `payload`, each with enough empty siblings to use up the window.
fn chain(levels: usize, payload: &str) -> String {
    let siblings = "[],".repeat(preflight::COUNT_SLOTS);
    format!(
        "{}{payload}{}",
        format!("[{siblings}").repeat(levels),
        "]".repeat(levels)
    )
}

#[test]
fn nesting_does_not_multiply_the_bytes_scanned() {
    let payload = format!("[{}1]", "1,".repeat(16 * 1024));
    let deep = chain(MAX_JSON_VALUE_NESTING_DEPTH - 2, &payload);
    let [current, original] = bytes_scanned(&deep);
    assert!(original > 16 * deep.len(), "{original}");
    assert!(current < 3 * deep.len(), "{current}");

    // Several deep siblings must not displace each other's counts.
    let sibling = chain(MAX_JSON_VALUE_NESTING_DEPTH - 3, &payload);
    let wide = format!("[{sibling},{sibling},{sibling},{sibling}]");
    let [current, original] = bytes_scanned(&wide);
    assert!(original > 16 * wide.len(), "{original}");
    assert!(current < 4 * wide.len(), "{current}");
}

fn separate(out: &mut String, object: bool, index: &mut usize) {
    if *index != 0 {
        out.push(',');
    }
    if object {
        write!(out, "\"k{index}\":").expect("write to a string");
    }
    *index += 1;
}

/// A container of about `bytes` source bytes, plus small siblings, at most `depth + 3` levels deep.
fn write_container(
    draw: &mut impl FnMut(usize) -> usize,
    depth: usize,
    bytes: usize,
    out: &mut String,
) {
    let object = draw(3) == 0;
    out.push(if object { '{' } else { '[' });
    let mut index = 0;
    for _ in 0..[0, 3, preflight::COUNT_SLOTS][draw(3)] {
        separate(out, object, &mut index);
        out.push_str(["[]", "{}", "[1]", r#"{"a":[]}"#][draw(4)]);
    }
    if depth == 0 || bytes < 512 {
        for _ in 0..bytes / 5 {
            separate(out, object, &mut index);
            out.push_str(["7", r#""]\"[{\\\u005d""#, "null", " -2.5"][draw(4)]);
        }
    } else {
        // Uneven shares put short subtrees before and after long ones.
        let mut left = bytes;
        for _ in 0..=draw(3) {
            let share = left * (1 + draw(8)) / 8;
            separate(out, object, &mut index);
            write_container(draw, depth - 1, share, out);
            left -= share;
        }
    }
    out.push(if object { '}' } else { ']' });
}

/// `depth` nested containers that each use up the window before one deep child and two leaves,
/// most of them long enough to be recorded. The other generated documents rarely use a kept count.
fn write_long_children(draw: &mut impl FnMut(usize) -> usize, depth: usize, out: &mut String) {
    let object = draw(2) == 0;
    out.push(if object { '{' } else { '[' });
    let mut index = 0;
    for _ in 0..preflight::COUNT_SLOTS + draw(3) {
        separate(out, object, &mut index);
        out.push_str(["[]", "{}", "[1]", r#"{"a":[]}"#][draw(4)]);
    }
    let deep = draw(3);
    for child in 0..3 {
        separate(out, object, &mut index);
        if child == deep && depth != 0 {
            write_long_children(draw, depth - 1, out);
        } else {
            let bytes = 1024 + draw(3 * 1024);
            write_container(draw, 0, bytes, out);
        }
    }
    out.push(if object { '}' } else { ']' });
}

/// One document and three damaged copies: cut short, one byte replaced, and one
/// repeated key or unrepresentable number that only the decoder itself refuses.
fn variants(draw: &mut impl FnMut(usize) -> usize, document: String) -> [String; 4] {
    let cut = document[..draw(document.len())].to_owned();
    let mut replaced = document.clone();
    let at = draw(document.len());
    replaced.replace_range(at..=at, [",", "]", "}", ":", "\"", "1", " "][draw(7)]);
    let mut refused = document.clone();
    let from = draw(document.len());
    for (valid, invalid) in [(r#""k1":"#, r#""k0":"#), (" -2.5", "1e999")] {
        if let Some(offset) = document[from..].find(valid) {
            let start = from + offset;
            refused.replace_range(start..start + valid.len(), invalid);
            break;
        }
    }
    [document, cut, replaced, refused]
}

#[test]
fn kept_counts_change_no_value_error_cursor_or_budget_charge() {
    // xorshift64, so a failure names a reproducible document.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut draw = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound as u64).unwrap()
    };
    let mut documents = vec![
        chain(MAX_JSON_VALUE_NESTING_DEPTH - 1, "1"),
        chain(MAX_JSON_VALUE_NESTING_DEPTH, "1"),
        chain(12, &format!("[{}{{\"a\":1,\"a\":2}}]", "1,".repeat(4096))),
    ];
    for _ in 0..12 {
        let mut document = String::new();
        let depth = 4 + draw(MAX_JSON_VALUE_NESTING_DEPTH - 6);
        let bytes = 2048 + draw(8 * 1024);
        write_container(&mut draw, depth, bytes, &mut document);
        documents.push(document);
    }
    for depth in [4, 8] {
        let mut document = String::new();
        write_long_children(&mut draw, depth, &mut document);
        let [current, original] = bytes_scanned(&document);
        assert!(5 * current < 4 * original, "{current} {original}");
        documents.push(document);
    }

    let ample = usize::MAX;
    let limits = |sequence, elements, bytes, depth| {
        DecodeLimits::new(sequence, ample, elements, bytes, depth)
    };
    let (mut decoded, mut refused, mut scanned) = (0, 0, [0; 2]);
    for document in documents {
        for source in variants(&mut draw, document) {
            for (total, bytes) in scanned.iter_mut().zip(bytes_scanned(&source)) {
                *total += bytes;
            }
            let free = compare(&source, limits(ample, ample, ample, 64));
            if free.result.is_ok() {
                decoded += 1;
            } else {
                refused += 1;
            }
            // The exact charges, one less, and a point inside the document.
            let (elements, bytes) = (free.elements, free.allocated_bytes);
            for elements in [elements, elements.saturating_sub(1), draw(elements + 1)] {
                compare(&source, limits(ample, elements, ample, 64));
            }
            for bytes in [bytes, bytes.saturating_sub(1), draw(bytes + 1)] {
                compare(&source, limits(ample, ample, bytes, 64));
            }
            for sequence in [preflight::COUNT_SLOTS, draw(256)] {
                compare(&source, limits(sequence, ample, ample, 64));
            }
            compare(&source, limits(ample, ample, ample, draw(33)));
        }
    }
    assert!(decoded > 12 && refused > 12, "{decoded} {refused}");
    assert!(scanned[0] < scanned[1], "{scanned:?}");
}

#[test]
fn kept_counts_hold_inside_a_larger_document_and_nested_budgets() {
    let payload = format!("[{}{{\"a\":[]}}]", r#""]\"[","#.repeat(1024));
    let document = chain(8, &payload);
    let source = format!(" \n{document} ,[]");
    let ample = usize::MAX;
    let limits = |elements| DecodeLimits::new(ample, ample, elements, ample, 64);
    // Both decoders under an inner and an outer budget: the outcome and both charges.
    let both = |outer, inner| {
        let [current, original] = DECODERS.map(|decode| {
            with_decode_limits_measured(limits(outer), || {
                with_decode_limits_measured(limits(inner), || attempt(&source, decode).0)
            })
        });
        assert!(current == original, "outer {outer}, inner {inner}");
        current
    };

    let ((decoded, inner), outer) = both(ample, ample);
    assert!(decoded.result.is_ok());
    assert_eq!(decoded.position, 2 + document.len());
    assert_eq!(inner, outer);
    let all = inner.total_elements();
    for (outer, inner) in [
        (all - 1, all),
        (all, all - 1),
        (all / 2, all),
        (all, all / 2),
    ] {
        let ((refused, _), _) = both(outer, inner);
        assert!(refused.result.is_err(), "outer {outer}, inner {inner}");
    }
}
