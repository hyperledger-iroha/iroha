// Tests for allocation-free canonical frame streaming.
use super::*;
use std::{cell::Cell, io::Write};

#[test]
fn streamed_borrowed_bytes_match_owned_canonical_record() {
    #[derive(crate::SerializePayload, crate::NoritoSchema)]
    #[norito_schema(
        name = "norito.test.core.write_canonical_tests.BorrowedByteRecord",
        frame = "norito.test.core.write_canonical_tests.ByteRecord"
    )]
    struct BorrowedRecord<'a> {
        bytes: &'a [u8],
    }
    #[derive(crate::SerializePayload, crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.write_canonical_tests.ByteRecord")]
    struct OwnedRecord {
        bytes: Vec<u8>,
    }
    for flags in [0, default_encode_flags()] {
        let _ambient = DecodeFlagsGuard::enter(flags);
        for bytes in [b"".as_slice(), b"public test preimage", &[0, 0xff, 0x80]] {
            let owned = OwnedRecord {
                bytes: bytes.to_vec(),
            };
            let mut expected = Vec::new();
            write_canonical_to_writer(&owned, &mut expected).unwrap();
            let mut actual = Vec::new();
            write_canonical_to_writer(&BorrowedRecord { bytes }, &mut actual).unwrap();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn streamed_canonical_frame_matches_buffered_encoding() {
    let value = vec![1_u64, 2, 3, 5, 8, 13];
    let expected = {
        let _flags = DecodeFlagsGuard::enter(default_encode_flags());
        to_bytes(&value).expect("encode buffered canonical frame")
    };
    let mut actual = Vec::new();
    let alternate_flags = default_encode_flags() ^ header_flags::COMPACT_LEN;
    {
        let _ambient = DecodeFlagsGuard::enter(alternate_flags);
        write_canonical_to_writer(&value, &mut actual).expect("stream canonical frame");
    }
    assert_eq!(actual, expected);
}
#[test]
fn streamed_frame_preserves_active_layout_bytes() {
    let value = vec![1_u64, 2, 3, 5, 8, 13];
    for flags in [0, default_encode_flags()] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let expected = to_bytes(&value).expect("encode buffered frame");
        let mut actual = Vec::new();
        write_frame_to_writer(&value, &mut actual).expect("stream frame with active flags");
        assert_eq!(actual, expected, "flags=0x{flags:02x}");
    }
}
#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.write_canonical_tests.ChangingPayload")]
struct ChangingPayload {
    calls: Cell<usize>,
    first: &'static [u8],
    second: &'static [u8],
}

impl SerializePayload for ChangingPayload {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let call = self.calls.get();
        self.calls.set(call + 1);
        writer.write_all(if call == 0 { self.first } else { self.second })?;
        Ok(())
    }
}
#[test]
fn streamed_canonical_frame_rejects_second_pass_length_drift() {
    let value = ChangingPayload {
        calls: Cell::new(0),
        first: &[0x11],
        second: &[0x11, 0x22],
    };
    let error = write_canonical_to_writer(&value, &mut Vec::new())
        .expect_err("second-pass growth must be rejected");
    assert!(matches!(error, Error::LengthMismatch));
    assert_eq!(value.calls.get(), 2);
}
#[test]
fn streamed_canonical_frame_rejects_second_pass_checksum_drift() {
    let value = ChangingPayload {
        calls: Cell::new(0),
        first: &[0x11],
        second: &[0x22],
    };
    let error = write_canonical_to_writer(&value, &mut Vec::new())
        .expect_err("same-length payload drift must be rejected");
    assert!(matches!(error, Error::ChecksumMismatch));
    assert_eq!(value.calls.get(), 2);
}
#[test]
fn streamed_canonical_frame_rejects_second_pass_flag_drift() {
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.write_canonical_tests.ChangingFlags")]
    struct ChangingFlags(Cell<usize>);

    impl SerializePayload for ChangingFlags {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let call = self.0.get();
            self.0.set(call + 1);
            if call == 0 {
                // Only the first pass claims a compact length prefix.
                note_compact_len_emitted();
            }
            writer.write_all(&[0x11])?;
            Ok(())
        }
    }
    let value = ChangingFlags(Cell::new(0));
    let error = write_canonical_to_writer(&value, &mut Vec::new())
        .expect_err("layout-flag drift must be rejected");
    assert!(matches!(error, Error::NonCanonicalEncoding));
    assert_eq!(value.0.get(), 2);
}
#[test]
fn streamed_canonical_frame_propagates_writer_failure() {
    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _bytes: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other(
                "intentional canonical writer failure",
            ))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let error = write_canonical_to_writer(&7_u64, &mut FailingWriter)
        .expect_err("writer failure must propagate");
    assert!(matches!(error, Error::Io(_)));
}

#[test]
fn checked_prefix_uses_two_passes_and_refuses_before_output() {
    let value = ChangingPayload {
        calls: Cell::new(0),
        first: &[1, 2],
        second: &[1, 2],
    };
    let mut expected = vec![7];
    write_canonical_to_writer(&value, &mut expected).unwrap();
    value.calls.set(0);
    let mut actual = Vec::new();
    assert_eq!(
        write_canonical_with_checked_prefix(&value, &mut actual, &[7], 2).unwrap(),
        expected.len()
    );
    assert_eq!(value.calls.get(), 2);
    assert_eq!(actual, expected);
    value.calls.set(0);
    actual.clear();
    assert!(matches!(
        write_canonical_with_checked_prefix(&value, &mut actual, &[7], 1),
        Err(Error::ArchiveLengthExceeded {
            length: 2,
            limit: 1
        })
    ));
    assert!(actual.is_empty());
    assert_eq!(value.calls.get(), 1);
}

#[test]
fn checked_prefix_preserves_checksum_and_writer_errors() {
    let value = ChangingPayload {
        calls: Cell::new(0),
        first: &[1],
        second: &[2],
    };
    assert!(matches!(
        write_canonical_with_checked_prefix(&value, &mut Vec::new(), &[7], 1),
        Err(Error::ChecksumMismatch)
    ));
    let mut empty = &mut [][..];
    assert!(matches!(
        write_canonical_with_checked_prefix(&7_u8, &mut empty, &[7], 1),
        Err(Error::Io(_))
    ));
}

#[test]
fn checked_prefix_preserves_size_error_before_a_byte_serializer_error() {
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito.test.core.write_canonical_tests.FailsOnBytes")]
    struct FailsOnBytes;
    impl SerializePayload for FailsOnBytes {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            if !writer.is_counting() {
                return Err(Error::NonCanonicalEncoding);
            }
            writer.write_all(&[1, 2])?;
            Ok(())
        }
    }
    let mut out = Vec::new();
    assert!(matches!(
        write_canonical_with_checked_prefix(&FailsOnBytes, &mut out, &[7], 1),
        Err(Error::ArchiveLengthExceeded {
            length: 2,
            limit: 1
        })
    ));
    assert!(out.is_empty());
    assert!(matches!(
        write_canonical_with_checked_prefix(&FailsOnBytes, &mut out, &[7], 2),
        Err(Error::NonCanonicalEncoding)
    ));
    assert!(out.is_empty());
}

#[test]
fn checked_prefix_preserves_bounded_size_pass_and_charge() {
    fn compare<T: NoritoSerialize>(value: &T, length: u64, expected: Option<EncodeWorkRefusal>) {
        let run = |combined| {
            let mut out = Vec::new();
            let mut budget = EncodeWorkBudget::new(10000, 10000);
            let limits = EncodeWorkLimits {
                max_frame_bytes: 1024,
                max_byte_visits: 10000,
                max_operations: 10000,
                max_depth: 32,
            };
            let result = with_cumulative_encode_work(&mut budget, || {
                with_bounded_encode_work(limits, || {
                    if combined {
                        write_canonical_with_checked_prefix(value, &mut out, &[1], length)?;
                    } else {
                        let _flags = DecodeFlagsGuard::enter(default_encode_flags());
                        assert_eq!(encoded_payload_len(value)? as u64, length);
                        out.write_all(&[1])?;
                        write_canonical_to_writer(value, &mut out)?;
                    }
                    Ok(())
                })
            })
            .unwrap();
            let refusal = match result {
                Ok(()) => None,
                Err(BoundedEncodeWorkError::Refused(reason)) => Some(reason),
                Err(error) => panic!("unexpected bounded framing error: {error:?}"),
            };
            assert_eq!(refusal, expected);
            (
                out,
                budget.remaining_byte_visits(),
                budget.remaining_operations(),
            )
        };
        assert_eq!(run(true), run(false));
    }
    let value = ChangingPayload {
        calls: Cell::new(0),
        first: &[1, 2],
        second: &[1, 2],
    };
    compare(&value, 2, None);
    // Like the execution-only block projection, this nominal type has no literal
    // frame identity, so bounded measurement refuses before the frame header.
    compare(&7u64, 8, Some(EncodeWorkRefusal::Source));
}
