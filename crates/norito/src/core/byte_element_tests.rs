//! Block-framed one-byte elements must match the generic per-element codec exactly.

use super::*;

/// A one-byte payload without the `u8` byte-element hooks, so it takes the generic path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GenericByte(u8);

impl SerializePayload for GenericByte {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_all(&[self.0])?;
        Ok(())
    }
}

impl<'de> DeserializePayload<'de> for GenericByte {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("generic byte")
    }
    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, Error> {
        try_read_archived_bytes::<_, 1>(archived).map(|[byte]| Self(byte))
    }
}

/// Element-framed sequence of borrowed elements, encoded through `write_element_sequence`.
struct ElementSequence<'a, T>(&'a [T]);

impl<T: SerializePayload> SerializePayload for ElementSequence<'_, T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_element_sequence::<T, _>(writer, self.0.iter())
    }
}

/// Element-framed sequence held in one slice, encoded through `write_element_slice`.
struct ElementSlice<'a, T>(&'a [T]);

impl<T: SerializePayload> SerializePayload for ElementSlice<'_, T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_element_slice::<T>(writer, self.0)
    }
}

const LENGTHS: [usize; 17] = [
    0, 1, 2, 32, 33, 40, 41, 64, 113, 114, 128, 129, 256, 511, 513, 1952, 3309,
];

fn sample(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index * 37 + 11) as u8).collect()
}

fn generic(bytes: &[u8]) -> Vec<GenericByte> {
    bytes.iter().copied().map(GenericByte).collect()
}

fn layouts() -> [u8; 2] {
    [0, header_flags::COMPACT_LEN]
}

/// Encode through every destination kind and return the shared bytes.
fn encode_everywhere(value: &dyn SerializePayload) -> Vec<u8> {
    let mut buffer = Vec::new();
    serialize_to_buffer(value, &mut buffer).expect("buffer destination");
    let mut writer = Vec::new();
    serialize_to_writer(value, &mut writer).expect("writer destination");
    assert_eq!(writer, buffer);
    let mut sink = ByteSink::with_headroom(0, 0);
    value
        .serialize(&mut Encoder::for_byte_sink(&mut sink))
        .expect("byte sink destination");
    assert_eq!(sink.into_inner(), buffer);
    assert_eq!(encoded_payload_len(value).expect("counting"), buffer.len());
    buffer
}

#[test]
fn byte_element_sequences_match_generic_framing_in_every_destination() {
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in LENGTHS {
            let bytes = sample(len);
            let wrapped = generic(&bytes);
            let fast = encode_everywhere(&ElementSequence(&bytes));
            let slow = encode_everywhere(&ElementSequence(&wrapped));
            assert_eq!(fast, slow, "flags {flags:#x}, len {len}");
            let stride = if flags == 0 { 9 } else { 2 };
            assert_eq!(fast.len(), 8 + len * stride);
            // Compact-length use is recorded exactly when an element prefix is emitted.
            let (_, fast_flags) = crate::codec::encode_with_header_flags(&ElementSequence(&bytes));
            let (_, slow_flags) =
                crate::codec::encode_with_header_flags(&ElementSequence(&wrapped));
            assert_eq!(fast_flags, slow_flags, "flags {flags:#x}, len {len}");
        }
    }
}

#[test]
fn byte_element_slices_match_the_sequence_writer_in_every_destination() {
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in LENGTHS {
            let bytes = sample(len);
            let wrapped = generic(&bytes);
            // One-byte elements from a slice equal the iterator path in every layout.
            let slice = encode_everywhere(&ElementSlice(&bytes));
            assert_eq!(
                slice,
                encode_everywhere(&ElementSequence(&bytes)),
                "flags {flags:#x}, len {len}"
            );
            // Other element types take the sequence writer itself.
            let generic_slice = encode_everywhere(&ElementSlice(&wrapped));
            assert_eq!(
                generic_slice,
                encode_everywhere(&ElementSequence(&wrapped)),
                "flags {flags:#x}, len {len}"
            );
            // Element-framing layouts frame a byte exactly as a generic one-byte element; the
            // dense layout writes byte elements raw after the count.
            if is_dense_layout_code(flags) {
                assert_eq!(slice.len(), generic_slice.len() - len);
            } else {
                assert_eq!(slice, generic_slice, "flags {flags:#x}, len {len}");
            }
            let (_, slice_flags) = crate::codec::encode_with_header_flags(&ElementSlice(&bytes));
            let (_, sequence_flags) =
                crate::codec::encode_with_header_flags(&ElementSequence(&bytes));
            assert_eq!(slice_flags, sequence_flags, "flags {flags:#x}, len {len}");
        }
    }
}

#[test]
fn dense_slices_write_each_run_from_the_source() {
    struct Runs<'a> {
        count: Option<&'a [u8]>,
        bytes: &'a [u8],
    }
    impl Write for Runs<'_> {
        fn write(&mut self, run: &[u8]) -> std::io::Result<usize> {
            if let Some(count) = self.count.take() {
                assert_eq!(run, count);
            } else {
                let (expected, tail) = self.bytes.split_at(self.bytes.len().min(BYTE_ELEMENT_RUN));
                assert!(std::ptr::eq(run, expected));
                self.bytes = tail;
            }
            Ok(run.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    let bytes = sample(2 * BYTE_ELEMENT_RUN + 1);
    let mut prefix = Vec::new();
    write_seq_len(&mut prefix, bytes.len() as u64).unwrap();
    let mut runs = Runs {
        count: Some(&prefix),
        bytes: &bytes,
    };
    serialize_to_writer(&ElementSlice(&bytes), &mut runs).unwrap();
    assert!(runs.count.is_none() && runs.bytes.is_empty());
}

#[test]
fn byte_element_slices_keep_every_charge_and_refusal_of_the_sequence_writer() {
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in [0, 1, 2, 7, 40, 41, 255, 256, 257, 300, 600] {
            let bytes = sample(len);
            let exact = encoded_payload_len(&ElementSlice(&bytes)).unwrap();
            assert_eq!(
                exact,
                encoded_payload_len(&ElementSequence(&bytes)).unwrap()
            );
            // Counting the framed bytes must consume the same allowance.
            for maximum in [exact.saturating_sub(1), exact] {
                let slice = encoded_payload_len_bounded(&ElementSlice(&bytes), maximum);
                let sequence = encoded_payload_len_bounded(&ElementSequence(&bytes), maximum);
                assert_eq!(format!("{slice:?}"), format!("{sequence:?}"), "len {len}");
            }
            let charged = |value: &dyn SerializePayload, maximum| {
                let guard = encode_writers::CountBudgetGuard::enter(maximum);
                let mut out = Vec::new();
                let written = serialize_to_buffer(value, &mut out).is_ok();
                (written && guard.check().is_ok()).then_some(out)
            };
            for maximum in [len.saturating_sub(1), len, len + 1] {
                assert_eq!(
                    charged(&ElementSlice(&bytes), maximum),
                    charged(&ElementSequence(&bytes), maximum),
                    "len {len}, maximum {maximum}"
                );
            }
            // Bounded encode work reports the same verdict and usage for both writers.
            let framed = |value: &dyn SerializePayload, byte_visits| {
                let limits = EncodeWorkLimits {
                    max_frame_bytes: usize::MAX,
                    max_byte_visits: byte_visits,
                    max_operations: usize::MAX,
                    max_depth: 8,
                };
                format!(
                    "{:?}",
                    with_bounded_encode_work(limits, || {
                        let mut out = Vec::new();
                        serialize_to_buffer(value, &mut out).map(|()| out)
                    })
                )
            };
            for byte_visits in [0, len, 300 + 20 * len, usize::MAX] {
                assert_eq!(
                    framed(&ElementSlice(&bytes), byte_visits),
                    framed(&ElementSequence(&bytes), byte_visits),
                    "len {len}, byte visits {byte_visits}"
                );
            }
        }
    }
}

#[test]
fn framed_byte_runs_refuse_a_run_longer_than_their_block() {
    let run = sample(BYTE_ELEMENT_RUN + 1);
    let mut out = Vec::new();
    assert!(write_byte_block::<2, 4>(&mut Encoder::for_buffer(&mut out), &run[..5]).is_err());
    assert!(write_byte_block::<9, 4>(&mut Encoder::for_buffer(&mut out), &run[..5]).is_err());
    assert!(out.is_empty());
    for flags in layouts() {
        let compact = flags == header_flags::COMPACT_LEN;
        let stride = if compact { 2 } else { 9 };
        assert!(write_framed_byte_run(&mut Encoder::for_buffer(&mut out), &run, flags).is_err());
        assert!(out.is_empty());
        let mut counter = encode_writers::LengthCountingWriter::default();
        assert!(
            write_framed_byte_run(&mut Encoder::for_counting(&mut counter), &run, flags).is_err()
        );
        assert_eq!(counter.finish().unwrap(), 0);
        for len in [0, 1, 40, 41, 128, 129, BYTE_ELEMENT_RUN] {
            let mut framed = Vec::new();
            write_framed_byte_run(&mut Encoder::for_buffer(&mut framed), &run[..len], flags)
                .unwrap();
            let mut expected = Vec::new();
            for &byte in &run[..len] {
                if compact {
                    expected.push(1);
                } else {
                    expected.extend_from_slice(&1_u64.to_le_bytes());
                }
                expected.push(byte);
            }
            assert_eq!(framed, expected, "compact {compact}, len {len}");
            // A counting destination is told the framed length without the framed bytes.
            let mut counter = encode_writers::LengthCountingWriter::default();
            write_framed_byte_run(&mut Encoder::for_counting(&mut counter), &run[..len], flags)
                .unwrap();
            assert_eq!(counter.finish().unwrap(), len * stride);
        }
    }
}

#[test]
fn compact_marker_requires_a_complete_byte_run() {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let bytes = sample(BYTE_ELEMENT_RUN + 1);
    let slice = ElementSlice(&bytes);
    let iter = ElementSequence(&bytes);
    for value in [&slice as &dyn SerializePayload, &iter] {
        // The count fits. The destination then accepts only part of a run.
        for completed in [0, 1] {
            let _context = EncodeContextGuard::enter();
            let mut out = vec![0; 8 + completed * BYTE_ELEMENT_RUN * 2 + 1];
            let mut dest = out.as_mut_slice();
            assert!(value.serialize(&mut Encoder::new(&mut dest)).is_err());
            assert!(dest.is_empty());
            assert_eq!(compact_len_used(), completed == 1);
        }
    }
}

#[test]
fn byte_slice_lookahead_preserves_partial_charges_and_output() {
    use EncodeWorkRefusal::{ByteVisits, Operations};

    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let bytes = sample(2 * BYTE_ELEMENT_RUN + 2);
    let slice = ElementSlice(&bytes);
    let iter = ElementSequence(&bytes);
    // Count, scratch and one lookahead byte precede the runs. Each full run
    // adds 256 pushes, fixed-width framing and a compact write.
    let body = 2 * BYTE_ELEMENT_RUN;
    let visits_per_run = BYTE_ELEMENT_RUN + (2 * BYTE_ELEMENT_RUN) * 9 + body;
    let first = 8 + BYTE_ELEMENT_RUN + 1 + visits_per_run;
    let second = first + visits_per_run;
    let first_ops = 3 + BYTE_ELEMENT_RUN + 2;
    let second_ops = first_ops + BYTE_ELEMENT_RUN + 2;
    for value in [&slice as &dyn SerializePayload, &iter] {
        for (visits, operations, reason, written, left) in [
            (300, 100, ByteVisits, 8, (0, 62)),
            (300, 38, Operations, 8, (0, 0)),
            (first, first_ops - 1, Operations, 8, (body, 0)),
            (first, first_ops, Operations, 8 + body, (0, 0)),
            (first, first_ops + 1, ByteVisits, 8 + body, (0, 1)),
            (second + 1, second_ops, Operations, 8 + 2 * body, (1, 0)),
        ] {
            let mut out = Vec::new();
            let mut budget = EncodeWorkBudget::new(visits, operations);
            let result = with_cumulative_encode_work(&mut budget, || {
                let limits = EncodeWorkLimits {
                    max_frame_bytes: usize::MAX,
                    max_byte_visits: usize::MAX,
                    max_operations: usize::MAX,
                    max_depth: 8,
                };
                with_bounded_encode_work(limits, || {
                    value.serialize(&mut Encoder::for_buffer(&mut out))
                })
            })
            .unwrap();
            assert!(
                matches!(result, Err(BoundedEncodeWorkError::Refused(actual)) if actual == reason)
            );
            assert_eq!(out.len(), written);
            assert_eq!(budget.remaining_byte_visits(), left.0);
            assert_eq!(budget.remaining_operations(), left.1);
        }
    }
}

#[test]
fn byte_element_count_allowance_matches_generic_measurement() {
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in [0, 1, 2, 7, 600] {
            let bytes = sample(len);
            let wrapped = generic(&bytes);
            let exact = encoded_payload_len(&ElementSequence(&bytes)).unwrap();
            for maximum in [exact.saturating_sub(1), exact] {
                let fast = encoded_payload_len_bounded(&ElementSequence(&bytes), maximum);
                let slow = encoded_payload_len_bounded(&ElementSequence(&wrapped), maximum);
                assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "len {len}");
            }
            // A real byte destination inside a bounded count charges each nested
            // one-byte element measurement, as the generic path does.
            let charged = |value: &dyn SerializePayload, maximum| {
                let guard = encode_writers::CountBudgetGuard::enter(maximum);
                let mut out = Vec::new();
                let written = serialize_to_buffer(value, &mut out).is_ok();
                written && guard.check().is_ok()
            };
            for maximum in [len.saturating_sub(1), len, len + 1] {
                assert_eq!(
                    charged(&ElementSequence(&bytes), maximum),
                    charged(&ElementSequence(&wrapped), maximum),
                    "len {len}, maximum {maximum}"
                );
            }
        }
    }
}

#[test]
fn byte_element_sequence_iterator_cardinality_errors_are_preserved() {
    #[derive(Clone)]
    struct Lying<'a>(&'a [u8], usize);
    impl Iterator for Lying<'_> {
        type Item = u8;
        fn next(&mut self) -> Option<u8> {
            let (first, rest) = self.0.split_first()?;
            self.0 = rest;
            Some(*first)
        }
    }
    impl ExactSizeIterator for Lying<'_> {
        fn len(&self) -> usize {
            self.1
        }
    }
    let bytes = sample(258);
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let dense = is_dense_layout_code(flags);
        // A short iterator flushes its tail. An extra item fails before flushing.
        // Dense runs flush at byte 256, framed runs on the next accepted byte.
        for (actual, reported, written) in [
            (5, 4, 0),
            (5, 6, 5),
            (256, 255, 0),
            (257, 256, if dense { 256 } else { 0 }),
            (258, 257, 256),
            (255, 256, 255),
            (256, 257, 256),
            (257, 258, 257),
        ] {
            let iter = Lying(&bytes[..actual], reported);
            let mut counter = LengthCountingWriter::default();
            let mut out = Vec::new();
            for mut writer in [
                Encoder::for_buffer(&mut out),
                Encoder::for_counting(&mut counter),
            ] {
                assert!(matches!(
                    write_element_sequence::<u8, _>(&mut writer, iter.clone()),
                    Err(Error::LengthMismatch)
                ));
            }
            let mut expected = Vec::new();
            write_seq_len(&mut expected, reported as u64).unwrap();
            for &byte in &bytes[..written] {
                if !dense {
                    write_len_with_flags(&mut expected, 1, flags).unwrap();
                }
                expected.push(byte);
            }
            assert_eq!(out, expected, "flags {flags:#x}, {actual} of {reported}");
            assert_eq!(counter.finish().unwrap(), expected.len());
        }
    }
}

macro_rules! byte_arrays {
    ($($len:literal),+ $(,)?) => {
        #[test]
        fn byte_element_arrays_match_generic_framing_and_decode_identically() {
            for flags in layouts() {
                let _flags = DecodeFlagsGuard::enter(flags);
                $({
                    let bytes: [u8; $len] = core::array::from_fn(|index| (index * 13 + 5) as u8);
                    let wrapped: [GenericByte; $len] = bytes.map(GenericByte);
                    let fast = encode_everywhere(&bytes);
                    let slow = encode_everywhere(&wrapped);
                    assert_eq!(fast, slow, "flags {flags:#x}, len {}", $len);
                    let mut tail = fast.clone();
                    tail.extend_from_slice(&[0xAA, 0x01]);
                    let decoded = decode_element_framed_byte_array::<$len>(&tail).unwrap();
                    assert_eq!(decoded, (bytes, fast.len()));
                    assert_eq!(
                        decoded,
                        decode_element_framed_byte_array_by_element::<$len>(&tail).unwrap()
                    );
                    assert_eq!(
                        decode_field_canonical::<[u8; $len]>(&fast).unwrap(),
                        (bytes, fast.len())
                    );
                    let zero = DecodeLimits::new(0, usize::MAX, 0, 0, 0);
                    let (result, usage) = with_decode_limits_measured(zero, || {
                        <[u8; $len] as DecodeFromSlice>::decode_from_slice(&fast)
                    });
                    assert_eq!(result.unwrap(), (bytes, fast.len()));
                    assert_eq!(usage.total_allocated_bytes(), 0);
                    // The per-element field ceiling is unchanged.
                    let narrow = DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 8);
                    let fast = with_decode_limits(narrow, || {
                        decode_element_framed_byte_array::<$len>(&fast)
                    });
                    let slow = with_decode_limits(narrow, || {
                        decode_element_framed_byte_array_by_element::<$len>(&tail)
                    });
                    assert_eq!(format!("{fast:?}"), format!("{slow:?}"));
                })+
            }
        }
    };
}
byte_arrays!(0, 1, 2, 32, 64, 1952, 3309);

#[test]
fn byte_array_decoder_requires_the_exact_element_type_even_for_empty_arrays() {
    assert!(byte_array_decoder::<u8, 0>().is_some());
    assert!(byte_array_decoder::<GenericByte, 0>().is_none());
    assert!(byte_array_decoder::<i8, 3>().is_none());
    assert!(byte_array_decoder::<GenericByte, 3>().is_none());
}

#[test]
fn archived_byte_arrays_record_only_their_prefix_at_a_nested_offset() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let expected = [0, 128, 255_u8];
        let mut frame = vec![0xaa, 0xbb];
        serialize_to_buffer(&expected, &mut frame).unwrap();
        let end = frame.len();
        frame.push(0xcc);

        let _payload = PayloadCtxGuard::enter(&frame);
        let tail = &frame[2..];
        let empty = borrowed_archived_marker::<[u8; 0]>(tail);
        assert_eq!(<[u8; 0]>::try_deserialize(empty).unwrap(), [0_u8; 0]);
        assert_eq!(payload_ctx_max_access(), Some(0));
        let archived = borrowed_archived_marker::<[u8; 3]>(tail);
        assert_eq!(<[u8; 3]>::try_deserialize(archived).unwrap(), expected);
        assert_eq!(payload_ctx_max_access(), Some(end));
        assert_eq!(
            <[u8; 3]>::decode_from_slice(tail).unwrap(),
            (expected, end - 2)
        );
    }
}

/// Compare the canonical byte path with the generic per-element decoder.
fn assert_same_sequence_decode(bytes: &[u8], limits: DecodeLimits) {
    let (fast, fast_usage) = with_decode_limits_measured(limits, || {
        decode_element_sequence_from_slice_serial::<u8>(bytes)
    });
    let (slow, slow_usage) = with_decode_limits_measured(limits, || {
        decode_element_sequence_from_slice_serial::<GenericByte>(bytes).map(|(values, used)| {
            let values: Vec<u8> = values.into_iter().map(|value| value.0).collect();
            (values, used)
        })
    });
    assert_eq!(
        format!("{fast:?}"),
        format!("{slow:?}"),
        "input {bytes:02x?}, limits {limits:?}"
    );
    assert_eq!(
        fast_usage, slow_usage,
        "input {bytes:02x?}, limits {limits:?}"
    );
}

#[test]
fn byte_element_sequence_decode_matches_generic_values_errors_and_charges() {
    let unbounded = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 8);
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in LENGTHS {
            let bytes = sample(len);
            let mut encoded = Vec::new();
            serialize_to_buffer(&ElementSequence(&bytes), &mut encoded).unwrap();
            let (decoded, used) =
                decode_element_sequence_from_slice_serial::<u8>(&encoded).unwrap();
            assert_eq!((decoded, used), (bytes.clone(), encoded.len()));
            assert_same_sequence_decode(&encoded, unbounded);
            let mut tail = encoded.clone();
            tail.extend_from_slice(&[0x01, 0x02]);
            assert_same_sequence_decode(&tail, unbounded);
            let (_, usage) = with_decode_limits_measured(unbounded, || {
                decode_element_sequence_from_slice_serial::<u8>(&encoded)
            });
            // Every allocation ceiling around the measured charge reaches the same verdict,
            // including the reported refusal and partially charged counters.
            let charged = usage.total_allocated_bytes();
            for allocation in [
                0,
                len,
                charged.saturating_sub(len + 1),
                charged.saturating_sub(1),
                charged,
            ]
            .into_iter()
            .filter(|allocation| *allocation <= charged)
            {
                let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, allocation, 8);
                assert_same_sequence_decode(&encoded, limits);
            }
            for limits in [
                DecodeLimits::new(len.saturating_sub(1), usize::MAX, usize::MAX, usize::MAX, 8),
                DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 8),
                DecodeLimits::new(usize::MAX, usize::MAX, len.saturating_sub(1), usize::MAX, 8),
                DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0),
            ] {
                assert_same_sequence_decode(&encoded, limits);
            }
        }
    }
}

#[test]
fn byte_element_sequence_decode_preserves_every_malformed_rejection() {
    let unbounded = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 8);
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        for len in [0, 1, 3] {
            let bytes = sample(len);
            let mut encoded = Vec::new();
            serialize_to_buffer(&ElementSequence(&bytes), &mut encoded).unwrap();
            for end in 0..encoded.len() {
                assert_same_sequence_decode(&encoded[..end], unbounded);
            }
            for index in 0..encoded.len() {
                for replacement in [0x00, 0x01, 0x02, 0x7f, 0x80, 0x81, 0xff] {
                    let mut changed = encoded.clone();
                    changed[index] = replacement;
                    assert_same_sequence_decode(&changed, unbounded);
                }
            }
        }
        // Overlong compact prefixes and wider elements stay generic rejections.
        let mut overlong = 1_u64.to_le_bytes().to_vec();
        overlong.extend_from_slice(&[0x81, 0x00, 0x05]);
        assert_same_sequence_decode(&overlong, unbounded);
        let mut wide = 1_u64.to_le_bytes().to_vec();
        write_len_to_vec_with_flags(&mut wide, 2, flags);
        wide.extend_from_slice(&[0x05, 0x06]);
        assert_same_sequence_decode(&wide, unbounded);
        let mut huge = u64::MAX.to_le_bytes().to_vec();
        huge.extend_from_slice(&[0x01, 0x05]);
        assert_same_sequence_decode(&huge, unbounded);
    }
}

#[test]
fn byte_element_array_decode_preserves_every_malformed_rejection() {
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        let bytes: [u8; 3] = [0x10, 0x20, 0x30];
        let mut encoded = Vec::new();
        serialize_to_buffer(&bytes, &mut encoded).unwrap();
        let mut inputs = (0..encoded.len())
            .map(|end| encoded[..end].to_vec())
            .collect::<Vec<_>>();
        for index in 0..encoded.len() {
            for replacement in [0x00, 0x01, 0x02, 0x80, 0x81, 0xff] {
                let mut changed = encoded.clone();
                changed[index] = replacement;
                inputs.push(changed);
            }
        }
        for input in inputs {
            let fast = decode_element_framed_byte_array::<3>(&input);
            let slow = decode_element_framed_byte_array_by_element::<3>(&input);
            assert_eq!(
                format!("{fast:?}"),
                format!("{slow:?}"),
                "input {input:02x?}"
            );
        }
    }
}

#[test]
fn invalid_byte_array_element_records_its_prefix_without_charging_its_body() {
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        let mut bytes = encode_everywhere(&[0x11_u8, 0x22]);
        let second = bytes.len() / 2;
        let prefix_end = bytes.len() - 1;
        bytes[second] = 2;
        bytes.push(0x33);
        for input in [&bytes[..prefix_end], &bytes[..prefix_end + 1], &bytes[..]] {
            with_payload_ctx_flags(input, flags, || {
                let limits = DecodeLimits::new(0, 2, 0, 0, 0);
                let (result, usage) =
                    with_decode_limits_measured(limits, || <[u8; 2]>::decode_from_slice(input));
                assert!(matches!(result, Err(Error::LengthMismatch)));
                assert_eq!(payload_ctx_max_access(), Some(prefix_end));
                assert_eq!(usage.total_allocated_bytes(), 0);
            });
        }
    }
}

#[test]
fn byte_array_late_bad_prefix_defers_field_limits_to_the_element_decoder() {
    let hash = core::array::from_fn::<_, 32, _>(|i| (i * 13 + 5) as u8);
    for flags in layouts() {
        let _flags = DecodeFlagsGuard::enter(flags);
        let mut bytes = encode_everywhere(&hash);
        let stride = bytes.len() / hash.len();
        bytes[31 * stride] = 2;

        // A zero ceiling rejects the first valid element. A ceiling of one
        // reaches the final invalid prefix. The probe must defer both errors.
        for (limit, expected_length) in [(0, 1), (1, 2)] {
            let limits = DecodeLimits::new(usize::MAX, limit, usize::MAX, usize::MAX, 8);
            with_payload_ctx_flags(&bytes, flags, || {
                let access = payload_ctx_max_access();
                let probe = with_decode_limits(limits, || {
                    byte_sequence::decode_canonical_byte_array::<32>(&bytes, flags)
                });
                assert!(matches!(probe, Ok(None)));
                assert_eq!(payload_ctx_max_access(), access);
            });
            let decoded =
                with_decode_limits(limits, || decode_element_framed_byte_array::<32>(&bytes));
            assert!(
                matches!(decoded, Err(Error::FieldLengthExceeded { length, limit: actual })
                if length == expected_length && actual == limit as u64)
            );
        }
    }
}

#[test]
fn reserve_decode_allocation_units_matches_sequential_one_byte_charges() {
    for (outer, inner, units) in [(10, 4, 3), (10, 4, 5), (3, 10, 5), (5, 5, 5), (0, 9, 1)] {
        let measure = |batched: bool| {
            let outer_limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, outer, 8);
            let inner_limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, inner, 8);
            with_decode_limits_measured(outer_limits, || {
                let inner = with_decode_limits_measured(inner_limits, || {
                    if batched {
                        reserve_decode_allocation_units(units)
                    } else {
                        (0..units).try_for_each(|_| reserve_decode_allocation(1))
                    }
                });
                Ok::<_, Error>((format!("{:?}", inner.0), inner.1))
            })
        };
        let (batched, batched_outer) = measure(true);
        let (sequential, sequential_outer) = measure(false);
        assert_eq!(
            batched.unwrap(),
            sequential.unwrap(),
            "{outer} {inner} {units}"
        );
        assert_eq!(batched_outer, sequential_outer, "{outer} {inner} {units}");
    }
}
