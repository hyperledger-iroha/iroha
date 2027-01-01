//! Focused tests for the Norito core codec.
use super::*;
use crate::{
    DeserializePayload, NoritoDeserialize, NoritoSerialize, SerializePayload, codec,
    codec::{encode_adaptive, encode_with_header_flags},
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn schema_directed_depth_scope_preserves_original_refusal_and_restores_depth() {
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 1);
    with_decode_limits_scope(limits, || {
        let refused = classify_decode_attempt(|| {
            with_decode_depth_scope(|| with_decode_depth_scope(|| Ok(())))
        })
        .unwrap_err();
        assert_eq!(refused.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(
            refused.error().decode_resource_error(),
            Some(DecodeResourceError::NestingDepthExceeded {
                depth: 2,
                limit: 1,
                context: "decode budget",
            })
        );
        assert!(with_decode_depth_scope(|| Ok(())).is_ok());
        assert!(with_decode_depth_scope::<()>(|| Err(Error::LengthMismatch)).is_err());
        assert!(with_decode_depth_scope(|| Ok(())).is_ok());
    });
    assert!(with_decode_depth_scope(|| with_decode_depth_scope(|| Ok(()))).is_ok());
}

#[test]
fn active_decode_depth_requires_exact_narrower_surviving_caller() {
    let bytes = crate::to_bytes(&vec![vec![7_u64]]).unwrap();
    let narrow = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0);
    let wide = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    with_decode_limits_scope(narrow, || {
        let error = crate::decode_from_bytes::<Vec<Vec<u64>>>(&bytes).unwrap_err();
        assert!(decode_error_matches_active_limits(&error));
        assert!(matches!(
            error,
            Error::NestingDepthExceeded {
                depth: 1,
                limit: 0,
                context: "decode budget"
            }
        ));
    });
    with_decode_limits_scope(wide, || {
        let error =
            with_decode_limits_scope(narrow, || crate::decode_from_bytes::<Vec<Vec<u64>>>(&bytes))
                .unwrap_err();
        assert!(!decode_error_matches_active_limits(&error));
        // Exercise the real private codec guard at its canonical ceiling, without fabricating an error.
        let error = with_decode_limits_scope(crate::canonical_decode_limits(bytes.len()), || {
            let mut guards = Vec::new();
            for _ in 0..MAX_VALUE_NESTING_DEPTH {
                guards.push(DecodeDepthGuard::enter()?);
            }
            DecodeDepthGuard::enter().map(|_guard| ())
        })
        .unwrap_err();
        assert!(matches!(error, Error::NestingDepthExceeded {
            depth, limit: MAX_VALUE_NESTING_DEPTH, context: "decode budget"
        } if depth == MAX_VALUE_NESTING_DEPTH + 1));
        assert!(!decode_error_matches_active_limits(&error));
    });
    assert_eq!(
        crate::decode_from_bytes::<Vec<Vec<u64>>>(&bytes).unwrap(),
        vec![vec![7_u64]]
    );
}

#[test]
fn decode_resource_error_preserves_every_variant_and_field() {
    let errors = [
        Error::ArchiveLengthExceeded {
            length: 101,
            limit: 100,
        },
        Error::SequenceLengthExceeded {
            length: 51,
            limit: 50,
        },
        Error::FieldLengthExceeded {
            length: 31,
            limit: 30,
        },
        Error::TotalElementsExceeded {
            attempted: 21,
            limit: 20,
        },
        Error::TotalAllocationExceeded {
            attempted: 11,
            limit: 10,
        },
        Error::AllocationFailed { bytes: 2048 },
        Error::NestingDepthExceeded {
            depth: 5,
            limit: 4,
            context: "resource fixture",
        },
    ];
    for error in errors {
        let resource = error.decode_resource_error().expect("typed refusal");
        let recovered = Error::from(resource);
        assert!(error.is_decode_resource_limit());
        assert_eq!(format!("{recovered:?}"), format!("{error:?}"));
        assert_eq!(resource.to_string(), error.to_string());
        assert_eq!(recovered.decode_resource_error(), Some(resource));
    }
    for error in [
        Error::NonCanonicalEncoding,
        Error::ChecksumMismatch,
        Error::Message("failed to allocate 2048 bytes while decoding".into()),
        Error::Io(std::io::ErrorKind::OutOfMemory.into()),
    ] {
        assert_eq!(error.decode_resource_error(), None);
        assert!(!error.is_decode_resource_limit());
    }
}

#[test]
fn encoder_sink_paths_produce_identical_bytes() {
    let value = 0xA1B2_C3D4_E5F6_0718_u64;
    let mut buffered = Vec::new();
    serialize_to_buffer(&value, &mut buffered).expect("serialize through buffer sink");
    let mut erased = Vec::new();
    serialize_to_writer(&value, &mut erased).expect("serialize through erased writer sink");
    let mut byte_sink = ByteSink::with_headroom(8, Header::SIZE);
    let mut encoder = Encoder::for_byte_sink(&mut byte_sink);
    value
        .serialize(&mut encoder)
        .expect("serialize after reserved header");
    assert_eq!(buffered, value.to_le_bytes());
    assert_eq!(erased, buffered);
    assert_eq!(byte_sink.payload(), buffered);
    assert_eq!(byte_sink.checksum(), crc64(&buffered));
    assert_eq!(&byte_sink.into_inner()[..Header::SIZE], &[0; Header::SIZE]);
}

#[test]
fn slices_and_streams_enforce_the_same_varint_boundaries() {
    for value in [0, 127, 128, (1 << 63) - 1, 1 << 63, u64::MAX] {
        let mut bytes = Vec::new();
        write_varint_len_to_vec(&mut bytes, value);
        let length = bytes.len();
        assert_eq!(length, varint_encoded_len(value));
        bytes.push(42);
        assert_eq!(decode_varint_from_slice(&bytes).unwrap(), (value, length));
        let mut reader = stream::DigestingReader::new(bytes.as_slice(), bytes.len(), crc64(&bytes));
        assert_eq!(reader.read_prefix(true).unwrap(), value);
        assert_eq!(reader.available(), 1);
    }
    for last in [0, 2, 0x7f, 0x80, 0xff] {
        let mut bytes = [0x80; 11];
        bytes[9] = last;
        assert!(matches!(
            decode_varint_from_slice(&bytes),
            Err(Error::LengthMismatch)
        ));
        let mut reader = stream::DigestingReader::new(bytes.as_slice(), bytes.len(), crc64(&bytes));
        assert!(matches!(
            reader.read_prefix(true),
            Err(Error::LengthMismatch)
        ));
        assert_eq!(reader.available(), 1);
    }
}
#[test]
fn stream_map_scratch_reuses_capacity_and_limits_growth_to_the_frame() {
    let bytes = [1, 7, 3, 1, 2, 3, 2, 4, 5, 4, 6, 7, 8, 9];
    let mut reader = stream::DigestingReader::new(&bytes[..], bytes.len(), crc64(&bytes));
    let mut scratch = Vec::new();
    // Ten logical field bytes and three backing allocations of 1, 3 and 4 bytes.
    // The last field has no successor, so it cannot use any spare capacity.
    let limits = DecodeLimits::new(0, 8, 0, 18, 0);
    let ((), usage) = with_decode_limits_measured(limits, || {
        for (field, capacity) in [
            (&bytes[1..2], 1),
            (&bytes[3..6], 3),
            (&bytes[7..9], 3),
            (&bytes[10..], 4),
        ] {
            reader
                .read_map_field(WireLayout::Dense.code(), &mut scratch)
                .unwrap();
            assert_eq!(scratch, field);
            assert_eq!(scratch.capacity(), capacity);
        }
    });
    assert_eq!(usage.total_allocated_bytes(), 18);
    reader.verify().unwrap();
}

#[test]
fn stream_map_scratch_admits_and_reuses_bounded_spare_capacity() {
    let bytes = [3, 1, 2, 3, 4, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5];
    let flags = WireLayout::Dense.code();
    // A 3-byte buffer would double to 6, but the field limit is 5. The
    // 4-byte field must pay for all 5 bytes, and the last field can reuse them.
    for budget in [14, 20] {
        let mut reader = stream::DigestingReader::new(&bytes[..], bytes.len(), crc64(&bytes));
        let mut scratch = Vec::new();
        let limits = DecodeLimits::new(0, 5, 0, budget, 0);
        let (result, usage) = with_decode_limits_measured(limits, || {
            reader.read_map_field(flags, &mut scratch)?;
            assert_eq!(scratch.capacity(), 3);
            reader.read_map_field(flags, &mut scratch)?;
            assert_eq!(scratch.capacity(), 5);
            assert_eq!(scratch, [1, 2, 3, 4]);
            reader.read_map_field(flags, &mut scratch)
        });
        if budget == 20 {
            result.unwrap();
            assert_eq!(usage.total_allocated_bytes(), 20);
            assert_eq!(scratch, [1, 2, 3, 4, 5]);
            reader.verify().unwrap();
        } else {
            assert!(matches!(
                result,
                Err(Error::TotalAllocationExceeded {
                    attempted: 15,
                    limit: 14
                })
            ));
            assert_eq!(reader.available(), 10);
            assert_eq!(scratch, [1, 2, 3]);
        }
    }
}

#[test]
fn encoder_erased_sink_propagates_write_errors() {
    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("intentional encoder failure"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = FailingWriter;
    let error = serialize_to_writer(&7_u8, &mut writer)
        .expect_err("the writer error must cross the encoder boundary");
    assert!(matches!(error, Error::Io(_)));
}
#[test]
fn fixed_array_decode_builds_in_place_without_heap_staging() {
    reset_decode_state();
    let value = [0x1234_u16, 0x5678_u16];
    let mut bytes = Vec::new();
    serialize_to_buffer(&value, &mut bytes).expect("serialize fixed array payload");
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let (decoded, usage) = with_decode_limits_measured(limits, || {
        <[u16; 2] as DecodeFromSlice>::decode_from_slice(&bytes)
    });
    assert_eq!(decoded.expect("fixed array decode").0, value);
    assert_eq!(usage.total_allocated_bytes(), 0);
    reset_decode_state();
}
#[test]
fn fixed_byte_array_decode_reports_prefix_used() {
    reset_decode_state();
    let value = [3_u8, 5, 8, 13];
    let mut encoded = Vec::new();
    serialize_to_buffer(&value, &mut encoded).expect("encode fixed byte array");
    let mut with_tail = encoded.clone();
    with_tail.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) = <[u8; 4] as DecodeFromSlice>::decode_from_slice(&with_tail)
        .expect("decode fixed byte-array prefix");
    assert_eq!(decoded, value);
    assert_eq!(used, encoded.len());
    assert!(matches!(
        decode_field_canonical::<[u8; 4]>(&with_tail),
        Err(Error::LengthMismatch)
    ));
    let decode_raw = |bytes: &[u8]| {
        let _context = PayloadCtxGuard::enter(bytes);
        let mut used = 0;
        let decoded = decode_context_byte_array::<4>(Archived::<()>::start_of(bytes), &mut used)?;
        finish_context_fields(Archived::<()>::start_of(bytes), used)?;
        Ok::<_, Error>((decoded, used))
    };
    assert_eq!(
        decode_raw(&value).expect("decode explicit raw fixed byte-array field"),
        (value, value.len())
    );
    assert!(matches!(
        decode_raw(&value[..3]),
        Err(Error::LengthMismatch)
    ));
    reset_decode_state();
}
#[test]
fn fixed_array_initializer_drops_completed_elements_after_an_error() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Debug)]
    struct DropProbe;
    impl Drop for DropProbe {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }
    DROPS.store(0, Ordering::Relaxed);
    let mut calls = 0;
    let error = try_decode_array::<DropProbe, 4>(|| {
        calls += 1;
        if calls == 3 {
            Err(Error::LengthMismatch)
        } else {
            Ok(DropProbe)
        }
    })
    .expect_err("third element must fail");
    assert!(matches!(error, Error::LengthMismatch));
    assert_eq!(DROPS.load(Ordering::Relaxed), 2);
}
#[test]
fn owned_pointer_decoders_charge_their_wrapper_allocations() {
    fn limits_below(bytes: usize) -> DecodeLimits {
        DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes - 1, usize::MAX)
    }
    reset_decode_state();
    // Use a one-byte payload so this regression isolates the owned wrapper allocation.
    let mut bytes = Vec::new();
    serialize_to_buffer(&Box::new(7_u8), &mut bytes).expect("serialize Box");
    let box_bytes = owned_box_allocation_bytes::<u8>();
    let error = with_decode_limits(limits_below(box_bytes), || {
        <Box<u8> as DecodeFromSlice>::decode_from_slice(&bytes).map(|_| ())
    })
    .expect_err("Box allocation must be charged");
    assert!(matches!(
        error,
        Error::TotalAllocationExceeded { attempted, limit }
            if attempted == box_bytes as u64 && limit == (box_bytes - 1) as u64
    ));
    bytes.clear();
    serialize_to_buffer(&Rc::new(7_u8), &mut bytes).expect("serialize Rc");
    let rc_bytes = owned_rc_allocation_bytes::<u8>().expect("Rc layout must fit");
    let error = with_decode_limits(limits_below(rc_bytes), || {
        <Rc<u8> as DecodeFromSlice>::decode_from_slice(&bytes).map(|_| ())
    })
    .expect_err("Rc allocation must be charged");
    assert!(
        matches!(
            error,
            Error::TotalAllocationExceeded { attempted, limit }
                if attempted == rc_bytes as u64 && limit == (rc_bytes - 1) as u64
        ),
        "unexpected Rc allocation error: {error:?}; wrapper bytes: {rc_bytes}"
    );
    bytes.clear();
    serialize_to_buffer(&Arc::new(7_u8), &mut bytes).expect("serialize Arc");
    let arc_bytes = owned_arc_allocation_bytes::<u8>().expect("Arc layout must fit");
    let error = with_decode_limits(limits_below(arc_bytes), || {
        <Arc<u8> as DecodeFromSlice>::decode_from_slice(&bytes).map(|_| ())
    })
    .expect_err("Arc allocation must be charged");
    assert!(matches!(
        error,
        Error::TotalAllocationExceeded { attempted, limit }
            if attempted == arc_bytes as u64 && limit == (arc_bytes - 1) as u64
    ));
    reset_decode_state();
}
#[test]
fn owned_value_decode_depth_guard_is_bounded_and_restores() {
    let guards = (0..MAX_VALUE_NESTING_DEPTH)
        .map(|_| OwnedValueDecodeDepthGuard::enter().expect("depth within codec limit"))
        .collect::<Vec<_>>();
    assert!(matches!(
        OwnedValueDecodeDepthGuard::enter(),
        Err(Error::NestingDepthExceeded {
            depth,
            limit: MAX_VALUE_NESTING_DEPTH,
            context: "owned Norito value",
        }) if depth == MAX_VALUE_NESTING_DEPTH + 1
    ));
    drop(guards);
    OwnedValueDecodeDepthGuard::enter().expect("failed guard must restore decode depth");
}
#[test]
fn crc64_matches_digest() {
    let data = b"123456789";
    let mut digest = Crc64Digest::new();
    digest.write(data);
    assert_eq!(crc64(data), digest.sum64());
    assert_eq!(crc64(data), 0x995d_c9bb_df19_39fa, "CRC-64/XZ check value");
}
#[cfg(feature = "compression")]
#[test]
fn payload_stream_reads_zstd_payload() {
    use std::io::{Cursor, Read};
    let payload = b"payload stream zstd check".to_vec();
    let compressed = zstd::encode_all(Cursor::new(payload.clone()), 0).expect("compress payload");
    let cursor = Cursor::new(compressed);
    let mut stream =
        stream::PayloadStream::new(cursor, Compression::Zstd, 0).expect("create zstd stream");
    let mut decoded = Vec::new();
    Read::read_to_end(&mut stream, &mut decoded).expect("read zstd payload");
    assert_eq!(decoded, payload);
}

#[test]
fn complete_payload_handles_short_reads_across_chunk_boundaries() {
    struct Fragmented<'a>(&'a [u8]);
    impl std::io::Read for Fragmented<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let count = buf.len().min(97);
            self.0.read(&mut buf[..count])
        }
    }

    let data: Vec<_> = (0_u32..32769).flat_map(u32::to_le_bytes).collect();
    let header = Header::new([0; 16], data.len() as u64, crc64(&data));
    assert_eq!(
        stream::read_payload(Fragmented(&data), &header, 0).unwrap(),
        data
    );
    assert!(matches!(
        stream::read_payload(Fragmented(&data[..data.len() - 1]), &header, 0),
        Err(Error::LengthMismatch)
    ));
}

#[cfg(feature = "compression")]
#[test]
fn compressed_slice_checks_multiple_chunks_before_refusing_the_archive_limit() {
    let data: Vec<_> = (0_u32..32769).flat_map(u32::to_le_bytes).collect();
    let len = data.len() as u64;
    let mut header = Header::new([0; 16], len, crc64(&data));
    header.compression = Compression::Zstd;
    for body in [
        zstd::bulk::compress(&data, 1).unwrap(),
        zstd::encode_all(&data[..], 1).unwrap(),
    ] {
        assert_eq!(
            stream::expand_slice(&body, &header, None, len).unwrap(),
            data
        );
        assert!(matches!(
            stream::expand_slice(&body, &header, None, len - 1),
            Err(Error::ConfiguredArchiveLimit(_))
        ));
        let mut corrupt = header;
        corrupt.checksum ^= 1;
        assert!(matches!(
            stream::expand_slice(&body, &corrupt, None, len - 1),
            Err(Error::ChecksumMismatch)
        ));
    }
}

#[test]
fn stream_scratch_initializes_new_storage_and_charges_only_replacements() {
    struct InspectReader;
    impl std::io::Read for InspectReader {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            // A safe Read implementation can inspect its destination before filling it.
            assert_eq!(bytes.as_ptr().align_offset(64), 0);
            if bytes.len() == 2 {
                assert_eq!(bytes, &[7, 7], "reuse the previous allocation");
            } else {
                assert!(bytes.iter().all(|&byte| byte == 0));
            }
            bytes.fill(7);
            Ok(bytes.len())
        }
    }
    let mut scratch = stream::AlignedScratch::default();
    let mut reader = stream::DigestingReader::new(InspectReader, 16, crc64(&[7; 16]));
    with_decode_limits_scope(DecodeLimits::new(8, 16, 8, 12, 4), || {
        for len in [0, 4, 2, 8] {
            let bytes = scratch
                .read_exact(&mut reader, len, 64)
                .expect("read element");
            assert_eq!(bytes, &[7; 8][..len]);
        }
        assert!(matches!(
            scratch.read_exact(&mut reader, 9, 64),
            Err(Error::TotalAllocationExceeded {
                attempted: 21,
                limit: 12
            })
        ));
        assert_eq!(scratch.read_exact(&mut reader, 2, 64).unwrap(), &[7, 7]);
    });
    reader.verify().expect("only successful reads count");
}
#[test]
fn decode_field_canonical_reports_scalar_consumed() {
    reset_decode_state();
    let mut buf = Vec::new();
    serialize_to_buffer(&0xDEADBEEFu32, &mut buf).unwrap();
    let (value, used) = decode_field_canonical::<u32>(&buf).expect("scalar decode");
    assert_eq!(value, 0xDEADBEEF);
    assert_eq!(used, buf.len());
}
#[test]
fn decode_field_canonical_rejects_trailing_bytes() {
    reset_decode_state();
    let mut bytes = Vec::new();
    serialize_to_buffer(&7_u32, &mut bytes).expect("encode scalar");
    bytes.push(0xFF);
    let error = decode_field_canonical::<u32>(&bytes)
        .expect_err("canonical field decode must consume the complete payload");
    assert!(matches!(error, Error::LengthMismatch));
}

#[test]
fn decode_field_canonical_honors_payload_context_flags() {
    reset_decode_state();
    let expected = CanonicalStruct {
        a: 0x0102_0304,
        b: vec![5, 8, 13],
        c: Some(vec![21, 34]),
    };
    let mut bytes = Vec::new();
    {
        let _flags = DecodeFlagsGuard::enter(0);
        serialize_to_buffer(&expected, &mut bytes).expect("encode fixed-width field frames");
    }
    let _context = PayloadCtxGuard::enter_with_flags(&bytes, 0);

    let (decoded, used) =
        decode_field_canonical::<CanonicalStruct>(&bytes).expect("decode advertised layout");

    assert_eq!(decoded, expected);
    assert_eq!(used, bytes.len());
    reset_decode_state();
}
#[test]
fn decode_field_prefix_allows_trailing_bytes_and_reports_consumption() {
    reset_decode_state();
    let expected = String::from("prefix value");
    let mut encoded = Vec::new();
    serialize_to_buffer(&expected, &mut encoded).expect("encode string");
    let encoded_len = encoded.len();
    encoded.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) = decode_field_prefix::<String>(&encoded).expect("decode string prefix");
    assert_eq!(decoded, expected);
    assert_eq!(used, encoded_len);
}
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[norito(decode_from_slice)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.tests.PrefixRecord")]
struct PrefixRecord {
    label: String,
    count: u32,
}
#[test]
fn decode_field_prefix_allows_trailing_bytes_after_a_struct() {
    reset_decode_state();
    let expected = PrefixRecord {
        label: "prefix record".to_owned(),
        count: 17,
    };
    let mut encoded = encode_adaptive(&expected);
    let encoded_len = encoded.len();
    encoded.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) =
        decode_field_prefix::<PrefixRecord>(&encoded).expect("decode struct prefix");
    assert_eq!(decoded, expected);
    assert_eq!(used, encoded_len);
    assert!(matches!(
        decode_field_canonical::<PrefixRecord>(&encoded),
        Err(Error::LengthMismatch)
    ));
}
#[test]
fn isolated_frame_decode_resets_and_restores_the_prefix_boundary() {
    reset_decode_state();
    let expected = PrefixRecord {
        label: "isolated record".repeat(32),
        count: 23,
    };
    let (mut payload, flags) = encode_with_header_flags(&expected);
    assert!(
        payload.len() >= archived_payload_size::<PrefixRecord>(),
        "test payload must exercise direct archived deserialization"
    );
    payload.push(0xAA);
    let frame = frame_bare_with_header_flags::<PrefixRecord>(&payload, flags)
        .expect("frame struct payload with a nonzero tail");
    let _prefix_boundary = FieldDecodeBoundaryGuard::enter(FieldDecodeBoundary::Prefix);
    assert!(matches!(
        decode_from_bytes::<PrefixRecord>(&frame),
        Err(Error::LengthMismatch)
    ));
    assert!(FIELD_DECODE_BOUNDARY.with(|slot| slot.get() == FieldDecodeBoundary::Prefix));
}
#[test]
fn slice_frame_decode_rejects_a_nonzero_logical_tail() {
    reset_decode_state();
    let expected = PrefixRecord {
        label: String::new(),
        count: 29,
    };
    let (mut payload, flags) = encode_with_header_flags(&expected);
    payload.push(0xAA);
    assert!(
        payload.len() < archived_payload_size::<PrefixRecord>(),
        "test payload must exercise slice-based deserialization"
    );
    let frame = frame_bare_with_header_flags::<PrefixRecord>(&payload, flags)
        .expect("frame short struct payload with a nonzero tail");
    assert!(matches!(
        decode_from_bytes::<PrefixRecord>(&frame),
        Err(Error::LengthMismatch)
    ));
}
static FIELD_SLOT_DROPS: AtomicUsize = AtomicUsize::new(0);
#[derive(Debug)]
struct DropAfterLengthMismatch;
impl Drop for DropAfterLengthMismatch {
    fn drop(&mut self) {
        FIELD_SLOT_DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

impl SerializePayload for DropAfterLengthMismatch {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_all(&[0])?;
        Ok(())
    }
}

impl<'de> DeserializePayload<'de> for DropAfterLengthMismatch {
    fn deserialize(_archived: &'de Archived<Self>) -> Self {
        Self
    }
}
#[test]
fn erased_field_slot_drops_value_after_consumption_error() {
    FIELD_SLOT_DROPS.store(0, Ordering::Relaxed);
    let error = decode_field_canonical::<DropAfterLengthMismatch>(&[0, 1])
        .expect_err("recomputed canonical length must reject trailing data");
    assert!(matches!(error, Error::LengthMismatch));
    assert_eq!(FIELD_SLOT_DROPS.load(Ordering::Relaxed), 1);
}
#[test]
fn erased_field_decoder_preserves_panic_type_name() {
    #[derive(Debug)]
    struct PanicDuringFieldDecode;

    impl SerializePayload for PanicDuringFieldDecode {
        fn serialize(&self, _encoder: &mut Encoder<'_>) -> Result<(), Error> {
            Ok(())
        }
    }

    impl<'de> DeserializePayload<'de> for PanicDuringFieldDecode {
        fn deserialize(_archived: &'de Archived<Self>) -> Self {
            panic!("intentional field decode panic")
        }
    }
    let error = decode_field_canonical::<PanicDuringFieldDecode>(&[0])
        .expect_err("field decode must suppress the panic");
    assert!(matches!(
        error,
        Error::DecodePanic { context }
            if context == core::any::type_name::<PanicDuringFieldDecode>()
    ));
}
/// Over-aligned probe used to prove borrowed decoding at misaligned addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C, align(64))]
struct OveralignedField([u8; 64]);

static OVERALIGNED_DECODED_ADDRESS: AtomicUsize = AtomicUsize::new(0);

impl SerializePayload for OveralignedField {
    fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
        encoder.write_all(&self.0)?;
        Ok(())
    }
}

impl<'de> DeserializePayload<'de> for OveralignedField {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("overaligned test field payload")
    }
    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, Error> {
        OVERALIGNED_DECODED_ADDRESS.store(
            archived as *const Archived<Self> as usize,
            Ordering::Relaxed,
        );
        let bytes = payload_range(archived, 64)?;
        let mut field = [0_u8; 64];
        field.copy_from_slice(bytes);
        Ok(Self(field))
    }
}

impl<'a> DecodeFromSlice<'a> for OveralignedField {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let bytes = bytes.get(..64).ok_or(Error::LengthMismatch)?;
        let mut field = [0_u8; 64];
        field.copy_from_slice(bytes);
        Ok((Self(field), 64))
    }
}

/// Copy `encoded` to an address that is misaligned for a 64-byte alignment.
fn misaligned_copy(encoded: &[u8]) -> (Vec<u8>, usize) {
    let mut storage = vec![0_u8; encoded.len() + 64];
    let base = storage.as_ptr() as usize;
    let offset = (0..64)
        .find(|offset| !(base + offset).is_multiple_of(64))
        .expect("a 64-byte window contains a misaligned offset");
    storage[offset..offset + encoded.len()].copy_from_slice(encoded);
    (storage, offset)
}

#[test]
fn decode_field_canonical_borrows_misaligned_field_without_allocation() {
    reset_decode_state();
    let value = OveralignedField([0x5A; 64]);
    let (storage, offset) = misaligned_copy(&value.0);
    let field = &storage[offset..offset + 64];
    assert_ne!(
        field.as_ptr() as usize % archived_payload_align::<OveralignedField>(),
        0
    );
    // A zero allocation budget proves that no alignment copy is made or charged.
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let (decoded, usage) =
        with_decode_limits_measured(limits, || decode_field_canonical::<OveralignedField>(field));
    let (decoded, used) = decoded.expect("misaligned field decodes in place");
    assert_eq!(decoded, value);
    assert_eq!(used, field.len());
    assert_eq!(usage.total_allocated_bytes(), 0);
    assert_eq!(
        OVERALIGNED_DECODED_ADDRESS.load(Ordering::Relaxed),
        field.as_ptr() as usize,
        "the decoder must observe the original field address"
    );
    // Trailing bytes inside the field are still rejected by canonical comparison.
    let mut longer = value.0.to_vec();
    longer.push(0);
    let (storage, offset) = misaligned_copy(&longer);
    assert!(matches!(
        decode_field_canonical::<OveralignedField>(&storage[offset..offset + longer.len()]),
        Err(Error::LengthMismatch)
    ));
}

#[test]
fn composite_children_decode_in_place_without_alignment_copies() {
    reset_decode_state();
    let first = OveralignedField([0x11; 64]);
    let second = OveralignedField([0x22; 64]);
    let element = core::mem::size_of::<OveralignedField>();
    let unbounded = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    // Decode `value` from a misaligned copy, returning the exact allocation charge.
    fn measured<T>(value: &T, limits: DecodeLimits) -> (T, usize)
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        let mut encoded = Vec::new();
        serialize_to_buffer(value, &mut encoded).expect("encode composite");
        let (storage, offset) = misaligned_copy(&encoded);
        let bytes = &storage[offset..offset + encoded.len()];
        let (decoded, usage) =
            with_decode_limits_measured(limits, || decode_field_canonical::<T>(bytes));
        let (decoded, used) = decoded.expect("composite children decode in place");
        assert_eq!(used, encoded.len());
        (decoded, usage.total_allocated_bytes())
    }
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        // Tuple and result element prefixes charge their declared bodies once;
        // no additional realignment copy is charged for the over-aligned child.
        let tuple = (first, 7_u8);
        assert_eq!(measured(&tuple, unbounded), (tuple, element + 1));
        for result in [Ok(first), Err(second)] {
            assert_eq!(
                measured::<Result<OveralignedField, OveralignedField>>(&result, unbounded),
                (result, element)
            );
        }
        // Fixed arrays borrow element prefixes without any charge.
        let array = [first, second];
        assert_eq!(measured(&array, unbounded), (array, 0));
        let zero_allocation = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        assert_eq!(measured(&array, zero_allocation), (array, 0));
        // Heaps charge the element count, declared element bodies and owned storage.
        let (heap, charged) = measured(&BinaryHeap::from(vec![first, second]), unbounded);
        assert_eq!(heap.into_sorted_vec(), vec![first, second]);
        assert_eq!(charged, 2 + 2 * element + 2 * element);
    }
}
#[test]
fn empty_children_of_over_aligned_types_decode_independently_of_alignment() {
    reset_decode_state();
    // An empty child span is borrowed at its own address, so a zero-payload child
    // decodes the same way whatever its type's in-memory alignment is.
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let tuple: ([u64; 0], u8) = ([], 9);
        let mut encoded = Vec::new();
        serialize_to_buffer(&tuple, &mut encoded).expect("encode tuple");
        assert_eq!(
            decode_field_canonical::<([u64; 0], u8)>(&encoded).expect("empty aligned child"),
            (tuple, encoded.len())
        );
        let result: Result<[u128; 0], u8> = Ok([]);
        let mut encoded = Vec::new();
        serialize_to_buffer(&result, &mut encoded).expect("encode result");
        assert_eq!(
            decode_field_canonical::<Result<[u128; 0], u8>>(&encoded)
                .expect("empty aligned branch"),
            (result, encoded.len())
        );
    }
}
#[test]
fn decode_vec_from_slice_serial_reports_prefix_used() {
    reset_decode_state();
    let value = vec![3_u16, 5, 8, 13];
    let bytes = encode_adaptive(&value);
    let mut with_tail = bytes.clone();
    with_tail.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) =
        decode_vec_from_slice_serial::<u16>(&with_tail).expect("decode sequence prefix");
    assert_eq!(decoded, value);
    assert_eq!(used, bytes.len());
    reset_decode_state();
}
#[test]
fn decode_vec_u8_from_slice_serial_reports_prefix_used() {
    reset_decode_state();
    let value = vec![3_u8, 5, 8, 13];
    let bytes = encode_adaptive(&value);
    let mut with_tail = bytes.clone();
    with_tail.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) =
        decode_vec_from_slice_serial::<u8>(&with_tail).expect("decode byte sequence prefix");
    assert_eq!(decoded, value);
    assert_eq!(used, bytes.len());
    assert!(matches!(
        decode_field_canonical::<Vec<u8>>(&with_tail),
        Err(Error::LengthMismatch)
    ));
    reset_decode_state();
}
#[test]
fn decode_generic_u8_sequence_preserves_element_lengths_and_prefix_boundary() {
    reset_decode_state();
    let _guard = DecodeFlagsGuard::enter(0);
    let value = [3_u8, 5, 8, 13];
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
    for byte in value {
        bytes.extend_from_slice(&1_u64.to_le_bytes());
        bytes.push(byte);
    }
    let sequence_len = bytes.len();
    bytes.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) = decode_element_sequence_from_slice_serial::<u8>(&bytes)
        .expect("decode generic byte element sequence");
    assert_eq!(decoded, value);
    assert_eq!(used, sequence_len);
    assert!(matches!(
        decode_field_canonical::<Vec<u8>>(&bytes[..sequence_len]),
        Err(Error::LengthMismatch)
    ));
    reset_decode_state();
}
#[test]
fn generic_sequence_decode_charges_count_once_and_has_an_exact_allocation_boundary() {
    reset_decode_state();
    let _guard = DecodeFlagsGuard::enter(0);
    let value = [3_u16, 5, 8, 13];
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
    for element in value {
        bytes.extend_from_slice(&2_u64.to_le_bytes());
        bytes.extend_from_slice(&element.to_le_bytes());
    }

    let permissive = DecodeLimits::new(
        value.len(),
        usize::MAX,
        value.len(),
        usize::MAX,
        MAX_VALUE_NESTING_DEPTH,
    );
    let (decoded, usage) = with_decode_limits_measured(permissive, || {
        decode_element_sequence_from_slice_serial::<u16>(&bytes)
    });
    assert_eq!(decoded.expect("decode measured generic sequence").0, value);
    assert_eq!(usage.total_elements(), value.len());
    let allocation_bytes = usage.total_allocated_bytes();
    assert!(allocation_bytes > 0);

    let exact = DecodeLimits::new(
        value.len(),
        usize::MAX,
        value.len(),
        allocation_bytes,
        MAX_VALUE_NESTING_DEPTH,
    );
    let decoded = with_decode_limits(exact, || {
        decode_element_sequence_from_slice_serial::<u16>(&bytes)
    })
    .expect("the measured allocation budget must be sufficient");
    assert_eq!(decoded.0, value);

    let one_byte_short = DecodeLimits::new(
        value.len(),
        usize::MAX,
        value.len(),
        allocation_bytes - 1,
        MAX_VALUE_NESTING_DEPTH,
    );
    let error = with_decode_limits(one_byte_short, || {
        decode_element_sequence_from_slice_serial::<u16>(&bytes)
    })
    .expect_err("one byte less than the measured allocation must fail");
    assert!(matches!(
        error,
        Error::TotalAllocationExceeded { attempted, limit }
            if attempted == allocation_bytes as u64 && limit == (allocation_bytes - 1) as u64
    ));
    reset_decode_state();
}
#[test]
fn decode_vec_u8_from_slice_reports_prefix_used() {
    reset_decode_state();
    let value = vec![3_u8, 5, 8, 13];
    let bytes = encode_adaptive(&value);
    let mut with_tail = bytes.clone();
    with_tail.extend_from_slice(&[0xAA, 0xBB]);
    let (decoded, used) =
        decode_field_prefix::<Vec<u8>>(&with_tail).expect("decode raw byte sequence prefix");
    assert_eq!(decoded, value);
    assert_eq!(used, bytes.len());
    assert!(matches!(
        decode_field_canonical::<Vec<u8>>(&with_tail),
        Err(Error::LengthMismatch)
    ));
    reset_decode_state();
}
#[test]
fn decode_field_canonical_propagates_access_to_parent_ctx() {
    reset_decode_state();
    let mut buf = Vec::new();
    serialize_to_buffer(&0xAABBCCDDu32, &mut buf).unwrap();
    let _outer = PayloadCtxGuard::enter(&buf);
    let (value, used) = decode_field_canonical::<u32>(&buf).expect("scalar decode");
    assert_eq!(value, 0xAABBCCDD);
    assert_eq!(used, buf.len());
    assert_eq!(
        payload_ctx_max_access().unwrap(),
        buf.len(),
        "outer payload ctx must observe canonical consumption"
    );
}
#[test]
fn decode_field_canonical_propagates_access_from_misaligned_copy() {
    reset_decode_state();
    let mut buf = Vec::new();
    serialize_to_buffer(&0xDEADBEEFu32, &mut buf).unwrap();
    let mut storage = Vec::with_capacity(buf.len() + 1);
    storage.push(0xAA);
    storage.extend_from_slice(&buf);
    let misaligned = &storage[1..];
    assert_ne!(
        misaligned.as_ptr() as usize % archived_payload_align::<u32>(),
        0,
        "expected misaligned scalar payload"
    );
    let _outer = PayloadCtxGuard::enter(misaligned);
    let (value, used) =
        decode_field_canonical::<u32>(misaligned).expect("decode misaligned scalar");
    assert_eq!(value, 0xDEADBEEF);
    assert_eq!(used, misaligned.len());
    assert_eq!(
        payload_ctx_max_access().unwrap(),
        misaligned.len(),
        "outer payload ctx must observe canonical consumption from misaligned decode"
    );
}
thread_local! {
    // Each libtest thread owns its decode-recomputation sentinel.
    static PANIC_ON_SERIALIZE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[test]
fn decode_recomputation_sentinels_are_isolated_between_threads() {
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            PANIC_ON_SERIALIZE.set(true);
            barrier.wait();
            barrier.wait();
            assert!(PANIC_ON_SERIALIZE.get());
            PANIC_ON_SERIALIZE.set(false);
        });
        scope.spawn(|| {
            barrier.wait();
            let other_thread_is_clear = !PANIC_ON_SERIALIZE.get();
            barrier.wait();
            assert!(other_thread_is_clear);
        });
    });
}
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
struct CanonicalStruct {
    a: u32,
    b: Vec<u64>,
    c: Option<Vec<u8>>,
}
#[repr(transparent)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct CanonicalStructNoRecompute(CanonicalStruct);

impl SerializePayload for CanonicalStructNoRecompute {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        if PANIC_ON_SERIALIZE.get() {
            panic!("serialize called during canonical decode recompute");
        }
        self.0.serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.0.encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.0.encoded_len_exact()
    }
}

impl<'a> DeserializePayload<'a> for CanonicalStructNoRecompute {
    fn deserialize(archived: &'a Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("CanonicalStructNoRecompute decode")
    }
    fn try_deserialize(archived: &'a Archived<Self>) -> Result<Self, Error> {
        let value = CanonicalStruct::try_deserialize(archived.cast::<CanonicalStruct>())?;
        Ok(Self(value))
    }
}
#[test]
fn decode_field_canonical_does_not_recompute_for_derived_struct() {
    PANIC_ON_SERIALIZE.set(false);
    reset_decode_state();
    let value = CanonicalStructNoRecompute(CanonicalStruct {
        a: 0xAABBCCDD,
        b: vec![1, 2, 3, 4, 5],
        c: Some(vec![9, 8, 7]),
    });
    let encoded = encode_adaptive(&value);
    PANIC_ON_SERIALIZE.set(true);
    let (decoded, used) =
        decode_field_canonical::<CanonicalStructNoRecompute>(&encoded).expect("decode struct");
    assert_eq!(used, encoded.len());
    assert_eq!(decoded, value);
    PANIC_ON_SERIALIZE.set(false);
}
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[cfg_attr(feature = "schema-structural", derive(iroha_schema::TypeId))]
enum CanonicalEnum {
    Unit,
    One(u32),
    Many { a: u32, b: Vec<u8> },
}

// Preserve the named codec variant while describing its actual schema fields.
#[cfg(feature = "schema-structural")]
#[derive(iroha_schema::IntoSchema)]
#[allow(dead_code)]
struct CanonicalEnumManyFields {
    a: u32,
    b: Vec<u8>,
}

#[cfg(feature = "schema-structural")]
impl iroha_schema::IntoSchema for CanonicalEnum {
    fn type_name() -> String {
        "CanonicalEnum".to_owned()
    }

    fn update_schema_map(map: &mut iroha_schema::MetaMap) {
        if map.contains_key::<Self>() {
            return;
        }
        map.insert::<Self>(iroha_schema::Metadata::Enum(iroha_schema::EnumMeta {
            variants: vec![
                iroha_schema::EnumVariant {
                    tag: "Unit".to_owned(),
                    discriminant: 0,
                    ty: None,
                },
                iroha_schema::EnumVariant {
                    tag: "One".to_owned(),
                    discriminant: 1,
                    ty: Some(std::any::TypeId::of::<u32>()),
                },
                iroha_schema::EnumVariant {
                    tag: "Many".to_owned(),
                    discriminant: 2,
                    ty: Some(std::any::TypeId::of::<CanonicalEnumManyFields>()),
                },
            ],
        }));
        <u32 as iroha_schema::IntoSchema>::update_schema_map(map);
        CanonicalEnumManyFields::update_schema_map(map);
    }
}
#[repr(transparent)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct CanonicalEnumNoRecompute(CanonicalEnum);

impl SerializePayload for CanonicalEnumNoRecompute {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        if PANIC_ON_SERIALIZE.get() {
            panic!("serialize called during canonical decode recompute");
        }
        self.0.serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.0.encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.0.encoded_len_exact()
    }
}

impl<'a> DeserializePayload<'a> for CanonicalEnumNoRecompute {
    fn deserialize(archived: &'a Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("CanonicalEnumNoRecompute decode")
    }
    fn try_deserialize(archived: &'a Archived<Self>) -> Result<Self, Error> {
        let value = CanonicalEnum::try_deserialize(archived.cast::<CanonicalEnum>())?;
        Ok(Self(value))
    }
}
#[test]
fn decode_field_canonical_does_not_recompute_for_derived_enum() {
    PANIC_ON_SERIALIZE.set(false);
    reset_decode_state();
    let value = CanonicalEnumNoRecompute(CanonicalEnum::Many {
        a: 0x01020304,
        b: vec![0xAA, 0xBB, 0xCC],
    });
    let encoded = encode_adaptive(&value);
    PANIC_ON_SERIALIZE.set(true);
    let (decoded, used) =
        decode_field_canonical::<CanonicalEnumNoRecompute>(&encoded).expect("decode enum");
    assert_eq!(used, encoded.len());
    assert_eq!(decoded, value);
    PANIC_ON_SERIALIZE.set(false);
}
#[test]
fn decode_field_canonical_handles_misaligned_payload() {
    let value: Vec<Vec<u64>> = vec![vec![1, 2, 3], vec![], vec![4, 5]];
    let encoded = encode_adaptive(&value);
    let mut storage = Vec::with_capacity(encoded.len() + 1);
    storage.push(0xAA);
    storage.extend_from_slice(&encoded);
    let misaligned = &storage[1..];
    assert_ne!(
        misaligned.as_ptr() as usize % archived_payload_align::<Vec<Vec<u64>>>(),
        0,
        "expected misaligned test payload"
    );
    let (decoded, used) =
        decode_field_canonical::<Vec<Vec<u64>>>(misaligned).expect("decode misaligned field");
    assert_eq!(decoded, value);
    assert_eq!(used, encoded.len());
}
#[path = "borrowed_field_framing_tests.rs"]
mod borrowed_field_framing_tests;
#[path = "prepared_slice_prefix_tests.rs"]
mod prepared_slice_prefix_tests;

#[test]
fn context_field_helpers_decode_framed_fields_and_require_full_consumption() {
    reset_decode_state();
    let first = 0x0102_0304_u32;
    let second = 0xA0B0_C0D0_u32;
    let mut first_bytes = Vec::new();
    let mut second_bytes = Vec::new();
    serialize_to_buffer(&first, &mut first_bytes).expect("encode first");
    serialize_to_buffer(&second, &mut second_bytes).expect("encode second");
    let mut payload = Vec::new();
    write_len(&mut payload, first_bytes.len() as u64).expect("frame first");
    payload.extend_from_slice(&first_bytes);
    write_len(&mut payload, second_bytes.len() as u64).expect("frame second");
    payload.extend_from_slice(&second_bytes);
    let _guard = PayloadCtxGuard::enter(&payload);
    let mut offset = 0;
    assert_eq!(
        decode_context_field_canonical::<u32>(Archived::<()>::start_of(&payload), &mut offset)
            .expect("decode first"),
        first
    );
    assert_eq!(
        decode_context_field_canonical::<u32>(Archived::<()>::start_of(&payload), &mut offset)
            .expect("decode second"),
        second
    );
    finish_context_fields(Archived::<()>::start_of(&payload), offset).expect("consume payload");
    assert!(matches!(
        finish_context_fields(Archived::<()>::start_of(&payload), offset - 1),
        Err(Error::LengthMismatch)
    ));
}
#[test]
fn context_field_helpers_bound_declared_lengths_before_decoding() {
    reset_decode_state();
    let mut payload = Vec::new();
    write_len(&mut payload, 1024).expect("write oversized field length");
    payload.push(0xAA);
    let _guard = PayloadCtxGuard::enter(&payload);
    let mut offset = 0;
    assert!(matches!(
        decode_context_field_canonical::<u32>(Archived::<()>::start_of(&payload), &mut offset),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(offset, 0, "a rejected frame must not consume input");
    drop(_guard);
    let mut malformed = Vec::new();
    write_len(&mut malformed, 1).expect("write short field length");
    malformed.push(0xAA);
    let _guard = PayloadCtxGuard::enter(&malformed);
    assert!(matches!(
        decode_context_field_canonical::<u32>(Archived::<()>::start_of(&malformed), &mut offset),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(
        offset, 0,
        "a framed value that fails typed decoding must not consume input"
    );
}
#[test]
fn canonical_context_field_rejects_trailing_bytes_inside_declared_frame() {
    reset_decode_state();
    let mut field = Vec::new();
    serialize_to_buffer(&0x0102_0304_u32, &mut field).expect("encode field");
    field.push(0xAA);
    let mut payload = Vec::new();
    write_len(&mut payload, field.len() as u64).expect("frame field");
    payload.extend_from_slice(&field);
    let _guard = PayloadCtxGuard::enter(&payload);
    let mut offset = 0;
    assert!(matches!(
        decode_context_field_canonical::<u32>(Archived::<()>::start_of(&payload), &mut offset),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(offset, 0, "a non-canonical frame must not consume input");
}
#[test]
fn context_field_fixed_arrays_fit_a_bounded_stack_without_allocating() {
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let mut field = Vec::new();
        serialize_to_buffer(&[[7_u64; 32]; 32], &mut field).expect("encode fixed arrays");
        let mut payload = Vec::new();
        write_len_to_vec_with_flags(&mut payload, field.len() as u64, flags);
        payload.extend_from_slice(&field);
        std::thread::Builder::new()
            .name("norito-fixed-context-field".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _flags = DecodeFlagsGuard::enter(flags);
                let limits = DecodeLimits::new(0, usize::MAX, 0, 0, 16);
                let (result, usage) = with_decode_limits_measured(limits, || {
                    let _context = PayloadCtxGuard::enter(&payload);
                    let mut offset = 0;
                    let decoded = decode_context_field_canonical::<[[u64; 32]; 32]>(
                        Archived::<()>::start_of(&payload),
                        &mut offset,
                    )?;
                    assert!(decoded.iter().flatten().all(|value| *value == 7));
                    assert_eq!(offset, payload.len());
                    finish_context_fields(Archived::<()>::start_of(&payload), offset)
                });
                result.expect("decode fixed arrays on bounded stack");
                assert_eq!(usage.total_elements(), 0);
                assert_eq!(usage.total_allocated_bytes(), 0);
            })
            .expect("start bounded-stack decoder")
            .join()
            .expect("bounded-stack decoder succeeds");
    }
}
#[test]
fn context_field_failure_drops_initialized_value_without_advancing() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Debug)]
    struct Probe;
    impl SerializePayload for Probe {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            0_u8.serialize(encoder)
        }
    }
    impl<'de> DeserializePayload<'de> for Probe {
        fn deserialize(_: &'de Archived<Self>) -> Self {
            Self
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        for (field, accepted) in [(&[0][..], true), (&[1][..], false), (&[0, 1][..], false)] {
            let mut payload = Vec::new();
            write_len_to_vec_with_flags(&mut payload, field.len() as u64, flags);
            payload.extend_from_slice(field);
            let _context = PayloadCtxGuard::enter(&payload);
            let before = DROPS.load(Ordering::Relaxed);
            let mut offset = 0;
            let result = decode_context_field_canonical::<Probe>(
                Archived::<()>::start_of(&payload),
                &mut offset,
            );
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(offset, if accepted { payload.len() } else { 0 });
            if !accepted {
                assert!(matches!(&result, Err(Error::LengthMismatch)));
            }
            drop(result);
            assert_eq!(DROPS.load(Ordering::Relaxed), before + 1);
        }
    }
}
#[test]
fn context_field_and_fixed_array_helpers_advance_exactly() {
    reset_decode_state();
    let first = String::from("alpha");
    let second = String::from("beta");
    let mut payload = Vec::new();
    for value in [&first, &second] {
        let mut field = Vec::new();
        serialize_to_buffer(value, &mut field).expect("encode string field");
        write_len(&mut payload, field.len() as u64).expect("frame field");
        payload.extend_from_slice(&field);
    }
    payload.extend_from_slice(&[1, 2, 3, 4]);
    let _guard = PayloadCtxGuard::enter(&payload);
    let mut offset = 0;
    assert_eq!(
        decode_context_field_canonical::<String>(Archived::<()>::start_of(&payload), &mut offset)
            .expect("decode first field"),
        first
    );
    assert_eq!(
        decode_context_field_canonical::<String>(Archived::<()>::start_of(&payload), &mut offset)
            .expect("decode second field"),
        second
    );
    assert_eq!(
        decode_context_byte_array::<4>(Archived::<()>::start_of(&payload), &mut offset)
            .expect("decode fixed bytes"),
        [1, 2, 3, 4]
    );
    finish_context_fields(Archived::<()>::start_of(&payload), offset).expect("consume payload");
}
#[test]
fn note_payload_access_updates_max_access() {
    reset_decode_state();
    let payload: Vec<u8> = (0..32).collect();
    let _guard = PayloadCtxGuard::enter(&payload);
    note_payload_access(&payload, payload.len());
    assert_eq!(payload_ctx_max_access().unwrap(), payload.len());
}
#[test]
fn decode_field_canonical_from_slice_reads_value() {
    let mut buf = Vec::new();
    serialize_to_buffer(&0xAABBCCDDu32, &mut buf).expect("encode");
    let (value, used) = decode_field_canonical_from_slice::<u32>(&buf).expect("decode slice");
    assert_eq!(value, 0xAABBCCDD);
    assert_eq!(used, buf.len());
}
#[test]
fn decode_field_canonical_slice_reads_value() {
    let mut buf = Vec::new();
    serialize_to_buffer(&0xDEADBEEFu32, &mut buf).expect("encode");
    let (value, used) = decode_field_canonical_slice::<u32>(&buf).expect("decode slice");
    assert_eq!(value, 0xDEADBEEF);
    assert_eq!(used, buf.len());
}
#[test]
fn decode_field_canonical_from_slice_rejects_trailing_bytes() {
    let mut buf = Vec::new();
    serialize_to_buffer(&7u32, &mut buf).expect("encode");
    buf.push(0xFF);
    let err = decode_field_canonical_from_slice::<u32>(&buf).expect_err("trailing bytes");
    assert!(matches!(err, Error::LengthMismatch));
}
#[test]
fn to_bytes_in_matches_to_bytes() {
    let value: Vec<u64> = vec![1, 2, 3, 4];
    let mut out = Vec::with_capacity(128);
    to_bytes_in(&value, &mut out).expect("encode to buffer");
    let expected = to_bytes(&value).expect("encode expected");
    assert_eq!(out, expected);
    let cap = out.capacity();
    to_bytes_in(&value, &mut out).expect("encode to buffer again");
    assert!(out.capacity() >= cap);
}
#[test]
fn prefixed_frame_preserves_exact_transport_reservation() {
    let prefix = [0x35; 113];
    for len in [1, 127, 128, 1024, 256 * 1024] {
        let value = vec![0x42_u8; len];
        let frame = to_bytes(&value).unwrap();
        let total = prefix.len() + frame.len() + 16;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"prior contents");
        let allocation = out.as_ptr();
        to_bytes_in_with_prefix(&value, &mut out, &prefix).unwrap();
        assert_eq!(&out[..prefix.len()], &prefix);
        assert_eq!(&out[prefix.len()..], frame);
        out.extend_from_slice(&[0; 16]);
        assert_eq!(out.as_ptr(), allocation);
        assert_eq!(out.capacity(), total);
    }
}
#[test]
fn byte_sink_with_headroom_from_preserves_capacity() {
    let mut buf = Vec::with_capacity(2048);
    buf.extend_from_slice(&[1u8, 2, 3, 4]);
    let cap = buf.capacity();
    let sink = ByteSink::with_headroom_from(buf, 16, Header::SIZE);
    assert_eq!(sink.buf.len(), Header::SIZE);
    assert!(sink.buf.capacity() >= cap);
}
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[cfg_attr(feature = "schema-structural", schema(transparent = "u32"))]
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.tests.BadExactLen")]
struct BadExactLen(u32);

impl crate::SerializePayload for BadExactLen {
    fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
        crate::SerializePayload::serialize(&self.0, encoder)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(1)
    }
}

impl<'de> crate::DeserializePayload<'de> for BadExactLen {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("BadExactLen decode must succeed")
    }
    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, Error> {
        let payload = payload_slice(archived)?;
        let (value, _) = decode_field_canonical::<u32>(payload)?;
        Ok(BadExactLen(value))
    }
}
impl<'a> DecodeFromSlice<'a> for BadExactLen {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (value, used) = decode_field_canonical::<u32>(bytes)?;
        Ok((BadExactLen(value), used))
    }
}
const HOSTILE_GROWTH_CHUNK_BYTES: usize = 4 * 1024;
const HOSTILE_GROWTH_WRITES: usize = 256;
struct HostileGrowingSecondPass(std::cell::Cell<usize>);

impl SerializePayload for HostileGrowingSecondPass {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let pass = self.0.get();
        self.0.set(pass + 1);
        writer.write_all(&[0x11])?;
        if pass != 0 {
            for _ in 0..HOSTILE_GROWTH_WRITES {
                writer.write_all(&[0x22; HOSTILE_GROWTH_CHUNK_BYTES])?;
            }
        }
        Ok(())
    }
}
#[test]
fn decode_field_canonical_ignores_bad_encoded_len_exact() {
    let value = BadExactLen(0xAABBCCDD);
    let encoded = encode_adaptive(&value);
    let (decoded, used) =
        decode_field_canonical::<BadExactLen>(&encoded).expect("decode bad exact len");
    assert_eq!(decoded, value);
    assert_eq!(used, encoded.len());
}
#[test]
fn encoded_frame_len_ignores_bad_encoded_len_exact() {
    let value = BadExactLen(0xAABBCCDD);
    assert_eq!(
        encoded_frame_len(&value).expect("count canonical frame"),
        to_bytes(&value).expect("encode canonical frame").len()
    );
}
#[test]
fn encoded_payload_len_ignores_bad_encoded_len_exact() {
    let value = BadExactLen(0xAABBCCDD);
    assert_eq!(
        encoded_payload_len(&value).expect("count canonical payload"),
        core::mem::size_of::<u32>()
    );
}
#[test]
fn bounded_frame_matches_canonical_bytes_at_exact_limit() {
    let value = vec![1_u64, 2, 3, 5, 8, 13];
    let canonical = to_bytes(&value).expect("encode canonical frame");
    let bounded =
        to_bytes_bounded(&value, canonical.len()).expect("encode canonical frame at exact bound");
    assert_eq!(bounded, canonical);
    assert_eq!(bounded.capacity(), bounded.len());
}

#[test]
fn bounded_frame_admission_owns_exact_layout_and_preserves_logical_charges() {
    let value = vec![3_u64, 5, 8, 13];
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let expected = to_bytes(&value).unwrap();
        let exact = expected.len();
        let pool = iroha_allocation::AllocationBudget::new(exact);
        let limits = DecodeLimits::new(128, 4096, 128, exact, 64);
        let (frame, usage) = with_decode_limits_measured(limits, || {
            to_bytes_bounded_with_admission(&value, exact, |layout| {
                assert_eq!(layout, Layout::array::<u8>(exact).unwrap());
                pool.try_reserve(layout)
            })
            .unwrap()
        });
        assert_eq!(frame.as_slice(), expected);
        assert_eq!(frame.bytes.capacity(), exact);
        assert_eq!(usage.total_allocated_bytes(), exact);
        assert_eq!(pool.reserved_bytes(), exact);
        drop(frame);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn bounded_frame_admission_follows_protocol_and_logical_limits_before_output() {
    let value = 37_u64;
    let exact = encoded_frame_len(&value).unwrap();
    let calls = Cell::new(0);
    let refuse = |layout: Layout| {
        calls.set(calls.get() + 1);
        Err::<(), _>(layout)
    };
    assert!(matches!(
        to_bytes_bounded_with_admission(&value, exact - 1, refuse),
        Err(BoundedFrameError::Encoding(
            BoundedEncodeError::FrameTooLarge { .. }
        ))
    ));
    let limits = DecodeLimits::new(128, 4096, 128, exact - 1, 64);
    with_decode_limits_scope(limits, || {
        assert!(matches!(
            to_bytes_bounded_with_admission(&value, exact, refuse),
            Err(BoundedFrameError::Encoding(BoundedEncodeError::Serialization(
                Error::TotalAllocationExceeded { attempted, limit }
            ))) if attempted == exact as u64 && limit == (exact - 1) as u64
        ));
    });
    assert_eq!(calls.get(), 0);
    let (result, usage) =
        with_decode_limits_measured(crate::canonical_decode_limits(exact), || {
            to_bytes_bounded_with_admission(&value, exact, refuse)
        });
    assert!(matches!(result, Err(BoundedFrameError::Admission(layout))
        if layout == Layout::array::<u8>(exact).unwrap()));
    assert_eq!(calls.get(), 1);
    assert_eq!(usage.total_allocated_bytes(), exact);
}
#[test]
fn bounded_frame_rejects_one_byte_below_real_count_before_second_pass() {
    use std::cell::Cell;
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.tests.CountCalls")]
    struct CountCalls(Cell<usize>);

    impl SerializePayload for CountCalls {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            self.0.set(self.0.get() + 1);
            writer.write_all(&[0xA5])?;
            Ok(())
        }
    }
    let value = CountCalls(Cell::new(0));
    let exact = Header::SIZE + payload_alignment_padding_for::<CountCalls>() + 1;
    assert!(matches!(
        to_bytes_bounded(&value, exact - 1),
        Err(BoundedEncodeError::FrameTooLarge {
            encoded_bytes,
            max_bytes,
        }) if encoded_bytes == exact && max_bytes == exact - 1
    ));
    assert_eq!(
        value.0.get(),
        1,
        "oversized frames must not run an output pass"
    );
}
#[test]
fn bounded_frame_rejects_second_pass_growth_past_counted_capacity() {
    use std::cell::Cell;
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.tests.GrowingSecondPass")]
    struct GrowingSecondPass(Cell<usize>);

    impl SerializePayload for GrowingSecondPass {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let pass = self.0.get();
            self.0.set(pass + 1);
            writer.write_all(if pass == 0 { &[0x11] } else { &[0x11, 0x22] })?;
            Ok(())
        }
    }
    let value = GrowingSecondPass(Cell::new(0));
    let exact = Header::SIZE + payload_alignment_padding_for::<GrowingSecondPass>() + 1;
    assert!(matches!(
        to_bytes_bounded(&value, exact),
        Err(BoundedEncodeError::Serialization(Error::LengthMismatch))
    ));
    assert_eq!(value.0.get(), 2);
    value.0.set(0);
    let pool = iroha_allocation::AllocationBudget::new(exact);
    let result = to_bytes_bounded_with_admission(&value, exact, |layout| {
        assert_eq!(value.0.get(), 1);
        pool.try_reserve(layout)
    });
    assert!(matches!(
        result,
        Err(BoundedFrameError::Encoding(
            BoundedEncodeError::Serialization(Error::LengthMismatch)
        ))
    ));
    assert_eq!(value.0.get(), 2);
    assert_eq!(pool.peak_reserved_bytes(), exact);
    assert_eq!(pool.reserved_bytes(), 0);
}
#[test]
fn bounded_frame_rejects_second_pass_shrinkage() {
    use std::cell::Cell;
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.tests.ShrinkingSecondPass")]
    struct ShrinkingSecondPass(Cell<usize>);

    impl SerializePayload for ShrinkingSecondPass {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let pass = self.0.get();
            self.0.set(pass + 1);
            writer.write_all(if pass == 0 { &[0x11, 0x22] } else { &[0x11] })?;
            Ok(())
        }
    }
    let value = ShrinkingSecondPass(Cell::new(0));
    let exact = Header::SIZE + payload_alignment_padding_for::<ShrinkingSecondPass>() + 2;
    assert!(matches!(
        to_bytes_bounded(&value, exact),
        Err(BoundedEncodeError::Serialization(Error::LengthMismatch))
    ));
    assert_eq!(value.0.get(), 2);
}
#[test]
fn derived_field_lengths_include_prefixes_and_propagate_unknown_or_overflow() {
    for flag in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flag);
        for n in [0, 1, 127, 128, 16_384] {
            assert_eq!(
                add_framed_field_len(11, Some(n)),
                Some(11 + len_prefix_len(n) + n)
            );
        }
        assert_eq!(add_framed_field_len(11, None), None);
        assert_eq!(add_framed_field_len(0, Some(usize::MAX)), None);
        assert_eq!(add_framed_field_len(usize::MAX, Some(0)), None);
    }
}

#[test]
fn write_len_prefixed_uses_actual_length() {
    let value = BadExactLen(0xDEADBEEF);
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    write_len_prefixed(&mut encoder, &value).expect("write len prefixed");
    let (len, hdr) = read_len_from_slice(&out).expect("read len");
    assert_eq!(len, out.len() - hdr);
}
#[test]
fn write_len_prefixed_streams_unhinted_field_without_staging() {
    struct UnhintedField<'a> {
        bytes: &'a [u8],
        visits: std::cell::Cell<usize>,
    }

    impl SerializePayload for UnhintedField<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            self.visits.set(self.visits.get() + 1);
            writer.write_all(self.bytes)?;
            Ok(())
        }
    }
    struct DirectFieldWriter<'a> {
        payload: &'a [u8],
        prefix: [u8; 9],
        prefix_len: usize,
        payload_writes: usize,
    }
    impl Write for DirectFieldWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() == self.payload.len() {
                assert!(
                    core::ptr::eq(bytes.as_ptr(), self.payload.as_ptr()),
                    "the original payload slice must reach the destination directly"
                );
                assert_eq!(bytes, self.payload);
                self.payload_writes += 1;
            } else {
                assert_eq!(
                    self.payload_writes, 0,
                    "the length must precede the payload"
                );
                let end = self.prefix_len + bytes.len();
                self.prefix[self.prefix_len..end].copy_from_slice(bytes);
                self.prefix_len = end;
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let bytes = vec![0x5a; 1536];
    let value = UnhintedField {
        bytes: &bytes,
        visits: std::cell::Cell::new(0),
    };
    assert_eq!(value.encoded_len_exact(), None);
    let mut destination = DirectFieldWriter {
        payload: &bytes,
        prefix: [0; 9],
        prefix_len: 0,
        payload_writes: 0,
    };
    {
        let mut encoder = Encoder::new(&mut destination);
        write_len_prefixed(&mut encoder, &value).expect("write unhinted field");
    }
    let (len, header_bytes) = read_len_from_slice(&destination.prefix[..destination.prefix_len])
        .expect("read field length");
    assert_eq!(len, bytes.len());
    assert_eq!(header_bytes, destination.prefix_len);
    assert_eq!(destination.payload_writes, 1);
    assert_eq!(
        value.visits.get(),
        2,
        "one measurement and one checked write"
    );
}
#[test]
fn write_len_prefixed_rejects_a_changed_second_pass() {
    let value = HostileGrowingSecondPass(std::cell::Cell::new(0));
    let mut out = Vec::with_capacity(32);
    let initial_capacity = out.capacity();
    // A streaming destination measures the field, then bounds its write.
    let error = {
        let mut encoder = Encoder::new(&mut out);
        write_len_prefixed(&mut encoder, &value).expect_err("second-pass growth must fail")
    };
    assert!(matches!(error, Error::LengthMismatch));
    assert_eq!(value.0.get(), 2);
    let (declared, header_bytes) = read_len_from_slice(&out).expect("declared field length");
    assert_eq!(declared, 1);
    assert_eq!(&out[header_bytes..], &[0x11]);
    assert_eq!(out.capacity(), initial_capacity);
}
#[test]
fn write_len_prefixed_frames_a_buffer_field_from_its_single_pass() {
    let value = HostileGrowingSecondPass(std::cell::Cell::new(0));
    let mut out = Vec::new();
    write_len_prefixed(&mut Encoder::for_buffer(&mut out), &value).expect("single pass");
    assert_eq!(value.0.get(), 1);
    assert_eq!(out, [1, 0x11]);
    // The next visit writes the grown payload; its prefix widens to match.
    let mut grown = Vec::new();
    write_len_prefixed(&mut Encoder::for_buffer(&mut grown), &value).expect("single pass");
    assert_eq!(value.0.get(), 2);
    let payload_len = 1 + HOSTILE_GROWTH_WRITES * HOSTILE_GROWTH_CHUNK_BYTES;
    let (declared, header_bytes) = read_len_from_slice(&grown).expect("declared field length");
    assert_eq!(declared, payload_len);
    assert_eq!(header_bytes, varint_len_prefix_len(payload_len));
    assert_eq!(grown.len(), header_bytes + payload_len);
    assert_eq!(grown[header_bytes], 0x11);
    assert!(grown[header_bytes + 1..].iter().all(|byte| *byte == 0x22));
}
#[test]
fn serialize_to_writer_exact_rejects_growth_before_forwarding_it() {
    let value = HostileGrowingSecondPass(std::cell::Cell::new(0));
    let expected = encoded_payload_len(&value).expect("count hostile payload");
    assert_eq!(expected, 1);
    let mut out = Vec::with_capacity(8);
    let initial_capacity = out.capacity();
    assert!(matches!(
        serialize_to_writer_exact(&value, &mut out, expected),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(value.0.get(), 2);
    assert_eq!(out, [0x11]);
    assert_eq!(out.capacity(), initial_capacity);
}
#[derive(Clone, Debug, PartialEq, crate::Encode, crate::Decode)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.tests.BadExactWrapper")]
struct BadExactWrapper {
    inner: BadExactLen,
}
#[derive(Clone, Debug, PartialEq, crate::Encode, crate::Decode)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.tests.BadExactEnum")]
enum BadExactEnum {
    One(BadExactLen),
}
#[test]
fn derived_struct_ignores_untrusted_exact_field_length() {
    let value = BadExactWrapper {
        inner: BadExactLen(0xAABBCCDD),
    };
    let frame = to_bytes(&value).expect("counted encoding ignores the untrusted length oracle");
    let archived = from_bytes::<BadExactWrapper>(&frame).expect("validate counted struct frame");
    let decoded = archived.try_deserialize().expect("decode counted struct");
    assert_eq!(decoded, value);
}
#[test]
fn derived_enum_ignores_untrusted_exact_field_length() {
    let value = BadExactEnum::One(BadExactLen(0x11223344));
    let frame = to_bytes(&value).expect("counted encoding ignores the untrusted length oracle");
    let archived = from_bytes::<BadExactEnum>(&frame).expect("validate counted enum frame");
    let decoded = archived.try_deserialize().expect("decode counted enum");
    assert_eq!(decoded, value);
}

#[derive(crate::Encode)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.tests.RecursiveEncodeNode")]
struct RecursiveEncodeNode {
    children: Vec<Self>,
}

#[test]
fn recursive_encode_fails_before_exhausting_the_native_stack() {
    let mut value = RecursiveEncodeNode {
        children: Vec::new(),
    };
    for _ in 0..=MAX_VALUE_NESTING_DEPTH {
        value = RecursiveEncodeNode {
            children: vec![value],
        };
    }
    assert!(
        value.encoded_len_exact().is_none(),
        "recursive length oracles must stop at the canonical nesting ceiling"
    );
    assert!(matches!(
        to_bytes(&value),
        Err(Error::NestingDepthExceeded {
            depth,
            limit: MAX_VALUE_NESTING_DEPTH,
            context: "encode budget",
        }) if depth == MAX_VALUE_NESTING_DEPTH + 1
    ));
}
#[test]
fn truncated_derived_enum_tag_is_a_length_error() {
    for truncated in [&[][..], &[0, 0, 0][..]] {
        let _payload = PayloadCtxGuard::enter(truncated);
        let error = BadExactEnum::try_deserialize(borrowed_archived_marker(truncated))
            .expect_err("an enum archive without its four-byte tag must be rejected");
        assert!(matches!(error, Error::LengthMismatch));
    }
}
#[test]
fn result_uses_actual_length_prefix() {
    let value: Result<BadExactLen, BadExactLen> = Ok(BadExactLen(0x01020304));
    let bytes = encode_adaptive(&value);
    let decoded: Result<BadExactLen, BadExactLen> =
        codec::decode_adaptive(&bytes).expect("decode result");
    assert_eq!(decoded, value);
}
#[derive(Clone, Copy)]
struct RootAware(u32);

impl crate::SerializePayload for RootAware {
    fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
        crate::SerializePayload::serialize(&self.0, encoder)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        crate::SerializePayload::encoded_len_hint(&self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        crate::SerializePayload::encoded_len_exact(&self.0)
    }
}

impl<'de> crate::DeserializePayload<'de> for RootAware {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("RootAware decode must succeed")
    }
    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, Error> {
        let payload = payload_slice(archived)?;
        let (value, _) = decode_field_canonical::<u32>(payload)?;
        Ok(RootAware(value))
    }
}
#[test]
fn decode_field_canonical_installs_root_span() {
    let (payload, flags) = encode_with_header_flags(&RootAware(99));
    let _flags_guard = DecodeFlagsGuard::enter(flags);
    let (decoded, used) = decode_field_canonical::<RootAware>(&payload).expect("root-aware decode");
    assert_eq!(used, payload.len());
    assert_eq!(decoded.0, 99);
}
#[test]
fn archived_from_slice_rejects_truncated_payload() {
    let bytes = [0_u8; core::mem::size_of::<u128>() - 1];
    let error = match archived_from_slice::<u128>(&bytes) {
        Ok(_) => panic!("undersized archived payload must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(error, Error::LengthMismatch));
}
#[test]
fn archived_cast_is_an_opaque_address_marker_and_cannot_bypass_bounds() {
    assert_eq!(core::mem::size_of::<Archived<u8>>(), 0);
    assert_eq!(core::mem::size_of::<Archived<[u8; 4096]>>(), 0);
    assert_eq!(core::mem::align_of::<Archived<u8>>(), 1);
    assert_eq!(core::mem::align_of::<Archived<[u128; 8]>>(), 1);
    let payload = [0xA5_u8];
    let archived = archived_from_slice::<u8>(&payload).expect("one-byte archive");
    let retagged = archived.cast::<u64>();
    assert_eq!(
        core::ptr::from_ref(archived.archived()).cast::<u8>(),
        core::ptr::from_ref(retagged).cast::<u8>()
    );
    let missing =
        <u64 as DeserializePayload>::try_deserialize(retagged).expect_err("context is required");
    assert!(matches!(missing, Error::MissingPayloadContext));
    let _payload = PayloadCtxGuard::enter(archived.bytes());
    let bounded = <u64 as DeserializePayload>::try_deserialize(retagged)
        .expect_err("a cast cannot enlarge the active payload");
    assert!(matches!(bounded, Error::LengthMismatch));
    drop(_payload);
    let empty = archived_from_slice::<()>(&[]).expect("empty archive marker");
    let option = empty.cast::<Option<u64>>();
    let missing = <Option<u64> as DeserializePayload>::try_deserialize(option)
        .expect_err("an opaque empty marker cannot be read without a payload context");
    assert!(matches!(missing, Error::MissingPayloadContext));
    let _empty_payload = PayloadCtxGuard::enter(empty.bytes());
    let bounded = <Option<u64> as DeserializePayload>::try_deserialize(option)
        .expect_err("an opaque empty marker cannot provide an option tag");
    assert!(matches!(bounded, Error::LengthMismatch));
}
#[test]
fn archived_from_slice_borrows_misaligned_payload_without_allocation() {
    let align = archived_payload_align::<u128>();
    let mut storage = vec![0_u8; core::mem::size_of::<u128>() + align];
    let base = storage.as_mut_ptr() as usize;
    let offset = (0..align)
        .find(|offset| !(base + offset).is_multiple_of(align))
        .expect("u128 has a misaligned offset");
    let end = offset + core::mem::size_of::<u128>();
    let misaligned = &storage[offset..end];
    // Borrowing requires no realignment copy, so a zero allocation budget suffices.
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let archived = with_decode_limits(limits, || archived_from_slice::<u128>(misaligned))
        .expect("borrowed archive needs no allocation");
    assert_eq!(archived.bytes().as_ptr(), misaligned.as_ptr());
    assert_eq!(
        core::ptr::from_ref(archived.archived()).cast::<u8>(),
        misaligned.as_ptr()
    );
}

#[test]
fn archived_from_slice_does_not_overalign_borrowed_payload() {
    let type_align = archived_payload_align::<u64>();
    let excessive_align = core::mem::align_of::<u128>();
    if excessive_align <= type_align {
        return;
    }
    let mut storage = vec![0_u8; core::mem::size_of::<u64>() + excessive_align];
    let base = storage.as_mut_ptr() as usize;
    let offset = (0..excessive_align)
        .find(|offset| {
            (base + offset).is_multiple_of(type_align)
                && !(base + offset).is_multiple_of(excessive_align)
        })
        .expect("find payload aligned for u64 but not u128");
    let end = offset + core::mem::size_of::<u64>();
    let payload = &storage[offset..end];
    let archived = archived_from_slice::<u64>(payload).expect("borrow type-aligned payload");
    assert_eq!(
        archived.bytes().as_ptr(),
        payload.as_ptr(),
        "type-aligned payload should not be copied solely for u128 alignment"
    );
}

#[test]
fn archived_from_slice_decodes_misaligned_payload_in_place() {
    #[derive(Debug, PartialEq, NoritoSerialize, NoritoDeserialize)]
    #[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
    struct AlignSensitive {
        data: Vec<u128>,
    }
    reset_decode_state();
    let value = AlignSensitive {
        data: vec![11_u128, 22, 33, 44],
    };
    let (payload, flags) = encode_with_header_flags(&value);
    let mut storage = Vec::with_capacity(payload.len() + 1);
    storage.push(0u8);
    storage.extend_from_slice(&payload);
    let misaligned = &storage[1..];
    assert_eq!(
        misaligned,
        payload.as_slice(),
        "offset slice must retain original payload bytes"
    );
    assert_ne!(
        misaligned.as_ptr() as usize % archived_payload_align::<AlignSensitive>(),
        0,
        "expected misaligned payload for test coverage"
    );
    let archived =
        archived_from_slice::<AlignSensitive>(misaligned).expect("borrow archived payload");
    assert_eq!(archived.bytes().as_ptr(), misaligned.as_ptr());
    let _flags = DecodeFlagsGuard::enter(flags);
    let _payload = PayloadCtxGuard::enter(archived.bytes());
    let decoded = <AlignSensitive as DeserializePayload>::try_deserialize(archived.as_ref())
        .expect("decode misaligned AlignSensitive");
    assert_eq!(decoded, value);
    reset_decode_state();
}
#[test]
fn sequence_decoders_reject_zero_length_header_for_nonempty_element() {
    let original: Vec<(String, Vec<u8>)> = vec![("kind".to_owned(), vec![1, 2, 3, 4])];
    let framed = to_bytes(&original).expect("serialize vec");
    let flags = framed[Header::SIZE - 1];
    let mut payload = framed[Header::SIZE..].to_vec();
    let (len, seq_hdr) = {
        let _guard = DecodeFlagsGuard::enter(flags);
        read_seq_len_slice(&payload).expect("sequence header")
    };
    assert_eq!(len, original.len());
    let elem_hdr_len = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let (_, hdr) = read_len_dyn_slice(&payload[seq_hdr..]).expect("element length header");
        hdr
    };
    assert!(
        seq_hdr + elem_hdr_len <= payload.len(),
        "element header extends beyond payload"
    );
    for byte in &mut payload[seq_hdr..seq_hdr + elem_hdr_len] {
        *byte = 0;
    }
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        assert!(matches!(
            decode_field_canonical::<Vec<(String, Vec<u8>)>>(&payload),
            Err(Error::LengthMismatch)
        ));
        let mut decoded = Vec::new();
        assert!(matches!(
            SequenceHeader::read(&payload)
                .unwrap()
                .decode_elements::<(String, Vec<u8>)>(|value| {
                    decoded.push(value);
                    Ok(())
                }),
            Err(Error::LengthMismatch)
        ));
        assert!(decoded.is_empty(), "rejected elements must not be emitted");
    }
    reset_decode_state();
}
#[test]
fn payload_slice_cannot_escape_the_active_field() {
    reset_decode_state();
    let payload: Vec<u8> = (0..64).collect();
    let ctx = &payload[8..24];
    with_payload_ctx(ctx, || {
        let outside = Archived::<u8>::start_of(&payload[48..]);
        assert!(matches!(payload_slice(outside), Err(Error::LengthMismatch)));
        assert!(matches!(
            payload_range(outside, 1),
            Err(Error::LengthMismatch)
        ));
        let before = Archived::<u8>::start_of(&payload[..8]);
        assert!(matches!(payload_slice(before), Err(Error::LengthMismatch)));
        assert_eq!(payload_ctx_max_access().unwrap(), 0);
        let inside = Archived::<u8>::start_of(&payload[10..]);
        assert_eq!(payload_slice(inside).unwrap(), &payload[10..24]);
        assert_eq!(payload_range(inside, 4).unwrap(), &payload[10..14]);
        assert!(matches!(
            payload_range(inside, 15),
            Err(Error::LengthMismatch)
        ));
        assert_eq!(payload_ctx_max_access().unwrap(), 6);
    });
    assert!(matches!(
        payload_slice(Archived::<u8>::start_of(&payload)),
        Err(Error::MissingPayloadContext)
    ));
    reset_decode_state();
}
#[test]
fn empty_source_markers_never_reach_an_adjacent_payload() {
    reset_decode_state();
    let buffer: Vec<u8> = (0..16).collect();
    let (front, back) = buffer.split_at(8);
    // `front[8..]` is empty and ends where `back` begins: its own address is
    // `back`'s first byte, but the marker borrows none of `back`.
    let empty = Archived::<u8>::start_of(&front[front.len()..]);
    let start_of_back = Archived::<u8>::start_of(back);
    assert_ne!(
        core::ptr::from_ref(empty).addr(),
        core::ptr::from_ref(start_of_back).addr()
    );
    with_payload_ctx(back, || {
        assert_eq!(payload_slice(empty).unwrap(), &[] as &[u8]);
        assert_eq!(payload_range(empty, 0).unwrap(), &[] as &[u8]);
        assert!(matches!(
            payload_range(empty, 1),
            Err(Error::LengthMismatch)
        ));
        assert_eq!(payload_ctx_max_access().unwrap(), 0);
        assert_eq!(payload_slice(start_of_back).unwrap(), back);
    });
    // A marker at the end of the context locates no bytes either.
    let end = Archived::<u8>::start_of(&buffer[8..]);
    with_payload_ctx(front, || {
        assert_eq!(payload_slice(end).unwrap(), &[] as &[u8]);
        assert!(matches!(payload_range(end, 1), Err(Error::LengthMismatch)));
    });
}
#[test]
fn closure_scoped_contexts_restore_the_outer_context_on_unwind() {
    reset_decode_state();
    let outer = [1_u8, 2, 3];
    let inner = [4_u8, 5];
    with_payload_ctx(&outer, || {
        let unwound = std::panic::catch_unwind(|| {
            with_payload_ctx(&inner, || {
                assert_eq!(payload_ctx(), Some((inner.as_ptr().addr(), inner.len())));
                panic!("decoder panic");
            })
        });
        assert!(unwound.is_err());
        assert_eq!(payload_ctx(), Some((outer.as_ptr().addr(), outer.len())));
    });
    assert_eq!(payload_ctx(), None);
}
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize)]
#[cfg_attr(feature = "schema-structural", derive(::iroha_schema::IntoSchema))]
#[norito(decode_from_slice)]
struct SignInProof {
    domain: String,
    uri: String,
    statement: String,
    issued_at: String,
    nonce: String,
}
#[test]
fn option_roundtrip_respects_compact_flags() {
    reset_decode_state();
    let payload: Option<SignInProof> = Some(SignInProof {
        domain: "example.org".into(),
        uri: "https://example.org/login".into(),
        statement: "Please sign in".into(),
        issued_at: "2025-01-01T00:00:00Z".into(),
        nonce: "abc123".into(),
    });
    let flags = header_flags::COMPACT_LEN;
    let encoded = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut buf = Vec::new();
        serialize_to_buffer(&payload, &mut buf).expect("serialize option");
        buf
    };
    reset_decode_state();
    let decoded = {
        let _guard = DecodeFlagsGuard::enter(flags);
        let (decoded, used) = <Option<SignInProof> as DecodeFromSlice>::decode_from_slice(&encoded)
            .expect("decode option");
        assert_eq!(used, encoded.len());
        decoded
    };
    assert_eq!(decoded, payload);
}
#[test]
fn payload_without_padding_preserves_aligned_slice() {
    let payload = vec![0xAA, 0xBB, 0xCC, 0xDD];
    let view =
        payload_without_leading_padding(payload.as_slice(), payload.len(), 0..=0).expect("aligned");
    assert_eq!(view, payload.as_slice());
}
#[test]
fn payload_without_padding_trims_alignment_prefix() {
    let padded = vec![0, 0, 0, 1, 2, 3, 4];
    let view =
        payload_without_leading_padding(&padded, 4, 0..=3).expect("padding trimmed successfully");
    assert_eq!(view, &padded[3..]);
}
#[test]
fn payload_without_padding_rejects_nonzero_prefix() {
    let padded = vec![1, 0, 0, 1, 2, 3, 4];
    let err = payload_without_leading_padding(&padded, 4, 0..=3)
        .expect_err("nonzero padding should be rejected");
    assert!(matches!(err, Error::LengthMismatch));
}
#[test]
fn payload_without_padding_exact_accepts_expected_padding() {
    let padded = vec![0, 0, 0xAA, 0xBB];
    let view =
        payload_without_leading_padding(&padded, 2, 2..=2).expect("exact padding should trim");
    assert_eq!(view, &padded[2..]);
    for expected in [1, 3] {
        assert!(matches!(
            payload_without_leading_padding(&padded, 2, expected..=expected),
            Err(Error::LengthMismatch)
        ));
    }
}
#[test]
fn payload_without_padding_exact_rejects_nonzero_padding() {
    let padded = vec![1, 0, 0xAA, 0xBB];
    let err = payload_without_leading_padding(&padded, 2, 2..=2)
        .expect_err("nonzero padding should be rejected");
    assert!(matches!(err, Error::LengthMismatch));
}
#[test]
fn payload_without_padding_rejects_short_slice() {
    let data = vec![1, 2];
    let err = payload_without_leading_padding(&data, 3, 0..=0).expect_err("length mismatch");
    assert!(matches!(err, Error::LengthMismatch));
}
#[test]
fn payload_without_padding_rejects_excess_prefix() {
    let payload = vec![9u8, 8, 7, 6];
    let padded = vec![0u8; 8];
    let mut with_prefix = Vec::new();
    with_prefix.extend_from_slice(&padded);
    with_prefix.extend_from_slice(&payload);
    let err = payload_without_leading_padding(&with_prefix, payload.len(), 0..=4)
        .expect_err("excess padding should be rejected");
    assert!(matches!(err, Error::LengthMismatch));
}
#[test]
fn from_bytes_rejects_excess_padding() {
    let value: u64 = 0x1122_3344_5566_7788;
    let bytes = to_bytes(&value).expect("encode header-framed payload");
    let insert_at = Header::SIZE + payload_alignment_padding_for::<u64>();
    let mut mutated = Vec::with_capacity(bytes.len() + 2);
    mutated.extend_from_slice(&bytes[..insert_at]);
    mutated.extend_from_slice(&[0u8; 2]); // extra padding beyond alignment
    mutated.extend_from_slice(&bytes[insert_at..]);
    let result = from_bytes::<u64>(&mutated);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn decode_from_bytes_rejects_excess_padding() {
    let value: u64 = 0x1122_3344_5566_7788;
    let bytes = to_bytes(&value).expect("encode header-framed payload");
    let insert_at = Header::SIZE + payload_alignment_padding_for::<u64>();
    let mut mutated = Vec::with_capacity(bytes.len() + 2);
    mutated.extend_from_slice(&bytes[..insert_at]);
    mutated.extend_from_slice(&[0u8; 2]); // extra padding beyond alignment
    mutated.extend_from_slice(&bytes[insert_at..]);
    let result = crate::decode_from_bytes::<u64>(&mutated);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn from_bytes_rejects_trailing_bytes() {
    let value: u64 = 0xCAFEBABE_DEADBEEF;
    let mut bytes = to_bytes(&value).expect("encode header-framed payload");
    bytes.push(0);
    let result = from_bytes::<u64>(&bytes);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn from_bytes_rejects_reserved_layout_flag() {
    reset_decode_state();
    let value: u64 = 0xABCD_EF01_2345_6789;
    let mut bytes = to_bytes(&value).expect("encode header-framed payload");
    bytes[Header::SIZE - 1] = 0x20;
    let result = from_bytes::<u64>(&bytes);
    assert!(matches!(
        result,
        Err(Error::UnsupportedFeature("layout flag"))
    ));
    reset_decode_state();
}
#[test]
fn owned_plain_frame_charges_only_the_validated_payload_once() {
    let frame = crate::encode_canonical(&37_u64).unwrap();
    let mut corrupt = frame.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    with_decode_limits_scope(DecodeLimits::new(64, 64, 64, 8, 4), || {
        assert!(matches!(
            from_compressed_bytes::<u64>(&corrupt),
            Err(Error::ChecksumMismatch)
        ));
        let owned = from_compressed_bytes::<u64>(&frame).unwrap();
        assert_eq!(owned.try_deserialize().unwrap(), 37);
        assert_eq!(
            from_bytes::<u64>(&frame)
                .unwrap()
                .try_deserialize()
                .unwrap(),
            37
        );
        assert!(matches!(
            reserve_decode_allocation(1),
            Err(Error::TotalAllocationExceeded {
                attempted: 9,
                limit: 8
            })
        ));
    });
}

#[test]
fn owned_plain_frame_refuses_before_copy_under_a_short_enclosing_budget() {
    let frame = crate::encode_canonical(&37_u64).unwrap();
    with_decode_limits_scope(DecodeLimits::new(64, 64, 64, 7, 4), || {
        let refusal = classify_decode_attempt(|| from_compressed_bytes::<u64>(&frame).map(drop))
            .expect_err("the owned payload needs eight bytes");
        assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(
            refusal.error().decode_resource_error(),
            Some(DecodeResourceError::TotalAllocationExceeded {
                attempted: 8,
                limit: 7
            })
        );
    });
}

#[test]
fn from_compressed_bytes_rejects_trailing_bytes() {
    let value: u64 = 0x1111_2222_3333_4444;
    let mut bytes = to_bytes(&value).expect("encode header-framed payload");
    bytes.push(0);
    let result = from_compressed_bytes::<u64>(&bytes);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[cfg(feature = "compression")]
#[test]
fn from_compressed_bytes_rejects_trailing_compressed_bytes() {
    let value = vec![0u8; 64];
    let mut bytes =
        to_compressed_bytes(&value, Some(CompressionConfig::default())).expect("encode");
    bytes.extend_from_slice(&[0xAA, 0xBB]);
    let result = from_compressed_bytes::<Vec<u8>>(&bytes);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn from_compressed_bytes_accepts_aligned_padding() {
    let value: u64 = 0xDEAD_BEEF_DEAD_BEEFu64;
    let bytes = to_compressed_bytes(&value, None).expect("encode compressed payload");
    let archived = from_compressed_bytes::<u64>(&bytes).expect("decode compressed payload");
    let decoded = archived.deserialize();
    assert_eq!(decoded, value);
}
#[cfg(feature = "compression")]
#[test]
fn from_compressed_bytes_rejects_length_mismatch() {
    let value = vec![0u8; 64];
    let mut bytes =
        to_compressed_bytes(&value, Some(CompressionConfig::default())).expect("encode");
    let len_offset = 4 + 1 + 1 + 16 + 1;
    let mut len_bytes = [0u8; 8];
    len_bytes.copy_from_slice(&bytes[len_offset..len_offset + 8]);
    let len = u64::from_le_bytes(len_bytes);
    let new_len = len.saturating_sub(1);
    bytes[len_offset..len_offset + 8].copy_from_slice(&new_len.to_le_bytes());
    let result = from_compressed_bytes::<Vec<u8>>(&bytes);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[allow(dead_code)]
#[repr(align(64))]
struct Align64(u8);
#[test]
fn archived_box_owns_payload_without_realignment() {
    let payload = vec![0xAA];
    let address = payload.as_ptr() as usize;
    let archived = ArchivedBox::<Align64>::from_payload(payload, [0; 16], 0);
    let ptr = archived.archived() as *const Archived<Align64> as usize;
    assert_eq!(ptr, address, "the owned payload is used in place");
    assert_eq!(archived.bytes(), &[0xAA]);
    let empty = ArchivedBox::<Align64>::from_payload(Vec::new(), [0; 16], 0);
    assert!(empty.bytes().is_empty());
    assert_eq!(
        empty.archived() as *const Archived<Align64> as usize,
        empty_marker_ptr().addr(),
        "an empty payload has the shared empty marker"
    );
}
#[test]
fn write_bare_frame_with_header_flags_matches_vec_framer() {
    reset_decode_state();
    let value = vec![9u32, 8, 7, 6];
    let (bare, flags) = crate::codec::encode_with_header_flags(&value);
    let expected =
        frame_bare_with_header_flags::<Vec<u32>>(&bare, flags).expect("frame payload into vec");
    let mut actual = Vec::new();
    write_bare_frame_with_header_flags::<Vec<u32>, _>(&mut actual, &bare, flags)
        .expect("frame payload into writer");
    assert_eq!(actual, expected);
}
#[test]
fn frame_current_payload_preserves_active_flags() {
    reset_decode_state();
    let value = vec![5u64, 6, 7, 8];
    let bytes = to_bytes(&value).expect("encode value");
    let original_flags = bytes[Header::SIZE - 1];
    let archived = from_bytes::<Vec<u64>>(&bytes).expect("decode header-framed payload");
    // Validating a frame installs no context; decoding it does, for its duration.
    assert!(matches!(
        frame_current_payload_with_default_header::<Vec<u64>>(),
        Err(Error::MissingPayloadContext)
    ));
    let reframed = with_payload_ctx_schema_and_flags(
        archived.bytes(),
        archived.schema(),
        archived.flags(),
        frame_current_payload_with_default_header::<Vec<u64>>,
    )
    .expect("reframe current payload");
    let mut cursor = std::io::Cursor::new(&reframed);
    let header = Header::read(&mut cursor).expect("read reframed header");
    assert_eq!(header.flags, original_flags);
    reset_decode_state();
}
#[test]
fn frame_current_payload_requires_negotiated_flags() {
    reset_decode_state();
    let bytes = vec![0u8; 8];
    let _ctx = PayloadCtxGuard::enter(&bytes);
    let err = frame_current_payload_with_default_header::<Vec<u8>>()
        .expect_err("payload context without flags should fail");
    matches!(err, Error::MissingLayoutFlags);
}
#[test]
fn encode_with_header_flags_exposes_explicit_layout() {
    reset_decode_state();
    let value = vec![5u64, 6, 7];
    let (bare, flags) = crate::codec::encode_with_header_flags(&value);
    let framed = frame_bare_with_header_flags::<Vec<u64>>(&bare, flags)
        .expect("frame payload with explicit flags");
    let mut cursor = std::io::Cursor::new(&framed);
    let header = Header::read(&mut cursor).expect("read header");
    assert_eq!(header.flags, flags);
}
#[test]
fn encode_with_header_flags_respects_decode_guard() {
    reset_decode_state();
    let _guard = DecodeFlagsGuard::enter(0);
    let value = vec![1u32, 2, 3, 4];
    let (_payload, flags) = crate::codec::encode_with_header_flags(&value);
    assert_eq!(flags, 0);
    reset_decode_state();
}
#[test]
fn read_len_readers_honor_compact_flags() {
    let flags = header_flags::COMPACT_LEN;
    let mut bytes = Vec::new();
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        write_len_to_vec(&mut bytes, 3);
    }
    bytes.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        let (len_slice, hdr_slice) = read_len_dyn_slice(&bytes).expect("slice length header");
        assert_eq!(len_slice, 3);
        assert_eq!(hdr_slice, 1, "varint header should consume one byte");
    }
    // Both minor-0 layouts have fixed-width sequence counts.
    let mut seq_fixed = Vec::new();
    seq_fixed.extend_from_slice(&3u64.to_le_bytes());
    seq_fixed.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
    for seq_flags in [0, header_flags::COMPACT_LEN] {
        let _guard = DecodeFlagsGuard::enter(seq_flags);
        let (seq_len_slice, seq_hdr_slice) =
            read_seq_len_slice(&seq_fixed).expect("sequence len slice");
        assert_eq!(seq_len_slice, 3);
        assert_eq!(seq_hdr_slice, 8);
        let _seq_payload = PayloadCtxGuard::enter(&seq_fixed);
        let slice = payload_slice(Archived::<()>::start_of(&seq_fixed)).expect("sequence payload");
        let (seq_len_marker, seq_hdr_marker) =
            read_seq_len_slice(slice).expect("sequence len marker");
        assert_eq!(seq_len_marker, 3);
        assert_eq!(seq_hdr_marker, 8);
    }
}
#[test]
fn decode_flags_guard_clears_state_between_payloads() {
    reset_decode_state();
    {
        let _compact = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
        assert!(decode_flags_active());
        assert_eq!(get_decode_flags(), header_flags::COMPACT_LEN);
        assert!(use_compact_len());
    }
    assert!(!decode_flags_active());
    assert_eq!(get_decode_flags(), 0);
    assert!(
        use_compact_len(),
        "without an explicit guard, helpers use the V1 default layout"
    );
    {
        let _neutral = DecodeFlagsGuard::enter(0);
        assert!(decode_flags_active());
        assert_eq!(get_decode_flags(), 0);
        assert!(!use_compact_len());
    }
    reset_decode_state();
}
#[test]
fn decode_flags_guard_overrides_active_payload_context() {
    reset_decode_state();
    let payload = [0_u8; 8];
    let _ctx = PayloadCtxGuard::enter_with_flags(&payload, header_flags::COMPACT_LEN);
    assert_eq!(
        current_decode_flags_effective(),
        Some(header_flags::COMPACT_LEN)
    );
    {
        let _neutral = DecodeFlagsGuard::enter(0);
        assert_eq!(current_decode_flags_effective(), Some(0));
        assert!(!use_compact_len());
        let _nested = PayloadCtxGuard::enter(&payload);
        assert_eq!(current_decode_flags_effective(), Some(0));
        assert!(
            !use_compact_len(),
            "a nested payload must not restore stale outer layout flags"
        );
    }
    reset_decode_state();
}
#[derive(
    Debug,
    PartialEq,
    iroha_schema::IntoSchema,
    NoritoSerialize,
    NoritoDeserialize,
    crate::NoritoSchema,
)]
#[norito_schema(name = "norito.test.core.tests.StringAndNumber")]
struct StringAndNumber {
    first: String,
    second: u64,
}
#[test]
fn canonical_string_field_preserves_following_values() {
    let input = StringAndNumber {
        first: String::from("hello world"),
        second: 0xDEADBEEFCAFEBABE,
    };
    let bytes = crate::to_bytes(&input).expect("encode struct");
    let archived = crate::from_bytes::<StringAndNumber>(&bytes).expect("decode struct");
    let decoded = archived.deserialize();
    assert_eq!(decoded, input);
}
#[test]
fn archive_marker_accepts_short_valid_variable_payload() {
    let input = String::from("ok");
    let bytes = to_bytes(&input).expect("encode short string");
    let archived = from_bytes::<String>(&bytes).expect("validate short string frame");
    let decoded = archived
        .try_deserialize()
        .expect("decode bounded short string payload");
    assert_eq!(decoded, input);
}
#[test]
fn archive_marker_defers_fixed_payload_bounds_to_fallible_decode() {
    let bytes = frame_bare_with_header_flags::<u64>(&[0_u8; 7], 0)
        .expect("frame deliberately truncated fixed payload");
    let archived =
        from_bytes::<u64>(&bytes).expect("frame validation must not reinterpret payload bytes");
    assert!(matches!(
        archived.try_deserialize(),
        Err(Error::LengthMismatch)
    ));
}
#[test]
fn primitive_roundtrip() {
    let value: u32 = 42;
    let bytes = to_bytes(&value).unwrap();
    let decoded: u32 = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
}
#[test]
fn signed_primitive_roundtrip() {
    let value: i64 = -42;
    let bytes = to_bytes(&value).unwrap();
    let decoded: i64 = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
}
#[test]
fn map_entry_visitor_decodes_exact_key_and_value_windows() {
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let mut bytes = Vec::new();
        write_seq_len(&mut bytes, 1).unwrap();
        for field in [[2, 3], [10, 11]] {
            write_len(&mut bytes, 2).unwrap();
            bytes.extend_from_slice(&field);
        }
        let end = bytes.len();
        bytes.push(0xff);
        let mut entries = Vec::new();
        let result = decode_map_entries::<u16, u16, _>(&bytes, |key, value| {
            entries.push((key.to_le_bytes(), value.to_le_bytes()));
            Ok(())
        });
        assert_eq!(result.unwrap(), (1, end));
        assert_eq!(entries, [([2, 3], [10, 11])]);

        for truncated in 0..end {
            let result = decode_map_entries::<u16, u16, _>(&bytes[..truncated], |_, _| {
                panic!("cannot emit a partial entry")
            });
            assert!(matches!(result, Err(Error::LengthMismatch)));
        }
    }
}
#[test]
fn collection_decoders_handle_u8_element_sequences_directly() {
    use std::collections::{BTreeSet, BinaryHeap, HashSet, LinkedList, VecDeque};
    reset_decode_state();
    let deque = VecDeque::from([1_u8, 2, 3]);
    let mut deque_bytes = Vec::new();
    serialize_to_buffer(&deque, &mut deque_bytes).expect("serialize vecdeque");
    assert!(
        deque_bytes.len() > 8 + deque.len(),
        "VecDeque<u8> uses per-element sequence framing"
    );
    let (decoded_deque, used) = <VecDeque<u8> as DecodeFromSlice>::decode_from_slice(&deque_bytes)
        .expect("decode vecdeque");
    assert_eq!(used, deque_bytes.len());
    assert_eq!(decoded_deque, deque);
    let list = LinkedList::from([4_u8, 5, 6]);
    let mut list_bytes = Vec::new();
    serialize_to_buffer(&list, &mut list_bytes).expect("serialize linked list");
    let (decoded_list, used) = <LinkedList<u8> as DecodeFromSlice>::decode_from_slice(&list_bytes)
        .expect("decode linked list");
    assert_eq!(used, list_bytes.len());
    assert_eq!(decoded_list, list);
    let heap = BinaryHeap::from([7_u8, 8, 9]);
    let mut heap_bytes = Vec::new();
    serialize_to_buffer(&heap, &mut heap_bytes).expect("serialize heap");
    let (decoded_heap, used) =
        <BinaryHeap<u8> as DecodeFromSlice>::decode_from_slice(&heap_bytes).expect("decode heap");
    assert_eq!(used, heap_bytes.len());
    assert_eq!(decoded_heap.into_sorted_vec(), heap.into_sorted_vec());
    let btree = BTreeSet::from([10_u8, 11, 12]);
    let mut btree_bytes = Vec::new();
    serialize_to_buffer(&btree, &mut btree_bytes).expect("serialize btree set");
    let (decoded_btree, used) = <BTreeSet<u8> as DecodeFromSlice>::decode_from_slice(&btree_bytes)
        .expect("decode btree set");
    assert_eq!(used, btree_bytes.len());
    assert_eq!(decoded_btree, btree);
    let hash = HashSet::from([13_u8, 14, 15]);
    let mut hash_bytes = Vec::new();
    serialize_to_buffer(&hash, &mut hash_bytes).expect("serialize hash set");
    let (decoded_hash, used) =
        <HashSet<u8> as DecodeFromSlice>::decode_from_slice(&hash_bytes).expect("decode hash set");
    assert_eq!(used, hash_bytes.len());
    assert_eq!(decoded_hash, hash);
    reset_decode_state();
}
#[test]
fn collection_and_map_encoded_lengths_match_payloads() {
    use std::collections::{
        BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, LinkedList, VecDeque,
    };
    fn assert_lengths<T: NoritoSerialize>(value: &T) {
        let mut bytes = Vec::new();
        serialize_to_buffer(value, &mut bytes).expect("serialize value");
        assert_eq!(value.encoded_len_hint(), Some(bytes.len()));
        assert_eq!(value.encoded_len_exact(), Some(bytes.len()));
    }
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _layout = DecodeFlagsGuard::enter(flags);
        assert_lengths(&VecDeque::from([1_u16, 2, 3]));
        assert_lengths(&LinkedList::from([4_u16, 5, 6]));
        assert_lengths(&BinaryHeap::from([7_u16, 8, 9]));
        assert_lengths(&BTreeSet::from([10_u16, 11, 12]));
        assert_lengths(&HashSet::from([13_u16, 14, 15]));
        assert_lengths(&BTreeMap::from([(1_u16, 2_u32), (3, 4)]));
        assert_lengths(&HashMap::from([(5_u16, 6_u32), (7, 8)]));
        assert_lengths(&[1_u8; 128]);
        assert_lengths(&[1_u16; 128]);
        for len in [0, 127, 128, 256] {
            let bytes = vec![7_u8; len];
            assert_lengths(&bytes);
            assert_lengths(&VecDeque::from(bytes));
        }
    }
}

#[test]
fn a_child_hint_never_becomes_an_exact_collection_size() {
    struct HintOnly;
    impl SerializePayload for HintOnly {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            7u8.serialize(writer)
        }
        fn encoded_len_hint(&self) -> Option<usize> {
            Some(1)
        }
    }
    fn check(value: &dyn SerializePayload) {
        assert_eq!(
            value.encoded_len_hint(),
            Some(encoded_payload_len(value).unwrap())
        );
        assert_eq!(value.encoded_len_exact(), None);
    }
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let _layout = DecodeFlagsGuard::enter(flags);
        check(&[HintOnly]);
        check(&vec![HintOnly]);
        check(&BTreeMap::from([(4u8, HintOnly)]));
        check(&(Some(Box::new(HintOnly)), Result::<u8, _>::Err(HintOnly)));
    }
}
#[test]
fn array_and_tuple_serialization_use_compact_element_lengths() {
    let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let array = [5_u8, 7];
    let mut array_bytes = Vec::new();
    serialize_to_buffer(&array, &mut array_bytes).expect("serialize array");
    assert_eq!(array_bytes, [1, 5, 1, 7]);
    assert_eq!(array.encoded_len_hint(), Some(array_bytes.len()));
    assert_eq!(array.encoded_len_exact(), Some(array_bytes.len()));
    let mut tuple_bytes = Vec::new();
    let tuple = (5_u8, 7_u8);
    serialize_to_buffer(&tuple, &mut tuple_bytes).expect("serialize tuple");
    assert_eq!(tuple_bytes, [1, 5, 1, 7]);
    assert_eq!(tuple.encoded_len_hint(), Some(tuple_bytes.len()));
    assert_eq!(tuple.encoded_len_exact(), Some(tuple_bytes.len()));
    reset_decode_state();
}
#[test]
fn tuple_serialization_preserves_explicit_flags_in_nested_containers() {
    type NestedTuple = (Vec<Vec<u16>>, Vec<String>);

    fn serialize(value: &dyn SerializePayload) -> Vec<u8> {
        let mut bytes = Vec::new();
        serialize_to_buffer(value, &mut bytes).expect("serialize nested tuple fixture");
        bytes
    }

    let value: NestedTuple = (
        vec![vec![0x0102, 0x0304], vec![0x0506]],
        vec![String::from("alpha"), String::from("beta")],
    );

    reset_decode_state();
    let default_payload = serialize(&value);
    reset_decode_state();
    let explicit_default_payload = {
        let _guard = DecodeFlagsGuard::enter(default_encode_flags());
        serialize(&value)
    };
    assert_eq!(
        default_payload, explicit_default_payload,
        "an absent layout override must retain the canonical default bytes"
    );

    for flags in [0, header_flags::COMPACT_LEN] {
        reset_decode_state();
        let (tuple_payload, expected_payload) = {
            let _guard = DecodeFlagsGuard::enter(flags);
            assert_eq!(effective_layout_flags(), flags);

            let first = serialize(&value.0);
            let second = serialize(&value.1);
            let tuple_payload = serialize(&value);
            assert_eq!(value.encoded_len_hint(), Some(tuple_payload.len()));
            assert_eq!(value.encoded_len_exact(), Some(tuple_payload.len()));

            let mut expected = Vec::new();
            write_len_to_vec_with_flags(&mut expected, first.len() as u64, flags);
            expected.extend_from_slice(&first);
            write_len_to_vec_with_flags(&mut expected, second.len() as u64, flags);
            expected.extend_from_slice(&second);
            (tuple_payload, expected)
        };
        assert_eq!(
            tuple_payload, expected_payload,
            "tuple fields changed the explicit nested layout for flags 0x{flags:02x}"
        );

        let frame = frame_bare_with_header_flags::<NestedTuple>(&tuple_payload, flags)
            .expect("frame nested tuple with its explicit flags");
        let archived = from_bytes::<NestedTuple>(&frame)
            .expect("validate nested tuple frame with its explicit flags");
        let decoded = archived
            .try_deserialize()
            .expect("decode nested tuple with its explicit flags");
        assert_eq!(decoded, value, "roundtrip changed flags 0x{flags:02x}");
    }
    reset_decode_state();
}
// These fixtures fit in one varint byte. Construct the expected payloads
// independently of the serializer and its length helpers.
fn short_field(layout: WireLayout, body: &[u8]) -> Vec<u8> {
    assert!(body.len() < 128);
    let mut bytes = match layout {
        WireLayout::Fixed => (body.len() as u64).to_le_bytes().to_vec(),
        WireLayout::Compact | WireLayout::Dense => vec![body.len() as u8],
    };
    bytes.extend_from_slice(body);
    bytes
}

#[track_caller]
fn assert_payload_lengths(value: &dyn SerializePayload, expected: &[u8]) {
    let mut bytes = Vec::new();
    serialize_to_buffer(value, &mut bytes).unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(value.encoded_len_hint(), Some(bytes.len()));
    assert_eq!(value.encoded_len_exact(), Some(bytes.len()));
}

#[test]
fn string_and_result_lengths_match_all_layouts() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _guard = WireLayoutGuard::enter(layout);
        let text = short_field(layout, b"ok");
        assert_payload_lengths(&String::from("ok"), &text);
        assert_payload_lengths(&"ok", &text);
        assert_payload_lengths(&Cow::Borrowed("ok"), &text);
        assert_payload_lengths(&Cow::<str>::Owned(String::from("ok")), &text);
        assert_payload_lengths(&Box::<str>::from("ok"), &text);

        // Box<str> is the string itself. Box<String>, Rc and Arc frame a child.
        let child = short_field(layout, &text);
        assert_payload_lengths(&Box::new(String::from("ok")), &child);
        assert_payload_lengths(&Rc::new(String::from("ok")), &child);
        assert_payload_lengths(&Arc::new(String::from("ok")), &child);

        let tagged = |tag, body: &[u8]| [&[tag][..], body].concat();
        let error = short_field(layout, &short_field(layout, b"no"));
        assert_payload_lengths(&Some(String::from("ok")), &tagged(1, &child));
        assert_payload_lengths(&None::<String>, &[0]);
        assert_payload_lengths(&Ok::<_, String>(String::from("ok")), &tagged(0, &child));
        assert_payload_lengths(&Err::<String, _>(String::from("no")), &tagged(1, &error));
    }
}

#[test]
fn cell_lengths_follow_the_current_payload_and_layout() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _guard = WireLayoutGuard::enter(layout);
        let number = Cell::new(None::<u32>);
        assert_payload_lengths(&number, &[0]);
        number.set(Some(42));
        let mut expected = vec![1];
        expected.extend(short_field(layout, &42_u32.to_le_bytes()));
        assert_payload_lengths(&number, &expected);

        let text = Cell::new("");
        assert_payload_lengths(&text, &short_field(layout, b""));
        text.set("雪");
        assert_payload_lengths(&text, &short_field(layout, "雪".as_bytes()));
    }
}

#[test]
fn cell_preserves_unknown_payload_lengths() {
    #[derive(Clone, Copy)]
    struct Unhinted(u32);
    impl SerializePayload for Unhinted {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            self.0.serialize(writer)
        }
    }

    let cell = Cell::new(Unhinted(42));
    assert_eq!(cell.encoded_len_hint(), None);
    assert_eq!(cell.encoded_len_exact(), None);
}

#[test]
fn archived_cow_borrows_text_and_preserves_typed_errors() {
    fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, Error> {
        with_payload_ctx(bytes, || Cow::try_deserialize(Archived::start_of(bytes)))
    }

    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _guard = WireLayoutGuard::enter(layout);
        let bytes = short_field(layout, "雪".as_bytes());
        let value = decode(&bytes).unwrap();
        assert!(matches!(value, Cow::Borrowed("雪")));
        assert_eq!(value.as_ptr(), bytes[bytes.len() - "雪".len()..].as_ptr());

        assert!(matches!(
            decode(&bytes[..bytes.len() - 1]),
            Err(Error::LengthMismatch)
        ));
        assert!(matches!(
            decode(&short_field(layout, &[0xff])),
            Err(Error::InvalidUtf8)
        ));
        let limits = DecodeLimits::new(8, 2, 8, 8, 8);
        assert!(matches!(
            with_decode_limits(limits, || decode(&bytes)),
            Err(Error::FieldLengthExceeded {
                length: 3,
                limit: 2
            })
        ));
    }
}

#[test]
fn float_roundtrip() {
    let f32_val: f32 = 3.5;
    let bytes = to_bytes(&f32_val).unwrap();
    let decoded: f32 = decode_from_bytes(&bytes).unwrap();
    assert_eq!(f32_val, decoded);
    let f64_val: f64 = -2.25;
    let bytes = to_bytes(&f64_val).unwrap();
    let decoded: f64 = decode_from_bytes(&bytes).unwrap();
    assert_eq!(f64_val, decoded);
}

#[test]
fn exact_vec_uses_precharged_storage_and_reports_capacity_overflow() {
    let bytes = size_of::<[u32; 3]>();
    let (_, usage) = with_decode_limits_measured(DecodeLimits::new(0, 0, 0, bytes, 1), || {
        reserve_decode_allocation(bytes).unwrap();
        let values = try_exact_vec::<u32>(3).unwrap();
        assert!(values.is_empty());
        assert_eq!(values.capacity(), 3);
        assert_eq!(try_exact_vec::<u32>(0).unwrap().capacity(), 0);
        assert_eq!(try_exact_vec::<()>(3).unwrap().capacity(), usize::MAX);
        assert!(matches!(
            try_exact_vec::<u8>(usize::MAX),
            Err(Error::AllocationFailed { bytes }) if bytes == limit_to_u64(usize::MAX)
        ));
    });
    assert_eq!(usage.total_allocated_bytes(), bytes);
}

#[test]
fn owned_string_charges_only_the_validated_payload_and_keeps_exact_capacity() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for text in ["", "a", "東京🦀"] {
            let mut bytes = Vec::new();
            serialize_to_buffer(&text, &mut bytes).unwrap();
            let limits = DecodeLimits::new(0, text.len(), 0, text.len(), 1);
            let (result, usage) =
                with_decode_limits_measured(limits, || String::decode_from_slice(&bytes));
            let (owned, used) = result.unwrap();
            assert_eq!(used, bytes.len());
            assert_eq!(owned, text);
            assert_eq!(owned.capacity(), text.len());
            assert_eq!(usage.total_allocated_bytes(), text.len());
        }
    }
}

#[test]
fn string_roundtrip() {
    let value = String::from("norito");
    let bytes = to_bytes(&value).unwrap();
    let decoded: String = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
}
#[test]
fn box_roundtrip() {
    let value: Box<u32> = Box::new(41);
    let bytes = to_bytes(&value).unwrap();
    let archived = from_bytes::<Box<u32>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(value, decoded);
    let str_box: Box<String> = Box::new("boxed".into());
    let bytes = to_bytes(&str_box).unwrap();
    let archived = from_bytes::<Box<String>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(str_box, decoded);
}
#[test]
fn rc_roundtrip() {
    let value: Rc<u32> = Rc::new(7);
    let bytes = to_bytes(&value).unwrap();
    let archived = from_bytes::<Rc<u32>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(value, decoded);
    let str_rc: Rc<String> = Rc::new(String::from("shared"));
    let bytes = to_bytes(&str_rc).unwrap();
    let archived = from_bytes::<Rc<String>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(str_rc, decoded);
}
#[test]
fn arc_roundtrip() {
    let value: Arc<u32> = Arc::new(99);
    let bytes = to_bytes(&value).unwrap();
    let archived = from_bytes::<Arc<u32>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(value, decoded);
    let str_arc: Arc<String> = Arc::new(String::from("threads"));
    let bytes = to_bytes(&str_arc).unwrap();
    let archived = from_bytes::<Arc<String>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(str_arc, decoded);
}
#[test]
fn option_roundtrip() {
    let value = Some(5u32);
    let bytes = to_bytes(&value).unwrap();
    let decoded: Option<u32> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
    let none: Option<u32> = None;
    let bytes = to_bytes(&none).unwrap();
    let decoded: Option<u32> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(none, decoded);
    let str_some: Option<String> = Some("abc".into());
    let bytes = to_bytes(&str_some).unwrap();
    let decoded: Option<String> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(str_some, decoded);
    let str_none: Option<String> = None;
    let bytes = to_bytes(&str_none).unwrap();
    let decoded: Option<String> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(str_none, decoded);
}
#[test]
fn vec_roundtrip() {
    let value = vec![1u32, 2, 3];
    let bytes = to_bytes(&value).unwrap();
    let decoded: Vec<u32> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
}
#[test]
fn decode_from_slice_vec_u32() {
    // Length-prefixed Vec<T> payload: [len:u64] then `[len][element]` per element.
    let elems = [1u32, 2, 3];
    for flags in [0, header_flags::COMPACT_LEN] {
        reset_decode_state();
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut buf = Vec::new();
        buf.extend_from_slice(&(elems.len() as u64).to_le_bytes());
        for &e in &elems {
            let mut eb = Vec::new();
            serialize_to_buffer(&e, &mut eb).unwrap();
            write_len_to_vec_with_flags(&mut buf, eb.len() as u64, flags);
            buf.extend_from_slice(&eb);
        }
        let (out, used) = <Vec<u32> as DecodeFromSlice>::decode_from_slice(&buf).unwrap();
        assert_eq!(out, elems, "flags 0x{flags:02x}");
        assert_eq!(used, buf.len(), "flags 0x{flags:02x}");
    }
    reset_decode_state();
}
#[test]
fn vec_header_is_u64() {
    use crate::core::header_flags;
    let value = vec![42u8; 3];
    for flags in [0, header_flags::COMPACT_LEN] {
        reset_decode_state();
        let guard = DecodeFlagsGuard::enter(flags);
        let bytes = encode_adaptive(&value);
        drop(guard);
        assert!(bytes.len() >= 8);
        let mut hdr = [0u8; 8];
        hdr.copy_from_slice(&bytes[..8]);
        let reported = u64::from_le_bytes(hdr);
        assert_eq!(reported as usize, value.len(), "flags 0x{flags:02x}");
    }
    reset_decode_state();
}
#[test]
fn decode_from_slice_option_and_result() {
    // Use compact-len for these slice-based decodes since we encode lengths via `write_len`.
    set_decode_flags(header_flags::COMPACT_LEN);
    clear_payload_ctx();
    // Option::Some(String)
    let s = String::from("ok");
    let mut sbuf = Vec::new();
    serialize_to_buffer(&s, &mut sbuf).unwrap();
    let mut obuf = Vec::new();
    obuf.push(1u8); // tag
    crate::core::write_len(&mut obuf, sbuf.len() as u64).unwrap();
    obuf.extend_from_slice(&sbuf);
    let (oval, used) = <Option<String> as DecodeFromSlice>::decode_from_slice(&obuf).unwrap();
    assert_eq!(oval, Some(s));
    assert_eq!(used, obuf.len());
    // Result::Err(String)
    let e = String::from("err");
    let mut ebuf = Vec::new();
    serialize_to_buffer(&e, &mut ebuf).unwrap();
    let mut rbuf = Vec::new();
    rbuf.push(1u8); // Err tag
    crate::core::write_len(&mut rbuf, ebuf.len() as u64).unwrap();
    rbuf.extend_from_slice(&ebuf);
    let (rval, used) =
        <Result<String, String> as DecodeFromSlice>::decode_from_slice(&rbuf).unwrap();
    assert_eq!(rval, Err(String::from("err")));
    assert_eq!(used, rbuf.len());
    reset_decode_state();
}
#[test]
fn decode_from_slice_borrowed_bytes() {
    set_decode_flags(header_flags::COMPACT_LEN);
    let payload = b"bytes";
    let mut buf = Vec::new();
    crate::core::write_seq_len(&mut buf, payload.len() as u64).unwrap();
    buf.extend_from_slice(payload);
    let (out, used) = <&[u8] as DecodeFromSlice>::decode_from_slice(&buf).unwrap();
    assert_eq!(out, &payload[..]);
    assert_eq!(used, buf.len());
    reset_decode_state();
}
#[test]
fn vec_string_roundtrip() {
    let value = vec![String::from("foo"), String::from("bar")];
    let bytes = to_bytes(&value).unwrap();
    let decoded: Vec<String> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(value, decoded);
}
#[test]
fn archived_cast_roundtrip() {
    #[repr(transparent)]
    struct Wrapper(Vec<u32>);
    let value = vec![1u32, 2, 3];
    let bytes = to_bytes(&value).unwrap();
    let archived_vec = from_bytes::<Vec<u32>>(&bytes).unwrap();
    let archived_wrapper: &Archived<Wrapper> = archived_vec.archived().cast::<Wrapper>();
    let archived_vec_again: &Archived<Vec<u32>> = archived_wrapper.cast::<Vec<u32>>();
    let decoded = with_payload_ctx_schema_and_flags(
        archived_vec.bytes(),
        archived_vec.schema(),
        archived_vec.flags(),
        || <Vec<u32> as DeserializePayload>::deserialize(archived_vec_again),
    );
    assert_eq!(value, decoded);
}
#[test]
fn result_string_roundtrip() {
    let ok: Result<String, String> = Ok("ok".into());
    let bytes = to_bytes(&ok).unwrap();
    let decoded: Result<String, String> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(ok, decoded);
    let err: Result<String, String> = Err("err".into());
    let bytes = to_bytes(&err).unwrap();
    let decoded: Result<String, String> = decode_from_bytes(&bytes).unwrap();
    assert_eq!(err, decoded);
}
#[test]
fn view_decode_string_and_vec() {
    let s = String::from("hello");
    let bytes = to_bytes(&s).unwrap();
    let view = from_bytes_view(&bytes).unwrap();
    let decoded: String = view.decode().unwrap();
    assert_eq!(decoded, s);
    let v = vec![1u32, 2, 3, 4];
    let bytes = to_bytes(&v).unwrap();
    let view = from_bytes_view(&bytes).unwrap();
    let decoded: Vec<u32> = view.decode().unwrap();
    assert_eq!(decoded, v);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PayloadContextFingerprint {
    base: usize,
    len: usize,
    schema: Option<[u8; 16]>,
    max_access: usize,
    flags: u8,
    flags_active: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DecodeStateFingerprint {
    flags: u8,
    flags_active: bool,
    payload: Option<PayloadContextFingerprint>,
}
fn decode_state_fingerprint() -> DecodeStateFingerprint {
    DecodeStateFingerprint {
        flags: get_decode_flags(),
        flags_active: decode_flags_active(),
        payload: payload_ctx_state().map(|state| PayloadContextFingerprint {
            base: state.base.addr(),
            len: state.len,
            schema: state.schema,
            max_access: state.max_access,
            flags: state.flags,
            flags_active: state.flags_active,
        }),
    }
}
#[test]
fn archive_view_is_pure_and_scopes_custom_decode_state() {
    reset_decode_state();
    let outer_frame =
        frame_bare_with_header_flags::<u8>(&[0x31], 0).expect("frame outer scalar payload");
    let inner_flags = header_flags::COMPACT_LEN;
    let inner_frame = frame_bare_with_header_flags::<u8>(&[0x42], inner_flags)
        .expect("frame inner scalar payload");
    let ambient_payload = [0xA1, 0xA2, 0xA3];
    let ambient_schema = [0x5A; 16];
    let ambient_flags = default_encode_flags();
    let ambient_guard = PayloadCtxGuard::enter_with_schema_and_flags(
        &ambient_payload,
        ambient_schema,
        ambient_flags,
    );
    let ambient_state = decode_state_fingerprint();
    let outer = from_bytes_view(&outer_frame)
        .expect("view construction must ignore mismatched ambient layout state");
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let inner = from_bytes_view(&inner_frame).expect("construct nested view");
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let decoded = outer
        .decode_exact_with::<u8, u8, _>(|payload| {
            let state = payload_ctx_state().expect("view decode payload context");
            assert_eq!(state.schema, Some(outer.schema()));
            assert_eq!(state.flags, outer.flags());
            Ok((payload[0], payload.len()))
        })
        .expect("decode outer view");
    assert_eq!(decoded, 0x31);
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let error = outer
        .decode_exact_with::<u8, u8, _>(|_| Err(Error::Message("expected failure".to_owned())))
        .expect_err("custom decoder error must propagate");
    assert!(matches!(error, Error::Message(_)));
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let panic = std::panic::catch_unwind(|| {
        let _ = outer.decode_exact_with::<u8, u8, _>(|_| panic!("expected decoder panic"));
    });
    assert!(panic.is_err());
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let nested = outer
        .decode_exact_with::<u8, u8, _>(|outer_payload| {
            let outer_state = decode_state_fingerprint();
            let inner_value = inner.decode_exact_with::<u8, u8, _>(|inner_payload| {
                let state = payload_ctx_state().expect("nested view payload context");
                assert_eq!(state.schema, Some(inner.schema()));
                assert_eq!(state.flags, inner_flags);
                Ok((inner_payload[0], inner_payload.len()))
            })?;
            assert_eq!(decode_state_fingerprint(), outer_state);
            Ok((outer_payload[0] ^ inner_value, outer_payload.len()))
        })
        .expect("decode nested views");
    assert_eq!(nested, 0x31 ^ 0x42);
    assert_eq!(decode_state_fingerprint(), ambient_state);
    let mut corrupted = outer_frame.clone();
    *corrupted.last_mut().expect("payload byte") ^= 0xFF;
    assert!(matches!(
        from_bytes_view(&corrupted),
        Err(Error::ChecksumMismatch)
    ));
    assert_eq!(decode_state_fingerprint(), ambient_state);
    drop(ambient_guard);
    reset_decode_state();
}
#[test]
fn archive_view_construction_does_not_influence_encoding() {
    reset_decode_state();
    let value = vec!["alpha".to_owned(), "beta".to_owned()];
    let canonical = to_bytes(&value).expect("encode canonical baseline");
    let alternate = {
        let _flags = DecodeFlagsGuard::enter(0);
        to_bytes(&value).expect("encode alternate layout")
    };
    assert_ne!(canonical, alternate, "fixture must distinguish layouts");
    let frame =
        frame_bare_with_header_flags::<u8>(&[7], 0).expect("frame non-default-layout scalar");
    let _view = from_bytes_view(&frame).expect("construct pure archive view");
    assert!(!decode_flags_active());
    assert!(payload_ctx_state().is_none());
    assert_eq!(
        to_bytes(&value).expect("encode after view construction"),
        canonical
    );
}
#[derive(Debug)]
struct DecodeBudgetProbe;
impl<'a> DecodeFromSlice<'a> for DecodeBudgetProbe {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        enforce_decode_sequence_length(u64::MAX)?;
        Ok((Self, bytes.len()))
    }
}
#[test]
fn archive_view_decode_installs_payload_derived_resource_limits() {
    let bytes = to_bytes(&0_u8).expect("encode a minimal archive");
    let view = from_bytes_view(&bytes).expect("validate archive framing");
    assert!(matches!(
        view.decode_unchecked::<DecodeBudgetProbe>(),
        Err(Error::SequenceLengthExceeded {
            length: u64::MAX,
            ..
        })
    ));
}
#[test]
fn archive_view_decoders_reject_a_zero_filled_logical_tail() {
    let value = 7_u8;
    let payload = [value, 0];
    let frame = frame_bare_with_header_flags::<u8>(&payload, V1_LAYOUT_FLAGS)
        .expect("frame scalar payload with a zero tail");
    let view = from_bytes_view(&frame).expect("validate tailed frame");
    assert!(matches!(view.decode::<u8>(), Err(Error::LengthMismatch)));
    assert!(matches!(
        view.decode_exact::<u8>(),
        Err(Error::LengthMismatch)
    ));
    assert!(matches!(
        view.decode_unchecked::<u8>(),
        Err(Error::LengthMismatch)
    ));
    assert!(matches!(
        decode_from_bytes::<u8>(&frame),
        Err(Error::LengthMismatch)
    ));
}

#[test]
fn archive_view_rejects_noncanonical_boolean_tags() {
    let frame = frame_bare_with_header_flags::<bool>(&[2], V1_LAYOUT_FLAGS)
        .expect("frame an invalid Boolean tag");
    let view = from_bytes_view(&frame).expect("validate the framed payload");
    assert!(matches!(
        view.decode::<bool>(),
        Err(Error::InvalidTag { .. })
    ));
    assert!(matches!(
        decode_from_bytes::<bool>(&frame),
        Err(Error::InvalidTag { .. })
    ));
}
#[test]
fn header_driven_compact_len_string_decode() {
    // Build a varint-length encoded string payload: len=3, data="abc"
    let mut payload = Vec::new();
    {
        let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
        write_len_to_vec(&mut payload, 3);
    }
    payload.extend_from_slice(b"abc");
    // Compose header with COMPACT_LEN flag set
    let mut bytes = Vec::new();
    let mut header = Header::new(
        norito::schema::identity::frame_hash::<String>(),
        payload.len() as u64,
        crc64(&payload),
    );
    header.flags |= header_flags::COMPACT_LEN;
    header.write(&mut bytes).unwrap();
    bytes.extend_from_slice(&payload);
    let decoded: String = decode_from_bytes(&bytes).unwrap();
    assert_eq!(decoded, "abc");
}
#[test]
fn write_len_marks_compact_len_usage() {
    reset_decode_state();
    let encode_guard = EncodeContextGuard::enter();
    {
        let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
        let mut buf = Vec::new();
        write_len_to_vec(&mut buf, 5);
        assert_eq!(buf, vec![5u8]);
    }
    assert!(
        compact_len_used(),
        "compact-len usage flag must be recorded"
    );
    drop(encode_guard);
    reset_decode_state();
}
#[test]
fn length_prefix_requires_compact_len_flag() {
    reset_decode_state();
    {
        let _guard = DecodeFlagsGuard::enter(0);
        let mut buf = Vec::new();
        write_len_to_vec(&mut buf, 5);
        assert_eq!(buf.len(), 8);
        let (len, used) = read_len_from_slice(&buf).expect("read len");
        assert_eq!(len, 5);
        assert_eq!(used, 8);
        assert_eq!(len_prefix_len(5), 8);
    }
    reset_decode_state();
}
#[test]
fn header_driven_fixed_len_string_decode() {
    // Build a fixed-u64 length encoded string payload with len=3
    let mut payload = Vec::new();
    payload.extend_from_slice(&(3u64.to_le_bytes()));
    payload.extend_from_slice(b"abc");
    // Compose header without COMPACT_LEN flag
    let mut bytes = Vec::new();
    let header = Header::new(
        norito::schema::identity::frame_hash::<String>(),
        payload.len() as u64,
        crc64(&payload),
    );
    header.write(&mut bytes).unwrap();
    bytes.extend_from_slice(&payload);
    let decoded: String = decode_from_bytes(&bytes).unwrap();
    assert_eq!(decoded, "abc");
}
#[test]
fn seq_len_respects_explicit_flags() {
    reset_decode_state();
    let guard = DecodeFlagsGuard::enter(0);
    let mut fixed_len_buf = Vec::new();
    fixed_len_buf.extend_from_slice(&(4u64.to_le_bytes()));
    let (len, used) = read_seq_len_slice(&fixed_len_buf).expect("fallback fixed len");
    assert_eq!(len, 4);
    assert_eq!(used, 8);
    drop(guard);
    reset_decode_state();
}
#[test]
fn strict_safe_read_len_and_decode_from_slice() {
    set_decode_flags(header_flags::COMPACT_LEN);
    let s = "hello-世界";
    let mut buf = Vec::new();
    crate::core::write_len(&mut buf, s.len() as u64).unwrap();
    buf.extend_from_slice(s.as_bytes());
    let (out_s, used) = String::decode_from_slice(&buf).unwrap();
    assert_eq!(out_s, s);
    assert_eq!(used, buf.len());
    let (out_str, used2) = <&str as DecodeFromSlice>::decode_from_slice(&buf).unwrap();
    assert_eq!(out_str, s);
    assert_eq!(used2, buf.len());
    reset_decode_state();
}
#[test]
fn fixed_u64_length_respects_usize_limits() {
    reset_decode_state();
    let _guard = DecodeFlagsGuard::enter(0);
    let overflow = (usize::MAX as u128)
        .checked_add(1)
        .and_then(|value| u64::try_from(value).ok());
    if let Some(len) = overflow {
        let buf = len.to_le_bytes();
        assert!(matches!(
            read_seq_len_slice(&buf),
            Err(Error::LengthMismatch)
        ));
        assert!(matches!(
            read_len_from_slice_with_flags(&buf, 0),
            Err(Error::LengthMismatch)
        ));
    } else {
        let len = 42u64;
        let buf = len.to_le_bytes();
        let (value, used) = read_seq_len_slice(&buf).expect("fixed len");
        assert_eq!(value, 42usize);
        assert_eq!(used, 8);
        let (value, used) = read_len_from_slice_with_flags(&buf, 0).expect("fixed field len");
        assert_eq!(value, 42usize);
        assert_eq!(used, 8);
    }
}
#[test]
fn owned_payload_len_respects_usize_limits() {
    reset_decode_state();
    let guard = DecodeFlagsGuard::enter(0);
    let overflow = (usize::MAX as u128)
        .checked_add(1)
        .and_then(|value| u64::try_from(value).ok());
    if let Some(len) = overflow {
        let mut buf = Vec::new();
        buf.extend_from_slice(&len.to_le_bytes());
        let result = <Box<u8> as DecodeFromSlice>::decode_from_slice(&buf);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    } else {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u64.to_le_bytes());
        buf.push(7);
        let (value, used) =
            <Box<u8> as DecodeFromSlice>::decode_from_slice(&buf).expect("decode box");
        assert_eq!(*value, 7);
        assert_eq!(used, buf.len());
    }
    drop(guard);
    reset_decode_state();
}
#[test]
fn decode_slice_usize_isize_respects_width() {
    let value = 17u64;
    let buf = value.to_le_bytes();
    let (out, used) = <usize as DecodeFromSlice>::decode_from_slice(&buf).expect("usize");
    assert_eq!(out, 17usize);
    assert_eq!(used, 8);
    let value = -9i64;
    let buf = value.to_le_bytes();
    let (out, used) = <isize as DecodeFromSlice>::decode_from_slice(&buf).expect("isize");
    assert_eq!(out, -9isize);
    assert_eq!(used, 8);
    let overflow = (usize::MAX as u128)
        .checked_add(1)
        .and_then(|value| u64::try_from(value).ok());
    if let Some(value) = overflow {
        let buf = value.to_le_bytes();
        let result = <usize as DecodeFromSlice>::decode_from_slice(&buf);
        assert!(matches!(result, Err(Error::LengthMismatch)));
        let value = i64::try_from(value).expect("overflow fits i64");
        let buf = value.to_le_bytes();
        let result = <isize as DecodeFromSlice>::decode_from_slice(&buf);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    }
}
#[test]
fn vec_decode_rejects_impossible_header_sizes() {
    reset_decode_state();
    let _guard = DecodeFlagsGuard::enter(0);
    let len = usize::MAX / 8 + 1;
    let len_u64 = u64::try_from(len).expect("len fits u64");
    let mut buf = Vec::new();
    buf.extend_from_slice(&len_u64.to_le_bytes());
    let result = <Vec<u8> as DecodeFromSlice>::decode_from_slice(&buf);
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn vec_u8_encodes_as_len_plus_raw_bytes() {
    reset_decode_state();
    let value: Vec<u8> = (0..32).collect();
    let payload = encode_adaptive(&value);
    assert_eq!(payload.len(), 8 + value.len());
    let mut len_bytes = [0u8; 8];
    len_bytes.copy_from_slice(&payload[..8]);
    let len = u64::from_le_bytes(len_bytes) as usize;
    assert_eq!(len, value.len());
    assert_eq!(&payload[8..], value.as_slice());
    reset_decode_state();
}
#[test]
fn vec_u8_decode_rejects_len_prefixed_elements() {
    reset_decode_state();
    let guard = DecodeFlagsGuard::enter(0);
    let value: Vec<u8> = vec![1, 2, 3, 4];
    let mut payload = Vec::new();
    payload.extend_from_slice(&(value.len() as u64).to_le_bytes());
    for byte in &value {
        payload.extend_from_slice(&1u64.to_le_bytes());
        payload.push(*byte);
    }
    let result = decode_field_canonical::<Vec<u8>>(&payload);
    assert!(matches!(result, Err(Error::LengthMismatch)));
    drop(guard);
    reset_decode_state();
}
#[test]
fn element_sequence_counts_and_keeps_layout() {
    let items: Vec<Vec<u8>> = vec![vec![1, 2], vec![3], vec![4, 5, 6]];
    for flags in [0, header_flags::COMPACT_LEN] {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut out = Vec::new();
        let mut encoder = Encoder::for_buffer(&mut out);
        write_element_sequence::<Vec<u8>, _>(&mut encoder, items.iter())
            .expect("encode length-prefixed seq");
        let mut expected = (items.len() as u64).to_le_bytes().to_vec();
        for item in &items {
            let mut bytes = Vec::new();
            serialize_to_buffer(item, &mut bytes).expect("encode expected item");
            write_len_to_vec_with_flags(&mut expected, bytes.len() as u64, flags);
            expected.extend_from_slice(&bytes);
        }
        assert_eq!(out, expected, "flags {flags:#04x}");
    }
}
#[test]
fn write_element_slice_matches_length_prefixed_layout() {
    let items = [0x0102_u16, 0x0304_u16, 0x0506_u16];
    for flags in [0, header_flags::COMPACT_LEN] {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut out = Vec::new();
        let mut encoder = Encoder::for_buffer(&mut out);
        write_element_slice(&mut encoder, &items).expect("encode length-prefixed slice");
        let mut expected = 3_u64.to_le_bytes().to_vec();
        for item in items {
            write_len_to_vec_with_flags(&mut expected, 2, flags);
            expected.extend_from_slice(&item.to_le_bytes());
        }
        assert_eq!(out, expected, "flags {flags:#04x}");
    }
}
// Preserve pointer and length boundary coverage under `core::tests`.
include!("../core_payload_boundary_tests.rs");

#[test]
fn archive_custom_result_keeps_original_wire_identity_and_exact_consumption() {
    reset_decode_state();
    let frame = crate::encode_canonical(&0xA5_u128).unwrap();
    let view = from_bytes_view(&frame).unwrap();
    // This borrowed result deliberately has no codec; only u128 owns the frame identity.
    struct Borrowed<'a>(&'a [u8]);
    let borrowed = view
        .decode_exact_with::<u128, Borrowed<'_>, _>(|payload| {
            Ok((Borrowed(payload), payload.len()))
        })
        .unwrap();
    assert_eq!(borrowed.0, &0xA5_u128.to_le_bytes());
    assert!(core::ptr::eq(borrowed.0.as_ptr(), view.as_bytes().as_ptr()));
    let entered = std::cell::Cell::new(false);
    assert!(matches!(
        view.decode_exact_with::<u64, (), _>(|payload| {
            entered.set(true);
            Ok(((), payload.len()))
        }),
        Err(Error::SchemaMismatch)
    ));
    assert!(!entered.get());
    let padding = payload_alignment_padding_for::<u128>();
    if padding != 0 {
        let mut missing_padding = frame[..Header::SIZE].to_vec();
        missing_padding.extend_from_slice(&frame[Header::SIZE + padding..]);
        let view = from_bytes_view(&missing_padding).unwrap();
        assert!(matches!(
            view.decode_exact_with::<u128, (), _>(|payload| {
                entered.set(true);
                Ok(((), payload.len()))
            }),
            Err(Error::LengthMismatch)
        ));
        assert!(!entered.get());
    }
    let dropped = std::cell::Cell::new(false);
    struct Returned<'a>(&'a std::cell::Cell<bool>);
    impl Drop for Returned<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    assert!(matches!(
        view.decode_exact_with::<u128, Returned<'_>, _>(|payload| {
            Ok((Returned(&dropped), payload.len() - 1))
        }),
        Err(Error::LengthMismatch)
    ));
    assert!(
        dropped.get(),
        "result ownership must be reclaimed on a consumption failure"
    );
    let mut unknown_flags = frame.clone();
    unknown_flags[Header::SIZE - 1] = 0x80;
    assert!(from_bytes_view(&unknown_flags).is_err());
    assert!(from_bytes_view(&frame[..frame.len() - 1]).is_err());
    let mut suffix = frame.clone();
    suffix.push(0);
    assert!(from_bytes_view(&suffix).is_err());
    reset_decode_state();
}

#[test]
fn archive_custom_result_cannot_widen_outer_element_or_allocation_budgets() {
    reset_decode_state();
    let frame = crate::encode_canonical(&0x42_u8).unwrap();
    let view = from_bytes_view(&frame).unwrap();
    let ambient = [0xA1, 0xA2];
    let guard = PayloadCtxGuard::enter_with_schema_and_flags(&ambient, [7; 16], 0);
    let original = decode_state_fingerprint();
    let allocation = with_decode_limits(DecodeLimits::new(32, 32, 32, 0, 8), || {
        view.decode_exact_with::<u8, bool, _>(|payload| {
            reserve_decode_allocation(1)?;
            Ok((true, payload.len()))
        })
    });
    assert!(matches!(
        allocation,
        Err(Error::TotalAllocationExceeded {
            attempted: 1,
            limit: 0
        })
    ));
    assert_eq!(decode_state_fingerprint(), original);
    let elements = with_decode_limits(DecodeLimits::new(1, 32, 1, 32, 8), || {
        view.decode_exact_with::<u8, bool, _>(|payload| {
            enforce_decode_sequence_length(2)?;
            Ok((true, payload.len()))
        })
    });
    assert!(matches!(
        elements,
        Err(Error::SequenceLengthExceeded {
            length: 2,
            limit: 1
        })
    ));
    assert_eq!(decode_state_fingerprint(), original);
    let (borrowed, usage) =
        with_decode_limits_measured(DecodeLimits::new(32, 32, 32, 0, 8), || {
            view.decode_exact_with::<u8, &[u8], _>(|payload| Ok((payload, payload.len())))
        });
    assert_eq!(borrowed.unwrap(), &[0x42]);
    assert_eq!(usage.total_allocated_bytes(), 0);
    assert_eq!(decode_state_fingerprint(), original);
    drop(guard);
    reset_decode_state();
}

#[test]
fn checked_decode_peak_preserves_depth_and_the_original_nested_layer() {
    let baseline = DECODE_NESTING_DEPTH.with(Cell::get);
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 1);
    with_decode_limits_scope(limits, || {
        assert_eq!(checked_decode_depth(1).unwrap(), baseline + 1);
        assert_eq!(DECODE_NESTING_DEPTH.with(Cell::get), baseline);
        {
            let _field = DecodeDepthGuard::enter().unwrap();
            assert_eq!(checked_decode_depth(0).unwrap(), baseline + 1);
            assert!(matches!(
                checked_decode_depth(1),
                Err(Error::NestingDepthExceeded {
                    depth: 2,
                    limit: 1,
                    context: "decode budget",
                })
            ));
            assert_eq!(DECODE_NESTING_DEPTH.with(Cell::get), baseline + 1);
            with_decode_limits_scope(limits, || {
                assert!(
                    checked_decode_depth(1).is_err(),
                    "a fresh inner scope cannot raise the outer ceiling"
                );
            });
        }
        assert_eq!(checked_decode_depth(1).unwrap(), baseline + 1);
        assert_eq!(DECODE_NESTING_DEPTH.with(Cell::get), baseline);
    });
    assert_eq!(DECODE_NESTING_DEPTH.with(Cell::get), baseline);
}

#[test]
fn raw_shape_inspection_preserves_prefix_kernel_without_using_or_replacing_active_limits() {
    let count = 3_u64.to_le_bytes();
    for flags in [0, header_flags::COMPACT_LEN] {
        let mut prefix = Vec::new();
        write_len_to_vec_with_flags(&mut prefix, 3, flags);
        let limits = DecodeLimits::new(0, 0, 0, 0, 0);
        let (_, usage) = with_decode_limits_measured(limits, || {
            assert_eq!(
                inspect_raw_len_from_slice_with_flags(&prefix, flags).unwrap(),
                (3, prefix.len())
            );
            assert_eq!(inspect_raw_seq_len_slice(&count).unwrap(), (3, 8));
            // Existing scoped inspection still enforces the caller's original ceiling.
            let _flags = DecodeFlagsGuard::enter(flags);
            assert!(matches!(
                inspect_len_from_slice(&prefix)
                    .unwrap_err()
                    .decode_resource_error(),
                Some(DecodeResourceError::FieldLengthExceeded {
                    length: 3,
                    limit: 0
                })
            ));
            assert!(matches!(
                inspect_seq_len_slice(&count)
                    .unwrap_err()
                    .decode_resource_error(),
                Some(DecodeResourceError::SequenceLengthExceeded {
                    length: 3,
                    limit: 0
                })
            ));
        });
        assert_eq!(usage.total_elements(), 0);
        assert_eq!(usage.total_allocated_bytes(), 0);
    }
}

#[test]
fn raw_shape_inspection_matches_scoped_prefix_errors_and_never_accepts_a_nonminimal_prefix() {
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        for length in [0, 1, 127, 128, 16_384, u32::MAX as u64] {
            let mut bytes = Vec::new();
            write_len_to_vec_with_flags(&mut bytes, length, flags);
            assert_eq!(
                inspect_raw_len_from_slice_with_flags(&bytes, flags).unwrap(),
                inspect_len_from_slice(&bytes).unwrap()
            );
            for end in 0..bytes.len() {
                assert!(inspect_raw_len_from_slice_with_flags(&bytes[..end], flags).is_err());
                assert!(inspect_len_from_slice(&bytes[..end]).is_err());
            }
        }
    }
    for bytes in [&[0x80, 0][..], &[0xff; 10][..], &[0x80; 10][..]] {
        assert!(matches!(
            inspect_raw_len_from_slice_with_flags(bytes, header_flags::COMPACT_LEN),
            Err(Error::LengthMismatch)
        ));
    }
    assert!(inspect_raw_len_from_slice_with_flags(&[0], 0xff).is_err());
    for end in 0..8 {
        assert!(matches!(
            inspect_raw_seq_len_slice(&[0; 8][..end]),
            Err(Error::LengthMismatch)
        ));
    }
    for count in [0, 1, 127, 128, u32::MAX as u64] {
        assert_eq!(
            inspect_raw_seq_len_slice(&count.to_le_bytes()).unwrap(),
            inspect_seq_len_slice(&count.to_le_bytes()).unwrap()
        );
    }
}

#[test]
fn raw_shape_inspection_does_not_preempt_canonical_root_refusal() {
    let frame = crate::encode_canonical(&vec![1_u8, 2, 3]).unwrap();
    let count = 3_u64.to_le_bytes();
    let mut prefix = Vec::new();
    write_len_to_vec_with_flags(&mut prefix, 3, default_encode_flags());
    for limits in [
        DecodeLimits::new(0, 0, 0, 0, 0),
        DecodeLimits::new(0, usize::MAX, 0, 0, 0),
        DecodeLimits::new(0, usize::MAX, usize::MAX, usize::MAX, 128),
    ] {
        let run = |inspect| {
            with_decode_limits_scope(limits, || {
                if inspect {
                    inspect_raw_len_from_slice_with_flags(&prefix, default_encode_flags()).unwrap();
                    inspect_raw_seq_len_slice(&count).unwrap();
                }
                crate::decode_canonical_for_admission::<Vec<u8>>(
                    &frame,
                    crate::canonical_decode_limits(frame.len()),
                )
                .unwrap_err()
            })
        };
        let original = run(false);
        let inspected = run(true);
        assert_eq!(original.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(inspected.kind(), original.kind());
        assert_eq!(
            inspected.error().decode_resource_error(),
            original.error().decode_resource_error()
        );
    }
}

#[test]
fn fixed_prefix_keeps_the_inner_frame_exact_under_another_layout() {
    let value = vec![7_u64; 300];
    let expected = crate::encode_canonical(&value).unwrap();
    let _ambient = DecodeFlagsGuard::enter(WireLayout::Dense.code());
    for prefix in [&[][..], &[1][..], b"abc"] {
        let bytes = crate::encode_canonical_with_prefix(&value, prefix).unwrap();
        assert_eq!(&bytes[..prefix.len()], prefix);
        assert_eq!(&bytes[prefix.len()..], expected);
    }
    assert_eq!(effective_layout_flags(), WireLayout::Dense.code());
}
