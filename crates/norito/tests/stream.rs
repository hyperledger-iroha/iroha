//! Streaming round trips and framing checks for supported compression modes.
#![allow(clippy::manual_div_ceil)]
use norito::{
    Compression, DecodeLimits, Error,
    core::{
        Header, NoritoDeserialize, NoritoSerialize, WireLayout, WireLayoutGuard,
        frame_bare_with_header_flags,
    },
    deserialize_stream, inspect_stream_vec_len_bounded_from_reader, serialize_into,
    stream_btreeset_collect_from_reader, stream_hashset_collect_from_reader,
    stream_linkedlist_collect_from_reader, stream_seq_iter_with_limits,
    stream_vec_collect_from_reader, stream_vec_fold_from_reader,
    stream_vecdeque_collect_from_reader,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque},
    io::Cursor,
};

pub(super) fn stream_frames<T: NoritoSerialize>(value: &T) -> impl Iterator<Item = Vec<u8>> {
    [
        Compression::None,
        #[cfg(feature = "compression")]
        Compression::Zstd,
    ]
    .into_iter()
    .map(move |compression| {
        let mut frame = Vec::new();
        serialize_into(&mut frame, value, compression).expect("encode stream");
        frame
    })
}

#[derive(
    Debug,
    PartialEq,
    NoritoSerialize,
    NoritoDeserialize,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "norito.test.stream.BigData")]
struct BigData(Vec<u8>);
#[repr(align(64))]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    NoritoSerialize,
    NoritoDeserialize,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "norito.test.stream.AlignedWord")]
struct AlignedWord(u128);
#[test]
fn stream_large_payload_no_compression() {
    let data = BigData(vec![42; 5 * 1024 * 1024]);
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    let decoded: BigData = deserialize_stream(buf.as_slice()).unwrap();
    assert_eq!(data, decoded);
}
#[cfg(feature = "compression")]
#[test]
fn stream_large_payload_zstd() {
    let data = BigData(vec![7; 5 * 1024 * 1024]);
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::Zstd).unwrap();
    let decoded: BigData = deserialize_stream(buf.as_slice()).unwrap();
    assert_eq!(data, decoded);
}

#[test]
fn complete_input_requires_eof_while_collection_reads_stop_at_one_frame() {
    use std::io::Read as _;

    let data = vec![7_u8, 8, 9];
    for frame in stream_frames(&data) {
        let joined = [frame.as_slice(), frame.as_slice()].concat();
        assert!(matches!(
            deserialize_stream::<_, Vec<u8>>(joined.as_slice()),
            Err(Error::LengthMismatch)
        ));

        // Deliver the next frame in a separate read, without an intervening EOF.
        let mut reader = frame.as_slice().chain(frame.as_slice());
        for _ in 0..2 {
            assert_eq!(
                stream_vec_collect_from_reader::<_, u8>(&mut reader).unwrap(),
                data
            );
        }
    }
}

#[cfg(feature = "compression")]
#[test]
fn stream_vector_requires_one_zstd_member_of_exact_length() {
    let data = vec![7_u8, 8, 9];
    let frame = stream_frames(&data).last().unwrap();
    // Keep the original length and CRC for both malformed bodies.
    let (header, member) = frame.split_at(Header::SIZE);
    let mut payload = zstd::decode_all(member).unwrap();
    let encode = |bytes: &[u8]| zstd::encode_all(bytes, 1).unwrap();
    let (first, last) = payload.split_at(payload.len() - 1);
    let split = [encode(first), encode(last)].concat();
    payload.push(0);
    for body in [encode(&payload), split] {
        let invalid = [header, body.as_slice()].concat();
        assert!(stream_vec_collect_from_reader::<_, u8>(invalid.as_slice()).is_err());
        let mut iter = norito::stream_seq_iter::<_, u8>(Cursor::new(invalid)).unwrap();
        assert_eq!(iter.next().unwrap().unwrap(), data[0]);
        assert!(iter.finish().is_err());
    }
}

#[test]
fn stream_vec_fold_uncompressed() {
    let data: Vec<u32> = (0..10_000u32).map(|i| i.wrapping_mul(3) + 1).collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    // Fold to sum via streaming
    let sum: u64 =
        stream_vec_fold_from_reader::<_, u32, u64, _>(buf.as_slice(), 0, |acc, v| acc + v as u64)
            .unwrap();
    let expect: u64 = data.iter().map(|&v| v as u64).sum();
    assert_eq!(sum, expect);
}
#[test]
fn stream_vec_collect_strings() {
    let data: Vec<String> = (0..2048).map(|i| format!("str-{}-{}", i, i * 17)).collect();
    for frame in stream_frames(&data) {
        let out: Vec<String> = stream_vec_collect_from_reader(frame.as_slice()).unwrap();
        assert_eq!(out, data);
    }
}
#[test]
fn stream_vec_count_preflight_uses_authoritative_layout_and_cap() {
    let payload = vec![vec![1_u8; 7], vec![2_u8; 11], vec![3_u8; 13]];
    for bytes in stream_frames(&payload) {
        assert_eq!(
            inspect_stream_vec_len_bounded_from_reader::<_, Vec<u8>>(bytes.as_slice(), 3)
                .expect("exact cap accepts vector"),
            3
        );
        assert!(matches!(
            inspect_stream_vec_len_bounded_from_reader::<_, Vec<u8>>(bytes.as_slice(), 2),
            Err(Error::SequenceLengthExceeded {
                length: 3,
                limit: 2
            })
        ));
    }
}

#[test]
fn stream_raw_vector_charges_count_and_output_without_element_fields() {
    let data: Vec<u8> = (0..=255).cycle().take(8193).collect();
    let n = data.len();
    let count_only = DecodeLimits::new(n, 0, n, n, 0);
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for mut frame in stream_frames(&data) {
            // Raw bytes have no compact fields, so writers can clear this minor-0 flag.
            if layout == WireLayout::Compact {
                frame[Header::SIZE - 1] = layout.code();
            }
            let bytes = frame.as_slice();
            assert_eq!(
                inspect_stream_vec_len_bounded_from_reader::<_, u8>(bytes, n).unwrap(),
                n
            );
            assert!(matches!(
                inspect_stream_vec_len_bounded_from_reader::<_, u8>(bytes, n - 1),
                Err(Error::SequenceLengthExceeded { .. })
            ));
            let sum = norito::with_decode_limits(count_only, || {
                stream_vec_fold_from_reader::<_, u8, _, _>(bytes, 0_u64, |total, b| {
                    total + u64::from(b)
                })
            })
            .unwrap();
            assert_eq!(sum, data.iter().copied().map(u64::from).sum::<u64>());
            let collected =
                norito::with_decode_limits(DecodeLimits::new(n, 0, n, 2 * n, 0), || {
                    stream_vec_collect_from_reader::<_, u8>(bytes)
                })
                .unwrap();
            assert_eq!(collected, data);

            let mut iter =
                stream_seq_iter_with_limits::<_, u8>(Cursor::new(frame.clone()), count_only)
                    .unwrap();
            assert!(iter.by_ref().take(256).map(Result::unwrap).eq(0..=255));
            iter.finish().unwrap();
            frame[Header::SIZE - 9] ^= 1;
            let mut iter =
                stream_seq_iter_with_limits::<_, u8>(Cursor::new(frame), count_only).unwrap();
            assert_eq!(iter.next().unwrap().unwrap(), data[0]);
            assert!(matches!(iter.finish(), Err(Error::ChecksumMismatch)));
        }
    }
}

#[test]
fn stream_raw_vector_respects_count_and_frame_boundaries() {
    let frame = |payload: &[u8]| {
        frame_bare_with_header_flags::<Vec<u8>>(payload, WireLayout::Dense.code()).unwrap()
    };
    let extra = frame(&[2, 7, 8, 9]);
    let mut reader = extra.as_slice();
    assert_eq!(
        inspect_stream_vec_len_bounded_from_reader::<_, u8>(&mut reader, 2).unwrap(),
        2
    );
    assert_eq!(reader, [7, 8, 9]);
    let mut iter = norito::stream_seq_iter::<_, u8>(Cursor::new(extra)).unwrap();
    assert_eq!(iter.next().unwrap().unwrap(), 7);
    assert!(matches!(iter.finish(), Err(Error::LengthMismatch)));

    let next = frame(&[1, 9]);
    let mut joined = frame(&[3, 7, 8]);
    joined.extend_from_slice(&next);
    let mut reader = joined.as_slice();
    assert!(matches!(
        stream_vec_collect_from_reader::<_, u8>(&mut reader),
        Err(Error::LengthMismatch)
    ));
    assert!(reader.ends_with(&next));
}

#[test]
fn stream_byte_collections_follow_the_declared_element_layout() {
    fn check<C>(value: C, read: fn(Cursor<Vec<u8>>) -> Result<C, Error>)
    where
        C: NoritoSerialize + PartialEq + std::fmt::Debug,
    {
        for frame in stream_frames(&value) {
            assert_eq!(read(Cursor::new(frame)).unwrap(), value);
        }
    }

    let items = [0x80_u8, 1, 0, 255];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        check(VecDeque::from(items), stream_vecdeque_collect_from_reader);
        check(
            LinkedList::from(items),
            stream_linkedlist_collect_from_reader,
        );
        check(HashSet::from(items), stream_hashset_collect_from_reader);
        check(BTreeSet::from(items), stream_btreeset_collect_from_reader);
    }
}

#[test]
fn stream_byte_sets_reject_duplicate_entries() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut payload = Vec::new();
        norito::core::serialize_to_buffer(&VecDeque::from([7_u8, 7]), &mut payload).unwrap();
        let hash = frame_bare_with_header_flags::<HashSet<u8>>(&payload, layout.code()).unwrap();
        let tree = frame_bare_with_header_flags::<BTreeSet<u8>>(&payload, layout.code()).unwrap();
        assert!(matches!(
            stream_hashset_collect_from_reader::<_, u8>(hash.as_slice()),
            Err(Error::LengthMismatch)
        ));
        assert!(matches!(
            stream_btreeset_collect_from_reader::<_, u8>(tree.as_slice()),
            Err(Error::LengthMismatch)
        ));
    }
}
#[test]
fn stream_vec_fold_handles_large_elements() {
    let payload: Vec<Vec<u8>> = (0..32)
        .map(|i| vec![i as u8; 64 * 1024 + (i as usize)])
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &payload, Compression::None).expect("serialize large elements");
    let total_len: usize =
        stream_vec_fold_from_reader::<_, Vec<u8>, usize, _>(buf.as_slice(), 0, |acc, chunk| {
            acc + chunk.len()
        })
        .expect("stream fold large elements");
    let expected: usize = payload.iter().map(|chunk| chunk.len()).sum();
    assert_eq!(total_len, expected);
}

fn assert_padding<T>(frame: &[u8]) -> usize {
    let header = Header::read(frame).unwrap();
    assert_eq!(header.compression, Compression::None);
    let padding = frame.len() - Header::SIZE - header.length as usize;
    let align = norito::core::archived_payload_align::<T>();
    assert_eq!(padding, Header::SIZE.next_multiple_of(align) - Header::SIZE);
    padding
}

#[test]
fn stream_vec_collect_handles_alignment_padding() {
    let data: Vec<AlignedWord> = (0..128)
        .map(|i| AlignedWord((i as u128) << 32 | 0xA5A5))
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    assert_padding::<Vec<AlignedWord>>(&buf);
    let collected: Vec<AlignedWord> = stream_vec_collect_from_reader(buf.as_slice()).unwrap();
    assert_eq!(collected, data);
    let folded: u128 = stream_vec_fold_from_reader::<_, AlignedWord, u128, _>(
        buf.as_slice(),
        0,
        |acc, AlignedWord(v)| acc.wrapping_add(v),
    )
    .unwrap();
    let expected: u128 = data.iter().map(|AlignedWord(v)| *v).sum();
    assert_eq!(folded, expected);
}
#[test]
fn stream_vec_collect_rejects_nonzero_padding() {
    let data: Vec<AlignedWord> = (0..8)
        .map(|i| AlignedWord((i as u128) << 32 | 0xBEEF))
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    if assert_padding::<Vec<AlignedWord>>(&buf) == 0 {
        buf[Header::SIZE] ^= 0xFF;
    } else {
        buf[Header::SIZE] = 0xFF;
    }
    let out: Result<Vec<AlignedWord>, _> = stream_vec_collect_from_reader(buf.as_slice());
    assert!(out.is_err());
}
#[test]
fn deserialize_stream_rejects_nonzero_padding() {
    let data = AlignedWord(0xCAFE_BABE_DEAD_BEEF);
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    assert!(assert_padding::<AlignedWord>(&buf) > 0);
    buf[Header::SIZE] = 1;
    let decoded: Result<AlignedWord, _> = deserialize_stream(buf.as_slice());
    assert!(decoded.is_err());
}
#[test]
fn stream_vec_iter_skips_alignment_padding() {
    let data: Vec<AlignedWord> = (0..32)
        .map(|i| AlignedWord((i as u128) << 48 | 0x55AA))
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    assert_padding::<Vec<AlignedWord>>(&buf);
    let mut iter =
        norito::stream_seq_iter::<_, AlignedWord>(Cursor::new(buf)).expect("stream iter");
    let mut decoded = Vec::new();
    for item in iter.by_ref() {
        decoded.push(item.expect("stream element"));
    }
    iter.finish().expect("finish iterator");
    assert_eq!(decoded, data);
}
#[test]
fn stream_vecdeque_collect_uncompressed() {
    let data: VecDeque<u64> = (0..4096u64).map(|i| i * 7).collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &data, Compression::None).unwrap();
    let flags = buf[Header::SIZE - 1];
    assert_eq!(
        flags,
        norito::core::default_encode_flags(),
        "stream header advertises unexpected flags: {flags:#x}"
    );
    let out = stream_vecdeque_collect_from_reader(buf.as_slice()).unwrap();
    assert_eq!(out, data);
}
#[test]
fn stream_linkedlist_collect() {
    let data: LinkedList<i32> = (-1024..1024).collect();
    for frame in stream_frames(&data) {
        let out: LinkedList<i32> = stream_linkedlist_collect_from_reader(frame.as_slice()).unwrap();
        assert!(out.iter().eq(data.iter()));
    }
}
#[test]
fn stream_sets_collect_uncompressed() {
    let mut hs: HashSet<String> = HashSet::new();
    for i in 0..1000 {
        hs.insert(format!("k-{}", i * 3));
    }
    let mut buf = Vec::new();
    serialize_into(&mut buf, &hs, Compression::None).unwrap();
    let out_hs = stream_hashset_collect_from_reader::<_, String>(buf.as_slice()).unwrap();
    assert_eq!(out_hs, hs);
    let mut bs: BTreeSet<u32> = BTreeSet::new();
    for i in 0..4096 {
        bs.insert(i * 5);
    }
    let mut buf2 = Vec::new();
    serialize_into(&mut buf2, &bs, Compression::None).unwrap();
    let out_bs = stream_btreeset_collect_from_reader::<_, u32>(buf2.as_slice()).unwrap();
    assert_eq!(out_bs, bs);
}
#[test]
fn stream_maps_collect() {
    let hm: HashMap<_, _> = (0..512u32)
        .map(|i| (format!("k-{}", i * 7), i * i + 1))
        .collect();
    for frame in stream_frames(&hm) {
        let out =
            norito::stream_hashmap_collect_from_reader::<_, String, u32>(frame.as_slice()).unwrap();
        assert_eq!(hm, out);
    }
    let bm: BTreeMap<_, _> = (0..1024u64)
        .map(|i| (i * 3 + 1, format!("v-{}", i * 11)))
        .collect();
    for frame in stream_frames(&bm) {
        let out = norito::stream_btreemap_collect_from_reader::<_, u64, String>(frame.as_slice())
            .unwrap();
        assert_eq!(bm, out);
    }
}
#[test]
fn stream_vec_canonical_header_small_payload() {
    let payload: Vec<Vec<u8>> = (0..64)
        .map(|i| vec![i as u8; (i as usize % 8) + 5])
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &payload, Compression::None).unwrap();
    let flags = buf[Header::SIZE - 1];
    assert_eq!(
        flags,
        norito::core::default_encode_flags(),
        "stream header advertises unexpected flags: {flags:#x}"
    );
    let streamed: Vec<Vec<u8>> = stream_vec_collect_from_reader(buf.as_slice()).unwrap();
    assert_eq!(streamed, payload);
}
#[test]
fn stream_vec_canonical_header_large_payload() {
    let payload: Vec<Vec<u8>> = (0..16)
        .map(|i| vec![i as u8; 8192 + (i as usize)])
        .collect();
    let mut buf = Vec::new();
    serialize_into(&mut buf, &payload, Compression::None).unwrap();
    let flags = buf[Header::SIZE - 1];
    assert_eq!(
        flags,
        norito::core::default_encode_flags(),
        "stream header advertises unexpected flags: {flags:#x}"
    );
    let streamed: Vec<Vec<u8>> = stream_vec_collect_from_reader(buf.as_slice()).unwrap();
    assert_eq!(streamed, payload);
}
