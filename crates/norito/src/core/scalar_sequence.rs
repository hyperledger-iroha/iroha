//! Fixed-width scalar sequences with constant auxiliary storage.

use super::*;

const MAX_WIDTH: usize = size_of::<u128>();
const MAX_STRIDE: usize = size_of::<u64>() + MAX_WIDTH;

/// Emit complete length-prefixed fields in blocks. Only built-in scalar
/// conversions reach this path, so a count sink can use the exact stride.
#[inline]
pub(super) fn encode<T, const WIDTH: usize>(
    values: &[T],
    writer: &mut Encoder<'_>,
    with_count: bool,
    to_bytes: impl Fn(&T) -> [u8; WIDTH],
) -> Result<(), Error> {
    const { assert!(WIDTH > 0 && WIDTH <= MAX_WIDTH) };
    let flags = effective_layout_flags();
    validate_layout_code(flags)?;
    let compact = compact_len_enabled_for_flags(flags);
    let prefix = if compact { 1 } else { 8 };
    let stride = prefix + WIDTH;
    let body = values
        .len()
        .checked_mul(stride)
        .ok_or(Error::LengthMismatch)?;
    let count_len = if with_count {
        seq_len_prefix_len_with_flags(values.len(), flags)
    } else {
        0
    };
    let total = body.checked_add(count_len).ok_or(Error::LengthMismatch)?;
    if !writer.count_measured_bytes(total)? {
        writer.reserve_scalar_slice(total)?;
        if compact {
            write_blocks::<1, _, WIDTH>(writer, values, to_bytes, flags, count_len)?;
        } else {
            write_blocks::<8, _, WIDTH>(writer, values, to_bytes, flags, count_len)?;
        }
    }
    if compact {
        note_compact_len_emitted();
    }
    Ok(())
}

// Keep both widths constant inside the loop. The fixed prefix has seven
// zero high bytes, initialized just once because each run reuses the slots.
fn write_blocks<const PREFIX: usize, T, const WIDTH: usize>(
    writer: &mut Encoder<'_>,
    values: &[T],
    to_bytes: impl Fn(&T) -> [u8; WIDTH],
    flags: u8,
    count_len: usize,
) -> Result<(), Error> {
    let stride = PREFIX + WIDTH;
    // Include the count in the first write. Keep its slots out of later
    // runs so the field offsets (and fixed prefix padding) never shift.
    let mut small;
    let mut large;
    let block: &mut [u8] = if values.len() <= 3 {
        small = [0_u8; 8 + 3 * MAX_STRIDE];
        &mut small
    } else {
        large = [0_u8; 64 * MAX_STRIDE];
        &mut large
    };
    if count_len != 0 {
        let count = u64::try_from(values.len()).map_err(|_| Error::LengthMismatch)?;
        write_seq_len_with_flags(&mut &mut block[..count_len], count, flags)?;
    }
    let mut start = 0;
    for run in values.chunks((block.len() - count_len) / stride) {
        let end = count_len + run.len() * stride;
        for (field, value) in block[count_len..end].chunks_exact_mut(stride).zip(run) {
            field[0] = WIDTH as u8;
            field[PREFIX..].copy_from_slice(&to_bytes(value));
        }
        writer.write_all(&block[start..end])?;
        start = count_len;
    }
    Ok(())
}

/// Select the reader in a constant so non-scalar collections never instantiate
/// it. The uniform framing check requires a one-byte compact length.
pub(super) const fn select<T: for<'de> DeserializePayload<'de>, R: Copy>(
    reader: R,
) -> Option<(usize, R)> {
    match <T as DeserializePayload<'static>>::__NORITO_SCALAR_WIDTH {
        Some(width @ 1..=127) => Some((width, reader)),
        _ => None,
    }
}

/// Commit a uniform run only after checking every advertised prefix. A single
/// counter can admit all its field bytes atomically. Multiple budgets, a lost
/// race or a tight limit require the ordered walk for exact partial charges.
#[inline]
fn admit_uniform(header: &SequenceHeader<'_>, width: usize, prefix: usize) -> Option<usize> {
    let stride = prefix + width;
    let len = header.count.checked_mul(stride)?;
    let body = header.bytes[header.offset..].get(..len)?;
    let amount = limit_to_u64(header.count * width);
    budget_scope::with_active(|layers| {
        if layers.len() > 1 {
            return None;
        }
        let budget = layers.get(0).map(|layer| &layer.budget);
        if let Some(budget) = budget {
            // Don't scan a large untrusted body if a limit already rules it out.
            let charged = budget
                .counters
                .total_allocated_bytes
                .load(Ordering::Relaxed);
            let limit = limit_to_u64(budget.limits.max_total_allocated_bytes());
            if width > budget.limits.max_field_bytes() || amount > limit.saturating_sub(charged) {
                return None;
            }
        }
        let mut fields = body.chunks_exact(stride);
        let valid = if prefix == 1 {
            fields.all(|field| field[0] == width as u8)
        } else {
            let expected = (width as u64).to_le_bytes();
            fields.all(|field| field[..8] == expected)
        };
        if !valid {
            return None;
        }
        if let Some(budget) = budget {
            charge_atomic_budget(
                &budget.counters.total_allocated_bytes,
                amount,
                limit_to_u64(budget.limits.max_total_allocated_bytes()),
            )
            .ok()?;
        }
        Some(header.offset + len)
    })
}

/// Vectors admit their output only after all the fields have been framed.
#[inline]
pub(super) fn decode<T>(bytes: &[u8], width: usize) -> Result<(Vec<T>, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    decode_into(&SequenceHeader::read(bytes)?, width, try_decode_exact_vec)
}

/// Other collections already admitted the destination before the count charge.
#[inline]
pub(super) fn decode_reserved<T, C>(
    header: &SequenceHeader<'_>,
    width: usize,
    output: C,
) -> Result<(C, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<T>,
{
    decode_into(header, width, |_| Ok(output))
}

/// Preserve the logical span charge, even though a constant stride replaces
/// the span table. Framing precedes value checks and insertion, so a late
/// framing error still wins over an invalid scalar or a duplicate set entry.
#[inline]
fn decode_into<T, C>(
    header: &SequenceHeader<'_>,
    width: usize,
    destination: impl FnOnce(usize) -> Result<C, Error>,
) -> Result<(C, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<T>,
{
    let bytes = header.bytes;
    reserve_decode_sequence_storage::<SequenceSpan>(header.count)?;
    let prefix = if compact_len_enabled_for_flags(header.flags) {
        1
    } else {
        8
    };
    // A single access record from `bytes` cannot describe a payload context
    // starting inside this sequence. Preserve individual reads in that case.
    let overlap = payload_ctx_state()
        .is_some_and(|ctx| ctx.base > bytes.as_ptr() && ctx.base < bytes.as_ptr_range().end);
    let mut uniform = !overlap;
    let used = if uniform && let Some(end) = admit_uniform(header, width, prefix) {
        end
    } else {
        header.visit(|span| {
            uniform &= span.len() == width;
            Ok(())
        })?
    };
    note_payload_access(bytes, used);
    let mut values = destination(header.count)?;
    if uniform {
        if header.count != 0 {
            // No scalar recurses or changes the nesting level between fields.
            checked_decode_depth(1)?;
        }
        for field in bytes[header.offset..used].chunks_exact(prefix + width) {
            values.push_decoded(T::__norito_scalar(&field[prefix..])?)?;
        }
    } else {
        // Revisit the admitted prefixes without charging twice.
        let mut offset = header.offset;
        for _ in 0..header.count {
            let (field, end) = take_length_prefixed_field(bytes, offset)?;
            record_slice_access(field, field.len());
            values.push_decoded(decode_canonical_value(field)?)?;
            offset = end;
        }
    }
    Ok((values, used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    const WIDE: DecodeLimits = DecodeLimits::new(65536, 65536, 65536, 1 << 24, 8);
    type Reader<T> = fn(&[u8]) -> Result<(Vec<T>, usize), Error>;

    fn compare<T>(input: &[u8], outer: DecodeLimits, inner: DecodeLimits)
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload + Debug,
    {
        // The general planner is the reference for both public entry points.
        let measure = |reader: Reader<T>| {
            with_payload_ctx(input, || {
                let single = with_decode_limits_measured(inner, || reader(input));
                let single_access = payload_ctx_max_access();
                let _fresh = PayloadCtxGuard::enter(input);
                let result = with_decode_limits_measured(outer, || {
                    with_decode_limits_measured(inner, || reader(input))
                });
                (
                    format!("{single:?} {result:?}"),
                    single_access,
                    payload_ctx_max_access(),
                )
            })
        };
        let expected =
            measure(|bytes| decode_sequence_values::<T>(bytes, SequenceEncoding::Fields));
        for actual in [
            measure(decode_vec_from_slice_serial::<T>),
            measure(decode_element_sequence_from_slice_serial::<T>),
        ] {
            assert_eq!(actual, expected, "input={input:02x?}, {outer:?}, {inner:?}");
        }
    }

    #[test]
    fn scalar_vectors_preserve_partial_payload_access() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut wire = Vec::new();
            serialize_to_buffer(&vec![1u32, 2, 3], &mut wire).unwrap();
            for start in 0..=wire.len() {
                let access = |read: Reader<u32>| {
                    with_payload_ctx(&wire[start..], || {
                        read(&wire).unwrap();
                        payload_ctx_max_access()
                    })
                };
                assert_eq!(
                    access(decode_vec_from_slice_serial),
                    access(|bytes| decode_sequence_values(bytes, SequenceEncoding::Fields)),
                    "{layout:?} at {start}",
                );
            }
        }
    }

    #[test]
    fn scalar_vectors_match_plans_at_each_budget_boundary() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut wire = Vec::new();
            serialize_to_buffer(&vec![1u32, 2, u32::MAX], &mut wire).unwrap();
            wire.extend_from_slice(&[0xaa, 0xbb]);
            let total = 3 * (1 + size_of::<SequenceSpan>() + 2 * size_of::<u32>());
            for bytes in 0..=total {
                let limits = DecodeLimits::new(3, 4, 3, bytes, 1);
                compare::<u32>(&wire, WIDE, limits);
                compare::<u32>(&wire, limits, WIDE);
            }
            for limits in [
                DecodeLimits::new(2, 4, 3, total, 1),
                DecodeLimits::new(3, 3, 3, total, 1),
                DecodeLimits::new(3, 4, 2, total, 1),
                DecodeLimits::new(3, 4, 3, total, 0),
            ] {
                compare::<u32>(&wire, WIDE, limits);
            }
            wire.clear();
            serialize_to_buffer(&Vec::<u32>::new(), &mut wire).unwrap();
            compare::<u32>(&wire, WIDE, DecodeLimits::new(0, 0, 0, 0, 0));
        }
    }

    #[test]
    fn scalar_vectors_match_plans_on_bad_framing_and_invalid_values() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut wire = vec![];
            serialize_to_buffer(&vec![true, false, true], &mut wire).unwrap();
            for end in 0..=wire.len() {
                compare::<bool>(&wire[..end], WIDE, WIDE);
            }
            // A bad first tag must not mask a later framing error.
            let last = wire.len() - 1;
            let stride = if layout == WireLayout::Fixed { 9 } else { 2 };
            wire[last - 2 * stride] = 3;
            compare::<bool>(&wire, WIDE, WIDE);
            for prefix in [0, 2, 0x80, 0xff] {
                wire[last + 1 - stride] = prefix;
                compare::<bool>(&wire, WIDE, WIDE);
            }
            wire.clear();
            serialize_to_buffer(&vec![1u32, 0, 0xd800], &mut wire).unwrap();
            compare::<NonZeroU32>(&wire, WIDE, WIDE);
            compare::<char>(&wire, WIDE, WIDE);
            compare::<u16>(&wire, WIDE, WIDE);
            compare::<i64>(&wire, WIDE, WIDE);
        }
    }

    #[test]
    fn scalar_vectors_retain_float_bits_and_multibyte_counts() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let bits = [0x8000_0000, 0x7f80_0000, 0xffc0_1234, 1].repeat(33);
            let values = bits.iter().copied().map(f32::from_bits).collect::<Vec<_>>();
            let mut wire = Vec::new();
            serialize_to_buffer(&values, &mut wire).unwrap();
            let (decoded, used) = Vec::<f32>::decode_from_slice(&wire).unwrap();
            assert_eq!(used, wire.len());
            assert!(decoded.into_iter().map(f32::to_bits).eq(bits));
        }
    }
}
