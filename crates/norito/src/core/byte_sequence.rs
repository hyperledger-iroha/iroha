//! Advertised element-sequence traversal with caller-owned byte destinations.

use super::*;

/// Decode a byte element sequence into an already owned destination prefix.
///
/// This follows `ConstVec<u8>` framing. Minor 0 uses fixed or compact
/// per-element lengths and dense stores raw bytes. Returns the number of
/// initialized bytes and exact source consumption. Trailing bytes are left for
/// the caller's boundary policy. On error, destination contents are unspecified.
/// Sequence, field, cumulative and nesting accounting remain active; neither
/// element spans nor destination backing are allocated by this function.
///
/// # Errors
/// Returns a fixed framing or resource error for malformed input, exceeded
/// limits, or a declared count larger than the caller's destination.
#[doc(hidden)]
pub fn decode_byte_element_sequence_into(
    bytes: &[u8],
    destination: &mut [u8],
) -> Result<(usize, usize), Error> {
    let header = SequenceHeader::read(bytes)?;
    let count = header.count;
    if count > destination.len() {
        return Err(Error::LengthMismatch);
    }
    if is_dense_layout_code(header.flags) {
        let (raw, end) = header.raw_bytes();
        destination[..count].copy_from_slice(raw);
        note_payload_access(bytes, end);
        return Ok((count, end));
    }
    if count != 0
        && byte_run_fits(count)
        && let Some((body, used)) = canonical_byte_run(&header)
        && copy_byte_run(body, header.flags, &mut destination[..count])?
    {
        // The last scalar reaches furthest, even for a context starting inside the run.
        record_slice_access(&bytes[used - 1..used], 1);
        return Ok((count, used));
    }
    decode_ordered_bytes(&header, destination)
}

/// Walk unproven framing and report refusals at their original element.
fn decode_ordered_bytes(
    header: &SequenceHeader<'_>,
    destination: &mut [u8],
) -> Result<(usize, usize), Error> {
    let bytes = header.bytes;
    let mut index = 0;
    let used = header.visit(|span| {
        let element = span.get(bytes)?;
        record_slice_access(element, span.len());
        // A byte has a total, fixed-width scalar decoder. Retain the same
        // field/depth gates without installing the arbitrary-decoder panic
        // hook (whose process-lived Box is outside this caller's custody).
        check_decode_field_length(
            u64::try_from(element.len()).map_err(|_| Error::LengthMismatch)?,
        )?;
        let _depth = DecodeDepthGuard::enter()?;
        let value = read_byte_value(element)?;
        if element.len() != 1 {
            return Err(Error::LengthMismatch);
        }
        destination[index] = value;
        index += 1;
        Ok(())
    })?;
    note_payload_access(bytes, used);
    Ok((header.count, used))
}

/// The scalar relation shared by u8 slice, archived and element decoding.
pub(super) fn read_byte_value(bytes: &[u8]) -> Result<u8, Error> {
    bytes.first().copied().ok_or_else(|| Error::LengthMismatch)
}

/// Little-endian fixed-width length one; its first byte is also the compact varint `1`.
pub(super) const LENGTH_ONE: [u8; 8] = 1_u64.to_le_bytes();

/// Per-element stride of canonical `[len = 1][byte]` framing under `flags`.
pub(super) fn byte_element_stride(flags: u8) -> usize {
    if compact_len_enabled_for_flags(flags) {
        2
    } else {
        LENGTH_ONE.len() + 1
    }
}

/// Whether `body` is exactly a run of canonical `[len = 1][byte]` elements.
///
/// The compact prefix of length one is the single shortest varint `0x01`; the fixed prefix is
/// the eight-byte little-endian one. Any other prefix, including an overlong varint or another
/// length, is left to the per-element decoder and its original rejection.
fn canonical_byte_element_body(body: &[u8], flags: u8) -> bool {
    if compact_len_enabled_for_flags(flags) {
        body.len().is_multiple_of(2)
            && body
                .as_chunks::<2>()
                .0
                .iter()
                .all(|element| element[0] == LENGTH_ONE[0])
    } else {
        let stride = byte_element_stride(flags);
        body.len().is_multiple_of(stride)
            && body
                .chunks_exact(stride)
                .all(|element| element[..LENGTH_ONE.len()] == LENGTH_ONE)
    }
}

/// Yield the byte of every canonical element in `body`.
fn byte_element_values(body: &[u8], flags: u8) -> impl Iterator<Item = u8> + '_ {
    let stride = byte_element_stride(flags);
    body.chunks_exact(stride)
        .map(move |element| element[stride - 1])
}

/// Prove only the declared run. Its enclosing field owns any suffix.
fn canonical_byte_run<'a>(header: &SequenceHeader<'a>) -> Option<(&'a [u8], usize)> {
    let len = header
        .count
        .checked_mul(byte_element_stride(header.flags))?;
    let used = header.offset.checked_add(len)?;
    let body = header.bytes.get(header.offset..used)?;
    canonical_byte_element_body(body, header.flags).then_some((body, used))
}

/// Skip the scan if any field would fail. The header has already paid for
/// the count. Every byte needs one field unit at the same additional depth.
fn byte_run_fits(count: usize) -> bool {
    DECODE_NESTING_DEPTH.get() != usize::MAX
        && active_decode_limits_remaining().is_none_or(|limits| {
            limits.max_field_bytes() != 0
                && limits.max_nesting_depth() != 0
                && limits.max_total_allocated_bytes() >= count
        })
}

/// Copy a nonempty canonical run. Shared counters may change after the
/// read-only probe, so the actual charges remain authoritative.
fn copy_byte_run(body: &[u8], flags: u8, out: &mut [u8]) -> Result<bool, Error> {
    budget_scope::with_active(|layers| {
        let count = limit_to_u64(out.len());
        let values = byte_element_values(body, flags);
        if layers.len() > 1 {
            // Shared counters cannot be debited atomically as a group. Keep
            // one ordered charge per field and stop at the refusing prefix.
            for (index, (slot, value)) in out.iter_mut().zip(values).enumerate() {
                if let Err(error) = reserve_allocation_in(layers, 1) {
                    let stride = byte_element_stride(flags);
                    record_slice_access(&body[index * stride..], stride - 1);
                    return Err(error);
                }
                *slot = value;
            }
        } else {
            // A failed single-counter debit leaves it untouched. Replay in
            // order to charge and write exactly the admitted prefix.
            if let Some(layer) = layers.get(0) {
                let budget = &layer.budget;
                let limit = limit_to_u64(budget.limits.max_total_allocated_bytes());
                if charge_atomic_budget(&budget.counters.total_allocated_bytes, count, limit)
                    .is_err()
                {
                    return Ok(false);
                }
            }
            for (slot, value) in out.iter_mut().zip(values) {
                *slot = value;
            }
        }
        Ok(true)
    })
}

/// Inspect an exact body of individually framed bytes after the caller admitted its count.
///
/// This coalesces only the stateless per-field check of repeated `inspect_len_from_slice`.
/// The caller owns the original sequence charge, destination and any depth checks.
/// Dense layouts, insufficient field ceilings and malformed bodies return `None` without
/// recording access. The caller must then perform its ordinary ordered walk, which
/// determines the first rejection and preserves any already written prefix.
#[doc(hidden)]
pub fn inspect_framed_byte_elements(
    body: &[u8],
    count: usize,
) -> Option<impl Iterator<Item = u8> + '_> {
    let flags = effective_layout_flags();
    let stride = byte_element_stride(flags);
    if is_dense_layout_code(flags)
        || count.checked_mul(stride)? != body.len()
        || budget_scope::tightest_limits().field_bytes < 1
        || !canonical_byte_element_body(body, flags)
    {
        return None;
    }
    if count != 0 {
        // The last prefix reaches furthest. Inspecting the prefixes alone leaves the
        // final byte for the enclosing decoder's own payload consumption policy.
        record_slice_access(&body[body.len() - stride..], stride - 1);
    }
    Some(byte_element_values(body, flags))
}

/// Decode an element-framed `[u8; N]` value whose framing is canonical.
///
/// Returns `Ok(None)` without side effects for any other input; the per-element decoder then
/// accepts or rejects it exactly as before. For canonical input this performs that decoder's
/// per-element field ceiling check once (it is identical for every element) and records the
/// same consumed range.
pub(super) fn decode_canonical_byte_array<const N: usize>(
    bytes: &[u8],
    flags: u8,
) -> Result<Option<([u8; N], usize)>, Error> {
    let Some(used) = N.checked_mul(byte_element_stride(flags)) else {
        return Ok(None);
    };
    let Some(body) = bytes.get(..used) else {
        return Ok(None);
    };
    let mut out = [0_u8; N];
    if compact_len_enabled_for_flags(flags) {
        for (slot, &[prefix, byte]) in out.iter_mut().zip(body.as_chunks::<2>().0) {
            if prefix != LENGTH_ONE[0] {
                return Ok(None);
            }
            *slot = byte;
        }
    } else {
        for (slot, element) in out.iter_mut().zip(body.as_chunks::<9>().0) {
            if element[..8] != LENGTH_ONE {
                return Ok(None);
            }
            *slot = element[8];
        }
    }
    if N != 0 {
        check_decode_field_length(1)?;
    }
    record_slice_access(bytes, used);
    Ok(Some((out, used)))
}

/// Decode a canonically framed one-byte element sequence without per-element field decoders.
///
/// The caller has charged the count and checked the minimum extent. For an
/// exact minor-0 run, preserve span, field, destination and depth charges in
/// order. Other inputs use the ordinary planner with the same admitted count.
#[inline(never)]
pub(super) fn decode_byte_element_sequence(
    header: &SequenceHeader<'_>,
) -> Result<Option<(Vec<u8>, usize)>, Error> {
    let Some((body, used)) = canonical_byte_run(header) else {
        return Ok(None);
    };
    let SequenceHeader {
        bytes,
        count,
        flags,
        ..
    } = *header;
    reserve_decode_sequence_storage::<SequenceSpan>(count)?;
    if count != 0 {
        check_decode_field_length(1)?;
        reserve_decode_allocation_units(count)?;
    }
    note_payload_access(bytes, used);
    // The caller selects this path only for u8. Keep the same storage
    // admission before allocating the vector that the caller takes over.
    let storage = reserve_decode_sequence_storage::<u8>(count)?;
    let mut values = Vec::new();
    values
        .try_reserve(count)
        .map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(storage),
        })?;
    if count != 0 {
        // Every element enters the same single nesting level and leaves it again.
        drop(DecodeDepthGuard::enter()?);
    }
    values.extend(byte_element_values(body, flags));
    Ok(Some((values, used)))
}

/// Decode the raw layout shared by `Vec<u8>` and dense byte sequences.
pub(super) fn decode_raw_byte_sequence(bytes: &[u8]) -> Result<(Vec<u8>, usize), Error> {
    let (slice, end) = take_prefixed_slice(bytes, 0, read_seq_len_slice)?;
    let mut raw = try_decode_vec_with_capacity::<u8>(slice.len())?;
    raw.extend_from_slice(slice);
    Ok((raw, end))
}

/// Only `u8` implements the byte reconstruction hook. Scalar width alone
/// would incorrectly select other one-byte types such as `bool` and `i8`.
pub(super) fn is_dense_byte_sequence<'a, T: DeserializePayload<'a>>() -> bool {
    dense_layout_active() && T::__norito_from_byte_elements(Vec::new()).is_ok()
}

/// Stream raw bytes into a collection whose count and storage have already
/// been admitted, without creating a temporary vector or per-element spans.
pub(super) fn visit_raw_bytes<'a, T: DeserializePayload<'a>>(
    header: &SequenceHeader<'_>,
    mut on_value: impl FnMut(T) -> Result<(), Error>,
) -> Result<usize, Error> {
    let (raw, end) = header.raw_bytes();
    record_slice_access(header.bytes, end);
    for byte in raw.chunks_exact(1) {
        on_value(T::__norito_scalar(byte)?)?;
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(values: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_element_sequence::<u8, _>(&mut Encoder::for_buffer(&mut bytes), values.iter())
            .unwrap();
        bytes
    }

    #[test]
    fn byte_sequence_sources_keep_access_and_destination_charges_in_order() {
        for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let values = [0x01, 0xff];
            let mut vector = Vec::new();
            write_seq_len(&mut vector, values.len() as u64).unwrap();
            vector.extend_from_slice(&values);
            for (mut bytes, is_vector) in [(vector, true), (encode(&values), false)] {
                let raw = is_vector || flags == DENSE_LAYOUT_CODE;
                let used = bytes.len();
                bytes.push(0xee);
                let read = || {
                    if is_vector {
                        decode_vec_from_slice_serial::<u8>(&bytes)
                    } else {
                        decode_element_sequence_from_slice_serial::<u8>(&bytes)
                    }
                };
                // The count and output cost one byte each per element.
                // Framed elements also incur a span and a one-byte field.
                let cost = values.len()
                    * if raw {
                        2
                    } else {
                        3 + size_of::<SequenceSpan>()
                    };
                for limit in [cost - 1, cost] {
                    let _payload = PayloadCtxGuard::enter(&bytes);
                    let limits = DecodeLimits::new(2, 1, 2, limit, 1);
                    let (result, usage) = with_decode_limits_measured(limits, read);
                    assert_eq!(usage.total_elements(), 2);
                    if limit == cost {
                        assert_eq!(result.unwrap(), (values.to_vec(), used));
                        assert_eq!(usage.total_allocated_bytes(), cost);
                        assert_eq!(payload_ctx_max_access(), Some(used));
                    } else {
                        assert!(matches!(result, Err(Error::TotalAllocationExceeded { .. })));
                        assert_eq!(usage.total_allocated_bytes(), cost - values.len());
                        let accessed = if raw { used - values.len() } else { used };
                        assert_eq!(payload_ctx_max_access(), Some(accessed));
                    }
                }
            }
        }
    }

    #[test]
    fn one_byte_non_byte_types_keep_field_framing_and_validation() {
        for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let mut bytes = Vec::new();
            write_seq_len(&mut bytes, 1).unwrap();
            write_len_to_vec_with_flags(&mut bytes, 1, flags);
            bytes.push(0xff);
            let used = bytes.len();
            bytes.push(0xee);
            assert_eq!(
                decode_element_sequence_from_slice_serial::<i8>(&bytes).unwrap(),
                (vec![-1], used)
            );
            assert_eq!(
                decode_vec_from_slice_serial::<i8>(&bytes).unwrap(),
                (vec![-1], used)
            );
            assert!(decode_element_sequence_from_slice_serial::<bool>(&bytes).is_err());
            assert!(decode_vec_from_slice_serial::<bool>(&bytes).is_err());
        }
    }

    #[test]
    fn framed_byte_inspection_tracks_only_prefixes_and_leaves_rejections_to_the_caller() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let bytes = encode(&[0x11, 0x22, 0x33]);
            let body = &bytes[8..];
            let _payload = PayloadCtxGuard::enter(&bytes);
            let limits = DecodeLimits::new(3, 0, 3, 3, 0);
            with_decode_limits_scope(limits, || {
                assert!(inspect_framed_byte_elements(body, 3).is_none());
            });
            assert!(inspect_framed_byte_elements(body, usize::MAX).is_none());
            assert!(inspect_framed_byte_elements(body, 2).is_none());
            assert!(inspect_framed_byte_elements(&body[1..], 3).is_none());
            assert_eq!(payload_ctx_max_access(), Some(0));
            assert_eq!(
                inspect_framed_byte_elements(body, 3)
                    .unwrap()
                    .collect::<Vec<_>>(),
                [0x11, 0x22, 0x33],
            );
            assert_eq!(payload_ctx_max_access(), Some(bytes.len() - 1));
            let mut bad = body.to_vec();
            bad[body.len() - 2] = 0x80;
            assert!(inspect_framed_byte_elements(&bad, 3).is_none());
        }
        let _flags = DecodeFlagsGuard::enter(DENSE_LAYOUT_CODE);
        assert!(inspect_framed_byte_elements(&[1, 3], 1).is_none());
    }

    #[test]
    fn caller_storage_matches_generic_sequence_under_every_advertised_layout() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            for values in [&[][..], &[0x11, 0x22, 0x33][..]] {
                let bytes = encode(values);
                let mut output = [0; 3];
                let (len, used) = decode_byte_element_sequence_into(&bytes, &mut output).unwrap();
                let (generic, generic_used) =
                    decode_element_sequence_from_slice_serial::<u8>(&bytes).unwrap();
                assert_eq!(len, values.len());
                assert_eq!(&output[..len], values);
                assert_eq!(generic, values);
                assert_eq!(used, generic_used);
                assert_eq!(used, bytes.len());
                let mut trailing = bytes.clone();
                trailing.extend_from_slice(&[0xff, 0x00]);
                assert_eq!(
                    decode_byte_element_sequence_into(&trailing, &mut output).unwrap(),
                    (len, used)
                );
                if !values.is_empty() {
                    assert!(matches!(
                        decode_byte_element_sequence_into(&bytes, &mut output[..len - 1]),
                        Err(Error::LengthMismatch)
                    ));
                }
            }
        }
    }

    fn ordered_into(bytes: &[u8], output: &mut [u8]) -> Result<(usize, usize), Error> {
        let header = SequenceHeader::read(bytes)?;
        if header.count > output.len() {
            return Err(Error::LengthMismatch);
        }
        decode_ordered_bytes(&header, output)
    }

    /// Compare the full observation, including partial writes and the failing prefix.
    fn compare_caller_storage(bytes: &[u8], capacity: usize, limits: DecodeLimits) {
        let observe = |ordered| {
            let _payload = PayloadCtxGuard::enter(bytes);
            let mut output = vec![0xcc; capacity];
            let (result, usage) = with_decode_limits_measured(limits, || {
                if ordered {
                    ordered_into(bytes, &mut output)
                } else {
                    decode_byte_element_sequence_into(bytes, &mut output)
                }
            });
            (
                result.map_err(|e| format!("{e:?}")),
                usage,
                payload_ctx_max_access(),
                output,
            )
        };
        assert_eq!(
            observe(false),
            observe(true),
            "{limits:?}, capacity {capacity}"
        );
    }

    #[test]
    fn caller_storage_matches_ordered_at_every_cap_and_partial_debit() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            for count in [0, 1, 4, 33, 1953] {
                let values: Vec<_> = (0..count).map(|i| i as u8).collect();
                let mut bytes = encode(&values);
                bytes.extend_from_slice(&[1, 0xff]);
                let exact = DecodeLimits::new(count, 1, count, 2 * count, 1);
                compare_caller_storage(&bytes, count, exact);
                compare_caller_storage(
                    &bytes,
                    count + 1,
                    DecodeLimits::new(count, 0, count, 2 * count, 0),
                );
                if count == 0 {
                    continue;
                }
                compare_caller_storage(&bytes, count - 1, exact);
                for limits in [
                    DecodeLimits::new(count - 1, 1, count, 2 * count, 1),
                    DecodeLimits::new(count, 0, count, 2 * count, 1),
                    DecodeLimits::new(count, 1, count - 1, 2 * count, 1),
                    DecodeLimits::new(count, 1, count, 2 * count, 0),
                ] {
                    compare_caller_storage(&bytes, count + 1, limits);
                }
                let check_cap = |cap| {
                    compare_caller_storage(
                        &bytes,
                        count + 1,
                        DecodeLimits::new(count, 1, count, cap, 1),
                    );
                };
                if count <= 4 {
                    (0..=2 * count + 1).for_each(check_cap);
                } else {
                    [count - 1, count, 2 * count - 1, 2 * count + 1]
                        .into_iter()
                        .for_each(check_cap);
                }
            }
        }
    }

    #[test]
    fn caller_storage_preserves_refusal_order_on_malformed_runs() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let valid = encode(&[0x11, 0x22, 0x33]);
            let check = |bytes: &[u8]| {
                for limits in [
                    DecodeLimits::new(3, usize::MAX, 3, usize::MAX, 1),
                    DecodeLimits::new(3, 1, 3, 4, 1),
                    DecodeLimits::new(3, 0, 3, 3, 0),
                    DecodeLimits::new(3, 1, 3, 6, 0),
                ] {
                    compare_caller_storage(bytes, 3, limits);
                }
            };
            for end in 0..valid.len() {
                check(&valid[..end]);
            }
            check(&u64::MAX.to_le_bytes());
            for i in 0..3 {
                let start = 8 + i * byte_element_stride(flags);
                for prefix in [0, 2, 0xff] {
                    let mut bad = valid.clone();
                    bad[start] = prefix;
                    bad.push(0x55);
                    check(&bad);
                }
                let mut bad = valid.clone();
                if flags == 0 {
                    bad[start + 7] = 1;
                } else {
                    bad.splice(start..=start, [0x81, 0]);
                }
                check(&bad);
            }
        }
    }

    #[test]
    fn caller_storage_keeps_layer_provenance_depth_and_relative_access() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let bytes = encode(&[0x11, 0x22, 0x33]);
            for (outer, inner) in [(7, 6), (6, 6), (7, 5), (5, 4), (4, 6)] {
                for depth in [1, 2] {
                    let observe = |ordered| {
                        let _payload = PayloadCtxGuard::enter(&bytes[8..]);
                        let mut output = [0xcc; 4];
                        let mut inner_usage = None;
                        let inner_limits = DecodeLimits::new(3, 1, 3, inner, 1);
                        let outer_limits = DecodeLimits::new(3, 1, 4, outer, depth);
                        let run = || {
                            if ordered {
                                ordered_into(&bytes, &mut output)
                            } else {
                                decode_byte_element_sequence_into(&bytes, &mut output)
                            }
                        };
                        let (result, outer_usage) =
                            with_decode_limits_measured(outer_limits, || {
                                enforce_decode_sequence_length(1).unwrap();
                                let _depth = DecodeDepthGuard::enter().unwrap();
                                classify_decode_attempt(|| {
                                    let (result, usage) =
                                        with_decode_limits_measured(inner_limits, run);
                                    inner_usage = Some(usage);
                                    result
                                })
                            });
                        let result = result.map_err(|e| {
                            (
                                e.kind(),
                                e.refused_by_enclosing_layer(),
                                e.error().decode_resource_error(),
                            )
                        });
                        (
                            result,
                            outer_usage,
                            inner_usage,
                            payload_ctx_max_access(),
                            output,
                        )
                    };
                    assert_eq!(observe(false), observe(true), "{outer} {inner} {depth}");
                }
            }
        }
    }

    #[test]
    fn caller_storage_rechecks_a_shared_debit_after_the_probe() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let bytes = encode(&[0x11, 0x22, 0x33]);
            for nested in [false, true] {
                let _payload = PayloadCtxGuard::enter(&bytes);
                let mut output = [0xcc; 3];
                let context = DecodeBudgetContext::new(DecodeLimits::new(3, 1, 3, 6, 1));
                let run = || {
                    context.with(|| {
                        let header = SequenceHeader::read(&bytes).unwrap();
                        assert!(byte_run_fits(header.count));
                        let (body, _) = canonical_byte_run(&header).unwrap();
                        // Model another user of this counter spending one unit during the scan.
                        reserve_decode_allocation(1).unwrap();
                        copy_byte_run(body, flags, &mut output)
                    })
                };
                if nested {
                    let (result, usage) =
                        with_decode_limits_measured(DecodeLimits::new(3, 1, 3, 7, 1), run);
                    assert!(matches!(
                        result,
                        Err(Error::TotalAllocationExceeded {
                            attempted: 7,
                            limit: 6
                        })
                    ));
                    assert_eq!(usage.total_allocated_bytes(), 7);
                    assert_eq!(context.consumed_allocated_bytes(), 6);
                    assert_eq!(output, [0x11, 0x22, 0xcc]);
                    assert_eq!(payload_ctx_max_access(), Some(bytes.len() - 1));
                } else {
                    let mut run = run;
                    assert!(!run().unwrap());
                    assert_eq!(context.consumed_allocated_bytes(), 4);
                    assert_eq!(output, [0xcc; 3]);
                    assert_eq!(payload_ctx_max_access(), Some(8));
                }
            }
        }
    }

    #[test]
    fn planned_count_width_and_cumulative_charges_match_the_checked_visitor() {
        for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
            let _flags = DecodeFlagsGuard::enter(flags);
            for count in [0_usize, 1, 127, 128] {
                let mut bytes = Vec::new();
                write_seq_len(&mut bytes, count as u64).unwrap();
                for i in 0..count {
                    write_len_to_vec_with_flags(&mut bytes, 2, flags);
                    bytes.extend_from_slice(&(i as u16).to_le_bytes());
                }
                let used = bytes.len();
                bytes.push(0xff);
                let cost = count * (1 + core::mem::size_of::<SequenceSpan>() + 2);
                let limits = DecodeLimits::new(count, 2, count, cost, 8);
                let (plan, usage) =
                    with_decode_limits_measured(limits, || plan_binary_sequence(&bytes, flags));
                let plan = plan.unwrap();
                assert_eq!(plan.used, used);
                assert_eq!(usage.total_elements(), count);
                assert_eq!(usage.total_allocated_bytes(), cost);

                let mut scratch = vec![SequenceSpan { start: 0, end: 0 }; count];
                let (prepared, prepared_usage) = with_decode_limits_measured(limits, || {
                    prepare_element_sequence(&bytes, &mut scratch)
                });
                assert_eq!(prepared.unwrap().used(), used);
                assert_eq!(scratch, plan.spans);
                assert_eq!(prepared_usage, usage);

                let (inspected, inspection_usage) =
                    with_decode_limits_measured(limits, || inspect_element_sequence(&bytes));
                assert_eq!(inspected.unwrap(), (count, used));
                assert_eq!(inspection_usage.total_elements(), 0);
                assert_eq!(inspection_usage.total_allocated_bytes(), count * 2);

                let mut visited = Vec::new();
                let consumed = visit_binary_sequence_with_count(&bytes, flags, count, |span| {
                    visited.push(span);
                    Ok(())
                })
                .unwrap();
                assert_eq!(consumed, used);
                assert_eq!(visited, plan.spans);
                let (values, consumed) =
                    decode_element_sequence_from_slice_serial::<u16>(&bytes).unwrap();
                assert_eq!(consumed, used);
                assert_eq!(values, (0..count as u16).collect::<Vec<_>>());
                let mut seen = 0_u16;
                let consumed = SequenceHeader::read(&bytes)
                    .unwrap()
                    .decode_elements::<u16>(|value| {
                        assert_eq!(value, seen);
                        seen += 1;
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(consumed, used);
                assert_eq!(usize::from(seen), count);
            }
        }
    }

    #[test]
    fn plan_charges_span_storage_before_reading_an_incomplete_element() {
        for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let mut bytes = Vec::new();
            write_seq_len(&mut bytes, 1).unwrap();
            write_len_to_vec_with_flags(&mut bytes, 2, flags);
            bytes.push(0x11);
            let span = 1 + core::mem::size_of::<SequenceSpan>();
            let plan = |budget| {
                with_decode_limits_measured(DecodeLimits::new(1, 2, 1, budget, 8), || {
                    plan_binary_sequence(&bytes, flags)
                })
            };
            let (result, usage) = plan(span - 1);
            assert!(
                matches!(result, Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == span as u64)
            );
            assert_eq!(usage.total_allocated_bytes(), 1);
            let (result, usage) = plan(span);
            assert!(
                matches!(result, Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == (span + 2) as u64)
            );
            assert_eq!(usage.total_allocated_bytes(), span);
            let (result, usage) = plan(span + 2);
            assert!(matches!(result, Err(Error::LengthMismatch)));
            assert_eq!(usage.total_allocated_bytes(), span + 2);
        }
    }

    #[test]
    fn truncated_element_framing_is_rejected_before_any_plan_allocation() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            // Four declared elements need at least four element prefixes; only one
            // one-byte element follows the count.
            let mut bytes = 4_u64.to_le_bytes().to_vec();
            write_len_to_vec_with_flags(&mut bytes, 1, flags);
            bytes.push(0x51);
            // Count admission keeps its existing per-element charge. No credit remains
            // for a SequenceSpan allocation; the framing reason must win first.
            let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 4, usize::MAX);
            let (result, usage) =
                with_decode_limits_measured(limits, || plan_binary_sequence(&bytes, flags));
            assert!(
                matches!(result, Err(Error::LengthMismatch)),
                "flags {flags:#x}"
            );
            assert_eq!(usage.total_allocated_bytes(), 4, "flags {flags:#x}");
        }
    }

    #[test]
    fn malformed_lengths_offsets_and_limits_share_the_canonical_relation() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let valid = encode(&[0x41, 0x42]);
            let mut output = [0; 2];
            let mut bad = valid.clone();
            bad[8] = 3;
            assert!(decode_byte_element_sequence_into(&bad, &mut output).is_err());
            assert!(decode_element_sequence_from_slice_serial::<u8>(&bad).is_err());
            for len in 0..valid.len() {
                assert!(decode_byte_element_sequence_into(&valid[..len], &mut output).is_err());
                assert!(decode_element_sequence_from_slice_serial::<u8>(&valid[..len]).is_err());
            }
            for limits in [
                DecodeLimits::new(1, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
                DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX),
                DecodeLimits::new(usize::MAX, usize::MAX, 1, usize::MAX, usize::MAX),
                DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 1, usize::MAX),
                DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0),
            ] {
                assert!(
                    with_decode_limits(limits, || decode_byte_element_sequence_into(
                        &valid,
                        &mut output
                    ))
                    .unwrap_err()
                    .is_decode_resource_limit()
                );
            }
        }
    }

    #[test]
    fn fixed_value_error_preserves_display_without_becoming_a_resource_failure() {
        let error = Error::InvalidValue {
            context: "public key",
        };
        assert_eq!(error.to_string(), "invalid public key");
        assert!(!error.is_decode_resource_limit());
    }

    #[test]
    fn original_borrowed_sequence_visitor_rejects_reserved_layout_count_and_truncated_spans() {
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let values = [0x11, 0x22, 0x33];
            let bytes = encode(&values);
            let (count, _) = read_seq_len_slice(&bytes).unwrap();
            let mut visited = Vec::new();
            let used = visit_binary_sequence_with_count(&bytes, flags, count, |span| {
                assert!(std::ptr::eq(
                    span.get(&bytes)?.as_ptr(),
                    bytes[span.start..].as_ptr()
                ));
                visited.push(span.get(&bytes)?[0]);
                Ok(())
            })
            .unwrap();
            assert_eq!(visited, values);
            assert_eq!(used, bytes.len());
            assert!(
                visit_binary_sequence_with_count(&bytes, flags, count + 1, |_| Ok(())).is_err()
            );
            assert!(
                visit_binary_sequence_with_count(&bytes[..bytes.len() - 1], flags, count, |_| Ok(
                    ()
                ))
                .is_err()
            );
            assert!(visit_binary_sequence_with_count(&bytes, 0xff, count, |_| Ok(())).is_err());
            let mut trailing = bytes.clone();
            trailing.push(0x55);
            assert_eq!(
                visit_binary_sequence_with_count(&trailing, flags, count, |_| Ok(())).unwrap(),
                used,
                "enclosing canonical field must independently reject this explicit suffix"
            );
        }
    }
}
