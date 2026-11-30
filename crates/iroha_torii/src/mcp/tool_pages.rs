//! Exact range sizes for the visible descriptors in a `tools/list` response.

use norito::json::{Value, bounded_json_value_len_at_depth};

#[derive(Clone, Copy)]
struct Offset {
    // One comma per descriptor makes the size of any range a subtraction.
    bytes_with_commas: u128,
    // A range is measurable exactly when its endpoints have the same count.
    unmeasurable: usize,
    cursor_bytes: usize,
}

pub(super) struct PageIndex {
    offsets: Vec<Offset>,
}

impl PageIndex {
    pub(super) fn new(descriptors: &[Value]) -> Self {
        let mut offset = Offset {
            bytes_with_commas: 0,
            unmeasurable: 0,
            cursor_bytes: 0,
        };
        let mut offsets = Vec::with_capacity(descriptors.len() + 1);
        offsets.push(offset);
        for (index, descriptor) in descriptors.iter().enumerate() {
            // A descriptor is inside the JSON-RPC object, result object and tools array.
            match bounded_json_value_len_at_depth(descriptor, usize::MAX, 3) {
                Ok(size) => offset.bytes_with_commas += size as u128 + 1,
                Err(_) => offset.unmeasurable += 1,
            }
            let end = index + 1;
            offset.cursor_bytes = if end == descriptors.len() {
                0
            } else {
                br#","nextCursor":"""#.len() + end.ilog10() as usize + 1
            };
            offsets.push(offset);
        }
        Self { offsets }
    }

    /// Last exclusive end admitted by greedy pagination, after subtracting the empty envelope.
    pub(super) fn fitting_end(&self, start: usize, limit: usize, available: usize) -> usize {
        if start == limit {
            return start;
        }
        let base = self.offsets[start];
        let fits = |end: &Offset| {
            end.unmeasurable == base.unmeasurable
                && end.bytes_with_commas - base.bytes_with_commas - 1 + end.cursor_bytes as u128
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

    pub(super) fn is_unmeasurable(&self, index: usize) -> bool {
        self.offsets[index + 1].unmeasurable != self.offsets[index].unmeasurable
    }

    /// Bytes to subtract before probing one more descriptor, including its separator.
    pub(super) fn bytes_before_next(&self, start: usize, end: usize) -> usize {
        usize::try_from(self.offsets[end].bytes_with_commas - self.offsets[start].bytes_with_commas)
            .expect("admitted range fits the request budget including its envelope")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::json::{self, Map};

    #[test]
    fn indexed_page_ends_match_greedy_wire_sizes_at_cursor_and_byte_boundaries() {
        let tools: Vec<_> = (0_u64..103)
            .map(|i| match i % 3 {
                0 => Value::from("日本語\n\""),
                1 => Value::from(i),
                _ => Value::Array(Vec::new()),
            })
            .collect();
        let index = PageIndex::new(&tools);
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
            let index = PageIndex::new(std::slice::from_ref(&descriptor));
            assert_eq!(index.fitting_end(0, 1, wire_size), 1);
            assert_eq!(index.fitting_end(0, 1, wire_size - 1), 0);
            assert!(PageIndex::new(&[Value::Array(vec![descriptor])]).is_unmeasurable(0));
        }
    }

    #[test]
    fn unmeasurable_descriptor_blocks_only_ranges_containing_it() {
        let mut deep = Value::Null;
        for _ in 0..json::MAX_JSON_VALUE_NESTING_DEPTH - 3 {
            deep = Value::Array(vec![deep]);
        }
        assert!(json::to_json_bounded_boxed(&deep, usize::MAX).is_ok());
        let index = PageIndex::new(&[Value::Bool(true), deep, Value::Bool(false)]);
        assert!(index.is_unmeasurable(1));
        assert!(!index.is_unmeasurable(2));
        assert_eq!(index.fitting_end(0, 3, usize::MAX), 1);
        assert_eq!(index.bytes_before_next(0, 1), b"true,".len());
        assert_eq!(index.fitting_end(1, 3, usize::MAX), 1);
        assert_eq!(index.fitting_end(2, 3, b"false".len()), 3);
    }
}
