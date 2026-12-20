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
        reserve_capacity(count, bytes, Self::try_reserve)
    }
    fn push_decoded(&mut self, item: T) -> Result<(), Error> {
        self.push_back(item);
        Ok(())
    }
}

impl<T: Ord> DecodeCollection<T> for BinaryHeap<T> {
    fn reserve_output(count: usize) -> Result<Self, Error> {
        let bytes = reserve_decode_sequence_storage::<T>(count)?;
        reserve_capacity(count, bytes, Self::try_reserve)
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

pub(super) fn sequence<T, C>(bytes: &[u8]) -> Result<(C, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<T>,
{
    let header = SequenceHeader::inspect(bytes, 1)?;
    let mut output = C::reserve_output(header.count)?;
    header.charge_count()?;
    let used = header.decode_elements(|item| output.push_decoded(item))?;
    Ok((output, used))
}

pub(super) fn map<K, V, C>(bytes: &[u8]) -> Result<(C, usize), Error>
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

#[cfg(test)]
mod tests {
    use super::*;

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
