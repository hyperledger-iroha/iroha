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
    let mut output = C::reserve_output(inspect_collection_count(bytes)?)?;
    let used = decode_sequence_elements(bytes, |item| output.push_decoded(item))?;
    Ok((output, used))
}

pub(super) fn map<K, V, C>(bytes: &[u8]) -> Result<(C, usize), Error>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<(K, V)>,
{
    let mut output = C::reserve_output(inspect_map_count(bytes)?)?;
    let (_, used) = decode_map_entries(bytes, |k, v| output.push_decoded((k, v)))?;
    Ok((output, used))
}
