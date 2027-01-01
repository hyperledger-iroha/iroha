//! Allocation-free lexical admission for untrusted JSON documents.
use super::MAX_JSON_VALUE_NESTING_DEPTH;
/// Resource ceilings enforced before an owned JSON decoder is entered.
///
/// These limits cover representation-independent lexical facts. A caller constructing an owned Rust
/// value must additionally translate the returned [`JsonPreflightProfile`] into a source-audited
/// allocation bound for that concrete type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonPreflightLimits {
    max_raw_bytes: usize,
    max_values: usize,
    max_encoded_string_bytes: usize,
    max_decoded_string_bytes: usize,
    max_total_decoded_string_bytes: usize,
    max_container_entries: usize,
    max_array_entries: usize,
    max_object_entries: usize,
    max_total_elements: usize,
    max_nesting_depth: usize,
}
impl JsonPreflightLimits {
    /// Construct complete lexical limits for one JSON document.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        max_raw_bytes: usize,
        max_values: usize,
        max_encoded_string_bytes: usize,
        max_decoded_string_bytes: usize,
        max_total_decoded_string_bytes: usize,
        max_container_entries: usize,
        max_array_entries: usize,
        max_object_entries: usize,
        max_total_elements: usize,
        max_nesting_depth: usize,
    ) -> Self {
        Self {
            max_raw_bytes,
            max_values,
            max_encoded_string_bytes,
            max_decoded_string_bytes,
            max_total_decoded_string_bytes,
            max_container_entries,
            max_array_entries,
            max_object_entries,
            max_total_elements,
            max_nesting_depth,
        }
    }
    /// Derive JSON lexical ceilings from a raw-body limit and Norito limits.
    ///
    /// JSON arrays and objects both act as sequences. Their combined entry count consumes the
    /// total-element budget, while every individual container consumes the per-sequence budget. One
    /// scalar or container root is allowed in addition to those elements.
    /// The root also requires no additional decode depth; the lexical depth includes it.
    #[must_use]
    pub fn from_decode_limits(max_raw_bytes: usize, limits: crate::core::DecodeLimits) -> Self {
        let elements = limits.max_total_elements();
        Self {
            max_raw_bytes,
            max_values: elements.saturating_add(1),
            max_encoded_string_bytes: max_raw_bytes,
            max_decoded_string_bytes: limits.max_field_bytes(),
            max_total_decoded_string_bytes: max_raw_bytes,
            max_container_entries: limits.max_sequence_elements(),
            max_array_entries: elements,
            max_object_entries: elements,
            max_total_elements: elements,
            max_nesting_depth: limits
                .max_nesting_depth()
                .saturating_add(1)
                .min(MAX_JSON_VALUE_NESTING_DEPTH),
        }
    }
    const fn lexical_unbounded() -> Self {
        Self {
            max_raw_bytes: usize::MAX,
            max_values: usize::MAX,
            max_encoded_string_bytes: usize::MAX,
            max_decoded_string_bytes: usize::MAX,
            max_total_decoded_string_bytes: usize::MAX,
            max_container_entries: usize::MAX,
            max_array_entries: usize::MAX,
            max_object_entries: usize::MAX,
            max_total_elements: usize::MAX,
            max_nesting_depth: MAX_JSON_VALUE_NESTING_DEPTH,
        }
    }
}
/// A resource measured by JSON lexical preflight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonPreflightResource {
    /// Raw input bytes.
    RawBytes,
    /// Total JSON values.
    Values,
    /// Source bytes in one quoted string token.
    EncodedStringBytes,
    /// Decoded UTF-8 bytes in one string.
    DecodedStringBytes,
    /// Aggregate decoded UTF-8 string bytes.
    TotalDecodedStringBytes,
    /// Entries in one array or object.
    ContainerEntries,
    /// Aggregate array entries.
    ArrayEntries,
    /// Aggregate object entries.
    ObjectEntries,
    /// Aggregate array and object entries.
    TotalElements,
    /// Nested JSON values.
    NestingDepth,
    /// A checked lexical counter.
    Arithmetic,
}
/// Stable syntax classes returned without copying hostile input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonPreflightSyntax {
    /// The byte slice is not valid UTF-8.
    InvalidUtf8,
    /// A value was expected but no token remained.
    UnexpectedEnd,
    /// The next byte cannot begin a JSON value.
    UnexpectedToken,
    /// Extra non-whitespace bytes follow the root value.
    TrailingCharacters,
    /// A comma is followed immediately by an array end delimiter.
    TrailingArrayComma,
    /// A comma is followed immediately by an object end delimiter.
    TrailingObjectComma,
    /// An object key is not followed by a colon.
    ExpectedColon,
    /// An array delimiter or separator is malformed.
    InvalidArray,
    /// An object key, delimiter, or separator is malformed.
    InvalidObject,
    /// A string is unterminated or contains a forbidden byte.
    InvalidString,
    /// A string escape is malformed.
    InvalidEscape,
    /// A Unicode escape or surrogate pair is malformed.
    InvalidUnicodeEscape,
    /// A low surrogate appeared without a preceding high surrogate.
    UnexpectedLowSurrogate,
    /// A number does not use JSON number grammar.
    InvalidNumber,
    /// A number's integer component contains a forbidden leading zero.
    LeadingZero,
    /// A boolean or null literal is malformed.
    InvalidLiteral,
}
impl JsonPreflightSyntax {
    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "invalid UTF-8",
            Self::UnexpectedEnd => "unexpected end of JSON",
            Self::UnexpectedToken => "unexpected JSON token",
            Self::TrailingCharacters => "trailing characters",
            Self::TrailingArrayComma => "trailing comma in array",
            Self::TrailingObjectComma => "trailing comma in object",
            Self::ExpectedColon => "expected ':'",
            Self::InvalidArray => "invalid JSON array",
            Self::InvalidObject => "invalid JSON object",
            Self::InvalidString => "invalid JSON string",
            Self::InvalidEscape => "invalid JSON string escape",
            Self::InvalidUnicodeEscape => "invalid JSON Unicode escape",
            Self::UnexpectedLowSurrogate => "unexpected low surrogate",
            Self::InvalidNumber => "invalid JSON number",
            Self::LeadingZero => super::Parser::LEADING_ZERO_MSG,
            Self::InvalidLiteral => "invalid JSON literal",
        }
    }
}
/// Failure from allocation-free JSON lexical preflight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonPreflightError {
    resource: Option<JsonPreflightResource>,
    syntax: Option<JsonPreflightSyntax>,
    offset: usize,
    attempted: usize,
    limit: usize,
}
impl JsonPreflightError {
    const fn syntax(offset: usize, syntax: JsonPreflightSyntax) -> Self {
        Self {
            resource: None,
            syntax: Some(syntax),
            offset,
            attempted: 0,
            limit: 0,
        }
    }
    const fn resource(
        resource: JsonPreflightResource,
        attempted: usize,
        limit: usize,
        offset: usize,
    ) -> Self {
        Self {
            resource: Some(resource),
            syntax: None,
            offset,
            attempted,
            limit,
        }
    }
    const fn arithmetic(offset: usize) -> Self {
        Self::resource(
            JsonPreflightResource::Arithmetic,
            usize::MAX,
            usize::MAX,
            offset,
        )
    }
    /// Resource exceeded by this error, if it is a limit failure.
    #[must_use]
    pub const fn resource_kind(self) -> Option<JsonPreflightResource> {
        self.resource
    }
    /// Syntax class, if the document is malformed.
    #[must_use]
    pub const fn syntax_kind(self) -> Option<JsonPreflightSyntax> {
        self.syntax
    }
    /// Byte offset at which the failure was detected.
    #[must_use]
    pub const fn offset(self) -> usize {
        self.offset
    }
    /// Attempted resource value for a limit failure.
    #[must_use]
    pub const fn attempted(self) -> usize {
        self.attempted
    }
    /// Configured resource ceiling for a limit failure.
    #[must_use]
    pub const fn limit(self) -> usize {
        self.limit
    }
}
impl core::fmt::Display for JsonPreflightError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(syntax) = self.syntax {
            return write!(formatter, "{} at byte {}", syntax.message(), self.offset);
        }
        write!(
            formatter,
            "JSON {:?} charge {} exceeds limit {} at byte {}",
            self.resource.expect("preflight error has one class"),
            self.attempted,
            self.limit,
            self.offset
        )
    }
}
impl std::error::Error for JsonPreflightError {}
/// Allocation-relevant lexical facts about one complete JSON document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JsonPreflightProfile {
    raw_bytes: usize,
    values: usize,
    arrays: usize,
    objects: usize,
    array_entries: usize,
    object_entries: usize,
    object_btree_node_upper_bound: usize,
    object_btree_allocation_bytes: usize,
    root_container_entries: usize,
    max_container_entries: usize,
    encoded_string_bytes: usize,
    decoded_string_bytes: usize,
    object_key_decoded_bytes: usize,
    max_encoded_string_bytes: usize,
    max_decoded_string_bytes: usize,
    string_capacity_bytes: usize,
    max_escaped_string_capacity_bytes: usize,
    max_nesting_depth: usize,
    value_span_bytes: usize,
}
impl JsonPreflightProfile {
    /// Raw input bytes.
    #[must_use]
    pub const fn raw_bytes(self) -> usize {
        self.raw_bytes
    }
    /// Number of JSON values, including the root and containers.
    #[must_use]
    pub const fn values(self) -> usize {
        self.values
    }
    /// Number of arrays.
    #[must_use]
    pub const fn arrays(self) -> usize {
        self.arrays
    }
    /// Number of objects.
    #[must_use]
    pub const fn objects(self) -> usize {
        self.objects
    }
    /// Aggregate number of array entries.
    #[must_use]
    pub const fn array_entries(self) -> usize {
        self.array_entries
    }
    /// Aggregate number of object entries.
    #[must_use]
    pub const fn object_entries(self) -> usize {
        self.object_entries
    }
    /// Exact sum of the parser's conservative B-tree node count for every object in this document.
    #[must_use]
    pub const fn object_btree_node_upper_bound(self) -> usize {
        self.object_btree_node_upper_bound
    }
    /// Sum of the native `Value` parser's conservative allocation charge for each object's nodes.
    ///
    /// Empty objects allocate no nodes. Objects through eleven lexical entries charge one leaf;
    /// larger objects retain the collection owner's full split and internal-node bound. Duplicate
    /// keys retain their original lexical-entry charge, just as the parser's admission does.
    #[must_use]
    pub const fn object_btree_allocation_bytes(self) -> usize {
        self.object_btree_allocation_bytes
    }
    /// Number of entries in the root array or object, or zero for a scalar.
    #[must_use]
    pub const fn root_container_entries(self) -> usize {
        self.root_container_entries
    }
    /// Largest entry count observed in one array or object.
    #[must_use]
    pub const fn max_container_entries(self) -> usize {
        self.max_container_entries
    }
    /// Aggregate source bytes in quoted string tokens, including quotes.
    #[must_use]
    pub const fn encoded_string_bytes(self) -> usize {
        self.encoded_string_bytes
    }
    /// Aggregate decoded UTF-8 bytes in strings and object keys.
    #[must_use]
    pub const fn decoded_string_bytes(self) -> usize {
        self.decoded_string_bytes
    }
    /// Aggregate decoded UTF-8 bytes used by object keys.
    #[must_use]
    pub const fn object_key_decoded_bytes(self) -> usize {
        self.object_key_decoded_bytes
    }
    /// Largest source length of one quoted string token.
    #[must_use]
    pub const fn max_encoded_string_bytes(self) -> usize {
        self.max_encoded_string_bytes
    }
    /// Largest decoded UTF-8 length of one string.
    #[must_use]
    pub const fn max_decoded_string_bytes(self) -> usize {
        self.max_decoded_string_bytes
    }
    /// Aggregate exact-reserve capacity requested for owned string results.
    #[must_use]
    pub const fn string_capacity_bytes(self) -> usize {
        self.string_capacity_bytes
    }
    /// Largest exact-reserve capacity requested for one escaped string.
    #[must_use]
    pub const fn max_escaped_string_capacity_bytes(self) -> usize {
        self.max_escaped_string_capacity_bytes
    }
    /// Deepest JSON value, counting the root as one.
    #[must_use]
    pub const fn max_nesting_depth(self) -> usize {
        self.max_nesting_depth
    }
    /// Sum of the source spans of every JSON value.
    ///
    /// This bounds codecs that copy an encoded subtree once at every typed
    /// value boundary. A zero-copy decoder does not need to charge it.
    #[must_use]
    pub const fn value_span_bytes(self) -> usize {
        self.value_span_bytes
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    Array,
    Object,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    kind: Container,
    // Counts are consumed in opening order but become known in closing order.
    count_slot: u8,
    value_start: usize,
    entries: usize,
}

impl Frame {
    const EMPTY: Self = Self {
        kind: Container::Array,
        count_slot: 0,
        value_start: 0,
        entries: 0,
    };
}

// Cover every level of a deeply nested value without input-sized scratch.
// u8::MAX marks all containers beyond the window and fits in Frame's padding.
pub(super) const COUNT_SLOTS: usize = 64;
const _: () =
    assert!(COUNT_SLOTS >= MAX_JSON_VALUE_NESTING_DEPTH && COUNT_SLOTS <= u8::MAX as usize);

// Scanning a shorter container again costs less than 64 bytes for each of the
// window's counts, about as much as a separate scan of every child it holds.
const RECORDED_SPAN_BYTES: usize = COUNT_SLOTS * 64;

/// The entry count of a container that an enclosing scan has already covered.
#[derive(Clone, Copy)]
pub(super) struct CountedContainer {
    pub(super) start: usize,
    pub(super) entries: usize,
    span: usize,
}

impl CountedContainer {
    pub(super) const NONE: Self = Self {
        start: 0,
        entries: 0,
        span: 0,
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    Document,
    ValuePrefix,
    // The typed visitor owns the trailing-comma diagnostic after preflight.
    ContainerPrefix,
}

#[derive(Clone, Copy, Debug)]
struct StringProfile {
    encoded_bytes: usize,
    decoded_bytes: usize,
    escaped: bool,
}

/// JSON admits exactly these four ASCII whitespace bytes.
pub(super) fn is_json_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
}

pub(super) fn skip_json_whitespace(bytes: &[u8], mut offset: usize) -> usize {
    while bytes.get(offset).copied().is_some_and(is_json_whitespace) {
        offset += 1;
    }
    offset
}

/// Count bytes copied verbatim when reading or writing a JSON string.
pub(super) fn plain_string_prefix(bytes: &[u8]) -> usize {
    // Skip only complete, plain blocks. Find the first special byte and
    // handle short tails with the same portable scan on every platform.
    let mut rest = bytes;
    #[cfg(all(
        feature = "simd-accel",
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    {
        use core::arch::aarch64::*;
        while let Some((block, tail)) = rest.split_first_chunk::<16>() {
            // SAFETY: NEON is enabled and the load stays within the 16-byte block.
            let special = unsafe {
                let word = vld1q_u8(block.as_ptr());
                let folded = veorq_u8(word, vdupq_n_u8(2));
                vmaxvq_u8(vorrq_u8(
                    vcleq_u8(folded, vdupq_n_u8(32)),
                    vceqq_u8(word, vdupq_n_u8(b'\\')),
                ))
            };
            if special != 0 {
                break;
            }
            rest = tail;
        }
    }
    #[cfg(all(
        target_arch = "x86_64",
        any(feature = "simd-accel", target_feature = "avx2")
    ))]
    if rest.len() >= 32 && std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 was detected or enabled at compile time.
        rest = unsafe { skip_plain_avx2(rest) };
    }

    const ONES: u64 = u64::from_le_bytes([1; 8]);
    const HIGH_BITS: u64 = u64::from_le_bytes([0x80; 8]);
    while let Some((chunk, tail)) = rest.split_first_chunk::<8>() {
        let word = u64::from_le_bytes(*chunk);
        // XOR with 2 permutes the controls within 0..32 and maps a quote to
        // 32. One comparison against 33 thus recognizes both classes.
        let controls_or_quote =
            (word ^ u64::from_le_bytes([2; 8])).wrapping_sub(u64::from_le_bytes([33; 8]));
        let slash = (word ^ u64::from_le_bytes([b'\\'; 8])).wrapping_sub(ONES);
        // Both XOR masks preserve the ASCII high bit. A subtraction borrow
        // can mark a later lane, so use only the first match in byte order.
        let special = (controls_or_quote | slash) & !word & HIGH_BITS;
        if special != 0 {
            return bytes.len() - rest.len() + special.trailing_zeros() as usize / 8;
        }
        rest = tail;
    }
    bytes.len() - rest.len()
        + rest
            .iter()
            .position(|&byte| matches!(byte, b'"' | b'\\' | 0..=0x1f))
            .unwrap_or(rest.len())
}

#[cfg(all(
    target_arch = "x86_64",
    any(feature = "simd-accel", target_feature = "avx2")
))]
#[target_feature(enable = "avx2")]
unsafe fn skip_plain_avx2(mut rest: &[u8]) -> &[u8] {
    use core::arch::x86_64::*;
    let threshold = _mm256_set1_epi8(32);
    while let Some((block, tail)) = rest.split_first_chunk::<32>() {
        // SAFETY: the unaligned load stays within the 32-byte block.
        let word = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
        let folded = _mm256_xor_si256(word, _mm256_set1_epi8(2));
        let low = _mm256_cmpeq_epi8(_mm256_max_epu8(folded, threshold), threshold);
        let slash = _mm256_cmpeq_epi8(word, _mm256_set1_epi8(b'\\' as i8));
        if _mm256_movemask_epi8(_mm256_or_si256(low, slash)) != 0 {
            break;
        }
        rest = tail;
    }
    rest
}

struct Scanner<'a> {
    bytes: &'a [u8],
    offset: usize,
    root_depth: usize,
    limits: JsonPreflightLimits,
    profile: JsonPreflightProfile,
    frames: [Frame; MAX_JSON_VALUE_NESTING_DEPTH],
    frame_len: usize,
}
impl<'a> Scanner<'a> {
    fn new(bytes: &'a [u8], offset: usize, root_depth: usize, limits: JsonPreflightLimits) -> Self {
        Self {
            bytes,
            offset,
            root_depth,
            limits,
            profile: JsonPreflightProfile::default(),
            frames: [Frame::EMPTY; MAX_JSON_VALUE_NESTING_DEPTH],
            frame_len: 0,
        }
    }
    fn error(&self, syntax: JsonPreflightSyntax) -> JsonPreflightError {
        JsonPreflightError::syntax(self.offset.min(self.bytes.len()), syntax)
    }
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }
    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.offset += 1;
        Some(byte)
    }
    fn skip_whitespace(&mut self) {
        self.offset = skip_json_whitespace(self.bytes, self.offset);
    }
    fn expect(&mut self, byte: u8, syntax: JsonPreflightSyntax) -> Result<(), JsonPreflightError> {
        if self.bump() != Some(byte) {
            return Err(self.error(syntax));
        }
        Ok(())
    }
    fn checked_add(&self, lhs: usize, rhs: usize) -> Result<usize, JsonPreflightError> {
        lhs.checked_add(rhs)
            .ok_or_else(|| JsonPreflightError::arithmetic(self.offset))
    }
    fn enforce(
        &self,
        resource: JsonPreflightResource,
        attempted: usize,
        limit: usize,
    ) -> Result<(), JsonPreflightError> {
        if attempted > limit {
            return Err(JsonPreflightError::resource(
                resource,
                attempted,
                limit,
                self.offset,
            ));
        }
        Ok(())
    }
    fn start_value(&mut self) -> Result<(), JsonPreflightError> {
        let depth = self
            .root_depth
            .checked_add(self.frame_len)
            .ok_or_else(|| JsonPreflightError::arithmetic(self.offset))?;
        self.enforce(
            JsonPreflightResource::NestingDepth,
            depth,
            self.limits
                .max_nesting_depth
                .min(MAX_JSON_VALUE_NESTING_DEPTH),
        )?;
        self.profile.max_nesting_depth = self.profile.max_nesting_depth.max(depth);
        let values = self.checked_add(self.profile.values, 1)?;
        self.enforce(
            JsonPreflightResource::Values,
            values,
            self.limits.max_values,
        )?;
        self.profile.values = values;
        let value_start = self.offset;
        match self.peek() {
            Some(open @ (b'{' | b'[')) => {
                self.offset += 1;
                let ordinal = self.profile.arrays + self.profile.objects;
                let kind = if open == b'{' {
                    self.profile.objects = self.checked_add(self.profile.objects, 1)?;
                    Container::Object
                } else {
                    self.profile.arrays = self.checked_add(self.profile.arrays, 1)?;
                    Container::Array
                };
                return self.push_frame(Frame {
                    kind,
                    count_slot: u8::try_from(ordinal).unwrap_or(u8::MAX),
                    value_start,
                    entries: 0,
                });
            }
            Some(b'"') => {
                let string = self.parse_string()?;
                self.record_string(string, false)?;
            }
            Some(b't') => self.parse_literal(b"true")?,
            Some(b'f') => self.parse_literal(b"false")?,
            Some(b'n') => self.parse_literal(b"null")?,
            Some(b'-' | b'0'..=b'9') => self.parse_number()?,
            Some(_) => return Err(self.error(JsonPreflightSyntax::UnexpectedToken)),
            None => return Err(self.error(JsonPreflightSyntax::UnexpectedEnd)),
        }
        self.complete_value(value_start)
    }
    fn push_frame(&mut self, frame: Frame) -> Result<(), JsonPreflightError> {
        if self.frame_len >= self.frames.len() {
            return Err(JsonPreflightError::resource(
                JsonPreflightResource::NestingDepth,
                self.root_depth.saturating_add(self.frame_len),
                self.limits.max_nesting_depth,
                self.offset,
            ));
        }
        self.frames[self.frame_len] = frame;
        self.frame_len += 1;
        Ok(())
    }
    fn complete_value(&mut self, value_start: usize) -> Result<(), JsonPreflightError> {
        let span = self
            .offset
            .checked_sub(value_start)
            .ok_or_else(|| JsonPreflightError::arithmetic(self.offset))?;
        self.profile.value_span_bytes = self.checked_add(self.profile.value_span_bytes, span)?;
        Ok(())
    }
    fn close_container(
        &mut self,
        counts: &mut [usize],
        largest: &mut [CountedContainer],
    ) -> Result<(), JsonPreflightError> {
        let frame = self.frames[self.frame_len - 1];
        self.frame_len -= 1;
        if let Some(slot) = counts.get_mut(usize::from(frame.count_slot)) {
            *slot = frame.entries;
        }
        // A record from before this scan's root is behind the decoder's cursor.
        let span = self.offset - frame.value_start;
        if span >= RECORDED_SPAN_BYTES
            && let Some(slot) = largest.get_mut(self.frame_len)
            && (slot.start < self.frames[0].value_start || slot.span < span)
        {
            *slot = CountedContainer {
                start: frame.value_start,
                entries: frame.entries,
                span,
            };
        }
        self.profile.max_container_entries = self.profile.max_container_entries.max(frame.entries);
        if frame.kind == Container::Object {
            let nodes = crate::core::owned_btree_node_count_upper_bound(frame.entries)
                .map_err(|_| JsonPreflightError::arithmetic(self.offset))?;
            self.profile.object_btree_node_upper_bound =
                self.checked_add(self.profile.object_btree_node_upper_bound, nodes)?;
            let bytes =
                crate::core::owned_btree_allocation_bytes::<String, super::Value>(frame.entries)
                    .map_err(|_| JsonPreflightError::arithmetic(self.offset))?;
            self.profile.object_btree_allocation_bytes =
                self.checked_add(self.profile.object_btree_allocation_bytes, bytes)?;
        }
        if self.frame_len == 0 {
            self.profile.root_container_entries = frame.entries;
        }
        self.complete_value(frame.value_start)
    }
    fn add_entry(&mut self) -> Result<(), JsonPreflightError> {
        let index = self.frame_len - 1;
        let entries = self.checked_add(self.frames[index].entries, 1)?;
        self.enforce(
            JsonPreflightResource::ContainerEntries,
            entries,
            self.limits.max_container_entries,
        )?;
        self.frames[index].entries = entries;
        if self.frames[index].kind == Container::Array {
            let total = self.checked_add(self.profile.array_entries, 1)?;
            self.enforce(
                JsonPreflightResource::ArrayEntries,
                total,
                self.limits.max_array_entries,
            )?;
            self.profile.array_entries = total;
        } else {
            let total = self.checked_add(self.profile.object_entries, 1)?;
            self.enforce(
                JsonPreflightResource::ObjectEntries,
                total,
                self.limits.max_object_entries,
            )?;
            self.profile.object_entries = total;
        }
        let combined = self.checked_add(self.profile.array_entries, self.profile.object_entries)?;
        self.enforce(
            JsonPreflightResource::TotalElements,
            combined,
            self.limits.max_total_elements,
        )
    }
    fn parse_literal(&mut self, literal: &[u8]) -> Result<(), JsonPreflightError> {
        let end = self.checked_add(self.offset, literal.len())?;
        if self.bytes.get(self.offset..end) != Some(literal) {
            return Err(self.error(JsonPreflightSyntax::InvalidLiteral));
        }
        self.offset = end;
        Ok(())
    }
    fn parse_number(&mut self) -> Result<(), JsonPreflightError> {
        use super::number::{self, ScanMode, Syntax};

        let (end, _) =
            number::scan(self.bytes, self.offset, ScanMode::Value).map_err(|(offset, issue)| {
                let syntax = match issue {
                    Syntax::LeadingZero => JsonPreflightSyntax::LeadingZero,
                    Syntax::Integer | Syntax::Fraction | Syntax::Exponent => {
                        JsonPreflightSyntax::InvalidNumber
                    }
                };
                JsonPreflightError::syntax(offset, syntax)
            })?;
        self.offset = end;
        Ok(())
    }
    fn parse_string(&mut self) -> Result<StringProfile, JsonPreflightError> {
        let token_start = self.offset;
        self.expect(b'"', JsonPreflightSyntax::InvalidString)?;
        let mut decoded_bytes = 0usize;
        let mut escaped = false;
        loop {
            // A plain byte costs one decoded byte. Probe at most through the
            // first refusal so its offset and charge match scalar decoding.
            let limit = self.limits.max_decoded_string_bytes;
            let remaining = &self.bytes[self.offset..];
            let probe_len = remaining
                .len()
                .min((limit - decoded_bytes).saturating_add(1));
            let plain = plain_string_prefix(&remaining[..probe_len]);
            self.offset += plain;
            decoded_bytes += plain;
            self.enforce(
                JsonPreflightResource::DecodedStringBytes,
                decoded_bytes,
                limit,
            )?;

            let byte = self
                .bump()
                .ok_or_else(|| self.error(JsonPreflightSyntax::InvalidString))?;
            let added = match byte {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    match self
                        .bump()
                        .ok_or_else(|| self.error(JsonPreflightSyntax::InvalidEscape))?
                    {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => 1,
                        b'u' => self.parse_unicode_escape()?,
                        _ => return Err(self.error(JsonPreflightSyntax::InvalidEscape)),
                    }
                }
                _ => return Err(self.error(JsonPreflightSyntax::InvalidString)),
            };
            decoded_bytes = self.checked_add(decoded_bytes, added)?;
            self.enforce(
                JsonPreflightResource::DecodedStringBytes,
                decoded_bytes,
                self.limits.max_decoded_string_bytes,
            )?;
        }
        let encoded_bytes = self
            .offset
            .checked_sub(token_start)
            .ok_or_else(|| JsonPreflightError::arithmetic(self.offset))?;
        self.enforce(
            JsonPreflightResource::EncodedStringBytes,
            encoded_bytes,
            self.limits.max_encoded_string_bytes,
        )?;
        Ok(StringProfile {
            encoded_bytes,
            decoded_bytes,
            escaped,
        })
    }
    fn record_string(
        &mut self,
        string: StringProfile,
        object_key: bool,
    ) -> Result<(), JsonPreflightError> {
        self.profile.encoded_string_bytes =
            self.checked_add(self.profile.encoded_string_bytes, string.encoded_bytes)?;
        let decoded = self.checked_add(self.profile.decoded_string_bytes, string.decoded_bytes)?;
        self.enforce(
            JsonPreflightResource::TotalDecodedStringBytes,
            decoded,
            self.limits.max_total_decoded_string_bytes,
        )?;
        self.profile.decoded_string_bytes = decoded;
        if object_key {
            self.profile.object_key_decoded_bytes =
                self.checked_add(self.profile.object_key_decoded_bytes, string.decoded_bytes)?;
        }
        self.profile.max_encoded_string_bytes = self
            .profile
            .max_encoded_string_bytes
            .max(string.encoded_bytes);
        self.profile.max_decoded_string_bytes = self
            .profile
            .max_decoded_string_bytes
            .max(string.decoded_bytes);
        // Each string destination reserves its exact decoded length.
        self.profile.string_capacity_bytes = decoded;
        if string.escaped {
            self.profile.max_escaped_string_capacity_bytes = self
                .profile
                .max_escaped_string_capacity_bytes
                .max(string.decoded_bytes);
        }
        Ok(())
    }
    fn parse_unicode_escape(&mut self) -> Result<usize, JsonPreflightError> {
        let high = self.parse_hex_quad()?;
        if (0xd800..=0xdbff).contains(&high) {
            self.expect(b'\\', JsonPreflightSyntax::InvalidUnicodeEscape)?;
            self.expect(b'u', JsonPreflightSyntax::InvalidUnicodeEscape)?;
            let low = self.parse_hex_quad()?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return Err(self.error(JsonPreflightSyntax::InvalidUnicodeEscape));
            }
            return Ok(4);
        }
        if (0xdc00..=0xdfff).contains(&high) {
            return Err(JsonPreflightError::syntax(
                self.offset.saturating_sub(1),
                JsonPreflightSyntax::UnexpectedLowSurrogate,
            ));
        }
        char::from_u32(high)
            .map(char::len_utf8)
            .ok_or_else(|| self.error(JsonPreflightSyntax::InvalidUnicodeEscape))
    }
    fn parse_hex_quad(&mut self) -> Result<u32, JsonPreflightError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = self
                .bump()
                .ok_or_else(|| self.error(JsonPreflightSyntax::InvalidUnicodeEscape))?;
            let nibble = super::hex_digit(digit)
                .ok_or_else(|| self.error(JsonPreflightSyntax::InvalidUnicodeEscape))?;
            value = (value << 4) | u32::from(nibble);
        }
        Ok(value)
    }
    fn run(
        mut self,
        mode: ScanMode,
        counts: &mut [usize],
        largest: &mut [CountedContainer],
    ) -> Result<(JsonPreflightProfile, usize), JsonPreflightError> {
        self.skip_whitespace();
        self.start_value()?;
        // The top frame is always between entries. Starting a nested value
        // suspends its parent until the child frame closes.
        while self.frame_len != 0 {
            self.skip_whitespace();
            let frame = self.frames[self.frame_len - 1];
            let (end, invalid, trailing) = match frame.kind {
                Container::Array => (
                    b']',
                    JsonPreflightSyntax::InvalidArray,
                    JsonPreflightSyntax::TrailingArrayComma,
                ),
                Container::Object => (
                    b'}',
                    JsonPreflightSyntax::InvalidObject,
                    JsonPreflightSyntax::TrailingObjectComma,
                ),
            };
            if frame.entries != 0 && self.peek() != Some(end) {
                self.expect(b',', invalid)?;
                self.skip_whitespace();
                if mode != ScanMode::ContainerPrefix && self.peek() == Some(end) {
                    return Err(self.error(trailing));
                }
            }
            if self.peek() == Some(end) {
                self.offset += 1;
                self.close_container(counts, largest)?;
                continue;
            }

            self.add_entry()?;
            if frame.kind == Container::Object {
                let key = self.parse_string()?;
                self.record_string(key, true)?;
                self.skip_whitespace();
                if self.peek() != Some(b':') {
                    return Err(self.error(JsonPreflightSyntax::ExpectedColon));
                }
                self.offset += 1;
                self.skip_whitespace();
            }
            self.start_value()?;
        }
        if mode == ScanMode::Document {
            self.skip_whitespace();
            if self.offset != self.bytes.len() {
                return Err(self.error(JsonPreflightSyntax::TrailingCharacters));
            }
        }
        Ok((self.profile, self.offset))
    }
}
/// Validate and profile one complete JSON document without heap allocation.
///
/// Duplicate object names are left to the typed decoder. Retaining them here would require an
/// input-sized key set and is not necessary for lexical or allocation admission.
pub fn preflight_slice(
    bytes: &[u8],
    limits: JsonPreflightLimits,
) -> Result<JsonPreflightProfile, JsonPreflightError> {
    if bytes.len() > limits.max_raw_bytes {
        return Err(JsonPreflightError::resource(
            JsonPreflightResource::RawBytes,
            bytes.len(),
            limits.max_raw_bytes,
            0,
        ));
    }
    if let Err(error) = core::str::from_utf8(bytes) {
        return Err(JsonPreflightError::syntax(
            error.valid_up_to(),
            JsonPreflightSyntax::InvalidUtf8,
        ));
    }
    let (mut profile, _) =
        Scanner::new(bytes, 0, 1, limits).run(ScanMode::Document, &mut [], &mut [])?;
    profile.raw_bytes = bytes.len();
    Ok(profile)
}
fn profile_prefix(
    input: &str,
    start: usize,
    root_depth: usize,
    mode: ScanMode,
    counts: &mut [usize],
    largest: &mut [CountedContainer],
) -> Result<(JsonPreflightProfile, usize), JsonPreflightError> {
    if root_depth == 0 || start > input.len() || !input.is_char_boundary(start) {
        return Err(JsonPreflightError::syntax(
            start.min(input.len()),
            JsonPreflightSyntax::UnexpectedToken,
        ));
    }
    let scanned = Scanner::new(
        input.as_bytes(),
        start,
        root_depth,
        JsonPreflightLimits::lexical_unbounded(),
    )
    .run(mode, counts, largest);
    #[cfg(test)]
    PREFIX_BYTES_SCANNED.with(|total| {
        let end = scanned.map_or_else(JsonPreflightError::offset, |(_, end)| end);
        total.set(total.get() + end.saturating_sub(start));
    });
    scanned
}
#[cfg(test)]
thread_local! {
    /// Source bytes this thread's prefix scans have visited, counting repeats.
    pub(super) static PREFIX_BYTES_SCANNED: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
}
/// Profile the next value and find its end.
///
/// `counts` receives the entry count of each container in opening order.
/// `largest[n]` receives the longest container `n` levels below the value, if
/// it is long enough to be worth recording. Either slice can be empty. Records
/// kept from earlier scans must start before this value.
pub(super) fn value_profile_at_depth(
    input: &str,
    start: usize,
    root_depth: usize,
    counts: &mut [usize],
    largest: &mut [CountedContainer],
) -> Result<(JsonPreflightProfile, usize), JsonPreflightError> {
    profile_prefix(
        input,
        start,
        root_depth,
        ScanMode::ValuePrefix,
        counts,
        largest,
    )
}
pub(super) fn container_profile_at_depth(
    input: &str,
    start: usize,
    root_depth: usize,
) -> Result<(JsonPreflightProfile, usize), JsonPreflightError> {
    profile_prefix(
        input,
        start,
        root_depth,
        ScanMode::ContainerPrefix,
        &mut [],
        &mut [],
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug, PartialEq, Eq, crate::derive::JsonDeserialize)]
    struct TaggedContent {
        value: String,
    }
    #[derive(Debug, PartialEq, Eq, crate::derive::JsonDeserialize)]
    #[norito(tag = "kind", content = "content")]
    enum TaggedFixture {
        Item(TaggedContent),
    }
    fn generous() -> JsonPreflightLimits {
        JsonPreflightLimits::new(
            1 << 20,
            1 << 16,
            1 << 20,
            1 << 20,
            1 << 20,
            1 << 16,
            1 << 16,
            1 << 16,
            1 << 16,
            MAX_JSON_VALUE_NESTING_DEPTH,
        )
    }
    #[test]
    fn skip_whitespace_stops_at_every_non_json_byte() {
        for byte in 0..=u8::MAX {
            let input = [b'X', b' ', b'\t', b'\r', b'\n', byte];
            let end = if [9, 10, 13, 32].contains(&byte) {
                6
            } else {
                5
            };
            assert_eq!(skip_json_whitespace(&input, 1), end);
            assert_eq!(skip_json_whitespace(&input, end), end);
        }
    }

    #[test]
    fn plain_string_prefix_matches_scalar_for_every_byte_and_lane() {
        for position in 0..24 {
            for byte in 0..=u8::MAX {
                // Spaces exercise subtraction borrows; high bytes belong to
                // ordinary UTF-8 content from the string scanner's perspective.
                let mut bytes = *b" ABC\x80\xfe\xbf  ABC\x80\xfe\xbf  ABC\x80\xfe\xbf ";
                bytes[position] = byte;
                for length in [position, position + 1, bytes.len()] {
                    let input = &bytes[..length];
                    let expected = input
                        .iter()
                        .position(|&b| matches!(b, 0..=0x1f | b'"' | b'\\'))
                        .unwrap_or(length);
                    assert_eq!(plain_string_prefix(input), expected);
                }
            }
        }
    }
    #[test]
    fn string_prefix_ignores_subtraction_borrows_after_the_first_match() {
        // Adjacent bytes exercise carry propagation for both word comparisons.
        for a in 0..=u8::MAX {
            for b in 0..=u8::MAX {
                let word = [0xff, b'A', a, b, b'!', b' ', 0xff, b'Z'];
                let expected = word
                    .iter()
                    .position(|&byte| matches!(byte, 0..=31 | b'"' | b'\\'));
                assert_eq!(plain_string_prefix(&word), expected.unwrap_or(word.len()));
            }
        }
    }
    #[test]
    fn string_offsets_at_block_boundaries() {
        for padding in [15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129] {
            let plain = "x".repeat(padding);
            let mut limits = generous();
            limits.max_decoded_string_bytes = padding;
            let quoted = format!(r#""{plain}""#);
            let profile = preflight_slice(quoted.as_bytes(), limits).unwrap();
            assert_eq!(profile.decoded_string_bytes(), padding);

            // The backslash begins exactly where the closing quote was.
            // Consume the full escape before charging its decoded byte.
            let escaped = format!(r#""{plain}\n""#);
            assert_eq!(
                preflight_slice(escaped.as_bytes(), limits),
                Err(JsonPreflightError::resource(
                    JsonPreflightResource::DecodedStringBytes,
                    padding + 1,
                    padding,
                    padding + 3,
                ))
            );
            let control = format!("\"{plain}\n\"");
            assert_eq!(
                preflight_slice(control.as_bytes(), limits),
                Err(JsonPreflightError::syntax(
                    padding + 2,
                    JsonPreflightSyntax::InvalidString,
                ))
            );
        }
    }
    #[test]
    fn string_runs_keep_exact_resource_and_syntax_refusals() {
        let input = br#""abcdefgh\uD834\uDD1Eijklmnop\tqr""#;
        let mut limits = generous();
        for (limit, attempted, offset) in [
            (0, 1, 2),
            (7, 8, 9),
            (8, 12, 21),
            (11, 12, 21),
            (12, 13, 22),
            (19, 20, 29),
            (20, 21, 31),
            (21, 22, 32),
            (22, 23, 33),
        ] {
            limits.max_decoded_string_bytes = limit;
            assert_eq!(
                preflight_slice(input, limits),
                Err(JsonPreflightError::resource(
                    JsonPreflightResource::DecodedStringBytes,
                    attempted,
                    limit,
                    offset
                ))
            );
        }
        limits.max_decoded_string_bytes = 23;
        let profile = preflight_slice(input, limits).unwrap();
        assert_eq!(profile.decoded_string_bytes(), 23);
        assert_eq!(profile.encoded_string_bytes(), input.len());
        assert_eq!(profile.max_escaped_string_capacity_bytes(), 23);

        limits.max_decoded_string_bytes = 8;
        for (input, syntax, offset) in [
            (&b"\"abcdefgh"[..], JsonPreflightSyntax::InvalidString, 9),
            (
                &b"\"abcdefgh\x01"[..],
                JsonPreflightSyntax::InvalidString,
                10,
            ),
            (
                &br#""abcdefgh\x""#[..],
                JsonPreflightSyntax::InvalidEscape,
                11,
            ),
        ] {
            assert_eq!(
                preflight_slice(input, limits),
                Err(JsonPreflightError::syntax(offset, syntax))
            );
        }
        assert_eq!(
            preflight_slice("\"abcdefghπ\"".as_bytes(), limits),
            Err(JsonPreflightError::resource(
                JsonPreflightResource::DecodedStringBytes,
                9,
                8,
                10
            ))
        );
    }
    #[test]
    fn preserves_actionable_container_syntax_classes() {
        for (input, offset, expected) in [
            ("[0,]", 3, JsonPreflightSyntax::TrailingArrayComma),
            (r#"{"a":0,}"#, 7, JsonPreflightSyntax::TrailingObjectComma),
            (r#"{"a" 0}"#, 5, JsonPreflightSyntax::ExpectedColon),
            ("[{} x]", 5, JsonPreflightSyntax::InvalidArray),
            (r#"{"a":[] x}"#, 9, JsonPreflightSyntax::InvalidObject),
            ("[1,", 3, JsonPreflightSyntax::UnexpectedEnd),
            (r#"{"a":0,"#, 7, JsonPreflightSyntax::InvalidString),
        ] {
            let error = JsonPreflightError::syntax(offset, expected);
            assert_eq!(preflight_slice(input.as_bytes(), generous()), Err(error));
            assert_eq!(
                value_profile_at_depth(input, 0, 1, &mut [], &mut []),
                Err(error)
            );
        }
    }

    #[test]
    fn nested_counts_follow_opening_order_and_stop_at_the_window() {
        let input = format!(
            r#" [{{"a":[1,2,3],"b":{{}}}},[],{}[7]] next"#,
            "[8,9],".repeat(300)
        );
        let mut counts = [usize::MAX; COUNT_SLOTS];
        let (profile, end) = value_profile_at_depth(&input, 0, 1, &mut counts, &mut []).unwrap();
        assert_eq!(&input[end..], " next");
        assert_eq!(profile.root_container_entries(), 303);
        assert_eq!(&counts[..5], &[303, 2, 3, 0, 0]);
        assert!(counts[5..].iter().all(|&count| count == 2));
    }

    #[test]
    fn longest_container_at_each_depth_is_recorded_until_a_later_scan_passes_it() {
        let array = |ones: usize| format!("[{}1]", "1,".repeat(ones));
        let long = array(RECORDED_SPAN_BYTES);
        let longer = array(2 * RECORDED_SPAN_BYTES);
        let input = format!(" [[1,2],{long},[{longer}],[3]] {long}");
        let recorded = |largest: &[CountedContainer]| {
            largest
                .iter()
                .map(|counted| (counted.start, counted.entries))
                .collect::<Vec<_>>()
        };

        let mut largest = [CountedContainer::NONE; 4];
        let (_, end) = value_profile_at_depth(&input, 0, 1, &mut [], &mut largest).unwrap();
        let wrapped = input.find("[[1,1,").unwrap();
        let nested = [
            (wrapped, 1),
            (wrapped + 1, 2 * RECORDED_SPAN_BYTES + 1),
            (0, 0),
        ];
        assert_eq!(recorded(&largest[..1]), [(1, 4)]);
        assert_eq!(recorded(&largest[1..]), nested);

        value_profile_at_depth(&input, end, 1, &mut [], &mut largest).unwrap();
        assert_eq!(
            recorded(&largest[..1]),
            [(end + 1, RECORDED_SPAN_BYTES + 1)]
        );
        assert_eq!(recorded(&largest[1..]), nested);
    }

    #[test]
    fn visitor_counts_resume_after_nested_values_and_leave_the_suffix() {
        let input = r#"  {"a" : [{}, [], ], "b": null, } next"#;
        let (profile, end) = container_profile_at_depth(input, 2, 3).unwrap();
        assert_eq!(&input[end..], " next");
        assert_eq!(profile.root_container_entries(), 2);
        assert_eq!(profile.object_entries(), 2);
        assert_eq!(profile.array_entries(), 2);
        assert_eq!(profile.max_nesting_depth(), 5);
        assert_eq!(
            value_profile_at_depth(input, 2, 3, &mut [], &mut []).unwrap_err(),
            JsonPreflightError::syntax(
                input.rfind(']').unwrap(),
                JsonPreflightSyntax::TrailingArrayComma
            )
        );

        let mut limits = generous();
        limits.max_values = 1;
        let input = br#"{"a" :   []}"#;
        let error = preflight_slice(input, limits).unwrap_err();
        assert_eq!(
            error,
            JsonPreflightError::resource(JsonPreflightResource::Values, 2, 1, 9)
        );
    }
    #[test]
    fn profiles_strings_containers_and_value_spans() {
        let input = br#"{"a":["\u0041\n",0],"b":{"c":true}}"#;
        let profile = preflight_slice(input, generous()).expect("valid JSON");
        assert_eq!(profile.raw_bytes(), input.len());
        assert_eq!(profile.values(), 6);
        assert_eq!(profile.arrays(), 1);
        assert_eq!(profile.objects(), 2);
        assert_eq!(profile.array_entries(), 2);
        assert_eq!(profile.object_entries(), 3);
        assert_eq!(profile.object_btree_node_upper_bound(), 2);
        assert_eq!(profile.root_container_entries(), 2);
        assert_eq!(profile.max_container_entries(), 2);
        assert_eq!(profile.decoded_string_bytes(), 5);
        assert_eq!(profile.object_key_decoded_bytes(), 3);
        assert_eq!(profile.max_decoded_string_bytes(), 2);
        assert_eq!(profile.max_nesting_depth(), 3);
        assert_eq!(
            profile.string_capacity_bytes(),
            profile.decoded_string_bytes()
        );
        assert_eq!(profile.max_escaped_string_capacity_bytes(), 2);
        assert!(profile.value_span_bytes() > input.len());
    }
    #[test]
    fn sums_btree_nodes_per_object_instead_of_from_aggregate_entries() {
        let input = br#"[{"a":0,"b":0,"c":0,"d":0,"e":0},{}]"#;
        let profile = preflight_slice(input, generous()).expect("valid JSON");
        assert_eq!(profile.objects(), 2);
        assert_eq!(profile.object_entries(), 5);
        assert_eq!(profile.object_btree_node_upper_bound(), 1);
    }
    #[test]
    fn profiles_native_value_object_charge_at_leaf_split_and_nested_boundaries() {
        for entries in [0, 1, 5, 6, 10, 11, 12, 13, 31, 64, 256] {
            let fields = (0..entries)
                .map(|index| format!("\"k{index}\":0"))
                .collect::<Vec<_>>()
                .join(",");
            let object = format!("{{{fields}}}");
            let profile = preflight_slice(object.as_bytes(), generous()).unwrap();
            let owner =
                crate::core::owned_btree_allocation_bytes::<String, super::super::Value>(entries)
                    .unwrap();
            assert_eq!(
                profile.object_btree_allocation_bytes(),
                owner,
                "entries={entries}"
            );
            let nested = format!("{{\"full\":{object},\"empty\":{{}}}}");
            let profile = preflight_slice(nested.as_bytes(), generous()).unwrap();
            assert_eq!(
                profile.object_btree_allocation_bytes(),
                owner
                    + crate::core::owned_btree_allocation_bytes::<String, super::super::Value>(2)
                        .unwrap(),
                "each object retains its own original charge"
            );
        }
    }
    #[test]
    fn duplicate_object_keys_retain_original_lexical_parser_charge() {
        let object = format!("{{{}}}", ["\"same\":0"; 12].join(","));
        let profile = preflight_slice(object.as_bytes(), generous()).unwrap();
        assert_eq!(profile.object_entries(), 12);
        assert_eq!(
            profile.object_btree_allocation_bytes(),
            crate::core::owned_btree_allocation_bytes::<String, super::super::Value>(12).unwrap()
        );
        let error = crate::json::from_slice::<super::super::Value>(object.as_bytes())
            .expect_err("duplicate keys retain the original canonical parser refusal");
        assert!(matches!(error, crate::json::Error::DuplicateField { field } if field == "same"));
    }
    #[test]
    fn enforces_exact_decode_limit_mapping() {
        let input = br#"{"a":[0,1]}"#;
        let limits = crate::core::DecodeLimits::new(2, 1, 3, usize::MAX, 2);
        preflight_slice(
            input,
            JsonPreflightLimits::from_decode_limits(input.len(), limits),
        )
        .expect("exact limits fit");
        let short = crate::core::DecodeLimits::new(1, 1, 3, usize::MAX, 3);
        assert_eq!(
            preflight_slice(
                input,
                JsonPreflightLimits::from_decode_limits(input.len(), short),
            )
            .expect_err("array exceeds per-container limit")
            .resource_kind(),
            Some(JsonPreflightResource::ContainerEntries)
        );
        let shallow = crate::core::DecodeLimits::new(2, 1, 3, usize::MAX, 1);
        assert_eq!(
            preflight_slice(
                input,
                JsonPreflightLimits::from_decode_limits(input.len(), shallow),
            )
            .expect_err("nested scalar exceeds depth")
            .resource_kind(),
            Some(JsonPreflightResource::NestingDepth)
        );
    }
    #[test]
    fn exact_raw_string_and_total_element_boundaries() {
        let input = br#"["ab",{"c":0}]"#;
        let mut limits = generous();
        limits.max_raw_bytes = input.len() - 1;
        assert_eq!(
            preflight_slice(input, limits)
                .expect_err("raw limit")
                .resource_kind(),
            Some(JsonPreflightResource::RawBytes)
        );
        limits = generous();
        limits.max_decoded_string_bytes = 1;
        assert_eq!(
            preflight_slice(input, limits)
                .expect_err("decoded string limit")
                .resource_kind(),
            Some(JsonPreflightResource::DecodedStringBytes)
        );
        limits = generous();
        limits.max_total_elements = 2;
        assert_eq!(
            preflight_slice(input, limits)
                .expect_err("combined element limit")
                .resource_kind(),
            Some(JsonPreflightResource::TotalElements)
        );
    }
    #[test]
    fn rejects_malformed_json_without_reflecting_input() {
        for input in [
            &b"[0,]"[..],
            &b"{\"a\":1,}"[..],
            &b"\"\\x\""[..],
            &b"01"[..],
            &b"1."[..],
            &b"1e+"[..],
            &b"true false"[..],
            &b"{a:0}"[..],
        ] {
            preflight_slice(input, generous()).expect_err("malformed JSON");
        }
        let error = preflight_slice(&[b'"', 0xff, b'"'], generous()).expect_err("invalid UTF-8");
        assert_eq!(error.syntax_kind(), Some(JsonPreflightSyntax::InvalidUtf8));
        assert_eq!(error.to_string(), "invalid UTF-8 at byte 1");
        let leading_zero = preflight_slice(b"-012", generous()).expect_err("leading zero");
        assert_eq!(
            leading_zero.syntax_kind(),
            Some(JsonPreflightSyntax::LeadingZero)
        );
        assert_eq!(leading_zero.offset(), 2);
        let isolated_low =
            preflight_slice(br#""\uDD1E""#, generous()).expect_err("isolated low surrogate");
        assert_eq!(
            isolated_low.syntax_kind(),
            Some(JsonPreflightSyntax::UnexpectedLowSurrogate)
        );
        assert_eq!(isolated_low.offset(), 6);
    }
    #[test]
    fn fixed_stack_accepts_exact_depth_and_rejects_one_more() {
        let at_limit = format!(
            "{}null{}",
            "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1),
            "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1)
        );
        preflight_slice(at_limit.as_bytes(), generous()).expect("exact depth");
        let over = format!("[{at_limit}]");
        assert_eq!(
            preflight_slice(over.as_bytes(), generous())
                .expect_err("over depth")
                .resource_kind(),
            Some(JsonPreflightResource::NestingDepth)
        );
    }
    #[test]
    fn prefix_scan_returns_exact_value_end() {
        let input = "  {\"a\":[1]} trailing";
        let start = input.find('{').expect("object start");
        let (_, end) =
            value_profile_at_depth(input, start, 1, &mut [], &mut []).expect("value boundary");
        assert_eq!(&input[start..end], "{\"a\":[1]}");
    }
    #[test]
    fn tagged_derive_borrows_content_in_either_field_order() {
        for input in [
            r#"{"kind":"Item","content":{"value":"ok"}}"#,
            r#"{"content":{"value":"ok"},"kind":"Item"}"#,
            r#"{"\u006b\u0069\u006e\u0064":"Item","content":{"value":"ok"}}"#,
        ] {
            assert_eq!(
                super::super::from_str::<TaggedFixture>(input).expect("tagged JSON"),
                TaggedFixture::Item(TaggedContent {
                    value: "ok".to_owned(),
                })
            );
        }
    }
    #[test]
    fn parser_raw_value_slice_borrows_original_input() {
        let input = r#"  {"nested":[1,2]} tail"#;
        let mut parser = super::super::Parser::new(input);
        let raw = parser.raw_value_slice().expect("borrow raw value");
        assert_eq!(raw, r#"{"nested":[1,2]}"#);
        assert_eq!(raw.as_ptr(), input[2..].as_ptr());
        parser.skip_ws();
        assert_eq!(parser.input_from_pos(), "tail");
    }
}
