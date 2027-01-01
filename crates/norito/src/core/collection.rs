//! Destination storage and duplicate rules shared by slice and stream readers.

use super::*;

/// The caller admits the count and checks the minimum extent before reserving.
/// Each wire entry must add exactly one item, including for sets and maps.
pub(crate) trait DecodeCollection<Item>: Sized {
    /// Sequence streams follow the same byte framing as the writer.
    const SHAPE: SequenceShape = SequenceShape::Elements;

    fn reserve_output(count: usize) -> Result<Self, Error>;
    fn push_decoded(&mut self, item: Item) -> Result<(), Error>;
}

/// The count drives the allocation. The byte charge is what a refusal reports.
fn reserve_capacity<C: Default>(
    count: usize,
    bytes: usize,
    reserve: fn(&mut C, usize) -> Result<(), std::collections::TryReserveError>,
) -> Result<C, Error> {
    let mut output = C::default();
    reserve(&mut output, count).map_err(|_| Error::AllocationFailed {
        bytes: limit_to_u64(bytes),
    })?;
    Ok(output)
}

fn require_new(inserted: bool) -> Result<(), Error> {
    if inserted {
        Ok(())
    } else {
        Err(Error::LengthMismatch)
    }
}

impl<T> DecodeCollection<T> for Vec<T> {
    const SHAPE: SequenceShape = SequenceShape::Vector;

    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = reserve_decode_sequence_storage::<T>(count)?;
        reserve_capacity(count, bytes, Self::try_reserve)
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        self.push(item);
        Ok(())
    }
}

impl<T> DecodeCollection<T> for VecDeque<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = reserve_decode_sequence_storage::<T>(count)?;
        reserve_capacity(count, bytes, Self::try_reserve_exact)
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        self.push_back(item);
        Ok(())
    }
}

impl<T: Ord> DecodeCollection<T> for BinaryHeap<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = reserve_decode_sequence_storage::<T>(count)?;
        reserve_capacity(count, bytes, Self::try_reserve_exact)
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        self.push(item);
        Ok(())
    }
}

impl<T> DecodeCollection<T> for LinkedList<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        reserve_decode_allocation(linked_list_node_allocation_bytes::<T>(count)?)?;
        Ok(Self::new())
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        self.push_back(item);
        Ok(())
    }
}

impl<T: Ord> DecodeCollection<T> for BTreeSet<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        reserve_decode_btree_allocation::<T, ()>(count)?;
        Ok(Self::new())
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        require_new(self.insert(item))
    }
}

impl<K: Ord, V> DecodeCollection<(K, V)> for BTreeMap<K, V> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        reserve_decode_btree_allocation::<K, V>(count)?;
        Ok(Self::new())
    }
    fn push_decoded(&mut self, (key, value): (K, V)) -> Result<(), Error> {
        require_new(self.insert(key, value).is_none())
    }
}

impl<T: Eq + Hash> DecodeCollection<T> for HashSet<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = owned_hash_table_allocation_bytes::<T>(count)?;
        reserve_decode_allocation(bytes)?;
        reserve_capacity(count, bytes, Self::try_reserve)
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        require_new(self.insert(item))
    }
}

impl<K: Eq + Hash, V> DecodeCollection<(K, V)> for HashMap<K, V> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = owned_hash_table_allocation_bytes::<(K, V)>(count)?;
        reserve_decode_allocation(bytes)?;
        reserve_capacity(count, bytes, Self::try_reserve)
    }
    fn push_decoded(&mut self, (key, value): (K, V)) -> Result<(), Error> {
        require_new(self.insert(key, value).is_none())
    }
}

fn sequence<T, C>(bytes: &[u8]) -> Result<(C, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<T>,
{
    let header = SequenceHeader::inspect(bytes, 1)?;
    let mut output = C::reserve_output(header.count)?;
    header.charge_count()?;
    type Reader<C> = fn(&SequenceHeader<'_>, usize, C) -> Result<(C, usize), Error>;
    let scalar =
        const { scalar_sequence::select::<T, Reader<C>>(scalar_sequence::decode_reserved::<T, C>) };
    if let Some((width, decode)) = scalar
        && !byte_sequence::is_dense_byte_sequence::<T>()
        && !crate::debug_trace_enabled()
    {
        return decode(&header, width, output);
    }
    let used = header.decode_elements(|item| output.push_decoded(item))?;
    Ok((output, used))
}

fn map<K, V, C>(bytes: &[u8]) -> Result<(C, usize), Error>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<(K, V)>,
{
    let header = SequenceHeader::inspect(bytes, 2)?;
    let mut output = C::reserve_output(header.count)?;
    header.charge_count()?;
    let used = visit_map_entries(bytes, header.count, header.offset, |k, v| {
        output.push_decoded((k, v))
    })?;
    Ok((output, used))
}

// Keep slice and archive bounds together. Each collection uses its own
// storage policy above, and the archive owns the final consumption check.
macro_rules! impl_collection_readers {
    ($name:ident<$($ty:ident),+>, $reader:path, $message:literal $(, $($bounds:tt)+)?) => {
        impl<'a, $($ty),+> DecodeFromSlice<'a> for $name<$($ty),+>
        where
            $($ty: for<'de> DeserializePayload<'de> + SerializePayload,)+
            $($($bounds)+)?
        {
            fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
                $reader(bytes)
            }
        }

        impl<'a, $($ty),+> DeserializePayload<'a> for $name<$($ty),+>
        where
            $($ty: for<'de> DeserializePayload<'de> + SerializePayload,)+
            $($($bounds)+)?
        {
            deserialize_via_slice!($message);
        }
    };
}

impl_collection_readers!(Vec<T>, decode_vec_from_slice_serial, "Vec decode");
impl_collection_readers!(VecDeque<T>, sequence, "norito: VecDeque decode failed");
impl_collection_readers!(LinkedList<T>, sequence, "norito: LinkedList decode failed");
impl_collection_readers!(BTreeSet<T>, sequence, "BTreeSet decode", T: Ord);
impl_collection_readers!(HashSet<T>, sequence, "HashSet decode", T: Eq + Hash + Ord);
impl_collection_readers!(BTreeMap<K, V>, map, "BTreeMap decode", K: Ord);
impl_collection_readers!(HashMap<K, V>, map, "HashMap decode", K: Eq + Hash + Ord);

// Archived heaps can borrow their elements. Their slice reader needs owned
// elements for canonical validation, so the two implementations stay separate.
impl<'a, T> DecodeFromSlice<'a> for BinaryHeap<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        sequence(bytes)
    }
}

impl<'a, T> DeserializePayload<'a> for BinaryHeap<T>
where
    T: DeserializePayload<'a> + Ord,
{
    fn deserialize(archived: &'a Archived<BinaryHeap<T>>) -> Self {
        Self::try_deserialize(archived).expect("BinaryHeap decode")
    }
    fn try_deserialize(archived: &'a Archived<BinaryHeap<T>>) -> Result<Self, Error> {
        let payload = payload_slice(archived)?;
        let header = SequenceHeader::read(payload)?;
        let mut out = Self::reserve_output(header.count)?;
        if byte_sequence::is_dense_byte_sequence::<T>() {
            byte_sequence::visit_raw_bytes(&header, |value| {
                out.push(value);
                Ok(())
            })?;
            return Ok(out);
        }
        let mut offset = header.offset;
        for _ in 0..header.count {
            let (field, end) = take_charged_field(payload, offset)?;
            let _depth = DecodeDepthGuard::enter()?;
            // Each element is borrowed in place under its own exact context.
            out.push(decode_borrowed_child::<T>(field)?);
            offset = end;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_queues_match_planned_fields_at_each_resource_boundary() {
        type QueueReader = fn(&[u8]) -> Result<(VecDeque<u32>, usize), Error>;
        fn planned(bytes: &[u8]) -> Result<(VecDeque<u32>, usize), Error> {
            let header = SequenceHeader::inspect(bytes, 1)?;
            let mut out = VecDeque::reserve_output(header.count)?;
            header.charge_count()?;
            let used = visit_sequence_plan(bytes, &header.plan()?, |item| out.push_decoded(item))?;
            Ok((out, used))
        }

        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let values = VecDeque::from([7u32, 0, u32::MAX]);
            let mut wire = Vec::new();
            serialize_to_buffer(&values, &mut wire).unwrap();
            let end = wire.len();
            wire.push(0xa5);
            assert_eq!(
                VecDeque::<u32>::decode_from_slice(&wire).unwrap(),
                (values, end)
            );
            let total = 3 * (1 + size_of::<SequenceSpan>() + 2 * size_of::<u32>());
            let limits = (0..=total).map(|n| DecodeLimits::new(3, 4, 3, n, 1));
            for limit in limits.chain([
                DecodeLimits::new(3, 3, 3, total, 1),
                DecodeLimits::new(3, 4, 2, total, 1),
                DecodeLimits::new(3, 4, 3, total, 0),
            ]) {
                let measure = |reader: QueueReader| {
                    with_payload_ctx(&wire, || {
                        let (result, usage) = with_decode_limits_measured(limit, || reader(&wire));
                        (format!("{result:?}"), usage, payload_ctx_max_access())
                    })
                };
                assert_eq!(
                    measure(sequence::<u32, VecDeque<u32>>),
                    measure(planned),
                    "{layout:?} {limit:?}"
                );
            }
        }
    }

    #[test]
    fn scalar_collections_validate_framing_before_first_insertion_error() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut wire = Vec::new();
            serialize_to_buffer(&vec![7u32, 7, 9], &mut wire).unwrap();
            for result in [
                BTreeSet::<u32>::decode_from_slice(&wire).map(drop),
                HashSet::<u32>::decode_from_slice(&wire).map(drop),
            ] {
                assert!(matches!(result, Err(Error::LengthMismatch)));
            }
            let (list, used) = LinkedList::<u32>::decode_from_slice(&wire).unwrap();
            assert_eq!(list, LinkedList::from([7, 7, 9]));
            assert_eq!(used, wire.len());
            let (heap, used) = BinaryHeap::<u32>::decode_from_slice(&wire).unwrap();
            assert_eq!(heap.into_sorted_vec(), [7, 7, 9]);
            assert_eq!(used, wire.len());

            // The final oversized field must win over the duplicate second key.
            let last_prefix = wire.len() - 4 - len_prefix_len_with_flags(4, layout.code());
            wire[last_prefix] = 5;
            let limits = DecodeLimits::new(3, 4, 3, 4096, 1);
            for result in [
                with_decode_limits(limits, || BTreeSet::<u32>::decode_from_slice(&wire)).map(drop),
                with_decode_limits(limits, || HashSet::<u32>::decode_from_slice(&wire)).map(drop),
            ] {
                assert!(matches!(
                    result,
                    Err(Error::FieldLengthExceeded {
                        length: 5,
                        limit: 4
                    })
                ));
            }
        }
    }

    #[test]
    fn duplicate_map_keys_have_the_same_cost_and_error_in_both_readers() {
        fn check<M>(bytes: &[u8])
        where
            M: for<'a> DecodeFromSlice<'a> + for<'a> DeserializePayload<'a>,
        {
            let limits = DecodeLimits::new(2, 1, 2, 4096, 4);
            let (slice, cost) = with_decode_limits_measured(limits, || M::decode_from_slice(bytes));
            assert!(matches!(slice, Err(Error::LengthMismatch)));
            assert_eq!(cost.total_elements(), 2);

            let (archived, archived_cost) = with_decode_limits_measured(limits, || {
                with_payload_ctx(bytes, || M::try_deserialize(Archived::start_of(bytes)))
            });
            assert!(matches!(archived, Err(Error::LengthMismatch)));
            assert_eq!(archived_cost, cost);
        }

        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut bytes = Vec::new();
            write_seq_len(&mut bytes, 2).unwrap();
            let mut writer = Encoder::for_buffer(&mut bytes);
            for field in [7_u8, 1, 7, 2] {
                write_len_prefixed(&mut writer, &field).unwrap();
            }
            check::<BTreeMap<u8, u8>>(&bytes);
            check::<HashMap<u8, u8>>(&bytes);
        }
    }

    #[test]
    fn collection_extent_precedes_storage_and_storage_precedes_cumulative_count() {
        for flags in [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE] {
            let _layout = DecodeFlagsGuard::enter(flags);
            let mut bytes = Vec::new();
            write_seq_len(&mut bytes, 2).unwrap();
            let offset = bytes.len();
            let width = len_prefix_len_with_flags(0, flags);
            let limits = DecodeLimits::new(2, 0, 0, 0, 0);
            let sequence = |bytes: &[u8]| VecDeque::<u16>::decode_from_slice(bytes).map(drop);
            let map = |bytes: &[u8]| BTreeMap::<u8, u8>::decode_from_slice(bytes).map(drop);
            let tree = owned_btree_allocation_bytes::<u8, u8>(2).unwrap();
            for (fields, storage, decode) in [
                (2, 4, sequence as fn(&[u8]) -> Result<(), Error>),
                (4, tree, map),
            ] {
                bytes.resize(offset + fields * width - 1, 0);
                let (result, usage) = with_decode_limits_measured(limits, || decode(&bytes));
                assert!(matches!(result, Err(Error::LengthMismatch)));
                assert_eq!(usage, DecodeAllocationUsage::default());

                bytes.push(0);
                let (result, usage) = with_decode_limits_measured(limits, || decode(&bytes));
                assert!(matches!(
                    result,
                    Err(Error::TotalAllocationExceeded { attempted, limit: 0 })
                        if attempted == storage as u64
                ));
                assert_eq!(usage, DecodeAllocationUsage::default());

                let limits = DecodeLimits::new(2, 0, 0, storage, 0);
                let (result, usage) = with_decode_limits_measured(limits, || decode(&bytes));
                assert!(matches!(
                    result,
                    Err(Error::TotalElementsExceeded {
                        attempted: 2,
                        limit: 0
                    })
                ));
                assert_eq!(usage.total_allocated_bytes(), storage);
                assert_eq!(usage.total_elements(), 0);
            }
        }
    }
}
