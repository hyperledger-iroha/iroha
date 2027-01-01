//! Semantic JSON skipping after the lexical grammar and peak depth have passed.
use std::{borrow::Cow, collections::HashSet};

use super::{Error, Parser, string_decode::MeasuredString, try_decode_vec_with_capacity};

type Key<'a> = Cow<'a, str>;

enum Frame<'a> {
    Array,
    Object { keys: Keys<'a>, pending: Key<'a> },
}

// A short object needs no separate allocation. Cap the linear scan even
// for inputs with many similar names. Equality always compares decoded text.
enum Keys<'a> {
    Inline([Option<Key<'a>>; 4]),
    Table(HashSet<Key<'a>>),
}

impl<'a> Keys<'a> {
    fn insert(&mut self, key: Key<'a>) -> Result<(), Error> {
        if let Self::Inline(slots) = self {
            for slot in slots.iter_mut() {
                match slot {
                    None => {
                        *slot = Some(key);
                        return Ok(());
                    }
                    Some(previous) if *previous == key => return Err(duplicate(key)),
                    Some(_) => {}
                }
            }
            let mut table = HashSet::new();
            reserve(&mut table, slots.len() + 1)?;
            table.extend(slots.iter_mut().filter_map(Option::take));
            *self = Self::Table(table);
        }
        let Self::Table(table) = self else {
            unreachable!()
        };
        if table.len() == table.capacity() {
            // A duplicate at the growth boundary needs no larger table.
            if table.contains(key.as_ref()) {
                return Err(duplicate(key));
            }
            reserve(table, 1)?;
        }
        if let Some(previous) = table.replace(key) {
            return Err(duplicate(previous));
        }
        Ok(())
    }
}

fn reserve(table: &mut HashSet<Key<'_>>, additional: usize) -> Result<(), Error> {
    crate::core::reserve_decode_hash_table_allocation::<Key<'_>>(table.len() + additional)
        .map_err(Error::from_decode_resource)?;
    table
        .try_reserve(additional)
        .map_err(|_| Error::AllocationFailed)
}

// The key was already charged when read. Only a diagnostic needs an owned
// copy of a plain name. An allocator refusal must still be a typed error.
fn duplicate(key: Key<'_>) -> Error {
    match key {
        Cow::Owned(name) => Error::duplicate_field(name),
        Cow::Borrowed(name) => crate::core::try_copy_string_for_decode(name)
            .map_or(Error::AllocationFailed, Error::duplicate_field),
    }
}

impl Parser<'_> {
    /// Skip an exact JSON value that will appear at `root_depth` in its enclosing document.
    #[doc(hidden)]
    pub fn skip_value_at_depth(&mut self, root_depth: usize) -> Result<(), Error> {
        let scan = self.preflight_value(root_depth, &mut [])?;
        if scan.profile.object_entries() == 0 && !scan.needs_number_check {
            self.i = scan.end;
            return Ok(());
        }

        // The maximum depth already covers every value in this exact
        // subtree. No user decoder runs during the semantic walk.
        let mut frames =
            try_decode_vec_with_capacity(scan.profile.max_nesting_depth() - root_depth)?;
        'parse: loop {
            self.skip_ws();
            match self.peek() {
                Some(b'{') => {
                    self.bump();
                    if !self.try_consume_char(b'}')? {
                        frames.push(Frame::Object {
                            keys: Keys::Inline(Default::default()),
                            pending: self.parse_object_key(MeasuredString::into_cow)?,
                        });
                        continue 'parse;
                    }
                }
                Some(b'[') => {
                    self.bump();
                    if !self.try_consume_char(b']')? {
                        frames.push(Frame::Array);
                        continue 'parse;
                    }
                }
                Some(b'"') => self.skip_string()?,
                _ => {
                    self.parse_primitive()?;
                }
            }
            while let Some(frame) = frames.last_mut() {
                match frame {
                    Frame::Array => {
                        if self.consume_separator_or_end(b']')? {
                            continue 'parse;
                        }
                    }
                    Frame::Object { keys, pending } => {
                        // Check duplicates after the complete child and its
                        // trailing whitespace to preserve error precedence.
                        self.skip_ws();
                        keys.insert(std::mem::take(pending))?;
                        if self.consume_separator_or_end(b'}')? {
                            *pending = self.parse_object_key(MeasuredString::into_cow)?;
                            continue 'parse;
                        }
                    }
                }
                frames.pop();
            }
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::{DecodeLimits, DecodeResourceError, with_decode_limits_measured},
        json::{parse_value, validate_json},
    };

    #[test]
    fn keyless_values_keep_the_exact_boundary_and_numeric_range() {
        for value in [
            r#"[null, true, false, [], {}, ["\uD83D\uDE00", "雪", -0]]"#,
            "[9999999999999999999, -999999999999999999]",
            "[340282366920938463463374607431768211455, -9223372036854775808]",
            "[1.0, -1e-8, 1e308]",
        ] {
            let input = format!("  {value} , 2");
            let mut parser = Parser::new(&input);
            parser.skip_value().unwrap();
            assert_eq!(parser.input_from_pos(), " , 2");
            assert!(validate_json(&input).is_err());
        }
        for input in [
            "[1e309]",
            "[[1e309],0]",
            "[340282366920938463463374607431768211456,1]",
            "[-9223372036854775809]",
            "[340282366920938463463374607431768211456]",
            "[1,]",
            r#"["\uD800"]"#,
            "[1e309,]",
        ] {
            assert_eq!(
                validate_json(input).unwrap_err().to_string(),
                parse_value(input).unwrap_err().to_string(),
                "{input}"
            );
        }
    }

    #[test]
    fn duplicate_keys_compare_decoded_text_and_stay_local_to_each_object() {
        for count in [1, 4, 5, 7, 8, 14, 15, 129] {
            let keys = (0..count)
                .map(|i| format!(r#""k{i}":0"#))
                .collect::<Vec<_>>()
                .join(",");
            let object = format!("{{{keys}}}");
            validate_json(&format!(r#"[{object}, {{"k0":{object}}}, {object}]"#)).unwrap();
            for repeated in ["k0", r"k\u0030"] {
                let duplicate = format!(r#"{{{keys}, "{repeated}":[1,2]  }} tail"#);
                let mut parser = Parser::new(&duplicate);
                assert!(
                    matches!(parser.skip_value(), Err(Error::DuplicateField { field }) if field == "k0")
                );
                assert_eq!(parser.input_from_pos(), "} tail");
            }
            let overflow = format!(r#"{{{keys}, "k0":1e309}}"#);
            assert_eq!(
                validate_json(&overflow).unwrap_err().to_string(),
                parse_value(&overflow).unwrap_err().to_string()
            );
        }
        for input in [r#"{"\u0061":1,"a":2}"#, r#"{"":0,"":1}"#] {
            assert!(matches!(
                validate_json(input),
                Err(Error::DuplicateField { .. })
            ));
        }
    }

    #[test]
    fn skip_charges_frames_key_bytes_and_table_growth_before_allocation() {
        let run = |input: &str, max_field, budget| {
            with_decode_limits_measured(DecodeLimits::new(128, max_field, 128, budget, 32), || {
                validate_json(input)
            })
        };
        let frame = size_of::<Frame<'_>>();
        for input in [r#"{"雪":1}"#, r#"{"\u96ea":1}"#] {
            let (result, usage) = run(input, 3, frame + 3);
            result.unwrap();
            assert_eq!(usage.total_allocated_bytes(), frame + 3);
            let (result, usage) = run(input, 2, frame + 3);
            assert_eq!(
                result
                    .unwrap_err()
                    .into_core_error()
                    .decode_resource_error(),
                Some(DecodeResourceError::FieldLengthExceeded {
                    length: 3,
                    limit: 2
                })
            );
            assert_eq!(usage.total_allocated_bytes(), frame);
            for (budget, expected) in [(frame - 1, 0), (frame + 2, frame)] {
                let (result, usage) = run(input, 3, budget);
                assert!(matches!(
                    result
                        .unwrap_err()
                        .into_core_error()
                        .decode_resource_error(),
                    Some(DecodeResourceError::TotalAllocationExceeded { .. })
                ));
                assert_eq!(usage.total_allocated_bytes(), expected);
            }
        }
        let table = |n| crate::core::owned_hash_table_allocation_bytes::<Key<'_>>(n).unwrap();
        // At capacity a duplicate still fits the current table. Charge the
        // incoming key but never reserve space for an eighth distinct name.
        let duplicate = r#"{"a":0,"b":0,"c":0,"d":0,"e":0,"f":0,"g":0,"\u0061":1}"#;
        let budget = frame + 8 + table(5);
        let (result, usage) = run(duplicate, 1, budget);
        assert!(matches!(result, Err(Error::DuplicateField { field }) if field == "a"));
        assert_eq!(usage.total_allocated_bytes(), budget);

        for count in [5, 8] {
            let keys = (0..count)
                .map(|i| format!(r#""{i}":null"#))
                .collect::<Vec<_>>()
                .join(",");
            let input = format!("{{{keys}}}");
            let budget = frame + count + table(5) + if count > 7 { table(8) } else { 0 };
            let (result, usage) = run(&input, 1, budget);
            result.unwrap();
            assert_eq!(usage.total_allocated_bytes(), budget);
            let (result, usage) = run(&input, 1, budget - 1);
            assert!(
                matches!(result.unwrap_err().into_core_error().decode_resource_error(),
                Some(DecodeResourceError::TotalAllocationExceeded { attempted, .. }) if attempted == budget as u64)
            );
            assert_eq!(usage.total_allocated_bytes(), budget - table(count));
        }
    }
}
