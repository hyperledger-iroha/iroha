//! Streaming iterator regression coverage.
use norito::core as norito_core;
use norito::core::{DecodeFlagsGuard, WireLayout, header_flags};
use norito::{
    Compression, Error, NoritoSerialize, StreamMapIter, serialize_into,
    stream_btreemap_collect_from_reader, stream_hashmap_collect_from_reader, stream_seq_iter,
};
use std::{
    collections::{BTreeMap, HashMap},
    io::Cursor,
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
    // BTreeMap<u64,String> compressed streaming, consume fully via finish()
    let mut bm: BTreeMap<u64, String> = BTreeMap::new();
    for i in 0..5000u64 {
        bm.insert(i * 3 + 1, format!("v-{i}"));
    }
    let mut z = Vec::new();
    serialize_into(&mut z, &bm, Compression::Zstd).unwrap();
    let it2 = StreamMapIter::<u64, String>::new_btree(Cursor::new(z.clone())).unwrap();
    // Don't consume any entries; just finish and verify CRC
    it2.finish().unwrap();
}
#[test]
fn stream_seq_iter_compact_len_roundtrip() {
    let values: Vec<u32> = (0..256u32).map(|i| i.wrapping_mul(3) + 1).collect();
    let flags = header_flags::COMPACT_LEN;
    let payload = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut payload = Vec::new();
        norito_core::serialize_to_buffer(&values, &mut payload).expect("serialize");
        payload
    };
    let bytes =
        norito_core::frame_bare_with_header_flags::<Vec<u32>>(&payload, flags).expect("frame");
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
    let flags = 0;
    let payload = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut payload = Vec::new();
        norito_core::serialize_to_buffer(&values, &mut payload).expect("serialize");
        payload
    };
    let bytes =
        norito_core::frame_bare_with_header_flags::<Vec<Row>>(&payload, flags).expect("frame");
    let mut iter = stream_seq_iter::<_, Row>(Cursor::new(bytes)).expect("iter");
    let collected: Vec<Row> = iter.by_ref().map(|v| v.expect("value")).collect();
    iter.finish().expect("finish");
    assert_eq!(collected, values);
    norito_core::reset_decode_state();
}
#[test]
fn stream_map_compact_len_roundtrip() {
    let flags = header_flags::COMPACT_LEN;
    let mut hm: HashMap<String, u32> = HashMap::new();
    for i in 0..256u32 {
        hm.insert(format!("k-{}", i * 7), i.wrapping_mul(5) + 1);
    }
    let payload = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut payload = Vec::new();
        norito_core::serialize_to_buffer(&hm, &mut payload).expect("serialize");
        payload
    };
    let bytes = norito_core::frame_bare_with_header_flags::<HashMap<String, u32>>(&payload, flags)
        .expect("frame");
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
    let payload = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut payload = Vec::new();
        norito_core::serialize_to_buffer(&bm, &mut payload).expect("serialize");
        payload
    };
    let bytes = norito_core::frame_bare_with_header_flags::<BTreeMap<u64, String>>(&payload, flags)
        .expect("frame");
    let collected =
        stream_btreemap_collect_from_reader::<_, u64, String>(Cursor::new(bytes)).expect("collect");
    assert_eq!(collected, bm);
    norito_core::reset_decode_state();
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
    fixed.extend_from_slice(&1_u64.to_le_bytes());
    fixed.extend_from_slice(&[7; 8]);
    let next = norito::to_bytes(&vec![9_u8]).unwrap();
    for (layout, payload) in [
        (WireLayout::Dense, vec![0x80]),
        (WireLayout::Fixed, vec![0; 7]),
        (WireLayout::Compact, compact),
        (WireLayout::Fixed, fixed),
    ] {
        let mut frame =
            norito_core::frame_bare_with_header_flags::<Vec<u8>>(&payload, layout.code()).unwrap();
        frame.extend_from_slice(&next);
        let mut reader = frame.as_slice();
        let result = norito::stream_vec_collect_from_reader::<_, u8>(&mut reader);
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
