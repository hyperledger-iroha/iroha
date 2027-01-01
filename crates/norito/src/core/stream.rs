//! Bounded reads of complete frames and streamed collection elements.

use super::{
    Compression, DecodeCollection, DecodeFlagsGuard, DeserializePayload, Error, Header,
    SerializePayload, archived_payload_align, decode_canonical_value, len_prefix_len_with_flags,
};
use crate::NoritoSchema;
#[cfg(feature = "compression")]
use std::io::BufReader;
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    io::{self, Read},
    ptr::NonNull,
};

/// Bound scratch and the amount of destination memory initialized ahead of a read.
const STREAM_CHUNK_BYTES: usize = 8192;

/// A stream owns its layout code. No thread-local guard may survive a read.
pub(crate) fn open<C: NoritoSchema, R: Read>(
    mut reader: R,
    require_match: bool,
) -> Result<(DigestingReader<PayloadStream<R>>, u8), Error> {
    let header = Header::read(&mut reader)?;
    let flags = header.layout_code();
    if require_match {
        super::check_active_header_flags(flags)?;
    }
    header.check_schema::<C>()?;
    let len = super::payload_len_to_usize(header.length)?;
    let padding = super::payload_padding_for::<C>(flags);
    let payload = PayloadStream::new(reader, header.compression, padding)?;
    Ok((DigestingReader::new(payload, len, header.checksum), flags))
}

#[inline]
fn skip_padding<R: Read>(reader: &mut R, mut padding: usize) -> Result<(), Error> {
    if padding == 0 {
        return Ok(());
    }
    let mut buf = [0u8; 1024];
    while padding > 0 {
        let chunk = padding.min(buf.len());
        let read = reader.read(&mut buf[..chunk])?;
        if read == 0 {
            return Err(Error::LengthMismatch);
        }
        if buf[..read].iter().any(|&b| b != 0) {
            return Err(Error::LengthMismatch);
        }
        padding -= read;
    }
    Ok(())
}
/// Read a complete frame from an unbuffered reader. Its declared size has
/// already passed the stream ceiling and the caller's allocation budget.
pub(crate) fn read_payload<R: Read>(
    reader: R,
    header: &Header,
    padding: usize,
) -> Result<Vec<u8>, Error> {
    let stream = PayloadStream::new(reader, header.compression, padding)?;
    read_complete(stream, header, u64::MAX, PayloadStream::finish_input)
}

/// A borrowed slice already implements BufRead. Check the compressed extent
/// before reserving the output, even for frames without a zstd content size.
#[cfg(feature = "compression")]
pub(super) fn expand_slice(
    body: &[u8],
    header: &Header,
    window_log_max: Option<u32>,
    limit: u64,
) -> Result<Vec<u8>, Error> {
    use zstd::zstd_safe::{find_frame_compressed_size, get_frame_content_size};

    if find_frame_compressed_size(body) != Ok(body.len())
        || matches!(get_frame_content_size(body), Ok(Some(size)) if size != header.length)
    {
        return Err(Error::LengthMismatch);
    }
    let mut decoder = zstd::Decoder::with_buffer(body)?.single_frame();
    if let Some(log) = window_log_max {
        decoder.window_log_max(log)?;
    }
    read_complete(decoder, header, limit, |decoder| {
        if !decoder.finish().is_empty() {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    })
}

/// Unlike a live collection, a complete frame requires EOF on both the
/// expanded payload and its underlying input before checking the checksum.
fn read_complete<R: Read>(
    mut stream: R,
    header: &Header,
    limit: u64,
    finish_input: impl FnOnce(R) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let len = super::len_u64_to_usize(header.length)?;
    let mut payload = Vec::new();
    let digest = if header.length <= limit {
        payload = super::try_exact_vec(len)?;
        // A Read implementation can inspect its destination. Initialize only
        // the next chunk, so a short input never touches the full reservation.
        let mut filled = 0;
        while filled < len {
            if filled == payload.len() {
                payload.resize(len.min(filled + 64 * 1024), 0);
            }
            let read = stream.read(&mut payload[filled..])?;
            if read == 0 {
                return Err(Error::LengthMismatch);
            }
            filled += read;
        }
        None
    } else {
        Some(hash_unretained(&mut stream, len)?)
    };
    if stream.read(&mut [0; 1])? != 0 {
        return Err(Error::LengthMismatch);
    }
    finish_input(stream)?;
    if digest.unwrap_or_else(|| super::crc64(&payload)) != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    super::check_validated_archive_limit(header.length, limit)?;
    Ok(payload)
}

/// Keep the scratch buffer off the normal decode stack. Only a fully
/// verified envelope can report a local archive ceiling refusal.
#[cold]
#[inline(never)]
fn hash_unretained(stream: &mut impl Read, mut remaining: usize) -> Result<u64, Error> {
    let mut digest = super::Crc64Digest::new();
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let chunk = remaining.min(buf.len());
        let read = stream.read(&mut buf[..chunk])?;
        if read == 0 {
            return Err(Error::LengthMismatch);
        }
        digest.write(&buf[..read]);
        remaining -= read;
    }
    Ok(digest.sum64())
}

/// Reusable initialized storage for a single streamed sequence element.
#[derive(Default)]
pub(crate) struct AlignedScratch {
    allocation: Option<(NonNull<u8>, Layout)>,
}
impl AlignedScratch {
    pub(crate) fn read_exact<R: Read>(
        &mut self,
        reader: &mut DigestingReader<R>,
        len: usize,
        align: usize,
    ) -> Result<&[u8], Error> {
        if len == 0 {
            return Ok(&[]);
        }
        let ptr = match self.allocation {
            Some((ptr, layout)) if len <= layout.size() && align <= layout.align() => ptr,
            _ => {
                let layout =
                    Layout::from_size_align(len, align).map_err(|_| Error::LengthMismatch)?;
                super::reserve_decode_allocation(len)?;
                // SAFETY: layout is non-empty. Read implementations may inspect
                // the destination before writing, so initialize every byte.
                let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or_else(|| {
                    Error::AllocationFailed {
                        bytes: super::limit_to_u64(len),
                    }
                })?;
                *self = Self {
                    allocation: Some((ptr, layout)),
                };
                ptr
            }
        };
        // SAFETY: the allocation owned by self holds at least len initialized
        // bytes, and the exclusive borrow prevents reuse while the slice lives.
        let bytes = unsafe { std::slice::from_raw_parts_mut(ptr.as_ptr(), len) };
        reader.read_exact(bytes)?;
        Ok(bytes)
    }
}
impl Drop for AlignedScratch {
    fn drop(&mut self) {
        if let Some((ptr, layout)) = self.allocation {
            // SAFETY: this is the unique allocation from read_exact and its original layout.
            unsafe { dealloc(ptr.as_ptr(), layout) };
        }
    }
}
pub(crate) enum PayloadStream<R: Read> {
    Plain(R),
    #[cfg(feature = "compression")]
    Zstd(zstd::Decoder<'static, BufReader<R>>),
}
impl<R: Read> PayloadStream<R> {
    pub(super) fn new(
        mut reader: R,
        compression: Compression,
        padding: usize,
    ) -> Result<Self, Error> {
        match compression {
            Compression::None => {
                skip_padding(&mut reader, padding)?;
                Ok(Self::Plain(reader))
            }
            #[cfg(feature = "compression")]
            Compression::Zstd => Ok(Self::Zstd(zstd::Decoder::new(reader)?.single_frame())),
            #[cfg(not(feature = "compression"))]
            Compression::Zstd => Err(io::Error::other("compression support disabled").into()),
        }
    }

    /// The underlying reader must end after the first zstd member.
    fn finish_input(self) -> Result<(), Error> {
        #[cfg(feature = "compression")]
        if let Self::Zstd(decoder) = self
            && decoder.finish().read(&mut [0; 1])? != 0
        {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }
}
impl<R: Read> Read for PayloadStream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            PayloadStream::Plain(inner) => inner.read(buf),
            #[cfg(feature = "compression")]
            PayloadStream::Zstd(decoder) => decoder.read(buf),
        }
    }
}
/// Reads the declared uncompressed payload, tracking its boundary and
/// checksum together. Prefixes and bodies use the same bounded reads.
pub(crate) struct DigestingReader<R> {
    inner: R,
    digest: super::PayloadChecksum,
    remaining: usize,
    checksum: u64,
}
impl<R: Read> DigestingReader<R> {
    pub(super) fn new(inner: R, payload_len: usize, checksum: u64) -> Self {
        Self {
            inner,
            digest: super::PayloadChecksum::new(),
            remaining: payload_len,
            checksum,
        }
    }

    pub(crate) fn available(&self) -> usize {
        self.remaining
    }

    pub(crate) fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error> {
        let remaining = self
            .remaining
            .checked_sub(buf.len())
            .ok_or_else(|| Error::LengthMismatch)?;
        self.inner.read_exact(buf)?;
        self.digest.update(buf);
        self.remaining = remaining;
        Ok(())
    }

    pub(crate) fn read_prefix(&mut self, compact: bool) -> Result<u64, Error> {
        if !compact {
            let mut bytes = [0; 8];
            self.read_exact(&mut bytes)?;
            return Ok(u64::from_le_bytes(bytes));
        }
        let (value, _) = super::decode_varint(|| {
            let mut byte = [0];
            self.read_exact(&mut byte)?;
            Ok(byte[0])
        })?;
        Ok(value)
    }

    /// Charge the declared count before any reservation, then require room
    /// for the smallest possible representation of every entry.
    pub(crate) fn read_count(&mut self, flags: u8, minimum: usize) -> Result<usize, Error> {
        let raw = self.read_prefix(super::is_dense_layout_code(flags))?;
        super::enforce_decode_sequence_length(raw)?;
        let count = super::payload_len_to_usize(raw)?;
        if count > self.remaining / minimum {
            return Err(Error::LengthMismatch);
        }
        Ok(count)
    }

    fn read_element_len(&mut self, flags: u8) -> Result<usize, Error> {
        let compact = super::compact_len_enabled_for_flags(flags);
        let raw = self.read_prefix(compact).map_err(map_unexpected_eof)?;
        // Compact prefixes historically convert before checking the field limit.
        let len = if compact {
            let len = super::len_u64_to_usize(raw)?;
            super::enforce_decode_field_length(raw)?;
            len
        } else {
            super::enforce_decode_field_length(raw)?;
            super::len_u64_to_usize(raw)?
        };
        if len > self.available() {
            return Err(Error::LengthMismatch);
        }
        Ok(len)
    }

    fn read_map_field_len(&mut self, flags: u8) -> Result<usize, Error> {
        let raw = self.read_prefix(super::compact_len_enabled_for_flags(flags))?;
        super::enforce_decode_field_length(raw)?;
        let length = super::payload_len_to_usize(raw)?;
        if length > self.available() {
            return Err(Error::LengthMismatch);
        }
        Ok(length)
    }

    pub(crate) fn read_map_field(&mut self, flags: u8, buffer: &mut Vec<u8>) -> Result<(), Error> {
        let length = self.read_map_field_len(flags)?;
        if length == buffer.len() {
            return self.read_exact(buffer);
        }
        if length > buffer.capacity() {
            // Grow geometrically for increasing fields, but never reserve spare
            // capacity beyond what a later field in this frame could use.
            let field_limit = super::budget_scope::tightest_limits().field_bytes;
            let future =
                (self.available() - length).min(usize::try_from(field_limit).unwrap_or(usize::MAX));
            let growth = buffer.capacity().saturating_mul(2).min(future);
            // Charge the entire new backing before allocation, including spare bytes.
            *buffer = super::try_decode_exact_vec(length.max(growth))?;
        }
        buffer.resize(length, 0);
        self.read_exact(buffer)
    }

    // Keep the drain buffer off the stack of callers that consumed every field.
    #[inline(never)]
    fn drain_fields(
        &mut self,
        count: usize,
        mut read_len: impl FnMut(&mut Self) -> Result<usize, Error>,
    ) -> Result<(), Error> {
        let mut buffer = [0; STREAM_CHUNK_BYTES];
        for _ in 0..count {
            let mut left = read_len(self)?;
            while left != 0 {
                let n = left.min(buffer.len());
                self.read_exact(&mut buffer[..n])?;
                left -= n;
            }
        }
        Ok(())
    }

    pub(crate) fn drain_map_entries(&mut self, flags: u8, count: usize) -> Result<(), Error> {
        let fields = count.checked_mul(2).ok_or(Error::LengthMismatch)?;
        self.drain_fields(fields, |reader| reader.read_map_field_len(flags))
    }

    pub(crate) fn verify(&mut self) -> Result<(), Error> {
        if self.remaining != 0 {
            return Err(Error::LengthMismatch);
        }
        if self.digest.sum64() != self.checksum {
            return Err(Error::ChecksumMismatch);
        }
        Ok(())
    }
}

impl<R: Read> DigestingReader<PayloadStream<R>> {
    pub(crate) fn verify_frame(&mut self) -> Result<(), Error> {
        self.verify()?;
        // Require the complete zstd member, without waiting for EOF on a
        // live reader or asking the decoder to start a second member.
        #[cfg(feature = "compression")]
        if let PayloadStream::Zstd(decoder) = &mut self.inner
            && decoder.read(&mut [0; 1])? != 0
        {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }
}

pub(crate) struct SequenceStream<R: Read> {
    reader: DigestingReader<PayloadStream<R>>,
    flags: u8,
    raw: bool,
    remaining: usize,
    scratch: AlignedScratch,
}

fn map_unexpected_eof(err: Error) -> Error {
    match err {
        Error::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof => Error::LengthMismatch,
        other => other,
    }
}

impl<R: Read> SequenceStream<R> {
    fn open<C: NoritoSchema + DecodeCollection<T>, T: SerializePayload>(
        reader: R,
        require_match: bool,
    ) -> Result<Self, Error> {
        let (mut reader, flags) = open::<C, _>(reader, require_match)?;
        let _layout = DecodeFlagsGuard::enter(flags);
        let raw = C::SHAPE.raw_bytes(flags) && T::__norito_byte_elements(&[]).is_some();
        let minimum = if raw {
            1
        } else {
            len_prefix_len_with_flags(0, flags)
        };
        let remaining = reader
            .read_count(flags, minimum)
            .map_err(map_unexpected_eof)?;
        Ok(Self {
            reader,
            flags,
            raw,
            remaining,
            scratch: AlignedScratch::default(),
        })
    }

    pub(crate) fn vector<T: SerializePayload + NoritoSchema>(
        reader: R,
        require_match: bool,
    ) -> Result<Self, Error> {
        Self::open::<Vec<T>, T>(reader, require_match)
    }

    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }

    fn read_body<T>(&mut self) -> Result<&[u8], Error> {
        let len = self.reader.read_element_len(self.flags)?;
        // Require depth before growing scratch for a value we will decode.
        let _depth = super::DecodeDepthGuard::enter()?;
        let bytes =
            self.scratch
                .read_exact(&mut self.reader, len, archived_payload_align::<T>())?;
        // Once the body has been read, even an invalid value consumes its entry.
        self.remaining -= 1;
        Ok(bytes)
    }

    /// Called only while the iterator has a remaining entry.
    pub(crate) fn read_value<T>(&mut self) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        let _layout = DecodeFlagsGuard::enter(self.flags);
        if self.raw {
            let mut byte = [0];
            self.reader.read_exact(&mut byte)?;
            self.remaining -= 1;
            return T::__norito_scalar(&byte);
        }
        decode_canonical_value(self.read_body::<T>()?)
    }

    /// Avoid a reader call and CRC update per byte for bulk consumption. Lazy
    /// next() reads just one byte so it never prefetches a later element.
    fn drain_raw<A>(
        &mut self,
        mut acc: A,
        mut visit: impl FnMut(A, &[u8]) -> Result<A, Error>,
    ) -> Result<A, Error> {
        let mut buffer = [0; STREAM_CHUNK_BYTES];
        while self.remaining != 0 {
            let count = self.remaining.min(buffer.len());
            self.reader.read_exact(&mut buffer[..count])?;
            self.remaining -= count;
            acc = visit(acc, &buffer[..count])?;
        }
        Ok(acc)
    }

    fn fold<T, A>(
        mut self,
        mut acc: A,
        mut f: impl FnMut(A, T) -> Result<A, Error>,
    ) -> Result<A, Error>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        let _layout = DecodeFlagsGuard::enter(self.flags);
        if self.raw {
            acc = self.drain_raw(acc, |acc, bytes| {
                bytes
                    .chunks_exact(1)
                    .try_fold(acc, |acc, byte| f(acc, T::__norito_scalar(byte)?))
            })?;
        } else {
            while self.remaining != 0 {
                let bytes = self.read_body::<T>()?;
                let value = decode_canonical_value(bytes)?;
                // A user fold runs in the element's context outside its panic guard.
                let _depth = super::DecodeDepthGuard::enter()?;
                let _context = super::PayloadCtxGuard::enter(bytes);
                acc = f(acc, value)?;
            }
        }
        self.reader.verify_frame()?;
        Ok(acc)
    }

    fn collect<T, C>(self) -> Result<C, Error>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
        C: DecodeCollection<T>,
    {
        let out = C::reserve_output(self.remaining)?;
        self.fold(out, |mut out, item| {
            out.push_decoded(item)?;
            Ok(out)
        })
    }

    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        let _layout = DecodeFlagsGuard::enter(self.flags);
        if self.remaining != 0 {
            if self.raw {
                self.drain_raw((), |(), _| Ok(()))?;
            } else {
                self.reader
                    .drain_fields(self.remaining, |reader| reader.read_element_len(self.flags))?;
                self.remaining = 0;
            }
        }
        self.reader.verify_frame()
    }
}

pub(crate) fn inspect_vec_len<R: Read, T: SerializePayload + NoritoSchema>(
    reader: R,
    max_elements: usize,
) -> Result<usize, Error> {
    let limits = super::DecodeLimits::new(
        max_elements,
        usize::MAX,
        usize::MAX,
        usize::MAX,
        super::MAX_VALUE_NESTING_DEPTH,
    );
    super::with_decode_limits(limits, || {
        Ok(SequenceStream::vector::<T>(reader, false)?.remaining)
    })
}

pub(crate) fn fold_vec<R, T, A>(reader: R, acc: A, mut f: impl FnMut(A, T) -> A) -> Result<A, Error>
where
    R: Read,
    T: for<'de> DeserializePayload<'de> + SerializePayload + NoritoSchema,
{
    SequenceStream::vector::<T>(reader, false)?.fold(acc, |acc, item| Ok(f(acc, item)))
}

pub(crate) fn collect_sequence<R, T, C>(reader: R) -> Result<C, Error>
where
    R: Read,
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    C: DecodeCollection<T> + NoritoSchema,
{
    SequenceStream::open::<C, T>(reader, false)?.collect::<T, C>()
}

pub(crate) fn collect_vec<R, T>(reader: R) -> Result<Vec<T>, Error>
where
    R: Read,
    T: for<'de> DeserializePayload<'de> + SerializePayload + NoritoSchema,
{
    let mut stream = SequenceStream::vector::<T>(reader, false)?;
    if !stream.raw || T::__norito_from_byte_elements(Vec::new()).is_err() {
        return stream.collect::<T, _>();
    }
    // The count is the byte extent. Read directly into the admitted output,
    // initializing only one chunk ahead even for a truncated large frame.
    let mut bytes = super::try_decode_exact_vec(stream.remaining)?;
    let _layout = DecodeFlagsGuard::enter(stream.flags);
    while bytes.len() < stream.remaining {
        let start = bytes.len();
        let chunk = (stream.remaining - start).min(STREAM_CHUNK_BYTES);
        bytes.resize(start + chunk, 0);
        stream.reader.read_exact(&mut bytes[start..])?;
    }
    stream.reader.verify_frame()?;
    T::__norito_from_byte_elements(bytes).map_err(|_| Error::LengthMismatch)
}
