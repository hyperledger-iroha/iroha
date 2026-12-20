// Collectors may borrow their reader. A lazy iterator owns its reader.
// Each field has separate storage so a large key never increases a value's budget.
struct MapStream<R: Read> {
    reader: core::stream::DigestingReader<core::stream::PayloadStream<R>>,
    flags: u8,
    remaining: usize,
    key: Vec<u8>,
    value: Vec<u8>,
}

impl<R: Read> MapStream<R> {
    fn new<M: NoritoSchema>(reader: R) -> Result<Self, Error> {
        let (mut reader, flags) = core::stream::open::<M, _>(reader, false)?;
        let _layout = core::DecodeFlagsGuard::enter(flags);
        let remaining = reader.read_count(flags, 2 * core::len_prefix_len_with_flags(0, flags))?;
        Ok(Self {
            reader,
            flags,
            remaining,
            key: Vec::new(),
            value: Vec::new(),
        })
    }

    fn read_entry<K, V>(&mut self) -> Result<(K, V), Error>
    where
        K: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
        V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    {
        let _layout = core::DecodeFlagsGuard::enter(self.flags);
        self.reader.read_map_field(self.flags, &mut self.key)?;
        let key = core::decode_canonical_value(&self.key)?;
        self.reader.read_map_field(self.flags, &mut self.value)?;
        let value = core::decode_canonical_value(&self.value)?;
        self.remaining -= 1;
        Ok((key, value))
    }

    fn finish(mut self) -> Result<(), Error> {
        let _layout = core::DecodeFlagsGuard::enter(self.flags);
        while self.remaining != 0 {
            self.reader.read_map_field(self.flags, &mut self.key)?;
            self.reader.read_map_field(self.flags, &mut self.value)?;
            self.remaining -= 1;
        }
        self.reader.verify_frame()
    }
}

fn stream_map_collect_core<R, K, V, M>(reader: R) -> Result<M, Error>
where
    R: Read,
    K: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    M: core::DecodeCollection<(K, V)> + NoritoSchema,
{
    let mut stream = MapStream::new::<M>(reader)?;
    let mut map = M::reserve_output(stream.remaining)?;
    while stream.remaining != 0 {
        let entry = stream.read_entry()?;
        let _layout = core::DecodeFlagsGuard::enter(stream.flags);
        let _context = core::PayloadCtxGuard::enter(&stream.value);
        let _depth = core::DecodeDepthGuard::enter()?;
        map.push_decoded(entry)?;
    }
    stream.finish()?;
    Ok(map)
}

type OwnedMapStream = MapStream<Box<dyn Read>>;
type ReadEntry<K, V> = fn(&mut OwnedMapStream) -> Result<(K, V), Error>;

/// Streaming iterator over a top-level `HashMap<K,V>` or `BTreeMap<K,V>` payload.
/// A field failure ends iteration so a value can never be mistaken for the next key.
pub struct StreamMapIter<K, V> {
    stream: Option<OwnedMapStream>,
    // Bind canonical decoding at construction so iterating a previously
    // constructed stream does not require additional bounds on K and V.
    read_entry: ReadEntry<K, V>,
    decode_budget: Option<core::DecodeBudgetContext>,
}

impl<K, V> StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
{
    fn new<M: NoritoSchema>(
        reader: impl Read + 'static,
        limits: Option<DecodeLimits>,
    ) -> Result<Self, Error> {
        let decode_budget = limits.map(core::DecodeBudgetContext::new);
        let reader: Box<dyn Read> = Box::new(reader);
        let stream = core::with_optional_decode_budget(decode_budget.as_ref(), || {
            MapStream::new::<M>(reader)
        })?;
        Ok(Self {
            stream: Some(stream),
            read_entry: MapStream::read_entry,
            decode_budget,
        })
    }

    /// Open a hash map archive for lazy reading.
    pub fn new_hash<R: Read + 'static>(reader: R) -> Result<Self, Error>
    where
        K: Eq + std::hash::Hash + Ord,
    {
        Self::new::<HashMap<K, V>>(reader, None)
    }
    /// Construct a bounded lazy iterator over a `HashMap` archive.
    pub fn new_hash_with_limits<R: Read + 'static>(
        reader: R,
        limits: DecodeLimits,
    ) -> Result<Self, Error>
    where
        K: Eq + std::hash::Hash + Ord,
    {
        Self::new::<HashMap<K, V>>(reader, Some(limits))
    }
    /// Open a tree map archive for lazy reading.
    pub fn new_btree<R: Read + 'static>(reader: R) -> Result<Self, Error>
    where
        K: Ord,
    {
        Self::new::<BTreeMap<K, V>>(reader, None)
    }
    /// Construct a bounded lazy iterator over a `BTreeMap` archive.
    pub fn new_btree_with_limits<R: Read + 'static>(
        reader: R,
        limits: DecodeLimits,
    ) -> Result<Self, Error>
    where
        K: Ord,
    {
        Self::new::<BTreeMap<K, V>>(reader, Some(limits))
    }
    /// Consume unread fields without decoding values, then check the checksum.
    /// Call this even for an empty map, whose iterator yields no entries.
    pub fn finish(self) -> Result<(), Error> {
        core::with_optional_decode_budget(self.decode_budget.as_ref(), || {
            self.stream.ok_or_else(|| Error::LengthMismatch)?.finish()
        })
    }
}

impl<K, V> Iterator for StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de>,
    V: for<'de> NoritoDeserialize<'de>,
{
    type Item = Result<(K, V), Error>;
    fn next(&mut self) -> Option<Self::Item> {
        let stream = self.stream.as_mut()?;
        if stream.remaining == 0 {
            return None;
        }
        let result = core::with_optional_decode_budget(self.decode_budget.as_ref(), || {
            let pair = (self.read_entry)(stream)?;
            if stream.remaining == 0 {
                stream.reader.verify_frame()?;
            }
            Ok(pair)
        });
        // A final CRC mismatch remains observable through finish().
        if result.is_err()
            && !(stream.remaining == 0 && matches!(result, Err(Error::ChecksumMismatch)))
        {
            self.stream = None;
        }
        Some(result)
    }
}
