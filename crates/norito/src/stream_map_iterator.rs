// Collectors may borrow their reader. The public iterator owns one for its
// entire lifetime. Both paths read exactly the same count and field prefixes.
struct MapStream<'r> {
    reader: core::stream::DigestingReader<Box<dyn Read + 'r>>,
    compact: bool,
    remaining: usize,
    _flags_guard: core::DecodeFlagsGuard,
}

#[derive(Default)]
struct MapBuffers {
    key: Vec<u8>,
    value: Vec<u8>,
}

impl<'r> MapStream<'r> {
    fn new<R: Read + 'r>(
        mut reader: R,
        expected_schema: [u8; 16],
        padding: usize,
    ) -> Result<Self, Error> {
        let (header, payload_len, flags_guard) =
            core::stream::read_header(&mut reader, || expected_schema, padding, false)?;
        let flags = header.layout_code();
        let mut reader = core::stream::DigestingReader::boxed(reader, &header, payload_len)?;
        let remaining = reader.read_count(flags, 2)?;
        Ok(Self {
            reader,
            compact: core::compact_len_enabled_for_flags(flags),
            remaining,
            _flags_guard: flags_guard,
        })
    }

    fn read_field(&mut self, buffer: &mut Vec<u8>) -> Result<(), Error> {
        let raw = self.reader.read_prefix(self.compact)?;
        core::enforce_decode_field_length(raw)?;
        let length = core::payload_len_to_usize(raw)?;
        if length > self.reader.available() {
            return Err(Error::LengthMismatch);
        }
        try_resize_decode_buffer(buffer, length)?;
        self.reader.read_exact(buffer)?;
        Ok(())
    }

    fn read_entry<K, V, T>(
        &mut self,
        buffers: &mut MapBuffers,
        consume: impl FnOnce(K, V) -> Result<T, Error>,
    ) -> Result<T, Error>
    where
        K: for<'de> NoritoDeserialize<'de>,
        V: for<'de> NoritoDeserialize<'de>,
    {
        self.read_field(&mut buffers.key)?;
        let key = with_decoded_map_field(&buffers.key, Ok)?;
        self.read_field(&mut buffers.value)?;
        let result = with_decoded_map_field(&buffers.value, |value| consume(key, value))?;
        self.remaining -= 1;
        Ok(result)
    }

    fn verify(&mut self) -> Result<(), Error> {
        self.reader.verify()
    }
}

// Keep each field's context and depth guard local to that field, including
// the collector's insertion while the value context is active.
fn with_decoded_map_field<T, U>(
    bytes: &[u8],
    consume: impl FnOnce(T) -> Result<U, Error>,
) -> Result<U, Error>
where
    T: for<'de> NoritoDeserialize<'de>,
{
    let _context = core::PayloadCtxGuard::enter(bytes);
    let _depth = core::DecodeDepthGuard::enter()?;
    let archived = core::borrowed_archived_marker::<T>(bytes);
    let value = guarded_try_deserialize(|| T::try_deserialize(archived))?;
    consume(value)
}

impl<K, V> Iterator for StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de>,
    V: for<'de> NoritoDeserialize<'de>,
{
    type Item = Result<(K, V), Error>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.stream.remaining == 0 {
            return None;
        }
        Some(core::with_optional_decode_budget(
            self.decode_budget.as_ref(),
            || {
                let pair = self
                    .stream
                    .read_entry(&mut self.buffers, |k, v| Ok((k, v)))?;
                if self.stream.remaining == 0 {
                    self.stream.verify()?;
                }
                Ok(pair)
            },
        ))
    }
}
fn try_resize_decode_buffer(buffer: &mut Vec<u8>, length: usize) -> Result<(), Error> {
    if length > buffer.capacity() {
        let additional = length
            .checked_sub(buffer.len())
            .ok_or_else(|| Error::LengthMismatch)?;
        core::reserve_decode_allocation(additional)?;
        buffer
            .try_reserve(additional)
            .map_err(|_| Error::AllocationFailed {
                bytes: u64::try_from(length).unwrap_or(u64::MAX),
            })?;
    }
    buffer.resize(length, 0);
    Ok(())
}
