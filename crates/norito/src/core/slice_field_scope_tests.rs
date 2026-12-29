//! Prefix charges and inherited payload state for the transaction slice readers.

use super::*;

#[test]
fn charged_prefix_keeps_layout_access_order_and_original_counters() {
    for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
        let outer = DecodeBudgetContext::new(DecodeLimits::new(10, 10, 10, 10, 4));
        let inner = DecodeBudgetContext::new(DecodeLimits::new(9, 9, 9, 7, 4));
        let read = |length: u8| {
            let prefix = u64::from(length).to_le_bytes();
            let width = if compact_len_enabled_for_flags(flags) {
                1
            } else {
                8
            };
            // The advertised layout takes precedence over the ambient one.
            let ambient = if flags == 0 {
                header_flags::COMPACT_LEN
            } else {
                0
            };
            with_payload_ctx_flags(&prefix, ambient, || {
                let result = read_len_from_slice_with_flags(&prefix, flags);
                assert_eq!(payload_ctx_max_access(), Some(width));
                result.map(|(value, used)| {
                    assert_eq!(used, width);
                    value
                })
            })
        };
        outer.with(|| {
            inner.with(|| {
                outer.clone().with(|| {
                    assert!(matches!(
                        read(10),
                        Err(Error::FieldLengthExceeded {
                            length: 10,
                            limit: 9
                        })
                    ));
                    assert_eq!(read(5).unwrap(), 5);
                    assert!(matches!(
                        read(3),
                        Err(Error::TotalAllocationExceeded {
                            attempted: 8,
                            limit: 7
                        })
                    ));
                    assert_eq!(outer.consumed_allocated_bytes(), 8);
                    assert_eq!(inner.consumed_allocated_bytes(), 5);
                    assert_eq!(read(2).unwrap(), 2);
                    assert_eq!(read(0).unwrap(), 0);
                })
            })
        });
        assert_eq!(outer.consumed_allocated_bytes(), 10);
        assert_eq!(inner.consumed_allocated_bytes(), 7);
    }
}

#[test]
fn prefix_refusal_retains_attempt_origin_and_rejects_malformed_input_first() {
    let empty = DecodeLimits::new(0, 0, 0, 0, 0);
    let read = || read_len_from_slice_with_flags(&[1], header_flags::COMPACT_LEN);
    with_decode_limits_scope(empty, || {
        let enclosing = classify_decode_attempt(read).unwrap_err();
        assert_eq!(enclosing.kind(), DecodeAttemptErrorKind::EnclosingLimit);
        let own = classify_decode_attempt(|| with_decode_limits(empty, read)).unwrap_err();
        assert_eq!(own.kind(), DecodeAttemptErrorKind::Invalid);
        for bytes in [&[0x80, 0][..], &[0x80], &[0xff; 10]] {
            with_payload_ctx(bytes, || {
                assert!(matches!(
                    read_len_from_slice_with_flags(bytes, header_flags::COMPACT_LEN),
                    Err(Error::LengthMismatch)
                ));
                assert_eq!(payload_ctx_max_access(), Some(0));
            });
        }
    });
}

#[derive(Debug)]
struct Probe;
impl<'a> DeserializePayload<'a> for Probe {
    fn deserialize(_: &'a Archived<Self>) -> Self {
        Self
    }
}
impl<'a> DecodeFromSlice<'a> for Probe {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let payload = payload_ctx_state().unwrap();
        assert_eq!(payload.schema, Some([7; 16]));
        assert_eq!(payload.base, bytes.as_ptr());
        assert_eq!(effective_decode_flags(), Some(header_flags::COMPACT_LEN));
        let _dense = DecodeFlagsGuard::enter(DENSE_LAYOUT_CODE);
        let budget = DecodeLimits::new(4, 4, 4, 2, 1);
        with_decode_limits(budget, || {
            let (len, _) = read_len_from_slice_with_flags(bytes, header_flags::COMPACT_LEN)?;
            if len == 0 {
                panic!("probe unwind");
            }
            Ok((Self, len))
        })
    }
}

#[test]
fn slice_field_restores_parent_scope_on_success_error_and_unwind() {
    let bytes = [0xff, 2, 2, 3, 0];
    let budget = DecodeBudgetContext::new(DecodeLimits::new(9, 9, 9, 10, 1));
    budget.with(|| {
        with_payload_ctx_schema_and_flags(&bytes, [7; 16], 0, || {
            {
                let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
                assert_eq!(
                    decode_field_canonical_from_slice::<Probe>(&bytes[1..3])
                        .unwrap()
                        .1,
                    2
                );
                assert_eq!(payload_ctx_max_access(), Some(3));
                assert!(matches!(
                    decode_field_canonical_from_slice::<Probe>(&bytes[2..]),
                    Err(Error::LengthMismatch)
                ));
                // The failed exact-consumption check records only the child's prefix.
                assert_eq!(payload_ctx_max_access(), Some(3));
                assert!(matches!(
                    decode_field_canonical_from_slice::<Probe>(&bytes[3..]),
                    Err(Error::TotalAllocationExceeded {
                        attempted: 3,
                        limit: 2
                    })
                ));
                assert_eq!(payload_ctx_max_access(), Some(4));
                #[cfg(panic = "unwind")]
                {
                    let result = std::panic::catch_unwind(|| {
                        let _ = decode_field_canonical_from_slice::<Probe>(&bytes[4..]);
                    });
                    assert!(result.is_err());
                    assert_eq!(payload_ctx_max_access(), Some(5));
                }
                assert_eq!(effective_decode_flags(), Some(header_flags::COMPACT_LEN));
                assert_eq!(payload_ctx_state().unwrap().base, bytes.as_ptr());
            }
            assert_eq!(effective_decode_flags(), Some(0));
            assert_eq!(budget.consumed_allocated_bytes(), 7);
            reserve_decode_allocation(3).unwrap();
        })
    });
    assert_eq!(budget.consumed_allocated_bytes(), 10);
}

#[test]
fn record_decoder_observes_live_limits_and_charges_before_body_extent() {
    let bytes = [2, 2, 9, 3, 1];
    let outer = DecodeBudgetContext::new(DecodeLimits::new(8, 8, 8, 10, 3));
    let inner = DecodeBudgetContext::new(DecodeLimits::new(8, 8, 8, 1, 3));
    outer.with(|| {
        with_payload_ctx_schema_and_flags(&bytes, [7; 16], header_flags::COMPACT_LEN, || {
            with_slice_record_decoder(|record| {
                let mut offset = 0;
                let _ambient = DecodeFlagsGuard::enter(0);
                let first = record.take_field(&bytes, &mut offset).unwrap();
                assert_eq!(first, &[2, 9]);
                record
                    .with_layout(|| record.decode_slice::<Probe>(first))
                    .unwrap();
                assert_eq!(effective_decode_flags(), Some(0));
                assert_eq!(outer.consumed_allocated_bytes(), 4);
                assert_eq!(payload_ctx_max_access(), Some(3));
                // The next prefix uses the record's layout and the nested
                // limit installed after the reader was created.
                let result = inner.with(|| record.take_field(&bytes, &mut offset));
                assert!(matches!(
                    result,
                    Err(Error::TotalAllocationExceeded {
                        attempted: 3,
                        limit: 1
                    })
                ));
                assert_eq!(offset, 3);
                assert_eq!(payload_ctx_max_access(), Some(4));
                assert_eq!(inner.consumed_allocated_bytes(), 0);
                assert_eq!(outer.consumed_allocated_bytes(), 7);
                assert!(matches!(
                    record.take_field(&bytes, &mut offset),
                    Err(Error::LengthMismatch)
                ));
                assert_eq!(offset, 3);
                assert_eq!(outer.consumed_allocated_bytes(), 10);
            });
        });
    });
}

#[test]
fn record_decoder_preserves_exact_consumption_and_layout_on_failure() {
    let bytes = [2, 1, 1];
    with_payload_ctx_schema_and_flags(&bytes, [7; 16], header_flags::COMPACT_LEN, || {
        with_slice_record_decoder(|record| {
            let _ambient = DecodeFlagsGuard::enter(0);
            assert!(matches!(
                record.with_layout(|| record.decode_slice::<Probe>(&bytes)),
                Err(Error::LengthMismatch)
            ));
            assert_eq!(effective_decode_flags(), Some(0));
            #[cfg(panic = "unwind")]
            {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    record.with_layout(|| panic!("unwind inside a record"));
                }));
                assert!(result.is_err());
                assert_eq!(effective_decode_flags(), Some(0));
            }
        });
    });
}
