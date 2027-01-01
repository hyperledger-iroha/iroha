//! Count-first, allocation-bounded JSON serialization.
use super::{
    JsonObjectKey, JsonSerialize, MAX_JSON_VALUE_NESTING_DEPTH, U128_DECIMAL_DIGITS, Value,
    bounded_frame_hex::upper_hex_pair, canonical_base64::base64_digits, format_u128_decimal,
    native,
};
use std::{
    alloc::{Layout, alloc},
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    mem::MaybeUninit,
};
/// Fixed-shape failures from bounded JSON serialization.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BoundedJsonError {
    /// The serializer has no checked writer implementation.
    #[error("bounded JSON serialization is unsupported")]
    Unsupported,
    /// The compact JSON body exceeds the caller's byte cap.
    #[error("bounded JSON body exceeds its byte limit")]
    BodyTooLarge,
    /// Reserving the admitted destination buffer failed.
    #[error("bounded JSON destination allocation failed")]
    AllocationFailed,
    /// Original caller-budget or physical destination-allocation refusal.
    #[error(transparent)]
    DecodeResource(crate::core::DecodeResourceError),
    /// Original refusal with its private canonical admission scope identity.
    #[error(transparent)]
    ScopedDecodeResource(crate::core::ScopedDecodeResourceError),
    /// The serializer emitted a different length on its checked second pass.
    #[error("bounded JSON serializer length changed between passes")]
    LengthMismatch,
}
impl BoundedJsonError {
    /// Preserve the actual resource owner when a checked serializer joins binary decoding.
    #[doc(hidden)]
    pub fn from_decode_resource(error: crate::core::Error) -> Self {
        match error {
            crate::core::Error::ScopedDecodeResource(origin) => Self::ScopedDecodeResource(origin),
            error => error
                .decode_resource_error()
                .map_or(Self::Unsupported, Self::DecodeResource),
        }
    }

    /// Return the original binary resource error without reconstructing its scope identity.
    #[doc(hidden)]
    pub fn into_core_error(self) -> crate::core::Error {
        match self {
            Self::ScopedDecodeResource(origin) => crate::core::Error::ScopedDecodeResource(origin),
            Self::DecodeResource(error) => error.into(),
            Self::AllocationFailed => crate::core::Error::AllocationFailed { bytes: 0 },
            error => crate::core::Error::Message(error.to_string()),
        }
    }
}

/// A JSON output sink which checks every append before accepting it.
///
/// Implementations used by [`to_json_bounded`] never expose their destination
/// as an unbounded string. A serializer that writes directly to a string
/// can only use an unbounded sink.
pub trait JsonWriteSink {
    /// Append one Unicode scalar value.
    fn push(&mut self, value: char) -> Result<(), BoundedJsonError>;
    /// Append one UTF-8 string slice.
    fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError>;
    /// Escape string content. Custom sinks receive each original fallible character or escape append.
    #[doc(hidden)]
    fn write_string_content(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        write_string_content_scalar(value, self)
    }
    /// Append uppercase hex digits. Custom sinks can refuse each digit separately.
    #[doc(hidden)]
    fn write_upper_hex_digits(&mut self, bytes: &[u8]) -> Result<(), BoundedJsonError> {
        write_digits_scalar(self, bytes, upper_hex_pair)
    }
    /// Append complete standard Base64 blocks. The stream owns the final padding.
    #[doc(hidden)]
    fn write_base64_blocks(&mut self, blocks: &[[u8; 3]]) -> Result<(), BoundedJsonError> {
        write_digits_scalar(self, blocks, base64_digits)
    }
    /// Write the separator and quoted wire name for a derived field.
    #[doc(hidden)]
    fn write_field_prefix(&mut self, first: bool, key: &str) -> Result<(), BoundedJsonError> {
        if !first {
            self.push(',')?;
        }
        self.push('"')?;
        self.push_str(key)?;
        self.push_str("\":")
    }
    /// Reserve capacity for an ordinary unbounded sink.
    ///
    /// Counted and exact sinks ignore this hint because their capacity is admitted separately.
    fn reserve(&mut self, _additional: usize) -> Result<(), BoundedJsonError> {
        Ok(())
    }
    /// Enter a JSON array or object.
    ///
    /// Checked built-in sinks reserve one structural level for the terminal
    /// value, matching the parser's root-at-depth-one convention.
    fn begin_container(&mut self) -> Result<(), BoundedJsonError> {
        Ok(())
    }
    /// Enter an array or object which the writer has established is empty.
    ///
    /// The matching [`Self::end_container`] is still required. Between these calls the
    /// writer may emit only its delimiters and optional JSON whitespace. Checked built-in sinks
    /// admit the terminal structural level without reserving a nonexistent child level.
    /// Other sinks retain their ordinary paired container ownership by default.
    fn begin_empty_container(&mut self) -> Result<(), BoundedJsonError> {
        self.begin_container()
    }
    /// Leave one successfully entered JSON array or object, including on a returned write refusal.
    fn end_container(&mut self) {}
    /// Expose the destination string only for unbounded writes.
    #[doc(hidden)]
    fn unbounded_output(&mut self) -> Option<&mut String> {
        None
    }
}

fn write_digits_scalar<T: Copy, const N: usize>(
    sink: &mut (impl JsonWriteSink + ?Sized),
    input: &[T],
    encode: impl Fn(T) -> [u8; N],
) -> Result<(), BoundedJsonError> {
    for &value in input {
        for digit in encode(value) {
            sink.push(char::from(digit))?;
        }
    }
    Ok(())
}

/// Batch ASCII conversion without a second string proportional to the input.
fn append_digits<T: Copy, const N: usize>(
    output: &mut String,
    input: &[T],
    encode: impl Fn(T) -> [u8; N],
) {
    let mut batch = [[0; N]; 64];
    for chunk in input.chunks(batch.len()) {
        let used = &mut batch[..chunk.len()];
        for (digits, &value) in used.iter_mut().zip(chunk) {
            *digits = encode(value);
        }
        output.push_str(std::str::from_utf8(used.as_flattened()).expect("ASCII digits"));
    }
}

pub(super) struct UnboundedJsonSink<'a> {
    output: &'a mut String,
}
impl<'a> UnboundedJsonSink<'a> {
    pub(super) fn new(output: &'a mut String) -> Self {
        Self { output }
    }
}
impl JsonWriteSink for UnboundedJsonSink<'_> {
    #[inline]
    fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
        self.output.push(value);
        Ok(())
    }
    fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        self.output.push_str(value);
        Ok(())
    }
    fn write_string_content(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        super::escape::write_content(value, self.output);
        Ok(())
    }
    fn write_upper_hex_digits(&mut self, bytes: &[u8]) -> Result<(), BoundedJsonError> {
        // Short prefixes cost less to append directly than to stage a batch.
        if bytes.len() < 4 {
            return write_digits_scalar(self, bytes, upper_hex_pair);
        }
        append_digits(self.output, bytes, upper_hex_pair);
        Ok(())
    }
    fn write_base64_blocks(&mut self, blocks: &[[u8; 3]]) -> Result<(), BoundedJsonError> {
        append_digits(self.output, blocks, base64_digits);
        Ok(())
    }
    fn reserve(&mut self, additional: usize) -> Result<(), BoundedJsonError> {
        self.output.reserve(additional);
        Ok(())
    }
    fn write_field_prefix(&mut self, first: bool, key: &str) -> Result<(), BoundedJsonError> {
        let prefix = if first { "\"" } else { ",\"" };
        self.output.reserve(prefix.len() + key.len() + 2);
        self.output.push_str(prefix);
        self.output.push_str(key);
        self.output.push_str("\":");
        Ok(())
    }
    fn unbounded_output(&mut self) -> Option<&mut String> {
        Some(self.output)
    }
}

/// The count pass checks the caller's limit. The second pass must reproduce
/// the admitted length, so either a byte or depth refusal is a mismatch.
enum Destination<'a> {
    Count { limit: usize },
    Exact(&'a mut [MaybeUninit<u8>]),
}

struct CheckedJsonSink<'a> {
    destination: Destination<'a>,
    length: usize,
    depth: usize,
}

impl<'a> CheckedJsonSink<'a> {
    fn new(destination: Destination<'a>) -> Self {
        Self {
            destination,
            length: 0,
            depth: 0,
        }
    }

    fn remaining(&self) -> usize {
        let limit = match &self.destination {
            Destination::Count { limit } => *limit,
            Destination::Exact(output) => output.len(),
        };
        limit - self.length
    }

    fn admit(&mut self, additional: usize) -> Result<std::ops::Range<usize>, BoundedJsonError> {
        if additional > self.remaining() {
            return Err(match self.destination {
                Destination::Count { .. } => BoundedJsonError::BodyTooLarge,
                Destination::Exact(_) => BoundedJsonError::LengthMismatch,
            });
        }
        let start = self.length;
        self.length += additional;
        Ok(start..self.length)
    }

    fn write_digits<T: Copy, const N: usize>(
        &mut self,
        input: &[T],
        encode: impl Fn(T) -> [u8; N],
    ) -> Result<(), BoundedJsonError> {
        let length = input
            .len()
            .checked_mul(N)
            .ok_or(BoundedJsonError::BodyTooLarge)?;
        if length > self.remaining() {
            // A serializer can resume after a refusal. Leave it at exactly
            // the same digit as individual pushes, including inside a block.
            if let Destination::Count { limit } = self.destination {
                self.length = limit;
                return Err(BoundedJsonError::BodyTooLarge);
            }
            return write_digits_scalar(self, input, encode);
        }
        // Only advance the cursor once every byte in the exact range is initialized.
        let end = self.length + length;
        if let Destination::Exact(output) = &mut self.destination {
            let (blocks, _) = output[self.length..end].as_chunks_mut::<N>();
            for (digits, &value) in blocks.iter_mut().zip(input) {
                digits.write_copy_of_slice(&encode(value));
            }
        }
        self.length = end;
        Ok(())
    }

    fn enter(&mut self, max_depth: usize) -> Result<(), BoundedJsonError> {
        if self.depth >= max_depth {
            return Err(match self.destination {
                Destination::Count { .. } => BoundedJsonError::Unsupported,
                Destination::Exact(_) => BoundedJsonError::LengthMismatch,
            });
        }
        self.depth += 1;
        Ok(())
    }
}

impl JsonWriteSink for CheckedJsonSink<'_> {
    fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
        if matches!(self.destination, Destination::Count { .. }) {
            return self.admit(value.len_utf8()).map(|_| ());
        }
        self.push_str(value.encode_utf8(&mut [0; 4]))
    }

    fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        let range = self.admit(value.len())?;
        if let Destination::Exact(output) = &mut self.destination {
            output[range].write_copy_of_slice(value.as_bytes());
        }
        Ok(())
    }

    fn write_string_content(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        // Escaping cannot shorten UTF-8. If a run does not fit, replay it
        // from the original cursor so a caller can resume at the scalar prefix.
        if value.len() > self.remaining() {
            return write_string_content_scalar(value, self);
        }
        let start = self.length;
        super::escape::try_write_content(value, |chunk| self.push_str(chunk)).or_else(|_| {
            self.length = start;
            write_string_content_scalar(value, self)
        })
    }

    fn write_upper_hex_digits(&mut self, bytes: &[u8]) -> Result<(), BoundedJsonError> {
        self.write_digits(bytes, upper_hex_pair)
    }

    fn write_base64_blocks(&mut self, blocks: &[[u8; 3]]) -> Result<(), BoundedJsonError> {
        self.write_digits(blocks, base64_digits)
    }

    fn begin_container(&mut self) -> Result<(), BoundedJsonError> {
        self.enter(MAX_JSON_VALUE_NESTING_DEPTH - 1)
    }

    fn begin_empty_container(&mut self) -> Result<(), BoundedJsonError> {
        self.enter(MAX_JSON_VALUE_NESTING_DEPTH)
    }

    fn end_container(&mut self) {
        debug_assert!(self.depth > 0);
        self.depth = self.depth.saturating_sub(1);
    }
}

fn allocate_exact_json_destination(
    length: usize,
) -> Result<Box<[MaybeUninit<u8>]>, BoundedJsonError> {
    if length == 0 {
        return Ok(Vec::new().into_boxed_slice());
    }
    let bytes = u64::try_from(length).map_err(|_| BoundedJsonError::BodyTooLarge)?;
    let layout =
        Layout::array::<MaybeUninit<u8>>(length).map_err(|_| BoundedJsonError::BodyTooLarge)?;
    // SAFETY: `layout` is non-zero and came from `Layout::array`. A null
    // result is handled before the pointer is converted into an owning box.
    let allocation = unsafe { alloc(layout) }.cast::<MaybeUninit<u8>>();
    if allocation.is_null() {
        return Err(BoundedJsonError::DecodeResource(
            crate::core::DecodeResourceError::AllocationFailed { bytes },
        ));
    }
    let slice = std::ptr::slice_from_raw_parts_mut(allocation, length);
    // SAFETY: `allocation` owns exactly `layout`; a boxed slice of `length`
    // `MaybeUninit<u8>` values has that same layout and safely owns raw storage.
    Ok(unsafe { Box::from_raw(slice) })
}
fn to_json_bounded_boxed_with_allocator<T, A>(
    value: &T,
    max_bytes: usize,
    allocate_destination: A,
) -> Result<Box<[u8]>, BoundedJsonError>
where
    T: JsonSerialize + ?Sized,
    A: FnOnce(usize) -> Result<Box<[MaybeUninit<u8>]>, BoundedJsonError>,
{
    let mut counter = CheckedJsonSink::new(Destination::Count { limit: max_bytes });
    value.json_serialize_to(&mut counter)?;
    let expected = counter.length;
    crate::core::reserve_decode_allocation(expected)
        .map_err(BoundedJsonError::from_decode_resource)?;
    record_destination_allocation_attempt();
    let mut output = allocate_destination(expected)?;
    if output.len() != expected {
        return Err(BoundedJsonError::LengthMismatch);
    }
    let actual = {
        let mut sink = CheckedJsonSink::new(Destination::Exact(&mut output));
        value
            .json_serialize_to(&mut sink)
            .map_err(|error| match error {
                BoundedJsonError::DecodeResource(_)
                | BoundedJsonError::ScopedDecodeResource(_)
                | BoundedJsonError::AllocationFailed => error,
                _ => BoundedJsonError::LengthMismatch,
            })?;
        sink.length
    };
    if actual != expected {
        return Err(BoundedJsonError::LengthMismatch);
    }
    // SAFETY: the exact pass writes each admitted range in order and its
    // final cursor covers the entire destination.
    let output = unsafe { output.assume_init() };
    // The sink only appends UTF-8 strings, encoded chars and ASCII digits.
    // Its checked final length covers the whole destination.
    debug_assert!(std::str::from_utf8(&output).is_ok());
    Ok(output)
}
/// Serialize `value` only when its compact JSON body fits in `max_bytes`.
///
/// The first pass executes the checked serializer against an allocation-free counter. Only an
/// admitted exact-layout destination is allocated, after which the same checked serializer runs
/// again against a sink that rejects every overrun before it appends. The completed box is
/// transferred into a `String` without copying or reallocating. Stateful serializers which produce
/// a shorter second pass are rejected by the final equality check. When serialization runs inside
/// an active decode scope, the admitted destination is charged before allocation.
///
/// This is an output-only bound: it neither parses nor validates JSON input, and it cannot police
/// allocations inside user-provided serializers or field predicates. An explicit custom checked
/// serializer is a certification boundary: it must preserve JSON grammar and structural-depth
/// accounting and control its own allocations. Built-in checked writers avoid destination-sized
/// scratch data.
pub fn to_json_bounded<T: JsonSerialize + ?Sized>(
    value: &T,
    max_bytes: usize,
) -> Result<String, BoundedJsonError> {
    let output = to_json_bounded_boxed(value, max_bytes)?;
    String::from_utf8(output.into_vec()).map_err(|_| BoundedJsonError::LengthMismatch)
}
/// Serialize `value` into one exact-layout boxed UTF-8 destination.
///
/// This performs the same allocation-free count and checked second pass as
/// [`to_json_bounded`], but allocates the admitted byte layout directly. The
/// returned box therefore has no allocator-dependent spare capacity and can be
/// transferred into a response body without copying or reallocating it.
pub fn to_json_bounded_boxed<T: JsonSerialize + ?Sized>(
    value: &T,
    max_bytes: usize,
) -> Result<Box<[u8]>, BoundedJsonError> {
    to_json_bounded_boxed_with_allocator(value, max_bytes, allocate_exact_json_destination)
}

/// Count the compact JSON bytes for a native value inside `enclosing_depth` containers.
///
/// Use zero at the document root. Only bytes belonging to `value` count toward
/// `max_bytes`. The counter applies the final writer's byte and nesting limits
/// in wire order, without allocating a destination.
pub fn bounded_json_value_len_at_depth(
    value: &Value,
    max_bytes: usize,
    enclosing_depth: usize,
) -> Result<usize, BoundedJsonError> {
    let mut counter = CheckedJsonSink {
        depth: enclosing_depth,
        ..CheckedJsonSink::new(Destination::Count { limit: max_bytes })
    };
    write_value_to(
        value,
        &mut counter,
        MAX_JSON_VALUE_NESTING_DEPTH.saturating_sub(enclosing_depth),
    )?;
    Ok(counter.length)
}

#[cfg(test)]
std::thread_local! {
    static DESTINATION_ALLOCATION_ATTEMPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
fn record_destination_allocation_attempt() {
    DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(attempts.get() + 1));
}
#[cfg(not(test))]
fn record_destination_allocation_attempt() {}
/// Write a JSON string with the canonical Norito escaping rules.
pub fn write_json_string_to<S: JsonWriteSink + ?Sized>(
    value: &str,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    output.reserve(value.len().saturating_add(2))?;
    output.push('"')?;
    write_json_string_content_to(value, output)?;
    output.push('"')
}

fn write_string_content_scalar<S: JsonWriteSink + ?Sized>(
    value: &str,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    for character in value.chars() {
        match super::escape::escaped(character) {
            None => output.push(character)?,
            // Custom sinks can refuse either hex digit independently.
            Some(escape) if escape.len() == 6 => {
                let (prefix, digits) = escape.split_at(4);
                output.push_str(prefix)?;
                for digit in digits.chars() {
                    output.push(digit)?;
                }
            }
            Some(escape) => output.push_str(escape)?,
        }
    }
    Ok(())
}

/// Escape borrowed string content into a checked sink without adding surrounding quotes.
///
/// # Errors
/// Returns the destination's original refusal.
#[doc(hidden)]
pub fn write_json_string_content_to<S: JsonWriteSink + ?Sized>(
    value: &str,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    output.write_string_content(value)
}

/// Stream one [`fmt::Display`] value as a JSON string without staging its text.
///
/// The formatter's chunks are escaped with the same rules as [`write_json_string_to`]. A
/// checked-sink failure stops formatting immediately and is returned unchanged, so an output limit
/// cannot be hidden behind a later formatting error.
#[doc(hidden)]
pub fn write_json_display_to<T: fmt::Display + ?Sized, S: JsonWriteSink + ?Sized>(
    value: &T,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    output.push('"')?;
    visit_json_display_text(value, |chunk| write_json_string_content_to(chunk, output))?;
    output.push('"')
}

/// Visit a display value's raw text without allocating an intermediate string.
///
/// This helper neither quotes nor escapes the text. It preserves the first
/// visitor error and stops subsequent visitor calls even if a formatter ignores
/// its write error. An intrinsic formatting failure returns
/// [`BoundedJsonError::Unsupported`].
///
/// # Errors
///
/// Returns the first visitor error, or `Unsupported` if formatting itself fails.
pub fn visit_json_display_text<T: fmt::Display + ?Sized>(
    value: &T,
    visitor: impl FnMut(&str) -> Result<(), BoundedJsonError>,
) -> Result<(), BoundedJsonError> {
    struct DisplayVisitor<F> {
        visitor: F,
        error: Option<BoundedJsonError>,
    }

    impl<F: FnMut(&str) -> Result<(), BoundedJsonError>> fmt::Write for DisplayVisitor<F> {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            if self.error.is_some() {
                return Err(fmt::Error);
            }
            match (self.visitor)(value) {
                Ok(()) => Ok(()),
                Err(error) => {
                    self.error = Some(error);
                    Err(fmt::Error)
                }
            }
        }
    }

    let mut streamed = DisplayVisitor {
        visitor,
        error: None,
    };
    let formatted = fmt::write(&mut streamed, format_args!("{value}"));
    if let Some(error) = streamed.error {
        return Err(error);
    }
    formatted.map_err(|_| BoundedJsonError::Unsupported)
}
fn write_json_object_key<K: JsonObjectKey + ?Sized>(key: &K, output: &mut String) {
    output.push('"');
    let Ok(()) = key.visit_json_key_text(|chunk| {
        super::escape::write_content(chunk, output);
        Ok::<(), core::convert::Infallible>(())
    });
    output.push('"');
}
/// Stream the key owner's checked canonical text as one quoted JSON string.
///
/// # Errors
/// Returns the key owner's or destination's original refusal.
#[doc(hidden)]
pub fn write_json_object_key_to<K: JsonObjectKey + ?Sized>(
    key: &K,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    output.push('"')?;
    key.visit_json_key_text_checked(|chunk| write_json_string_content_to(chunk, output))?;
    output.push('"')
}

/// Write the delimiters and contents of a JSON container.
///
/// # Errors
/// Propagates the first refusal and leaves every successfully entered container.
#[doc(hidden)]
#[inline]
pub fn write_json_container(
    output: &mut dyn JsonWriteSink,
    open: char,
    close: char,
    contents: impl FnOnce(&mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>,
) -> Result<(), BoundedJsonError> {
    begin_json_container(output, open)?;
    let result = contents(output);
    finish_json_container(output, close, result)
}

fn begin_json_container(
    output: &mut dyn JsonWriteSink,
    open: char,
) -> Result<(), BoundedJsonError> {
    output.begin_container()?;
    if let Err(error) = output.push(open) {
        output.end_container();
        return Err(error);
    }
    Ok(())
}

fn finish_json_container(
    output: &mut dyn JsonWriteSink,
    close: char,
    contents: Result<(), BoundedJsonError>,
) -> Result<(), BoundedJsonError> {
    let result = contents.and_then(|()| output.push(close));
    output.end_container();
    result
}

/// Write a named field's separator and key in a derived JSON object.
///
/// Each append remains separately fallible so a sink can accept exactly the
/// same prefix as it does for an ordinary derived field.
///
/// # Errors
/// Returns the first refusal from the sink.
#[doc(hidden)]
pub fn write_json_field_prefix(
    output: &mut dyn JsonWriteSink,
    first: &mut bool,
    key: &str,
) -> Result<(), BoundedJsonError> {
    output.write_field_prefix(core::mem::replace(first, false), key)
}

/// Dispatch an ordinary derived field to its string or checked writer.
///
/// # Errors
/// Propagates the field's original checked-write error.
#[doc(hidden)]
pub fn write_json_field_value<T: JsonSerialize + ?Sized>(
    value: &T,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    if let Some(text) = output.unbounded_output() {
        value.json_serialize(text);
        Ok(())
    } else {
        value.json_serialize_to(output)
    }
}

/// Write the key and value of an ordinary named field in declaration order.
///
/// # Errors
/// Returns the first sink or field error, including one partway through the key.
#[doc(hidden)]
pub fn write_json_named_field<T: JsonSerialize + ?Sized>(
    output: &mut dyn JsonWriteSink,
    first: &mut bool,
    key: &str,
    value: &T,
) -> Result<(), BoundedJsonError> {
    write_json_field_prefix(output, first, key)?;
    write_json_field_value(value, output)
}

/// Emit the tag and content key of a derived adjacently tagged enum.
///
/// # Errors
/// Returns the first refusal from the sink.
#[doc(hidden)]
pub fn write_json_variant_header(
    output: &mut dyn JsonWriteSink,
    tag: &str,
    variant: &str,
    content: &str,
    null_payload: bool,
) -> Result<(), BoundedJsonError> {
    output.push('"')?;
    output.push_str(tag)?;
    output.push_str("\":")?;
    write_json_string_to(variant, output)?;
    output.push(',')?;
    output.push('"')?;
    output.push_str(content)?;
    // A unit variant writes the delimiter and null in one fallible sink operation.
    output.push_str(if null_payload { "\":null" } else { "\":" })
}

/// Write a complete tagged enum with a null payload.
///
/// # Errors
/// Returns the first refusal from the sink.
#[doc(hidden)]
pub fn write_json_unit_variant(
    output: &mut dyn JsonWriteSink,
    tag: &str,
    variant: &str,
    content: &str,
) -> Result<(), BoundedJsonError> {
    write_json_container(output, '{', '}', |output| {
        write_json_variant_header(output, tag, variant, content, true)
    })
}

fn visit_u128_text<E>(
    value: u128,
    mut visitor: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    if value == 0 {
        return visitor("0");
    }
    visitor(format_u128_decimal(value, &mut [0; U128_DECIMAL_DIGITS]))
}
fn visit_i64_text<E>(value: i64, mut visitor: impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
    if value < 0 {
        visitor("-")?;
    }
    visit_u128_text(u128::from(value.unsigned_abs()), visitor)
}
fn write_u128_to<S: JsonWriteSink + ?Sized>(
    value: u128,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    if value == 0 {
        return output.push('0');
    }
    output.push_str(format_u128_decimal(value, &mut [0; U128_DECIMAL_DIGITS]))
}
fn write_i64_to<S: JsonWriteSink + ?Sized>(
    value: i64,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    if value < 0 {
        output.push('-')?;
    }
    write_u128_to(u128::from(value.unsigned_abs()), output)
}
pub(super) fn write_number_to<S: JsonWriteSink + ?Sized>(
    number: native::Number,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    match number {
        native::Number::I64(value) => write_i64_to(value, output),
        native::Number::U64(value) => write_u128_to(u128::from(value), output),
        native::Number::U128(value) => write_u128_to(value, output),
        native::Number::F64(value) => write_f64_to(value, output),
    }
}

/// Format a native number, boolean or null for a typed parser. Reuse the
/// checked value writer so exponent signs and nonfinite floats stay identical.
pub(super) fn scalar_text<'a>(
    value: &Value,
    buffer: &'a mut [u8],
) -> Result<&'a str, BoundedJsonError> {
    struct ScalarSink<'a>(&'a mut [u8]);

    impl JsonWriteSink for ScalarSink<'_> {
        fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
            self.push_str(value.encode_utf8(&mut [0; 4]))
        }

        fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
            std::io::Write::write_all(&mut self.0, value.as_bytes())
                .map_err(|_| BoundedJsonError::BodyTooLarge)
        }
    }

    let capacity = buffer.len();
    let mut sink = ScalarSink(buffer);
    write_value_to(value, &mut sink, 1)?;
    let used = capacity - sink.0.len();
    std::str::from_utf8(&buffer[..used]).map_err(|_| BoundedJsonError::LengthMismatch)
}

fn write_f64_to<S: JsonWriteSink + ?Sized>(
    value: f64,
    output: &mut S,
) -> Result<(), BoundedJsonError> {
    if !value.is_finite() {
        return output.push_str("null");
    }
    let mut buffer = ryu::Buffer::new();
    let formatted = buffer.format_finite(value);
    if let Some(exp_index) = formatted.as_bytes().iter().position(|byte| *byte == b'e') {
        output.push_str(&formatted[..=exp_index])?;
        match formatted.as_bytes().get(exp_index + 1) {
            Some(b'+') | Some(b'-') => output.push_str(&formatted[exp_index + 1..]),
            Some(_) => {
                output.push('+')?;
                output.push_str(&formatted[exp_index + 1..])
            }
            None => Ok(()),
        }
    } else {
        output.push_str(formatted)
    }
}
/// Kept in this private module so custom writers always use their JSON text.
pub struct Scalar(pub(super) Value);

impl Scalar {
    // Match number::parse, including the storage variant for positive signed
    // integers and for wide inputs whose decimal text fits in a u64.
    #[inline]
    fn number(number: native::Number) -> Option<Self> {
        use native::Number::{F64, I64, U64, U128};

        Some(Self(Value::Number(match number {
            I64(n) if n >= 0 => U64(n as u64),
            U128(n) if n <= u128::from(u64::MAX) => U64(n as u64),
            F64(_) => return None,
            n => n,
        })))
    }
}

/// Typed, straight-line JSON writer with an opt-in checked sink path.
pub trait FastJsonWrite {
    /// Forward built-in scalar writers through the `JsonSerialize` blanket impl.
    #[doc(hidden)]
    #[inline]
    fn __norito_fast_json_scalar(&self) -> Option<Scalar> {
        None
    }
    /// Fixed JSON object field order, when independent of the serialized value.
    ///
    /// Derived named structs report their emitted fields after renaming and
    /// skipping. Flattened fields and conditional omissions have no fixed order.
    /// Reading this schema never constructs or serializes a value.
    fn json_object_field_order() -> Option<&'static [&'static str]>
    where
        Self: Sized,
    {
        None
    }
    /// Serialize directly into an unbounded string.
    fn write_json(&self, output: &mut String);
    /// Serialize into a checked sink.
    ///
    /// The default implementation returns [`BoundedJsonError::Unsupported`] for
    /// bounded sinks before calling [`Self::write_json`].
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        let Some(unbounded) = output.unbounded_output() else {
            return Err(BoundedJsonError::Unsupported);
        };
        self.write_json(unbounded);
        Ok(())
    }
}
/// Run a checked JSON writer against an ordinary string destination.
///
/// Manual serializers use this to share one direct implementation between
/// bounded and ordinary output without materializing an intermediate [`super::Value`].
#[doc(hidden)]
pub fn write_with_unbounded_sink(
    output: &mut String,
    write: impl FnOnce(&mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>,
) {
    let mut sink = UnboundedJsonSink::new(output);
    write(&mut sink).expect("checked JSON serialization must accept an unbounded sink");
}

/// Run a checked typed writer against an unbounded string destination.
#[doc(hidden)]
pub fn write_json_unbounded<T: FastJsonWrite + ?Sized>(value: &T, output: &mut String) {
    let mut sink = UnboundedJsonSink::new(output);
    value
        .write_json_to(&mut sink)
        .expect("checked JSON writer must accept the unbounded sink");
}
impl FastJsonWrite for Value {
    #[inline]
    fn __norito_fast_json_scalar(&self) -> Option<Scalar> {
        match *self {
            Value::Bool(b) => b.__norito_json_scalar(),
            Value::Number(n) => Scalar::number(n),
            _ => None,
        }
    }
    fn write_json(&self, output: &mut String) {
        write_value_to(self, &mut UnboundedJsonSink::new(output), usize::MAX)
            .expect("an ordinary string accepts every JSON value");
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_value_to(self, output, MAX_JSON_VALUE_NESTING_DEPTH)
    }
}
impl<T: JsonSerialize + ?Sized> FastJsonWrite for Box<T> {
    fn write_json(&self, output: &mut String) {
        (**self).json_serialize(output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        (**self).json_serialize_to(output)
    }
}
/// Bridge: any type with a typed writer can serve as a JSON serializer.
impl<T: FastJsonWrite> JsonSerialize for T {
    #[inline]
    fn __norito_json_scalar(&self) -> Option<Scalar> {
        self.__norito_fast_json_scalar()
    }
    fn json_serialize(&self, output: &mut String) {
        self.write_json(output)
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        self.write_json_to(output)
    }
}
impl JsonSerialize for bool {
    #[inline]
    fn __norito_json_scalar(&self) -> Option<Scalar> {
        Some(Scalar(Value::Bool(*self)))
    }
    fn json_serialize(&self, output: &mut String) {
        output.push_str(if *self { "true" } else { "false" });
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        output.push_str(if *self { "true" } else { "false" })
    }
}
impl JsonObjectKey for bool {
    fn visit_json_key_text<E>(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(if *self { "true" } else { "false" })
    }
}
macro_rules! impl_nonzero_json {
    ($($ty:ty),+ $(,)?) => {$(impl_nonzero_json!(@one $ty);)+};
    (@one $ty:ty) => {
        impl JsonSerialize for $ty {
            #[inline]
            fn __norito_json_scalar(&self) -> Option<Scalar> {
                self.get().__norito_json_scalar()
            }
            fn json_serialize(&self, output: &mut String) {
                self.get().json_serialize(output);
            }
            fn json_serialize_to(
                &self,
                output: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                self.get().json_serialize_to(output)
            }
        }
        impl JsonObjectKey for $ty {
            fn visit_json_key_text<E>(
                &self,
                visitor: impl FnMut(&str) -> Result<(), E>,
            ) -> Result<(), E> {
                self.get().visit_json_key_text(visitor)
            }
        }
    };
}
impl_nonzero_json!(
    core::num::NonZeroU128,
    core::num::NonZeroU64,
    core::num::NonZeroU32,
    core::num::NonZeroU16,
    core::num::NonZeroUsize,
);
impl JsonSerialize for str {
    fn json_serialize(&self, output: &mut String) {
        super::write_json_string(self, output);
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_json_string_to(self, output)
    }
}
impl JsonSerialize for std::time::Duration {
    fn json_serialize(&self, output: &mut String) {
        output.push_str("{\"secs\":");
        JsonSerialize::json_serialize(&self.as_secs(), output);
        output.push_str(",\"nanos\":");
        JsonSerialize::json_serialize(&self.subsec_nanos(), output);
        output.push('}');
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        output.begin_container()?;
        let result = (|| {
            output.push_str("{\"secs\":")?;
            JsonSerialize::json_serialize_to(&self.as_secs(), output)?;
            output.push_str(",\"nanos\":")?;
            JsonSerialize::json_serialize_to(&self.subsec_nanos(), output)?;
            output.push('}')?;
            Ok(())
        })();
        output.end_container();
        result
    }
}
impl<T: JsonSerialize> JsonSerialize for Option<T> {
    fn json_serialize(&self, output: &mut String) {
        match self {
            Some(value) => value.json_serialize(output),
            None => output.push_str("null"),
        }
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        match self {
            Some(value) => value.json_serialize_to(output),
            None => output.push_str("null"),
        }
    }
}
impl JsonSerialize for () {
    fn json_serialize(&self, output: &mut String) {
        output.push_str("null");
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        output.push_str("null")
    }
}
fn write_array<'a, T: JsonSerialize + 'a>(
    values: impl IntoIterator<Item = &'a T>,
    output: &mut String,
) {
    output.push('[');
    for (index, value) in values.into_iter().enumerate() {
        if index != 0 {
            output.push(',');
        }
        value.json_serialize(output);
    }
    output.push(']');
}

fn write_array_to<'a, T: JsonSerialize + 'a>(
    values: impl IntoIterator<Item = &'a T>,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    write_json_container(output, '[', ']', |output| {
        for (index, value) in values.into_iter().enumerate() {
            if index != 0 {
                output.push(',')?;
            }
            value.json_serialize_to(output)?;
        }
        Ok(())
    })
}

// Byte slices use numeric arrays. Fixed-size [u8; N] values retain their hex spelling.
impl<T: JsonSerialize> JsonSerialize for [T] {
    fn json_serialize(&self, output: &mut String) {
        write_array(self, output);
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_array_to(self, output)
    }
}

impl<T: JsonSerialize> JsonSerialize for Vec<T> {
    fn json_serialize(&self, output: &mut String) {
        self.as_slice().json_serialize(output);
    }
    fn json_serialize_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        self.as_slice().json_serialize_to(output)
    }
}

// Each family uses the same decimal representation for ordinary output,
// checked output and object keys. These casts only widen or preserve width.
macro_rules! integer_writers {
    ($wide:ty, $write:ident, $checked:ident, $visit:ident; $($ty:ty),+ $(,)?) => {$(
        impl FastJsonWrite for $ty {
            #[inline]
            fn __norito_fast_json_scalar(&self) -> Option<Scalar> {
                Scalar::number(native::Number::from(*self as $wide))
            }
            fn write_json(&self, output: &mut String) {
                super::$write(output, *self as $wide);
            }
            fn write_json_to(
                &self,
                output: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                $checked(*self as $wide, output)
            }
        }
        impl JsonObjectKey for $ty {
            fn visit_json_key_text<E>(
                &self,
                visitor: impl FnMut(&str) -> Result<(), E>,
            ) -> Result<(), E> {
                $visit(*self as $wide, visitor)
            }
        }
    )+};
}
integer_writers!(u128, write_u128_json, write_u128_to, visit_u128_text; u8, u16, u32, u64, u128, usize);
integer_writers!(i64, write_i64_json, write_i64_to, visit_i64_text; i8, i16, i32, i64, isize);

impl<T: JsonSerialize + Ord> FastJsonWrite for BTreeSet<T> {
    fn write_json(&self, output: &mut String) {
        write_array(self, output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_array_to(self, output)
    }
}

impl<T: JsonSerialize + Ord + core::hash::Hash> FastJsonWrite for HashSet<T> {
    fn write_json(&self, output: &mut String) {
        let mut values: Vec<&T> = self.iter().collect();
        values.sort();
        write_array(values, output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        // Visit in sorted order without allocating a temporary vector in either checked pass.
        write_json_container(output, '[', ']', |output| {
            let mut previous = None;
            for index in 0..self.len() {
                let value = self
                    .iter()
                    .filter(|&candidate| previous.is_none_or(|value| candidate > value))
                    .min()
                    .ok_or(BoundedJsonError::LengthMismatch)?;
                if index != 0 {
                    output.push(',')?;
                }
                value.json_serialize_to(output)?;
                previous = Some(value);
            }
            Ok(())
        })
    }
}

impl<K, V> FastJsonWrite for BTreeMap<K, V>
where
    K: JsonObjectKey + Ord,
    V: JsonSerialize,
{
    fn write_json(&self, output: &mut String) {
        output.push('{');
        for (index, (key, value)) in self.iter().enumerate() {
            if index != 0 {
                output.push(',');
            }
            write_json_object_key(key, output);
            output.push(':');
            value.json_serialize(output);
        }
        output.push('}');
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_json_container(output, '{', '}', |output| {
            for (index, (key, value)) in self.iter().enumerate() {
                if index != 0 {
                    output.push(',')?;
                }
                write_json_object_key_to(key, output)?;
                output.push(':')?;
                value.json_serialize_to(output)?;
            }
            Ok(())
        })
    }
}
impl FastJsonWrite for f64 {
    fn write_json(&self, output: &mut String) {
        write_json_unbounded(self, output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_f64_to(*self, output)
    }
}
impl<T: FastJsonWrite + ?Sized> FastJsonWrite for &T {
    #[inline]
    fn __norito_fast_json_scalar(&self) -> Option<Scalar> {
        (**self).__norito_fast_json_scalar()
    }
    fn write_json(&self, output: &mut String) {
        (**self).write_json(output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        (**self).write_json_to(output)
    }
}
impl<T: FastJsonWrite + ?Sized> FastJsonWrite for &mut T {
    #[inline]
    fn __norito_fast_json_scalar(&self) -> Option<Scalar> {
        (**self).__norito_fast_json_scalar()
    }
    fn write_json(&self, output: &mut String) {
        (**self).write_json(output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        (**self).write_json_to(output)
    }
}
impl FastJsonWrite for str {
    fn write_json(&self, output: &mut String) {
        super::write_json_string(self, output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_json_string_to(self, output)
    }
}
impl FastJsonWrite for String {
    fn write_json(&self, output: &mut String) {
        super::write_json_string(self, output);
    }
    fn write_json_to(&self, output: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_json_string_to(self, output)
    }
}
impl JsonObjectKey for str {
    fn visit_json_key_text<E>(
        &self,
        mut visitor: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        visitor(self)
    }
}
impl JsonObjectKey for String {
    fn visit_json_key_text<E>(&self, visitor: impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
        self.as_str().visit_json_key_text(visitor)
    }
}
impl<T: JsonObjectKey + ?Sized> JsonObjectKey for &T {
    fn visit_json_key_text<E>(&self, visitor: impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
        (**self).visit_json_key_text(visitor)
    }

    fn visit_json_key_text_checked(
        &self,
        visitor: impl FnMut(&str) -> Result<(), BoundedJsonError>,
    ) -> Result<(), BoundedJsonError> {
        (**self).visit_json_key_text_checked(visitor)
    }
}

pub(super) fn begin_value_container<S: JsonWriteSink + ?Sized>(
    output: &mut S,
    empty: bool,
) -> Result<(), BoundedJsonError> {
    if empty {
        output.begin_empty_container()
    } else {
        output.begin_container()
    }
}

/// Walk native values in wire order, retaining one iterator per open container.
/// Checked callers pass their remaining depth. Only an ordinary string writer
/// can outgrow the fixed stack when given a deeper, programmatically built tree.
fn write_value_to<S: JsonWriteSink + ?Sized>(
    value: &Value,
    output: &mut S,
    max_depth: usize,
) -> Result<(), BoundedJsonError> {
    enum Children<'a> {
        Array(core::slice::Iter<'a, Value>),
        Object(std::collections::btree_map::Iter<'a, String, Value>),
    }

    // Write a scalar immediately or return the children to visit next.
    #[inline]
    fn write_or_descend<'a>(
        value: &'a Value,
        output: &mut (impl JsonWriteSink + ?Sized),
        remaining: usize,
    ) -> Result<Option<Children<'a>>, BoundedJsonError> {
        if remaining == 0 {
            return Err(BoundedJsonError::Unsupported);
        }
        match value {
            Value::Null => output.push_str("null")?,
            Value::Bool(value) => output.push_str(if *value { "true" } else { "false" })?,
            Value::Number(number) => write_number_to(*number, output)?,
            Value::String(text) => write_json_string_to(text, output)?,
            Value::Array(items) => return Ok(Some(Children::Array(items.iter()))),
            Value::Object(items) => return Ok(Some(Children::Object(items.iter()))),
        }
        Ok(None)
    }

    let mut container = write_or_descend(value, output, max_depth)?;
    if container.is_none() {
        return Ok(());
    }
    let mut parents = [const { None }; MAX_JSON_VALUE_NESTING_DEPTH];
    let mut overflow = Vec::new();
    let mut open = 0;
    let result = (|| loop {
        let first = container.is_some();
        if let Some(children) = container.take() {
            let (delimiter, empty) = match &children {
                Children::Array(items) => ('[', items.len() == 0),
                Children::Object(items) => ('{', items.len() == 0),
            };
            begin_value_container(output, empty)?;
            if let Some(slot) = parents.get_mut(open) {
                *slot = Some(children);
            } else {
                overflow.push(children);
            }
            open += 1;
            output.push(delimiter)?;
        }

        let parent = if let Some(slot) = parents.get_mut(open - 1) {
            slot.as_mut()
        } else {
            overflow.last_mut()
        }
        .expect("every open container has a parent iterator");
        let (next, close) = match parent {
            Children::Array(items) => (items.next().map(|item| (None, item)), ']'),
            Children::Object(items) => (items.next().map(|(key, item)| (Some(key), item)), '}'),
        };
        if let Some((key, child)) = next {
            if !first {
                output.push(',')?;
            }
            if let Some(key) = key {
                write_json_string_to(key, output)?;
                output.push(':')?;
            }
            container = write_or_descend(child, output, max_depth - open)?;
        } else {
            output.push(close)?;
            output.end_container();
            if open > parents.len() {
                overflow.pop();
            }
            open -= 1;
            if open == 0 {
                return Ok(());
            }
        }
    })();
    // A refused opener, key, value or closer still owns its successful enters.
    for _ in 0..open {
        output.end_container();
    }
    result
}

#[cfg(test)]
fn assert_exact_write(
    capacity: usize,
    expected: &[u8],
    write: impl FnOnce(&mut CheckedJsonSink<'_>),
) {
    let mut storage = vec![MaybeUninit::new(0xff_u8); capacity];
    let mut exact = CheckedJsonSink::new(Destination::Exact(&mut storage));
    write(&mut exact);
    assert_eq!(exact.depth, 0);
    assert_eq!(exact.length, expected.len());
    // SAFETY: every slot was initialized to the sentinel before the writer ran.
    let bytes = unsafe { storage.assume_init_ref() };
    assert_eq!(&bytes[..expected.len()], expected);
    assert!(bytes[expected.len()..].iter().all(|&byte| byte == 0xff));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering},
    };

    type ByteWriter = fn(&[u8], &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>;

    #[test]
    fn byte_strings_preserve_each_refusal_prefix_and_custom_sink_call() {
        use super::super::{write_base64_json_to, write_upper_hex_json_string_to};

        struct RefuseAt {
            text: String,
            limit: usize,
            reserve: Option<usize>,
        }
        impl JsonWriteSink for RefuseAt {
            fn reserve(&mut self, additional: usize) -> Result<(), BoundedJsonError> {
                assert!(self.reserve.replace(additional).is_none());
                Ok(())
            }
            fn push(&mut self, c: char) -> Result<(), BoundedJsonError> {
                if self.text.len() == self.limit {
                    return Err(BoundedJsonError::AllocationFailed);
                }
                self.text.push(c);
                Ok(())
            }
            fn push_str(&mut self, _: &str) -> Result<(), BoundedJsonError> {
                panic!("custom sinks must receive individual digits")
            }
        }

        let writers: [(ByteWriter, &str, Option<usize>); 2] = [
            (
                write_upper_hex_json_string_to,
                r#""FBFF00FBFF00FBFF""#,
                Some(18),
            ),
            (write_base64_json_to, r#""+/8A+/8A+/8=""#, None),
        ];
        let bytes = [0xfb, 0xff, 0, 0xfb, 0xff, 0, 0xfb, 0xff];
        for (write, expected, reserve) in writers {
            for limit in 0..=expected.len() + 1 {
                let prefix = &expected[..limit.min(expected.len())];
                let result = |error| {
                    if limit < expected.len() {
                        Err(error)
                    } else {
                        Ok(())
                    }
                };
                let mut custom = RefuseAt {
                    text: String::new(),
                    limit,
                    reserve: None,
                };
                assert_eq!(
                    write(&bytes, &mut custom),
                    result(BoundedJsonError::AllocationFailed)
                );
                assert_eq!(custom.text, prefix);
                assert_eq!(custom.reserve, reserve);
                let mut counter = CheckedJsonSink::new(Destination::Count { limit });
                assert_eq!(
                    write(&bytes, &mut counter),
                    result(BoundedJsonError::BodyTooLarge)
                );
                assert_eq!(counter.length, prefix.len());
                assert_exact_write(limit, prefix.as_bytes(), |exact| {
                    assert_eq!(
                        write(&bytes, exact),
                        result(BoundedJsonError::LengthMismatch)
                    );
                });
            }
        }
    }

    #[test]
    fn bounded_byte_strings_admit_only_the_exact_destination() {
        use super::super::{write_base64_json_to, write_upper_hex_json_string_to};

        struct Encoded<'a> {
            bytes: &'a [u8],
            write: ByteWriter,
        }
        impl JsonSerialize for Encoded<'_> {
            fn json_serialize(&self, _: &mut String) {
                unreachable!("checked serialization only")
            }
            fn json_serialize_to(
                &self,
                out: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                (self.write)(self.bytes, out)
            }
        }

        for len in [0, 1, 2, 3, 4, 5, 32, 3309, 65536] {
            let bytes = vec![0xff; len];
            let padding = ["", "/w==", "//8="][len % 3];
            for (write, digits) in [
                (
                    write_upper_hex_json_string_to as ByteWriter,
                    "FF".repeat(len),
                ),
                (write_base64_json_to, "////".repeat(len / 3) + padding),
            ] {
                let value = Encoded {
                    bytes: &bytes,
                    write,
                };
                let expected = format!(r#""{digits}""#);
                DESTINATION_ALLOCATION_ATTEMPTS.with(|n| n.set(0));
                assert_eq!(
                    to_json_bounded_boxed(&value, expected.len() - 1),
                    Err(BoundedJsonError::BodyTooLarge)
                );
                DESTINATION_ALLOCATION_ATTEMPTS.with(|n| assert_eq!(n.get(), 0));
                assert_eq!(
                    &*to_json_bounded_boxed(&value, expected.len()).unwrap(),
                    expected.as_bytes()
                );
                DESTINATION_ALLOCATION_ATTEMPTS.with(|n| assert_eq!(n.get(), 1));
            }
        }
    }

    #[test]
    fn binary_strings_preserve_every_digit_and_refusal_prefix() {
        use crate::json::{write_base64_json_to, write_upper_hex_json_string_to};

        struct Digits(String, usize);
        impl JsonWriteSink for Digits {
            fn push(&mut self, ch: char) -> Result<(), BoundedJsonError> {
                if self.0.len() == self.1 {
                    return Err(BoundedJsonError::AllocationFailed);
                }
                self.0.push(ch);
                Ok(())
            }
            fn push_str(&mut self, _: &str) -> Result<(), BoundedJsonError> {
                panic!("custom sinks must see individual digits")
            }
        }

        fn check(
            expected: &str,
            write: impl Fn(&mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>,
        ) {
            let mut text = String::new();
            write(&mut UnboundedJsonSink::new(&mut text)).unwrap();
            assert_eq!(text, expected);
            for limit in 0..=expected.len() {
                let fits = limit == expected.len();
                let mut custom = Digits(String::new(), limit);
                assert_eq!(
                    write(&mut custom),
                    fits.then_some(()).ok_or(BoundedJsonError::AllocationFailed)
                );
                assert_eq!(custom.0, expected[..limit]);

                let mut count = CheckedJsonSink::new(Destination::Count { limit });
                assert_eq!(
                    write(&mut count),
                    fits.then_some(()).ok_or(BoundedJsonError::BodyTooLarge)
                );
                assert_eq!(count.length, limit);
                assert_exact_write(limit, &expected.as_bytes()[..limit], |exact| {
                    assert_eq!(
                        write(exact),
                        fits.then_some(()).ok_or(BoundedJsonError::LengthMismatch)
                    );
                });
            }
        }

        check("\"FF01\"", |out| {
            write_upper_hex_json_string_to(&[255, 1], out)
        });
        let bytes: Vec<u8> = (0..=255).collect();
        let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        check(&format!("\"{hex}\""), |out| {
            write_upper_hex_json_string_to(&bytes, out)
        });
        for tail in 0..=2 {
            let mut bytes = [0xfb, 0xff, 0xbf].repeat(65);
            bytes.extend_from_slice(&[0xff; 2][..tail]);
            let padding = ["", "/w==", "//8="][tail];
            let expected = format!("\"{}{padding}\"", "+/+/".repeat(65));
            check(&expected, |out| write_base64_json_to(&bytes, out));
        }
    }

    #[test]
    fn private_string_sinks_preserve_each_scalar_refusal_prefix() {
        // Keep an independent String destination with the default scalar escaping.
        struct ScalarReference {
            text: String,
            limit: usize,
        }
        impl JsonWriteSink for ScalarReference {
            fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
                self.push_str(value.encode_utf8(&mut [0; 4]))
            }
            fn push_str(&mut self, text: &str) -> Result<(), BoundedJsonError> {
                if self.text.len() + text.len() > self.limit {
                    return Err(BoundedJsonError::LengthMismatch);
                }
                self.text.push_str(text);
                Ok(())
            }
        }

        for value in ["abc🦀déf", "a\0雪\u{001f}", "x\\\t\n\u{000b}y", "\u{1f}a🦀"] {
            let mut wire = String::new();
            super::super::escape::write_content(value, &mut wire);
            for limit in 1..=wire.len() + 1 {
                let mut reference = ScalarReference {
                    text: "[".into(),
                    limit,
                };
                let expected = reference.write_string_content(value);
                let accepted = reference.text.len();
                // A serializer can catch the refusal and use the remaining space.
                let resumed = reference.push(']');

                let mut count = CheckedJsonSink::new(Destination::Count { limit });
                count.push('[').unwrap();
                assert_eq!(
                    count.write_string_content(value),
                    expected.clone().map_err(|_| BoundedJsonError::BodyTooLarge),
                    "{value:?} {limit}"
                );
                assert_eq!(count.length, accepted);
                assert_eq!(
                    count.push(']'),
                    resumed.clone().map_err(|_| BoundedJsonError::BodyTooLarge)
                );
                assert_eq!(count.length, reference.text.len());

                assert_exact_write(limit, reference.text.as_bytes(), |exact| {
                    exact.push('[').unwrap();
                    assert_eq!(
                        exact.write_string_content(value),
                        expected,
                        "{value:?} {limit}"
                    );
                    assert_eq!(exact.length, accepted);
                    assert_eq!(exact.push(']'), resumed);
                });
            }
        }
    }

    #[test]
    fn counter_rejects_overflow_without_advancing() {
        let mut counter = CheckedJsonSink::new(Destination::Count { limit: usize::MAX });
        counter.length = usize::MAX - 1;
        assert_eq!(counter.push('雪'), Err(BoundedJsonError::BodyTooLarge));
        counter.push('a').unwrap();
        assert_eq!(counter.length, usize::MAX);
        assert_eq!(counter.push_str("b"), Err(BoundedJsonError::BodyTooLarge));
        assert_eq!(counter.length, usize::MAX);

        counter.depth = usize::MAX;
        assert_eq!(
            counter.begin_container(),
            Err(BoundedJsonError::Unsupported)
        );
        assert_eq!(
            counter.begin_empty_container(),
            Err(BoundedJsonError::Unsupported)
        );
        assert_eq!(counter.depth, usize::MAX);
    }
    #[derive(crate::derive::JsonSerialize)]
    struct Payload {
        label: String,
        values: Vec<Option<u64>>,
        by_name: BTreeMap<String, u64>,
    }
    #[derive(crate::derive::JsonSerialize)]
    #[norito(tag = "kind", content = "payload", rename_all = "snake_case")]
    enum Choice {
        Named { note: String, enabled: bool },
    }
    fn fixture() -> Payload {
        Payload {
            label: "quote=\" slash=\\ newline=\n cent=¢".to_owned(),
            values: vec![Some(7), None, Some(u64::MAX)],
            by_name: BTreeMap::from([("alpha".to_owned(), 1), ("beta".to_owned(), 2)]),
        }
    }
    #[test]
    fn derived_compound_output_matches_the_unbounded_golden() {
        let payload = fixture();
        let ordinary = super::super::to_json(&payload).expect("ordinary JSON");
        let bounded = to_json_bounded(&payload, ordinary.len()).expect("exact cap");
        assert_eq!(bounded, ordinary);
        let boxed = to_json_bounded_boxed(&payload, ordinary.len()).expect("exact boxed cap");
        assert_eq!(&*boxed, ordinary.as_bytes());
        assert_eq!(
            bounded,
            r#"{"label":"quote=\" slash=\\ newline=\n cent=¢","values":[7,null,18446744073709551615],"by_name":{"alpha":1,"beta":2}}"#
        );
        let choice = Choice::Named {
            note: "ok".to_owned(),
            enabled: true,
        };
        let ordinary = super::super::to_json(&choice).expect("ordinary enum JSON");
        assert_eq!(
            to_json_bounded(&choice, ordinary.len()).expect("bounded enum JSON"),
            ordinary
        );
        assert_eq!(
            ordinary,
            r#"{"kind":"named","payload":{"note":"ok","enabled":true}}"#
        );
    }
    #[test]
    fn decimal_boundaries_match_for_ordinary_values_and_object_keys() {
        let powers = (0..=38).flat_map(|exponent| {
            let power = 10_u128.pow(exponent);
            [power - 1, power, power + 1]
        });
        for value in powers.chain([u128::MAX - 1, u128::MAX]) {
            let expected = value.to_string();
            let mut buffer = [0xff; U128_DECIMAL_DIGITS];
            assert_eq!(format_u128_decimal(value, &mut buffer), expected);
            let mut output = String::new();
            super::super::write_u128_json(&mut output, value);
            assert_eq!(output, expected);
            let mut calls = 0;
            visit_u128_text(value, |chunk| {
                calls += 1;
                assert_eq!(chunk, expected);
                Ok::<_, ()>(())
            })
            .unwrap();
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn checked_decimal_writes_preserve_chunk_boundaries() {
        #[derive(Debug, PartialEq)]
        enum Append {
            Char(char),
            Text(String),
        }
        #[derive(Default)]
        struct RecordingSink(Vec<Append>);
        impl JsonWriteSink for RecordingSink {
            fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
                self.0.push(Append::Char(value));
                Ok(())
            }
            fn push_str(&mut self, text: &str) -> Result<(), BoundedJsonError> {
                self.0.push(Append::Text(text.into()));
                Ok(())
            }
        }
        let mut sink = RecordingSink::default();
        write_u128_to(0, &mut sink).unwrap();
        write_u128_to(7, &mut sink).unwrap();
        write_u128_to(u128::MAX, &mut sink).unwrap();
        write_i64_to(i64::MIN, &mut sink).unwrap();
        assert_eq!(
            sink.0,
            [
                Append::Char('0'),
                Append::Text("7".into()),
                Append::Text(u128::MAX.to_string()),
                Append::Char('-'),
                Append::Text(i64::MIN.unsigned_abs().to_string()),
            ]
        );
    }

    #[test]
    fn u128_value_respects_the_exact_output_budget() {
        let value = Value::from(u128::MAX);
        let expected = u128::MAX.to_string();

        assert_eq!(
            to_json_bounded(&value, expected.len()).expect("exact u128 budget"),
            expected
        );
        assert_eq!(
            to_json_bounded(&value, expected.len() - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
    }
    #[test]
    fn checked_string_writer_matches_canonical_escaping() {
        let value = "\"\\\n\r\t\u{08}\u{0c}\u{1f}/¢";
        let ordinary = super::super::to_json(value).expect("ordinary escaped JSON");
        assert_eq!(ordinary, r#""\"\\\n\r\t\b\f\u001f/¢""#);
        assert_eq!(
            to_json_bounded(value, ordinary.len()).expect("bounded escaped JSON"),
            ordinary
        );
    }
    fn assert_json_bytes(value: &(impl JsonSerialize + ?Sized), expected: &str) {
        assert_eq!(super::super::to_json(value).unwrap(), expected);
        assert_eq!(to_json_bounded(value, expected.len()).unwrap(), expected);
        assert_eq!(
            to_json_bounded(value, expected.len() - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
    }

    #[test]
    fn slices_share_vector_json_and_keep_fixed_byte_arrays_hexadecimal() {
        let bytes = [0_u8, 1, 0xfe, 0xff];
        assert_json_bytes(&bytes, r#""0001FEFF""#);
        assert_json_bytes(&bytes[..], "[0,1,254,255]");
        assert_json_bytes(&bytes[..0], "[]");
        assert_json_bytes(&[bytes, bytes][..], r#"["0001FEFF","0001FEFF"]"#);
    }

    #[test]
    fn integer_widths_keep_their_native_kind_and_decimal_spelling() {
        use native::Number;

        fn check<T: JsonSerialize + JsonObjectKey + std::fmt::Display>(value: T) -> Number
        where
            Value: From<T>,
        {
            let text = value.to_string();
            assert_json_bytes(&value, &text);
            let mut key = String::new();
            value
                .visit_json_key_text_checked(|chunk| {
                    key.push_str(chunk);
                    Ok(())
                })
                .unwrap();
            assert_eq!(key, text);
            let native = Value::from(value);
            assert_json_bytes(&native, &text);
            let Value::Number(number) = native else {
                panic!("expected a native number")
            };
            number
        }

        for number in [
            check(u8::MAX),
            check(u16::MAX),
            check(u32::MAX),
            check(u64::MAX),
            check(usize::MAX),
        ] {
            assert!(matches!(number, Number::U64(_)));
        }
        for number in [
            check(i8::MIN),
            check(i16::MIN),
            check(i32::MIN),
            check(i64::MIN),
            check(isize::MIN),
        ] {
            assert!(matches!(number, Number::I64(_)));
        }
        assert!(matches!(check(0_u128), Number::U128(0)));
        assert!(matches!(check(u128::MAX), Number::U128(u128::MAX)));
    }

    #[test]
    fn native_numbers_preserve_decimal_and_exponent_spelling() {
        use native::Number;

        for (number, expected) in [
            (Number::I64(i64::MIN), "-9223372036854775808"),
            (Number::U64(u64::MAX), "18446744073709551615"),
            (
                Number::U128(u128::MAX),
                "340282366920938463463374607431768211455",
            ),
            (Number::F64(-0.0), "-0.0"),
            (Number::F64(1e-6), "1e-6"),
            (Number::F64(1.25e20), "1.25e+20"),
            (Number::F64(f64::INFINITY), "null"),
        ] {
            assert_json_bytes(&Value::Number(number), expected);
            let mut buf = [0; U128_DECIMAL_DIGITS];
            let value = Value::Number(number);
            assert_eq!(scalar_text(&value, &mut buf).unwrap(), expected);
            assert_eq!(
                scalar_text(&value, &mut buf[..expected.len() - 1]),
                Err(BoundedJsonError::BodyTooLarge)
            );
        }
        assert_json_bytes(&1.25e20_f64, "1.25e+20");
        assert_json_bytes(&f64::NAN, "null");
    }
    #[test]
    fn built_in_checked_writers_preserve_container_and_value_bytes() {
        let value = Value::Object(BTreeMap::from([
            (
                "array".to_owned(),
                Value::Array(vec![
                    Value::Null,
                    Value::Bool(true),
                    Value::String("a\tb".to_owned()),
                ]),
            ),
            (
                "number".to_owned(),
                Value::Number(native::Number::F64(1.25e20)),
            ),
        ]));
        assert_json_bytes(&value, r#"{"array":[null,true,"a\tb"],"number":1.25e+20}"#);
        assert_json_bytes(&HashSet::from([19_u64, 1, 7, 3]), "[1,3,7,19]");
        assert_json_bytes(&BTreeSet::from([19_u64, 1, 7, 3]), "[1,3,7,19]");
        assert_json_bytes(&HashSet::<u64>::new(), "[]");
        assert_json_bytes(&std::time::Duration::new(9, 17), r#"{"secs":9,"nanos":17}"#);
        assert_json_bytes(&Box::new(vec![Some(1_u64), None]), "[1,null]");
    }
    fn nested_array_value(containers: usize) -> Value {
        (0..containers).fold(Value::Null, |value, _| Value::Array(vec![value]))
    }
    fn nested_object_value(containers: usize) -> Value {
        (0..containers).fold(Value::Null, |value, _| {
            Value::Object(BTreeMap::from([("nested".to_owned(), value)]))
        })
    }
    fn nested_alternating_value(containers: usize) -> Value {
        (0..containers).fold(Value::Null, |value, index| {
            if index % 2 == 0 {
                Value::Array(vec![value])
            } else {
                Value::Object(BTreeMap::from([("nested".to_owned(), value)]))
            }
        })
    }
    fn nested_alternating_json(containers: usize) -> String {
        (0..containers).fold("null".to_owned(), |value, index| {
            if index % 2 == 0 {
                format!("[{value}]")
            } else {
                format!("{{\"nested\":{value}}}")
            }
        })
    }
    fn assert_programmatic_depth_boundary(builder: fn(usize) -> Value) {
        let accepted = builder(MAX_JSON_VALUE_NESTING_DEPTH - 1);
        let ordinary = super::super::to_json(&accepted).expect("ordinary depth-boundary JSON");
        assert_eq!(
            to_json_bounded(&accepted, ordinary.len()).expect("bounded depth-boundary JSON"),
            ordinary
        );
        let rejected = builder(MAX_JSON_VALUE_NESTING_DEPTH);
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&rejected, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        let rejected_bytes =
            super::super::to_json(&rejected).expect("ordinary over-depth JSON bytes");
        let mut output = vec![MaybeUninit::uninit(); rejected_bytes.len()];
        let mut exact = CheckedJsonSink::new(Destination::Exact(&mut output));
        assert_eq!(
            rejected.json_serialize_to(&mut exact),
            Err(BoundedJsonError::LengthMismatch)
        );
        assert_eq!(exact.depth, 0);
    }
    #[test]
    fn programmatic_array_depth_matches_the_parser_boundary() {
        assert_programmatic_depth_boundary(nested_array_value);
    }
    #[test]
    fn programmatic_object_depth_matches_the_parser_boundary() {
        assert_programmatic_depth_boundary(nested_object_value);
    }

    #[test]
    fn ordinary_values_resume_siblings_after_deep_nesting() {
        let depth = MAX_JSON_VALUE_NESTING_DEPTH * 2;
        let nested = nested_alternating_value(depth);
        let value = Value::Array(vec![nested, Value::Bool(false), Value::Array(vec![])]);
        let mut output = String::from("prefix:");
        value.write_json(&mut output);
        assert_eq!(
            output,
            format!("prefix:[{},false,[]]", nested_alternating_json(depth))
        );

        // Even a sink with no limit of its own must respect the checked entry point.
        output.clear();
        assert_eq!(
            value.write_json_to(&mut UnboundedJsonSink::new(&mut output)),
            Err(BoundedJsonError::Unsupported)
        );
        let prefix = r#"{"nested":["#.repeat((MAX_JSON_VALUE_NESTING_DEPTH - 1) / 2);
        assert_eq!(output, format!("[{prefix}"));
        super::super::drop_json_value_iteratively(value);
    }

    #[test]
    fn programmatic_value_writer_fits_a_128k_stack() {
        std::thread::Builder::new()
            .name("bounded-json-value-writer".to_owned())
            .stack_size(128 * 1024)
            .spawn(|| {
                let accepted_depth = MAX_JSON_VALUE_NESTING_DEPTH - 1;
                let accepted = nested_alternating_value(accepted_depth);
                let expected = nested_alternating_json(accepted_depth);
                assert_eq!(
                    to_json_bounded(&accepted, expected.len())
                        .expect("serialize the exact depth boundary"),
                    expected
                );
                super::super::drop_json_value_iteratively(accepted);

                let rejected = nested_alternating_value(MAX_JSON_VALUE_NESTING_DEPTH);
                assert_eq!(
                    to_json_bounded(&rejected, usize::MAX),
                    Err(BoundedJsonError::Unsupported)
                );
                super::super::drop_json_value_iteratively(rejected);
            })
            .expect("spawn constrained-stack JSON writer")
            .join()
            .expect("constrained-stack JSON writer");
    }
    #[test]
    fn unchecked_raw_value_fails_closed_before_destination_allocation() {
        let raw = super::super::RawValue::from_string(r#"{"ok":[1,true,null]}"#.to_owned());
        assert_eq!(
            super::super::to_json(&raw).expect("unbounded raw JSON serialization"),
            raw.get()
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&raw, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        let mut counter = CheckedJsonSink::new(Destination::Count { limit: usize::MAX });
        assert_eq!(
            raw.json_serialize_to(&mut counter),
            Err(BoundedJsonError::Unsupported)
        );
        assert_eq!(counter.length, 0);
        assert_exact_write(raw.get().len(), b"", |exact| {
            assert_eq!(
                raw.json_serialize_to(exact),
                Err(BoundedJsonError::Unsupported)
            );
        });
    }
    #[test]
    fn cap_rejection_happens_before_destination_allocation() {
        let payload = fixture();
        let exact = super::super::to_json(&payload)
            .expect("ordinary JSON")
            .len();
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&payload, exact - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
        assert_eq!(
            to_json_bounded_boxed(&payload, exact - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        let string = to_json_bounded(&payload, exact).expect("exact String cap");
        assert_eq!(string.len(), exact);
        assert_eq!(string.capacity(), exact);
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 1));
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        let boxed = to_json_bounded_boxed(&payload, exact).expect("exact boxed cap");
        assert_eq!(boxed.len(), exact);
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 1));
    }
    struct EmptyChecked;
    impl JsonSerialize for EmptyChecked {
        fn json_serialize(&self, _output: &mut String) {}
        fn json_serialize_to(
            &self,
            _output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            Ok(())
        }
    }
    #[test]
    fn boxed_destination_supports_an_exact_zero_length() {
        let output = to_json_bounded_boxed(&EmptyChecked, 0).expect("zero-byte destination");
        assert!(output.is_empty());
    }
    #[test]
    fn boxed_destination_allocation_failure_is_recoverable() {
        let payload = fixture();
        let exact = super::super::to_json(&payload)
            .expect("ordinary JSON")
            .len();
        let attempted = Cell::new(None);
        assert_eq!(
            to_json_bounded_boxed_with_allocator(&payload, exact, |length| {
                attempted.set(Some(length));
                Err(BoundedJsonError::AllocationFailed)
            }),
            Err(BoundedJsonError::AllocationFailed)
        );
        assert_eq!(attempted.get(), Some(exact));
    }
    #[test]
    fn second_pass_retains_actual_nested_admission_refusal() {
        struct Original(Cell<usize>);
        impl JsonSerialize for Original {
            fn json_serialize(&self, output: &mut String) {
                output.push('0');
            }
            fn json_serialize_to(
                &self,
                output: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                let pass = self.0.get();
                self.0.set(pass + 1);
                if pass == 1 {
                    crate::core::reserve_decode_allocation(1)
                        .map_err(BoundedJsonError::from_decode_resource)?;
                }
                output.push('0')
            }
        }
        let value = Original(Cell::new(0));
        let refused = crate::core::with_decode_limits_scope(
            crate::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 1, usize::MAX),
            || to_json_bounded(&value, 1),
        );
        assert_eq!(
            refused,
            Err(BoundedJsonError::DecodeResource(
                crate::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted: 2,
                    limit: 1
                },
            ))
        );
        assert_eq!(value.0.get(), 2, "actual second-pass allocation refused");
        value.0.set(0);
        assert_eq!(to_json_bounded(&value, 1).unwrap(), "0");
    }
    #[test]
    fn active_decode_budget_rejects_destination_before_reserve() {
        let payload = fixture();
        let exact = super::super::to_json(&payload)
            .expect("ordinary JSON")
            .len();
        let limits = crate::core::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            exact - 1,
            usize::MAX,
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            crate::core::with_decode_limits_scope(limits, || { to_json_bounded(&payload, exact) }),
            Err(BoundedJsonError::DecodeResource(
                crate::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(exact).unwrap(),
                    limit: u64::try_from(exact - 1).unwrap(),
                },
            ))
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
    }
    #[test]
    fn active_decode_budget_accounts_for_exact_boxed_destination() {
        let payload = fixture();
        let exact = super::super::to_json(&payload)
            .expect("ordinary JSON")
            .len();
        let too_small = crate::core::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            exact - 1,
            usize::MAX,
        );
        assert_eq!(
            crate::core::with_decode_limits_scope(too_small, || {
                to_json_bounded_boxed(&payload, exact)
            }),
            Err(BoundedJsonError::DecodeResource(
                crate::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted: u64::try_from(exact).unwrap(),
                    limit: u64::try_from(exact - 1).unwrap(),
                },
            ))
        );
        let exact_limit =
            crate::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, exact, usize::MAX);
        assert!(
            crate::core::with_decode_limits_scope(exact_limit, || {
                to_json_bounded_boxed(&payload, exact)
            })
            .is_ok()
        );
    }
    struct UnsupportedManual;
    impl JsonSerialize for UnsupportedManual {
        fn json_serialize(&self, output: &mut String) {
            output.push_str("null");
        }
    }
    #[test]
    fn string_only_serializer_fails_closed_before_allocation() {
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&UnsupportedManual, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        assert_eq!(
            super::super::to_json(&UnsupportedManual).expect("string-only serializer"),
            "null"
        );
    }
    struct Stateful {
        calls: Cell<usize>,
        first: &'static str,
        second: &'static str,
    }
    impl JsonSerialize for Stateful {
        fn json_serialize(&self, output: &mut String) {
            output.push_str(self.first);
        }
        fn json_serialize_to(
            &self,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            let call = self.calls.get();
            self.calls.set(call + 1);
            output.push_str(if call == 0 { self.first } else { self.second })
        }
    }
    #[test]
    fn stateful_second_pass_overrun_is_rejected_before_append() {
        static HOSTILE_SECOND_PASS: [u8; 1024 * 1024] = [b'0'; 1024 * 1024];
        // SAFETY: every byte in the static fixture is ASCII `0`.
        let hostile = unsafe { std::str::from_utf8_unchecked(&HOSTILE_SECOND_PASS) };
        let value = Stateful {
            calls: Cell::new(0),
            first: "0",
            second: hostile,
        };
        assert_eq!(
            to_json_bounded(&value, 1),
            Err(BoundedJsonError::LengthMismatch)
        );
        let boxed_value = Stateful {
            calls: Cell::new(0),
            first: "0",
            second: hostile,
        };
        assert_eq!(
            to_json_bounded_boxed(&boxed_value, 1),
            Err(BoundedJsonError::LengthMismatch)
        );
        assert_exact_write(1, b"", |sink| {
            assert_eq!(
                sink.push_str(hostile),
                Err(BoundedJsonError::LengthMismatch)
            );
        });
    }
    #[test]
    fn stateful_short_second_pass_is_rejected_by_final_check() {
        let value = Stateful {
            calls: Cell::new(0),
            first: "00",
            second: "0",
        };
        assert_eq!(
            to_json_bounded(&value, 2),
            Err(BoundedJsonError::LengthMismatch)
        );
        let boxed_value = Stateful {
            calls: Cell::new(0),
            first: "00",
            second: "0",
        };
        assert_eq!(
            to_json_bounded_boxed(&boxed_value, 2),
            Err(BoundedJsonError::LengthMismatch)
        );
    }
    struct ErrorsOnSecondPass {
        calls: Cell<usize>,
    }
    impl JsonSerialize for ErrorsOnSecondPass {
        fn json_serialize(&self, output: &mut String) {
            output.push_str("00");
        }
        fn json_serialize_to(
            &self,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            let call = self.calls.get();
            self.calls.set(call + 1);
            output.push('0')?;
            if call == 0 {
                output.push('0')
            } else {
                Err(BoundedJsonError::Unsupported)
            }
        }
    }
    #[test]
    fn second_pass_error_discards_the_partial_destination() {
        let value = ErrorsOnSecondPass {
            calls: Cell::new(0),
        };
        assert_eq!(
            to_json_bounded(&value, 2),
            Err(BoundedJsonError::LengthMismatch)
        );
        assert_eq!(value.calls.get(), 2);
        let boxed_value = ErrorsOnSecondPass {
            calls: Cell::new(0),
        };
        assert_eq!(
            to_json_bounded_boxed(&boxed_value, 2),
            Err(BoundedJsonError::LengthMismatch)
        );
        assert_eq!(boxed_value.calls.get(), 2);
    }
    static CUSTOM_BOUNDED_CALLS: AtomicUsize = AtomicUsize::new(0);
    mod custom {
        use super::*;
        pub fn serialize(value: &u64, output: &mut String) {
            output.push('"');
            output.push_str(&value.to_string());
            output.push('"');
        }
        pub fn serialize_bounded(
            value: &u64,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            CUSTOM_BOUNDED_CALLS.fetch_add(1, Ordering::Relaxed);
            output.push('"')?;
            write_u128_to(u128::from(*value), output)?;
            output.push('"')
        }
    }
    #[derive(crate::derive::JsonSerialize)]
    struct ExplicitCustom {
        #[norito(with = "custom", bounded_with = "custom::serialize_bounded")]
        value: u64,
    }
    #[derive(crate::derive::JsonSerialize)]
    struct UnsupportedCustom {
        #[norito(with = "custom")]
        value: u64,
    }
    #[derive(crate::derive::JsonSerialize)]
    struct ExtraFields {
        depth: u64,
        label: String,
    }
    fn write_flattened_extra(
        value: &ExtraFields,
        output: &mut dyn JsonWriteSink,
        first: &mut bool,
    ) -> Result<(), BoundedJsonError> {
        if !*first {
            output.push(',')?;
        } else {
            *first = false;
        }
        output.push_str("\"depth\":")?;
        value.depth.json_serialize_to(output)?;
        output.push_str(",\"label\":")?;
        value.label.json_serialize_to(output)
    }
    #[derive(crate::derive::JsonSerialize)]
    struct ExplicitFlatten {
        id: u64,
        #[norito(flatten, bounded_with = "write_flattened_extra")]
        extra: ExtraFields,
    }
    #[derive(crate::derive::JsonSerialize)]
    struct UnsupportedFlatten {
        id: u64,
        #[norito(flatten)]
        extra: ExtraFields,
    }
    #[test]
    fn custom_field_requires_an_explicit_bounded_seam() {
        CUSTOM_BOUNDED_CALLS.store(0, Ordering::Relaxed);
        let explicit = ExplicitCustom { value: 42 };
        assert_eq!(
            to_json_bounded(&explicit, 14).expect("explicit bounded seam"),
            r#"{"value":"42"}"#
        );
        assert_eq!(CUSTOM_BOUNDED_CALLS.load(Ordering::Relaxed), 2);
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&UnsupportedCustom { value: 42 }, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
    }
    #[test]
    fn flattened_field_requires_an_explicit_bounded_seam() {
        let explicit = ExplicitFlatten {
            id: 7,
            extra: ExtraFields {
                depth: 3,
                label: "ok".to_owned(),
            },
        };
        let ordinary = super::super::to_json(&explicit).expect("ordinary flattened JSON");
        assert_eq!(ordinary, r#"{"id":7,"depth":3,"label":"ok"}"#);
        assert_eq!(
            to_json_bounded(&explicit, ordinary.len()).expect("bounded flattened JSON"),
            ordinary
        );
        let unsupported = UnsupportedFlatten {
            id: 7,
            extra: ExtraFields {
                depth: 3,
                label: "ok".to_owned(),
            },
        };
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
        assert_eq!(
            to_json_bounded(&unsupported, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
        DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
    }
    #[test]
    fn error_messages_are_fixed() {
        assert_eq!(
            BoundedJsonError::Unsupported.to_string(),
            "bounded JSON serialization is unsupported"
        );
        assert_eq!(
            BoundedJsonError::BodyTooLarge.to_string(),
            "bounded JSON body exceeds its byte limit"
        );
        assert_eq!(
            BoundedJsonError::AllocationFailed.to_string(),
            "bounded JSON destination allocation failed"
        );
        assert_eq!(
            BoundedJsonError::LengthMismatch.to_string(),
            "bounded JSON serializer length changed between passes"
        );
    }
}

#[cfg(test)]
mod empty_terminal_tests {
    //! Empty terminal containers share the parser's original structural boundary.

    use super::*;

    #[test]
    fn subtree_length_agrees_with_the_boxed_writer_at_enclosing_depth() {
        let max_depth = MAX_JSON_VALUE_NESTING_DEPTH;
        for value in [
            Value::from("🦀\\\""),
            Value::Array(vec![]),
            Value::Object(BTreeMap::new()),
            Value::Array(vec![Value::Null]),
        ] {
            let len = to_json_bounded_boxed(&value, usize::MAX).unwrap().len();
            for depth in [0, 3, max_depth - 2, max_depth - 1, max_depth] {
                let wrapped = (0..depth).fold(value.clone(), |child, _| Value::Array(vec![child]));
                let measured = bounded_json_value_len_at_depth(&value, len, depth);
                let written = to_json_bounded_boxed(&wrapped, usize::MAX)
                    .map(|bytes| bytes.len() - 2 * depth);
                assert_eq!(measured, written);
                if measured.is_ok() {
                    assert_eq!(
                        bounded_json_value_len_at_depth(&value, len - 1, depth),
                        Err(BoundedJsonError::BodyTooLarge)
                    );
                }
            }
        }
        assert_eq!(
            bounded_json_value_len_at_depth(&Value::Null, usize::MAX, usize::MAX),
            Err(BoundedJsonError::Unsupported)
        );
    }

    fn nested_empty(containers: usize, object: bool, alternate: bool) -> (Value, String) {
        let (mut value, mut text) = if object {
            (Value::Object(BTreeMap::new()), String::from("{}"))
        } else {
            (Value::Array(Vec::new()), String::from("[]"))
        };
        for index in 1..containers {
            if object ^ (alternate && index % 2 == 1) {
                value = Value::Object(BTreeMap::from([(String::from("k"), value)]));
                text = format!("{{\"k\":{text}}}");
            } else {
                value = Value::Array(vec![value]);
                text = format!("[{text}]");
            }
        }
        (value, text)
    }

    #[test]
    fn empty_terminals_preserve_depth_33_in_every_checked_sink() {
        for (object, alternate) in [(false, false), (true, false), (false, true), (true, true)] {
            let (value, expected) = nested_empty(MAX_JSON_VALUE_NESTING_DEPTH, object, alternate);
            assert_eq!(super::super::parse_value(&expected).unwrap(), value);
            assert_eq!(to_json_bounded(&value, expected.len()).unwrap(), expected);
            assert_eq!(
                to_json_bounded_boxed(&value, expected.len())
                    .unwrap()
                    .as_ref(),
                expected.as_bytes()
            );
            assert_exact_write(expected.len(), expected.as_bytes(), |sink| {
                value.json_serialize_to(sink).unwrap();
            });
            DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
            assert_eq!(
                to_json_bounded(&value, expected.len() - 1),
                Err(BoundedJsonError::BodyTooLarge)
            );
            DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        }
    }

    #[test]
    fn forbidden_empty_terminal_and_populated_container_keep_original_refusals() {
        for object in [false, true] {
            let (value, _) = nested_empty(MAX_JSON_VALUE_NESTING_DEPTH + 1, object, false);
            DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| attempts.set(0));
            assert_eq!(
                to_json_bounded(&value, usize::MAX),
                Err(BoundedJsonError::Unsupported)
            );
            DESTINATION_ALLOCATION_ATTEMPTS.with(|attempts| assert_eq!(attempts.get(), 0));
        }
        let mut counter = CheckedJsonSink::new(Destination::Count { limit: usize::MAX });
        for _ in 1..MAX_JSON_VALUE_NESTING_DEPTH {
            counter.begin_container().unwrap();
        }
        assert_eq!(
            counter.begin_container(),
            Err(BoundedJsonError::Unsupported)
        );
        assert_eq!(counter.depth, MAX_JSON_VALUE_NESTING_DEPTH - 1);
        assert_exact_write(0, b"", |exact| {
            for _ in 1..MAX_JSON_VALUE_NESTING_DEPTH {
                exact.begin_container().unwrap();
            }
            assert_eq!(
                exact.begin_container(),
                Err(BoundedJsonError::LengthMismatch)
            );
            assert_eq!(exact.depth, MAX_JSON_VALUE_NESTING_DEPTH - 1);
            for _ in 1..MAX_JSON_VALUE_NESTING_DEPTH {
                exact.end_container();
            }
        });
    }

    #[test]
    fn terminal_writer_releases_only_its_own_entered_containers_on_refusal() {
        struct RecordingSink {
            depth: usize,
            entries: usize,
            exits: usize,
            remaining: usize,
        }
        impl JsonWriteSink for RecordingSink {
            fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
                let mut bytes = [0_u8; 4];
                self.push_str(value.encode_utf8(&mut bytes))
            }
            fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
                self.remaining = self
                    .remaining
                    .checked_sub(value.len())
                    .ok_or(BoundedJsonError::BodyTooLarge)?;
                Ok(())
            }
            fn begin_container(&mut self) -> Result<(), BoundedJsonError> {
                self.depth += 1;
                self.entries += 1;
                Ok(())
            }
            fn end_container(&mut self) {
                self.depth -= 1;
                self.exits += 1;
            }
        }
        let (value, text) = nested_empty(MAX_JSON_VALUE_NESTING_DEPTH, false, true);
        for remaining in 0..=text.len() {
            let mut sink = RecordingSink {
                depth: 3,
                entries: 0,
                exits: 0,
                remaining,
            };
            let result = value.json_serialize_to(&mut sink);
            if remaining == text.len() {
                result.unwrap();
            } else {
                assert_eq!(result, Err(BoundedJsonError::BodyTooLarge));
            }
            if remaining >= text.len() - 1 {
                assert_eq!(sink.entries, MAX_JSON_VALUE_NESTING_DEPTH);
            }
            assert_eq!(sink.exits, sink.entries);
            assert_eq!(
                sink.depth, 3,
                "the writer cannot release inherited sink levels"
            );
        }
    }
}
