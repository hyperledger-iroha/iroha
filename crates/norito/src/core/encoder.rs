//! Serialization destinations used by the Norito core codec.
use super::{
    ByteSink, Error,
    encode_writers::{ExactSliceWriter, LengthCountingWriter},
};
use std::io::{self, Write};
/// Non-generic destination used by [`super::NoritoSerialize`] implementations.
///
/// Erasing the concrete [`Write`] type at the outer serialization boundary prevents every model
/// type from being monomorphized once per destination. A dedicated buffer path keeps the common
/// temporary-field and bare-payload encoders allocation-free beyond the buffer they already own.
pub struct Encoder<'a> {
    sink: EncoderSink<'a>,
    written: usize,
    limit: Option<usize>,
    rejected_write: bool,
    wide_prefixes_left: u8,
    lengths: Option<&'a mut ChildLengths>,
    field_buffer: Option<&'a mut [u8]>,
}

/// A pair of streams over one immutable payload. The first stream retains only
/// the bounded set of outer and large field lengths needed by the second.
/// Compact children can supply their own lengths in fixed scratch. No payload
/// bytes, caller-provided lengths or allocations are retained.
#[doc(hidden)]
pub struct RepeatedImmutablePayload<'a> {
    value: &'a dyn super::SerializePayload,
    measured: std::cell::Cell<Option<StreamLengths>>,
}

impl<'a> RepeatedImmutablePayload<'a> {
    /// Borrow a repeatable source for the checksum and output passes of one frame.
    /// Both passes must visit the same fields in the same layout.
    pub fn new(value: &'a dyn super::SerializePayload) -> Self {
        Self {
            value,
            measured: std::cell::Cell::new(None),
        }
    }
}

impl super::SerializePayload for RepeatedImmutablePayload<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_immutable_stream(self.value, Some(&self.measured))
    }
}

#[derive(Clone, Copy, Default)]
struct StreamLengths {
    entries: [usize; 16],
    used: usize,
    replay: Option<usize>,
    layout: u8,
}

/// Lengths in preorder for one immutable subtree. Counting reserves a slot on entry
/// and fills it on exit. When the table fills, counting still completes every
/// retained ancestor. Measure again when the stream consumes the last entry.
pub(super) struct ChildLengths {
    entries: [usize; 128],
    used: usize,
    next: usize,
    stream: Option<StreamLengths>,
}
enum EncoderSink<'a> {
    Buffer(&'a mut Vec<u8>),
    Writer(&'a mut dyn Write),
    /// Bounded field scratch owned by an immutable stream.
    Scratch(FieldScratch<'a>),
    Counting(&'a mut LengthCountingWriter),
    /// Compares every byte with an expected encoding instead of storing it.
    Compare(Comparison<'a>),
}

// The encoder owns the work budget and length checks. Its sink only
// delivers admitted bytes, preserving an external writer's specializations.
impl Write for EncoderSink<'_> {
    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Buffer(buffer) => buffer.write(bytes),
            Self::Scratch(field) => field.append(bytes).map(|()| bytes.len()),
            Self::Writer(writer) => writer.write(bytes),
            Self::Counting(counter) => counter.write(bytes),
            Self::Compare(comparison) => comparison.exact.write(bytes),
        }
    }

    #[inline(always)]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Buffer(buffer) => buffer.write_all(bytes),
            Self::Writer(writer) => writer.write_all(bytes),
            Self::Counting(counter) => counter.write_all(bytes),
            Self::Scratch(_) | Self::Compare(_) => self.write(bytes).map(|_| ()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Self::Writer(writer) = self {
            writer.flush()
        } else {
            Ok(())
        }
    }
}

/// The stream already measured this field. Framing nested children in place
/// avoids measuring them again when the fixed preorder table runs out.
struct FieldScratch<'a> {
    bytes: &'a mut [u8],
    used: usize,
}
impl FieldScratch<'_> {
    /// A failed reservation invalidates the entire staged field, even if
    /// the caller ignores the error and keeps writing.
    #[inline]
    fn end_after(&mut self, additional: usize) -> Result<usize, Error> {
        let Some(end) = self
            .used
            .checked_add(additional)
            .filter(|&end| end <= self.bytes.len())
        else {
            self.used = usize::MAX;
            return Err(Error::LengthMismatch);
        };
        Ok(end)
    }

    #[inline]
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let end = self
            .end_after(bytes.len())
            .map_err(|_| io::ErrorKind::InvalidData)?;
        self.bytes[self.used..end].copy_from_slice(bytes);
        self.used = end;
        Ok(())
    }

    /// Start recorded children at their final offset even for wide varints.
    /// Unrecorded children reserve the minimum and get patched on return.
    #[inline]
    fn begin_child(&mut self, compact: bool, measured: Option<usize>) -> io::Result<()> {
        let len = measured.unwrap_or_default();
        if !compact {
            return self.append(&(len as u64).to_le_bytes());
        }
        if len < 128 {
            return self.append(&[len as u8]);
        }
        let mut prefix = [0; super::MAX_VARINT_BYTES];
        let width = super::encode_varint(len as u64, &mut prefix);
        self.append(&prefix[..width])
    }
}
/// Expected bytes under comparison and the innermost length they declared.
struct Comparison<'a> {
    exact: ExactSliceWriter<'a>,
    /// End, in exact-scope coordinates, of the innermost child whose length
    /// was read from the expected bytes. Writing past it is a byte mismatch,
    /// whereas writing past a measured bound is the serializer's own error.
    claimed_end: Option<usize>,
}
/// Width of a fixed little-endian `u64` length prefix.
const FIXED_PREFIX_LEN: usize = 8;

// Large preallocated frames often wrap their payload in several compact fields.
// Limit speculation to the leading fields so a long sequence of tiny elements
// does not have to move every element back over an oversized placeholder.
const WIDE_PREFIX_BUDGET: u8 = 16;
const WIDE_PREFIX_LEN: usize = 3;
const WIDE_BODY_MIN: usize = 1 << 14;

#[inline]
fn reserve_prefix(buffer: &mut Vec<u8>, compact: bool, wide_left: &mut u8) -> usize {
    if !compact {
        buffer.extend_from_slice(&[0; FIXED_PREFIX_LEN]);
        FIXED_PREFIX_LEN
    } else if *wide_left != 0 && buffer.capacity() - buffer.len() >= WIDE_BODY_MIN + WIDE_PREFIX_LEN
    {
        // Any body that ultimately needs a shorter prefix fits even with
        // this placeholder. Never grow an exact reservation to speculate.
        *wide_left -= 1;
        buffer.extend_from_slice(&[0; WIDE_PREFIX_LEN]);
        WIDE_PREFIX_LEN
    } else {
        buffer.push(0);
        1
    }
}

// The only scoped state is the active bound. Actual successful writes and an
// observed overrun survive errors and unwind, including errors a child ignores.
struct ExactLengthScope<'scope, 'sink> {
    encoder: &'scope mut Encoder<'sink>,
    previous_limit: Option<usize>,
}
impl Drop for ExactLengthScope<'_, '_> {
    fn drop(&mut self) {
        self.encoder.limit = self.previous_limit;
    }
}
// A child whose length the expected bytes declared: restores the enclosing
// bound and claimed end on return and unwind.
struct ClaimedLengthScope<'scope, 'sink> {
    encoder: &'scope mut Encoder<'sink>,
    previous_limit: Option<usize>,
    previous_claimed_end: Option<usize>,
}
impl Drop for ClaimedLengthScope<'_, '_> {
    fn drop(&mut self) {
        self.encoder.limit = self.previous_limit;
        if let EncoderSink::Compare(comparison) = &mut self.encoder.sink {
            comparison.claimed_end = self.previous_claimed_end;
        }
    }
}
impl<'a> Encoder<'a> {
    fn with_sink(sink: EncoderSink<'a>) -> Self {
        Self {
            sink,
            written: 0,
            limit: None,
            rejected_write: false,
            wide_prefixes_left: 0,
            lengths: None,
            field_buffer: None,
        }
    }
    /// Create an encoder over an arbitrary byte writer.
    pub fn new(writer: &'a mut dyn Write) -> Self {
        Self::with_sink(EncoderSink::Writer(writer))
    }
    /// Create an encoder that appends directly to `buffer`.
    ///
    /// Use this when the caller needs owned payload bytes. Length-prefixed fields
    /// stream through their destination without staging in a separate buffer.
    /// The sink representation remains an implementation detail.
    #[doc(hidden)]
    pub fn for_buffer(buffer: &'a mut Vec<u8>) -> Self {
        Self::with_sink(EncoderSink::Buffer(buffer))
    }
    pub(super) fn for_byte_sink(sink: &'a mut ByteSink) -> Self {
        // Framed writes append after the reserved header. The sink computes
        // its checksum once the payload is complete.
        let preallocated = sink.headroom >= super::Header::SIZE
            && sink.buf.capacity() - sink.buf.len() >= WIDE_BODY_MIN + WIDE_PREFIX_LEN;
        let mut encoder = Self::for_buffer(&mut sink.buf);
        if preallocated {
            encoder.wide_prefixes_left = WIDE_PREFIX_BUDGET;
        }
        encoder
    }
    pub(super) fn for_counting(counter: &'a mut LengthCountingWriter) -> Self {
        Self::with_sink(EncoderSink::Counting(counter))
    }

    /// A failed append or compact-prefix expansion poisons the scratch even
    /// if the serializer suppresses the write error. Never return a prefix.
    pub(crate) fn try_scratch(
        value: &dyn super::SerializePayload,
        bytes: &'a mut [u8],
    ) -> Result<Option<(usize, bool)>, Error> {
        if super::encode_work::thread_accounting_active() || super::decode_limits_active() {
            return Ok(None);
        }
        let _context = super::EncodeContextGuard::enter();
        let _layout = super::DecodeFlagsGuard::enter(super::default_encode_flags());
        let used = Self::stage_payload(value, bytes)?;
        // Only this traversal knows whether a compact length was emitted.
        // Preserve the caller's flags and context when the guards drop.
        Ok(used.map(|len| (len, super::compact_len_used())))
    }

    // Serialize in the caller's layout. A scratch overflow is sticky even if
    // the value itself ignores the failed write.
    fn stage_payload(
        value: &dyn super::SerializePayload,
        bytes: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        let mut encoder = Encoder::with_sink(EncoderSink::Scratch(FieldScratch { bytes, used: 0 }));
        let result = value.serialize(&mut encoder);
        let EncoderSink::Scratch(field) = encoder.sink else {
            return Err(Error::LengthMismatch);
        };
        if field.used == usize::MAX {
            return Ok(None);
        }
        result?;
        if encoder.rejected_write {
            return Err(Error::LengthMismatch);
        }
        Ok(Some(field.used))
    }

    /// Stream a deterministic immutable source with a fixed stack allowance for
    /// nested lengths. The source must emit the same field traversal on every pass.
    /// General serializers, non-stream destinations and metered work keep their
    /// ordinary measurement semantics.
    ///
    /// # Errors
    /// Propagates source and destination errors. Every emitted child must still
    /// exactly fill its measured length. Discard the destination on error.
    #[doc(hidden)]
    pub fn write_immutable_payload(
        &mut self,
        value: &dyn super::SerializePayload,
    ) -> Result<(), Error> {
        self.write_immutable_stream(value, None)
    }

    fn write_immutable_stream(
        &mut self,
        value: &dyn super::SerializePayload,
        pair: Option<&std::cell::Cell<Option<StreamLengths>>>,
    ) -> Result<(), Error> {
        let saved = pair
            .and_then(std::cell::Cell::take)
            .filter(|plan| plan.layout == super::effective_layout_flags());
        if self.limit.is_some()
            || self.rejected_write
            || self.lengths.is_some()
            || super::encode_work::thread_accounting_active()
            || super::decode_limits_active()
        {
            return value.serialize(self);
        }
        let EncoderSink::Writer(destination) = &mut self.sink else {
            return value.serialize(self);
        };
        let mut lengths = ChildLengths {
            entries: [0; 128],
            used: 0,
            next: 0,
            stream: pair.map(|_| saved.unwrap_or_default()),
        };
        if saved.is_some() {
            // A replay has no ordinary preorder slots to consume. Unrecorded
            // small children use the same scratch as after a full table.
            lengths.next = lengths.entries.len();
            lengths.used = lengths.next;
        }
        let mut field_buffer = [0_u8; 2048];
        let mut stream = Encoder::new(&mut **destination);
        stream.field_buffer = Some(&mut field_buffer);
        stream.lengths = Some(&mut lengths);
        let result = value.serialize(&mut stream);
        self.rejected_write = stream.rejected_write;
        result?;
        if self.rejected_write || lengths.next != lengths.used {
            return Err(Error::LengthMismatch);
        }
        if let (Some(pair), Some(mut plan)) = (pair, lengths.stream) {
            match plan.replay {
                None => {
                    plan.layout = super::effective_layout_flags();
                    plan.replay = Some(0);
                    pair.set(Some(plan));
                }
                Some(consumed) if consumed != plan.used => return Err(Error::LengthMismatch),
                Some(_) => {}
            }
        }
        Ok(())
    }

    pub(super) fn measure_child(
        &mut self,
        value: &dyn super::SerializePayload,
    ) -> Result<usize, Error> {
        // A counting encoder records lengths but never consumes them, even if a nested
        // exact scope forces the ordinary measured path for one of its children.
        if !matches!(self.sink, EncoderSink::Writer(_) | EncoderSink::Scratch(_)) {
            return super::encoded_payload_len(value);
        }
        let Some(lengths) = self.lengths.as_deref_mut() else {
            return super::encoded_payload_len(value);
        };
        if lengths.stream.is_some()
            && (super::encode_work::thread_accounting_active() || super::decode_limits_active())
        {
            // A nested active scope must retain its own count and write charges.
            lengths.stream = None;
        }
        if self.field_buffer.is_some()
            && let Some(plan) = &mut lengths.stream
            && let Some(next) = &mut plan.replay
            && *next < plan.used
        {
            let length = plan.entries[*next];
            *next += 1;
            return Ok(length);
        }
        let length = if lengths.next < lengths.used {
            let length = lengths.entries[lengths.next];
            lengths.next += 1;
            length
        } else {
            lengths.next = 0;
            lengths.used = 0;
            let length = super::encoded_payload_len_recording(value, Some(lengths))?;
            // Retain the complete lengths of ancestors even when the table fills.
            lengths.used = lengths.used.min(lengths.entries.len());
            length
        };
        if let Some(scratch) = self.field_buffer.as_ref()
            && (self.limit.is_none() || length > scratch.len())
            && let Some(plan) = &mut lengths.stream
            && plan.replay.is_none()
            && plan.used < plan.entries.len()
        {
            // The replay measures every top-level child and only nested
            // children that overflow scratch. Each still has an exact bound.
            plan.entries[plan.used] = length;
            plan.used += 1;
        }
        Ok(length)
    }

    /// Once the preorder table fills, the remaining siblings of a measured
    /// ancestor have no retained lengths. Stage each such small field once
    /// and use its actual byte count for the prefix. The enclosing exact
    /// bounds still apply to both writes. A miss has emitted no prefix.
    pub(super) fn write_unrecorded_child(
        &mut self,
        value: &dyn super::SerializePayload,
        prefix: super::LengthPrefix,
    ) -> Result<bool, Error> {
        if self.field_buffer.is_none()
            || self.limit.is_none()
            || self.rejected_write
            || !self
                .lengths
                .as_ref()
                .is_some_and(|table| table.next == table.entries.len())
            || super::encode_work::thread_accounting_active()
            || super::decode_limits_active()
        {
            return Ok(false);
        }
        let scratch = self.field_buffer.take().expect("immutable field buffer");
        let result = (|| {
            let Some(used) = Encoder::stage_payload(value, scratch)? else {
                return Ok(false);
            };
            let length = u64::try_from(used).map_err(|_| Error::LengthMismatch)?;
            match prefix {
                super::LengthPrefix::Layout(flags) => {
                    super::write_len_with_flags(self, length, flags)?
                }
                super::LengthPrefix::Fixed => self.write_all(&length.to_le_bytes())?,
            }
            self.write_all(&scratch[..used])?;
            Ok(true)
        })();
        self.field_buffer = Some(scratch);
        result
    }

    /// Stage a measured field of an immutable source in a fixed stack slice.
    /// Its children replay the same length table and exact bounds. Oversized
    /// fields keep streaming, so their descendants can use this buffer.
    pub(super) fn write_measured_immutable_child(
        &mut self,
        value: &dyn super::SerializePayload,
        measured: usize,
    ) -> Result<bool, Error> {
        if self.field_buffer.is_none()
            || super::encode_work::thread_accounting_active()
            || super::decode_limits_active()
        {
            return Ok(false);
        }
        let Some(scratch) = self.field_buffer.take_if(|bytes| measured <= bytes.len()) else {
            return Ok(false);
        };
        let mut child = Encoder::with_sink(EncoderSink::Scratch(FieldScratch {
            bytes: &mut scratch[..measured],
            used: 0,
        }));
        child.lengths = self.lengths.as_deref_mut();
        let result = {
            let _work = super::encode_work::ValueGuard::enter()?;
            value.serialize(&mut child)
        };
        let used = match child.sink {
            EncoderSink::Scratch(field) => field.used,
            // A serializer can replace its encoder. Treat the lost scratch
            // destination like an overflow, even if the caller ignores the error.
            _ => usize::MAX,
        };
        self.rejected_write |= child.rejected_write || used == usize::MAX;
        let result = if self.rejected_write {
            Err(Error::LengthMismatch)
        } else {
            result.and_then(|()| {
                if used != measured {
                    return Err(Error::LengthMismatch);
                }
                self.write_all(&scratch[..measured]).map_err(Error::from)
            })
        };
        self.field_buffer = Some(scratch);
        result.map(|()| true)
    }

    pub(super) fn record_lengths(&mut self, lengths: Option<&'a mut ChildLengths>) {
        self.lengths = lengths;
    }

    pub(super) fn is_counting(&self) -> bool {
        matches!(self.sink, EncoderSink::Counting(_))
    }

    /// Keep individual field boundaries for exact writes, child-length replay,
    /// comparison diagnostics and every metered measurement.
    #[inline]
    pub(super) fn can_batch_scalars(&self) -> bool {
        self.limit.is_none()
            && !self.rejected_write
            && self.lengths.is_none()
            && !matches!(self.sink, EncoderSink::Compare(_) | EncoderSink::Scratch(_))
            && !super::encode_work::thread_accounting_active()
            && !crate::debug_trace_enabled()
    }

    /// Reserve the complete, checked wire extent before emitting the count.
    /// A buffer with preceding fields keeps its amortized growth policy.
    #[inline]
    pub(super) fn reserve_scalar_slice(&mut self, bytes: usize) -> Result<(), Error> {
        if let EncoderSink::Buffer(buffer) = &mut self.sink {
            if bytes <= buffer.capacity() - buffer.len() {
                return Ok(());
            }
            let result = if buffer.is_empty() {
                buffer.try_reserve_exact(bytes)
            } else {
                buffer.try_reserve(bytes)
            };
            result.map_err(|_| Error::AllocationFailed {
                bytes: super::limit_to_u64(bytes),
            })?;
        }
        Ok(())
    }

    /// Run `body` against an encoder that compares with `expected`.
    ///
    /// Returns the body's result and the comparison, whose verdict is that of
    /// serializing into an [`ExactSliceWriter`] over `expected`.
    pub(super) fn compare_against<R>(
        expected: &'a [u8],
        body: impl FnOnce(&mut Encoder<'a>) -> R,
    ) -> (R, ExactSliceWriter<'a>) {
        let mut encoder = Self::with_sink(EncoderSink::Compare(Comparison {
            exact: ExactSliceWriter::new(expected),
            claimed_end: None,
        }));
        let result = body(&mut encoder);
        let exact = match encoder.sink {
            EncoderSink::Compare(comparison) => comparison.exact,
            _ => {
                let mut exact = ExactSliceWriter::new(expected);
                exact.mark_mismatch();
                exact
            }
        };
        (result, exact)
    }

    /// Whether this encoder compares with expected bytes, outside any bounded
    /// work or count scope, with no overrun observed.
    pub(super) fn compares_in_place(&self) -> bool {
        matches!(self.sink, EncoderSink::Compare(_))
            && !self.rejected_write
            && !super::encode_work::thread_accounting_active()
    }

    /// The `len` expected bytes that follow the next `skip`, when present.
    pub(super) fn compare_upcoming(&self, skip: usize, len: usize) -> Option<&[u8]> {
        let EncoderSink::Compare(comparison) = &self.sink else {
            return None;
        };
        let start = skip;
        comparison
            .exact
            .remaining()
            .get(start..start.checked_add(len)?)
    }

    /// Record a byte difference found without writing the differing bytes.
    pub(super) fn mark_compare_mismatch(&mut self) {
        if let EncoderSink::Compare(comparison) = &mut self.sink {
            comparison.exact.mark_mismatch();
        }
    }

    /// Bytes already appended to a destination that can place an embedded
    /// frame around its payload. Immutable scratch must not be replaying
    /// measured child lengths: the frame's internal fields own no slots in
    /// its enclosing preorder table. Nested decode scopes keep every visit.
    pub(super) fn in_place_frame_bytes(&self) -> Option<&[u8]> {
        if self.limit.is_some()
            || self.rejected_write
            || super::encode_work::thread_accounting_active()
        {
            return None;
        }
        match &self.sink {
            EncoderSink::Buffer(buffer) => Some(buffer),
            EncoderSink::Scratch(field)
                if self.lengths.is_none() && !super::decode_limits_active() =>
            {
                field.bytes.get(..field.used)
            }
            _ => None,
        }
    }

    /// Finish the original `[payload][prefix]` region as `[prefix][header][padding][payload]`.
    /// Verify the destination again after the prefix callback, before writing the header.
    pub(super) fn finish_in_place_frame(
        &mut self,
        start: usize,
        payload_end: usize,
        header: &super::Header,
        padding: usize,
    ) -> Result<(), Error> {
        if self
            .in_place_frame_bytes()
            .is_none_or(|bytes| bytes.len() < payload_end)
        {
            return Err(Error::NonCanonicalEncoding);
        }
        let bytes = match &mut self.sink {
            EncoderSink::Scratch(field) => {
                let end = field.end_after(super::Header::SIZE.saturating_add(padding))?;
                let (head, zeros) = field.bytes[field.used..end].split_at_mut(super::Header::SIZE);
                header.write(head)?;
                zeros.fill(0);
                field.used = end;
                &mut field.bytes[..end]
            }
            _ => {
                let buffer = match &mut self.sink {
                    EncoderSink::Buffer(buffer) => &mut **buffer,
                    _ => return Err(Error::NonCanonicalEncoding),
                };
                header.write(&mut *buffer)?;
                buffer.resize(
                    buffer
                        .len()
                        .checked_add(padding)
                        .ok_or(Error::LengthMismatch)?,
                    0,
                );
                buffer.as_mut_slice()
            }
        };
        let head_len = bytes.len() - payload_end;
        bytes[start..].rotate_right(head_len);
        Ok(())
    }

    #[cold]
    fn reject_overrun(&mut self) -> io::Error {
        self.rejected_write = true;
        io::ErrorKind::InvalidData.into()
    }

    // Refuse the whole requested slice before forwarding any of it. This
    // preserves ExactLengthWriter's overrun boundary even for partial writers.
    fn admitted_end(&mut self, length: usize) -> io::Result<usize> {
        if self.rejected_write {
            return Err(self.reject_overrun());
        }
        let Some(end) = self.written.checked_add(length) else {
            if let EncoderSink::Counting(counter) = &mut self.sink {
                // The counter's total includes every successful encoder write
                // and possibly earlier encoders. Its matching failed addition
                // must remain sticky for LengthCountingWriter::finish, even if
                // a hostile serializer discards this I/O error.
                let rejected = counter.add(length);
                debug_assert!(rejected.is_err());
            }
            return Err(self.reject_overrun());
        };
        if self.limit.is_some_and(|limit| end > limit) {
            if let EncoderSink::Compare(comparison) = &mut self.sink
                && comparison.claimed_end.is_some_and(|claimed| end > claimed)
            {
                // The child outgrew the length the expected bytes declared.
                comparison.exact.mark_mismatch();
            }
            return Err(self.reject_overrun());
        }
        Ok(end)
    }

    /// Serialize a measured child through this encoder's original destination.
    ///
    /// The active bound is relative to the outermost child, and is the smaller
    /// of this child's end and its enclosing bound. Restoring it requires no writer wrapper, allocation, or
    /// per-byte traversal of ancestor scopes. Only successful writes advance
    /// the shared offset; a child overrun remains sticky after scope exit.
    pub(super) fn with_exact_length(
        &mut self,
        expected_len: usize,
        serialize: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.rejected_write {
            return Err(Error::LengthMismatch);
        }
        let previous_limit = self.limit;
        if previous_limit.is_none() {
            // Bytes outside every exact scope need no duplicate accounting.
            // Each outermost child starts a fresh relative coordinate system.
            self.written = 0;
        }
        let Some(expected_end) = self.written.checked_add(expected_len) else {
            self.rejected_write = true;
            return Err(Error::LengthMismatch);
        };
        self.limit = Some(previous_limit.map_or(expected_end, |limit| limit.min(expected_end)));
        let scope = ExactLengthScope {
            encoder: self,
            previous_limit,
        };
        let result = serialize(scope.encoder);
        if scope.encoder.rejected_write {
            return Err(Error::LengthMismatch);
        }
        result?;
        (scope.encoder.written == expected_end)
            .then_some(())
            .ok_or_else(|| Error::LengthMismatch)
    }

    /// Frame `value` as `[len][payload]` from the bytes it actually writes.
    ///
    /// A buffer destination reserves the prefix, serializes the child once and
    /// patches the prefix with the written length. A counting destination adds
    /// the child's bytes to its own total and then the prefix they require.
    /// Neither measures the child in a separate pass, so nesting depth no
    /// longer multiplies the work, and a length can never disagree with the
    /// bytes it frames. The emitted bytes equal the measured path's.
    ///
    /// Streams, exact lengths and metered work retain measurement.
    /// A scratch child also preserves decode charges.
    ///
    /// # Errors
    /// Discard partial output after any child, measurement or write error.
    #[inline(always)]
    pub(super) fn write_framed_child(
        &mut self,
        value: &dyn super::SerializePayload,
        prefix: super::LengthPrefix,
        tls: &super::DecodeTls,
    ) -> Result<(), Error> {
        let compact = match prefix {
            super::LengthPrefix::Layout(flags) => {
                super::validate_layout_code(flags)?;
                super::compact_len_enabled_for_flags(flags)
            }
            super::LengthPrefix::Fixed => {
                super::validate_layout_code(
                    tls.effective_flags()
                        .unwrap_or_else(super::default_encode_flags),
                )?;
                false
            }
        };
        if self.rejected_write || super::encode_work::thread_accounting_active() {
            return super::write_measured_child(self, value, prefix);
        }
        if matches!(self.sink, EncoderSink::Compare(_)) {
            return self.compare_framed_child(value, compact, tls);
        }
        if self.limit.is_some()
            || (matches!(self.sink, EncoderSink::Scratch(_))
                && !tls.budget.get().is_null()
                && super::decode_limits_active())
        {
            return super::write_measured_child(self, value, prefix);
        }
        // Keep the destination checks local to each arm. Only scratch can
        // have a measured child, and a serializer can replace the encoder.
        let (body_at, reserved) = match &mut self.sink {
            EncoderSink::Buffer(buffer) => {
                let reserved = reserve_prefix(buffer, compact, &mut self.wide_prefixes_left);
                (buffer.len(), reserved)
            }
            EncoderSink::Scratch(field) => {
                let measured = self.lengths.as_deref_mut().and_then(|lengths| {
                    if lengths.next >= lengths.used {
                        return None;
                    }
                    let len = lengths.entries[lengths.next];
                    lengths.next += 1;
                    Some(len)
                });
                field.begin_child(compact, measured)?;
                let start = field.used;
                value.serialize(self)?;
                let EncoderSink::Scratch(field) = &self.sink else {
                    return Err(Error::LengthMismatch);
                };
                if self.rejected_write
                    || field.used == usize::MAX
                    || measured.is_some_and(|len| field.used.checked_sub(start) != Some(len))
                {
                    self.rejected_write = true;
                    return Err(Error::LengthMismatch);
                }
                if measured.is_none() {
                    self.patch_prefix(start, if compact { 1 } else { FIXED_PREFIX_LEN })?;
                }
                if compact {
                    tls.note_compact_len();
                }
                return Ok(());
            }
            EncoderSink::Counting(counter) => {
                let start = counter.len;
                self.count_framed_child(value, start, compact)?;
                if compact {
                    tls.note_compact_len();
                }
                return Ok(());
            }
            EncoderSink::Writer(_) | EncoderSink::Compare(_) => {
                return super::write_measured_child(self, value, prefix);
            }
        };
        value.serialize(self)?;
        if self.rejected_write {
            return Err(Error::LengthMismatch);
        }
        if !matches!(self.sink, EncoderSink::Buffer(_)) {
            return Err(Error::LengthMismatch);
        }
        self.patch_prefix(body_at, reserved)?;
        if compact {
            tls.note_compact_len();
        }
        Ok(())
    }

    /// Fill the reserved prefix with the length the child actually wrote.
    // Inline after each destination check so small fields need no second dispatch.
    #[inline(always)]
    fn patch_prefix(&mut self, body_at: usize, reserved: usize) -> Result<(), Error> {
        let bytes = match &mut self.sink {
            EncoderSink::Buffer(buffer) => buffer.as_mut_slice(),
            EncoderSink::Scratch(field) => &mut field.bytes[..field.used],
            _ => return Err(Error::LengthMismatch),
        };
        let length = bytes
            .len()
            .checked_sub(body_at)
            .ok_or(Error::LengthMismatch)?;
        if reserved == FIXED_PREFIX_LEN {
            bytes[body_at - FIXED_PREFIX_LEN..body_at]
                .copy_from_slice(&(length as u64).to_le_bytes());
        } else if reserved == 1 && length < 128 {
            bytes[body_at - 1] = length as u8;
        } else {
            self.patch_varint(body_at, length, reserved)?;
        }
        Ok(())
    }

    /// Move the body only when the actual compact width differs from the reservation.
    fn patch_varint(
        &mut self,
        body_at: usize,
        length: usize,
        reserved: usize,
    ) -> Result<(), Error> {
        let mut varint = [0; super::MAX_VARINT_BYTES];
        let width = super::encode_varint(length as u64, &mut varint);
        let start = body_at - reserved;
        let body_end = body_at + length;
        let new_start = start + width;
        let new_end = new_start + length;
        let bytes = match &mut self.sink {
            EncoderSink::Buffer(buffer) => {
                if width > reserved {
                    buffer.resize(new_end, 0);
                }
                if width != reserved {
                    buffer.copy_within(body_at..body_end, new_start);
                    buffer.truncate(new_end);
                }
                buffer.as_mut_slice()
            }
            EncoderSink::Scratch(field) => {
                // Scratch always reserves the minimum compact width.
                field.used = field.end_after(width - 1)?;
                field.bytes.copy_within(body_at..body_end, new_start);
                &mut field.bytes[..field.used]
            }
            _ => return Err(Error::LengthMismatch),
        };
        bytes[start..new_start].copy_from_slice(&varint[..width]);
        Ok(())
    }

    // Keep the counter's recursive call independent of the backpatch path.
    // The only position we need across serialization is the parent's start.
    // Reserve any preorder slot before visiting children, even on table spill.
    fn count_framed_child(
        &mut self,
        value: &dyn super::SerializePayload,
        start: usize,
        compact: bool,
    ) -> Result<(), Error> {
        let slot = self.lengths.as_deref_mut().map(|lengths| {
            let index = lengths.used;
            lengths.used = index.saturating_add(1);
            index
        });
        value.serialize(self)?;
        let EncoderSink::Counting(counter) = &mut self.sink else {
            return Err(Error::LengthMismatch);
        };
        if self.rejected_write {
            return Err(Error::LengthMismatch);
        }
        let length = counter
            .len
            .checked_sub(start)
            .ok_or(Error::LengthMismatch)?;
        if let (Some(index), Some(lengths)) = (slot, self.lengths.as_deref_mut())
            && let Some(entry) = lengths.entries.get_mut(index)
        {
            *entry = length;
        }
        let prefix = if compact {
            super::varint_encoded_len(u64::try_from(length).map_err(|_| Error::LengthMismatch)?)
        } else {
            FIXED_PREFIX_LEN
        };
        counter.add(prefix)?;
        Ok(())
    }

    /// Compare `[len][payload]` with the expected bytes in one pass.
    ///
    /// The expected bytes declare the length. The verdict equals that of the
    /// measured path: its output matches exactly when the declared prefix is
    /// the canonical prefix of a length `L`, the child writes exactly `L`
    /// bytes, and those bytes match. Canonical varint decoding admits only the
    /// shortest encoding, so a matching prefix is byte-identical to the one
    /// the measured path would write.
    ///
    /// # Errors
    /// Reports a difference as [`Error::NonCanonicalEncoding`] with the
    /// mismatch recorded; propagates the child's own errors.
    fn compare_framed_child(
        &mut self,
        value: &dyn super::SerializePayload,
        compact: bool,
        tls: &super::DecodeTls,
    ) -> Result<(), Error> {
        let EncoderSink::Compare(comparison) = &mut self.sink else {
            return Err(Error::LengthMismatch);
        };
        let remaining = comparison.exact.remaining();
        let declared = if compact {
            super::decode_varint_from_slice(remaining).ok()
        } else {
            remaining
                .first_chunk::<FIXED_PREFIX_LEN>()
                .map(|prefix| (u64::from_le_bytes(*prefix), FIXED_PREFIX_LEN))
        };
        let Some((length, prefix_len)) =
            declared.and_then(|(length, used)| Some((usize::try_from(length).ok()?, used)))
        else {
            // No canonical prefix of any length is there.
            comparison.exact.mark_mismatch();
            return Err(Error::NonCanonicalEncoding);
        };
        // The declared prefix stands for the bytes the measured path writes.
        if self.limit.is_some() {
            self.written = self.admitted_end(prefix_len)?;
        }
        if let EncoderSink::Compare(comparison) = &mut self.sink {
            comparison.exact.skip_matched(prefix_len);
        }
        if compact {
            tls.note_compact_len();
        }
        let previous_limit = self.limit;
        if previous_limit.is_none() {
            // Each outermost child starts a fresh relative coordinate system.
            self.written = 0;
        }
        let end = match self.written.checked_add(length) {
            Some(end) if previous_limit.is_none_or(|limit| end <= limit) => end,
            // The declared child extends past its enclosing value.
            _ => {
                self.mark_compare_mismatch();
                return Err(Error::NonCanonicalEncoding);
            }
        };
        let previous_claimed_end = match &mut self.sink {
            EncoderSink::Compare(comparison) => comparison.claimed_end.replace(end),
            _ => None,
        };
        self.limit = Some(end);
        let scope = ClaimedLengthScope {
            encoder: self,
            previous_limit,
            previous_claimed_end,
        };
        let result = value.serialize(scope.encoder);
        if scope.encoder.rejected_write {
            return Err(Error::LengthMismatch);
        }
        result?;
        if scope.encoder.written != end {
            // The child is shorter than the declared length.
            scope.encoder.mark_compare_mismatch();
            return Err(Error::NonCanonicalEncoding);
        }
        Ok(())
    }

    // Only codec helpers which have themselves measured this child may use this.
    // Arbitrary writers, including checksum/comparison writers over io::sink(),
    // must still receive every actual byte. Counting is a property of this
    // destination, never a process/thread mode inherited by unrelated encoders.
    #[inline]
    pub(super) fn count_measured_bytes(&mut self, length: usize) -> Result<bool, Error> {
        super::encode_work::charge(0)?;
        if !self.is_counting() {
            return Ok(false);
        }
        if self.rejected_write {
            return Err(self.reject_overrun().into());
        }
        if self.limit.is_none() {
            if let EncoderSink::Counting(counter) = &mut self.sink {
                counter.add(length)?;
            }
            return Ok(true);
        }
        let end = self.admitted_end(length)?;
        if let EncoderSink::Counting(counter) = &mut self.sink {
            counter.add(length)?;
            self.written = end;
        }
        Ok(true)
    }
    /// Write an entire byte slice to the serialization destination.
    ///
    /// This inherent operation keeps generated implementations independent of
    /// whether [`Write`] happens to be imported at the derive site.
    #[inline]
    pub fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        super::encode_work::charge(bytes.len())?;
        if self.rejected_write {
            return Err(self.reject_overrun());
        }
        if self.limit.is_some() {
            return self.write_all_bounded(bytes);
        }
        // Keep the unbounded entry small enough to inline direct destinations.
        // Only active exact scopes need successful-prefix accounting.
        self.sink.write_all(bytes)
    }
    /// Write a fixed-width value, such as a little-endian scalar.
    ///
    /// The constant width lets a buffer destination store the bytes inline
    /// instead of calling a general copy for a few bytes. Accounting, bounds
    /// and every other destination behave exactly as in [`Self::write_all`].
    #[inline]
    pub fn write_array<const N: usize>(&mut self, bytes: &[u8; N]) -> io::Result<()> {
        if self.limit.is_none() && !self.rejected_write && !super::encode_work::any_bounded_scope()
        {
            match &mut self.sink {
                EncoderSink::Buffer(buffer) => {
                    buffer.extend_from_slice(bytes);
                    return Ok(());
                }
                EncoderSink::Scratch(field) => return field.append(bytes),
                // Both work and count scopes are registered in any_bounded_scope.
                // A size-only write still observes sticky counter overflow.
                EncoderSink::Counting(counter) => return counter.add(N),
                EncoderSink::Writer(_) | EncoderSink::Compare(_) => {}
            }
        }
        self.write_all(bytes)
    }
    fn write_all_bounded(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        let end = self.admitted_end(bytes.len())?;
        if !matches!(self.sink, EncoderSink::Writer(_)) {
            self.sink.write_all(bytes)?;
            self.written = end;
            return Ok(());
        }

        // Keep the accepted prefix even if a later write fails.
        while !bytes.is_empty() {
            match self.write_admitted(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    fn write_admitted(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.sink.write(bytes)?;
        if written > bytes.len() {
            return Err(self.reject_overrun());
        }
        // Admission proved the complete slice fits, so every valid partial
        // write fits too. Never advance by bytes the destination did not accept.
        self.written += written;
        Ok(written)
    }
}
impl Write for Encoder<'_> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        super::encode_work::charge(bytes.len())?;
        if self.rejected_write {
            return Err(self.reject_overrun());
        }
        if self.limit.is_some() {
            self.admitted_end(bytes.len())?;
            return self.write_admitted(bytes);
        }
        self.sink.write(bytes)
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        Encoder::write_all(self, bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        super::encode_work::charge(0)?;
        self.sink.flush()
    }
}
