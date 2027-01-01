//! Allocation and wire-parity checks for exact-length nested serialization.
use norito::core::{
    DecodeFlagsGuard, Encoder, Error, NoritoSerialize, SerializePayload, header_flags,
    serialize_to_buffer,
};
use norito::{decode_canonical, encode_canonical, verify_exact_frame};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    collections::BTreeMap,
};
mod allocations;
#[path = "fixed_frame.rs"]
mod fixed_frame;
struct TrackingAllocator;
thread_local! {
    static REFUSE_SIZE: Cell<usize> = const { Cell::new(0) };
    static MATCHES_BEFORE_REFUSAL: Cell<usize> = const { Cell::new(usize::MAX) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static REQUESTED_ALLOCATION_BYTES: Cell<usize> = const { Cell::new(0) };
    static LARGE_ALLOCATION_THRESHOLD: Cell<usize> = const { Cell::new(usize::MAX) };
    static LARGE_ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}
fn track_allocation(size: usize) {
    if TRACKING.get() {
        ALLOCATIONS.set(ALLOCATIONS.get() + 1);
        REQUESTED_ALLOCATION_BYTES.set(REQUESTED_ALLOCATION_BYTES.get().saturating_add(size));
        if size >= LARGE_ALLOCATION_THRESHOLD.get() {
            LARGE_ALLOCATIONS.set(LARGE_ALLOCATIONS.get() + 1);
        }
    }
}
#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if REFUSE_SIZE.with(|size| size.get() == layout.size())
            && MATCHES_BEFORE_REFUSAL.with(|remaining| {
                let current = remaining.get();
                if current == 0 {
                    true
                } else {
                    remaining.set(current - 1);
                    false
                }
            })
        {
            return core::ptr::null_mut();
        }
        track_allocation(layout.size());
        // SAFETY: this allocator delegates the request unchanged to System.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        track_allocation(layout.size());
        // SAFETY: the original zeroed request is delegated unchanged.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` came from the matching System allocation.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        track_allocation(new_size);
        // SAFETY: `ptr` and `layout` came from System and `new_size` is forwarded.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}
fn allocations_during(operation: impl FnOnce()) -> usize {
    TRACKING.with(|tracking| tracking.set(false));
    ALLOCATIONS.with(|allocations| allocations.set(0));
    TRACKING.with(|tracking| tracking.set(true));
    operation();
    TRACKING.with(|tracking| tracking.set(false));
    ALLOCATIONS.with(Cell::get)
}

fn single_allocation_block(encode: impl Fn() -> Vec<u8>) -> Vec<u8> {
    let mut actual = encode();
    REQUESTED_ALLOCATION_BYTES.with(|bytes| bytes.set(0));
    let calls = allocations_during(|| actual = encode());
    let requested = REQUESTED_ALLOCATION_BYTES.with(Cell::get);
    assert_eq!(calls, 1);
    assert_eq!(requested, actual.len());
    actual
}

#[test]
fn finishing_unread_large_fields_uses_no_heap_scratch() {
    use norito::{StreamMapIter, StreamSeqIter, to_bytes};
    use std::io::Cursor;

    let data = vec![0xa5_u8; 1024 * 1024 + 1];
    let seq = to_bytes(&vec![vec![1_u8], data.clone()]).unwrap();
    let map = to_bytes(&BTreeMap::from([(1_u8, vec![2_u8]), (3, data)])).unwrap();
    let mut seq = StreamSeqIter::<Vec<u8>>::new(Cursor::new(seq)).unwrap();
    let mut map = StreamMapIter::<u8, Vec<u8>>::new_btree(Cursor::new(map)).unwrap();
    assert_eq!(seq.next().unwrap().unwrap(), [1]);
    assert_eq!(map.next().unwrap().unwrap(), (1, vec![2]));
    assert_eq!(allocations_during(|| seq.finish().unwrap()), 0);
    assert_eq!(allocations_during(|| map.finish().unwrap()), 0);
}

#[test]
fn stream_map_and_byte_vector_reserve_exact_storage_or_report_refusal() {
    use norito::{StreamMapIter, stream_vec_collect_from_reader, to_bytes};
    use std::io::Cursor;

    let frame = to_bytes(&BTreeMap::from([(1_u8, 2_u32)])).unwrap();
    let open = || StreamMapIter::<u8, u32>::new_btree(Cursor::new(frame.clone())).unwrap();
    let mut iter = open();
    REQUESTED_ALLOCATION_BYTES.set(0);
    let calls = allocations_during(|| assert_eq!(iter.next().unwrap().unwrap(), (1, 2)));
    assert_eq!(calls, 2);
    assert_eq!(REQUESTED_ALLOCATION_BYTES.get(), 5);

    let mut iter = open();
    let size = REFUSE_SIZE.replace(4);
    let matches = MATCHES_BEFORE_REFUSAL.replace(0);
    let result = iter.next();
    REFUSE_SIZE.set(size);
    MATCHES_BEFORE_REFUSAL.set(matches);
    assert!(matches!(
        result,
        Some(Err(Error::AllocationFailed { bytes: 4 }))
    ));
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));

    for n in [3, 64 * 1024 + 1] {
        let data = vec![42_u8; n];
        let frame = to_bytes(&data).unwrap();
        let read = || stream_vec_collect_from_reader::<_, u8>(frame.as_slice());
        let bytes = read().unwrap();
        assert_eq!(bytes, data);
        assert_eq!(bytes.capacity(), n);
        let size = REFUSE_SIZE.replace(n);
        let matches = MATCHES_BEFORE_REFUSAL.replace(0);
        let result = read();
        REFUSE_SIZE.set(size);
        MATCHES_BEFORE_REFUSAL.set(matches);
        assert!(matches!(result, Err(Error::AllocationFailed { bytes }) if bytes == n as u64));
    }
}

#[test]
fn ncb_materialization_rejects_expansion_before_allocating_and_reports_allocator_refusal() {
    use norito::{DecodeLimits, columnar::*, with_decode_limits};

    let name = "x".repeat(1031);
    let rows = [(1, name.as_str(), true); 64];
    let body = encode_ncb_u64_str_bool_force_dict(&rows);
    let view = view_ncb_u64_str_bool(&body).unwrap();
    let limit = DecodeLimits::new(64, name.len(), 65, 64 * name.len() - 1, 8);
    with_decode_limits(limit, || {
        let mut result = None;
        let calls = allocations_during(|| result = Some(materialize_ncb(view)));
        assert_eq!(calls, 0);
        assert!(matches!(
            result,
            Some(Err(Error::TotalAllocationExceeded { .. }))
        ));
        Ok(())
    })
    .unwrap();

    for bytes in [rows.len() * size_of::<(u64, String, bool)>(), name.len()] {
        let view = view_ncb_u64_str_bool(&body).unwrap();
        let size = REFUSE_SIZE.replace(bytes);
        let matches = MATCHES_BEFORE_REFUSAL.replace(0);
        let result = materialize_ncb(view);
        REFUSE_SIZE.set(size);
        MATCHES_BEFORE_REFUSAL.set(matches);
        assert!(
            matches!(result, Err(Error::AllocationFailed { bytes: demand }) if demand == bytes as u64)
        );
    }
}

fn assert_exact_destination<T>(size_bytes: usize, decode: impl Fn() -> Result<T, Error>) {
    REQUESTED_ALLOCATION_BYTES.set(0);
    let calls = allocations_during(|| drop(decode().unwrap()));
    assert_eq!(calls, usize::from(size_bytes != 0));
    assert_eq!(REQUESTED_ALLOCATION_BYTES.get(), size_bytes);
    if size_bytes != 0 {
        let size = REFUSE_SIZE.replace(size_bytes);
        let matches = MATCHES_BEFORE_REFUSAL.replace(0);
        let result = decode();
        REFUSE_SIZE.set(size);
        MATCHES_BEFORE_REFUSAL.set(matches);
        assert!(
            matches!(result, Err(Error::AllocationFailed { bytes }) if bytes == size_bytes as u64)
        );
    }
}

#[test]
fn short_byte_collections_request_only_the_admitted_destination() {
    use norito::core::{
        DecodeFromSlice, WireLayout, WireLayoutGuard, decode_element_sequence_from_slice_serial,
    };
    use std::collections::{BinaryHeap, VecDeque};

    for count in 0..=8 {
        let mut raw = vec![count as u8];
        raw.resize(count + 1, 42);
        let _dense = WireLayoutGuard::enter(WireLayout::Dense);
        assert_exact_destination(count, || Vec::<u8>::decode_from_slice(&raw));
        assert_exact_destination(count, || VecDeque::<u8>::decode_from_slice(&raw));
        assert_exact_destination(count, || BinaryHeap::<u8>::decode_from_slice(&raw));

        let _compact = WireLayoutGuard::enter(WireLayout::Compact);
        let mut framed = (count as u64).to_le_bytes().to_vec();
        for _ in 0..count {
            framed.extend_from_slice(&[1, 42]);
        }
        assert_exact_destination(count, || {
            decode_element_sequence_from_slice_serial::<u8>(&framed)
        });
        assert_exact_destination(count, || VecDeque::<u8>::decode_from_slice(&framed));
        assert_exact_destination(count, || BinaryHeap::<u8>::decode_from_slice(&framed));
    }
}

#[test]
fn scalar_slice_writes_reserve_one_exact_buffer_before_emission() {
    use norito::core::{WireLayout, WireLayoutGuard, encoded_payload_len};

    let values = (0..1025_u32).collect::<Vec<_>>();
    let single = vec![42_u32];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for value in [
            &values as &dyn norito::SerializePayload,
            &[42_u64; 257],
            &[42_u32; 1],
            &single,
        ] {
            let expected = encoded_payload_len(value).unwrap();
            assert_exact_destination(expected, || {
                let mut out = Vec::new();
                let result = serialize_to_buffer(value, &mut out);
                assert_eq!(out.len(), if result.is_ok() { expected } else { 0 });
                result
            });
        }
    }
}

#[cfg(feature = "json")]
#[test]
fn typed_native_scalars_skip_temporary_heap_strings() {
    use norito::json::{JsonDeserialize, Value};
    let signed = Value::from(i64::MIN);
    let float = Value::from(1.25e20_f64);
    let unsigned = Value::from(42_u64);
    let convert = || {
        assert_eq!(i64::json_from_value(&signed).unwrap(), i64::MIN);
        assert_eq!(f64::json_from_value(&float).unwrap(), 1.25e20);
        assert_eq!(u16::json_from_value(&unsigned).unwrap(), 42);
    };
    convert();
    assert_eq!(allocations_during(convert), 0);
}

#[test]
fn scalar_sequences_allocate_only_the_exact_destination_after_framing() {
    use norito::core::{
        DecodeFromSlice, WireLayout, WireLayoutGuard, decode_element_sequence_from_slice_serial,
    };
    use std::collections::{BinaryHeap, VecDeque};

    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for count in [0, 1, 3, 16384] {
            let mut input = Vec::new();
            serialize_to_buffer(&vec![42u32; count], &mut input).unwrap();
            let bytes = count * size_of::<u32>();
            assert_exact_destination(bytes, || Vec::<u32>::decode_from_slice(&input));
            assert_exact_destination(bytes, || {
                decode_element_sequence_from_slice_serial::<u32>(&input)
            });
            assert_exact_destination(bytes, || VecDeque::<u32>::decode_from_slice(&input));
            assert_exact_destination(bytes, || BinaryHeap::<u32>::decode_from_slice(&input));
            if count != 0 {
                input.pop();
                let calls = allocations_during(|| {
                    assert!(matches!(
                        Vec::<u32>::decode_from_slice(&input),
                        Err(Error::LengthMismatch)
                    ));
                });
                assert_eq!(calls, 0, "truncated input must not allocate a span table");
                // The queue admits its destination first, even for late truncation.
                REQUESTED_ALLOCATION_BYTES.set(0);
                let calls = allocations_during(|| {
                    assert!(matches!(
                        VecDeque::<u32>::decode_from_slice(&input),
                        Err(Error::LengthMismatch)
                    ));
                });
                assert_eq!(calls, 1);
                assert_eq!(REQUESTED_ALLOCATION_BYTES.get(), bytes);
            }
        }
    }
}

#[test]
fn binary_json_writers_propagate_digit_refusals_without_allocating() {
    use norito::{
        core::DecodeResourceError,
        json::{self, BoundedJsonError, JsonWriteSink},
    };

    const REFUSAL: BoundedJsonError =
        BoundedJsonError::DecodeResource(DecodeResourceError::AllocationFailed { bytes: 731 });
    struct RefuseDigit(Option<usize>);
    impl JsonWriteSink for RefuseDigit {
        fn push(&mut self, ch: char) -> Result<(), BoundedJsonError> {
            assert!(self.0.is_none(), "writer continued after refusal");
            if ch == '"' {
                return Ok(());
            }
            // Exclude serializer setup and frame identity initialization.
            self.0 = Some(ALLOCATIONS.get());
            Err(REFUSAL)
        }
        fn push_str(&mut self, text: &str) -> Result<(), BoundedJsonError> {
            text.chars().try_for_each(|ch| self.push(ch))
        }
    }
    fn check(write: impl FnOnce(&mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>) {
        let mut sink = RefuseDigit(None);
        let mut result = Ok(());
        let calls = allocations_during(|| result = write(&mut sink));
        assert_eq!(result, Err(REFUSAL));
        assert_eq!(sink.0, Some(calls));
    }

    struct IgnoreErrors;
    impl norito::NoritoSchema for IgnoreErrors {
        fn nominal_name() -> String {
            "norito.test.IgnoreErrors".into()
        }
    }
    impl SerializePayload for IgnoreErrors {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let _ = writer.write_all(b"abc");
            let _ = writer.write_all(b"def");
            Ok(())
        }
    }
    check(|sink| json::write_base64_json_to(b"abc", sink));
    check(|sink| json::write_upper_hex_json_string_to(b"abc", sink));
    check(|sink| json::write_bare_norito_base64_json_to(&IgnoreErrors, sink));
    check(|sink| json::write_frame_base64_json_to(&7_u64, sink));
    check(|sink| json::write_frame_json_hex_to(&7_u64, sink));
}

#[test]
fn bounded_binary_json_allocates_only_the_exact_output() {
    use norito::json::{self, BoundedJsonError, JsonSerialize, JsonWriteSink};

    struct Base64<'a>(&'a [u8]);
    impl JsonSerialize for Base64<'_> {
        fn json_serialize(&self, output: &mut String) {
            json::write_base64_json(self.0, output);
        }
        fn json_serialize_to(&self, sink: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            json::write_base64_json_to(self.0, sink)
        }
    }
    fn check(value: &dyn JsonSerialize, len: usize) {
        let output =
            single_allocation_block(|| json::to_json_bounded(value, len).unwrap().into_bytes());
        assert_eq!(output.len(), len);
        let calls = allocations_during(|| {
            assert_eq!(
                json::to_json_bounded(value, len - 1),
                Err(BoundedJsonError::BodyTooLarge)
            );
        });
        assert_eq!(calls, 0);
    }
    const DATA: &[u8; 65_537] = &[0xff; 65_537];
    check(DATA, 2 + 2 * DATA.len());
    let len = 2 + 4 * DATA.len().div_ceil(3);
    check(&Base64(DATA), len);
    let bytes = single_allocation_block(|| {
        let mut text = String::new();
        json::write_base64_json(DATA, &mut text);
        text.into_bytes()
    });
    assert_eq!(
        bytes,
        json::to_json_bounded(&Base64(DATA), len)
            .unwrap()
            .as_bytes()
    );
}

#[test]
fn json_skip_reports_allocation_refusals_for_frames_tables_and_diagnostics() {
    use norito::{core::owned_hash_table_allocation_bytes, json};
    use std::borrow::Cow;

    let small = r#"{"a":1}"#;
    REQUESTED_ALLOCATION_BYTES.set(0);
    assert_eq!(
        allocations_during(|| json::validate_json(small).unwrap()),
        1
    );
    let frame = REQUESTED_ALLOCATION_BYTES.get();
    let wide = r#"{"a":0,"b":0,"c":0,"d":0,"e":0,"f":0,"g":0,"h":0}"#;
    let key = "k".repeat(1031);
    let duplicate = format!(r#"{{"{key}":0,"{key}":1}}"#);
    for (input, bytes) in [
        (small, frame),
        (
            wide,
            owned_hash_table_allocation_bytes::<Cow<'_, str>>(5).unwrap(),
        ),
        (
            wide,
            owned_hash_table_allocation_bytes::<Cow<'_, str>>(8).unwrap(),
        ),
        (duplicate.as_str(), key.len()),
    ] {
        let size = REFUSE_SIZE.replace(bytes);
        let matches = MATCHES_BEFORE_REFUSAL.replace(0);
        let result = json::validate_json(input);
        REFUSE_SIZE.set(size);
        MATCHES_BEFORE_REFUSAL.set(matches);
        assert!(
            matches!(result, Err(json::Error::AllocationFailed)),
            "{result:?}"
        );
    }
}

#[test]
fn fixed_ncb_integer_columns_borrow_at_every_alignment() {
    use norito::columnar::*;

    let rows: Vec<_> = (0..65u32)
        .map(|i| (u64::MAX - u64::from(i), i.rotate_right(5), i % 3 == 0))
        .collect();
    let names: Vec<_> = rows.iter().map(|&(id, _, b)| (id, "雪", b)).collect();
    let numbers = encode_ncb_u64_u32_bool(&rows, false, false);
    let strings = encode_ncb_u64_str_bool_no_dict(&names);
    let mut storage = vec![0; numbers.len().max(strings.len()) + 7];
    for start in 0..8 {
        let body = &mut storage[start..start + numbers.len()];
        body.copy_from_slice(&numbers);
        let calls = allocations_during(|| {
            let view = view_ncb_u64_u32_bool(body).unwrap();
            for (i, &row) in rows.iter().enumerate() {
                assert_eq!((view.id(i), view.val(i), view.flag(i)), row);
            }
        });
        assert_eq!(calls, 0);

        let body = &mut storage[start..start + strings.len()];
        body.copy_from_slice(&strings);
        let calls = allocations_during(|| {
            let view = view_ncb_u64_str_bool(body).unwrap();
            assert!(view.iter_ids().eq(rows.iter().map(|r| r.0)));
            let native = cfg!(target_endian = "little") && body.as_ptr().cast::<u64>().is_aligned();
            assert_eq!(view.ids_slice().is_some(), native);
            if let Some(ids) = view.ids_slice() {
                assert_eq!(ids.as_ptr().cast::<u8>(), body[8..].as_ptr());
                assert!(ids.iter().copied().eq(view.iter_ids()));
            }
        });
        assert_eq!(calls, 0);
    }
}

#[test]
fn integer_rows_use_one_allocation_and_reject_impossible_extents_without_it() {
    use norito::{aos, columnar::*};

    let rows: Vec<_> = (0..521u32)
        .map(|i| (u64::from(i), i * 500, i % 3 == 0))
        .collect();
    for (ids, values) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut tagged = vec![ADAPTIVE_TAG_NCB];
        tagged.extend(encode_ncb_u64_u32_bool(&rows, ids, values));
        let mut decoded = Vec::new();
        REQUESTED_ALLOCATION_BYTES.set(0);
        let calls = allocations_during(|| {
            decoded = decode_rows_u64_u32_bool_adaptive(&tagged).unwrap();
        });
        assert_eq!(calls, 1);
        assert_eq!(
            REQUESTED_ALLOCATION_BYTES.get(),
            std::mem::size_of_val(rows.as_slice())
        );
        assert_eq!(decoded, rows);

        // Enough for all IDs, too little for even the shortest value column.
        let ids_len = if ids {
            8 + rows.len() - 1
        } else {
            8 * rows.len()
        };
        tagged.truncate(1 + 8 + ids_len + 4);
        assert_eq!(
            allocations_during(|| {
                assert!(matches!(
                    decode_rows_u64_u32_bool_adaptive(&tagged),
                    Err(Error::LengthMismatch)
                ));
                assert!(matches!(
                    view_ncb_u64_u32_bool(&tagged[1..]),
                    Err(Error::LengthMismatch)
                ));
            }),
            0
        );
    }
    let mut tagged = vec![ADAPTIVE_TAG_NCB];
    tagged.extend(encode_ncb_u64_u32_bool(&rows, true, true));
    let mut body = aos::encode_rows_u64_u32_bool(&rows);
    let old_size = REFUSE_SIZE.replace(std::mem::size_of_val(rows.as_slice()));
    let old_matches = MATCHES_BEFORE_REFUSAL.replace(0);
    let columnar = decode_rows_u64_u32_bool_adaptive(&tagged);
    let fixed = aos::decode_rows_u64_u32_bool(&body);
    body.pop();
    let truncated = aos::decode_rows_u64_u32_bool(&body);
    REFUSE_SIZE.set(old_size);
    MATCHES_BEFORE_REFUSAL.set(old_matches);
    for result in [fixed, columnar] {
        assert!(matches!(result, Err(Error::AllocationFailed { .. })));
    }
    assert!(truncated.is_err() && !matches!(truncated, Err(Error::AllocationFailed { .. })));
}

#[test]
fn invalid_last_dictionary_code_rejects_before_copying_repeated_names() {
    use norito::columnar::*;

    let name = "雪".repeat(1024);
    let rows = [(3, name.as_str(), 4, false); 257];
    let mut tagged = vec![ADAPTIVE_TAG_NCB];
    let policy = ComboPolicy::default()
        .with_dictionary(true)
        .with_id_delta(false)
        .with_u32_delta(false);
    tagged.extend(encode_ncb_u64_str_u32_bool_with_policy(&rows, policy));
    let last = tagged.len() - rows.len().div_ceil(8) - rows.len() * 4 - 4;
    tagged[last..last + 4].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        allocations_during(|| {
            assert!(matches!(
                decode_rows_u64_str_u32_bool_adaptive(&tagged),
                Err(Error::LengthMismatch)
            ));
        }),
        0
    );
}

#[test]
fn truncated_delta_and_sequential_optional_rows_skip_auxiliary_allocations() {
    use norito::columnar::*;

    let rows: Vec<_> = (0..521u32).map(|i| (u64::from(i), i, i % 3 == 0)).collect();
    let encoded = encode_ncb_u64_u32_bool(&rows, true, true);
    // The header's coarse byte bound holds but even one byte per ID delta cannot fit.
    let truncated = &encoded[..4 + rows.len()];
    assert_eq!(
        allocations_during(|| {
            assert!(matches!(
                view_ncb_u64_u32_bool(truncated),
                Err(Error::LengthMismatch)
            ));
        }),
        0
    );

    let optional: Vec<_> = rows
        .iter()
        .map(|&(_, i, flag)| {
            let id = if i % 2 == 0 { 0 } else { u64::MAX };
            (id, (i % 17 == 0).then_some(i), flag)
        })
        .collect();
    let mut tagged = vec![ADAPTIVE_TAG_NCB];
    tagged.extend(encode_ncb_u64_optu32_bool(&optional));
    let calls = allocations_during(|| {
        assert_eq!(
            decode_rows_u64_optu32_bool_adaptive(&tagged).unwrap(),
            optional
        );
    });
    assert_eq!(calls, 1, "only the returned rows need storage");
}

#[test]
fn aos_reports_refused_row_and_field_allocations_and_skips_invalid_names() {
    use norito::aos;

    let name = "x".repeat(1031);
    let rows = [(1, name.as_str(), 5, true); 3];
    let body = aos::encode_rows_u64_str_u32_bool(&rows);
    for bytes in [
        rows.len() * size_of::<(u64, String, u32, bool)>(),
        name.len(),
    ] {
        let size = REFUSE_SIZE.replace(bytes);
        let matches = MATCHES_BEFORE_REFUSAL.replace(0);
        let strings = aos::decode_rows_u64_str_u32_bool(&body);
        let binary = aos::decode_rows_u64_bytes_u32_bool(&body);
        REFUSE_SIZE.set(size);
        MATCHES_BEFORE_REFUSAL.set(matches);
        for error in [strings.unwrap_err(), binary.unwrap_err()] {
            assert!(
                matches!(error, Error::AllocationFailed { bytes: demand } if demand == bytes as u64)
            );
        }
    }
    let bad = aos::encode_rows_u64_bytes_u32_bool(&[(1, [0xff].as_slice(), 5, true); 3]);
    let calls = allocations_during(|| {
        assert!(matches!(
            aos::decode_rows_u64_str_u32_bool(&bad),
            Err(Error::InvalidUtf8)
        ));
    });
    assert_eq!(calls, 1, "only the row vector is allocated");
}

#[test]
fn all_aos_shapes_allocate_their_exact_size_once() {
    use norito::{
        aos,
        columnar::EnumBorrow,
        core::{WireLayout, WireLayoutGuard},
    };

    let text = "é".repeat(64);
    let name = text.as_str();
    let bytes = name.as_bytes();
    let numbers = [(0, None, true), (u64::MAX, Some(u32::MAX), false)];
    let names = [
        (1, Some(name), false),
        (2, None, true),
        (3, Some(""), false),
    ];
    let variants = [
        (4, EnumBorrow::Code(0), true),
        (5, EnumBorrow::Name(name), false),
    ];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        single_allocation_block(|| aos::encode_rows_u64_u32_bool(&[(1, 2, true); 128]));
        single_allocation_block(|| aos::encode_rows_u64_optu32_bool(&numbers));
        single_allocation_block(|| aos::encode_rows_u64_optstr_bool(&names));
        single_allocation_block(|| aos::encode_rows_u64_enum_bool(&variants));
        single_allocation_block(|| aos::encode_rows_u64_str_bool(&[(1, name, false)]));
        single_allocation_block(|| aos::encode_rows_u64_bytes_bool(&[(1, bytes, false)]));
        single_allocation_block(|| aos::encode_rows_u64_str_u32_bool(&[(1, name, 2, true)]));
        single_allocation_block(|| aos::encode_rows_u64_bytes_u32_bool(&[(1, bytes, 2, true)]));
    }
}

#[test]
fn small_ncb_winner_skips_the_aos_allocation() {
    use norito::{
        columnar,
        core::{WireLayout, WireLayoutGuard},
    };

    let _layout = WireLayoutGuard::enter(WireLayout::Compact);
    let field = [0xff; 128];
    let rows = [(9, field.as_slice(), true); 64];
    let expected = columnar::encode_ncb_u64_bytes_bool(&rows);
    let tagged = single_allocation_block(|| columnar::encode_rows_u64_bytes_bool_adaptive(&rows));
    assert_eq!(
        tagged.split_first(),
        Some((&columnar::ADAPTIVE_TAG_NCB, expected.as_slice()))
    );
}

#[test]
fn small_aos_winners_skip_the_ncb_allocation() {
    use norito::{
        columnar::{self as ncb, EnumBorrow},
        core::{WireLayout, WireLayoutGuard},
    };
    let _layout = WireLayoutGuard::enter(WireLayout::Compact);
    // Neither a single long label nor three words of repeated labels
    // can pay for a dictionary. The probe should need no scratch buffer.
    let name = "a single label cannot benefit from a dictionary";
    for block in [
        single_allocation_block(|| ncb::encode_rows_u64_str_bool_adaptive(&[(0, name, true)])),
        single_allocation_block(|| {
            ncb::encode_rows_u64_str_bool_adaptive(&[(0, "label", true); 2])
        }),
        single_allocation_block(|| ncb::encode_rows_u64_bytes_bool_adaptive(&[(0, b"", true)])),
        single_allocation_block(|| ncb::encode_rows_u64_optstr_bool_adaptive(&[(0, None, true)])),
        single_allocation_block(|| ncb::encode_rows_u64_optu32_bool_adaptive(&[(0, None, true)])),
        single_allocation_block(|| ncb::encode_rows_u64_u32_bool_adaptive(&[(0, 2, true)])),
        single_allocation_block(|| {
            ncb::encode_rows_u64_bytes_u32_bool_adaptive(&[(0, b"", 2, true)])
        }),
        single_allocation_block(|| {
            ncb::encode_rows_u64_str_u32_bool_adaptive(&[(0, name, 2, true)])
        }),
        single_allocation_block(|| {
            ncb::encode_rows_u64_enum_bool_adaptive(&[(0, EnumBorrow::Name(name), true)])
        }),
        single_allocation_block(|| {
            ncb::encode_rows_u64_enum_bool_adaptive(&[(0, EnumBorrow::Code(2), true)])
        }),
    ] {
        assert_eq!(block[0], ncb::ADAPTIVE_TAG_AOS);
    }
}

#[test]
fn enum_and_integer_writers_size_deltas_without_temporary_columns() {
    use norito::columnar::{self as ncb, EnumBorrow};

    let integers = [(0, 0, true), (1 << 63, u32::MAX, true), (2, 3, false)];
    let mixed = [
        (3, EnumBorrow::Code(u32::MAX), false),
        (1, EnumBorrow::Name("雪"), true),
        (2, EnumBorrow::Code(0), true),
        (2, EnumBorrow::Name(""), false),
        (7, EnumBorrow::Code(1), false),
    ];
    for ids in [false, true] {
        for codes in [false, true] {
            let raw = single_allocation_block(|| {
                ncb::encode_ncb_u64_enum_bool(&mixed, ids, false, codes)
            });
            let view = ncb::view_ncb_u64_enum_bool(&raw).unwrap();
            assert!(view.iter_names_dense().eq(["雪", ""]));
            assert!(view.iter_codes_dense().eq([u32::MAX, 0, 1]));
            let raw =
                single_allocation_block(|| ncb::encode_ncb_u64_u32_bool(&integers, ids, codes));
            let view = ncb::view_ncb_u64_u32_bool(&raw).unwrap();
            assert_eq!(view.id(1), 1 << 63);
            assert_eq!(view.val(1), u32::MAX);
        }
    }
    let codes: Vec<_> = (0..257)
        .map(|i| (u64::from(i), EnumBorrow::Code(i), true))
        .collect();
    let tagged = single_allocation_block(|| ncb::encode_rows_u64_enum_bool_adaptive(&codes));
    assert_eq!(tagged[0], ncb::ADAPTIVE_ENUM_TAG_NCB);
    assert_eq!(
        &tagged[1..],
        ncb::encode_ncb_u64_enum_bool(&codes, true, false, true)
    );
}

#[test]
fn sequential_enum_rows_allocate_only_results_and_nonempty_names() {
    use norito::columnar::*;

    let rows: Vec<_> = (0..257u32)
        .map(|i| {
            let value = match i % 4 {
                0 => EnumBorrow::Name("雪"),
                1 => EnumBorrow::Name(""),
                _ => EnumBorrow::Code(i),
            };
            (u64::from(i), value, false)
        })
        .collect();
    for dictionary in [false, true] {
        let mut tagged = vec![ADAPTIVE_ENUM_TAG_NCB];
        tagged.extend(encode_ncb_u64_enum_bool(&rows, false, dictionary, false));
        let mut result = Vec::new();
        let calls =
            allocations_during(|| result = decode_rows_u64_enum_bool_adaptive(&tagged).unwrap());
        assert_eq!(calls, 1 + 65);
        assert!(
            result
                .into_iter()
                .eq(rows.iter().map(|&(id, value, b)| (id, value.into(), b)))
        );
    }
}

#[test]
fn enum_view_shares_one_index_and_moves_owned_names_on_return() {
    use norito::columnar::{EnumBorrow, encode_ncb_u64_enum_bool, view_ncb_u64_enum_bool};

    let rows: Vec<_> = (0..257)
        .map(|i| {
            let payload = if i % 2 == 0 {
                EnumBorrow::Name("naïve")
            } else {
                EnumBorrow::Code(i)
            };
            (u64::from(i), payload, true)
        })
        .collect();
    let encoded = encode_ncb_u64_enum_bool(&rows, false, false, false);
    // Shift the integer columns off their native alignment.
    let mut storage = vec![0; encoded.len() + 8];
    let start = storage.as_ptr().align_offset(8) + 1;
    let body = &mut storage[start..start + encoded.len()];
    body.copy_from_slice(&encoded);
    let mut view = view_ncb_u64_enum_bool(body).unwrap();
    let builds = allocations_during(|| view = view_ncb_u64_enum_bool(body).unwrap());
    assert_eq!(builds, 1);
    assert!(view.ids_slice().is_none());

    let names = view.iter_names_flag_true_fast_rev();
    let scans = allocations_during(|| {
        assert!(names.eq(std::iter::repeat_n("naïve", 129)));
        assert!(
            view.iter_names_flag_true_fast()
                .rev()
                .eq(std::iter::repeat_n("naïve", 129))
        );
        assert!(
            view.iter_codes_flag_true_indexed()
                .rev()
                .eq((1..257).step_by(2).rev())
        );
        assert!(view.iter_ids_flag_true_fast().rev().eq((0..257u64).rev()));
        assert_eq!(view.iter_names_flag_true_indexed().count(), 129);
        assert_eq!(view.iter_codes_flag_true_indexed().count(), 128);
    });
    assert_eq!(scans, 0);
}

#[test]
fn owned_reverse_scans_allocate_only_the_selected_results() {
    use norito::columnar::{EnumBorrow, encode_ncb_u64_enum_bool, view_ncb_u64_enum_bool};
    let rows: Vec<_> = (0..1025u32)
        .map(|i| {
            let value = if i % 2 == 0 {
                EnumBorrow::Name("雪")
            } else {
                EnumBorrow::Code(i)
            };
            (u64::from(i), value, i % 8 < 2)
        })
        .collect();
    let bytes = encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = view_ncb_u64_enum_bool(&bytes).unwrap();
    let calls = allocations_during(|| {
        let names = view.iter_names_flag_true_fast_rev();
        let codes = view.iter_codes_flag_true_fast_rev();
        let ids = view.iter_ids_flag_true_fast_rev();
        assert_eq!((names.len(), codes.len(), ids.len()), (129, 128, 257));
        assert!(names.eq(std::iter::repeat_n("雪", 129)));
        assert!(codes.eq((1..1025u32).step_by(8).rev()));
        assert!(ids.eq((0..1025u64).rev().filter(|i| i % 8 < 2)));
    });
    // Three exact output buffers plus one String per nonempty name.
    assert_eq!(calls, 3 + 129);
}

#[test]
fn three_column_ncb_byte_rows_pack_flags_in_the_output_allocation() {
    use norito::columnar;

    const N: usize = 1023;
    let field = [0xff, 0, 0x81, 1, 2];
    for nearby in [false, true] {
        let rows: Vec<_> = (0..N)
            .map(|i| {
                let id = if nearby {
                    5000 - i as u64
                } else {
                    [0, u64::MAX][i % 2]
                };
                (id, &field[..i % (field.len() + 1)], i % 3 == 0)
            })
            .collect();
        let mut expected = (N as u32).to_le_bytes().to_vec();
        expected.extend_from_slice(&[if nearby { 0x54 } else { 0x14 }, 0, 0, 0]);
        if nearby {
            expected.extend_from_slice(&5000u64.to_le_bytes());
            // Each ID difference is -1, encoded as 1 by ZigZag.
            expected.resize(expected.len() + N - 1, 1);
            expected.resize(expected.len().next_multiple_of(4), 0);
        } else {
            for row in &rows {
                expected.extend_from_slice(&row.0.to_le_bytes());
            }
        }
        let mut offset = 0u32;
        expected.extend_from_slice(&offset.to_le_bytes());
        for row in &rows {
            offset += row.1.len() as u32;
            expected.extend_from_slice(&offset.to_le_bytes());
        }
        for row in &rows {
            expected.extend_from_slice(row.1);
        }
        for group in rows.chunks(8) {
            let mut flags = 0u8;
            for (index, row) in group.iter().enumerate() {
                flags |= u8::from(row.2) << index;
            }
            expected.push(flags);
        }
        let actual = single_allocation_block(|| columnar::encode_ncb_u64_bytes_bool(&rows));
        assert_eq!(actual, expected);
        let tagged =
            single_allocation_block(|| columnar::encode_rows_u64_bytes_bool_adaptive(&rows));
        assert_eq!(
            tagged.split_first(),
            Some((&columnar::ADAPTIVE_TAG_NCB, expected.as_slice()))
        );
    }
}

#[test]
fn optional_columns_pack_presence_values_and_flags_in_the_output_allocation() {
    use norito::columnar;

    let strings: Vec<_> = (0..1023_u64)
        .map(|i| (i, [None, Some(""), Some("雪")][i as usize % 3], i % 2 == 0))
        .collect();
    let numbers: Vec<_> = strings
        .iter()
        .map(|&(id, name, flag)| (id, name.map(|_| id as u32), flag))
        .collect();
    let raw = single_allocation_block(|| columnar::encode_ncb_u64_optstr_bool(&strings));
    let tagged =
        single_allocation_block(|| columnar::encode_rows_u64_optstr_bool_adaptive(&strings));
    let raw_numbers = single_allocation_block(|| columnar::encode_ncb_u64_optu32_bool(&numbers));
    let tagged_numbers =
        single_allocation_block(|| columnar::encode_rows_u64_optu32_bool_adaptive(&numbers));
    for (body, adaptive) in [(raw, tagged), (raw_numbers, tagged_numbers)] {
        assert_eq!(
            adaptive.split_first(),
            Some((&columnar::ADAPTIVE_TAG_NCB, body.as_slice()))
        );
    }
}

#[test]
fn three_column_small_byte_rows_keep_aos_on_an_equal_size() {
    use norito::{
        aos, columnar,
        core::{WireLayout, WireLayoutGuard},
    };
    let _layout = WireLayoutGuard::enter(WireLayout::Compact);
    let field = [0xff; 128];
    let rows = [
        (0, field.as_slice(), true),
        (1, field.as_slice(), false),
        (2, field.as_slice(), true),
        (1 << 20, &[], false),
    ];
    let aos = aos::encode_rows_u64_bytes_bool(&rows);
    let ncb = columnar::encode_ncb_u64_bytes_bool(&rows);
    assert_eq!((aos.len(), ncb.len()), (429, 429));
    let tagged = single_allocation_block(|| columnar::encode_rows_u64_bytes_bool_adaptive(&rows));
    assert_eq!(
        tagged.split_first(),
        Some((&columnar::ADAPTIVE_TAG_AOS, aos.as_slice()))
    );
}

#[test]
fn large_adaptive_byte_rows_write_tag_and_aos_body_in_one_allocation() {
    use norito::{
        aos, columnar,
        core::{WireLayout, WireLayoutGuard},
    };

    let fields = [0x81; 128];
    let rows: Vec<_> = (0..1024)
        .map(|i| {
            let len = if i % 3 == 0 { 128 } else { 4 };
            (
                [0, u64::MAX][i % 2],
                &fields[..len],
                [0, u32::MAX][i % 2],
                i % 3 == 0,
            )
        })
        .collect();
    for layout in [WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let expected = aos::encode_rows_u64_bytes_u32_bool(&rows);
        let mut actual = columnar::encode_rows_u64_bytes_u32_bool_adaptive(&rows);
        let allocations = allocations_during(|| {
            actual = columnar::encode_rows_u64_bytes_u32_bool_adaptive(&rows);
        });
        assert_eq!(
            actual.split_first(),
            Some((&columnar::ADAPTIVE_TAG_AOS, expected.as_slice()))
        );
        assert_eq!(allocations, 1);
    }
}

fn large_allocations_during(threshold: usize, operation: impl FnOnce()) -> usize {
    TRACKING.with(|tracking| tracking.set(false));
    LARGE_ALLOCATION_THRESHOLD.with(|current| current.set(threshold));
    LARGE_ALLOCATIONS.with(|allocations| allocations.set(0));
    TRACKING.with(|tracking| tracking.set(true));
    operation();
    TRACKING.with(|tracking| tracking.set(false));
    LARGE_ALLOCATION_THRESHOLD.with(|current| current.set(usize::MAX));
    LARGE_ALLOCATIONS.with(Cell::get)
}
struct ExactBlob(Vec<u8>);

impl SerializePayload for ExactBlob {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        SerializePayload::serialize(&self.0, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        SerializePayload::encoded_len_hint(&self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        SerializePayload::encoded_len_exact(&self.0)
    }
}
struct UnknownBlob(Vec<u8>);

impl SerializePayload for UnknownBlob {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        SerializePayload::serialize(&self.0, writer)
    }
}
#[derive(NoritoSerialize)]
struct ExactInner {
    payload: ExactBlob,
}
#[derive(NoritoSerialize)]
struct UnknownInner {
    payload: UnknownBlob,
}
#[derive(NoritoSerialize)]
struct ExactOuter {
    inner: ExactInner,
}
#[derive(NoritoSerialize)]
struct UnknownOuter {
    inner: UnknownInner,
}
#[derive(NoritoSerialize)]
enum ExactEnum {
    Payload(ExactBlob),
}
#[derive(NoritoSerialize)]
enum UnknownEnum {
    Payload(UnknownBlob),
}
fn bare_bytes(value: &dyn SerializePayload, flags: u8) -> Vec<u8> {
    let _guard = DecodeFlagsGuard::enter(flags);
    let mut bytes = Vec::new();
    serialize_to_buffer(value, &mut bytes).expect("serialize test value");
    bytes
}
#[test]
fn exact_and_unknown_field_paths_have_identical_wire_bytes() {
    let flags = [0, header_flags::COMPACT_LEN];
    for flags in flags {
        assert_eq!(
            bare_bytes(
                &ExactOuter {
                    inner: ExactInner {
                        payload: ExactBlob(vec![0xA5; 1_025]),
                    },
                },
                flags,
            ),
            bare_bytes(
                &UnknownOuter {
                    inner: UnknownInner {
                        payload: UnknownBlob(vec![0xA5; 1_025]),
                    },
                },
                flags,
            ),
            "struct wire changed for flags {flags:#04x}",
        );
        assert_eq!(
            bare_bytes(&ExactEnum::Payload(ExactBlob(vec![0x5A; 1_025])), flags),
            bare_bytes(&UnknownEnum::Payload(UnknownBlob(vec![0x5A; 1_025])), flags,),
            "enum wire changed for flags {flags:#04x}",
        );
    }
}
#[test]
fn large_exact_nested_box_streams_without_temporary_allocation() {
    let flags = header_flags::COMPACT_LEN;
    let value = Box::new(ExactOuter {
        inner: ExactInner {
            payload: ExactBlob(vec![0xC3; 1024 * 1024]),
        },
    });
    let _guard = DecodeFlagsGuard::enter(flags);
    let exact_len = SerializePayload::encoded_len_exact(&value).expect("exact boxed length");
    let mut output = Vec::with_capacity(exact_len);
    // Initialize thread-local state and the serializer before measuring.
    let mut warm = Vec::with_capacity(exact_len);
    serialize_to_buffer(&value, &mut warm).expect("warm exact serialization");
    drop(warm);
    let allocations = allocations_during(|| {
        assert_eq!(SerializePayload::encoded_len_exact(&value), Some(exact_len));
        serialize_to_buffer(&value, &mut output).expect("stream exact boxed value");
    });
    assert_eq!(output.len(), exact_len);
    assert_eq!(allocations, 0, "exact nested serialization allocated");
}
#[test]
fn canonical_decode_does_not_allocate_a_second_frame_sized_buffer() {
    const PAYLOAD_BYTES: usize = 1024 * 1024;
    let value = vec![0xA5_u8; PAYLOAD_BYTES];
    let frame = encode_canonical(&value).expect("encode canonical allocation fixture");
    let mut decoded = None;
    // Initialize this test's allocator bookkeeping before measuring. The one
    // admitted large allocation is the decoded `Vec<u8>` itself; canonical
    // verification must compare directly against `frame` rather than allocate
    // another frame-sized vector.
    let _ = large_allocations_during(usize::MAX, || {});
    let large_allocations = large_allocations_during(PAYLOAD_BYTES / 2, || {
        decoded =
            Some(decode_canonical::<Vec<u8>>(&frame).expect("decode canonical allocation fixture"));
    });
    assert_eq!(decoded.as_deref(), Some(value.as_slice()));
    assert_eq!(
        large_allocations, 1,
        "canonical verification allocated another frame-sized buffer"
    );
}

#[cfg(feature = "compression")]
#[test]
fn compressed_slice_borrows_the_input_and_rejects_bad_extents_before_allocation() {
    use norito::core::{Compression, Header};

    let value = vec![0x5a_u8; 4096];
    let frame = norito::to_storage_bytes(&value).unwrap();
    let header = Header::read(frame.as_slice()).unwrap();
    assert_eq!(header.compression, Compression::Zstd);
    let decode = |bytes: &[u8]| norito::from_compressed_bytes::<Vec<u8>>(bytes);
    assert_eq!(decode(&frame).unwrap().try_deserialize().unwrap(), value);

    // Only the expanded payload needs a large Rust allocation. The compressed
    // slice already provides all the input buffering the decoder needs.
    let large = large_allocations_during(value.len(), || {
        decode(&frame).unwrap();
    });
    assert_eq!(large, 1);

    // The ordinary storage writer omits the zstd content size. Also exercise
    // an independently sized frame whose declaration disagrees with Norito.
    let mut wrong_size = frame[..Header::SIZE].to_vec();
    wrong_size.extend(zstd::bulk::compress(&value, 1).unwrap());
    let mut extra = frame.clone();
    extra.extend_from_slice(&frame[Header::SIZE..]);
    for invalid in [&frame[..frame.len() - 1], &extra, &wrong_size] {
        let large = large_allocations_during(value.len(), || {
            assert!(matches!(decode(invalid), Err(Error::LengthMismatch)));
        });
        assert_eq!(large, 0);
    }
}

#[test]
fn exact_frame_verification_does_not_allocate_an_output_sized_buffer() {
    const PAYLOAD_BYTES: usize = 1024 * 1024;
    let value = vec![0x5A_u8; PAYLOAD_BYTES];
    let frame = norito::core::to_bytes(&value).expect("encode exact-frame allocation fixture");
    let _ = large_allocations_during(usize::MAX, || {});
    let large_allocations = large_allocations_during(PAYLOAD_BYTES / 2, || {
        verify_exact_frame(&value, &frame).expect("verify exact allocation fixture");
    });
    assert_eq!(
        large_allocations, 0,
        "exact-frame verification allocated an output-sized buffer"
    );
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(align(64))]
struct AlignedBtreeValue([u64; 8]);

fn assert_btree_allocation_census<K: Ord, V>(make: impl Fn(usize) -> (K, V)) {
    for entries in [0, 1, 2, 5, 6, 10, 11, 12, 13, 31, 64, 256] {
        for order in 0..3 {
            let mut map = BTreeMap::new();
            REQUESTED_ALLOCATION_BYTES.with(|bytes| bytes.set(0));
            let requests = allocations_during(|| {
                for ordinal in 0..entries {
                    let index = match order {
                        0 => ordinal,
                        1 => entries - 1 - ordinal,
                        _ => (ordinal * 257) % entries,
                    };
                    let (key, value) = make(index);
                    assert!(map.insert(key, value).is_none());
                }
            });
            let requested = REQUESTED_ALLOCATION_BYTES.with(Cell::get);
            assert_eq!(map.len(), entries);
            if entries <= 11 {
                assert_eq!(
                    requests,
                    usize::from(entries != 0),
                    "one actual root leaf through eleven entries"
                );
            } else {
                assert!(
                    requests >= 3,
                    "the twelfth distinct key splits the leaf and creates an internal root"
                );
            }
            let bound = norito::core::owned_btree_allocation_bytes::<K, V>(entries).unwrap();
            assert!(
                requested <= bound,
                "entries={entries} order={order} actual={requested} bound={bound}"
            );
        }
    }
}

#[test]
fn btree_owner_charge_covers_physical_leaf_and_split_requests() {
    assert_btree_allocation_census(|index| {
        (u16::try_from(index).unwrap(), u32::try_from(index).unwrap())
    });
    // Match the metadata node's two-word Name and one-word Json owners.
    assert_btree_allocation_census(|index| ([index as u64, 0], index));
    // Exercise padding independently of pointer alignment and field order.
    assert_btree_allocation_census(|index| {
        (
            AlignedBtreeValue([index as u64; 8]),
            AlignedBtreeValue([0; 8]),
        )
    });
}

#[cfg(feature = "json")]
#[test]
fn json_value_parser_charge_covers_physical_graph_requests_at_leaf_and_split_boundaries() {
    use norito::json::{JsonPreflightLimits, Value};
    let limits = norito::DecodeLimits::new(
        1 << 20,
        1 << 20,
        1 << 20,
        1 << 20,
        norito::core::MAX_VALUE_NESTING_DEPTH,
    );
    // Warm both allocator and decoder bookkeeping before observing any original graph.
    let _ = allocations_during(|| {});
    norito::core::with_decode_limits_measured(limits, || norito::json::from_slice::<Value>(b"{}"))
        .0
        .unwrap();
    for entries in [0, 1, 2, 5, 6, 10, 11, 12, 13, 31, 64, 256] {
        for order in 0..3 {
            let fields = (0..entries)
                .map(|ordinal| {
                    let index = match order {
                        0 => ordinal,
                        1 => entries - 1 - ordinal,
                        _ => (ordinal * 257) % entries,
                    };
                    format!("\"k{index}\":0")
                })
                .collect::<Vec<_>>()
                .join(",");
            let body = format!("{{\"full\":{{{fields}}},\"empty\":{{}},\"items\":[\"a\\nb\",0]}}");
            let profile = norito::json::preflight_slice(
                body.as_bytes(),
                JsonPreflightLimits::from_decode_limits(body.len(), limits),
            )
            .unwrap();
            let nodes = norito::core::owned_btree_allocation_bytes::<String, Value>(entries)
                .unwrap()
                + norito::core::owned_btree_allocation_bytes::<String, Value>(3).unwrap();
            assert_eq!(profile.object_btree_allocation_bytes(), nodes);
            let graph = nodes
                + profile.string_capacity_bytes()
                + profile.array_entries() * core::mem::size_of::<Value>();
            let mut physical = 0;
            let (value, usage) = norito::core::with_decode_limits_measured(limits, || {
                // Scope construction belongs to the measuring harness. Begin tracking only after
                // its budget is active, retaining every original payload and parser-frame request.
                let mut decoded = None;
                REQUESTED_ALLOCATION_BYTES.with(|bytes| bytes.set(0));
                allocations_during(|| {
                    decoded = Some(norito::json::from_slice::<Value>(body.as_bytes()));
                });
                physical = REQUESTED_ALLOCATION_BYTES.with(Cell::get);
                decoded.unwrap()
            });
            value.unwrap();
            assert!(
                usage.total_allocated_bytes() >= graph,
                "entries={entries} order={order} graph={graph} measured={}",
                usage.total_allocated_bytes()
            );
            assert!(
                physical <= usage.total_allocated_bytes(),
                "entries={entries} order={order} physical={physical} measured={}",
                usage.total_allocated_bytes()
            );
        }
    }
}
#[path = "exact_field_streaming_allocations/nominal_text.rs"]
mod nominal_text;

#[path = "exact_field_streaming_allocations/prepared_scope.rs"]
mod prepared_scope;

#[path = "exact_field_streaming_allocations/canonical_controls.rs"]
mod canonical_controls;

#[path = "exact_field_streaming_allocations/field_destination.rs"]
mod field_destination;

#[path = "exact_field_streaming_allocations/budget_context.rs"]
mod budget_context;

#[path = "exact_field_streaming_allocations/decode_local_refusal.rs"]
mod decode_local_refusal;

#[path = "exact_field_streaming_allocations/prepared_sequence.rs"]
mod prepared_sequence;

#[path = "exact_field_streaming_allocations/prepared_option.rs"]
mod prepared_option;

#[path = "exact_field_streaming_allocations/prepared_string.rs"]
mod prepared_string;

#[test]
fn finite_count_refusal_and_exact_boundary_make_no_heap_allocation() {
    struct Original;
    impl SerializePayload for Original {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            writer.write_all(&[7; 64])?;
            Ok(())
        }
    }
    for maximum in [0, 63, 64] {
        let mut result = None;
        assert_eq!(
            allocations_during(|| {
                result = Some(norito::core::encoded_payload_len_bounded(
                    &Original, maximum,
                ));
            }),
            0
        );
        if maximum == 64 {
            assert_eq!(result.unwrap().unwrap(), 64);
        } else {
            assert!(matches!(result.unwrap(), Err(Error::Io(original))
                if original.kind() == std::io::ErrorKind::Other
                    && original.get_ref().is_none()
                    && original.raw_os_error().is_none()));
        }
    }
}

#[test]
fn count_refusal_does_not_rewrite_unrelated_io_or_codec_errors() {
    struct Original {
        exceed: bool,
        io: bool,
    }
    impl SerializePayload for Original {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            if self.exceed {
                let _ = writer.write_all(&[7; 64]);
            }
            // This unrelated error deliberately uses the same I/O kind as the
            // count writer. A sticky count refusal cannot replace its payload.
            if self.io {
                Err(std::io::Error::other("unrelated original codec I/O").into())
            } else {
                Err(Error::InvalidValue {
                    context: "unrelated original codec value",
                })
            }
        }
    }
    for exceed in [false, true] {
        for io in [false, true] {
            let error = norito::core::encoded_payload_len_bounded(&Original { exceed, io }, 63)
                .unwrap_err();
            if io {
                let Error::Io(original) = error else {
                    panic!("original I/O remains owned");
                };
                assert_eq!(original.kind(), std::io::ErrorKind::Other);
                assert_eq!(original.to_string(), "unrelated original codec I/O");
                assert!(original.get_ref().is_some());
            } else {
                assert!(matches!(
                    error,
                    Error::InvalidValue {
                        context: "unrelated original codec value"
                    }
                ));
            }
        }
    }
}

#[test]
fn count_refusal_preserves_actual_enclosing_allocation_and_work_owners() {
    use norito::core::{
        DecodeLimits, DecodeLocalRefusal, classify_decode_attempt, decode_field_canonical,
        reserve_decode_allocation, with_decode_limits_scope,
    };
    use std::cell::RefCell;
    struct Original {
        exceed: bool,
        work: bool,
        bytes: Vec<u8>,
        original: RefCell<Option<DecodeLocalRefusal>>,
    }
    impl SerializePayload for Original {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            if self.exceed {
                let _ = writer.write_all(&[7; 64]);
            }
            let failure = classify_decode_attempt(|| {
                if self.work {
                    decode_field_canonical::<Vec<u8>>(&self.bytes).map(|_| ())
                } else {
                    reserve_decode_allocation(1)
                }
            })
            .unwrap_err();
            self.original.replace(failure.local_refusal());
            Err(failure.into_error())
        }
    }
    for exceed in [false, true] {
        for work in [false, true] {
            let source = Original {
                exceed,
                work,
                bytes: norito::codec::Encode::encode(&vec![1_u8]),
                original: RefCell::new(None),
            };
            let (elements, allocations) = if work {
                (0, usize::MAX)
            } else {
                (usize::MAX, 0)
            };
            let failure = with_decode_limits_scope(
                DecodeLimits::new(usize::MAX, usize::MAX, elements, allocations, usize::MAX),
                || {
                    classify_decode_attempt(|| {
                        norito::core::encoded_payload_len_bounded(&source, 63)
                    })
                },
            )
            .unwrap_err();
            assert_eq!(
                failure.into_local_refusal().unwrap(),
                source.original.take().unwrap()
            );
        }
    }
}

#[path = "exact_field_streaming_allocations/enum_rollback.rs"]
mod enum_rollback;
#[path = "exact_field_streaming_allocations/materialized_destination.rs"]
mod materialized_destination;

#[path = "exact_field_streaming_allocations/prepared_value_root.rs"]
mod prepared_value_root;
#[path = "exact_field_streaming_allocations/skipped_fields.rs"]
mod skipped_fields;
