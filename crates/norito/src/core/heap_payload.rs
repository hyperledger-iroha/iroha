//! Bounded canonical ordering for heap elements whose ordinary order has ties.

use std::ops::Range;

use super::{
    BinaryHeap, DecodeFlagsGuard, Encoder, Error, Layout, LengthPrefix, SerializePayload,
    collect_for_sort, dense_layout_active, effective_layout_flags, encoded_payload_len,
    reserve_decode_allocation, try_exact_vec, write_counted_payload, write_element_sequence,
    write_entry_count, write_framed_payload, write_len_with_flags,
};

struct TiePayload {
    group_start: usize,
    bytes: Range<usize>,
}

/// Pair each arena range with its position in the sorted heap, both before
/// and after sorting the ranges within each group.
fn tied_slots(keys: &mut [TiePayload]) -> impl Iterator<Item = (usize, &mut Range<usize>)> {
    let mut next = 0;
    keys.iter_mut().map(move |key| {
        // Tied items are consecutive within a group. Skip any singletons
        // between this group and the previous one.
        let index = next.max(key.group_start);
        next = index + 1;
        (index, &mut key.bytes)
    })
}

fn exact_scratch<T>(capacity: usize) -> Result<Vec<T>, Error> {
    let layout = Layout::array::<T>(capacity).map_err(|_| Error::LengthMismatch)?;
    if layout.size() != 0 {
        reserve_decode_allocation(layout.size())?;
    }
    try_exact_vec(capacity)
}

/// Record every tie before calling element serializers. A group's first
/// position stays the same when its payloads are reordered.
fn tie_keys<T: Ord>(items: &[&T]) -> Result<Vec<TiePayload>, Error> {
    let groups = || items.chunk_by(|left, right| left.cmp(right).is_eq());
    let tie_count = groups()
        .filter(|group| group.len() > 1)
        .map(<[_]>::len)
        .sum();
    if tie_count == 0 {
        return Ok(Vec::new());
    }

    let mut keys = exact_scratch::<TiePayload>(tie_count)?;
    let mut group_start = 0;
    for group in groups() {
        if group.len() > 1 {
            // Even an inconsistent Ord must not grow the admitted allocation.
            let end = keys.len() + group.len();
            if end > tie_count {
                return Err(Error::LengthMismatch);
            }
            keys.resize_with(end, || TiePayload {
                group_start,
                bytes: 0..0,
            });
        }
        group_start += group.len();
    }

    if keys.len() != tie_count {
        return Err(Error::LengthMismatch);
    }
    Ok(keys)
}

pub(super) fn serialize<T: SerializePayload + Ord>(
    heap: &BinaryHeap<T>,
    writer: &mut Encoder<'_>,
) -> Result<(), Error> {
    let mut items = collect_for_sort(heap.iter())?;
    items.sort_unstable();
    let byte_elements = T::__norito_byte_elements(&[]).is_some();
    if byte_elements && dense_layout_active() {
        return write_element_sequence::<T, _>(writer, items.iter().copied());
    }
    let mut keys = tie_keys(&items)?;
    if keys.is_empty() {
        return write_element_sequence::<T, _>(writer, items.iter().copied());
    }

    // Use the same layout for all measured keys and the final sequence.
    let _flags = DecodeFlagsGuard::enter(effective_layout_flags());
    let mut arena_bytes = 0usize;
    for (index, bytes) in tied_slots(&mut keys) {
        let start = arena_bytes;
        arena_bytes = start
            .checked_add(encoded_payload_len(items[index])?)
            .ok_or(Error::LengthMismatch)?;
        *bytes = start..arena_bytes;
    }
    let mut arena = exact_scratch::<u8>(arena_bytes)?;
    // The measured ranges are contiguous. Append each key under its own
    // exact bound and verify the destination before using its range.
    for (index, bytes) in tied_slots(&mut keys) {
        write_counted_payload(
            items[index],
            &mut Encoder::for_buffer(&mut arena),
            bytes.len(),
        )?;
        if arena.len() != bytes.end {
            return Err(Error::LengthMismatch);
        }
    }
    // Framed bytes still use the admitted keys, but equal u8 values always
    // have identical payloads and are already in canonical order.
    if !byte_elements {
        for group in keys.chunk_by_mut(|a, b| a.group_start == b.group_start) {
            group.sort_unstable_by_key(|key| &arena[key.bytes.clone()]);
        }
    }

    write_entry_count(writer, items.len())?;
    let flags = effective_layout_flags();
    let mut slots = tied_slots(&mut keys).peekable();
    for (index, &item) in items.iter().enumerate() {
        if let Some((_, bytes)) = slots.next_if(|(slot, _)| *slot == index) {
            let payload = &arena[bytes.clone()];
            let length = u64::try_from(payload.len()).map_err(|_| Error::LengthMismatch)?;
            write_len_with_flags(writer, length, flags)?;
            if !writer.count_measured_bytes(payload.len())? {
                writer.with_exact_length(payload.len(), |writer| {
                    writer.write_all(payload)?;
                    Ok(())
                })?;
            }
        } else {
            write_framed_payload(writer, item, LengthPrefix::Layout(flags))?;
        }
    }
    Ok(())
}
