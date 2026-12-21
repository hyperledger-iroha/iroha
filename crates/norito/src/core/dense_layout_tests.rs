//! The dense layout (`norito.md`, "Dense layout (header minor 1)").
//!
//! Golden bytes pin every dense rule next to the current compact bytes of the
//! same value. Round trips, cross-layout equivalence and rejections cover the
//! frame and bare entry points. The single-pass comparison paths run under the
//! dense layout in `compare_tests`.

use std::collections::BTreeMap;

use super::*;
use crate::{NoritoDeserialize, NoritoSerialize, codec};

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.dense.Leaf")]
struct Leaf {
    id: u32,
    name: String,
    key: [u8; 4],
    digest: Option<[u8; 4]>,
    blob: Vec<u8>,
    keys: Vec<[u8; 2]>,
}

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.dense.Choice")]
enum Choice {
    Unit,
    One(Leaf),
    #[codec(index = 300)]
    Far {
        value: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, crate::NoritoSchema)]
#[norito(decode_from_slice)]
#[norito_schema(name = "norito.test.core.dense.Record")]
struct Record {
    choices: Vec<Choice>,
    map: BTreeMap<String, u16>,
    wide: u128,
    nested: Option<Box<Leaf>>,
    tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.dense.KeyField")]
struct KeyField {
    key: [u8; 4],
}

fn leaf(seed: u8, blob_len: usize) -> Leaf {
    Leaf {
        id: u32::from(seed) * 1000,
        name: format!("leaf-{seed}"),
        key: [seed; 4],
        digest: seed.is_multiple_of(2).then_some([seed ^ 0x5a; 4]),
        blob: (0..blob_len).map(|index| (index as u8) ^ seed).collect(),
        keys: (0..seed % 4).map(|index| [index, seed]).collect(),
    }
}

/// Values with empty containers, every enum shape (including a tag above 127),
/// maps, boxes, byte vectors of every count width, element-framed arrays and a
/// 16-aligned field.
fn records() -> Vec<Record> {
    vec![
        Record {
            choices: Vec::new(),
            map: BTreeMap::new(),
            wide: 0,
            nested: None,
            tags: Vec::new(),
        },
        Record {
            choices: vec![
                Choice::Unit,
                Choice::One(leaf(1, 3)),
                Choice::Far { value: u64::MAX },
                Choice::One(leaf(2, 0)),
            ],
            map: [("a".to_owned(), 1), ("bb".to_owned(), 2)].into(),
            wide: u128::MAX,
            nested: Some(Box::new(leaf(4, 200))),
            tags: vec!["x".to_owned(), String::new()],
        },
        Record {
            choices: (0..130).map(|index| Choice::Far { value: index }).collect(),
            map: [("k".repeat(130), 7)].into(),
            wide: 1 << 100,
            nested: Some(Box::new(leaf(6, 70_000))),
            tags: (0..129).map(|index| index.to_string()).collect(),
        },
    ]
}

fn dense<T: SerializePayload>(value: &T) -> Vec<u8> {
    codec::encode_bare_with_layout(value, WireLayout::Dense).expect("dense bare encoding")
}

fn compact<T: SerializePayload>(value: &T) -> Vec<u8> {
    codec::encode_bare_with_layout(value, WireLayout::Compact).expect("compact bare encoding")
}

#[test]
fn storage_records_restore_the_callers_layout_and_read_independently() {
    for value in records() {
        let plain = crate::encode_canonical_with_layout(&value, WireLayout::Dense).unwrap();
        let bytes = {
            let _outer = DecodeFlagsGuard::enter(WireLayout::Fixed.code());
            let bytes = crate::to_storage_bytes(&value).unwrap();
            assert_eq!(
                current_decode_flags_effective(),
                Some(WireLayout::Fixed.code())
            );
            bytes
        };
        assert_eq!(
            Header::read(bytes.as_slice()).unwrap().layout(),
            WireLayout::Dense
        );
        assert!(bytes.len() <= plain.len());
        // The largest fixture expands well beyond the default allocation budget
        // for its compressed length. Use a finite budget from the known value.
        let limits = crate::canonical_decode_limits(plain.len());
        assert_eq!(
            crate::decode_from_bytes_with_limits::<Record>(&bytes, limits).unwrap(),
            value
        );
        if Header::read(bytes.as_slice()).unwrap().compression == Compression::None {
            assert_eq!(bytes, plain);
        }
    }
}

#[test]
fn storage_keeps_plain_tiny_and_incompressible_records() {
    use rand::{RngExt, SeedableRng, rngs::StdRng};
    let mut random = vec![0_u8; 1024];
    StdRng::seed_from_u64(17).fill(&mut random[..]);
    for value in [Vec::new(), vec![7; 30], random] {
        let bytes = crate::to_storage_bytes(&value).unwrap();
        assert_eq!(
            bytes,
            crate::encode_canonical_with_layout(&value, WireLayout::Dense).unwrap()
        );
    }
}

#[cfg(feature = "compression")]
#[test]
fn storage_point_reads_preserve_the_frame_allocation_budget() {
    let value = vec![0_u8; 256 * 1024];
    let frame = crate::to_storage_bytes(&value).unwrap();
    assert!(matches!(
        crate::decode_from_bytes::<Vec<u8>>(&frame),
        Err(Error::TotalAllocationExceeded { .. })
    ));
    let limits = crate::canonical_decode_limits(value.len() + Header::SIZE);
    assert_eq!(
        crate::decode_from_bytes_with_limits::<Vec<u8>>(&frame, limits).unwrap(),
        value
    );
}

#[cfg(feature = "compression")]
#[test]
fn storage_compresses_single_and_multiple_zstd_blocks() {
    use rand::{RngExt, SeedableRng, rngs::StdRng};
    let block = zstd::zstd_safe::BLOCKSIZE_MAX as usize;
    // The three-byte dense count is part of the payload size.
    for length in [block - 4, block - 3, block - 2] {
        let mut value = vec![0_u8; length];
        StdRng::seed_from_u64(23).fill(&mut value[..length / 2]);
        let bytes = crate::to_storage_bytes(&value).unwrap();
        let header = Header::read(bytes.as_slice()).unwrap();
        assert_eq!(header.compression, Compression::Zstd);
        assert_eq!(header.length as usize, length + 3);
        let body = &bytes[Header::SIZE..];
        assert_eq!(
            zstd::zstd_safe::find_frame_compressed_size(body).unwrap(),
            body.len()
        );
        assert_eq!(crate::decode_from_bytes::<Vec<u8>>(&bytes).unwrap(), value);
    }
}

#[test]
fn byte_vectors_carry_a_varint_count_and_raw_bytes() {
    let value = vec![1_u8, 2, 3];
    assert_eq!(dense(&value), [3, 1, 2, 3]);
    assert_eq!(compact(&value), [3, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3]);
    let long = vec![0xee_u8; 300];
    let encoded = dense(&long);
    assert_eq!(encoded[..2], [0xac, 0x02]);
    assert_eq!(encoded.len(), 302);
    assert!(encoded[2..].iter().all(|&byte| byte == 0xee));
}

#[test]
fn fixed_byte_arrays_are_raw_wherever_they_appear() {
    assert_eq!(dense(&[1_u8, 2, 3, 4]), [1, 2, 3, 4]);
    assert_eq!(compact(&[1_u8, 2, 3, 4]), [1, 1, 1, 2, 1, 3, 1, 4]);
    let some = Some([9_u8; 4]);
    assert_eq!(dense(&some), [1, 4, 9, 9, 9, 9]);
    assert_eq!(compact(&some), [1, 8, 1, 9, 1, 9, 1, 9, 1, 9]);
    let keys = vec![[7_u8; 2], [8_u8; 2]];
    assert_eq!(dense(&keys), [2, 2, 7, 7, 2, 8, 8]);
    assert_eq!(
        compact(&keys),
        [2, 0, 0, 0, 0, 0, 0, 0, 4, 1, 7, 1, 7, 4, 1, 8, 1, 8]
    );
    // A record field keeps its own field prefix in both layouts.
    let field = KeyField { key: [1, 2, 3, 4] };
    assert_eq!(dense(&field), [4, 1, 2, 3, 4]);
    assert_eq!(compact(&field), [4, 1, 2, 3, 4]);
}

#[test]
fn sequence_and_map_counts_are_varints() {
    let tags = vec!["ab".to_owned()];
    assert_eq!(dense(&tags), [1, 3, 2, b'a', b'b']);
    assert_eq!(compact(&tags), [1, 0, 0, 0, 0, 0, 0, 0, 3, 2, b'a', b'b']);
    let map: BTreeMap<String, u16> = [("k".to_owned(), 5)].into();
    assert_eq!(dense(&map), [1, 2, 1, b'k', 2, 5, 0]);
    assert_eq!(compact(&map), [1, 0, 0, 0, 0, 0, 0, 0, 2, 1, b'k', 2, 5, 0]);
    let empty: Vec<String> = Vec::new();
    assert_eq!(dense(&empty), [0]);
}

#[test]
fn enum_tags_are_varints_of_the_discriminant() {
    assert_eq!(dense(&Choice::Unit), [0]);
    assert_eq!(compact(&Choice::Unit), [0, 0, 0, 0]);
    let far = Choice::Far { value: 1 };
    assert_eq!(dense(&far), [0xac, 0x02, 8, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(compact(&far), [0x2c, 0x01, 0, 0, 8, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(dense(&Some(true)), [1, 1, 1]);
    let result: Result<u8, u8> = Err(7);
    assert_eq!(dense(&result), [1, 1, 7]);
}

#[test]
fn archived_enum_tags_share_bounds_and_track_only_valid_bytes() {
    for (layout, bytes, used) in [
        (DENSE_LAYOUT_CODE, &[0xff, 0xac, 2, 0xee][..], 2),
        (
            header_flags::COMPACT_LEN,
            &[0xff, 0x2c, 1, 0, 0, 0xee][..],
            4,
        ),
    ] {
        let marker = Archived::<Choice>::start_of(&bytes[1..]);
        let untyped = Archived::<[u8]>::start_of(&bytes[1..]);
        with_payload_ctx_flags(bytes, layout, || {
            assert_eq!(payload_slice(untyped).unwrap(), &bytes[1..]);
            assert_eq!(payload_ctx_max_access(), Some(0));
            assert_eq!(read_enum_tag(marker).unwrap(), (300, used));
            assert_eq!(read_enum_tag(untyped).unwrap(), (300, used));
            assert_eq!(payload_ctx_max_access(), Some(1 + used));
            assert_eq!(payload_range(marker, used + 1).unwrap(), &bytes[1..]);
            assert_eq!(payload_ctx_max_access(), Some(bytes.len()));
        });
        with_payload_ctx_flags(&bytes[..used], layout, || {
            assert!(matches!(read_enum_tag(marker), Err(Error::LengthMismatch)));
            assert_eq!(payload_ctx_max_access(), Some(0));
        });
        assert!(matches!(
            read_enum_tag(marker),
            Err(Error::MissingPayloadContext)
        ));
    }
    // A redundant terminator or a tag above u32::MAX consumes no bytes.
    for bytes in [&[0x80, 0][..], &[0x80, 0x80, 0x80, 0x80, 0x10][..]] {
        with_payload_ctx_flags(bytes, DENSE_LAYOUT_CODE, || {
            assert!(read_enum_tag(Archived::<Choice>::start_of(bytes)).is_err());
            assert_eq!(payload_ctx_max_access(), Some(0));
        });
    }
}

#[test]
fn dense_frames_declare_minor_one_with_no_flags_and_no_padding() {
    let record = records().swap_remove(1);
    let frame = crate::encode_canonical_with_layout(&record, WireLayout::Dense).unwrap();
    let payload = dense(&record);
    assert_eq!(frame[..4], MAGIC);
    assert_eq!(frame[4], VERSION_MAJOR);
    assert_eq!(frame[5], VERSION_MINOR_DENSE);
    assert_eq!(frame[Header::SIZE - 1], 0);
    assert_eq!(frame.len(), Header::SIZE + payload.len());
    assert_eq!(frame[Header::SIZE..], payload[..]);
    let header = Header::read(&frame[..]).unwrap();
    assert_eq!(header.layout(), WireLayout::Dense);
    assert_eq!(
        crate::canonical_frame_len_with_layout(&record, WireLayout::Dense).unwrap(),
        frame.len()
    );

    // The current layout pads a 16-aligned record and keeps minor 0.
    let current = crate::encode_canonical(&record).unwrap();
    assert_eq!(current[5], VERSION_MINOR);
    assert_eq!(current[Header::SIZE - 1], header_flags::COMPACT_LEN);
    let padding = payload_alignment_padding_for::<Record>();
    assert_eq!(
        current.len(),
        Header::SIZE + padding + compact(&record).len()
    );
    assert_eq!(
        crate::encode_canonical_with_layout(&record, WireLayout::Compact).unwrap(),
        current
    );
}

#[test]
fn every_value_round_trips_in_both_layouts_and_dense_is_never_larger() {
    for record in records() {
        let frame = crate::encode_canonical_with_layout(&record, WireLayout::Dense).unwrap();
        let decoded: Record = crate::decode_canonical_with_layout(&frame, WireLayout::Dense)
            .expect("dense canonical decode");
        assert_eq!(decoded, record);
        let viewed: Record = decode_from_bytes(&frame).expect("dense frame through a view");
        assert_eq!(viewed, record);
        let bare = dense(&record);
        let decoded: Record =
            codec::decode_bare_with_layout(&bare, WireLayout::Dense).expect("dense bare decode");
        assert_eq!(decoded, record);
        let current = crate::encode_canonical(&record).unwrap();
        let decoded: Record = crate::decode_canonical(&current).unwrap();
        assert_eq!(decoded, record);
        assert!(frame.len() <= current.len());
        assert_eq!(
            encoded_payload_len_in(&record, WireLayout::Dense),
            bare.len()
        );
        codec::verify_exact_payload_with_layout(&record, &bare, WireLayout::Dense).unwrap();
        crate::verify_exact_canonical_frame_with_layout(&record, &frame, WireLayout::Dense)
            .unwrap();
    }
}

#[test]
fn element_framed_arrays_shrink_by_half() {
    // Keys and digests travel as fixed arrays; the current layout frames
    // every byte. `Vec<u8>` was already raw, so only its count shrinks.
    let keys: Vec<[u8; 32]> = (0..8).map(|index| [index; 32]).collect();
    assert_eq!(compact(&keys).len(), 8 + 8 * (1 + 64));
    assert_eq!(dense(&keys).len(), 1 + 8 * (1 + 32));
    let blob = vec![0_u8; 200];
    assert_eq!(compact(&blob).len(), 8 + 200);
    assert_eq!(dense(&blob).len(), 2 + 200);
}

fn encoded_payload_len_in(value: &dyn SerializePayload, layout: WireLayout) -> usize {
    let _layout = WireLayoutGuard::enter(layout);
    encoded_payload_len(value).expect("counted dense payload")
}

#[test]
fn a_frame_never_decodes_as_the_other_layout() {
    let record = records().swap_remove(1);
    let dense_frame = crate::encode_canonical_with_layout(&record, WireLayout::Dense).unwrap();
    let current = crate::encode_canonical(&record).unwrap();
    assert!(crate::decode_canonical::<Record>(&dense_frame).is_err());
    assert!(matches!(
        crate::decode_canonical_with_layout::<Record>(&current, WireLayout::Dense),
        Err(Error::NonCanonicalEncoding)
    ));
    assert!(crate::verify_exact_canonical_frame(&record, &dense_frame).is_err());
    assert!(
        crate::verify_exact_canonical_frame_with_layout(&record, &current, WireLayout::Dense)
            .is_err()
    );
}

#[test]
fn dense_headers_reject_flags_unknown_minors_and_padding() {
    let record = records().swap_remove(1);
    let frame = crate::encode_canonical_with_layout(&record, WireLayout::Dense).unwrap();

    let mut flagged = frame.clone();
    flagged[Header::SIZE - 1] = header_flags::COMPACT_LEN;
    assert!(matches!(
        Header::read(&flagged[..]),
        Err(Error::UnsupportedFeature("layout flag"))
    ));
    assert!(decode_from_bytes::<Record>(&flagged).is_err());

    let mut future = frame.clone();
    future[5] = VERSION_MINOR_DENSE + 1;
    assert!(matches!(
        Header::read(&future[..]),
        Err(Error::UnsupportedMinorVersion { .. })
    ));

    let mut padded = frame[..Header::SIZE].to_vec();
    padded.extend_from_slice(&[0; 8]);
    padded.extend_from_slice(&frame[Header::SIZE..]);
    assert!(from_bytes_view(&padded).is_err());
    assert!(decode_from_bytes::<Record>(&padded).is_err());
    assert!(crate::decode_canonical_with_layout::<Record>(&padded, WireLayout::Dense).is_err());

    assert_eq!(
        WireLayout::from_header(VERSION_MINOR_DENSE, 0).unwrap(),
        WireLayout::Dense
    );
    assert!(WireLayout::from_header(VERSION_MINOR_DENSE, 0x80).is_err());
    assert!(WireLayout::from_header(VERSION_MINOR, 0x80).is_err());
}

#[test]
fn dense_counts_tags_and_arrays_reject_noncanonical_and_short_input() {
    let bare = |bytes: &[u8]| codec::decode_bare_with_layout::<Vec<u8>>(bytes, WireLayout::Dense);
    assert_eq!(bare(&[3, 1, 2, 3]).unwrap(), [1, 2, 3]);
    // Overlong count, truncated body, trailing byte.
    assert!(bare(&[0x83, 0x00, 1, 2, 3]).is_err());
    assert!(bare(&[3, 1, 2]).is_err());
    assert!(bare(&[3, 1, 2, 3, 0]).is_err());

    let choice = |bytes: &[u8]| codec::decode_bare_with_layout::<Choice>(bytes, WireLayout::Dense);
    assert_eq!(choice(&[0]).unwrap(), Choice::Unit);
    // Overlong tag, unknown tag, tag beyond `u32`, compact-layout tag width.
    assert!(choice(&[0x80, 0x00]).is_err());
    assert!(choice(&[2]).is_err());
    assert!(choice(&[0x80, 0x80, 0x80, 0x80, 0x10]).is_err());
    assert!(choice(&[0, 0, 0, 0]).is_err());

    let array = |bytes: &[u8]| codec::decode_bare_with_layout::<[u8; 4]>(bytes, WireLayout::Dense);
    assert_eq!(array(&[1, 2, 3, 4]).unwrap(), [1, 2, 3, 4]);
    assert!(array(&[1, 2, 3]).is_err());
    assert!(array(&[1, 1, 1, 2, 1, 3, 1, 4]).is_err());
}

#[test]
fn layout_codes_round_trip_and_guards_restore_the_previous_selection() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        assert_eq!(WireLayout::from_code(layout.code()), layout);
        validate_layout_code(layout.code()).unwrap();
    }
    assert!(validate_layout_code(DENSE_LAYOUT_BIT).is_err());
    assert_eq!(effective_layout(), WireLayout::Compact);
    {
        let _dense = WireLayoutGuard::enter(WireLayout::Dense);
        assert!(dense_layout_active());
        {
            let _fixed = WireLayoutGuard::enter(WireLayout::Fixed);
            assert_eq!(effective_layout(), WireLayout::Fixed);
        }
        assert_eq!(effective_layout(), WireLayout::Dense);
    }
    assert!(!dense_layout_active());
}

#[test]
fn explicit_layout_readers_refuse_a_disagreeing_context() {
    let strings = vec!["a".to_owned(), "bc".to_owned()];
    let dense_bytes = dense(&strings);
    let compact_bytes = compact(&strings);
    {
        let _dense = WireLayoutGuard::enter(WireLayout::Dense);
        let plan = plan_binary_sequence(&dense_bytes, DENSE_LAYOUT_CODE).unwrap();
        assert_eq!(plan.used, dense_bytes.len());
        assert_eq!(plan.spans.len(), 2);
        // A compact code under a dense context would read a varint count
        // followed by compact element prefixes of another layout.
        assert!(matches!(
            plan_binary_sequence(&dense_bytes, header_flags::COMPACT_LEN),
            Err(Error::DecodeFlagsMismatch { .. })
        ));
    }
    let plan = plan_binary_sequence(&compact_bytes, header_flags::COMPACT_LEN).unwrap();
    assert_eq!(plan.used, compact_bytes.len());
    assert!(matches!(
        plan_binary_sequence(&compact_bytes, DENSE_LAYOUT_CODE),
        Err(Error::DecodeFlagsMismatch { .. })
    ));
}

#[test]
fn only_the_exact_dense_code_selects_the_dense_layout() {
    for byte in 0..=u8::MAX {
        let expected = if byte == DENSE_LAYOUT_CODE {
            WireLayout::Dense
        } else if byte & header_flags::COMPACT_LEN != 0 {
            WireLayout::Compact
        } else {
            WireLayout::Fixed
        };
        assert_eq!(WireLayout::from_code(byte), expected, "code {byte:#04x}");
        let _guard = DecodeFlagsGuard::enter(byte);
        assert_eq!(effective_layout(), expected, "guard {byte:#04x}");
    }
    // A reserved flag byte cannot frame a payload as dense.
    let payload = dense(&vec![1_u8, 2, 3]);
    for byte in [DENSE_LAYOUT_BIT, 0x81, 0x83, 0xff] {
        assert!(frame_bare_with_header_flags::<Vec<u8>>(&payload, byte).is_err());
    }
    let framed = frame_bare_with_header_flags::<Vec<u8>>(&payload, DENSE_LAYOUT_CODE).unwrap();
    assert_eq!(framed[5], VERSION_MINOR_DENSE);
    assert_eq!(decode_from_bytes::<Vec<u8>>(&framed).unwrap(), [1, 2, 3]);
}

#[test]
fn dense_size_hints_equal_the_bytes_written() {
    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    let far = Choice::Far { value: 1 };
    assert_eq!(far.encoded_len_exact(), Some(dense(&far).len()));
    assert_eq!(far.encoded_len_hint(), Some(dense(&far).len()));
    assert_eq!(Choice::Unit.encoded_len_exact(), Some(1));
    let one = Choice::One(leaf(3, 5));
    if let Some(exact) = one.encoded_len_exact() {
        assert_eq!(exact, dense(&one).len());
    }
    let array = [5_u8; 32];
    assert_eq!(array.encoded_len_exact(), Some(32));
    let keys = vec![[1_u8; 2]; 3];
    assert_eq!(keys.encoded_len_exact(), Some(dense(&keys).len()));
}

#[test]
fn dense_byte_element_sequences_decode_their_raw_bytes() {
    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    let mut encoded = Vec::new();
    write_element_sequence::<u8, _>(&mut Encoder::for_buffer(&mut encoded), [1_u8, 2, 3]).unwrap();
    assert_eq!(encoded, [3, 1, 2, 3]);
    let (decoded, used) = decode_element_sequence_from_slice_serial::<u8>(&encoded).unwrap();
    assert_eq!((decoded, used), (vec![1, 2, 3], 4));
    let mut destination = [0_u8; 4];
    assert_eq!(
        decode_byte_element_sequence_into(&encoded, &mut destination).unwrap(),
        (3, 4)
    );
    assert_eq!(destination[..3], [1, 2, 3]);
    assert!(decode_element_sequence_from_slice_serial::<u8>(&[3, 1, 2]).is_err());
}

fn archived_collection<C: for<'a> DeserializePayload<'a>>(bytes: &[u8]) -> Result<C, Error> {
    with_payload_ctx(bytes, || C::try_deserialize(Archived::start_of(bytes)))
}

#[track_caller]
fn check_byte_collection<C>(items: &[u8], wire: &[u8])
where
    C: FromIterator<u8>
        + SerializePayload
        + for<'a> DeserializePayload<'a>
        + for<'a> DecodeFromSlice<'a>,
{
    // Canonical bytes also compare heaps and hash sets independently of their iteration order.
    let encode = |value: &C| {
        let mut bytes = Vec::new();
        serialize_to_buffer(value, &mut bytes).unwrap();
        bytes
    };
    let value = C::from_iter(items.iter().copied());
    assert_eq!(encode(&value), wire);
    assert_eq!(value.encoded_len_hint(), Some(wire.len()));
    assert_eq!(value.encoded_len_exact(), Some(wire.len()));

    // Each path has exactly one sequence's worth of elements available.
    let limits = DecodeLimits::new(items.len(), usize::MAX, items.len(), usize::MAX, 8);
    let archived = with_decode_limits(limits, || archived_collection::<C>(wire)).unwrap();
    assert_eq!(encode(&archived), wire);

    let mut followed = wire.to_vec();
    followed.push(0xff);
    let (decoded, used) = with_decode_limits(limits, || C::decode_from_slice(&followed)).unwrap();
    assert_eq!(used, wire.len());
    assert_eq!(encode(&decoded), wire);

    let short = &wire[..wire.len() - 1];
    assert!(archived_collection::<C>(short).is_err());
    assert!(C::decode_from_slice(short).is_err());
}

fn check_byte_collections(items: &[u8], wire: &[u8]) {
    check_byte_collection::<VecDeque<u8>>(items, wire);
    check_byte_collection::<LinkedList<u8>>(items, wire);
    check_byte_collection::<BTreeSet<u8>>(items, wire);
    check_byte_collection::<HashSet<u8>>(items, wire);
    check_byte_collection::<BinaryHeap<u8>>(items, wire);
}

#[test]
fn dense_byte_collections_use_varint_counts_and_raw_bytes() {
    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    check_byte_collections(&[], &[0]);
    for (count, mut wire) in [(127_u8, vec![127]), (128, vec![0x80, 1])] {
        let items: Vec<_> = (0..count).collect();
        wire.extend_from_slice(&items);
        check_byte_collections(&items, &wire);
    }
    check_byte_collection::<VecDeque<u8>>(&[9, 1, 9], &[3, 9, 1, 9]);
    check_byte_collection::<LinkedList<u8>>(&[9, 1, 9], &[3, 9, 1, 9]);
    check_byte_collection::<BinaryHeap<u8>>(&[9, 1, 9], &[3, 1, 9, 9]);
}

#[test]
fn dense_byte_sets_reject_duplicate_elements() {
    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    let duplicate = &[3, 1, 9, 9];
    assert!(BTreeSet::<u8>::decode_from_slice(duplicate).is_err());
    assert!(HashSet::<u8>::decode_from_slice(duplicate).is_err());
    assert!(archived_collection::<BTreeSet<u8>>(duplicate).is_err());
    assert!(archived_collection::<HashSet<u8>>(duplicate).is_err());
}

#[test]
fn dense_heap_rejects_individual_byte_prefixes_at_the_frame_boundary() {
    // The slice reader owns only the count and the next three bytes.
    // A complete frame must reject the remaining bytes.
    let payload = [3, 1, 1, 1, 9, 1, 9];
    let frame =
        frame_bare_with_header_flags::<BinaryHeap<u8>>(&payload, DENSE_LAYOUT_CODE).unwrap();
    assert!(matches!(
        decode_from_bytes::<BinaryHeap<u8>>(&frame),
        Err(Error::LengthMismatch)
    ));
}

#[test]
fn dense_bools_keep_their_element_prefixes() {
    let _dense = WireLayoutGuard::enter(WireLayout::Dense);
    let values = VecDeque::from([false, true]);
    let mut wire = Vec::new();
    serialize_to_buffer(&values, &mut wire).unwrap();
    assert_eq!(wire, [2, 1, 0, 1, 1]);
    assert_eq!(values.encoded_len_exact(), Some(wire.len()));
    assert_eq!(
        archived_collection::<VecDeque<bool>>(&wire).unwrap(),
        values
    );
}

#[test]
fn minor_zero_byte_collections_keep_individual_element_lengths() {
    let items = [0, 1, 255];
    for (layout, prefix) in [
        (WireLayout::Compact, &[1][..]),
        (WireLayout::Fixed, &1_u64.to_le_bytes()[..]),
    ] {
        let _guard = WireLayoutGuard::enter(layout);
        let mut wire = (items.len() as u64).to_le_bytes().to_vec();
        for byte in items {
            wire.extend_from_slice(prefix);
            wire.push(byte);
        }
        check_byte_collections(&items, &wire);
    }
}

#[test]
fn public_padding_helper_follows_the_layout() {
    assert_eq!(payload_padding_for_layout::<Record>(WireLayout::Dense), 0);
    assert_eq!(
        payload_padding_for_layout::<Record>(WireLayout::Compact),
        payload_alignment_padding_for::<Record>()
    );
}
