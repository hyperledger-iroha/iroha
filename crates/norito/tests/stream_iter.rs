//! Streaming iterator regression coverage.
use super::stream::stream_frames;
use norito::core as norito_core;
use norito::core::{DecodeFlagsGuard, WireLayout, header_flags};
use norito::{
    Compression, DecodeLimits, Error, NoritoSerialize, StreamMapIter, encode_canonical_with_layout,
    serialize_into, stream_btreemap_collect_from_reader, stream_hashmap_collect_from_reader,
    stream_seq_iter, stream_seq_iter_with_limits, stream_vec_collect_from_reader,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    io::{self, Cursor, Read},
    rc::Rc,
};
#[cfg_attr(feature = "schema-structural", derive(iroha_schema::IntoSchema))]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    norito::NoritoSerialize,
    norito::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "norito.test.stream_iter.Row")]
struct Row {
    id: u32,
    tag: u16,
}
/// Reserved layout bits; every one must be rejected before payload parsing.
const RESERVED_FLAGS: [u8; 4] = [0x01, 0x04, 0x10, 0x20];
fn overflow_varint() -> Vec<u8> {
    let mut bytes = vec![0x80; 9];
    bytes.push(0x02);
    bytes
}
fn frame_with_unchecked_flags<T: NoritoSerialize>(payload: &[u8], flags: u8) -> Vec<u8> {
    let mut bytes =
        norito_core::frame_bare_with_header_flags::<T>(payload, 0).expect("frame payload");
    bytes[norito_core::Header::SIZE - 1] = flags;
    bytes
}
#[test]
fn stream_seq_iter_half_then_finish() {
    // Build a reasonably large Vec<u32>
    let v: Vec<u32> = (0..10_000u32).map(|i| i.wrapping_mul(7) + 3).collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &v, Compression::None).unwrap();
    // Iterate half, then finish()
    let mut it = stream_seq_iter::<_, u32>(Cursor::new(buf.clone())).unwrap();
    let mut sum = 0u64;
    for (i, x) in it.by_ref().enumerate() {
        let x = x.unwrap();
        sum = sum.wrapping_add(x as u64);
        if i >= v.len() / 2 {
            break;
        }
    }
    // Ensure finish() verifies integrity
    it.finish().unwrap();
    assert!(sum > 0);
}
#[test]
fn stream_map_iter_partial_then_finish() {
    // HashMap<String,u32>
    let mut hm: HashMap<String, u32> = HashMap::new();
    for i in 0..3000u32 {
        hm.insert(format!("k-{}", i * 11), i * 5 + 1);
    }
    let mut buf = Vec::new();
    serialize_into(&mut buf, &hm, Compression::None).unwrap();
    let mut it = StreamMapIter::<String, u32>::new_hash(Cursor::new(buf.clone())).unwrap();
    let mut cnt = 0usize;
    for kv in it.by_ref() {
        let (_k, _v) = kv.unwrap();
        cnt += 1;
        if cnt >= 1000 {
            break;
        }
    }
    it.finish().unwrap();
    assert!(cnt == 1000);
    // With no entries consumed, finish must drain the stream and verify its CRC.
    let bm: BTreeMap<_, _> = (0..5000u64)
        .map(|i| (i * 3 + 1, format!("v-{i}")))
        .collect();
    for frame in stream_frames(&bm) {
        let iter = StreamMapIter::<u64, String>::new_btree(Cursor::new(frame)).unwrap();
        iter.finish().unwrap();
    }
}
#[test]
fn stream_seq_iter_compact_len_roundtrip() {
    let values: Vec<u32> = (0..256u32).map(|i| i.wrapping_mul(3) + 1).collect();
    let bytes = encode_canonical_with_layout(&values, WireLayout::Compact).unwrap();
    let mut iter = stream_seq_iter::<_, u32>(Cursor::new(bytes)).expect("iter");
    let collected: Vec<u32> = iter.by_ref().map(|v| v.expect("value")).collect();
    iter.finish().expect("finish");
    assert_eq!(collected, values);
    norito_core::reset_decode_state();
}
#[test]
fn stream_seq_iter_derived_struct_roundtrip() {
    let values = vec![
        Row { id: 1, tag: 9 },
        Row { id: 2, tag: 7 },
        Row { id: 3, tag: 5 },
    ];
    let bytes = encode_canonical_with_layout(&values, WireLayout::Fixed).unwrap();
    let mut iter = stream_seq_iter::<_, Row>(Cursor::new(bytes)).expect("iter");
    let collected: Vec<Row> = iter.by_ref().map(|v| v.expect("value")).collect();
    iter.finish().expect("finish");
    assert_eq!(collected, values);
    norito_core::reset_decode_state();
}
#[test]
fn stream_map_compact_len_roundtrip() {
    let mut hm: HashMap<String, u32> = HashMap::new();
    for i in 0..256u32 {
        hm.insert(format!("k-{}", i * 7), i.wrapping_mul(5) + 1);
    }
    let bytes = encode_canonical_with_layout(&hm, WireLayout::Compact).unwrap();
    let iter_out: HashMap<String, u32> = StreamMapIter::new_hash(Cursor::new(bytes.clone()))
        .expect("iter")
        .map(|kv| kv.expect("entry"))
        .collect();
    assert_eq!(iter_out, hm);
    let collected =
        stream_hashmap_collect_from_reader::<_, String, u32>(Cursor::new(bytes)).expect("collect");
    assert_eq!(collected, hm);
    let mut bm: BTreeMap<u64, String> = BTreeMap::new();
    for i in 0..128u64 {
        bm.insert(i * 3 + 1, format!("v-{i}"));
    }
    let bytes = encode_canonical_with_layout(&bm, WireLayout::Compact).unwrap();
    let collected =
        stream_btreemap_collect_from_reader::<_, u64, String>(Cursor::new(bytes)).expect("collect");
    assert_eq!(collected, bm);
    norito_core::reset_decode_state();
}

#[test]
fn lazy_streams_scope_layout_to_each_read() {
    let words = vec![String::from("red"), String::from("blue")];
    let entries = BTreeMap::from([(1_u8, vec![2_u8]), (3, vec![4, 5])]);
    let fixed = encode_canonical_with_layout(&words, WireLayout::Fixed).unwrap();
    let dense = encode_canonical_with_layout(&entries, WireLayout::Dense).unwrap();

    let mut seq = stream_seq_iter::<_, String>(Cursor::new(fixed)).unwrap();
    assert_eq!(norito_core::effective_decode_flags(), None);
    let mut map = StreamMapIter::<u8, Vec<u8>>::new_btree(Cursor::new(dense)).unwrap();
    assert_eq!(norito_core::effective_decode_flags(), None);

    // String lengths and nested byte counts both differ from the caller's layout.
    let compact = header_flags::COMPACT_LEN;
    let _outer = DecodeFlagsGuard::enter(compact);
    assert_eq!(seq.next().unwrap().unwrap(), words[0]);
    assert_eq!(norito_core::effective_decode_flags(), Some(compact));
    assert_eq!(map.next().unwrap().unwrap(), (1, vec![2]));
    assert_eq!(norito_core::effective_decode_flags(), Some(compact));
    drop(seq);
    assert_eq!(norito_core::effective_decode_flags(), Some(compact));
    assert_eq!(map.next().unwrap().unwrap(), (3, vec![4, 5]));
    map.finish().unwrap();
    assert_eq!(norito_core::effective_decode_flags(), Some(compact));
}

#[test]
fn stream_seq_rejects_a_suffix_inside_an_element() {
    // The declared three-byte field contains a one-byte vector and a stray byte.
    let frame = norito_core::frame_bare_with_header_flags::<Vec<Vec<u8>>>(
        &[1, 3, 1, 7, 0],
        WireLayout::Dense.code(),
    )
    .unwrap();
    assert!(matches!(
        stream_vec_collect_from_reader::<_, Vec<u8>>(frame.as_slice()),
        Err(Error::LengthMismatch)
    ));
    let mut iter = stream_seq_iter::<_, Vec<u8>>(Cursor::new(frame)).unwrap();
    assert!(matches!(iter.next(), Some(Err(Error::LengthMismatch))));
    assert_eq!(norito_core::effective_decode_flags(), None);
}

#[test]
fn stream_map_rejects_a_suffix_inside_either_field() {
    for payload in [
        [1, 3, 7, 0, 0, 2, 1, 8], // Extra byte after the u16 key.
        [1, 2, 7, 0, 3, 1, 8, 0], // Extra byte after the nested vector.
    ] {
        let frame = norito_core::frame_bare_with_header_flags::<HashMap<u16, Vec<u8>>>(
            &payload,
            WireLayout::Dense.code(),
        )
        .unwrap();
        assert!(matches!(
            stream_hashmap_collect_from_reader::<_, u16, Vec<u8>>(frame.as_slice()),
            Err(Error::LengthMismatch)
        ));
        let mut iter = StreamMapIter::<u16, Vec<u8>>::new_hash(Cursor::new(frame)).unwrap();
        assert!(matches!(iter.next(), Some(Err(Error::LengthMismatch))));
        assert!(iter.next().is_none());
        assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));
        assert_eq!(norito_core::effective_decode_flags(), None);
    }
}

#[test]
fn stream_seq_iter_rejects_short_seq_header() {
    let flags = 0;
    let payload = vec![0xAA; 4];
    let bytes =
        norito_core::frame_bare_with_header_flags::<Vec<u32>>(&payload, flags).expect("frame");
    let err = stream_seq_iter::<_, u32>(Cursor::new(bytes))
        .err()
        .expect("iter");
    assert!(matches!(err, Error::LengthMismatch));
    norito_core::reset_decode_state();
}
#[test]
fn stream_seq_iter_rejects_reserved_flags() {
    for flags in RESERVED_FLAGS {
        let payload = vec![0u8; 8];
        let bytes = frame_with_unchecked_flags::<Vec<u32>>(&payload, flags);
        let err = stream_seq_iter::<_, u32>(Cursor::new(bytes))
            .err()
            .expect("iter");
        assert!(matches!(err, Error::UnsupportedFeature(_)));
        norito_core::reset_decode_state();
    }
}
#[test]
fn stream_map_iter_rejects_short_entry_count_header() {
    let flags = 0;
    let payload = vec![0xBB; 4];
    let bytes = norito_core::frame_bare_with_header_flags::<HashMap<u8, u8>>(&payload, flags)
        .expect("frame");
    let err = StreamMapIter::<u8, u8>::new_hash(Cursor::new(bytes))
        .err()
        .expect("iter");
    assert!(matches!(err, Error::LengthMismatch));
    norito_core::reset_decode_state();
}
#[test]
fn stream_map_iter_rejects_reserved_flags() {
    for flags in RESERVED_FLAGS {
        let payload = vec![0u8; 8];
        let bytes = frame_with_unchecked_flags::<HashMap<u8, u8>>(&payload, flags);
        let err = StreamMapIter::<u8, u8>::new_hash(Cursor::new(bytes))
            .err()
            .expect("iter");
        assert!(matches!(err, Error::UnsupportedFeature(_)));
        norito_core::reset_decode_state();
    }
}
#[test]
fn stream_map_collect_rejects_reserved_flags() {
    for flags in RESERVED_FLAGS {
        let payload = vec![0u8; 8];
        let bytes = frame_with_unchecked_flags::<HashMap<u8, u8>>(&payload, flags);
        let err = stream_hashmap_collect_from_reader::<_, u8, u8>(Cursor::new(bytes))
            .expect_err("collect");
        assert!(matches!(err, Error::UnsupportedFeature(_)));
        norito_core::reset_decode_state();
    }
}
#[test]
fn stream_map_iter_rejects_overflowing_key_len_varint() {
    let flags = header_flags::COMPACT_LEN;
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u64.to_le_bytes());
    payload.extend_from_slice(&overflow_varint());
    let bytes = norito_core::frame_bare_with_header_flags::<HashMap<u8, u8>>(&payload, flags)
        .expect("frame");
    let mut iter = StreamMapIter::<u8, u8>::new_hash(Cursor::new(bytes)).expect("iter");
    let item = iter.next().expect("item");
    assert!(matches!(item, Err(Error::LengthMismatch)));
    norito_core::reset_decode_state();
}
#[test]
fn stream_map_collect_rejects_overflowing_key_len_varint() {
    let flags = header_flags::COMPACT_LEN;
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u64.to_le_bytes());
    payload.extend_from_slice(&overflow_varint());
    let bytes = norito_core::frame_bare_with_header_flags::<HashMap<u8, u8>>(&payload, flags)
        .expect("frame");
    let err =
        stream_hashmap_collect_from_reader::<_, u8, u8>(Cursor::new(bytes)).expect_err("collect");
    assert!(matches!(err, Error::LengthMismatch));
    norito_core::reset_decode_state();
}

fn dense_frame_with_bad_checksum<T: NoritoSerialize>(payload: &[u8]) -> Vec<u8> {
    let mut frame =
        norito_core::frame_bare_with_header_flags::<T>(payload, WireLayout::Dense.code())
            .expect("dense frame");
    frame[norito_core::Header::SIZE - 9] ^= 1;
    frame
}

#[test]
fn stream_seq_consumes_invalid_values_and_verifies_the_final_checksum() {
    // The first and last tags are invalid. Decoding can continue after a
    // complete body, and the final checksum error takes precedence.
    let frame = dense_frame_with_bad_checksum::<Vec<bool>>(&[3, 1, 2, 1, 1, 1, 2]);
    let mut iter = stream_seq_iter::<_, bool>(Cursor::new(frame)).unwrap();
    assert!(matches!(
        iter.next(),
        Some(Err(Error::InvalidTag { tag: 2, .. }))
    ));
    assert!(matches!(iter.next(), Some(Ok(true))));
    assert!(matches!(iter.next(), Some(Err(Error::ChecksumMismatch))));
    assert!(iter.next().is_none());
    iter.finish().expect("checksum already reported");
}

#[test]
fn stream_seq_never_retries_a_failed_length_prefix() {
    // Only three bytes remain. Retrying would decode those bytes as a valid u16.
    let frame = norito_core::frame_bare_with_header_flags::<Vec<u16>>(
        &[1, 4, 2, 7, 0],
        WireLayout::Dense.code(),
    )
    .unwrap();
    let mut iter = stream_seq_iter::<_, u16>(Cursor::new(frame)).unwrap();
    assert!(matches!(iter.next(), Some(Err(Error::LengthMismatch))));
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));
}

#[test]
fn stream_seq_stops_after_a_truncated_raw_body() {
    let mut frame = encode_canonical_with_layout(&vec![7_u8, 8], WireLayout::Dense).unwrap();
    frame.pop();
    let mut iter = stream_seq_iter::<_, u8>(Cursor::new(frame)).unwrap();
    assert_eq!(iter.next().unwrap().unwrap(), 7);
    assert!(matches!(iter.next(), Some(Err(_))));
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));
}

#[test]
fn stream_map_never_treats_a_value_as_a_key_after_a_failed_key() {
    // After the invalid key, the first value and second key could form a valid pair.
    let frame = norito_core::frame_bare_with_header_flags::<HashMap<bool, bool>>(
        &[2, 1, 2, 1, 1, 1, 0, 1, 1],
        WireLayout::Dense.code(),
    )
    .unwrap();
    let mut iter = StreamMapIter::<bool, bool>::new_hash(Cursor::new(frame)).unwrap();
    assert!(matches!(
        iter.next(),
        Some(Err(Error::InvalidTag { tag: 2, .. }))
    ));
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));
}

#[test]
fn stream_map_checks_crc_on_last_entry_or_finish_for_empty_map() {
    let empty = dense_frame_with_bad_checksum::<HashMap<u8, u8>>(&[0]);
    assert!(matches!(
        stream_hashmap_collect_from_reader::<_, u8, u8>(empty.as_slice()),
        Err(Error::ChecksumMismatch)
    ));
    let mut iter = StreamMapIter::<u8, u8>::new_hash(Cursor::new(empty)).unwrap();
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::ChecksumMismatch)));

    let frame = dense_frame_with_bad_checksum::<HashMap<u8, u8>>(&[2, 1, 3, 1, 4, 1, 5, 1, 6]);
    let mut iter = StreamMapIter::<u8, u8>::new_hash(Cursor::new(frame)).unwrap();
    assert_eq!(iter.next().unwrap().unwrap(), (3, 4));
    assert!(matches!(iter.next(), Some(Err(Error::ChecksumMismatch))));
    assert!(iter.next().is_none());
    assert!(matches!(iter.finish(), Err(Error::ChecksumMismatch)));
}

#[test]
fn stream_map_collect_rejects_duplicate_last_key_before_crc() {
    let duplicate = [2, 1, 3, 1, 4, 1, 3, 1, 6];
    let hash = dense_frame_with_bad_checksum::<HashMap<u8, u8>>(&duplicate);
    let tree = dense_frame_with_bad_checksum::<BTreeMap<u8, u8>>(&duplicate);
    assert!(matches!(
        stream_hashmap_collect_from_reader::<_, u8, u8>(hash.as_slice()),
        Err(Error::LengthMismatch)
    ));
    assert!(matches!(
        stream_btreemap_collect_from_reader::<_, u8, u8>(tree.as_slice()),
        Err(Error::LengthMismatch)
    ));
}

#[test]
fn stream_seq_truncated_prefix_leaves_next_frame_untouched() {
    let mut compact = 1_u64.to_le_bytes().to_vec();
    compact.push(0x80);
    // Two prefixes would fit, but the first element body leaves only seven
    // bytes for the second fixed-width prefix.
    let mut fixed = 2_u64.to_le_bytes().to_vec();
    fixed.extend_from_slice(&2_u64.to_le_bytes());
    fixed.extend_from_slice(&[7; 9]);
    let next = norito::to_bytes(&vec![9_u8]).unwrap();
    for (layout, payload) in [
        (WireLayout::Dense, vec![0x80]),
        (WireLayout::Fixed, vec![0; 7]),
        (WireLayout::Compact, compact),
        (WireLayout::Fixed, fixed),
    ] {
        let mut frame =
            norito_core::frame_bare_with_header_flags::<Vec<u16>>(&payload, layout.code()).unwrap();
        frame.extend_from_slice(&next);
        let mut reader = frame.as_slice();
        let result = stream_vec_collect_from_reader::<_, u16>(&mut reader);
        assert!(
            reader.ends_with(&next),
            "{layout:?} consumed the next frame"
        );
        assert!(matches!(result, Err(Error::LengthMismatch)), "{result:?}");
    }
}

#[test]
fn stream_map_truncated_value_prefix_leaves_next_frame_untouched() {
    let mut payload = 1_u64.to_le_bytes().to_vec();
    payload.extend_from_slice(&[1, 7, 0x80]);
    let mut frame = norito_core::frame_bare_with_header_flags::<HashMap<u8, u8>>(
        &payload,
        header_flags::COMPACT_LEN,
    )
    .unwrap();
    frame.push(0x01);
    let mut reader = frame.as_slice();
    assert!(matches!(
        stream_hashmap_collect_from_reader::<_, u8, u8>(&mut reader),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(reader, &[0x01]);
}

#[test]
fn stream_map_finish_skips_value_decoding() {
    let frame = norito_core::frame_bare_with_header_flags::<HashMap<u8, bool>>(
        &[1, 1, 7, 1, 2],
        WireLayout::Dense.code(),
    )
    .unwrap();
    assert!(matches!(
        stream_hashmap_collect_from_reader::<_, u8, bool>(frame.as_slice()),
        Err(Error::InvalidTag { tag: 2, .. })
    ));
    let iter = StreamMapIter::<u8, bool>::new_hash(Cursor::new(frame)).unwrap();
    iter.finish().expect("valid framing and checksum");
}

// Force short reads and retain the position after the iterator consumes its reader.
#[derive(Clone)]
struct ShortReads(Rc<RefCell<Cursor<Vec<u8>>>>);

impl ShortReads {
    fn new(frame: Vec<u8>) -> Self {
        Self(Rc::new(RefCell::new(Cursor::new(frame))))
    }
}

impl Read for ShortReads {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(113);
        self.0.borrow_mut().read(&mut buf[..len])
    }
}

#[test]
fn stream_raw_vector_short_reads_check_output_budget_and_checksum() {
    let data: Vec<u8> = (0..=255).cycle().take(64 * 1024 + 3).collect();
    let n = data.len();
    let collect = |frame, budget| {
        norito::with_decode_limits(DecodeLimits::new(n, 0, n, budget, 0), || {
            stream_vec_collect_from_reader::<_, u8>(ShortReads::new(frame))
        })
    };
    for mut frame in stream_frames(&data) {
        assert_eq!(collect(frame.clone(), 2 * n).unwrap(), data);
        assert!(matches!(
            collect(frame.clone(), 2 * n - 1),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == (2 * n) as u64
        ));
        frame[norito_core::Header::SIZE - 9] ^= 1;
        assert!(matches!(
            collect(frame, 2 * n),
            Err(Error::ChecksumMismatch)
        ));
    }
}

#[test]
fn finish_charges_only_count_and_skipped_fields_and_checks_crc() {
    const LEN: usize = 64 * 1024 + 3;
    fn check<T: NoritoSerialize>(
        value: &T,
        count: usize,
        finish: impl Fn(ShortReads, DecodeLimits) -> Result<(), Error>,
    ) {
        for mut frame in stream_frames(value) {
            let flags = norito_core::Header::read(frame.as_slice())
                .unwrap()
                .layout_code();
            // Both shapes have two string fields. Each includes its own text length.
            let field = LEN + norito_core::len_prefix_len_with_flags(LEN, flags);
            let total = count + 2 * field;
            let run = |frame, budget| {
                let limits = DecodeLimits::new(count, field, count, budget, 0);
                finish(ShortReads::new(frame), limits)
            };
            run(frame.clone(), total).unwrap();
            let result = run(frame.clone(), total - 1);
            assert!(
                matches!(
                    result,
                    Err(Error::TotalAllocationExceeded { attempted, limit })
                        if attempted == total as u64 && limit == (total - 1) as u64
                ),
                "layout {flags}, expected {total} bytes, got {result:?}"
            );
            frame[norito_core::Header::SIZE - 9] ^= 1;
            assert!(matches!(run(frame, total), Err(Error::ChecksumMismatch)));
        }
    }

    let words = vec!["a".repeat(LEN), "b".repeat(LEN)];
    let map = BTreeMap::from([(words[0].clone(), words[1].clone())]);
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = norito_core::WireLayoutGuard::enter(layout);
        check(&words, 2, |reader, limits| {
            stream_seq_iter_with_limits::<_, String>(reader, limits)?.finish()
        });
        check(&map, 1, |reader, limits| {
            StreamMapIter::<String, String>::new_btree_with_limits(reader, limits)?.finish()
        });
    }
}

#[test]
fn finish_after_one_entry_never_reads_the_next_plain_frame() {
    let next = norito::to_bytes(&vec![9_u8]).unwrap();
    let check = |mut frame: Vec<u8>, len, finish: fn(ShortReads) -> Result<(), Error>| {
        let end = frame.len();
        frame.extend_from_slice(&next);
        let reader = ShortReads::new(frame);
        let result = finish(reader.clone());
        let position = reader.0.borrow().position() as usize;
        if len == 2 {
            result.unwrap();
            assert_eq!(position, end);
        } else {
            // Only two bytes remain. Reject the field before reading its body.
            assert!(matches!(result, Err(Error::LengthMismatch)));
            assert_eq!(position, end - 2);
        }
    };
    for len in [2, 3] {
        let seq = norito_core::frame_bare_with_header_flags::<Vec<u16>>(
            &[2, 2, 7, 0, len, 8, 0],
            WireLayout::Dense.code(),
        )
        .unwrap();
        check(seq, len, |reader| {
            let mut iter = stream_seq_iter::<_, u16>(reader)?;
            assert_eq!(iter.next().unwrap()?, 7);
            iter.finish()
        });
        let map = norito_core::frame_bare_with_header_flags::<HashMap<u8, u16>>(
            &[2, 1, 1, 2, 7, 0, 1, 2, len, 8, 0],
            WireLayout::Dense.code(),
        )
        .unwrap();
        check(map, len, |reader| {
            let mut iter = StreamMapIter::<u8, u16>::new_hash(reader)?;
            assert_eq!(iter.next().unwrap()?, (1, 7));
            iter.finish()
        });
    }
}
