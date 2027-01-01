//! Exact child scopes exercised with the real Norito codec and destinations.

use super::*;
use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

struct Bytes<'a>(&'a [u8]);
impl SerializePayload for Bytes<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_all(self.0)?;
        Ok(())
    }
}
enum Step {
    Accept(usize),
    Interrupt,
    Error,
    Zero,
    Overreport,
}
#[derive(Default)]
struct Destination {
    bytes: Vec<u8>,
    steps: VecDeque<Step>,
    calls: usize,
    flushes: usize,
}
impl Write for Destination {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        let amount = match self.steps.pop_front() {
            None => bytes.len(),
            Some(Step::Accept(amount)) => amount.min(bytes.len()),
            Some(Step::Interrupt) => return Err(io::ErrorKind::Interrupted.into()),
            Some(Step::Error) => return Err(io::ErrorKind::BrokenPipe.into()),
            Some(Step::Zero) => return Ok(0),
            Some(Step::Overreport) => return Ok(bytes.len() + 1),
        };
        self.bytes.extend_from_slice(&bytes[..amount]);
        Ok(amount)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}

#[test]
fn buffer_append_scopes_use_relative_actual_offsets_and_zero_lengths() {
    let mut out = vec![99];
    let mut encoder = Encoder::for_buffer(&mut out);
    encoder.write_all(&[1]).unwrap();
    encoder
        .with_exact_length(3, |e| {
            e.with_exact_length(0, |e| {
                e.write_all(&[])?;
                Ok(())
            })?;
            e.with_exact_length(2, |e| {
                e.write_all(&[2, 3])?;
                Ok(())
            })?;
            e.write_all(&[4])?;
            Ok(())
        })
        .unwrap();
    encoder.write_all(&[5]).unwrap();
    assert_eq!(out, [99, 1, 2, 3, 4, 5]);
}

struct Changes<'a> {
    calls: &'a Cell<usize>,
    first: &'a [u8],
    second: &'a [u8],
    suppress: bool,
}
impl SerializePayload for Changes<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let call = self.calls.get();
        self.calls.set(call + 1);
        let bytes = if call == 0 { self.first } else { self.second };
        for byte in bytes {
            let result = writer.write_all(&[*byte]);
            if !self.suppress {
                result?;
            }
        }
        Ok(())
    }
}
#[test]
fn second_pass_growth_is_rejected_before_forwarding_even_if_suppressed() {
    for suppress in [false, true] {
        let calls = Cell::new(0);
        let value = Changes {
            calls: &calls,
            first: &[1],
            second: &[1, 2],
            suppress,
        };
        let measured = encoded_payload_len(&value).unwrap();
        assert_eq!(measured, 1);
        let mut out = Vec::with_capacity(8);
        assert!(matches!(
            write_counted_payload(&value, &mut Encoder::for_buffer(&mut out), measured),
            Err(Error::LengthMismatch)
        ));
        assert_eq!(out, [1]);
        assert_eq!(calls.get(), 2);
    }
}
#[test]
fn second_pass_shrink_fails_exact_equality() {
    let calls = Cell::new(0);
    let value = Changes {
        calls: &calls,
        first: &[1, 2],
        second: &[1],
        suppress: false,
    };
    let measured = encoded_payload_len(&value).unwrap();
    let mut out = Vec::new();
    assert!(matches!(
        write_counted_payload(&value, &mut Encoder::for_buffer(&mut out), measured),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(out, [1]);
}
#[test]
fn zero_length_scope_rejects_nonempty_slice_without_forwarding() {
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    assert!(matches!(
        encoder.with_exact_length(0, |e| {
            let _ = e.write_all(&[1]);
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert!(encoder.write_all(&[]).is_err());
    assert!(out.is_empty());
}
#[test]
fn smallest_enclosing_bound_wins_and_overrun_stays_sticky() {
    let mut destination = Destination::default();
    let mut encoder = Encoder::new(&mut destination);
    assert!(matches!(
        encoder.with_exact_length(2, |e| {
            let error = e.with_exact_length(3, |e| {
                let _ = e.write_all(&[1, 2, 3]);
                Ok(())
            });
            assert!(matches!(error, Err(Error::LengthMismatch)));
            assert!(e.write_all(&[9]).is_err());
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(destination.calls, 0);
    assert!(destination.bytes.is_empty());
}
#[test]
fn child_overrun_poison_survives_restored_larger_parent_bound() {
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    assert!(matches!(
        encoder.with_exact_length(3, |e| {
            let _ = e.with_exact_length(1, |e| {
                e.write_all(&[1])?;
                let _ = e.write_all(&[2]);
                Ok(())
            });
            assert!(e.write_all(&[3, 4]).is_err());
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(out, [1]);
}
#[test]
fn panic_restores_bound_and_keeps_successfully_written_prefix() {
    let mut out = Vec::new();
    Encoder::for_buffer(&mut out)
        .with_exact_length(3, |e| {
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    let _ = e.with_exact_length(1, |e| {
                        e.write_all(&[1])?;
                        panic!("scope panic")
                    });
                }))
                .is_err()
            );
            e.with_exact_length(2, |e| {
                e.write_all(&[2, 3])?;
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(out, [1, 2, 3]);
}
#[test]
fn panic_does_not_clear_an_observed_overrun() {
    let mut out = Vec::new();
    let result = Encoder::for_buffer(&mut out).with_exact_length(3, |e| {
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _ = e.with_exact_length(1, |e| {
                    let _ = e.write_all(&[1, 2]);
                    panic!("after overrun")
                });
            }))
            .is_err()
        );
        assert!(e.write_all(&[3]).is_err());
        Ok(())
    });
    assert!(matches!(result, Err(Error::LengthMismatch)));
    assert!(out.is_empty());
}
#[test]
fn serializer_error_restores_bound_without_forgiving_underflow() {
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    encoder
        .with_exact_length(3, |e| {
            let result = e.with_exact_length(1, |e| {
                e.write_all(&[1])?;
                Err(Error::NonCanonicalEncoding)
            });
            assert!(matches!(result, Err(Error::NonCanonicalEncoding)));
            e.write_all(&[2, 3])?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        encoder.with_exact_length(1, |_| Ok(())),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(out, [1, 2, 3]);
}
#[test]
fn partial_writes_and_interrupted_retry_count_only_actual_bytes() {
    let mut destination = Destination {
        steps: [Step::Interrupt, Step::Accept(1), Step::Accept(1)].into(),
        ..Default::default()
    };
    Encoder::new(&mut destination)
        .with_exact_length(3, |e| {
            e.write_all(&[1, 2, 3])?;
            e.flush()?;
            Ok(())
        })
        .unwrap();
    assert_eq!(destination.bytes, [1, 2, 3]);
    assert_eq!(destination.calls, 4);
    assert_eq!(destination.flushes, 1);
}
#[test]
fn partial_write_then_error_preserves_prefix_accounting_and_parent_bound() {
    let mut destination = Destination {
        steps: [Step::Accept(2), Step::Error].into(),
        ..Default::default()
    };
    Encoder::new(&mut destination).with_exact_length(4, |e| {
        let result = e.with_exact_length(3, |e| { e.write_all(b"abc")?; Ok(()) });
        assert!(matches!(result, Err(Error::Io(ref error)) if error.kind() == io::ErrorKind::BrokenPipe));
        e.with_exact_length(2, |e| { e.write_all(b"XY")?; Ok(()) })
    }).unwrap();
    assert_eq!(destination.bytes, b"abXY");
}
#[test]
fn suppressed_partial_error_cannot_fake_exact_completion() {
    let mut destination = Destination {
        steps: [Step::Accept(2), Step::Error].into(),
        ..Default::default()
    };
    assert!(matches!(
        Encoder::new(&mut destination).with_exact_length(3, |e| {
            let _ = e.write_all(b"abc");
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(destination.bytes, b"ab");
}
#[test]
fn zero_write_is_error_and_contract_violating_overreport_is_sticky() {
    let mut zero = Destination {
        steps: [Step::Zero].into(),
        ..Default::default()
    };
    assert!(
        matches!(Encoder::new(&mut zero).with_exact_length(1, |e| { e.write_all(&[1])?; Ok(()) }), Err(Error::Io(ref error)) if error.kind() == io::ErrorKind::WriteZero)
    );
    let mut liar = Destination {
        steps: [Step::Overreport].into(),
        ..Default::default()
    };
    assert!(matches!(
        Encoder::new(&mut liar).with_exact_length(1, |e| {
            let _ = e.write_all(&[1]);
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert!(liar.bytes.is_empty());
}
#[test]
fn direct_field_remains_one_contiguous_destination_write() {
    let bytes = [0x5a; 1536];
    let mut destination = Destination::default();
    write_counted_payload(
        &Bytes(&bytes),
        &mut Encoder::new(&mut destination),
        bytes.len(),
    )
    .unwrap();
    assert_eq!(destination.bytes, bytes);
    assert_eq!(destination.calls, 1);
}
#[test]
fn total_offset_overflow_and_count_overflow_remain_sticky() {
    let mut counter = LengthCountingWriter::default();
    {
        let mut encoder = Encoder::for_counting(&mut counter);
        assert!(encoder.count_measured_bytes(usize::MAX).unwrap());
        assert!(encoder.count_measured_bytes(1).is_err());
        assert!(encoder.count_measured_bytes(0).is_err());
        assert!(encoder.write_all(&[]).is_err());
    }
    assert!(matches!(counter.finish(), Err(Error::LengthMismatch)));
    let mut counter = LengthCountingWriter::default();
    counter.add(usize::MAX - 1).unwrap();
    assert!(
        Encoder::for_counting(&mut counter)
            .count_measured_bytes(2)
            .is_err()
    );
    assert!(matches!(counter.finish(), Err(Error::LengthMismatch)));
}
#[test]
fn exact_scope_end_overflow_rejects_without_invoking_child() {
    let mut counter = LengthCountingWriter::default();
    let mut encoder = Encoder::for_counting(&mut counter);
    let result = encoder.with_exact_length(usize::MAX, |encoder| {
        encoder.count_measured_bytes(1).unwrap();
        assert!(matches!(
            encoder.with_exact_length(usize::MAX, |_| panic!("unrepresentable child called")),
            Err(Error::LengthMismatch)
        ));
        assert!(encoder.write_all(&[]).is_err());
        Ok(())
    });
    assert!(matches!(result, Err(Error::LengthMismatch)));
}
#[test]
fn trusted_counting_measured_bytes_still_respect_an_active_bound() {
    let mut counter = LengthCountingWriter::default();
    assert!(matches!(
        Encoder::for_counting(&mut counter).with_exact_length(1, |e| {
            let _ = e.count_measured_bytes(2);
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert_eq!(counter.len, 0);
}
#[test]
fn public_exact_api_validates_actual_bytes_even_over_counting_encoder() {
    let mut counter = LengthCountingWriter::default();
    {
        let mut encoder = Encoder::for_counting(&mut counter);
        assert!(matches!(
            serialize_to_writer_exact(&Bytes(&[1, 2]), &mut encoder, 1),
            Err(Error::LengthMismatch)
        ));
        serialize_to_writer_exact(&Bytes(&[3, 4]), &mut encoder, 2).unwrap();
    }
    assert_eq!(counter.finish().unwrap(), 2);
}
#[test]
fn public_exact_api_preserves_external_writer_and_comparison_bytes() {
    let mut destination = Destination::default();
    serialize_to_writer_exact(&Bytes(b"abc"), &mut destination, 3).unwrap();
    assert_eq!(destination.bytes, b"abc");
    let mut comparison = ExactSliceWriter::new(b"abc");
    serialize_to_writer_exact(&Bytes(b"abc"), &mut comparison, 3).unwrap();
    assert!(comparison.is_complete());
}

struct Nested<'a> {
    depth: usize,
    bytes: &'a [u8],
}
impl SerializePayload for Nested<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        if self.depth == 0 {
            return Bytes(self.bytes).serialize(writer);
        }
        let child = Nested {
            depth: self.depth - 1,
            bytes: self.bytes,
        };
        let measured = encoded_payload_len(&child)?;
        writer.write_all(&(measured as u64).to_le_bytes())?;
        write_counted_payload(&child, writer, measured)
    }
}
fn decode_nested(mut bytes: &[u8], depth: usize) -> &[u8] {
    for _ in 0..depth {
        let length = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        bytes = &bytes[8..];
        assert_eq!(bytes.len(), length);
    }
    bytes
}
#[test]
fn nested_bytes_match_golden_across_destinations_and_decode_component_fixture() {
    for depth in [0, 1, 2, 8, 32] {
        let payload = Nested {
            depth,
            bytes: &[0x12, 0x34, 0x56],
        };
        let mut golden = Vec::new();
        for remaining in (0..depth).rev() {
            golden.extend_from_slice(&(3_u64 + 8 * remaining as u64).to_le_bytes());
        }
        golden.extend_from_slice(payload.bytes);
        assert_eq!(encoded_payload_len(&payload).unwrap(), golden.len());
        let mut buffer = Vec::new();
        payload
            .serialize(&mut Encoder::for_buffer(&mut buffer))
            .unwrap();
        assert_eq!(buffer, golden);
        let mut byte_sink = ByteSink::with_headroom(0, 0);
        payload
            .serialize(&mut Encoder::for_byte_sink(&mut byte_sink))
            .unwrap();
        assert_eq!(byte_sink.checksum(), crc64(&golden));
        assert_eq!(byte_sink.into_inner(), golden);
        let mut destination = Destination::default();
        serialize_to_writer_exact(&payload, &mut destination, golden.len()).unwrap();
        assert_eq!(destination.bytes, golden);
        assert_eq!(decode_nested(&buffer, depth), payload.bytes);
    }
}
#[test]
fn all_nested_exact_scopes_use_the_same_encoder_object() {
    fn descend(encoder: &mut Encoder<'_>, depth: usize, identity: usize) -> Result<(), Error> {
        assert_eq!(encoder as *mut Encoder<'_> as usize, identity);
        if depth == 0 {
            encoder.write_all(&[7])?;
            return Ok(());
        }
        encoder.with_exact_length(1, |encoder| descend(encoder, depth - 1, identity))
    }
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    let identity = &mut encoder as *mut Encoder<'_> as usize;
    descend(&mut encoder, 64, identity).unwrap();
    assert_eq!(out, [7]);
}

#[test]
fn unbounded_bytes_before_between_and_after_scopes_do_not_shift_limits() {
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    encoder.write_all(b"before").unwrap();
    encoder
        .with_exact_length(2, |e| {
            e.write_all(b"AB")?;
            Ok(())
        })
        .unwrap();
    encoder.write_all(b"between").unwrap();
    encoder
        .with_exact_length(1, |e| {
            e.write_all(b"C")?;
            Ok(())
        })
        .unwrap();
    encoder.write_all(b"after").unwrap();
    encoder.with_exact_length(0, |_| Ok(())).unwrap();
    assert_eq!(out, b"beforeABbetweenCafter");
}

#[test]
fn mixed_writes_preserve_exact_offsets_across_internal_destinations() {
    struct Mixed;
    impl SerializePayload for Mixed {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            assert_eq!(dst.write(b"a")?, 1);
            dst.with_exact_length(4, |dst| {
                assert_eq!(dst.write(b"bc")?, 2);
                dst.write_all(b"de")?;
                dst.write_all(&[])?;
                dst.flush()?;
                Ok(())
            })?;
            dst.write_all(b"f")?;
            Ok(())
        }
    }

    let expected = b"abcdef";
    let mut buffer = Vec::new();
    serialize_to_buffer(&Mixed, &mut buffer).unwrap();
    assert_eq!(buffer, expected);
    assert_eq!(encoded_payload_len(&Mixed).unwrap(), expected.len());
    let (result, comparison) = Encoder::compare_against(expected, |dst| Mixed.serialize(dst));
    assert!(comparison.finish_exact(result).is_ok());

    let mut scratch = [0; 6];
    assert_eq!(
        Encoder::try_scratch(&Mixed, &mut scratch).unwrap(),
        Some((6, false))
    );
    assert_eq!(&scratch, expected);
    assert!(
        Encoder::try_scratch(&Mixed, &mut scratch[..4])
            .unwrap()
            .is_none()
    );
}

#[test]
fn unbounded_writer_delegation_resumes_after_scoped_partial_accounting() {
    #[derive(Default)]
    struct Specialized {
        bytes: Vec<u8>,
        all: usize,
        partial: usize,
    }
    impl Write for Specialized {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.partial += 1;
            let n = bytes.len().min(1);
            self.bytes.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.all += 1;
            self.bytes.extend_from_slice(bytes);
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut destination = Specialized::default();
    let mut encoder = Encoder::new(&mut destination);
    encoder.write_all(b"before").unwrap();
    encoder
        .with_exact_length(2, |e| {
            e.write_all(&[])?;
            e.write_all(b"AB")?;
            Ok(())
        })
        .unwrap();
    encoder.write_all(b"between").unwrap();
    encoder
        .with_exact_length(2, |e| {
            e.write_all(b"CD")?;
            Ok(())
        })
        .unwrap();
    encoder.write_all(b"after").unwrap();
    assert_eq!(destination.bytes, b"beforeABbetweenCDafter");
    assert_eq!(destination.all, 3);
    assert_eq!(destination.partial, 4);

    // A scalar slice at the root of an immutable stream delegates both the
    // length and the payload to write_all, even after the length table fills.
    let values = vec![0x0102_0304_u32; 256];
    let mut expected = Vec::new();
    write_element_sequence::<u32, _>(&mut Encoder::for_buffer(&mut expected), &values).unwrap();
    let mut immutable = Specialized::default();
    Encoder::new(&mut immutable)
        .write_immutable_payload(&values)
        .unwrap();
    assert_eq!(immutable.bytes, expected);
    assert_eq!(immutable.partial, 0);
    assert_eq!(immutable.all, 1 + 2 * values.len());
}

#[test]
fn inactive_counter_uses_cumulative_counter_without_stale_scope_offsets() {
    let mut counter = LengthCountingWriter::default();
    {
        let mut encoder = Encoder::for_counting(&mut counter);
        encoder.count_measured_bytes(7).unwrap();
        encoder
            .with_exact_length(3, |e| {
                e.count_measured_bytes(3)?;
                Ok(())
            })
            .unwrap();
        encoder.count_measured_bytes(11).unwrap();
        encoder
            .with_exact_length(2, |e| {
                e.count_measured_bytes(2)?;
                Ok(())
            })
            .unwrap();
        encoder.count_measured_bytes(5).unwrap();
    }
    assert_eq!(counter.finish().unwrap(), 28);
}

#[test]
fn outermost_panic_and_error_restore_inactive_destination_without_erasing_overrun() {
    let mut out = Vec::new();
    let mut encoder = Encoder::for_buffer(&mut out);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _ = encoder.with_exact_length(1, |e| {
                e.write_all(b"A")?;
                panic!("outermost scope")
            });
        }))
        .is_err()
    );
    encoder.write_all(b"between").unwrap();
    assert!(matches!(
        encoder.with_exact_length(1, |e| {
            e.write_all(b"B")?;
            Err(Error::NonCanonicalEncoding)
        }),
        Err(Error::NonCanonicalEncoding)
    ));
    encoder
        .with_exact_length(1, |e| {
            e.write_all(b"C")?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        encoder.with_exact_length(0, |e| {
            let _ = e.write_all(b"D");
            Ok(())
        }),
        Err(Error::LengthMismatch)
    ));
    assert!(encoder.write_all(b"after").is_err());
    assert_eq!(out, b"AbetweenBC");
}

#[test]
fn preallocated_prefixes_preserve_bytes_and_capacity_across_width_changes() {
    let bytes = (0..=255).cycle().take(1 << 21).collect::<Vec<u8>>();
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let flags = layout.code();
        let _layout = DecodeFlagsGuard::enter(flags);
        for len in [
            0,
            1,
            127,
            128,
            16_381,
            16_382,
            16_383,
            16_384,
            65_536,
            262_144,
            (1 << 21) - 1,
            1 << 21,
        ] {
            let mut expected = Vec::new();
            write_len_to_vec_with_flags(&mut expected, len as u64, flags);
            expected.extend_from_slice(&bytes[..len]);
            for extra in [0, 16_387] {
                let mut sink = ByteSink::with_headroom(expected.len() + extra, Header::SIZE);
                let allocation = (sink.buf.as_ptr(), sink.buf.capacity());
                write_len_prefixed(
                    &mut Encoder::for_byte_sink(&mut sink),
                    &Bytes(&bytes[..len]),
                )
                .unwrap();
                assert_eq!((sink.buf.as_ptr(), sink.buf.capacity()), allocation);
                assert_eq!(sink.payload(), expected, "{layout:?}, {len}, {extra}");
            }
        }
    }
}

#[test]
fn shrinking_nested_prefixes_use_the_final_child_size() {
    struct Nested(Bytes<'static>);
    impl SerializePayload for Nested {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(writer, &self.0)
        }
    }
    let _layout = DecodeFlagsGuard::enter(WireLayout::Compact.code());
    let nested = Nested(Bytes(&[0x71; 16_381]));
    // Both prefixes initially reserve three bytes. The inner prefix shrinks,
    // leaving a 16,383-byte body that also needs only two prefix bytes.
    assert_eq!(encoded_payload_len(&nested).unwrap(), 16_383);
    let mut sink = ByteSink::with_headroom(16_390, Header::SIZE);
    let mut encoder = Encoder::for_byte_sink(&mut sink);
    write_len_prefixed(&mut encoder, &nested).unwrap();
    write_len_prefixed(&mut encoder, &Bytes(&[42])).unwrap();
    let payload = sink.payload();
    assert_eq!(&payload[..4], &[0xff, 0x7f, 0xfd, 0x7f]);
    assert_eq!(&payload[4..16_385], nested.0.0);
    assert_eq!(&payload[16_385..], &[1, 42]);
}

#[test]
fn compact_preallocation_is_bounded_and_visits_each_child_once() {
    struct Probe(Cell<usize>);
    impl SerializePayload for Probe {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let index = self.0.get();
            self.0.set(index + 1);
            let reserved = if index < 16 { 3 } else { 1 };
            let pos = writer.in_place_frame_bytes().unwrap().len();
            assert_eq!(pos, Header::SIZE + 2 * index + reserved);
            writer.write_all(&[42])?;
            Ok(())
        }
    }
    let _layout = DecodeFlagsGuard::enter(WireLayout::Compact.code());
    let mut sink = ByteSink::with_headroom(65_536, Header::SIZE);
    let probe = Probe(Cell::new(0));
    let mut encoder = Encoder::for_byte_sink(&mut sink);
    for _ in 0..32 {
        write_len_prefixed(&mut encoder, &probe).unwrap();
    }
    assert_eq!(probe.0.get(), 32);
    assert_eq!(sink.payload(), [1, 42].repeat(32));
}

#[test]
fn preallocated_nested_frames_roundtrip_with_outer_prefix_and_reused_storage() {
    let mut value = vec![vec![11_u8; 65_536], vec![], vec![22; 127]];
    value.extend(vec![vec![33; 16]; 20]);
    value.push(vec![44; 262_144]);
    let prefix = [0xa5; 128];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = DecodeFlagsGuard::enter(layout.code());
        let expected = to_bytes(&value).unwrap();
        let mut out = vec![0xff; prefix.len() + expected.len()];
        let allocation = (out.as_ptr(), out.capacity());
        to_bytes_in_with_prefix(&value, &mut out, &prefix).unwrap();
        assert_eq!((out.as_ptr(), out.capacity()), allocation);
        let (outer, frame) = out.split_at(prefix.len());
        assert_eq!(outer, prefix);
        assert_eq!(frame, expected);
        let view = from_bytes_view(frame).unwrap();
        assert_eq!(view.decode_exact::<Vec<Vec<u8>>>().unwrap(), value);
    }
}

#[test]
fn actual_nested_codec_preserves_layout_checksum_streaming_and_roundtrip() {
    let value = vec![vec![0x1234_u16, 0xabcd], Vec::new(), vec![0x9876]];
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let measured = encoded_payload_len(&value).expect("measure actual nested value");
        let mut payload = Vec::new();
        serialize_to_buffer(&value, &mut payload).expect("buffer actual nested value");
        assert_eq!(payload.len(), measured);
        let mut sink = ByteSink::with_headroom(0, 0);
        value
            .serialize(&mut Encoder::for_byte_sink(&mut sink))
            .unwrap();
        assert_eq!(sink.checksum(), crc64(&payload));
        assert_eq!(sink.into_inner(), payload);
        let canonical = to_bytes(&value).expect("canonical frame");
        let mut streamed = Vec::new();
        write_frame_to_writer(&value, &mut streamed).expect("stream actual frame");
        assert_eq!(
            streamed, canonical,
            "streaming parity for layout {flags:#x}"
        );
        let header = Header::read(&mut &canonical[..]).unwrap();
        let start = Header::SIZE + payload_alignment_padding_for::<Vec<Vec<u16>>>();
        assert_eq!(header.checksum, crc64(&canonical[start..]));
        let view = from_bytes_view(&canonical).expect("validate actual frame");
        assert_eq!(view.decode_exact::<Vec<Vec<u16>>>().unwrap(), value);
    }
}

#[test]
fn actual_nested_sequence_matches_explicit_v1_wire_vectors() {
    let value = vec![vec![0x1234_u16, 0xabcd], Vec::new(), vec![0x9876]];
    for flags in [0, header_flags::COMPACT_LEN] {
        // This oracle writes the V1 specification directly, independent of the
        // codec's length helpers, scopes, counting pass and generic writers.
        let prefix = |out: &mut Vec<u8>, length: u8| {
            if flags == 0 {
                out.extend_from_slice(&u64::from(length).to_le_bytes());
            } else {
                out.push(length);
            }
        };
        let mut expected = 3_u64.to_le_bytes().to_vec();
        for words in [&[0x1234_u16, 0xabcd][..], &[][..], &[0x9876][..]] {
            let mut child = (words.len() as u64).to_le_bytes().to_vec();
            for word in words {
                prefix(&mut child, 2);
                child.extend_from_slice(&word.to_le_bytes());
            }
            prefix(&mut expected, u8::try_from(child.len()).unwrap());
            expected.extend_from_slice(&child);
        }
        let _layout = DecodeFlagsGuard::enter(flags);
        let mut actual = Vec::new();
        serialize_to_buffer(&value, &mut actual).unwrap();
        assert_eq!(actual, expected, "layout {flags:#x}");
        let frame = to_bytes(&value).unwrap();
        let start = Header::SIZE + payload_alignment_padding_for::<Vec<Vec<u16>>>();
        assert_eq!(&frame[start..], expected);
    }
}

#[test]
fn actual_generated_containers_never_consult_length_hints() {
    struct PoisonHint;
    impl SerializePayload for PoisonHint {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            writer.write_all(b"abc")?;
            Ok(())
        }
        fn encoded_len_hint(&self) -> Option<usize> {
            panic!("estimated length must not be trusted")
        }
        fn encoded_len_exact(&self) -> Option<usize> {
            panic!("claimed exact length must not be trusted")
        }
    }
    #[derive(crate::SerializePayload)]
    struct Generated<T> {
        body: T,
    }
    for flags in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let value = Generated {
            body: vec![Some(Box::new((PoisonHint, 7_u16)))],
        };
        let measured = encoded_payload_len(&value).unwrap();
        let mut actual = Vec::new();
        serialize_to_buffer(&value, &mut actual).unwrap();
        assert_eq!(actual.len(), measured);
        let mut compared = ExactSliceWriter::new(&actual);
        serialize_to_writer(&value, &mut compared).unwrap();
        assert!(compared.is_complete());
    }
}

#[test]
fn actual_sequence_rejects_second_pass_growth_even_when_leaf_suppresses_error() {
    for flags in [0, header_flags::COMPACT_LEN] {
        for suppress in [false, true] {
            let _layout = DecodeFlagsGuard::enter(flags);
            let calls = Cell::new(0);
            let value = vec![Changes {
                calls: &calls,
                first: &[1],
                second: &[1, 2],
                suppress,
            }];
            let mut actual = Vec::new();
            assert!(matches!(
                serialize_to_writer(&value, &mut actual),
                Err(Error::LengthMismatch)
            ));
            let mut expected = 1_u64.to_le_bytes().to_vec();
            if flags == 0 {
                expected.extend_from_slice(&1_u64.to_le_bytes());
            } else {
                expected.push(1);
            }
            expected.push(1);
            assert_eq!(actual, expected, "the second leaf byte was never emitted");
            assert_eq!(calls.get(), 2);
        }
    }
}

#[test]
fn buffer_sequence_frames_the_bytes_a_stateful_leaf_actually_wrote() {
    for flags in [0, header_flags::COMPACT_LEN] {
        for (first, second) in [(&[1_u8][..], &[1_u8, 2][..]), (&[1, 2][..], &[1][..])] {
            let _layout = DecodeFlagsGuard::enter(flags);
            let calls = Cell::new(0);
            let value = vec![Changes {
                calls: &calls,
                first,
                second,
                suppress: false,
            }];
            let mut actual = Vec::new();
            serialize_to_buffer(&value, &mut actual).unwrap();
            // One visit: there is no second pass for the length to disagree with.
            assert_eq!(calls.get(), 1);
            let mut expected = 1_u64.to_le_bytes().to_vec();
            write_len_with_flags(&mut expected, first.len() as u64, flags).unwrap();
            expected.extend_from_slice(first);
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn actual_sequence_rejects_second_pass_shrink() {
    for flags in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let calls = Cell::new(0);
        let value = vec![Changes {
            calls: &calls,
            first: &[1, 2],
            second: &[1],
            suppress: false,
        }];
        assert!(matches!(
            serialize_to_writer(&value, &mut Vec::new()),
            Err(Error::LengthMismatch)
        ));
        assert_eq!(calls.get(), 2);
    }
}

#[derive(crate::NoritoSchema)]
#[norito_schema(name = "norito.test.core.encoder_tests.NestedChecksumDrift")]
struct NestedChecksumDrift {
    calls: Cell<usize>,
}
impl SerializePayload for NestedChecksumDrift {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        struct Leaf<'a>(&'a Cell<usize>);
        impl SerializePayload for Leaf<'_> {
            fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
                let call = self.0.get();
                self.0.set(call + 1);
                writer.write_all(if call < 2 { b"A" } else { b"B" })?;
                Ok(())
            }
        }
        // The first frame pass counts and writes A. The second pass counts and
        // writes B; all child lengths are valid, so only real checksum coverage
        // can reject this mutation.
        write_len_prefixed(writer, &Leaf(&self.calls))
    }
}

#[test]
fn actual_nested_frame_still_rejects_same_length_checksum_drift() {
    for flags in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let value = NestedChecksumDrift {
            calls: Cell::new(0),
        };
        assert!(matches!(
            write_frame_to_writer(&value, &mut Vec::new()),
            Err(Error::ChecksumMismatch)
        ));
        assert_eq!(value.calls.get(), 4);
    }
}

#[test]
fn immutable_stream_reuses_nested_lengths_and_splits_overfull_plans() {
    struct Nested<'a> {
        depth: usize,
        visits: &'a Cell<usize>,
    }
    impl SerializePayload for Nested<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            if self.depth == 0 {
                self.visits.set(self.visits.get() + 1);
                return writer.write_all(&[7; 129]).map_err(Error::from);
            }
            let child = Nested {
                depth: self.depth - 1,
                visits: self.visits,
            };
            if self.depth.is_multiple_of(2) {
                write_fixed_len_prefixed(writer, &child)
            } else {
                write_len_prefixed(writer, &child)
            }
        }
    }
    for flags in [0, header_flags::COMPACT_LEN, default_encode_flags()] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let visits = Cell::new(0);
        let nested = Nested {
            depth: 10,
            visits: &visits,
        };
        let mut expected = Vec::new();
        nested.serialize(&mut Encoder::new(&mut expected)).unwrap();
        assert_eq!(visits.replace(0), 11);
        let mut actual = Vec::new();
        Encoder::new(&mut actual)
            .write_immutable_payload(&nested)
            .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(visits.replace(0), 2);
        let mut scoped = Vec::new();
        with_decode_limits_scope(crate::canonical_decode_limits(1024), || {
            Encoder::new(&mut scoped)
                .write_immutable_payload(&nested)
                .unwrap();
        });
        assert_eq!(scoped, expected);
        assert_eq!(visits.get(), 11);
        for count in [0, 1, 127, 128, 129, 2048] {
            let rows = vec![vec![vec![1u16, 2, 3]; count], vec![vec![], vec![4]]];
            let mut expected = Vec::new();
            serialize_to_buffer(&rows, &mut expected).unwrap();
            let mut actual = Vec::new();
            Encoder::new(&mut actual)
                .write_immutable_payload(&rows)
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
}

/// A small measured field reaches the stream in a single write, including embedded
/// frame headers and both widths of a compact prefix.
#[test]
fn immutable_stream_stages_only_fields_within_the_stack_scratch() {
    struct Parts<'a>(&'a [u8]);
    impl SerializePayload for Parts<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            for chunk in self.0.chunks(7) {
                encoder.write_all(chunk)?;
            }
            Ok(())
        }
    }
    struct Row<'a>(Parts<'a>);
    impl SerializePayload for Row<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            write_frame_with_prefix(&42_u64, encoder, |out, len| {
                write_len_header(out, len as u64).map_err(Error::from)
            })?;
            write_len_prefixed(encoder, &self.0)
        }
    }
    struct Field<'a>(Row<'a>);
    impl SerializePayload for Field<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            write_fixed_len_prefixed(encoder, &self.0)
        }
    }
    #[derive(Default)]
    struct Sink {
        sizes: Vec<usize>,
        bytes: Vec<u8>,
    }
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.sizes.push(bytes.len());
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for flags in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flags);
        // A field of exactly the scratch size is one write. A longer one
        // continues directly to the destination in its original chunks.
        struct Chunks<'a>(Parts<'a>);
        impl SerializePayload for Chunks<'_> {
            fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
                write_len_prefixed(encoder, &self.0)
            }
        }
        for size in [2048, 2049] {
            let bytes = vec![0x31; size];
            let field = Chunks(Parts(&bytes));
            let mut expected = Vec::new();
            serialize_to_buffer(&field, &mut expected).unwrap();
            let mut sink = Sink::default();
            Encoder::new(&mut sink)
                .write_immutable_payload(&field)
                .unwrap();
            assert_eq!(sink.bytes, expected);
            assert_eq!(sink.sizes.contains(&size), size == 2048);
        }
        for size in [0, 127, 128, 1900, 2048, 2049, 4096] {
            let bytes = vec![0xa7; size];
            let field = Field(Row(Parts(&bytes)));
            let mut expected = Vec::new();
            serialize_to_buffer(&field, &mut expected).unwrap();
            let mut sink = Sink::default();
            Encoder::new(&mut sink)
                .write_immutable_payload(&field)
                .unwrap();
            assert_eq!(sink.bytes, expected);
            if size <= 1900 {
                assert_eq!(sink.sizes, [8, expected.len() - 8]);
            } else {
                assert!(sink.sizes.len() > 2);
            }
        }
    }
}

/// Equal total lengths do not excuse shifted child boundaries. The original
/// sticky overrun also survives a serializer swallowing the child error.
#[test]
fn immutable_stream_rejects_compensating_child_size_changes() {
    struct Switch(Cell<bool>);
    impl SerializePayload for Switch {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let (left, right) = if self.0.replace(true) {
                (&b"ab"[..], &b"c"[..])
            } else {
                (&b"a"[..], &b"bc"[..])
            };
            let _ignored = write_len_prefixed(writer, &Bytes(left));
            let _ignored = write_len_prefixed(writer, &Bytes(right));
            Ok(())
        }
    }
    struct Parent(Switch);
    impl SerializePayload for Parent {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let _ignored = write_len_prefixed(writer, &self.0);
            Ok(())
        }
    }
    let mut emitted = Vec::new();
    let result =
        Encoder::new(&mut emitted).write_immutable_payload(&Parent(Switch(Cell::new(false))));
    assert!(matches!(result, Err(Error::LengthMismatch)));
}

/// A full table still holds the length of the wide branch at its start.
#[test]
fn immutable_stream_keeps_measured_ancestors_of_a_wide_branch() {
    struct Wide<'a>(&'a Cell<usize>);
    impl SerializePayload for Wide<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            self.0.set(self.0.get() + 1);
            for _ in 0..256 {
                write_len_prefixed(encoder, &Bytes(b"payload"))?;
            }
            Ok(())
        }
    }
    struct Parent<'a>(&'a Wide<'a>);
    impl SerializePayload for Parent<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(encoder, self.0)
        }
    }
    struct Root<'a>(Parent<'a>);
    impl SerializePayload for Root<'_> {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(encoder, &self.0)
        }
    }
    let visits = Cell::new(0);
    let wide = Wide(&visits);
    let source = Root(Parent(&wide));
    let mut expected = Vec::new();
    serialize_to_buffer(&source, &mut expected).unwrap();
    visits.set(0);
    let mut actual = Vec::new();
    Encoder::new(&mut actual)
        .write_immutable_payload(&source)
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        visits.get(),
        2,
        "measure the wide branch once and emit it once"
    );
}

#[test]
fn immutable_stream_enforces_measured_children_and_destination_errors() {
    struct Changed(Cell<bool>);
    impl SerializePayload for Changed {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(
                writer,
                &Bytes(if self.0.replace(true) { b"long" } else { b"x" }),
            )
        }
    }
    struct Parent<T>(T);
    impl<T: SerializePayload> SerializePayload for Parent<T> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(writer, &self.0)
        }
    }
    assert!(matches!(
        Encoder::new(&mut Vec::new()).write_immutable_payload(&Parent(Changed(Cell::new(false)))),
        Err(Error::LengthMismatch)
    ));
    let mut destination = Destination::default();
    destination.steps.extend([Step::Accept(1), Step::Error]);
    let result = Encoder::new(&mut destination).write_immutable_payload(&Parent(Bytes(b"payload")));
    assert!(result.is_err());
    assert_eq!(destination.bytes.len(), 1);
}

#[test]
fn immutable_stream_keeps_exact_bounds_and_original_metered_charges() {
    let rows = vec![vec![1_u16, 2, 3], vec![4, 5]];
    let run = |reuse| {
        let mut out = Vec::new();
        let mut budget = EncodeWorkBudget::new(1_000_000, 1_000_000);
        let limits = EncodeWorkLimits {
            max_frame_bytes: 1_000_000,
            max_byte_visits: 1_000_000,
            max_operations: 1_000_000,
            max_depth: 128,
        };
        with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(limits, || {
                let mut encoder = Encoder::new(&mut out);
                if reuse {
                    encoder.write_immutable_payload(&rows)
                } else {
                    rows.serialize(&mut encoder)
                }
            })
        })
        .unwrap()
        .unwrap();
        assert!(budget.remaining_byte_visits() < 1_000_000);
        (
            out,
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    assert_eq!(run(true), run(false));
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out);
    assert!(matches!(
        encoder.with_exact_length(0, |writer| writer.write_immutable_payload(&rows)),
        Err(Error::LengthMismatch)
    ));
    assert!(encoder.write_all(b"after").is_err());
    assert!(out.is_empty());
}

#[test]
fn recorded_prefixes_retain_exact_offsets_and_reject_changed_children() {
    struct Outer<T>(T);
    impl<T: SerializePayload> SerializePayload for Outer<T> {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(dst, &self.0)
        }
    }
    for layout in [WireLayout::Compact, WireLayout::Dense, WireLayout::Fixed] {
        let _layout = WireLayoutGuard::enter(layout);
        for n in [0, 1, 127, 128, 129, 2016, 2048] {
            let value = Outer(Outer(Bytes(&[0x81; 2048][..n])));
            let mut expected = Vec::new();
            serialize_to_buffer(&value, &mut expected).unwrap();
            let mut actual = Vec::new();
            Encoder::new(&mut actual)
                .write_immutable_payload(&value)
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
    // The outer length stays the same even though both prefix widths change.
    struct Swap(Cell<bool>);
    impl SerializePayload for Swap {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            let n = if self.0.replace(true) { 127 } else { 128 };
            write_len_prefixed(dst, &Bytes(&[1; 128][..n]))?;
            write_len_prefixed(dst, &Bytes(&[2; 128][..255 - n]))
        }
    }
    let _layout = WireLayoutGuard::enter(WireLayout::Compact);
    let mut out = Vec::new();
    assert!(matches!(
        Encoder::new(&mut out).write_immutable_payload(&Outer(Swap(Cell::new(false)))),
        Err(Error::LengthMismatch)
    ));
}

#[test]
fn immutable_sequence_rejects_a_replaced_field_destination_even_if_ignored() {
    struct Redirect;
    impl SerializePayload for Redirect {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            writer.write_all(&[42])?;
            *writer = Encoder::new(Box::leak(Box::new(io::sink())));
            Ok(())
        }
    }
    struct IgnoreError(VecDeque<Redirect>);
    impl SerializePayload for IgnoreError {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let _ = self.0.serialize(writer);
            Ok(())
        }
    }

    let value = IgnoreError(VecDeque::from([Redirect]));
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut out = Vec::new();
        let result = Encoder::new(&mut out).write_immutable_payload(&value);
        assert!(matches!(result, Err(Error::LengthMismatch)));
        // Only the count and field prefix reached the caller.
        assert_eq!(out.len(), seq_len_prefix_len(1) + len_prefix_len(1));
    }
}

#[test]
fn immutable_field_scratch_backpatches_after_the_preorder_table_is_full() {
    struct FieldRows(Vec<Vec<u8>>);
    impl SerializePayload for FieldRows {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            write_fixed_len_prefixed(encoder, &self.0)
        }
    }

    // Several empty elements exhaust the length table before the final wide
    // compact prefix. Its final width must fit in the already measured field.
    let mut rows = vec![Vec::new(); 140];
    rows.push(vec![0x5f; 150]);
    let value = FieldRows(rows);
    for flags in [0, header_flags::COMPACT_LEN] {
        let _layout = DecodeFlagsGuard::enter(flags);
        let mut expected = Vec::new();
        serialize_to_buffer(&value, &mut expected).unwrap();
        let mut actual = Vec::new();
        Encoder::new(&mut actual)
            .write_immutable_payload(&value)
            .unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn nested_prefixes_use_the_written_length_in_buffers_and_scratch() {
    struct Inner<'a>(WireLayout, &'a [u8]);
    impl SerializePayload for Inner<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            let _layout = WireLayoutGuard::enter(self.0);
            write_len_prefixed(writer, &Bytes(self.1))
        }
    }
    struct Outer<'a>(Inner<'a>);
    impl SerializePayload for Outer<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            writer.write_all(&[0x42])?;
            write_fixed_len_prefixed(writer, &self.0)
        }
    }

    // The outer length includes any bytes added while widening the inner prefix.
    for (len, varint) in [
        (0, &[0][..]),
        (1, &[1]),
        (127, &[0x7f]),
        (128, &[0x80, 1]),
        (16_383, &[0xff, 0x7f]),
        (16_384, &[0x80, 0x80, 1]),
    ] {
        let body: Vec<_> = (0..len).map(|i| i as u8).collect();
        let fixed = (len as u64).to_le_bytes();
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let prefix = if layout == WireLayout::Fixed {
                &fixed[..]
            } else {
                varint
            };
            let outer = ((prefix.len() + len) as u64).to_le_bytes();
            let expected = [&[0x42][..], &outer, prefix, &body].concat();
            let value = Outer(Inner(layout, &body));
            let mut out = Vec::new();
            serialize_to_buffer(&value, &mut out).unwrap();
            assert_eq!(out, expected);

            let n = expected.len();
            let mut scratch = vec![0xa5; n + 1];
            // For a wide varint, the body fits but the final prefix does not.
            assert_eq!(
                Encoder::try_scratch(&value, &mut scratch[..n - 1]).unwrap(),
                None
            );
            assert_eq!(scratch[n - 1], 0xa5);
            let result = Encoder::try_scratch(&value, &mut scratch[..n]).unwrap();
            assert_eq!(result, Some((n, layout != WireLayout::Fixed)));
            assert_eq!(&scratch[..n], expected);
            assert_eq!(scratch[n], 0xa5);
        }
    }
}

#[test]
fn scratch_matches_bare_compact_at_prefix_boundaries_and_restores_the_layout() {
    use crate::codec::{encode_adaptive, encode_adaptive_into_scratch};
    let _layout = WireLayoutGuard::enter(WireLayout::Dense);
    let _context = EncodeContextGuard::enter();
    for size in [0, 1, 116, 117, 118, 119, 120, 127, 128, 2048, 16376] {
        let rows = vec![vec![vec![7u8; size]]];
        let expected = encode_adaptive(&rows);
        let mut bytes = vec![0xa5; expected.len() + 1];
        for n in [0, expected.len() - 1, expected.len(), expected.len() + 1] {
            bytes.fill(0xa5);
            let used = encode_adaptive_into_scratch(&rows, &mut bytes[..n]).unwrap();
            assert_eq!(used, (n >= expected.len()).then_some(expected.len()));
            if let Some(len) = used {
                assert_eq!(&bytes[..len], &expected);
                assert_eq!(bytes[len], 0xa5);
            }
            assert_eq!(effective_layout(), WireLayout::Dense);
            assert!(!compact_len_used());
        }
    }
    assert_eq!(
        encode_adaptive_into_scratch(&Bytes(&[]), &mut []).unwrap(),
        Some(0)
    );
}

#[test]
fn scratch_rejects_suppressed_overflow_and_propagates_codec_errors() {
    use crate::codec::encode_adaptive_into_scratch;
    struct Suppress;
    impl SerializePayload for Suppress {
        fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error> {
            let _ = write_len_prefixed(encoder, &Bytes(&[0; 128]));
            Ok(())
        }
    }
    // 129 fits the complete body and the initial one-byte reservation only.
    for n in [0, 1, 128, 129] {
        assert_eq!(
            encode_adaptive_into_scratch(&Suppress, &mut vec![0; n]).unwrap(),
            None
        );
    }
    struct Failure;
    impl SerializePayload for Failure {
        fn serialize(&self, _: &mut Encoder<'_>) -> Result<(), Error> {
            Err(Error::NonCanonicalEncoding)
        }
    }
    assert!(matches!(
        encode_adaptive_into_scratch(&Failure, &mut [0; 16]),
        Err(Error::NonCanonicalEncoding)
    ));
}

#[test]
fn unmetered_root_copy_keeps_exact_capacity_and_allocation_charges() {
    assert!(unmetered_encode_root());
    {
        let _depth = EncodeValueDepthGuard::enter().unwrap();
        assert!(!at_encode_value_root());
        assert!(!unmetered_encode_root());
    }
    for bytes in [&[][..], &[5, 6, 7][..], &[0xaa; 141][..]] {
        let copy = copy_encoded_bytes(bytes).unwrap();
        assert_eq!(copy, bytes);
        assert_eq!(copy.capacity(), bytes.len());
    }
    with_decode_limits_scope(DecodeLimits::new(64, 64, 64, 3, 64), || {
        assert!(!unmetered_encode_root());
        assert!(at_encode_value_root());
        assert_eq!(copy_encoded_bytes(&[1, 2, 3]).unwrap(), [1, 2, 3]);
        assert!(copy_encoded_bytes(&[4]).is_err());
    });
    assert!(unmetered_encode_root());
}

#[test]
fn scratch_declines_metered_work_before_touching_the_source_or_destination() {
    #[derive(crate::NoritoSchema)]
    #[norito_schema(name = "norito::tests::Unvisited")]
    struct Unvisited;
    impl SerializePayload for Unvisited {
        fn serialize(&self, _: &mut Encoder<'_>) -> Result<(), Error> {
            panic!("bounded scopes must skip speculative encoding")
        }
    }
    let attempt = || {
        assert!(!unmetered_encode_root());
        let mut bytes = [0xaa; 4];
        assert_eq!(
            crate::codec::encode_adaptive_into_scratch(&Unvisited, &mut bytes).unwrap(),
            None
        );
        assert_eq!(bytes, [0xaa; 4]);
        let mut frame = [0xee; 128];
        assert_eq!(
            try_canonical_frame_into_scratch(&Unvisited, &mut frame).unwrap(),
            None
        );
        assert_eq!(frame, [0xee; 128]);
    };
    with_decode_limits_scope(crate::canonical_decode_limits(1024), attempt);
    let mut budget = EncodeWorkBudget::new(1024, 1024);
    let limits = EncodeWorkLimits {
        max_frame_bytes: 1024,
        max_byte_visits: 1024,
        max_operations: 1024,
        max_depth: 16,
    };
    with_cumulative_encode_work(&mut budget, || {
        with_bounded_encode_work(limits, || {
            attempt();
            Ok(())
        })
    })
    .unwrap()
    .unwrap();
    assert_eq!(budget.remaining_byte_visits(), 1024);
    assert_eq!(budget.remaining_operations(), 1024);
}

#[test]
fn canonical_frame_scratch_preserves_header_padding_and_compact_usage() {
    fn check<T: NoritoSerialize>(value: &T) {
        let expected = crate::encode_canonical(value).unwrap();
        let mut bytes = vec![0xa5; expected.len() + 1];
        for cap in [
            0,
            Header::SIZE - 1,
            expected.len() - 1,
            expected.len(),
            expected.len() + 1,
        ] {
            bytes.fill(0xa5);
            let result = try_canonical_frame_into_scratch(value, &mut bytes[..cap]).unwrap();
            assert_eq!(result, (cap >= expected.len()).then_some(expected.len()));
            if let Some(n) = result {
                assert_eq!(&bytes[..n], expected);
                assert_eq!(bytes[n], 0xa5);
            }
        }
    }
    let _layout = WireLayoutGuard::enter(WireLayout::Dense);
    let _context = EncodeContextGuard::enter();
    check(&0u8);
    check(&u128::MAX);
    check(&vec![vec![0x5fu8; 127], vec![1; 128], vec![42; 2048]]);
    assert_eq!(effective_layout(), WireLayout::Dense);
    assert!(!compact_len_used());
}

#[test]
fn immutable_stream_stages_unrecorded_siblings_and_retries_large_values() {
    struct Item<'a>(&'a Cell<usize>, &'a [u8]);
    impl SerializePayload for Item<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            self.0.set(self.0.get() + 1);
            writer.write_all(self.1)?;
            Ok(())
        }
    }
    struct Branch<'a>(&'a Cell<usize>);
    impl SerializePayload for Branch<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            for _ in 0..128 {
                write_len_prefixed(writer, &Bytes(&[0; 32]))?;
            }
            write_fixed_len_prefixed(writer, &Item(self.0, &[0xa1; 2048]))?;
            write_len_prefixed(writer, &Item(self.0, &[0xb2; 128]))?;
            write_len_prefixed(writer, &Bytes(&[0xc3; 2049]))?;
            write_len_prefixed(writer, &Bytes(&[0xd4; 13]))
        }
    }
    struct Root<'a>(Branch<'a>);
    impl SerializePayload for Root<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(writer, &self.0)
        }
    }
    for layout in [WireLayout::Compact, WireLayout::Dense, WireLayout::Fixed] {
        let _layout = WireLayoutGuard::enter(layout);
        let visits = Cell::new(0);
        let value = Root(Branch(&visits));
        let mut expected = vec![];
        serialize_to_buffer(&value, &mut expected).unwrap();
        visits.set(0);
        let mut actual = vec![];
        Encoder::new(&mut actual)
            .write_immutable_payload(&value)
            .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(
            visits.get(),
            4,
            "measure each in the ancestor and then stage it once"
        );
    }
}

#[test]
fn repeated_immutable_stream_reuses_only_its_own_complete_measurements() {
    struct Visits<'a>(&'a Cell<usize>, &'a Cell<usize>);
    impl SerializePayload for Visits<'_> {
        fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
            self.0.set(self.0.get() + 1);
            writer.write_all(&[7; 2050][..self.1.get()])?;
            Ok(())
        }
    }
    let visits = Cell::new(0);
    let len = Cell::new(2049);
    let value = vec![Visits(&visits, &len)];
    let pair = RepeatedImmutablePayload::new(&value);
    let run = || {
        visits.set(0);
        let mut out = Vec::new();
        pair.serialize(&mut Encoder::new(&mut out))?;
        Ok::<_, Error>((out, visits.get()))
    };
    let (first, count) = run().unwrap();
    assert_eq!(count, 2);
    assert_eq!(run().unwrap(), (first.clone(), 1));
    assert_eq!(run().unwrap(), (first.clone(), 2));
    // The retained length cannot authorize even one extra byte. A failed
    // replay consumes the plan so a later stream measures a fresh value.
    len.set(2050);
    assert!(matches!(run(), Err(Error::LengthMismatch)));
    assert_eq!(run().unwrap().1, 2);
    {
        let _layout = WireLayoutGuard::enter(WireLayout::Fixed);
        assert_eq!(run().unwrap().1, 2);
    }
    len.set(2049);
    assert_eq!(run().unwrap(), (first.clone(), 2));
    let limits = DecodeLimits::new(10, 10, 10, 10, 10);
    assert_eq!(
        with_decode_limits_scope(limits, run).unwrap(),
        (first.clone(), 2)
    );
    assert_eq!(run().unwrap(), (first, 2));
}

#[test]
fn repeated_immutable_stream_checks_nested_and_spilled_lengths() {
    // The large outer vec, the nested vecs and their large rows exceed both
    // the 16 saved stream lengths and the ordinary 128 preorder slots.
    let row = vec![vec![3_u8; 3]; 132];
    let mut rows = vec![row; 20];
    for child in &mut rows {
        child.push(vec![1; 2048]);
        child.push(vec![2; 2049]);
    }
    for layout in [WireLayout::Compact, WireLayout::Dense, WireLayout::Fixed] {
        let _guard = WireLayoutGuard::enter(layout);
        let mut expected = Vec::new();
        rows.serialize(&mut Encoder::new(&mut expected)).unwrap();
        let pair = RepeatedImmutablePayload::new(&rows);
        for _ in 0..2 {
            let mut actual = Vec::new();
            pair.serialize(&mut Encoder::new(&mut actual)).unwrap();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn repeated_immutable_stream_declines_a_warm_plan_under_bounded_work() {
    let rows = vec![vec![9u8; 4096]; 2];
    let pair = RepeatedImmutablePayload::new(&rows);
    pair.serialize(&mut Encoder::new(&mut std::io::sink()))
        .unwrap();
    let run = |value: &dyn SerializePayload| {
        let mut budget = EncodeWorkBudget::new(1_000_000, 1_000_000);
        let limits = EncodeWorkLimits {
            max_frame_bytes: 1_000_000,
            max_byte_visits: 1_000_000,
            max_operations: 1_000_000,
            max_depth: 128,
        };
        with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(limits, || {
                value.serialize(&mut Encoder::new(&mut std::io::sink()))
            })
        })
        .unwrap()
        .unwrap();
        (
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    assert_eq!(run(&pair), run(&rows));
}

#[test]
fn counted_array_children_match_backpatched_bytes_and_retain_limits() {
    struct ArrayField<const N: usize>;
    impl<const N: usize> SerializePayload for ArrayField<N> {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            dst.write_array(&[23_u8; N])?;
            Ok(())
        }
    }
    struct Fields;
    impl SerializePayload for Fields {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            write_len_prefixed(dst, &ArrayField::<0>)?;
            write_len_prefixed(dst, &ArrayField::<127>)?;
            write_len_prefixed(dst, &ArrayField::<128>)?;
            write_fixed_len_prefixed(dst, &ArrayField::<8>)
        }
    }
    for layout in [WireLayout::Compact, WireLayout::Fixed, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut bytes = Vec::new();
        Fields
            .serialize(&mut Encoder::for_buffer(&mut bytes))
            .unwrap();
        let size = bytes.len();
        assert_eq!(encoded_payload_len(&Fields).unwrap(), size);
        assert_eq!(encoded_payload_len_bounded(&Fields, size).unwrap(), size);
        assert!(matches!(
            encoded_payload_len_bounded(&Fields, size - 1),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::Other
        ));
        assert!(matches!(
            encoded_payload_len_bounded(&ArrayField::<128>, 127),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::Other
        ));
        assert_eq!(encoded_payload_len(&Fields).unwrap(), size);
    }
    let measure = |value: &dyn SerializePayload| {
        let mut budget = EncodeWorkBudget::new(256, 16);
        let limits = EncodeWorkLimits {
            max_frame_bytes: 256,
            max_byte_visits: 256,
            max_operations: 16,
            max_depth: 8,
        };
        let len = with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(limits, || encoded_payload_len(value))
        })
        .unwrap()
        .unwrap();
        (
            len,
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    assert_eq!(measure(&ArrayField::<0>), measure(&Bytes(&[])));
    assert_eq!(measure(&ArrayField::<128>), measure(&Bytes(&[23; 128])));
    let mut counter = LengthCountingWriter::default();
    counter.len = usize::MAX;
    let mut dst = Encoder::for_counting(&mut counter);
    assert!(dst.write_array(&[1]).is_err());
    assert!(dst.write_array(&[]).is_err());
    assert!(matches!(counter.finish(), Err(Error::LengthMismatch)));
}

#[test]
fn framing_keeps_layout_and_live_compact_marker_across_nested_passes() {
    struct Nested;
    impl SerializePayload for Nested {
        fn serialize(&self, dst: &mut Encoder<'_>) -> Result<(), Error> {
            let prior = compact_len_used();
            {
                let _inner = EncodeContextGuard::enter();
                let _layout = WireLayoutGuard::enter(WireLayout::Compact);
                let mut buf = Vec::new();
                write_len_prefixed(&mut Encoder::for_buffer(&mut buf), &7u8)?;
                assert_eq!(buf, [1, 7]);
                assert!(compact_len_used());
            }
            assert_eq!(prior, compact_len_used());
            dst.write_all(&[12; 128])?;
            Ok(())
        }
    }
    for layout in [WireLayout::Compact, WireLayout::Fixed, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let compact = compact_len_enabled_for_flags(layout.code());
        let mut expected = if compact {
            vec![0x80, 1]
        } else {
            128u64.to_le_bytes().to_vec()
        };
        expected.extend_from_slice(&[12; 128]);
        for stream in [false, true] {
            let _outer = EncodeContextGuard::enter();
            let mut bytes = Vec::new();
            let mut dst = if stream {
                Encoder::new(&mut bytes)
            } else {
                Encoder::for_buffer(&mut bytes)
            };
            write_len_prefixed(&mut dst, &Nested).unwrap();
            assert_eq!(bytes, expected);
            assert_eq!(compact_len_used(), compact);
        }
        let _outer = EncodeContextGuard::enter();
        let (result, cmp) =
            Encoder::compare_against(&expected, |dst| write_len_prefixed(dst, &Nested));
        result.unwrap();
        assert!(cmp.is_complete());
        assert_eq!(compact_len_used(), compact);
    }
    for prefix in [&[0x80u8][..], &[0x80, 0], &[0xff; 10]] {
        assert!(matches!(
            decode_varint_from_slice(prefix),
            Err(Error::LengthMismatch)
        ));
    }
}
