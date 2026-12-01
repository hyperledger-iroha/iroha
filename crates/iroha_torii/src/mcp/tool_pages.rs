//! Index and emit contiguous ranges of canonical, visible MCP tool descriptors.

use norito::json::{
    self, BoundedJsonError, FastJsonWrite, JsonWriteSink, Value, bounded_json_value_len_at_depth,
};

#[derive(Clone, Copy)]
struct Offset {
    // One comma per descriptor makes the size of any range a subtraction.
    bytes_with_commas: usize,
    // A range is measurable exactly when its endpoints have the same count.
    unmeasurable: usize,
    cursor_bytes: usize,
}

/// Canonical descriptors for one node's immutable tool registry and visibility policy.
pub(crate) struct DiscoveryCatalog {
    offsets: Vec<Offset>,
    wire: Box<str>,
    // Only descriptors that cannot appear on the wire need a value for ordered error probes.
    unmeasurable: Vec<Value>,
    pub(super) toolset_version: String,
}

impl DiscoveryCatalog {
    pub(super) fn new(descriptors: impl IntoIterator<Item = Value>) -> Self {
        let mut hasher = blake3::Hasher::new();
        let mut wire = String::new();
        let mut unmeasurable = Vec::new();
        let mut offsets = vec![Offset {
            bytes_with_commas: 0,
            unmeasurable: 0,
            cursor_bytes: 0,
        }];
        for descriptor in descriptors {
            let start = wire.len();
            descriptor.write_json(&mut wire);
            hasher.update(&wire.as_bytes()[start..]);
            hasher.update(b"\n");
            // Hash every descriptor. Only keep wire bytes that Norito admits inside
            // the JSON-RPC object, result object and tools array at depth three.
            match bounded_json_value_len_at_depth(&descriptor, usize::MAX, 3) {
                Ok(size) => {
                    debug_assert_eq!(size, wire.len() - start);
                    wire.push(',');
                }
                Err(_) => {
                    wire.truncate(start);
                    unmeasurable.push(descriptor);
                }
            }
            let end = offsets.len();
            offsets.push(Offset {
                bytes_with_commas: wire.len(),
                unmeasurable: unmeasurable.len(),
                cursor_bytes: br#","nextCursor":"""#.len() + end.ilog10() as usize + 1,
            });
        }
        offsets.last_mut().expect("initial offset").cursor_bytes = 0;
        Self {
            offsets,
            wire: wire.into_boxed_str(),
            unmeasurable,
            toolset_version: hasher.finalize().to_hex().to_string(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    /// Slice between two admitted offsets, dropping the last stored comma.
    pub(super) fn page(&self, envelope: Value, start: usize, end: usize) -> ToolPage<'_> {
        let first = self.offsets[start];
        let last = self.offsets[end];
        assert_eq!(first.unmeasurable, last.unmeasurable);
        let contents = &self.wire[first.bytes_with_commas..last.bytes_with_commas];
        ToolPage {
            envelope,
            contents: contents.strip_suffix(',').unwrap_or(contents),
        }
    }

    /// Last exclusive end admitted by greedy pagination, after subtracting the empty envelope.
    pub(super) fn fitting_end(&self, start: usize, limit: usize, available: usize) -> usize {
        if start == limit {
            return start;
        }
        let base = self.offsets[start];
        let fits = |end: &Offset| {
            end.unmeasurable == base.unmeasurable
                && (end.bytes_with_commas - base.bytes_with_commas - 1) as u128
                    + end.cursor_bytes as u128
                    <= available as u128
        };
        let ends = &self.offsets[start + 1..=limit];
        // Cursor widths never decrease until the terminal page drops nextCursor.
        // Test the last candidate separately so a smaller final envelope cannot
        // skip an earlier candidate that the byte cap already refused.
        let (last, preceding) = ends.split_last().expect("nonempty range");
        let count = preceding.partition_point(fits);
        start + count + usize::from(count == preceding.len() && fits(last))
    }

    pub(super) fn unmeasurable(&self, index: usize) -> Option<&Value> {
        let prior = self.offsets[index].unmeasurable;
        (prior != self.offsets[index + 1].unmeasurable).then(|| &self.unmeasurable[prior])
    }

    /// Bytes to subtract before probing one more descriptor, including its separator.
    pub(super) fn bytes_before_next(&self, start: usize, end: usize) -> usize {
        self.offsets[end].bytes_with_commas - self.offsets[start].bytes_with_commas
    }
}

/// A request-local, decorated envelope borrowing the admitted catalog range.
pub(super) struct ToolPage<'a> {
    pub(super) envelope: Value,
    contents: &'a str,
}

impl FastJsonWrite for ToolPage<'_> {
    fn write_json(&self, output: &mut String) {
        json::write_json_unbounded(self, output);
    }

    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_object_with_field(output, &self.envelope, "result", |result, output| {
            write_object_with_field(output, result, "tools", |_, output| {
                json::write_json_container(output, '[', ']', |output| {
                    output.push_str(self.contents)
                })
            })
        })
    }
}

/// Walk the ordinary envelope in canonical map order, replacing just the designated field.
fn write_object_with_field(
    output: &mut dyn JsonWriteSink,
    object: &Value,
    field: &str,
    write: impl Fn(&Value, &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>,
) -> Result<(), BoundedJsonError> {
    let map = object.as_object().expect("tools/list envelope object");
    json::write_json_container(output, '{', '}', |output| {
        for (i, (key, value)) in map.iter().enumerate() {
            if i != 0 {
                output.push(',')?;
            }
            json::write_json_string_to(key, output)?;
            output.push(':')?;
            if key == field {
                write(value, output)?;
            } else {
                value.write_json_to(output)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::json::{self, Map};

    #[test]
    fn cached_pages_match_bounded_value_bytes_for_every_range() {
        let controls: String = (0..=31).map(char::from).collect();
        let tools = vec![
            Value::Object(Map::from([(
                "key\"\\日本語".into(),
                Value::String(format!("{controls}🦀,\"tools\":[]")),
            )])),
            Value::Array(vec![
                Value::from(i64::MIN),
                Value::Number(json::native::Number::U128(u128::MAX)),
                Value::Number(json::native::Number::F64(-0.0)),
                Value::Number(json::native::Number::F64(1.25e20)),
                Value::Number(json::native::Number::F64(f64::INFINITY)),
            ]),
            Value::Object(Map::new()),
        ];
        let catalog = DiscoveryCatalog::new(tools.clone());
        for start in 0..=tools.len() {
            for end in start..=tools.len() {
                let envelope = norito::json!({
                    "id": "request with quotes \"tools\":[]",
                    "jsonrpc": "2.0",
                    "result": { "_meta": { "工具": true }, "tools": [], "ttlMs": 30000 }
                });
                let mut expected = envelope.clone();
                expected
                    .get_mut("result")
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .insert("tools".into(), Value::Array(tools[start..end].to_vec()));
                let bytes = json::to_json_bounded_boxed(&expected, usize::MAX).unwrap();
                let page = catalog.page(envelope, start, end);
                assert_eq!(
                    json::to_json_bounded_boxed(&page, bytes.len()).unwrap(),
                    bytes
                );
                assert_eq!(json::to_string(&page).unwrap().as_bytes(), &*bytes);
                assert!(matches!(
                    json::to_json_bounded_boxed(&page, bytes.len() - 1),
                    Err(BoundedJsonError::BodyTooLarge)
                ));
            }
        }
    }

    #[test]
    fn indexed_page_ends_match_greedy_wire_sizes_at_cursor_and_byte_boundaries() {
        let tools: Vec<_> = (0_u64..103)
            .map(|i| match i % 3 {
                0 => Value::from("日本語\n\""),
                1 => Value::from(i),
                _ => Value::Array(Vec::new()),
            })
            .collect();
        let index = DiscoveryCatalog::new(tools.clone());
        // Include 9 -> 10, 99 -> 100, and a terminal cursor whose removal
        // makes the last candidate smaller than its predecessor.
        for start in [0, 7, 9, 97, 99, 102, 103] {
            for limit in start..=tools.len().min(start + 6) {
                let sizes: Vec<_> = (start + 1..=limit)
                    .map(|end| {
                        let mut result = Map::new();
                        result.insert("tools".into(), Value::Array(tools[start..end].to_vec()));
                        if end < tools.len() {
                            result.insert("nextCursor".into(), Value::from(end.to_string()));
                        }
                        json::to_json_bounded_boxed(&Value::Object(result), usize::MAX)
                            .unwrap()
                            .len()
                            - br#"{"tools":[]}"#.len()
                    })
                    .collect();
                for available in 0..=sizes.iter().copied().max().unwrap_or(0) + 1 {
                    let expected = start
                        + sizes
                            .iter()
                            .take_while(|&&bytes| bytes <= available)
                            .count();
                    assert_eq!(
                        index.fitting_end(start, limit, available),
                        expected,
                        "start={start}, limit={limit}, available={available}"
                    );
                }
            }
        }
    }

    #[test]
    fn page_index_admits_empty_terminals_at_the_final_envelope_depth() {
        // A listed descriptor sits inside the JSON-RPC object, result object and tools array.
        for empty in [Value::Array(Vec::new()), Value::Object(Map::new())] {
            let descriptor = (0..json::MAX_JSON_VALUE_NESTING_DEPTH - 4)
                .fold(empty, |child, _| Value::Array(vec![child]));
            let wire_size = json::to_json_bounded_boxed(&descriptor, usize::MAX)
                .unwrap()
                .len();
            let index = DiscoveryCatalog::new([descriptor.clone()]);
            assert_eq!(index.fitting_end(0, 1, wire_size), 1);
            assert_eq!(index.fitting_end(0, 1, wire_size - 1), 0);
            assert!(
                DiscoveryCatalog::new([Value::Array(vec![descriptor])])
                    .unmeasurable(0)
                    .is_some()
            );
        }
    }

    #[test]
    fn unmeasurable_descriptor_blocks_only_ranges_containing_it() {
        let mut deep = Value::Null;
        for _ in 0..json::MAX_JSON_VALUE_NESTING_DEPTH - 3 {
            deep = Value::Array(vec![deep]);
        }
        assert!(json::to_json_bounded_boxed(&deep, usize::MAX).is_ok());
        let index = DiscoveryCatalog::new([Value::Bool(true), deep, Value::Bool(false)]);
        assert!(index.unmeasurable(1).is_some());
        assert!(index.unmeasurable(2).is_none());
        assert_eq!(index.fitting_end(0, 3, usize::MAX), 1);
        assert_eq!(index.bytes_before_next(0, 1), b"true,".len());
        assert_eq!(index.fitting_end(1, 3, usize::MAX), 1);
        assert_eq!(index.fitting_end(2, 3, b"false".len()), 3);
    }
}
