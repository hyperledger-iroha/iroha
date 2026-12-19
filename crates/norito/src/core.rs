//! Norito core serialization library.
//!
//! This crate provides deterministic serialization and zero-copy deserialization for common Rust
//! data structures including primitives, strings, vectors, maps, and simple structs.
//!
//! The format begins with a small metadata header followed by a byte buffer
//! containing archived values. Every value has a corresponding [`Archived`] type
//! which represents the layout in the buffer.
use crate::guarded_try_deserialize;
#[cfg(feature = "schema-structural")]
use crate::json;
use core::convert::TryFrom;
pub use norito_derive::{DeserializePayload, NoritoDeserialize, NoritoSerialize};
use sha2::{Digest, Sha256};
use std::{
    alloc::Layout,
    any::TypeId,
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, LinkedList, VecDeque},
    hash::Hash,
    io::{Read, Seek, SeekFrom, Write},
    marker::PhantomData,
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
mod encoder;
#[cfg(test)]
#[path = "core/encoder_tests.rs"]
mod encoder_tests;
pub use encoder::{Encoder, RepeatedImmutablePayload};
mod encode_frames;
mod encode_work;
#[path = "core/prepaid_validation.rs"]
mod prepaid_validation;
pub use prepaid_validation::{
    prepaid_validation_active, prepaid_validation_error, try_box_for_decode,
    verify_exact_payload_bounded, with_bounded_encode_work, with_prepaid_validation,
};
mod encode_writers;
pub use encode_work::{
    BoundedEncodeWorkError, EncodeWorkBudget, EncodeWorkLimits, EncodeWorkRefusal,
    charge_encode_prewrite, first_refusal as encode_work_refusal, refuse_encode_source,
    thread_accounting_active as encode_work_accounting_active, with_cumulative_encode_work,
};
mod fixed_frame;
mod heap_payload;
mod nominal_text;
pub(crate) use encode_frames::compare_typed_frame;
use encode_frames::write_frame_to_writer_with_flags;
#[doc(hidden)]
pub use encode_frames::{
    write_canonical_payload_with_identity, write_canonical_with_checked_prefix,
    write_frame_with_prefix,
};
pub(crate) use encode_writers::ExactSliceWriter;
use encode_writers::{ExactLengthWriter, LengthCountingWriter};
pub use fixed_frame::FixedFrameLayout;
pub use nominal_text::{NominalText, borrow_canonical_text, borrow_text_payload};
mod budget_scope;
mod field_destination;
mod prepared_option;
mod prepared_scope;
mod prepared_sequence;
mod prepared_string;
use budget_scope::CounterOwner;
pub use field_destination::{
    CanonicalField, DecodeField, DecodeIntoError, DecodeRecordFields, DecodeValueDestination,
    DecodeValueFields, DecodeVariantField, EnumFieldDestination, FieldDestination, OwnedFields,
    PreparedRecordDestination, PreparedValueDestination, framed_byte_array_field, framed_field,
    with_context_fields,
};
pub use prepared_scope::{
    OwnedPreparedDecodeError, PreparedDecodeError, PreparedDecodeScopeError,
    PreparedDecodeWorkspace, PreparedDecodeWorkspaceConstruction,
};
pub use prepared_sequence::{
    ChargedElementSequence, PreparedElementSequence, RetainedElementSequence,
    RetainedSequenceError, SequenceAdmissionError, SequenceDestinationError,
    decode_raw_byte_sequence_into, inspect_element_sequence, prepare_element_sequence,
};
pub use prepared_string::{StringDestinationError, borrow_canonical_string, decode_string_into};
mod decode_attempt;
pub use decode_attempt::{
    DecodeAttemptError, DecodeAttemptErrorKind, DecodeLocalRefusal, DecodeLocalRefusalKind,
    ScopedDecodeResourceError,
};
pub use decode_attempt::{classify_decode_attempt, decode_nested_attempt};
mod byte_sequence;
#[doc(hidden)]
pub use byte_sequence::{
    decode_byte_element_sequence_into, inspect_framed_byte_elements,
    visit_binary_sequence_with_count,
};
mod sequence_length;
pub use sequence_length::SequencePayloadLength;
mod payload_ref;
pub use payload_ref::PayloadRef;
#[cfg(test)]
#[path = "core/byte_element_tests.rs"]
mod byte_element_tests;
#[cfg(test)]
#[path = "core/compare_tests.rs"]
mod compare_tests;
#[cfg(test)]
#[path = "core/counting_tests.rs"]
mod counting_tests;
#[cfg(test)]
#[path = "core/dense_layout_tests.rs"]
mod dense_layout_tests;
#[cfg(test)]
#[path = "core/element_sequence_tests.rs"]
mod element_sequence_tests;
pub mod heuristics;
pub mod hw;
#[cfg(test)]
mod ordered_map_projection_tests;
#[cfg(test)]
#[path = "core/payload_decode_tests.rs"]
mod payload_decode_tests;
#[cfg(test)]
#[path = "core/payload_tests.rs"]
mod payload_tests;
#[cfg(test)]
#[path = "core/scalar_field_tests.rs"]
mod scalar_field_tests;
pub mod simd_crc64;
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
pub use simd_crc64::crc64_neon;
#[cfg(all(target_arch = "x86_64", target_feature = "sse4.2"))]
pub use simd_crc64::crc64_sse42;
pub use simd_crc64::{Crc64Digest, crc64_fallback, hardware_crc64};
#[cfg(feature = "gpu-compression")]
pub mod gpu_zstd;
/// Default upper bound on Norito archive length (bytes) when hosts do not
/// provide an explicit configuration.
const DEFAULT_MAX_ARCHIVE_LEN: u64 = 64 * 1024 * 1024; // 64 MiB
/// Maximum nesting depth for recursively encoded or decoded Norito values.
///
/// Owned containers such as `Box`, `Rc`, and `Arc` make a finite Rust type recursively shaped at
/// runtime. The shared ceiling also covers derive-generated encoders, so hostile values cannot
/// exhaust the native stack before a codec guard executes. Thirty-two levels leave a deterministic
/// margin on the smallest supported test and worker stacks.
pub const MAX_VALUE_NESTING_DEPTH: usize = 32;
static MAX_ARCHIVE_LEN: AtomicU64 = AtomicU64::new(DEFAULT_MAX_ARCHIVE_LEN);
/// Per-decode resource limits for attacker-controlled archives.
///
/// Per-value sequence and field limits are enforced before allocation. The cumulative limits apply
/// across the complete synchronous decode, including Norito-managed parallel workers and bounded
/// streaming iterators. They are deliberately separate from the archive byte limit: a small archive
/// can otherwise advertise large collection counts or field bodies, while a deeply nested archive
/// can amplify modest individual allocations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    max_sequence_elements: usize,
    max_field_bytes: usize,
    max_total_elements: usize,
    max_total_allocated_bytes: usize,
    max_nesting_depth: usize,
}
impl DecodeLimits {
    /// Construct a complete resource budget for one decode operation.
    ///
    /// `max_sequence_elements` and `max_field_bytes` apply independently to every decoded sequence
    /// and length-delimited field. The two total limits are shared across nested scopes and
    /// Norito-managed worker threads. `max_nesting_depth` counts nested length-delimited value
    /// decodes; a value of zero permits only roots that require no nested field decoding.
    #[must_use]
    pub const fn new(
        max_sequence_elements: usize,
        max_field_bytes: usize,
        max_total_elements: usize,
        max_total_allocated_bytes: usize,
        max_nesting_depth: usize,
    ) -> Self {
        Self {
            max_sequence_elements,
            max_field_bytes,
            max_total_elements,
            max_total_allocated_bytes,
            max_nesting_depth,
        }
    }
    /// Maximum number of elements permitted in any one decoded sequence.
    #[must_use]
    pub const fn max_sequence_elements(self) -> usize {
        self.max_sequence_elements
    }
    /// Maximum byte length permitted for one length-delimited field or blob.
    #[must_use]
    pub const fn max_field_bytes(self) -> usize {
        self.max_field_bytes
    }
    /// Maximum cumulative sequence elements permitted across the decode tree.
    #[must_use]
    pub const fn max_total_elements(self) -> usize {
        self.max_total_elements
    }
    /// Maximum cumulative allocation budget in bytes.
    #[must_use]
    pub const fn max_total_allocated_bytes(self) -> usize {
        self.max_total_allocated_bytes
    }
    /// Maximum permitted nested value-decode depth.
    #[must_use]
    pub const fn max_nesting_depth(self) -> usize {
        self.max_nesting_depth
    }
}
fn serialize_owned<T: SerializePayload>(writer: &mut Encoder<'_>, value: &T) -> Result<(), Error> {
    let _flags_guard = if decode_flags_active() {
        None
    } else {
        Some(DecodeFlagsGuard::enter(default_encode_flags()))
    };
    // An error leaves the prefix and a payload prefix in `writer`; the caller
    // propagates it and discards the incomplete enclosing serialization.
    write_len_prefixed(writer, value)
}
#[cfg(test)]
mod serialize_owned_tests {
    include!("core/serialize_owned_tests.rs");
}
fn parse_owned_payload(bytes: &[u8]) -> Result<(&[u8], usize), Error> {
    // The wrapper decoder borrows this field directly and charges only the
    // allocation it actually constructs (`Box`, `Rc`, or `Arc`) below.
    let (len, hdr) = inspect_len_from_slice(bytes)?;
    let end = hdr.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
    if end > bytes.len() {
        return Err(Error::LengthMismatch);
    }
    Ok((&bytes[hdr..end], end))
}
/// Override the maximum allowed Norito archive length (bytes).
///
/// Hosts should call this during initialization using the configured limit. A value of `0` disables
/// the explicit cap and falls back to the platform pointer width (`usize::MAX`).
pub fn set_max_archive_len(limit: u64) {
    let resolved = if limit == 0 { u64::MAX } else { limit };
    let capped = resolved.min(usize::MAX as u64);
    MAX_ARCHIVE_LEN.store(capped, Ordering::Relaxed);
}
/// Effective maximum Norito archive length in bytes.
#[inline]
pub fn max_archive_len() -> u64 {
    MAX_ARCHIVE_LEN
        .load(Ordering::Relaxed)
        .min(usize::MAX as u64)
}
/// Convert an unverified stream declaration or an encoder's size. A stream cannot prove the
/// declared bytes exist before allocating. Its early refusal therefore grants no retry authority.
/// Slice decoders must use `len_u64_to_usize` and validate the envelope before checking the cap.
pub(crate) fn payload_len_to_usize(length: u64) -> Result<usize, Error> {
    let limit = max_archive_len();
    if length > limit {
        return Err(Error::ArchiveLengthExceeded { length, limit });
    }
    usize::try_from(length).map_err(|_| Error::ArchiveLengthExceeded { length, limit })
}
#[inline]
pub(crate) fn len_u64_to_usize(length: u64) -> Result<usize, Error> {
    usize::try_from(length).map_err(|_| Error::LengthMismatch)
}
/// Maximum padding (bytes) allowed between a Norito header and the payload when
/// the target type's alignment is unknown.
const MAX_HEADER_PADDING: usize = 64;
/// Strip alignment padding that was inserted between the header and the payload.
///
/// Rejects inputs whose leading bytes exceed `max_padding` to prevent accepting
/// arbitrarily padded archives.
pub(crate) fn payload_without_leading_padding(
    slice: &[u8],
    payload_len: usize,
    max_padding: usize,
) -> Result<&[u8], Error> {
    if slice.len() < payload_len {
        return Err(Error::LengthMismatch);
    }
    let padding = slice.len() - payload_len;
    if padding > max_padding {
        return Err(Error::LengthMismatch);
    }
    if padding != 0 && slice[..padding].iter().any(|&b| b != 0) {
        return Err(Error::LengthMismatch);
    }
    Ok(match padding {
        0 => slice,
        _ => &slice[padding..],
    })
}
/// Strip alignment padding between the header and payload, requiring an exact
/// padding length and zero-filled padding bytes.
pub(crate) fn payload_without_leading_padding_exact(
    slice: &[u8],
    payload_len: usize,
    padding: usize,
) -> Result<&[u8], Error> {
    let expected = padding
        .checked_add(payload_len)
        .ok_or_else(|| Error::LengthMismatch)?;
    if slice.len() != expected {
        return Err(Error::LengthMismatch);
    }
    if padding != 0 && slice[..padding].iter().any(|&b| b != 0) {
        return Err(Error::LengthMismatch);
    }
    Ok(&slice[padding..])
}
const TYPE_NAME_SCHEMA_HASH_DOMAIN: &[u8] = b"norito:v1:type-name\0";
#[cfg(feature = "schema-structural")]
const STRUCTURAL_SCHEMA_HASH_DOMAIN: &[u8] = b"norito:v1:structural-schema\0";
/// Header flags stored in the final padding byte.
pub mod header_flags {
    /// Compact varint lengths are used for per-field/element length prefixes (including string/blob
    /// lengths). Does not affect the fixed u64 sequence count header.
    pub const COMPACT_LEN: u8 = 0x02;
}
/// Context bit that selects the dense layout.
///
/// It never appears in a header: a dense frame declares itself through
/// [`VERSION_MINOR_DENSE`] and a zero flag byte. Decode and encode contexts
/// carry it together with [`header_flags::COMPACT_LEN`], because dense
/// per-value lengths are compact varints as well.
const DENSE_LAYOUT_BIT: u8 = 0x80;
/// Layout code of the dense layout in decode and encode contexts.
const DENSE_LAYOUT_CODE: u8 = DENSE_LAYOUT_BIT | header_flags::COMPACT_LEN;
/// A Norito payload layout (`norito.md`, "Dense layout").
///
/// A frame declares its layout in the header (minor version and flags); a
/// headerless payload's owner names it explicitly. Nothing infers a layout
/// from payload bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireLayout {
    /// Minor `0` with fixed-width `u64` per-value lengths (header flags `0x00`).
    Fixed,
    /// Minor `0` with compact varint per-value lengths (header flags `0x02`).
    /// This is the default encode layout.
    Compact,
    /// Minor `1`: varint lengths and counts, raw byte arrays, varint enum
    /// tags and no header alignment padding.
    Dense,
}
impl WireLayout {
    /// Header minor version that declares this layout.
    #[must_use]
    pub const fn minor(self) -> u8 {
        match self {
            Self::Fixed | Self::Compact => VERSION_MINOR,
            Self::Dense => VERSION_MINOR_DENSE,
        }
    }
    /// The layout declared by a header's minor version and flag byte.
    ///
    /// # Errors
    /// Returns [`Error::UnsupportedMinorVersion`] for an unknown minor version
    /// and [`Error::UnsupportedFeature`] for flags the minor version does not
    /// admit (any flag with minor `1`, reserved bits with minor `0`).
    pub fn from_header(minor: u8, flags: u8) -> Result<Self, Error> {
        match minor {
            VERSION_MINOR => {
                validate_header_flags(flags)?;
                Ok(Self::from_code(flags))
            }
            VERSION_MINOR_DENSE => {
                if flags != 0 {
                    return Err(Error::UnsupportedFeature("layout flag"));
                }
                Ok(Self::Dense)
            }
            found => Err(Error::UnsupportedMinorVersion {
                found,
                supported: VERSION_MINOR,
            }),
        }
    }
    /// Layout code of this layout in decode and encode contexts.
    ///
    /// For minor-0 layouts the code equals the header flag byte. The dense
    /// code is accepted by [`DecodeFlagsGuard`], the payload context guard and the
    /// explicit-flag readers, and it is never written to a header.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Fixed => 0,
            Self::Compact => header_flags::COMPACT_LEN,
            Self::Dense => DENSE_LAYOUT_CODE,
        }
    }
    /// The layout a context code selects.
    ///
    /// Only the exact dense code selects [`WireLayout::Dense`]. Any other byte
    /// is read as minor-0 flags with reserved bits ignored, exactly as layout
    /// guards have always ignored them, so an unvalidated flag byte can never
    /// select the dense layout.
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        if code == DENSE_LAYOUT_CODE {
            Self::Dense
        } else if code & header_flags::COMPACT_LEN != 0 {
            Self::Compact
        } else {
            Self::Fixed
        }
    }
}
/// Whether a context layout code is the dense layout's.
///
/// Only the exact dense code qualifies; see [`WireLayout::from_code`].
#[inline]
#[must_use]
pub const fn is_dense_layout_code(code: u8) -> bool {
    code == DENSE_LAYOUT_CODE
}
/// Validate a context layout code: a supported minor-0 flag set or the dense
/// code.
///
/// # Errors
/// Returns [`Error::UnsupportedFeature`] for any other value.
#[inline]
pub fn validate_layout_code(code: u8) -> Result<(), Error> {
    if code == DENSE_LAYOUT_CODE {
        return Ok(());
    }
    validate_header_flags(code)
}
/// Require an explicit layout code to agree with the active context on whether
/// counts are dense.
///
/// Sequence counts are read through the active context. A caller that also
/// passes an explicit code (span planners, element visitors) must not see a
/// count of one layout followed by element prefixes of another.
///
/// # Errors
/// Returns [`Error::DecodeFlagsMismatch`] when they disagree.
#[inline]
pub(crate) fn require_context_layout(code: u8) -> Result<(), Error> {
    let active = effective_layout_flags();
    if is_dense_layout_code(code) == is_dense_layout_code(active) {
        return Ok(());
    }
    Err(Error::DecodeFlagsMismatch {
        header_flags: code,
        active_flags: active,
    })
}
/// Normalize a context layout code: the dense code, or the supported minor-0
/// flag bits.
#[inline]
const fn sanitize_layout_code(code: u8) -> u8 {
    WireLayout::from_code(code).code()
}
fn schema_hash_with_domain(domain: &[u8], bytes: &[u8]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}
fn type_name_schema_hash_from_bytes(bytes: &[u8]) -> [u8; 16] {
    schema_hash_with_domain(TYPE_NAME_SCHEMA_HASH_DOMAIN, bytes)
}
#[cfg(feature = "schema-structural")]
fn structural_schema_hash_from_bytes(bytes: &[u8]) -> [u8; 16] {
    schema_hash_with_domain(STRUCTURAL_SCHEMA_HASH_DOMAIN, bytes)
}
/// Inspect the domain-separated hash of Rust's compiler type name.
///
/// This diagnostic helper does not select frame identities. Typed readers and
/// writers use [`crate::schema::identity::frame_hash`] exclusively.
pub fn type_name_schema_hash<T>() -> [u8; 16] {
    schema_hash_for_name(core::any::type_name::<T>())
}
/// Compute a type-name-based schema hash for an arbitrary type name string.
pub fn schema_hash_for_name(name: &str) -> [u8; 16] {
    type_name_schema_hash_from_bytes(name.as_bytes())
}
#[cfg(feature = "schema-structural")]
/// Compute a structural schema hash using `iroha_schema`'s canonical serialization.
pub fn schema_hash_structural<T: iroha_schema::IntoSchema>() -> [u8; 16] {
    let map = <T as iroha_schema::IntoSchema>::schema();
    schema_hash_from_json_serializable(&map)
}
#[cfg(feature = "schema-structural")]
fn schema_hash_from_json_serializable<T>(value: &T) -> [u8; 16]
where
    T: json::JsonSerialize + ?Sized,
{
    let mut out = String::new();
    json::JsonSerialize::json_serialize(value, &mut out);
    structural_schema_hash_from_bytes(out.as_bytes())
}
#[cfg(feature = "schema-structural")]
/// Compute a structural schema hash from a pre-built Norito JSON [`Value`](crate::json::Value).
///
/// The `Value` is serialized using Norito's canonical writer to guarantee the
/// same byte representation as other language bindings (Python, Java).
pub fn schema_hash_structural_value(value: &json::Value) -> [u8; 16] {
    schema_hash_from_json_serializable(value)
}
#[cfg(feature = "schema-structural")]
/// Compute a structural schema hash from a JSON string descriptor.
///
/// The descriptor is parsed using Norito's native JSON parser and then
/// canonicalized using the same writer as [`schema_hash_structural_value`].
pub fn schema_hash_structural_from_json_str(input: &str) -> Result<[u8; 16], json::Error> {
    let value = json::parse_value(input)?;
    Ok(schema_hash_structural_value(&value))
}
#[cfg(feature = "schema-structural")]
/// Compute a structural schema hash from UTF-8 JSON bytes.
pub fn schema_hash_structural_from_json_bytes(bytes: &[u8]) -> Result<[u8; 16], json::Error> {
    let input = std::str::from_utf8(bytes).map_err(|_| json::Error::InvalidUtf8)?;
    schema_hash_structural_from_json_str(input)
}
/// Compute the CRC64-XZ checksum over `data` using the ECMA polynomial.
fn crc64(data: &[u8]) -> u64 {
    simd_crc64::hardware_crc64(data)
}
const MAX_VARINT_BYTES: usize = 10;
/// Number of bytes used to encode a length prefix for `value`.
///
/// Honors the active `COMPACT_LEN` layout flag so callers can pre-compute
/// per-value length prefix sizes accurately.
pub fn len_prefix_len(value: usize) -> usize {
    len_prefix_len_with_flags(value, effective_layout_flags())
}
/// Number of bytes used to encode a length prefix for `value` under `flags`.
///
/// This is the flag-explicit variant of [`len_prefix_len`] for tight loops
/// that have already captured the active Norito layout.
#[doc(hidden)]
pub fn len_prefix_len_with_flags(value: usize, flags: u8) -> usize {
    if compact_len_enabled_for_flags(flags) {
        varint_encoded_len(value as u64)
    } else {
        8
    }
}
#[inline]
fn len_prefixed_payload_len_with_flags(payload_len: usize, flags: u8) -> Option<usize> {
    len_prefix_len_with_flags(payload_len, flags).checked_add(payload_len)
}
#[inline]
fn len_prefixed_payload_len(payload_len: usize) -> Option<usize> {
    len_prefixed_payload_len_with_flags(payload_len, effective_layout_flags())
}
/// Add a length-prefixed field to a derived payload size, propagating unknown lengths and overflow.
#[doc(hidden)]
pub fn add_framed_field_len(total: usize, field_len: Option<usize>) -> Option<usize> {
    total.checked_add(len_prefixed_payload_len(field_len?)?)
}
#[inline]
fn tagged_len_prefixed_payload_len_with_flags(payload_len: usize, flags: u8) -> Option<usize> {
    1usize
        .checked_add(len_prefix_len_with_flags(payload_len, flags))?
        .checked_add(payload_len)
}
#[inline]
fn tagged_len_prefixed_payload_len(payload_len: usize) -> Option<usize> {
    tagged_len_prefixed_payload_len_with_flags(payload_len, effective_layout_flags())
}
/// Number of bytes used to encode a sequence length prefix for `value`.
///
/// Sequence counts are a fixed 8-byte `u64` in minor-0 layouts and a varint in
/// the dense layout.
pub fn seq_len_prefix_len(value: usize) -> usize {
    seq_len_prefix_len_with_flags(value, effective_layout_flags())
}
/// Number of bytes of a sequence count for `value` under an explicit layout code.
#[doc(hidden)]
pub fn seq_len_prefix_len_with_flags(value: usize, flags: u8) -> usize {
    if is_dense_layout_code(flags) {
        varint_encoded_len(value as u64)
    } else {
        8
    }
}
/// Number of bytes used to encode a compact varint length prefix.
pub fn varint_len_prefix_len(value: usize) -> usize {
    varint_encoded_len(value as u64)
}
#[inline]
/// Return the set of Norito header layout flags supported by this build.
///
/// Only [`header_flags::COMPACT_LEN`] may be set in a v1 header. A flag byte of
/// `0x00` selects fixed-width (8-byte) per-value length prefixes; every other
/// bit is reserved, rejected by decoders and never emitted.
pub const fn supported_header_flags() -> u8 {
    header_flags::COMPACT_LEN
}
#[inline]
/// Validate that a Norito header flag byte uses only supported v1 layout bits.
pub fn validate_header_flags(flags: u8) -> Result<(), Error> {
    if flags & !supported_header_flags() != 0 {
        return Err(Error::UnsupportedFeature("layout flag"));
    }
    Ok(())
}
/// Return the default v1 encode layout flags.
///
/// The v1 minor byte remains fixed at [`VERSION_MINOR`]; payloads advertise layout selections
/// through header flags. Compact per-value lengths are the default because they reduce wire size
/// without changing collection offsets or sequence length headers.
#[inline]
pub const fn default_encode_flags() -> u8 {
    header_flags::COMPACT_LEN
}
/// The payload installed for the current thread's decoders.
///
/// `base` and `len` describe a byte slice borrowed by the [`PayloadCtxGuard`]
/// that installed this state. Guards are crate-private, never leaked and
/// dropped in LIFO order, and the public installers ([`with_payload_ctx`] and
/// its variants) are closure-scoped, so a state is never observable after the
/// borrow of its slice ends. See [`PayloadCtxState::bytes_from`] for how a
/// marker's lifetime bounds the bytes handed out of this state.
#[derive(Clone, Copy)]
struct PayloadCtxState {
    base: *const u8,
    len: usize,
    schema: Option<[u8; 16]>,
    max_access: usize,
    flags: u8,
    flags_active: bool,
}
// Decode context managed per-thread; set based on header flags.
/// Explicit layout flags of the current thread and whether they are in force.
#[derive(Clone, Copy)]
struct DecodeFlags {
    flags: u8,
    active: bool,
}
/// Decoder state and the marker for the active encoder on this thread.
///
/// One thread-local holds every cell, so decoding a field reaches all of its
/// state through a single lookup instead of one lookup per guard. The cells
/// keep their individual save/restore discipline; only their storage is shared.
struct DecodeTls {
    // Framing borrows the layout, budget and marker in one TLS lookup.
    encode: Cell<EncodeContext>,
    flags: Cell<DecodeFlags>,
    payload: Cell<Option<PayloadCtxState>>,
    boundary: Cell<FieldDecodeBoundary>,
    nesting_depth: Cell<usize>,
    budget: Cell<*const budget_scope::ScopeNode<'static>>,
    panic_depth: Cell<u32>,
}
thread_local! {
    static DECODE: DecodeTls = const {
        DecodeTls {
            encode: Cell::new(EncodeContext { active: false, compact_len_used: false }),
            flags: Cell::new(DecodeFlags {
                flags: 0,
                active: false,
            }),
            payload: Cell::new(None),
            boundary: Cell::new(FieldDecodeBoundary::Canonical),
            nesting_depth: Cell::new(0),
            budget: Cell::new(core::ptr::null()),
            panic_depth: Cell::new(0),
        }
    };
}
/// One cell of [`DECODE`], with the access shape of a thread-local key.
pub(crate) struct DecodeCell<T: 'static>(fn(&DecodeTls) -> &Cell<T>);
impl<T: 'static> DecodeCell<T> {
    #[inline]
    pub(crate) fn with<R>(&'static self, body: impl FnOnce(&Cell<T>) -> R) -> R {
        DECODE.with(|tls| body((self.0)(tls)))
    }
    #[inline]
    fn get(&'static self) -> T
    where
        T: Copy,
    {
        self.with(Cell::get)
    }
    #[inline]
    fn set(&'static self, value: T) {
        self.with(|cell| cell.set(value));
    }
}
static DECODE_FLAGS: DecodeCell<DecodeFlags> = DecodeCell(|tls| &tls.flags);
static DECODE_PAYLOAD_CTX: DecodeCell<Option<PayloadCtxState>> = DecodeCell(|tls| &tls.payload);
static FIELD_DECODE_BOUNDARY: DecodeCell<FieldDecodeBoundary> = DecodeCell(|tls| &tls.boundary);
static DECODE_NESTING_DEPTH: DecodeCell<usize> = DecodeCell(|tls| &tls.nesting_depth);
/// Depth of nested decodes whose panics are reported as decode errors.
pub(crate) static DECODE_PANIC_DEPTH: DecodeCell<u32> = DecodeCell(|tls| &tls.panic_depth);

impl PayloadCtxState {
    /// Extend this payload's recorded access by what a nested payload read.
    #[inline]
    fn absorb_nested_access(&mut self, base: *const u8, len: usize, accessed: usize) {
        if accessed == 0 {
            return;
        }
        let (nested, own) = (base.addr(), self.base.addr());
        if nested == own && len == self.len {
            if accessed > self.max_access {
                self.max_access = accessed;
            }
        } else if nested >= own && nested - own < self.len {
            let end = (nested - own).saturating_add(accessed);
            if end > self.max_access {
                self.max_access = self.len.min(end);
            }
        }
    }
    /// Offset of `archived` in this payload.
    ///
    /// `None` means the marker came from an empty slice: such markers share one
    /// dangling address that never locates bytes. A marker outside
    /// `base..=base + len` is refused.
    #[inline]
    fn marker_offset<A: ?Sized>(&self, archived: &Archived<A>) -> Result<Option<usize>, Error> {
        let address = core::ptr::from_ref(archived).addr();
        if address == empty_marker_ptr().addr() {
            return Ok(None);
        }
        match address.checked_sub(self.base.addr()) {
            Some(offset) if offset <= self.len => Ok(Some(offset)),
            _ => Err(Error::LengthMismatch),
        }
    }
    /// Borrow this payload from `archived` to its end, for the marker's lifetime.
    ///
    /// Soundness rests on three invariants kept by this module:
    /// - this state's slice is live and borrowed while the state is installed
    ///   (see [`PayloadCtxState`]);
    /// - a marker is created only from a borrowed byte slice: at the address of
    ///   its first byte for a non-empty slice, at the shared empty-marker
    ///   address otherwise ([`borrowed_archived_marker`]). Markers cannot be
    ///   constructed, copied or moved by value;
    /// - so a marker at offset `< len` lies strictly inside both its own source
    ///   slice and this one. Two live allocations never overlap, so both slices
    ///   belong to one allocation, and the marker's borrow freezes that
    ///   allocation's owner for `'a`: safe code can neither free nor mutate any
    ///   byte of it while the marker lives, including the bytes past the
    ///   marker's own source slice that this function returns.
    ///
    /// A marker at offset `len` yields an empty slice, and so does an
    /// empty-source marker, so neither can reach bytes of an adjacent buffer.
    #[inline]
    fn bytes_from<'a, A: ?Sized>(&self, archived: &'a Archived<A>) -> Result<&'a [u8], Error> {
        let Some(offset) = self.marker_offset(archived)? else {
            return Ok(&[]);
        };
        // SAFETY: `offset <= len` and `base..base + len` is the installed,
        // live slice, so the range is in bounds; the method documentation
        // explains why the bytes stay valid and immutable for `'a`.
        Ok(unsafe { core::slice::from_raw_parts(self.base.add(offset), self.len - offset) })
    }
}
/// Payload context and layout flags displaced by one installed payload.
struct PayloadFrame {
    previous: Option<PayloadCtxState>,
    previous_flags: Option<DecodeFlags>,
}
impl DecodeTls {
    /// Layout flags in force: an explicit selection, else the payload's own.
    #[inline]
    fn effective_flags(&self) -> Option<u8> {
        let explicit = self.flags.get();
        if explicit.active {
            Some(explicit.flags)
        } else {
            self.payload
                .get()
                .and_then(|state| state.flags_active.then_some(state.flags))
        }
    }
    /// Select `flags` as the explicit layout, returning the displaced selection.
    #[inline]
    fn select_flags(&self, flags: u8) -> DecodeFlags {
        #[cfg(debug_assertions)]
        if crate::debug_trace_enabled() {
            eprintln!("DecodeFlagsGuard::enter flags=0x{flags:02x}");
        }
        self.flags.replace(DecodeFlags {
            flags: sanitize_layout_code(flags),
            active: true,
        })
    }
    /// Install `bytes` as the active payload, keeping the active schema.
    ///
    /// An explicit layout selection is authoritative over a restored outer
    /// payload, so nested field decoders never revert to stale layout flags.
    #[inline]
    fn enter_inherited_payload(&self, bytes: &[u8], logical_len: usize) -> PayloadFrame {
        let schema = self.payload.get().and_then(|state| state.schema);
        self.enter_payload(bytes, logical_len, schema, self.effective_flags())
    }
    /// Install `bytes` as the active payload. `flags`, when given and not
    /// already the explicit selection, become it until the frame is left.
    #[inline]
    fn enter_payload(
        &self,
        bytes: &[u8],
        logical_len: usize,
        schema: Option<[u8; 16]>,
        flags: Option<u8>,
    ) -> PayloadFrame {
        let previous = self.payload.replace(Some(PayloadCtxState {
            base: bytes.as_ptr(),
            len: logical_len.min(bytes.len()),
            schema,
            max_access: 0,
            flags: flags.unwrap_or(0),
            flags_active: flags.is_some(),
        }));
        let previous_flags = flags
            .filter(|flags| {
                let explicit = self.flags.get();
                !explicit.active || explicit.flags != *flags
            })
            .map(|flags| self.select_flags(flags));
        PayloadFrame {
            previous,
            previous_flags,
        }
    }
    /// Restore the payload displaced by `frame`, widening its recorded access
    /// by whatever the nested payload read inside it.
    #[inline]
    fn leave_payload(&self, frame: &PayloadFrame) {
        // Restore the layout selection before reconciling the payload stack.
        if let Some(previous_flags) = frame.previous_flags {
            self.flags.set(previous_flags);
        }
        let restored = match (frame.previous, self.payload.take()) {
            (Some(mut merged), Some(nested)) => {
                merged.absorb_nested_access(nested.base, nested.len, nested.max_access);
                Some(merged)
            }
            (previous, _) => previous,
        };
        self.payload.set(restored);
    }
    /// Widen the active payload's recorded access by `accessed` bytes read
    /// from a nested payload at `base`, exactly as leaving that payload does.
    #[inline]
    fn absorb_nested_access(&self, base: *const u8, len: usize, accessed: usize) {
        if let Some(mut state) = self.payload.get() {
            state.absorb_nested_access(base, len, accessed);
            self.payload.set(Some(state));
        }
    }
    /// Record that `len` bytes at `ptr` of the active payload were read.
    #[inline]
    fn record_access(&self, ptr: *const u8, len: usize) {
        if len == 0 {
            return;
        }
        let Some(mut state) = self.payload.get() else {
            return;
        };
        let Some(offset) = ptr.addr().checked_sub(state.base.addr()) else {
            return;
        };
        let end = offset.saturating_add(len);
        // A read past the payload end marks the whole payload as consumed.
        let reached = if end > state.len {
            state.len
        } else if end > state.max_access {
            end
        } else {
            return;
        };
        state.max_access = reached;
        self.payload.set(Some(state));
    }
    /// The active payload from `archived` to its end; see [`payload_slice`].
    #[inline]
    fn payload_from<'a, A: ?Sized>(&self, archived: &'a Archived<A>) -> Result<&'a [u8], Error> {
        let Some(state) = self.payload.get() else {
            return Err(Error::MissingPayloadContext);
        };
        state.bytes_from(archived)
    }
    /// Exactly `len` bytes of the active payload at `archived`, recorded as
    /// read; see [`payload_range`].
    #[inline]
    fn payload_range<'a, A: ?Sized>(
        &self,
        archived: &'a Archived<A>,
        len: usize,
    ) -> Result<&'a [u8], Error> {
        let Some(mut state) = self.payload.get() else {
            return Err(Error::MissingPayloadContext);
        };
        // An empty-source marker yields an empty tail, so it locates no bytes.
        let tail = state.bytes_from(archived)?;
        let Some(bytes) = tail.get(..len) else {
            return Err(Error::LengthMismatch);
        };
        if len != 0 {
            let end = tail.as_ptr().addr() - state.base.addr() + len;
            if end > state.max_access {
                state.max_access = end;
                self.payload.set(Some(state));
            }
        }
        Ok(bytes)
    }
    /// Tightest stateless budget limits of this thread's active scopes.
    #[inline]
    fn tightest_limits(&self) -> budget_scope::TightestLimits {
        budget_scope::tightest_limits_of(self.budget.get())
    }
    /// Check a field body against every active layer's per-field ceiling.
    #[inline]
    fn check_field_length(&self, length: u64) -> Result<(), Error> {
        if length <= self.tightest_limits().field_bytes {
            return Ok(());
        }
        refuse_decode_field_length(length)
    }
    /// Enter one nested value, returning the depth to restore on exit.
    #[inline]
    fn enter_depth(&self) -> Result<usize, Error> {
        let previous = self.nesting_depth.get();
        let depth = match previous.checked_add(1) {
            Some(depth) if depth <= self.tightest_limits().depth_ceiling => depth,
            // The ordered walk reports the refusing layer or the overflow.
            _ => checked_decode_depth(1)?,
        };
        self.nesting_depth.set(depth);
        Ok(previous)
    }
}
/// Encode-pass state: whether a pass is active and whether it emitted a
/// compact length. One cell, so recording a prefix is a single lookup.
#[derive(Clone, Copy)]
struct EncodeContext {
    active: bool,
    compact_len_used: bool,
}
thread_local! {
    static ENCODE_VALUE_NESTING_DEPTH: Cell<usize> = const { Cell::new(0) };
}
#[derive(Debug, Default)]
struct DecodeBudgetCounters {
    attempt: AtomicU64,
    total_elements: AtomicU64,
    total_allocated_bytes: AtomicU64,
}
#[derive(Clone)]
struct DecodeBudgetLayer {
    limits: DecodeLimits,
    counters: CounterOwner,
}
impl DecodeBudgetLayer {
    fn new(limits: DecodeLimits) -> Self {
        let layer = Self {
            limits,
            counters: CounterOwner::Owned(Arc::new(DecodeBudgetCounters::default())),
        };
        decode_attempt::note_fresh_budget(&layer.counters);
        layer
    }
}
#[derive(Clone)]
struct ActiveDecodeBudgetLayer {
    budget: DecodeBudgetLayer,
    base_depth: usize,
}
/// Cloneable cumulative codec accounting context for synchronous physical work.
/// The context owns one original layer; cloning shares its cumulative counters
/// without allocating a one-element collection. Active scope layers borrow stack
/// nodes; the shared counter control remains an independent owned allocation.
/// Limits provide accounting only: an actual execution or query owner must separately
/// admit and retain the physical source, graph, destination and counter backing.
#[derive(Clone)]
pub struct DecodeBudgetContext {
    layer: ActiveDecodeBudgetLayer,
    depth: usize,
}
impl DecodeBudgetContext {
    /// Create cumulative accounting without granting physical allocation authority.
    /// Physical producers fund the original counter control with [`Self::try_new_owned`]
    /// or [`Self::from_reservation`].
    pub fn new(limits: DecodeLimits) -> Self {
        let depth = DECODE_NESTING_DEPTH.with(Cell::get);
        Self {
            layer: ActiveDecodeBudgetLayer {
                budget: DecodeBudgetLayer::new(limits),
                base_depth: depth,
            },
            depth,
        }
    }

    /// Exact native shared-counter layout required by an owned context.
    pub fn allocation_layout() -> Layout {
        iroha_allocation::ChargedShared::<DecodeBudgetCounters>::allocation_layout()
    }

    /// Admit the original cumulative counter backing before allocating it.
    /// Clones retain the same physical pool and counters; they grant no new credit.
    ///
    /// # Errors
    /// Refuses when the original pool cannot own the counter layout or allocation fails.
    pub fn try_new_owned(
        limits: DecodeLimits,
        pool: &iroha_allocation::AllocationBudget,
    ) -> Result<Self, Error> {
        let layout = Self::allocation_layout();
        let refused = || Error::AllocationFailed {
            bytes: limit_to_u64(layout.size()),
        };
        let mut reservation = pool.try_reserve(layout).map_err(|_| refused())?;
        Self::from_reservation(limits, &mut reservation).map_err(|_| refused())
    }

    /// Construct the cumulative counter backing from its original prepaid reservation.
    /// No new pool admission occurs. Clones retain the same counters and physical charge.
    ///
    /// # Errors
    /// A short original remainder is unchanged and returns its exact typed shortage.
    /// Physical allocation refusal refunds only the split control charge; the unused
    /// remainder stays with the original reservation.
    pub fn from_reservation(
        limits: DecodeLimits,
        reservation: &mut iroha_allocation::AllocationReservation,
    ) -> Result<Self, iroha_allocation::PrepaidSharedError> {
        let counters = iroha_allocation::ChargedShared::from_reservation(
            DecodeBudgetCounters::default(),
            reservation,
        )
        .map_err(|(_, error)| error)?;
        let counters = CounterOwner::Prepared(counters);
        decode_attempt::note_fresh_budget(&counters);
        let depth = DECODE_NESTING_DEPTH.with(Cell::get);
        Ok(Self {
            layer: ActiveDecodeBudgetLayer {
                budget: DecodeBudgetLayer { limits, counters },
                base_depth: depth,
            },
            depth,
        })
    }

    /// Borrow the same cumulative counters with a stricter enclosing-depth view.
    /// No counter or physical owner is allocated, reset, or replaced. The prefix
    /// represents enclosing fields already traversed by a caller's borrowed parser.
    ///
    /// # Errors
    /// Refuses overflow or a prefix exceeding either original or caller depth limit.
    #[doc(hidden)]
    pub fn with_enclosing_depth(&self, prefix: usize, maximum: usize) -> Result<Self, Error> {
        let limits = self.layer.budget.limits;
        let maximum = maximum.min(limits.max_nesting_depth());
        let depth = self
            .depth
            .checked_add(prefix)
            .ok_or_else(|| Error::LengthMismatch)?;
        if depth.saturating_sub(self.layer.base_depth) > maximum {
            return Err(Error::NestingDepthExceeded {
                depth,
                limit: maximum,
                context: "decode budget",
            });
        }
        let mut view = self.clone();
        view.depth = depth;
        view.layer.budget.limits = DecodeLimits::new(
            limits.max_sequence_elements(),
            limits.max_field_bytes(),
            limits.max_total_elements(),
            limits.max_total_allocated_bytes(),
            maximum,
        );
        Ok(view)
    }

    /// Cumulative native allocation charges retained across all scopes and clones.
    pub fn consumed_allocated_bytes(&self) -> u64 {
        self.layer
            .budget
            .counters
            .total_allocated_bytes
            .load(Ordering::Relaxed)
    }

    /// Charge this thread's active scopes with everything charged to this context.
    ///
    /// For work run on other threads under limits from [`active_decode_limits_remaining`].
    /// It charges every active layer or none, unless another thread charges those layers
    /// at the same moment, which can only charge too much.
    ///
    /// # Errors
    /// An active layer cannot absorb the charges, so the caller can redo the work under
    /// its own scopes and get their exact refusal.
    #[doc(hidden)]
    pub fn charge_to_active(&self) -> Result<(), Error> {
        let counters = &self.layer.budget.counters;
        let elements = counters.total_elements.load(Ordering::Relaxed);
        let allocated = counters.total_allocated_bytes.load(Ordering::Relaxed);
        budget_scope::with_active(|layers| {
            for layer in layers.iter() {
                let limits = layer.budget.limits;
                let total = layer.budget.counters.total_elements.load(Ordering::Relaxed);
                let attempted = total.saturating_add(elements);
                let limit = limit_to_u64(limits.max_total_elements());
                if attempted > limit {
                    return Err(Error::TotalElementsExceeded { attempted, limit });
                }
                let total = layer
                    .budget
                    .counters
                    .total_allocated_bytes
                    .load(Ordering::Relaxed);
                let attempted = total.saturating_add(allocated);
                let limit = limit_to_u64(limits.max_total_allocated_bytes());
                if attempted > limit {
                    return Err(Error::TotalAllocationExceeded { attempted, limit });
                }
            }
            for layer in layers.iter() {
                let counters = &layer.budget.counters;
                counters
                    .total_elements
                    .fetch_add(elements, Ordering::Relaxed);
                counters
                    .total_allocated_bytes
                    .fetch_add(allocated, Ordering::Relaxed);
            }
            Ok(())
        })
    }
}
impl DecodeBudgetContext {
    /// Install this original context only for a synchronous physical operation.
    /// Prior thread state is restored on return and unwind; no guard escapes the closure.
    pub fn with<R>(&self, body: impl FnOnce() -> R) -> R {
        budget_scope::with_layers(core::slice::from_ref(&self.layer), self.depth, body)
    }
}
pub(crate) fn with_optional_decode_budget<R>(
    context: Option<&DecodeBudgetContext>,
    body: impl FnOnce() -> R,
) -> R {
    match context {
        Some(context) => context.with(body),
        None => body(),
    }
}
/// Return whether the current thread is inside at least one decode-limit scope.
#[inline]
#[doc(hidden)]
pub fn decode_limits_active() -> bool {
    budget_scope::with_active(|layers| !layers.is_empty())
}
/// Whether a canonical frame must preserve an enclosing decode or encode work charge.
#[cfg(feature = "compression")]
#[inline]
pub(crate) fn frame_accounting_active() -> bool {
    decode_limits_active() || encode_work::thread_accounting_active()
}
/// What this thread's active decode scopes still allow, as limits for one fresh budget.
///
/// Each member is the tightest across all active layers, and the cumulative members are
/// what remains after each layer's charges so far. Work on other threads under a budget
/// with these limits stays inside every layer; [`DecodeBudgetContext::charge_to_active`]
/// then moves its charges to them. `None` when no scope is active.
#[doc(hidden)]
#[must_use]
pub fn active_decode_limits_remaining() -> Option<DecodeLimits> {
    let depth = DECODE_NESTING_DEPTH.with(Cell::get);
    budget_scope::with_active(|layers| {
        let mut remaining: Option<DecodeLimits> = None;
        for layer in layers.iter() {
            let limits = layer.budget.limits;
            let counters = &layer.budget.counters;
            let left = |limit: usize, charged: u64| {
                limit.saturating_sub(usize::try_from(charged).unwrap_or(usize::MAX))
            };
            let elements = left(
                limits.max_total_elements(),
                counters.total_elements.load(Ordering::Relaxed),
            );
            let allocated = left(
                limits.max_total_allocated_bytes(),
                counters.total_allocated_bytes.load(Ordering::Relaxed),
            );
            let nesting = limits
                .max_nesting_depth()
                .saturating_sub(depth.saturating_sub(layer.base_depth));
            remaining = Some(remaining.map_or(
                DecodeLimits::new(
                    limits.max_sequence_elements(),
                    limits.max_field_bytes(),
                    elements,
                    allocated,
                    nesting,
                ),
                |tightest| {
                    DecodeLimits::new(
                        tightest
                            .max_sequence_elements()
                            .min(limits.max_sequence_elements()),
                        tightest.max_field_bytes().min(limits.max_field_bytes()),
                        tightest.max_total_elements().min(elements),
                        tightest.max_total_allocated_bytes().min(allocated),
                        tightest.max_nesting_depth().min(nesting),
                    )
                },
            ));
        }
        remaining
    })
}
/// Check whether an original decoder error names a still-active resource ceiling.
///
/// Call this after the inner decoder's scopes have unwound and before projecting the error.
/// A wider surviving scope cannot claim an inner format limit. A validated slice above this
/// node's configured ceiling is local even without an enclosing scope. An unverified stream
/// declaration and canonical nesting limits are format errors. A narrower caller's decode-budget
/// depth is local only while that exact ceiling survives. This does not supply an allocation-pool
/// owner or a release notification.
#[doc(hidden)]
pub fn decode_error_matches_active_limits(error: &Error) -> bool {
    if matches!(error, Error::ConfiguredArchiveLimit(_)) {
        return true;
    }
    if let Error::ScopedDecodeResource(origin) = error {
        return origin.matches_enclosing_scope();
    }
    budget_scope::with_active(|layers| {
        layers.iter().any(|layer| {
            let limits = layer.budget.limits;
            match error {
                Error::SequenceLengthExceeded { length, limit } => {
                    length > limit && *limit == limit_to_u64(limits.max_sequence_elements())
                }
                Error::FieldLengthExceeded { length, limit } => {
                    length > limit && *limit == limit_to_u64(limits.max_field_bytes())
                }
                Error::TotalElementsExceeded { attempted, limit } => {
                    attempted > limit && *limit == limit_to_u64(limits.max_total_elements())
                }
                Error::TotalAllocationExceeded { attempted, limit } => {
                    attempted > limit && *limit == limit_to_u64(limits.max_total_allocated_bytes())
                }
                Error::NestingDepthExceeded {
                    depth,
                    limit,
                    context,
                } => {
                    *context == "decode budget"
                        && depth > limit
                        && *limit < MAX_VALUE_NESTING_DEPTH
                        && *limit == limits.max_nesting_depth()
                }
                _ => false,
            }
        })
    })
}
#[inline]
fn limit_to_u64(limit: usize) -> u64 {
    u64::try_from(limit).unwrap_or(u64::MAX)
}
/// The total [`charge_atomic_budget`] would report refusing `amount`, without charging it.
fn uncharged_refusal(counter: &AtomicU64, amount: u64, limit: u64) -> Option<u64> {
    let current = counter.load(Ordering::Relaxed);
    current
        .checked_add(amount)
        .is_none_or(|next| next > limit)
        .then(|| current.saturating_add(amount))
}
fn charge_atomic_budget(counter: &AtomicU64, amount: u64, limit: u64) -> Result<u64, u64> {
    // A zero charge linearizes at the same relaxed read. Still test this
    // layer's limit, without contending for a write to an unchanged counter.
    if amount == 0 {
        let current = counter.load(Ordering::Relaxed);
        return if current <= limit {
            Ok(current)
        } else {
            Err(current)
        };
    }
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(amount).filter(|next| *next <= limit)
        })
        .map(|previous| previous.saturating_add(amount))
        .map_err(|current| current.saturating_add(amount))
}
/// Check a nested decode's peak against every active original budget layer.
///
/// Returns the absolute peak without advancing the current depth or consuming counters.
/// JSON can preflight a complete structure while ordinary field guards commit one level.
pub(crate) fn checked_decode_depth(additional_depth: usize) -> Result<usize, Error> {
    let depth = DECODE_NESTING_DEPTH
        .with(Cell::get)
        .checked_add(additional_depth)
        .ok_or_else(|| Error::NestingDepthExceeded {
            depth: usize::MAX,
            limit: usize::MAX,
            context: "decode budget",
        })?;
    // Every layer admits a depth within the chain's ceiling; only a depth
    // beyond it needs the ordered walk that names the refusing layer.
    if depth <= budget_scope::tightest_limits().depth_ceiling {
        return Ok(depth);
    }
    budget_scope::with_active(|layers| {
        let refusal = |layer: &ActiveDecodeBudgetLayer| {
            let relative_depth = depth.saturating_sub(layer.base_depth);
            let limit = layer.budget.limits.max_nesting_depth();
            (relative_depth > limit).then_some(Error::NestingDepthExceeded {
                depth: relative_depth,
                limit,
                context: "decode budget",
            })
        };
        for (index, layer) in decode_attempt::layers_in_order(layers) {
            if let Some(error) = refusal(layer) {
                return Err(decode_attempt::walk_refusal(
                    layers,
                    index,
                    &layer.budget.counters,
                    error,
                    refusal,
                ));
            }
        }
        Ok(())
    })?;
    Ok(depth)
}
/// Guard representing one nested length-delimited value decode.
pub(crate) struct DecodeDepthGuard {
    previous_depth: usize,
    _not_send: PhantomData<Rc<()>>,
}
impl DecodeDepthGuard {
    pub(crate) fn enter() -> Result<Self, Error> {
        let previous_depth = DECODE_NESTING_DEPTH.with(Cell::get);
        let depth = checked_decode_depth(1)?;
        DECODE_NESTING_DEPTH.with(|slot| slot.set(depth));
        Ok(Self {
            previous_depth,
            _not_send: PhantomData,
        })
    }
}
impl Drop for DecodeDepthGuard {
    fn drop(&mut self) {
        DECODE_NESTING_DEPTH.with(|slot| slot.set(self.previous_depth));
    }
}
/// Run one schema-directed nested value decode under the original depth budgets.
///
/// Dynamic codecs use this scope for containers whose shape comes from an authenticated
/// schema instead of a Rust type. It neither resets counters nor supplies allocation or
/// schema authority. Ordinary typed field decoders already enter their own depth scope.
///
/// # Errors
/// Returns the original enclosing depth refusal or the decoder's unchanged error.
pub fn with_decode_depth_scope<T>(decode: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let _depth = DecodeDepthGuard::enter()?;
    decode()
}
/// Guard one nested encode or encoded-length operation.
///
/// Derive-generated implementations enter this guard before evaluating fields. This makes
/// recursive owned values fail with a typed error before Rust exhausts the native stack.
#[doc(hidden)]
pub struct EncodeValueDepthGuard {
    previous_depth: usize,
    _work: encode_work::ValueGuard,
}
impl EncodeValueDepthGuard {
    /// Enter one value level in the current encode operation.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NestingDepthExceeded`] when the canonical nesting ceiling is exceeded.
    pub fn enter() -> Result<Self, Error> {
        let work = encode_work::ValueGuard::enter()?;
        let previous_depth = ENCODE_VALUE_NESTING_DEPTH.with(|slot| {
            let previous_depth = slot.get();
            let depth = previous_depth.saturating_add(1);
            if depth > MAX_VALUE_NESTING_DEPTH {
                return Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_VALUE_NESTING_DEPTH,
                    context: "encode budget",
                });
            }
            slot.set(depth);
            Ok(previous_depth)
        })?;
        Ok(Self {
            previous_depth,
            _work: work,
        })
    }
}
impl Drop for EncodeValueDepthGuard {
    fn drop(&mut self) {
        ENCODE_VALUE_NESTING_DEPTH.with(|slot| slot.set(self.previous_depth));
    }
}

/// Whether a canonical writer is outside all nested value guards.
/// This alone does not exclude decode budgets or encode work meters.
#[doc(hidden)]
pub fn at_encode_value_root() -> bool {
    ENCODE_VALUE_NESTING_DEPTH.get() == 0
}

/// Whether replacing an entire top-level encoding would leave codec budgets
/// and nesting checks unchanged. The caller must still prove the same layout,
/// bytes, error behavior and any independent allocation limits.
#[doc(hidden)]
pub fn unmetered_encode_root() -> bool {
    at_encode_value_root() && !encode_work::thread_accounting_active() && !decode_limits_active()
}

/// Run a decode operation with limits scoped to the current thread.
///
/// Nested scopes compose by taking the stricter limit, so a decoder invoked by an already-bounded
/// decoder cannot raise the outer sequence limit. The prior scope is restored even when `decode`
/// returns an error or unwinds. Decoding must complete before the closure returns; a lazy decoder
/// returned from the closure does not retain the scope.
///
/// # Errors
///
/// Returns an error produced by `decode`, or a resource-limit error when the
/// decode exceeds any member of `limits`.
pub fn with_decode_limits<T>(
    limits: DecodeLimits,
    decode: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_decode_limits_scope(limits, decode)
}
/// Run an operation under decode limits without constraining its return type.
///
/// This is the scope primitive for versioned or layered codecs whose public
/// error type wraps [`Error`]. Every nested Norito decoder on the current
/// thread still observes `limits`; the caller retains its exact outer result
/// and error type. The closure must finish decoding before it returns.
pub fn with_decode_limits_scope<T>(limits: DecodeLimits, decode: impl FnOnce() -> T) -> T {
    DecodeBudgetContext::new(limits).with(decode)
}
#[inline]
pub(crate) fn enforce_decode_sequence_length(length: u64) -> Result<(), Error> {
    budget_scope::with_active(|layers| {
        if layers.is_empty() {
            return Ok(());
        }
        // Only the per-sequence ceiling is stateless. A miss still walks
        // in protocol order before either cumulative counter can advance.
        if length > layers.sequence_ceiling() {
            refuse_decode_sequence_length(length)?;
        }
        for (index, layer) in decode_attempt::layers_in_order(layers) {
            let limit = limit_to_u64(layer.budget.limits.max_total_elements());
            if let Err(attempted) =
                charge_atomic_budget(&layer.budget.counters.total_elements, length, limit)
            {
                return Err(decode_attempt::walk_refusal(
                    layers,
                    index,
                    &layer.budget.counters,
                    Error::TotalElementsExceeded { attempted, limit },
                    |own| {
                        let limit = limit_to_u64(own.budget.limits.max_total_elements());
                        uncharged_refusal(&own.budget.counters.total_elements, length, limit)
                            .map(|attempted| Error::TotalElementsExceeded { attempted, limit })
                    },
                ));
            }
        }
        // Each element costs one unit of metadata. No decoder runs between
        // the two charges, so both observe the same active scope chain.
        reserve_allocation_in(layers, length)
    })
}
#[inline]
pub(crate) fn check_decode_sequence_length(length: u64) -> Result<(), Error> {
    if length <= budget_scope::tightest_limits().sequence_elements {
        return Ok(());
    }
    refuse_decode_sequence_length(length)
}
/// Ordered layer walk for a sequence length beyond the chain's tightest limit.
#[cold]
fn refuse_decode_sequence_length(length: u64) -> Result<(), Error> {
    budget_scope::with_active(|layers| {
        let refusal = |layer: &ActiveDecodeBudgetLayer| {
            let limit = limit_to_u64(layer.budget.limits.max_sequence_elements());
            (length > limit).then_some(Error::SequenceLengthExceeded { length, limit })
        };
        for (index, layer) in decode_attempt::layers_in_order(layers) {
            if let Some(error) = refusal(layer) {
                return Err(decode_attempt::walk_refusal(
                    layers,
                    index,
                    &layer.budget.counters,
                    error,
                    refusal,
                ));
            }
        }
        Ok(())
    })
}
#[inline]
pub(crate) fn enforce_decode_field_length(length: u64) -> Result<(), Error> {
    check_decode_field_length(length)?;
    reserve_decode_allocation_u64(length)
}
#[inline]
pub(crate) fn check_decode_field_length(length: u64) -> Result<(), Error> {
    if length <= budget_scope::tightest_limits().field_bytes {
        return Ok(());
    }
    refuse_decode_field_length(length)
}
/// Ordered layer walk for a field length beyond the chain's tightest limit.
#[cold]
fn refuse_decode_field_length(length: u64) -> Result<(), Error> {
    budget_scope::with_active(|layers| {
        let refusal = |layer: &ActiveDecodeBudgetLayer| {
            let limit = limit_to_u64(layer.budget.limits.max_field_bytes());
            (length > limit).then_some(Error::FieldLengthExceeded { length, limit })
        };
        for (index, layer) in decode_attempt::layers_in_order(layers) {
            if let Some(error) = refusal(layer) {
                return Err(decode_attempt::walk_refusal(
                    layers,
                    index,
                    &layer.budget.counters,
                    error,
                    refusal,
                ));
            }
        }
        Ok(())
    })
}
#[inline]
#[doc(hidden)]
pub fn reserve_decode_allocation(length: usize) -> Result<(), Error> {
    reserve_decode_allocation_u64(limit_to_u64(length))
}
/// Charge `units` one-byte allocations exactly as `units` sequential one-byte reservations.
///
/// When every active layer can absorb the whole run, one checked charge per layer yields the
/// same counters. Otherwise the units are charged one at a time, so a refusal reports the same
/// layer, attempted total and partially charged counters as the per-element sequence.
fn reserve_decode_allocation_units(units: usize) -> Result<(), Error> {
    let amount = limit_to_u64(units);
    let fits = budget_scope::with_active(|layers| {
        layers.iter().all(|layer| {
            let limit = limit_to_u64(layer.budget.limits.max_total_allocated_bytes());
            layer
                .budget
                .counters
                .total_allocated_bytes
                .load(Ordering::Relaxed)
                .checked_add(amount)
                .is_some_and(|next| next <= limit)
        })
    });
    if fits {
        return reserve_decode_allocation_u64(amount);
    }
    for _ in 0..units {
        reserve_decode_allocation_u64(1)?;
    }
    Ok(())
}
fn reserve_decode_allocation_u64(length: u64) -> Result<(), Error> {
    budget_scope::with_active(|layers| reserve_allocation_in(layers, length))
}
fn reserve_allocation_in(layers: budget_scope::BudgetLayers<'_>, length: u64) -> Result<(), Error> {
    if layers.is_empty() {
        return Ok(());
    }
    for (index, layer) in decode_attempt::layers_in_order(layers) {
        let limit = limit_to_u64(layer.budget.limits.max_total_allocated_bytes());
        if let Err(attempted) =
            charge_atomic_budget(&layer.budget.counters.total_allocated_bytes, length, limit)
        {
            return Err(decode_attempt::walk_refusal(
                layers,
                index,
                &layer.budget.counters,
                Error::TotalAllocationExceeded { attempted, limit },
                |own| {
                    let limit = limit_to_u64(own.budget.limits.max_total_allocated_bytes());
                    uncharged_refusal(&own.budget.counters.total_allocated_bytes, length, limit)
                        .map(|attempted| Error::TotalAllocationExceeded { attempted, limit })
                },
            ));
        }
    }
    Ok(())
}
pub(crate) struct EncodeContextGuard {
    previous: EncodeContext,
}
impl EncodeContextGuard {
    pub(crate) fn enter() -> Self {
        let previous = DECODE.with(|tls| {
            tls.encode.replace(EncodeContext {
                active: true,
                compact_len_used: false,
            })
        });
        Self { previous }
    }
}
impl Drop for EncodeContextGuard {
    fn drop(&mut self) {
        DECODE.with(|tls| tls.encode.set(self.previous));
    }
}
impl DecodeTls {
    #[inline]
    fn note_compact_len(&self) {
        // A nested serializer can open and close a separate pass. Read the
        // live marker at the original point of emission, never at entry.
        let mut state = self.encode.get();
        if state.active && !state.compact_len_used {
            state.compact_len_used = true;
            self.encode.set(state);
        }
        #[cfg(debug_assertions)]
        if crate::debug_trace_enabled() {
            eprintln!(
                "note_compact_len_emitted compact_len_used={}",
                state.compact_len_used
            );
        }
    }
}
/// Record that a compact length prefix was emitted in the current encode pass.
pub fn note_compact_len_emitted() {
    DECODE.with(DecodeTls::note_compact_len);
}
pub(crate) fn compact_len_used() -> bool {
    DECODE.with(|tls| tls.encode.get().compact_len_used)
}
#[inline]
pub(crate) fn finalized_encode_flags(base_flags: u8, compact_len_used: bool) -> u8 {
    debug_assert!(validate_layout_code(base_flags).is_ok());
    if is_dense_layout_code(base_flags) {
        // A dense header carries no flags; the code keeps naming the layout.
        return DENSE_LAYOUT_CODE;
    }
    if compact_len_used {
        base_flags | header_flags::COMPACT_LEN
    } else {
        base_flags & !header_flags::COMPACT_LEN
    }
}
// Thread-local payload context: base pointer, length, and optional schema hash.
thread_local! {
    static OWNED_VALUE_DECODE_DEPTH: Cell<usize> = const { Cell::new(0) };
}
struct OwnedValueDecodeDepthGuard;
impl OwnedValueDecodeDepthGuard {
    fn enter() -> Result<Self, Error> {
        OWNED_VALUE_DECODE_DEPTH.with(|depth| {
            let next = depth.get().saturating_add(1);
            if next > MAX_VALUE_NESTING_DEPTH {
                return Err(Error::NestingDepthExceeded {
                    depth: next,
                    limit: MAX_VALUE_NESTING_DEPTH,
                    context: "owned Norito value",
                });
            }
            depth.set(next);
            Ok(Self)
        })
    }
}
impl Drop for OwnedValueDecodeDepthGuard {
    fn drop(&mut self) {
        OWNED_VALUE_DECODE_DEPTH.with(|depth| {
            debug_assert!(depth.get() > 0, "owned-value decode depth underflow");
            depth.set(depth.get().saturating_sub(1));
        });
    }
}
/// Remove the payload context without restoring an outer one.
///
/// Clearing never exposes freed bytes: it only makes accessors report
/// [`Error::MissingPayloadContext`] until a guard restores its predecessor.
pub(crate) fn clear_payload_ctx() {
    DECODE_PAYLOAD_CTX.set(None);
}
/// Base address and length of the current thread's payload context, if any.
///
/// These are plain integers for diagnostics and state-restoration checks; they
/// carry no borrow. Read payload bytes only through [`payload_slice`] and
/// [`payload_range`], whose results are bounded by a marker's lifetime.
pub fn payload_ctx() -> Option<(usize, usize)> {
    payload_ctx_state().map(|state| (state.base.addr(), state.len))
}
fn payload_ctx_flags() -> Option<u8> {
    payload_ctx_state().and_then(|state| {
        if state.flags_active {
            Some(state.flags)
        } else {
            None
        }
    })
}

fn enter_field_codec_flags() -> Option<DecodeFlagsGuard> {
    if decode_flags_active() {
        return None;
    }
    let flags = payload_ctx_flags().unwrap_or_else(default_encode_flags);
    Some(DecodeFlagsGuard::enter(flags))
}

#[inline]
fn payload_ctx_state() -> Option<PayloadCtxState> {
    DECODE_PAYLOAD_CTX.get()
}
struct DecodeStateSnapshot {
    flags: u8,
    flags_active: bool,
    field_boundary: FieldDecodeBoundary,
    payload_ctx: Option<PayloadCtxState>,
}
impl DecodeStateSnapshot {
    fn capture() -> Self {
        Self {
            flags: get_decode_flags(),
            flags_active: decode_flags_active(),
            field_boundary: FIELD_DECODE_BOUNDARY.with(Cell::get),
            payload_ctx: payload_ctx_state(),
        }
    }
    fn restore(self) {
        set_decode_flags_raw(self.flags);
        set_decode_flags_active(self.flags_active);
        FIELD_DECODE_BOUNDARY.with(|slot| slot.set(self.field_boundary));
        // The captured context belongs to a guard that encloses this
        // snapshot's scope, so its slice is still borrowed.
        DECODE_PAYLOAD_CTX.set(self.payload_ctx);
    }
}
/// Run with fresh decoder state, restoring the caller's state on drop.
///
/// The guard is crate-private and dropped in LIFO order, so the payload context
/// it restores is still borrowed by the guard that installed it.
pub(crate) struct IsolatedDecodeGuard {
    snapshot: Option<DecodeStateSnapshot>,
}
impl IsolatedDecodeGuard {
    pub(crate) fn enter() -> Self {
        let snapshot = DecodeStateSnapshot::capture();
        reset_decode_state();
        FIELD_DECODE_BOUNDARY.with(|slot| slot.set(FieldDecodeBoundary::Canonical));
        Self {
            snapshot: Some(snapshot),
        }
    }
}
impl Drop for IsolatedDecodeGuard {
    fn drop(&mut self) {
        if let Some(snapshot) = self.snapshot.take() {
            snapshot.restore();
        }
    }
}
fn record_payload_access(ptr: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    DECODE.with(|tls| tls.record_access(ptr, len));
}
pub(crate) fn payload_ctx_max_access() -> Option<usize> {
    payload_ctx_state().map(|state| state.max_access)
}
fn record_slice_access(bytes: &[u8], len: usize) {
    let cap = bytes.len();
    let used = len.min(cap);
    if used == 0 {
        return;
    }
    record_payload_access(bytes.as_ptr(), used);
}
/// Record that `len` bytes of `bytes` were accessed while decoding within an active payload
/// context.
///
/// This is intended for custom `NoritoDeserialize` implementations that can validate full
/// consumption without re-encoding, allowing `decode_field_canonical` to skip its canonical byte
/// comparison fallback.
pub fn note_payload_access(bytes: &[u8], len: usize) {
    record_slice_access(bytes, len);
}
/// Run `decode` with `bytes` installed as the payload context.
///
/// The context keeps the schema and layout flags already in force. Markers
/// created from `bytes`, for example by [`archived_from_slice`], read through
/// [`payload_slice`] and [`payload_range`] while `decode` runs. The previous
/// context is restored when `decode` returns or unwinds.
///
/// Installation is closure-scoped on purpose: a context then never outlives
/// the borrow of `bytes`. A guard value could, by being leaked with
/// [`core::mem::forget`] or dropped out of order, and a stale context would let
/// a marker in a later allocation read past that allocation's end.
///
/// ```
/// use norito::core::{archived_from_slice, payload_slice, with_payload_ctx};
///
/// let bytes = 7_u32.to_le_bytes();
/// let archived = archived_from_slice::<u32>(&bytes).unwrap();
/// let tail = with_payload_ctx(&bytes, || payload_slice(archived.archived()));
/// assert_eq!(tail.unwrap(), &bytes);
/// ```
#[inline]
pub fn with_payload_ctx<R>(bytes: &[u8], decode: impl FnOnce() -> R) -> R {
    let _context = PayloadCtxGuard::enter(bytes);
    decode()
}
/// [`with_payload_ctx`] with `flags` selected as the explicit layout while
/// `decode` runs.
#[inline]
pub fn with_payload_ctx_flags<R>(bytes: &[u8], flags: u8, decode: impl FnOnce() -> R) -> R {
    let _context = PayloadCtxGuard::enter_with_flags(bytes, flags);
    decode()
}
/// [`with_payload_ctx`] carrying a typed header's frame `schema` and layout
/// `flags`, as decoding a validated frame installs them.
#[inline]
pub fn with_payload_ctx_schema_and_flags<R>(
    bytes: &[u8],
    schema: [u8; 16],
    flags: u8,
    decode: impl FnOnce() -> R,
) -> R {
    let _context = PayloadCtxGuard::enter_with_schema_and_flags(bytes, schema, flags);
    decode()
}
/// Borrow the active payload from `archived`'s position to its end.
///
/// The slice lives exactly as long as the marker. Markers are created only from
/// borrowed bytes, and a marker inside the active context belongs to that
/// context's allocation, so the bytes stay valid for the marker's lifetime
/// (`norito.md`, "Payload context and borrowed bytes", states the full
/// argument). A marker created
/// from an empty slice yields an empty slice. The bytes are not recorded as
/// read: decoders report consumption through [`note_payload_access`] or read
/// through [`payload_range`].
///
/// # Errors
///
/// [`Error::MissingPayloadContext`] without an active context, and
/// [`Error::LengthMismatch`] when the marker lies outside it.
///
/// A borrowed slice cannot outlive its buffer:
///
/// ```compile_fail
/// let dangling: &'static [u8] = {
///     let buffer = vec![1_u8, 2, 3];
///     norito::core::with_payload_ctx(&buffer, || {
///         let archived = norito::core::archived_from_slice::<u8>(&buffer).unwrap();
///         norito::core::payload_slice(archived.archived()).unwrap()
///     })
/// };
/// ```
#[inline]
pub fn payload_slice<T: ?Sized>(archived: &Archived<T>) -> Result<&[u8], Error> {
    DECODE.with(|tls| tls.payload_from(archived))
}
/// Borrow exactly `len` bytes of the active payload at `archived` and record
/// them as read.
///
/// The result has the marker's lifetime, as for [`payload_slice`]. A marker
/// created from an empty slice yields only the empty range.
///
/// # Errors
///
/// [`Error::MissingPayloadContext`] without an active context, and
/// [`Error::LengthMismatch`] when the range does not lie inside it.
#[inline]
pub fn payload_range<T: ?Sized>(archived: &Archived<T>, len: usize) -> Result<&[u8], Error> {
    DECODE.with(|tls| tls.payload_range(archived, len))
}
#[inline]
fn ensure_len_within_remaining(len: usize, remaining: usize) -> Result<(), Error> {
    if len > remaining {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}
#[cfg(test)]
#[inline]
fn btreemap_entry_slices<'a>(
    key_bytes: &'a [u8],
    value_bytes: &'a [u8],
    ks: usize,
    ke: usize,
    vs: usize,
    ve: usize,
    index: usize,
) -> Result<(&'a [u8], &'a [u8]), Error> {
    let Some(key_slice) = key_bytes.get(ks..ke) else {
        #[cfg(debug_assertions)]
        eprintln!(
            "norito: BTreeMap slice_oob key i={index} ks={ks} ke={ke} len={}",
            key_bytes.len()
        );
        return Err(Error::LengthMismatch);
    };
    let Some(value_slice) = value_bytes.get(vs..ve) else {
        #[cfg(debug_assertions)]
        eprintln!(
            "norito: BTreeMap slice_oob val i={index} vs={vs} ve={ve} len={}",
            value_bytes.len()
        );
        return Err(Error::LengthMismatch);
    };
    if crate::debug_trace_enabled() {
        eprintln!(
            "norito: BTreeMap entry[{index}] ks={ks} ke={ke} vs={vs} ve={ve} key_len={} val_len={}",
            key_slice.len(),
            value_slice.len()
        );
    }
    record_slice_access(key_slice, key_slice.len());
    record_slice_access(value_slice, value_slice.len());
    Ok((key_slice, value_slice))
}
/// Allocate a raw buffer for `layout` without invoking the process-wide OOM handler.
///
/// Returns a pair of `(ptr, needs_dealloc)` where `needs_dealloc` indicates whether
/// the pointer must be passed to `dealloc` when it is no longer needed.
#[inline]
unsafe fn alloc_checked(layout: Layout) -> Result<(*mut u8, bool), Error> {
    reserve_decode_allocation(layout.size())?;
    if layout.size() == 0 {
        let align = layout.align();
        // For ZSTs, return an arbitrary non-null pointer that satisfies the
        // required alignment so downstream casts remain well-formed.
        let ptr = align as *mut u8;
        debug_assert_eq!((ptr as usize) & (align - 1), 0);
        return Ok((ptr, false));
    }
    let ptr = unsafe { std::alloc::alloc(layout) };
    if ptr.is_null() {
        return Err(Error::AllocationFailed {
            bytes: limit_to_u64(layout.size()),
        });
    }
    Ok((ptr, true))
}
fn reserve_decode_sequence_storage<T>(capacity: usize) -> Result<usize, Error> {
    let bytes = capacity
        .checked_mul(core::mem::size_of::<T>())
        .ok_or_else(|| Error::LengthMismatch)?;
    reserve_decode_allocation(bytes)?;
    Ok(bytes)
}
fn try_decode_vec_with_capacity<T>(capacity: usize) -> Result<Vec<T>, Error> {
    let bytes = reserve_decode_sequence_storage::<T>(capacity)?;
    let mut values = Vec::new();
    values
        .try_reserve(capacity)
        .map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(bytes),
        })?;
    Ok(values)
}
/// Installs a payload context for as long as it lives; crate-private.
///
/// The guard borrows its slice for `'a`, so it cannot outlive the bytes, and
/// every use in this crate drops it in LIFO order and never leaks it. That is
/// what keeps installed contexts live (see [`PayloadCtxState`]). Code outside
/// the crate installs contexts through the closure-scoped
/// [`with_payload_ctx`] family instead: a public guard could be leaked with
/// [`core::mem::forget`] or dropped out of order, either of which would leave
/// a context installed after its bytes were freed.
pub(crate) struct PayloadCtxGuard<'a> {
    frame: PayloadFrame,
    _bytes: PhantomData<&'a [u8]>,
}
impl<'a> PayloadCtxGuard<'a> {
    fn install(bytes: &'a [u8], schema: Option<[u8; 16]>, flags: Option<u8>) -> Self {
        let frame = DECODE.with(|tls| tls.enter_payload(bytes, bytes.len(), schema, flags));
        PayloadCtxGuard {
            frame,
            _bytes: PhantomData,
        }
    }
    /// Install `bytes` with the schema and layout flags already in force.
    pub(crate) fn enter(bytes: &'a [u8]) -> Self {
        let frame = DECODE.with(|tls| tls.enter_inherited_payload(bytes, bytes.len()));
        PayloadCtxGuard {
            frame,
            _bytes: PhantomData,
        }
    }
    /// Install `bytes` with `flags` as the explicit layout selection.
    pub(crate) fn enter_with_flags(bytes: &'a [u8], flags: u8) -> Self {
        Self::install(bytes, None, Some(flags))
    }
    /// Install `bytes` with a typed header's schema and layout flags.
    pub(crate) fn enter_with_schema_and_flags(
        bytes: &'a [u8],
        schema: [u8; 16],
        flags: u8,
    ) -> Self {
        Self::install(bytes, Some(schema), Some(flags))
    }
}
impl Drop for PayloadCtxGuard<'_> {
    fn drop(&mut self) {
        DECODE.with(|tls| tls.leave_payload(&self.frame));
    }
}
/// Set decode flags for the current thread.
fn set_decode_flags_raw(flags: u8) {
    DECODE_FLAGS.with(|cell| {
        cell.set(DecodeFlags {
            flags: sanitize_layout_code(flags),
            ..cell.get()
        });
    });
}
fn set_decode_flags_active(active: bool) {
    DECODE_FLAGS.with(|cell| {
        cell.set(DecodeFlags {
            active,
            ..cell.get()
        });
    });
}
pub fn set_decode_flags(flags: u8) {
    DECODE_FLAGS.set(DecodeFlags {
        flags: sanitize_layout_code(flags),
        active: true,
    });
}
/// Get decode flags for the current thread.
pub fn get_decode_flags() -> u8 {
    DECODE_FLAGS.get().flags
}
pub(crate) fn decode_flags_active() -> bool {
    DECODE_FLAGS.get().active
}
/// RAII guard to restore previous decode flags.
pub struct DecodeFlagsGuard {
    previous: DecodeFlags,
}
impl DecodeFlagsGuard {
    pub fn enter(flags: u8) -> Self {
        let previous = DECODE.with(|tls| tls.select_flags(flags));
        Self { previous }
    }
}
impl Drop for DecodeFlagsGuard {
    fn drop(&mut self) {
        DECODE_FLAGS.set(self.previous);
    }
}
/// RAII guard that selects a [`WireLayout`] for encoding and bare decoding.
///
/// Frame writers emit the selected layout's header; bare payload encoders and
/// decoders use its length, count, tag and byte-array rules. The previous
/// selection is restored on drop.
pub struct WireLayoutGuard {
    _flags: DecodeFlagsGuard,
}
impl WireLayoutGuard {
    /// Select `layout` until the guard is dropped.
    #[must_use]
    pub fn enter(layout: WireLayout) -> Self {
        Self {
            _flags: DecodeFlagsGuard::enter(layout.code()),
        }
    }
}
/// The layout currently in force: an explicit selection, else the active
/// payload's own, else the default compact layout.
#[must_use]
pub fn effective_layout() -> WireLayout {
    WireLayout::from_code(effective_layout_flags())
}
/// Whether the dense layout is currently in force.
#[inline]
#[must_use]
pub fn dense_layout_active() -> bool {
    is_dense_layout_code(effective_layout_flags())
}
/// Convenience: reset both decode flags and payload context.
///
/// Useful in tests or when switching between payloads with different negotiated layouts in the same
/// thread. This deliberately does not clear an active [`DecodeLimits`] scope; payload code must not
/// be able to erase its caller's allocation boundary.
pub fn reset_decode_state() {
    set_decode_flags_raw(0);
    set_decode_flags_active(false);
    clear_payload_ctx();
}
/// Refuse header `flags` that differ from an explicit layout selection in force.
fn check_active_header_flags(flags: u8) -> Result<(), Error> {
    if decode_flags_active() {
        let active_flags = get_decode_flags();
        if active_flags != flags {
            return Err(Error::DecodeFlagsMismatch {
                header_flags: flags,
                active_flags,
            });
        }
    }
    Ok(())
}
pub(crate) fn prepare_header_decode(flags: u8, require_match: bool) -> Result<(), Error> {
    if decode_flags_active() {
        if require_match {
            check_active_header_flags(flags)?;
        }
        clear_payload_ctx();
        return Ok(());
    }
    reset_decode_state();
    Ok(())
}
#[inline]
fn current_decode_flags_effective() -> Option<u8> {
    // One thread-local access: counts, tags and lengths consult this per value.
    DECODE.with(DecodeTls::effective_flags)
}
/// Return the currently effective decode flags, if any.
///
/// When a Norito header is being decoded this reflects the stored flag set.
/// Otherwise it falls back to any explicitly configured `DecodeFlagsGuard`.
pub fn effective_decode_flags() -> Option<u8> {
    current_decode_flags_effective()
}
#[inline]
pub(crate) fn effective_layout_flags() -> u8 {
    current_decode_flags_effective().unwrap_or_else(default_encode_flags)
}
/// True if compact varint length encoding is enabled for the current decode.
pub fn use_compact_len() -> bool {
    effective_layout_flags() & header_flags::COMPACT_LEN != 0
}
/// True if compact length encoding is enabled in an explicit flag snapshot.
#[doc(hidden)]
pub fn compact_len_enabled_for_flags(flags: u8) -> bool {
    flags & header_flags::COMPACT_LEN != 0
}
/// Byte range for a planned binary sequence element.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceSpan {
    /// Inclusive start offset in the source byte slice.
    pub start: usize,
    /// Exclusive end offset in the source byte slice.
    pub end: usize,
}
impl SequenceSpan {
    /// Return this span as a slice of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::LengthMismatch`] when the planned range is outside `bytes`.
    #[doc(hidden)]
    #[inline]
    pub fn get<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8], Error> {
        bytes
            .get(self.start..self.end)
            .ok_or_else(|| Error::LengthMismatch)
    }
    /// Length of the planned element payload.
    #[doc(hidden)]
    #[inline]
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }
    /// Return whether this span contains no bytes.
    #[doc(hidden)]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
/// Planned element spans and total bytes consumed by a binary sequence.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequencePlan {
    /// Element payload ranges in original sequence order.
    pub spans: Vec<SequenceSpan>,
    /// Total bytes consumed from the source sequence payload.
    pub used: usize,
}
/// Plan element byte spans for a Norito binary sequence without materializing values.
///
/// The input starts at the sequence count header. Every element carries its own length prefix,
/// sized per `flags` (`COMPACT_LEN` or fixed-width). Returned spans are byte offsets into the same
/// input slice, and `used` is the total sequence payload length consumed from the front of `bytes`.
#[doc(hidden)]
pub fn plan_binary_sequence(bytes: &[u8], flags: u8) -> Result<SequencePlan, Error> {
    validate_layout_code(flags)?;
    require_context_layout(flags)?;
    let (count, offset) = read_seq_len_slice(bytes)?;
    plan_binary_sequence_with_count(bytes, flags, count, offset)
}
/// Plan from the count and width admitted together on this exact slice.
/// No field decoder runs between count admission and span construction.
fn plan_binary_sequence_with_count(
    bytes: &[u8],
    flags: u8,
    count: usize,
    offset: usize,
) -> Result<SequencePlan, Error> {
    validate_layout_code(flags)?;
    check_sequence_prefix_extent(bytes, flags, count, offset)?;
    let mut spans = try_decode_vec_with_capacity(count)?;
    require_context_layout(flags)?;
    let used = byte_sequence::visit_reserved_sequence(bytes, flags, count, offset, |span| {
        spans.push(span);
        Ok(())
    })?;
    note_payload_access(bytes, used);
    Ok(SequencePlan { spans, used })
}
/// Recheck a caller-supplied count against the original input. Return the
/// checked offset so the visitor can begin directly at the first prefix.
fn validate_binary_sequence_reservation(
    bytes: &[u8],
    flags: u8,
    count: usize,
) -> Result<usize, Error> {
    let (declared_count, offset) = inspect_seq_len_slice_with_flags(bytes, flags)?;
    if declared_count != count {
        return Err(Error::LengthMismatch);
    }
    check_sequence_prefix_extent(bytes, flags, count, offset)?;
    Ok(offset)
}
fn check_sequence_prefix_extent(
    bytes: &[u8],
    flags: u8,
    count: usize,
    offset: usize,
) -> Result<(), Error> {
    let minimum_prefix = if compact_len_enabled_for_flags(flags) {
        1usize
    } else {
        8usize
    };
    let minimum_body = count
        .checked_mul(minimum_prefix)
        .ok_or_else(|| Error::LengthMismatch)?;
    let minimum_end = offset
        .checked_add(minimum_body)
        .ok_or_else(|| Error::LengthMismatch)?;
    if minimum_end > bytes.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}
fn validate_current_sequence_reservation(bytes: &[u8], count: usize) -> Result<(), Error> {
    validate_binary_sequence_reservation(
        bytes,
        effective_decode_flags().unwrap_or_else(default_encode_flags),
        count,
    )
    .map(|_| ())
}
/// Check the complete minimum map framing before a caller allocates entry backing.
///
/// # Errors
/// Rejects a mismatched count, arithmetic overflow or truncated entry prefixes.
#[doc(hidden)]
pub fn validate_current_map_reservation(bytes: &[u8], count: usize) -> Result<(), Error> {
    let (declared_count, offset) = inspect_seq_len_slice(bytes)?;
    if declared_count != count {
        return Err(Error::LengthMismatch);
    }
    let flags = effective_decode_flags().unwrap_or_else(default_encode_flags);
    let prefix = if compact_len_enabled_for_flags(flags) {
        1usize
    } else {
        8usize
    };
    let minimum_body = count
        .checked_mul(prefix)
        .and_then(|bytes| bytes.checked_mul(2))
        .ok_or_else(|| Error::LengthMismatch)?;
    let minimum_end = offset
        .checked_add(minimum_body)
        .ok_or_else(|| Error::LengthMismatch)?;
    if minimum_end > bytes.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}
/// Write a length prefix honoring `COMPACT_LEN`.
pub fn write_len<W: Write>(writer: &mut W, value: u64) -> std::io::Result<()> {
    write_len_with_flags(writer, value, effective_layout_flags())
}
/// Write a length prefix honoring `COMPACT_LEN` from an explicit flag snapshot.
#[doc(hidden)]
pub fn write_len_with_flags<W: Write>(
    writer: &mut W,
    value: u64,
    flags: u8,
) -> std::io::Result<()> {
    if compact_len_enabled_for_flags(flags) {
        let mut buf = [0u8; MAX_VARINT_BYTES];
        let used = encode_varint(value, &mut buf);
        writer.write_all(&buf[..used])?;
        note_compact_len_emitted();
        Ok(())
    } else {
        writer.write_all(&value.to_le_bytes())
    }
}
/// Write an enum discriminant: a little-endian `u32` in minor-0 layouts, a
/// canonical varint in the dense layout.
///
/// # Errors
/// Returns the destination's write error.
pub fn write_enum_tag(writer: &mut Encoder<'_>, tag: u32) -> Result<(), Error> {
    if dense_layout_active() {
        let mut buf = [0u8; MAX_VARINT_BYTES];
        let used = encode_varint(u64::from(tag), &mut buf);
        writer.write_all(&buf[..used])?;
        return Ok(());
    }
    tag.serialize(writer)
}
/// Number of bytes [`write_enum_tag`] writes for `tag` under the active layout.
#[must_use]
pub fn enum_tag_len(tag: u32) -> usize {
    if dense_layout_active() {
        varint_encoded_len(u64::from(tag))
    } else {
        4
    }
}
/// Read an enum discriminant from the front of `bytes` under the active layout.
///
/// Returns the tag and the bytes it occupies.
///
/// # Errors
/// Rejects truncation, a non-canonical varint and a dense tag above `u32::MAX`.
pub fn read_enum_tag_from_slice(bytes: &[u8]) -> Result<(u32, usize), Error> {
    if dense_layout_active() {
        let (value, used) = decode_varint_from_slice(bytes)?;
        let tag = u32::try_from(value).map_err(|_| invalid_enum_tag())?;
        record_slice_access(bytes, used);
        return Ok((tag, used));
    }
    let word = bytes.get(..4).ok_or_else(|| Error::LengthMismatch)?;
    record_slice_access(bytes, 4);
    Ok((u32::from_le_bytes([word[0], word[1], word[2], word[3]]), 4))
}
/// Read the enum discriminant at the start of `archived` inside the active
/// payload context.
///
/// Generated decoders use this; the read is bounded by the active payload and
/// recorded as accessed, exactly like [`payload_range`].
///
/// # Errors
/// As [`read_enum_tag_from_slice`], plus a missing or exceeded payload context.
#[doc(hidden)]
pub fn read_enum_tag<T: ?Sized>(archived: &Archived<T>) -> Result<(u32, usize), Error> {
    if dense_layout_active() {
        let remaining = payload_slice(archived)?;
        let (value, used) = decode_varint_from_slice(remaining)?;
        let tag = u32::try_from(value).map_err(|_| invalid_enum_tag())?;
        payload_range(archived, used)?;
        return Ok((tag, used));
    }
    let word = payload_range(archived, 4)?;
    Ok((u32::from_le_bytes([word[0], word[1], word[2], word[3]]), 4))
}
fn invalid_enum_tag() -> Error {
    Error::Message("invalid enum discriminant".into())
}
/// Write a sequence count: a fixed `u64` in minor-0 layouts, a varint in the
/// dense layout.
pub fn write_seq_len<W: Write>(writer: &mut W, value: u64) -> std::io::Result<()> {
    if dense_layout_active() {
        let mut buf = [0u8; MAX_VARINT_BYTES];
        let used = encode_varint(value, &mut buf);
        return writer.write_all(&buf[..used]);
    }
    writer.write_all(&value.to_le_bytes())
}
/// Append a length prefix honoring `COMPACT_LEN` to `out`.
#[inline]
pub fn write_len_to_vec(out: &mut Vec<u8>, value: u64) {
    write_len_to_vec_with_flags(out, value, effective_layout_flags());
}
/// Append a length prefix honoring `COMPACT_LEN` from an explicit flag snapshot.
#[inline]
#[doc(hidden)]
pub fn write_len_to_vec_with_flags(out: &mut Vec<u8>, value: u64, flags: u8) {
    if compact_len_enabled_for_flags(flags) {
        write_varint_len_to_vec(out, value);
        note_compact_len_emitted();
    } else {
        out.extend_from_slice(&value.to_le_bytes());
    }
}
/// Length prefix that frames one child payload.
#[derive(Clone, Copy)]
pub(crate) enum LengthPrefix {
    /// Compact varint or fixed `u64`, as the layout flags select.
    Layout(u8),
    /// Fixed little-endian `u64` regardless of the layout flags.
    Fixed,
}
/// Write `value` as `[len][payload]` with the selected prefix encoding.
///
/// Buffer and counting destinations frame the child from the bytes it actually
/// writes, in a single pass (see [`Encoder::write_framed_child`]). A streaming
/// destination, an active exact-length scope and a bounded work or count scope
/// instead measure the child, emit the length and constrain the payload write
/// to it, which reports a serializer that changes between the two passes.
///
/// # Errors
/// Returns measurement and write errors. Discard the destination after any error.
fn write_framed_payload(
    writer: &mut Encoder<'_>,
    value: &dyn SerializePayload,
    prefix: LengthPrefix,
) -> Result<(), Error> {
    DECODE.with(|tls| writer.write_framed_child(value, prefix, tls))
}
/// Measured stream, bounded or exact-length path.
fn write_measured_child(
    writer: &mut Encoder<'_>,
    value: &dyn SerializePayload,
    prefix: LengthPrefix,
) -> Result<(), Error> {
    if writer.write_unrecorded_child(value, prefix)? {
        return Ok(());
    }
    let measured_len = writer.measure_child(value)?;
    let length = u64::try_from(measured_len).map_err(|_| Error::LengthMismatch)?;
    match prefix {
        LengthPrefix::Layout(flags) => write_len_with_flags(writer, length, flags)?,
        LengthPrefix::Fixed => writer.write_all(&length.to_le_bytes())?,
    }
    if writer.write_measured_immutable_child(value, measured_len)? {
        return Ok(());
    }
    write_counted_payload(value, writer, measured_len)
}
/// Write a value's length prefix and payload.
///
/// The prefix follows the active layout and always equals the payload bytes
/// emitted. No field-sized staging buffer is retained.
///
/// On error the prefix and a payload prefix may already have been emitted;
/// callers must discard the incomplete destination. A streaming destination
/// additionally returns [`Error::LengthMismatch`] when a stateful serializer
/// changes between its measurement and its write.
pub fn write_len_prefixed(
    writer: &mut Encoder<'_>,
    value: &dyn SerializePayload,
) -> Result<(), Error> {
    DECODE.with(|tls| {
        let flags = tls.effective_flags().unwrap_or_else(default_encode_flags);
        writer.write_framed_child(value, LengthPrefix::Layout(flags), tls)
    })
}
/// Measure and write a payload with a fixed-width u64 length prefix.
///
/// The payload retains the active layout; only its containing length uses fixed width.
/// This is used by containers whose canonical wire format requires that prefix.
///
/// # Errors
///
/// Returns measurement or write errors, including a changed second-pass length.
#[doc(hidden)]
pub fn write_fixed_len_prefixed(
    writer: &mut Encoder<'_>,
    value: &dyn SerializePayload,
) -> Result<(), Error> {
    write_framed_payload(writer, value, LengthPrefix::Fixed)
}
/// Write a compact varint length prefix regardless of layout flags.
pub fn write_varint_len<W: Write>(writer: &mut W, value: u64) -> std::io::Result<()> {
    let mut buf = [0u8; MAX_VARINT_BYTES];
    let used = encode_varint(value, &mut buf);
    writer.write_all(&buf[..used])
}
/// Append a compact varint length prefix regardless of layout flags.
#[inline]
pub fn write_varint_len_to_vec(out: &mut Vec<u8>, value: u64) {
    if value < 0x80 {
        out.push(value as u8);
        return;
    }
    let mut buf = [0u8; MAX_VARINT_BYTES];
    let used = encode_varint(value, &mut buf);
    out.extend_from_slice(&buf[..used]);
}
fn write_sequence_payload(
    writer: &mut Encoder<'_>,
    value: &dyn SerializePayload,
    flags: u8,
) -> Result<(), Error> {
    write_framed_payload(writer, value, LengthPrefix::Layout(flags))
}

fn encode_seq_payloads<T, I>(writer: &mut Encoder<'_>, items: I) -> Result<(), Error>
where
    T: SerializePayload,
    I: IntoIterator,
    I::IntoIter: ExactSizeIterator,
    I::Item: std::borrow::Borrow<T>,
{
    if T::__norito_byte_elements(&[]).is_some() {
        return encode_byte_element_payloads::<T, I>(writer, items);
    }
    encode_seq_payloads_with(writer, items, |item, writer, flags| {
        let value: &T = std::borrow::Borrow::borrow(&item);
        write_sequence_payload(writer, value, flags)
    })
}

/// Encode an element sequence whose elements are one-byte payloads.
///
/// The count header, iterator-cardinality checks and `[len = 1][byte]` framing are those of
/// [`encode_seq_payloads`]; only the per-element measurement pass is replaced by block framing.
#[inline(never)]
fn encode_byte_element_payloads<T, I>(writer: &mut Encoder<'_>, items: I) -> Result<(), Error>
where
    T: SerializePayload,
    I: IntoIterator,
    I::IntoIter: ExactSizeIterator,
    I::Item: std::borrow::Borrow<T>,
{
    let iter = items.into_iter();
    let len = iter.len();
    write_seq_len(
        writer,
        u64::try_from(len).map_err(|_| Error::LengthMismatch)?,
    )?;
    let flags = effective_layout_flags();
    if is_dense_layout_code(flags) {
        return write_dense_byte_elements::<T, _>(writer, iter, len);
    }
    let mut framer = ByteElementFramer::new(flags)?;
    let mut count = 0usize;
    for item in iter {
        if count == len {
            return Err(Error::LengthMismatch);
        }
        let value: &T = std::borrow::Borrow::borrow(&item);
        match T::__norito_byte_elements(core::slice::from_ref(value)) {
            Some(&[byte]) => framer.push(writer, byte)?,
            _ => {
                framer.flush(writer)?;
                write_sequence_payload(writer, value, flags)?;
            }
        }
        count += 1;
    }
    framer.flush(writer)?;
    (count == len)
        .then_some(())
        .ok_or_else(|| Error::LengthMismatch)
}

/// Write the raw bytes of a dense one-byte element sequence after its count.
///
/// The iterator's reported length was already written as the count; its
/// actual yields must match it.
#[inline(never)]
fn write_dense_byte_elements<T, I>(
    writer: &mut Encoder<'_>,
    iter: I,
    len: usize,
) -> Result<(), Error>
where
    T: SerializePayload,
    I: Iterator,
    I::Item: std::borrow::Borrow<T>,
{
    let mut block = [0_u8; BYTE_ELEMENT_RUN];
    let mut pending = 0usize;
    let mut count = 0usize;
    for item in iter {
        if count == len {
            return Err(Error::LengthMismatch);
        }
        let value: &T = std::borrow::Borrow::borrow(&item);
        let Some(&[byte]) = T::__norito_byte_elements(core::slice::from_ref(value)) else {
            return Err(Error::LengthMismatch);
        };
        block[pending] = byte;
        pending += 1;
        if pending == BYTE_ELEMENT_RUN {
            writer.write_all(&block)?;
            pending = 0;
        }
        count += 1;
    }
    writer.write_all(&block[..pending])?;
    (count == len)
        .then_some(())
        .ok_or_else(|| Error::LengthMismatch)
}
/// One-byte elements collected before [`ByteElementFramer`] frames them in one write.
const BYTE_ELEMENT_RUN: usize = 256;

/// Emits `[len = 1][byte]` element framing for runs of one-byte payloads.
///
/// The output is identical to measuring and framing each one-byte element separately. The
/// framer also reproduces that path's other effects: it validates the active layout before the
/// first element is written, charges a finite count allowance for each element's nested one-byte
/// measurement when the destination does not count bytes itself, and records compact-length use.
struct ByteElementFramer {
    pending: [u8; BYTE_ELEMENT_RUN],
    len: usize,
    flags: u8,
    validated: bool,
}
impl ByteElementFramer {
    const FIXED_PREFIX: [u8; 8] = 1_u64.to_le_bytes();
    const FIXED_STRIDE: usize = Self::FIXED_PREFIX.len() + 1;

    fn new(flags: u8) -> Result<Self, Error> {
        encode_work::charge(BYTE_ELEMENT_RUN)?;
        Ok(Self {
            pending: [0; BYTE_ELEMENT_RUN],
            len: 0,
            flags,
            validated: false,
        })
    }

    #[inline]
    fn push(&mut self, writer: &mut Encoder<'_>, byte: u8) -> Result<(), Error> {
        encode_work::charge(1)?;
        if self.len == BYTE_ELEMENT_RUN {
            self.flush(writer)?;
        }
        self.pending[self.len] = byte;
        self.len += 1;
        Ok(())
    }

    #[inline(never)]
    fn flush(&mut self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        if self.len == 0 {
            return Ok(());
        }
        if !self.validated {
            // The per-element measurement validates the active layout first.
            validate_layout_code(self.flags)?;
            self.validated = true;
        }
        let compact = compact_len_enabled_for_flags(self.flags);
        let pending = &self.pending[..self.len];
        // Prepay the complete fixed-block initialization and framing copies. The charge is
        // that of the full fixed block whatever block the run is actually framed in.
        encode_work::charge((BYTE_ELEMENT_RUN + pending.len()) * Self::FIXED_STRIDE)?;
        if !writer.is_counting() {
            // A counting destination charges the framed bytes as they are written; a byte
            // destination is charged for each element's one-byte nested measurement.
            encode_writers::charge_counted_bytes(self.len)?;
        }
        write_framed_byte_run(writer, pending, compact)?;
        if compact {
            note_compact_len_emitted();
        }
        self.len = 0;
        Ok(())
    }
}

/// Bytes a counting destination is handed for a framed run: it reads only their number.
static COUNTED_BYTE_RUN: [u8; BYTE_ELEMENT_RUN * ByteElementFramer::FIXED_STRIDE] =
    [0; BYTE_ELEMENT_RUN * ByteElementFramer::FIXED_STRIDE];

/// Write `[len = 1][byte]` for each byte of `run` in one destination write.
///
/// `run` holds at most [`BYTE_ELEMENT_RUN`] bytes. The written bytes and the single write are
/// those of framing the run in one zeroed full-size block; only the block that is zeroed and
/// filled is sized to the run, and a counting destination is given no framed bytes to read.
fn write_framed_byte_run(
    writer: &mut Encoder<'_>,
    run: &[u8],
    compact: bool,
) -> std::io::Result<()> {
    const STRIDE: usize = ByteElementFramer::FIXED_STRIDE;
    if writer.is_counting() {
        let stride = if compact { 2 } else { STRIDE };
        let framed = COUNTED_BYTE_RUN
            .get(..run.len() * stride)
            .ok_or(std::io::ErrorKind::InvalidData)?;
        return writer.write_all(framed);
    }
    // Keys and digests are a few dozen bytes: zero only what such a run can fill.
    match run.len() {
        0..=40 => frame_byte_run::<{ 40 * STRIDE }>(writer, run, compact),
        41..=128 => frame_byte_run::<{ 128 * STRIDE }>(writer, run, compact),
        _ => frame_byte_run::<{ BYTE_ELEMENT_RUN * STRIDE }>(writer, run, compact),
    }
}

#[inline]
fn frame_byte_run<const BLOCK: usize>(
    writer: &mut Encoder<'_>,
    run: &[u8],
    compact: bool,
) -> std::io::Result<()> {
    let mut block = [0_u8; BLOCK];
    let stride = if compact {
        2
    } else {
        ByteElementFramer::FIXED_STRIDE
    };
    // A run longer than its block is refused, never truncated.
    let framed = block
        .get_mut(..run.len() * stride)
        .ok_or(std::io::ErrorKind::InvalidData)?;
    if compact {
        // The compact length one is the single varint byte `0x01`.
        for (element, &byte) in framed.as_chunks_mut::<2>().0.iter_mut().zip(run) {
            element[0] = 1;
            element[1] = byte;
        }
    } else {
        for (element, &byte) in framed
            .as_chunks_mut::<{ ByteElementFramer::FIXED_STRIDE }>()
            .0
            .iter_mut()
            .zip(run)
        {
            element[..ByteElementFramer::FIXED_PREFIX.len()]
                .copy_from_slice(&ByteElementFramer::FIXED_PREFIX);
            element[ByteElementFramer::FIXED_PREFIX.len()] = byte;
        }
    }
    writer.write_all(framed)
}

/// Frame one-byte elements held in one slice, for a thread no bounded work or count scope
/// charges.
///
/// [`ByteElementFramer`] then charges nothing, so copying each byte into its pending run only
/// to frame it is skipped: the layout is validated before the first element, every run of
/// [`BYTE_ELEMENT_RUN`] bytes is one destination write, and compact-length use is recorded
/// after each run, exactly as the framer does.
fn write_byte_element_slice(
    writer: &mut Encoder<'_>,
    bytes: &[u8],
    flags: u8,
) -> Result<(), Error> {
    if bytes.is_empty() {
        return Ok(());
    }
    validate_layout_code(flags)?;
    let compact = compact_len_enabled_for_flags(flags);
    for run in bytes.chunks(BYTE_ELEMENT_RUN) {
        write_framed_byte_run(writer, run, compact)?;
        if compact {
            note_compact_len_emitted();
        }
    }
    Ok(())
}

/// Frame a fixed array of one-byte payloads (see [`ByteElementFramer`]).
#[inline(never)]
fn write_byte_element_array(
    writer: &mut Encoder<'_>,
    bytes: &[u8],
    flags: u8,
) -> Result<(), Error> {
    if is_dense_layout_code(flags) {
        // A dense `[u8; N]` is its raw bytes.
        writer.write_all(bytes)?;
        return Ok(());
    }
    if !encode_work::thread_accounting_active() {
        return write_byte_element_slice(writer, bytes, flags);
    }
    let mut framer = ByteElementFramer::new(flags)?;
    for &byte in bytes {
        framer.push(writer, byte)?;
    }
    framer.flush(writer)
}

// All sequence producers share the same count, active-prefix flags and actual
// iterator-cardinality checks, including codec-owned measured heap tie payloads.
fn encode_seq_payloads_with<'writer, I, F>(
    writer: &mut Encoder<'writer>,
    items: I,
    mut write_payload: F,
) -> Result<(), Error>
where
    I: IntoIterator,
    I::IntoIter: ExactSizeIterator,
    F: FnMut(I::Item, &mut Encoder<'writer>, u8) -> Result<(), Error>,
{
    let iter = items.into_iter();
    let len = iter.len();
    write_seq_len(
        writer,
        u64::try_from(len).map_err(|_| Error::LengthMismatch)?,
    )?;
    let flags = effective_layout_flags();
    let mut count = 0usize;
    for item in iter {
        if count == len {
            return Err(Error::LengthMismatch);
        }
        write_payload(item, writer, flags)?;
        count += 1;
    }
    (count == len)
        .then_some(())
        .ok_or_else(|| Error::LengthMismatch)
}
fn encode_slice_payloads<T>(writer: &mut Encoder<'_>, slice: &[T]) -> Result<(), Error>
where
    T: SerializePayload,
{
    encode_seq_payloads::<T, _>(writer, slice.iter())
}
/// Write an element sequence with one length prefix per element.
///
/// Each element uses its own serialization, including u8 elements; this does not use
/// the raw-byte `Vec<u8>` specialization. The sequence count is fixed-width, and the
/// active flags select compact or fixed-width element length prefixes. Measurement and
/// emission have one codec owner. Items may borrow existing elements or contain projected
/// views without collecting another sequence. The iterator's reported count is checked
/// against its actual yields.
///
/// # Errors
///
/// Returns serialization errors, inconsistent iterator cardinality, or a changed
/// second-pass length. Discard the incomplete destination after any error.
#[doc(hidden)]
pub fn write_element_sequence<T, I>(writer: &mut Encoder<'_>, items: I) -> Result<(), Error>
where
    T: SerializePayload,
    I: IntoIterator,
    I::IntoIter: ExactSizeIterator,
    I::Item: std::borrow::Borrow<T>,
{
    encode_seq_payloads::<T, I>(writer, items)
}
/// Write an element sequence held in one slice.
///
/// The bytes, errors and charges are those of [`write_element_sequence`] over
/// `items.iter()`. One-byte elements are framed from the slice itself when the layout frames
/// each element and no bounded work or count scope charges this thread.
///
/// # Errors
/// Returns serialization errors or a changed second-pass length. Discard the incomplete
/// destination after any error.
#[doc(hidden)]
pub fn write_element_slice<T>(writer: &mut Encoder<'_>, items: &[T]) -> Result<(), Error>
where
    T: SerializePayload,
{
    if let Some(bytes) = T::__norito_byte_elements(items)
        && !dense_layout_active()
        && !encode_work::thread_accounting_active()
    {
        write_seq_len(
            writer,
            u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?,
        )?;
        return write_byte_element_slice(writer, bytes, effective_layout_flags());
    }
    encode_seq_payloads::<T, _>(writer, items.iter())
}
/// Canonical element-sequence sizing shared by immutable collection owners.
/// Returns `None` when any original leaf has no representable length hint.
#[doc(hidden)]
pub fn sequence_encoded_len_hint<'a, T, I>(items: I) -> Option<usize>
where
    T: SerializePayload + 'a,
    I: IntoIterator<Item = &'a T>,
{
    let mut total = 0usize;
    let mut count = 0usize;
    let flags = effective_layout_flags();
    for item in items {
        let elem_len = item
            .encoded_len_exact()
            .or_else(|| item.encoded_len_hint())?;
        total = total.checked_add(len_prefix_len_with_flags(elem_len, flags))?;
        total = total.checked_add(elem_len)?;
        count = count.checked_add(1)?;
    }
    total.checked_add(seq_len_prefix_len_with_flags(count, flags))
}
/// Exact canonical element-sequence sizing without staging a temporary byte Vec.
/// Returns `None` when any original leaf has no representable exact length.
#[doc(hidden)]
pub fn sequence_encoded_len_exact<'a, T, I>(items: I) -> Option<usize>
where
    T: SerializePayload + 'a,
    I: IntoIterator<Item = &'a T>,
{
    let mut total = 0usize;
    let mut count = 0usize;
    let flags = effective_layout_flags();
    for item in items {
        let elem_len = item.encoded_len_exact()?;
        total = total.checked_add(len_prefix_len_with_flags(elem_len, flags))?;
        total = total.checked_add(elem_len)?;
        count = count.checked_add(1)?;
    }
    total.checked_add(seq_len_prefix_len_with_flags(count, flags))
}
/// Canonical map sizing shared by exact immutable collection owners.
#[doc(hidden)]
pub fn map_encoded_len_hint<'a, K, V, I>(entries: I) -> Option<usize>
where
    K: SerializePayload + 'a,
    V: SerializePayload + 'a,
    I: IntoIterator<Item = (&'a K, &'a V)>,
{
    let mut total = 0usize;
    let mut count = 0usize;
    let flags = effective_layout_flags();
    for (key, value) in entries {
        let key_len = key.encoded_len_exact().or_else(|| key.encoded_len_hint())?;
        let value_len = value
            .encoded_len_exact()
            .or_else(|| value.encoded_len_hint())?;
        total = total.checked_add(len_prefix_len_with_flags(key_len, flags))?;
        total = total.checked_add(key_len)?;
        total = total.checked_add(len_prefix_len_with_flags(value_len, flags))?;
        total = total.checked_add(value_len)?;
        count = count.checked_add(1)?;
    }
    total.checked_add(seq_len_prefix_len_with_flags(count, flags))
}
/// Exact canonical map sizing without an owned staging collection.
#[doc(hidden)]
pub fn map_encoded_len_exact<'a, K, V, I>(entries: I) -> Option<usize>
where
    K: SerializePayload + 'a,
    V: SerializePayload + 'a,
    I: IntoIterator<Item = (&'a K, &'a V)>,
{
    let mut total = 0usize;
    let mut count = 0usize;
    let flags = effective_layout_flags();
    for (key, value) in entries {
        let key_len = key.encoded_len_exact()?;
        let value_len = value.encoded_len_exact()?;
        total = total.checked_add(len_prefix_len_with_flags(key_len, flags))?;
        total = total.checked_add(key_len)?;
        total = total.checked_add(len_prefix_len_with_flags(value_len, flags))?;
        total = total.checked_add(value_len)?;
        count = count.checked_add(1)?;
    }
    total.checked_add(seq_len_prefix_len_with_flags(count, flags))
}
/// Write the canonical map layout directly from borrowed entries in strict key order.
///
/// This is the same kernel used by `BTreeMap` and sorted `HashMap` serialization. It owns no
/// staging map or entry buffer. Every key/value keeps its source custody while it is measured
/// and emitted, and a counting destination preserves the normal one-pass leaf measurement.
///
/// # Errors
///
/// Rejects missing/extra entries, duplicate or descending keys, and propagates the original
/// field measurement or destination error. The caller must discard partial output on error.
pub fn write_ordered_map_entries<'a, K, V, I>(
    writer: &mut Encoder<'_>,
    len: usize,
    entries: I,
) -> Result<(), Error>
where
    K: SerializePayload + Ord + 'a,
    V: SerializePayload + 'a,
    I: IntoIterator<Item = (&'a K, &'a V)>,
{
    write_seq_len(
        writer,
        u64::try_from(len).map_err(|_| Error::LengthMismatch)?,
    )?;
    let flags = effective_layout_flags();
    let mut count = 0usize;
    let mut previous: Option<&K> = None;
    for (key, value) in entries {
        if count == len || previous.is_some_and(|previous| previous >= key) {
            return Err(Error::LengthMismatch);
        }
        for item in [key as &dyn SerializePayload, value as &dyn SerializePayload] {
            write_framed_payload(writer, item, LengthPrefix::Layout(flags))?;
        }
        previous = Some(key);
        count += 1;
    }
    (count == len)
        .then_some(())
        .ok_or_else(|| Error::LengthMismatch)
}
/// Emit a length prefix honoring the `COMPACT_LEN` layout flag.
///
/// When `COMPACT_LEN` is set this writes a compact varint. Otherwise it falls
/// back to a fixed 8-byte little-endian `u64` header.
pub fn write_len_header<W: Write>(writer: &mut W, value: u64) -> std::io::Result<()> {
    write_len(writer, value)
}
/// Append a length prefix honoring the `COMPACT_LEN` layout flag.
///
/// Writes a compact varint when `COMPACT_LEN` is set, or an 8-byte little-endian `u64` otherwise.
pub fn write_len_header_to_vec(out: &mut Vec<u8>, value: u64) {
    write_len_to_vec(out, value);
}
/// Read a length prefix from a slice honoring `COMPACT_LEN`. Returns (value, bytes_consumed).
pub fn read_len_from_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    read_len_from_slice_with_flags(bytes, effective_layout_flags())
}
/// Inspect a length prefix without charging an allocation for the referenced bytes.
///
/// This is for bounded zero-copy decoders that retain a borrowed subslice instead of materializing
/// the declared field. The per-field byte limit is still enforced.
#[doc(hidden)]
pub fn inspect_len_from_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    let (value, used) = read_raw_len_from_slice_with_flags(bytes, effective_layout_flags())?;
    check_decode_field_length(value)?;
    let len = usize::try_from(value).map_err(|_| Error::LengthMismatch)?;
    Ok((len, used))
}
/// Inspect only a field prefix for a caller-bounded, non-authoritative shape plan.
///
/// Reuses the canonical prefix parser, including minimal-varint and flag checks,
/// but neither checks active field ceilings nor charges any decode counters. The
/// returned length does not establish that the referenced bytes exist or are
/// admissible. Callers must bound the complete input and every resulting extent
/// before sizing storage; they must then use the ordinary canonical decoder or
/// [`PreparedDecodeWorkspace::decode_canonical_into`] as their sole authoritative
/// field/depth/accounting traversal before publishing a value. This inspection
/// must never replace canonical decoding, grant protocol authority, or reset an
/// enclosing caller budget. It accepts an explicit already-advertised flag set so
/// ambient payload context cannot silently select another layout.
///
/// # Errors
/// Returns the existing prefix/flag error for unsupported flags, truncation,
/// nonminimal or overflowing varints, or a length outside the platform's `usize`.
#[doc(hidden)]
pub fn inspect_raw_len_from_slice_with_flags(
    bytes: &[u8],
    flags: u8,
) -> Result<(usize, usize), Error> {
    validate_layout_code(flags)?;
    let (value, used) = read_raw_len_from_slice_with_flags(bytes, flags)?;
    let length = usize::try_from(value).map_err(|_| Error::LengthMismatch)?;
    Ok((length, used))
}
/// Read a length prefix from a slice using an explicit Norito flag snapshot.
/// Returns (value, bytes consumed).
#[doc(hidden)]
pub fn read_len_from_slice_with_flags(bytes: &[u8], flags: u8) -> Result<(usize, usize), Error> {
    let (value, used) = read_raw_len_from_slice_with_flags(bytes, flags)?;
    enforce_decode_field_length(value)?;
    let len = usize::try_from(value).map_err(|_| Error::LengthMismatch)?;
    Ok((len, used))
}
fn read_raw_len_from_slice_with_flags(bytes: &[u8], flags: u8) -> Result<(u64, usize), Error> {
    if compact_len_enabled_for_flags(flags) {
        let (value, used) = decode_varint_from_slice(bytes)?;
        record_slice_access(bytes, used);
        Ok((value, used))
    } else {
        if bytes.len() < 8 {
            return Err(Error::LengthMismatch);
        }
        let mut len_bytes = [0u8; 8];
        len_bytes.copy_from_slice(&bytes[..8]);
        record_slice_access(bytes, 8);
        let value = u64::from_le_bytes(len_bytes);
        Ok((value, 8))
    }
}
/// Read an AoS-style sequence count that follows the active flexible length
/// encoding, accounting it as elements rather than as a field body.
pub(crate) fn read_sequence_len_from_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    let (value, used) = read_raw_len_from_slice_with_flags(bytes, effective_layout_flags())?;
    enforce_decode_sequence_length(value)?;
    let len = usize::try_from(value).map_err(|_| Error::LengthMismatch)?;
    Ok((len, used))
}
/// Dynamically read a length prefix from a slice, honoring `COMPACT_LEN`.
/// Returns (value, bytes consumed).
pub fn read_len_dyn_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    read_len_from_slice(bytes)
}
/// Read a top-level sequence length header from a slice (fixed u64).
/// Returns (value, bytes consumed).
pub fn read_seq_len_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    read_seq_len_slice_impl(bytes, true)
}
/// Inspect a sequence count without charging cumulative elements or an allocation.
///
/// This is for bounded zero-copy decoders that borrow an already-accounted
/// byte sequence. The per-sequence element limit is still enforced.
#[doc(hidden)]
pub fn inspect_seq_len_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    read_seq_len_slice_impl(bytes, false)
}
/// Inspect only the fixed sequence count for a caller-bounded shape plan.
///
/// This shares the fixed-count parser with [`read_seq_len_slice`] but does not
/// inspect active sequence ceilings or charge elements/allocation. A count is
/// not evidence that any elements exist. Before sizing storage, the caller must
/// bound the complete input, count and every element extent independently. The
/// subsequent ordinary canonical or prepared canonical traversal must enforce
/// all original field, depth, element and allocation limits exactly once. This
/// function grants no decoded-value validity and cannot replace that traversal.
///
/// # Errors
/// Returns the existing truncation error or rejects a count outside `usize`.
#[doc(hidden)]
pub fn inspect_raw_seq_len_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
    let (raw_len, used) = read_raw_seq_len_slice(bytes)?;
    Ok((len_u64_to_usize(raw_len)?, used))
}

/// Read one sequence count: a fixed little-endian `u64` in minor-0 layouts, a
/// canonical varint in the dense layout. Returns the count and its width.
fn read_raw_seq_len_slice(bytes: &[u8]) -> Result<(u64, usize), Error> {
    read_raw_seq_len_slice_with_flags(bytes, effective_layout_flags())
}
/// [`read_raw_seq_len_slice`] under an explicit layout code.
fn read_raw_seq_len_slice_with_flags(bytes: &[u8], flags: u8) -> Result<(u64, usize), Error> {
    if is_dense_layout_code(flags) {
        let (value, used) = decode_varint_from_slice(bytes)?;
        record_slice_access(bytes, used);
        return Ok((value, used));
    }
    if bytes.len() < 8 {
        return Err(Error::LengthMismatch);
    }
    let mut len_bytes = [0u8; 8];
    len_bytes.copy_from_slice(&bytes[..8]);
    record_slice_access(bytes, 8);
    Ok((u64::from_le_bytes(len_bytes), 8))
}

fn read_seq_len_slice_impl(bytes: &[u8], account: bool) -> Result<(usize, usize), Error> {
    read_seq_len_slice_impl_with_flags(bytes, effective_layout_flags(), account)
}
/// Inspect a sequence count under an explicit layout code, like
/// [`inspect_seq_len_slice`], for callers that already hold the layout.
pub(crate) fn inspect_seq_len_slice_with_flags(
    bytes: &[u8],
    flags: u8,
) -> Result<(usize, usize), Error> {
    read_seq_len_slice_impl_with_flags(bytes, flags, false)
}
fn read_seq_len_slice_impl_with_flags(
    bytes: &[u8],
    flags: u8,
    account: bool,
) -> Result<(usize, usize), Error> {
    let (raw_len, used) = read_raw_seq_len_slice_with_flags(bytes, flags)?;
    if account {
        enforce_decode_sequence_length(raw_len)?;
    } else {
        check_decode_sequence_length(raw_len)?;
    }
    let len = len_u64_to_usize(raw_len)?;
    Ok((len, used))
}
#[inline]
fn encode_varint(mut value: u64, out: &mut [u8; MAX_VARINT_BYTES]) -> usize {
    let mut i = 0;
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out[i] = byte;
            i += 1;
            break;
        } else {
            out[i] = byte | 0x80;
            i += 1;
        }
    }
    i
}
#[inline]
const fn varint_encoded_len(value: u64) -> usize {
    // Seven payload bits per byte; zero still occupies one byte.
    let significant_bits = (u64::BITS - (value | 1).leading_zeros()) as usize;
    significant_bits.div_ceil(7)
}
pub(crate) fn varint_encoded_len_u64(value: u64) -> usize {
    varint_encoded_len(value)
}
#[inline]
fn decode_varint_from_slice(bytes: &[u8]) -> Result<(u64, usize), Error> {
    let (&first, rest) = bytes.split_first().ok_or(Error::LengthMismatch)?;
    if first < 0x80 {
        return Ok((u64::from(first), 1));
    }
    decode_varint_tail(first, rest)
}
fn decode_varint_tail(first: u8, rest: &[u8]) -> Result<(u64, usize), Error> {
    let mut result = u64::from(first & 0x7f);
    for (idx, &byte) in rest.iter().take(MAX_VARINT_BYTES - 1).enumerate() {
        let shift = 7 * (idx + 1);
        let payload = u64::from(byte & 0x7f);
        if shift == 63 && payload > 1 {
            return Err(Error::LengthMismatch);
        }
        result |= payload << shift;
        if byte & 0x80 == 0 {
            // A multi-byte encoding is minimal exactly when its highest group is nonzero.
            if payload == 0 {
                return Err(Error::LengthMismatch);
            }
            return Ok((result, idx + 2));
        }
    }
    Err(Error::LengthMismatch)
}
/// Read the fixed `u64` sequence count at `archived` in the active payload and
/// record it as read. Returns `(value, header_len)`.
#[inline]
fn read_seq_len_at<A: ?Sized>(archived: &Archived<A>) -> Result<(usize, usize), Error> {
    let head = payload_slice(archived)?;
    let (len, used) = read_seq_len_slice(head)?;
    record_payload_access(head.as_ptr(), used);
    Ok((len, used))
}
/// Safe decode-from-slice trait used by bounded decoders.
pub trait DecodeFromSlice<'a>: Sized {
    /// Decode from the front of `bytes`, returning the value and bytes consumed.
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error>;
}
impl<'a> DecodeFromSlice<'a> for () {
    fn decode_from_slice(_bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        Ok(((), 0))
    }
}
// DecodeFromSlice for primitives and common types
impl<'a> DecodeFromSlice<'a> for u8 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        byte_sequence::read_byte_value(bytes).map(|byte| (byte, 1))
    }
}
impl<'a> DecodeFromSlice<'a> for i8 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let b = *bytes.first().ok_or_else(|| Error::LengthMismatch)? as i8;
        Ok((b, 1))
    }
}
impl<'a> DecodeFromSlice<'a> for bool {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let b = *bytes.first().ok_or_else(|| Error::LengthMismatch)?;
        match b {
            0 => Ok((false, 1)),
            1 => Ok((true, 1)),
            tag => Err(Error::invalid_tag("bool", tag)),
        }
    }
}
macro_rules! impl_decode_from_slice_le_int {
    ($t:ty, $n:expr) => {
        impl<'a> DecodeFromSlice<'a> for $t {
            fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
                if bytes.len() < $n {
                    return Err(Error::LengthMismatch);
                }
                let mut b = [0u8; $n];
                b.copy_from_slice(&bytes[..$n]);
                Ok((<$t>::from_le_bytes(b), $n))
            }
        }
    };
}
impl_decode_from_slice_le_int!(u16, 2);
impl_decode_from_slice_le_int!(i16, 2);
impl_decode_from_slice_le_int!(u32, 4);
impl_decode_from_slice_le_int!(i32, 4);
impl_decode_from_slice_le_int!(u64, 8);
impl_decode_from_slice_le_int!(i64, 8);
impl_decode_from_slice_le_int!(u128, 16);
impl_decode_from_slice_le_int!(i128, 16);
impl<'a> DecodeFromSlice<'a> for usize {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if bytes.len() < 8 {
            return Err(Error::LengthMismatch);
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&bytes[..8]);
        let value = len_u64_to_usize(u64::from_le_bytes(b))?;
        Ok((value, 8))
    }
}
impl<'a> DecodeFromSlice<'a> for isize {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if bytes.len() < 8 {
            return Err(Error::LengthMismatch);
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&bytes[..8]);
        let value = i64::from_le_bytes(b);
        let value = isize::try_from(value).map_err(|_| Error::LengthMismatch)?;
        Ok((value, 8))
    }
}
impl<'a> DecodeFromSlice<'a> for f32 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if bytes.len() < 4 {
            return Err(Error::LengthMismatch);
        }
        let mut b = [0u8; 4];
        b.copy_from_slice(&bytes[..4]);
        Ok((f32::from_bits(u32::from_le_bytes(b)), 4))
    }
}
impl<'a> DecodeFromSlice<'a> for f64 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if bytes.len() < 8 {
            return Err(Error::LengthMismatch);
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&bytes[..8]);
        Ok((f64::from_bits(u64::from_le_bytes(b)), 8))
    }
}
// DecodeFromSlice for NonZero integer wrappers via their primitive
impl<'a> DecodeFromSlice<'a> for NonZeroU16 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (v, used) = <u16 as DecodeFromSlice>::decode_from_slice(bytes)?;
        let nz = NonZeroU16::new(v).ok_or_else(|| Error::InvalidNonZero)?;
        Ok((nz, used))
    }
}
impl<'a> DecodeFromSlice<'a> for NonZeroU32 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (v, used) = <u32 as DecodeFromSlice>::decode_from_slice(bytes)?;
        let nz = NonZeroU32::new(v).ok_or_else(|| Error::InvalidNonZero)?;
        Ok((nz, used))
    }
}
impl<'a> DecodeFromSlice<'a> for NonZeroU64 {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (v, used) = <u64 as DecodeFromSlice>::decode_from_slice(bytes)?;
        let nz = NonZeroU64::new(v).ok_or_else(|| Error::InvalidNonZero)?;
        Ok((nz, used))
    }
}
impl<'a> DecodeFromSlice<'a> for char {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if bytes.len() < 4 {
            return Err(Error::LengthMismatch);
        }
        let mut b = [0u8; 4];
        b.copy_from_slice(&bytes[..4]);
        let v = u32::from_le_bytes(b);
        let c = char::from_u32(v).ok_or_else(|| {
            prepaid_validation_error("invalid char", || Error::Message("invalid char".into()))
        })?;
        Ok((c, 4))
    }
}
fn decode_sequence_plan_serial<'a, T>(bytes: &'a [u8], plan: &SequencePlan) -> Result<Vec<T>, Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    let mut out = try_decode_vec_with_capacity(plan.spans.len())?;
    for span in &plan.spans {
        let element_slice = span.get(bytes)?;
        record_slice_access(element_slice, span.len());
        let (value, used) = decode_field_canonical::<T>(element_slice)?;
        if used != span.len() {
            return Err(Error::LengthMismatch);
        }
        out.push(value);
    }
    Ok(out)
}
/// `NORITO_TRACE` diagnostic for generic element-sequence decoders.
#[cold]
#[inline(never)]
fn trace_sequence_decode(type_name: &'static str, len: usize) {
    eprintln!("Vec::<{type_name}>::decode len={len}");
}
fn decode_element_sequence_from_slice_with<'a, T, F>(
    bytes: &'a [u8],
    decode_planned: F,
) -> Result<(Vec<T>, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    F: FnOnce(&'a [u8], u8, &SequencePlan) -> Result<Option<Vec<T>>, Error>,
{
    let (len, offset) = read_seq_len_slice(bytes)?;
    if crate::debug_trace_enabled() {
        trace_sequence_decode(core::any::type_name::<T>(), len);
    }
    let flags = effective_decode_flags().unwrap_or_else(default_encode_flags);
    let plan = plan_binary_sequence_with_count(bytes, flags, len, offset)?;
    if let Some(out) = decode_planned(bytes, flags, &plan)? {
        return Ok((out, plan.used));
    }
    let out = decode_sequence_plan_serial::<T>(bytes, &plan)?;
    Ok((out, plan.used))
}

/// Decode a generic element sequence from the front of `bytes`.
///
/// Unlike [`decode_vec_from_slice_serial`], this always uses the advertised
/// length-prefixed element layout, including when `T` is `u8`.
/// Callers whose wire type does not use `Vec<u8>`'s raw-byte optimization use
/// this helper and decide separately whether trailing bytes are permitted.
#[doc(hidden)]
pub fn decode_element_sequence_from_slice_serial<'a, T>(
    bytes: &'a [u8],
) -> Result<(Vec<T>, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    if <T as DeserializePayload<'a>>::__norito_from_byte_elements(Vec::new()).is_ok()
        && let Some(decoded) = byte_sequence::decode_byte_element_sequence::<T>(bytes)?
    {
        return Ok(decoded);
    }
    decode_element_sequence_from_slice_with::<T, _>(bytes, |_, _, _| Ok(None))
}

/// Decode an element-framed `[u8; N]` value: canonical framing in one pass, otherwise the
/// original per-element loop, which owns every rejection.
fn decode_element_framed_byte_array<const N: usize>(
    bytes: &[u8],
) -> Result<([u8; N], usize), Error> {
    let flags = effective_layout_flags();
    if is_dense_layout_code(flags) {
        // A dense `[u8; N]` is exactly its raw bytes.
        let raw = bytes.get(..N).ok_or_else(|| Error::LengthMismatch)?;
        let mut out = [0_u8; N];
        out.copy_from_slice(raw);
        record_slice_access(bytes, N);
        return Ok((out, N));
    }
    if let Some(decoded) = byte_sequence::decode_canonical_byte_array::<N>(bytes, flags)? {
        return Ok(decoded);
    }
    decode_element_framed_byte_array_by_element::<N>(bytes)
}

/// Original per-element `[u8; N]` decoder, used for every non-canonical input.
fn decode_element_framed_byte_array_by_element<const N: usize>(
    bytes: &[u8],
) -> Result<([u8; N], usize), Error> {
    let mut tmp = [0u8; N];
    let mut offset = 0usize;
    for slot in &mut tmp {
        let remaining = bytes.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
        // Each byte is copied directly into the final stack array.
        // Its borrowed element prefix checks length without a heap charge.
        let (elem_len, elem_hdr) = inspect_len_from_slice(remaining)?;
        offset = offset
            .checked_add(elem_hdr)
            .ok_or_else(|| Error::LengthMismatch)?;
        if elem_len != 1 {
            return Err(Error::LengthMismatch);
        }
        let byte_pos = offset;
        offset = offset
            .checked_add(elem_len)
            .ok_or_else(|| Error::LengthMismatch)?;
        let byte = *bytes.get(byte_pos).ok_or_else(|| Error::LengthMismatch)?;
        *slot = byte;
    }
    record_slice_access(bytes, offset);
    Ok((tmp, offset))
}

fn decode_vec_from_slice_with<'a, T, F>(
    bytes: &'a [u8],
    decode_planned: F,
) -> Result<(Vec<T>, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    F: FnOnce(&'a [u8], u8, &SequencePlan) -> Result<Option<Vec<T>>, Error>,
{
    // `Vec<u8>` is encoded as `len(u64)` + raw bytes for efficiency. Generic
    // sequence containers use `decode_element_sequence_from_slice_with`
    // instead so this storage optimization never changes their wire layout.
    // The byte-element hooks identify `u8` through the type system. A type's
    // printed name is neither unique nor stable, so it must never justify
    // reinterpreting one vector as another.
    if T::__norito_byte_elements(&[]).is_some() {
        let (len, offset) = read_seq_len_slice(bytes)?;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| Error::LengthMismatch)?;
        let slice = bytes
            .get(offset..end)
            .ok_or_else(|| Error::LengthMismatch)?;
        let mut raw = try_decode_vec_with_capacity::<u8>(len)?;
        raw.extend_from_slice(slice);
        let out = T::__norito_from_byte_elements(raw).map_err(|_| Error::LengthMismatch)?;
        record_slice_access(bytes, end);
        return Ok((out, end));
    }
    decode_element_sequence_from_slice_with::<T, _>(bytes, decode_planned)
}
/// Decode a binary sequence from a slice using the scalar sequence planner.
#[doc(hidden)]
pub fn decode_vec_from_slice_serial<'a, T>(bytes: &'a [u8]) -> Result<(Vec<T>, usize), Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    decode_vec_from_slice_with::<T, _>(bytes, |_, _, _| Ok(None))
}
impl<'a, T> DecodeFromSlice<'a> for Vec<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        decode_vec_from_slice_serial::<T>(bytes)
    }
}
fn decode_sequence_elements<'a, T, F>(bytes: &'a [u8], mut on_value: F) -> Result<usize, Error>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
    F: FnMut(T) -> Result<(), Error>,
{
    let (len, offset) = read_seq_len_slice(bytes)?;
    let flags = effective_decode_flags().unwrap_or_else(default_encode_flags);
    let plan = plan_binary_sequence_with_count(bytes, flags, len, offset)?;
    for span in &plan.spans {
        let element_slice = span.get(bytes)?;
        record_slice_access(element_slice, span.len());
        let (value, used) = decode_field_canonical::<T>(element_slice)?;
        if used != span.len() {
            return Err(Error::LengthMismatch);
        }
        on_value(value)?;
    }
    Ok(plan.used)
}
impl<'a> DecodeFromSlice<'a> for &'a [u8] {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, hdr) = read_seq_len_slice(bytes)?;
        let end = hdr.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
        let data = bytes.get(hdr..end).ok_or_else(|| Error::LengthMismatch)?;
        record_slice_access(data, len);
        Ok((data, end))
    }
}
impl<'a, T: DecodeFromSlice<'a> + 'static, const N: usize> DecodeFromSlice<'a> for [T; N] {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        if TypeId::of::<T>() == TypeId::of::<u8>() {
            // Generic byte arrays use the same element-framed layout as their encoder.
            // Raw fixed-width fields use the explicit byte-array field helpers.
            let (tmp, offset) = decode_element_framed_byte_array::<N>(bytes)?;
            let mut arr = core::mem::MaybeUninit::<[T; N]>::uninit();
            unsafe {
                core::ptr::copy_nonoverlapping(
                    tmp.as_ptr() as *const T,
                    arr.as_mut_ptr() as *mut T,
                    N,
                );
                return Ok((arr.assume_init(), offset));
            }
        }
        let mut offset = 0usize;
        let out = try_decode_array(|| {
            let remaining = bytes.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
            // The fixed array is initialized directly in its final stack
            // storage; the element decoder accounts for any owned children.
            let (len, hdr) = inspect_len_from_slice(remaining)?;
            offset = offset
                .checked_add(hdr)
                .ok_or_else(|| Error::LengthMismatch)?;
            let end = offset
                .checked_add(len)
                .ok_or_else(|| Error::LengthMismatch)?;
            let field = bytes
                .get(offset..end)
                .ok_or_else(|| Error::LengthMismatch)?;
            let start = offset
                .checked_sub(hdr)
                .ok_or_else(|| Error::LengthMismatch)?;
            let consumed = hdr.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
            record_slice_access(&bytes[start..], consumed);
            let _depth = DecodeDepthGuard::enter()?;
            let (val, used) = T::decode_from_slice(field)?;
            if used != len {
                return Err(Error::LengthMismatch);
            }
            offset = end;
            Ok(val)
        })?;
        Ok((out, offset))
    }
}
impl<'a, T> DecodeFromSlice<'a> for VecDeque<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_sequence_reservation(bytes, len)?;
        let allocation_bytes = len
            .checked_mul(core::mem::size_of::<T>())
            .ok_or_else(|| Error::LengthMismatch)?;
        reserve_decode_allocation(allocation_bytes)?;
        let mut deque = VecDeque::new();
        deque
            .try_reserve(len)
            .map_err(|_| Error::AllocationFailed {
                bytes: limit_to_u64(allocation_bytes),
            })?;
        let used = decode_sequence_elements::<T, _>(bytes, |value| {
            deque.push_back(value);
            Ok(())
        })?;
        Ok((deque, used))
    }
}
include!("core/owned_collection_allocation.rs");
impl<'a, T> DecodeFromSlice<'a> for LinkedList<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_sequence_reservation(bytes, len)?;
        reserve_decode_allocation(linked_list_node_allocation_bytes::<T>(len)?)?;
        let mut list = LinkedList::new();
        let used = decode_sequence_elements::<T, _>(bytes, |value| {
            list.push_back(value);
            Ok(())
        })?;
        Ok((list, used))
    }
}
impl<'a, T> DecodeFromSlice<'a> for BinaryHeap<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_sequence_reservation(bytes, len)?;
        let allocation_bytes = len
            .checked_mul(core::mem::size_of::<T>())
            .ok_or_else(|| Error::LengthMismatch)?;
        reserve_decode_allocation(allocation_bytes)?;
        let mut heap = BinaryHeap::new();
        heap.try_reserve(len).map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(allocation_bytes),
        })?;
        let used = decode_sequence_elements::<T, _>(bytes, |value| {
            heap.push(value);
            Ok(())
        })?;
        Ok((heap, used))
    }
}
impl<'a, T> DecodeFromSlice<'a> for BTreeSet<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_sequence_reservation(bytes, len)?;
        reserve_decode_btree_allocation::<T, ()>(len)?;
        let mut out = BTreeSet::new();
        let used = decode_sequence_elements::<T, _>(bytes, |value| {
            if !out.insert(value) {
                return Err(Error::LengthMismatch);
            }
            Ok(())
        })?;
        Ok((out, used))
    }
}
impl<'a, T> DecodeFromSlice<'a> for HashSet<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Eq + Hash + Ord,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_sequence_reservation(bytes, len)?;
        let allocation_bytes = owned_hash_table_allocation_bytes::<T>(len)?;
        reserve_decode_hash_table_allocation::<T>(len)?;
        let mut out = HashSet::new();
        out.try_reserve(len).map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(allocation_bytes),
        })?;
        let used = decode_sequence_elements::<T, _>(bytes, |value| {
            if !out.insert(value) {
                return Err(Error::LengthMismatch);
            }
            Ok(())
        })?;
        Ok((out, used))
    }
}
/// Decode canonical map fields into the caller's originally admitted destination.
///
/// The caller validates the declared count before reserving its backing and
/// enforces its own key order, identity and uniqueness invariants. No staging
/// collection is constructed; each field uses the canonical field decoder.
///
/// # Errors
/// Preserves original framing, field decoder and destination refusals.
#[doc(hidden)]
pub fn decode_map_entries<'a, K, V, F>(
    bytes: &'a [u8],
    mut on_entry: F,
) -> Result<(usize, usize), Error>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
    F: FnMut(K, V) -> Result<(), Error>,
{
    let (len, mut offset) = read_seq_len_slice(bytes)?;
    for _ in 0..len {
        let (key_len, key_hdr) = read_len_dyn_slice(&bytes[offset..])?;
        offset = offset
            .checked_add(key_hdr)
            .ok_or_else(|| Error::LengthMismatch)?;
        let key_end = offset
            .checked_add(key_len)
            .ok_or_else(|| Error::LengthMismatch)?;
        if key_end > bytes.len() {
            return Err(Error::LengthMismatch);
        }
        let key_slice = &bytes[offset..key_end];
        record_slice_access(key_slice, key_len);
        let (key, key_used) = decode_field_canonical::<K>(key_slice)?;
        if key_used != key_len {
            return Err(Error::LengthMismatch);
        }
        offset = key_end;
        let (value_len, value_hdr) = read_len_dyn_slice(&bytes[offset..])?;
        offset = offset
            .checked_add(value_hdr)
            .ok_or_else(|| Error::LengthMismatch)?;
        let value_end = offset
            .checked_add(value_len)
            .ok_or_else(|| Error::LengthMismatch)?;
        if value_end > bytes.len() {
            return Err(Error::LengthMismatch);
        }
        let value_slice = &bytes[offset..value_end];
        record_slice_access(value_slice, value_len);
        let (value, value_used) = decode_field_canonical::<V>(value_slice)?;
        if value_used != value_len {
            return Err(Error::LengthMismatch);
        }
        offset = value_end;
        on_entry(key, value)?;
    }
    Ok((len, offset))
}
impl<'a, K, V> DecodeFromSlice<'a> for BTreeMap<K, V>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_map_reservation(bytes, len)?;
        reserve_decode_btree_allocation::<K, V>(len)?;
        let mut out = BTreeMap::new();
        let (_, used) = decode_map_entries::<K, V, _>(bytes, |key, value| {
            if out.insert(key, value).is_some() {
                return Err(Error::LengthMismatch);
            }
            Ok(())
        })?;
        Ok((out, used))
    }
}
impl<'a, K, V> DecodeFromSlice<'a> for HashMap<K, V>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload + Eq + Hash + Ord,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, _) = inspect_seq_len_slice(bytes)?;
        validate_current_map_reservation(bytes, len)?;
        let allocation_bytes = owned_hash_table_allocation_bytes::<(K, V)>(len)?;
        reserve_decode_hash_table_allocation::<(K, V)>(len)?;
        let mut out = HashMap::new();
        out.try_reserve(len).map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(allocation_bytes),
        })?;
        let (_, used) = decode_map_entries::<K, V, _>(bytes, |key, value| {
            if out.insert(key, value).is_some() {
                return Err(Error::LengthMismatch);
            }
            Ok(())
        })?;
        Ok((out, used))
    }
}

impl<K, V> SerializePayload for BTreeMap<K, V>
where
    K: SerializePayload + Ord,
    V: SerializePayload,
{
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_ordered_map_entries(writer, self.len(), self.iter())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        map_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        map_encoded_len_exact(self.iter())
    }
}

impl<'a, K, V> DeserializePayload<'a> for BTreeMap<K, V>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<BTreeMap<K, V>>) -> Self {
        Self::try_deserialize(archived).expect("BTreeMap decode")
    }
    fn try_deserialize(archived: &'a Archived<BTreeMap<K, V>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (map, _used) = <BTreeMap<K, V> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(map)
    }
}

impl<K, V> SerializePayload for HashMap<K, V>
where
    K: SerializePayload + Eq + Hash + Ord,
    V: SerializePayload,
{
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let mut entries = Vec::new();
        let allocation_bytes = self
            .len()
            .checked_mul(core::mem::size_of::<(&K, &V)>())
            .ok_or_else(|| Error::LengthMismatch)?;
        reserve_decode_allocation(allocation_bytes)?;
        entries
            .try_reserve_exact(self.len())
            .map_err(|_| Error::AllocationFailed {
                bytes: limit_to_u64(allocation_bytes),
            })?;
        entries.extend(self.iter());
        entries.sort_unstable_by_key(|(ka, _)| *ka);
        write_ordered_map_entries(writer, entries.len(), entries.iter().copied())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        map_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        map_encoded_len_exact(self.iter())
    }
}

impl<'a, K, V> DeserializePayload<'a> for HashMap<K, V>
where
    K: for<'de> DeserializePayload<'de> + SerializePayload + Eq + Hash + Ord,
    V: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<HashMap<K, V>>) -> Self {
        Self::try_deserialize(archived).expect("HashMap decode")
    }
    fn try_deserialize(archived: &'a Archived<HashMap<K, V>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (map, _used) = <HashMap<K, V> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(map)
    }
}

impl<T> SerializePayload for BTreeSet<T>
where
    T: SerializePayload + Ord,
{
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        encode_seq_payloads::<T, _>(writer, self.iter())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        sequence_encoded_len_exact(self.iter())
    }
}

impl<'a, T> DeserializePayload<'a> for BTreeSet<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Ord,
{
    fn deserialize(archived: &'a Archived<BTreeSet<T>>) -> Self {
        Self::try_deserialize(archived).expect("BTreeSet decode")
    }
    fn try_deserialize(archived: &'a Archived<BTreeSet<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (set, _used) = <BTreeSet<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(set)
    }
}

impl<T> SerializePayload for HashSet<T>
where
    T: SerializePayload + Eq + Hash + Ord,
{
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let mut items = Vec::new();
        let allocation_bytes = self
            .len()
            .checked_mul(core::mem::size_of::<&T>())
            .ok_or_else(|| Error::LengthMismatch)?;
        reserve_decode_allocation(allocation_bytes)?;
        items
            .try_reserve_exact(self.len())
            .map_err(|_| Error::AllocationFailed {
                bytes: limit_to_u64(allocation_bytes),
            })?;
        items.extend(self.iter());
        items.sort_unstable();
        encode_seq_payloads::<T, _>(writer, items.iter().copied())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        sequence_encoded_len_exact(self.iter())
    }
}

impl<'a, T> DeserializePayload<'a> for HashSet<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload + Eq + Hash + Ord,
{
    fn deserialize(archived: &'a Archived<HashSet<T>>) -> Self {
        Self::try_deserialize(archived).expect("HashSet decode")
    }
    fn try_deserialize(archived: &'a Archived<HashSet<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (set, _used) = <HashSet<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(set)
    }
}
impl<'a, T> DecodeFromSlice<'a> for Box<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let _depth_guard = OwnedValueDecodeDepthGuard::enter()?;
        let (payload, used) = parse_owned_payload(bytes)?;
        let (value, consumed) = decode_field_canonical::<T>(payload)?;
        if consumed != payload.len() {
            return Err(Error::LengthMismatch);
        }
        if prepaid_validation_active() {
            return Ok((try_box_for_decode(value)?, used));
        }
        reserve_decode_box_allocation::<T>()?;
        Ok((Box::new(value), used))
    }
}
impl<'a, T> DecodeFromSlice<'a> for Rc<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let _depth_guard = OwnedValueDecodeDepthGuard::enter()?;
        let (payload, used) = parse_owned_payload(bytes)?;
        let (value, consumed) = decode_field_canonical::<T>(payload)?;
        if consumed != payload.len() {
            return Err(Error::LengthMismatch);
        }
        reserve_decode_rc_allocation::<T>()?;
        Ok((Rc::new(value), used))
    }
}
impl<'a, T> DecodeFromSlice<'a> for Arc<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let _depth_guard = OwnedValueDecodeDepthGuard::enter()?;
        let (payload, used) = parse_owned_payload(bytes)?;
        let (value, consumed) = decode_field_canonical::<T>(payload)?;
        if consumed != payload.len() {
            return Err(Error::LengthMismatch);
        }
        reserve_decode_arc_allocation::<T>()?;
        Ok((Arc::new(value), used))
    }
}
impl<'a, T: DecodeFromSlice<'a> + Copy> DecodeFromSlice<'a> for Cell<T> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (v, used) = T::decode_from_slice(bytes)?;
        Ok((Cell::new(v), used))
    }
}
impl<'a, T: DecodeFromSlice<'a>> DecodeFromSlice<'a> for RefCell<T> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (v, used) = T::decode_from_slice(bytes)?;
        Ok((RefCell::new(v), used))
    }
}
macro_rules! impl_decode_tuple_from_slice {
    ($( $name:ident $var:ident ),+ ) => {
        impl<'a, $( $name: DecodeFromSlice<'a> ),+> DecodeFromSlice<'a> for ( $( $name, )+ ) {
            fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
                let mut offset = 0usize;
                $(
                    let remaining = bytes.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
                    let (len, hdr) = read_len_dyn_slice(remaining)?;
                    offset = offset.checked_add(hdr).ok_or_else(|| Error::LengthMismatch)?;
                    let end = offset.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
                    let field = bytes.get(offset..end).ok_or_else(|| Error::LengthMismatch)?;
                    let _depth = DecodeDepthGuard::enter()?;
                    let ($var, used) = $name::decode_from_slice(field)?;
                    if used != len {
                        return Err(Error::LengthMismatch);
                    }
                    drop(_depth);
                    offset = end;
                )+
                Ok((( $( $var, )+ ), offset))
            }
        }
    };
}
impl_decode_tuple_from_slice!(A a, B b);
impl_decode_tuple_from_slice!(A a, B b, C c);
impl_decode_tuple_from_slice!(A a, B b, C c, D d);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g, H h);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g, H h, I i);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g, H h, I i, J j);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g, H h, I i, J j, K k);
impl_decode_tuple_from_slice!(A a, B b, C c, D d, E e, F f, G g, H h, I i, J j, K k, L l);
impl<'a, T> DecodeFromSlice<'a> for Option<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (payload, used) = prepared_option::option_payload_prefix(bytes, |_| {
            prepaid_validation_error("invalid option tag", || {
                Error::Message("invalid option tag".into())
            })
        })?;
        let value = match payload {
            None => None,
            Some(payload) => {
                let (value, consumed) = decode_field_canonical::<T>(payload)?;
                if consumed != payload.len() {
                    return Err(Error::LengthMismatch);
                }
                Some(value)
            }
        };
        record_slice_access(bytes, used);
        Ok((value, used))
    }
}
impl<'a, T: DecodeFromSlice<'a>, E: DecodeFromSlice<'a>> DecodeFromSlice<'a> for Result<T, E> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let tag = *bytes.first().ok_or_else(|| Error::LengthMismatch)?;
        record_slice_access(bytes, 1);
        match tag {
            0 => {
                let (len, hdr) = read_len_dyn_slice(&bytes[1..])?;
                let start = 1 + hdr;
                let end = start
                    .checked_add(len)
                    .ok_or_else(|| Error::LengthMismatch)?;
                if end > bytes.len() {
                    return Err(Error::LengthMismatch);
                }
                let _depth = DecodeDepthGuard::enter()?;
                let (val, used) = T::decode_from_slice(&bytes[start..end])?;
                record_slice_access(bytes, end);
                if used != len {
                    return Err(Error::LengthMismatch);
                }
                Ok((Ok(val), end))
            }
            1 => {
                let (len, hdr) = read_len_dyn_slice(&bytes[1..])?;
                let start = 1 + hdr;
                let end = start
                    .checked_add(len)
                    .ok_or_else(|| Error::LengthMismatch)?;
                if end > bytes.len() {
                    return Err(Error::LengthMismatch);
                }
                let _depth = DecodeDepthGuard::enter()?;
                let (err, used) = E::decode_from_slice(&bytes[start..end])?;
                record_slice_access(bytes, end);
                if used != len {
                    return Err(Error::LengthMismatch);
                }
                Ok((Err(err), end))
            }
            _ => Err(prepaid_validation_error("invalid result tag", || {
                Error::Message("invalid result tag".into())
            })),
        }
    }
}
impl<'a> DecodeFromSlice<'a> for Box<str> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        String::decode_from_slice(bytes).map(|(s, used)| (s.into_boxed_str(), used))
    }
}
impl<'a> DecodeFromSlice<'a> for Cow<'a, str> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        <&'a str as DecodeFromSlice>::decode_from_slice(bytes)
            .map(|(s, used)| (Cow::Borrowed(s), used))
    }
}
/// Magic bytes that identify a Norito archive.
pub const MAGIC: [u8; 4] = *b"NRT0";
/// Current major version of the format.
pub const VERSION_MAJOR: u8 = 0;
/// Empty V1 layout-flag set, used by fixtures that intentionally disable all
/// optional layouts.
pub const V1_LAYOUT_FLAGS: u8 = 0;
/// Current minor version of the format.
///
/// This stays `0` for v1. Header flags carry all active layout selections for a
/// payload, including the compact-length default.
pub const VERSION_MINOR: u8 = 0;
/// Minor version that declares the dense layout ([`WireLayout::Dense`]).
///
/// A dense header carries flag byte `0x00` and no alignment padding.
pub const VERSION_MINOR_DENSE: u8 = 1;
/// Compression algorithm used for the payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// No compression.
    None = 0,
    /// Zstd compression.
    Zstd = 1,
}
impl Compression {
    fn from_u8(value: u8) -> Result<Self, Error> {
        match value {
            0 => Ok(Self::None),
            1 => Ok(Self::Zstd),
            v => Err(Error::unsupported_compression(v)),
        }
    }
}
/// A fully validated frame exceeded this node's configured archive ceiling.
///
/// Only the slice validator can construct this report. A length and a limit alone
/// cannot establish that any payload exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("validated archive length {length} exceeds configured limit {limit}")]
pub struct ArchiveLimitRefusal {
    length: u64,
    limit: u64,
}

/// Use only after checking the complete frame, including its expanded length and checksum.
pub(crate) fn check_validated_archive_limit(length: u64, limit: u64) -> Result<(), Error> {
    if length > limit {
        return Err(Error::ConfiguredArchiveLimit(ArchiveLimitRefusal {
            length,
            limit,
        }));
    }
    Ok(())
}

/// Errors returned during serialization and deserialization.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// I/O failure when reading or writing.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Invalid magic bytes.
    #[error("invalid magic header")]
    InvalidMagic,
    /// Unsupported major version in the header.
    #[error("unsupported version {found} (expected {expected})")]
    UnsupportedVersion { found: u8, expected: u8 },
    /// Unsupported minor version.
    #[error("unsupported minor version {found:#04x} (supported mask {supported:#04x})")]
    UnsupportedMinorVersion { found: u8, supported: u8 },
    /// Unknown compression algorithm or unsupported in this build.
    #[error("unsupported compression {found} (supported {supported:?})")]
    UnsupportedCompression {
        found: u8,
        supported: &'static [Compression],
    },
    /// Stored length does not match data size.
    #[error("length mismatch")]
    LengthMismatch,
    /// A validated slice exceeds the configured ceiling on this node.
    #[error(transparent)]
    ConfiguredArchiveLimit(ArchiveLimitRefusal),
    /// An explicit archive bound, encoder size or unverified stream declaration exceeded its limit.
    #[error("archive length {length} exceeds limit {limit}")]
    ArchiveLengthExceeded { length: u64, limit: u64 },
    /// A decoded sequence declares more elements than the active decode scope permits.
    #[error("sequence length {length} exceeds decode limit {limit}")]
    SequenceLengthExceeded {
        /// Element count declared by the sequence header.
        length: u64,
        /// Maximum element count allowed by the active decode scope.
        limit: u64,
    },
    /// A length-delimited field exceeds its per-field decode limit.
    #[error("field length {length} exceeds decode limit {limit}")]
    FieldLengthExceeded {
        /// Byte length declared by the field header.
        length: u64,
        /// Maximum byte length allowed for one field.
        limit: u64,
    },
    /// Cumulative decoded elements exceed the active decode budget.
    #[error("cumulative element count {attempted} exceeds decode limit {limit}")]
    TotalElementsExceeded {
        /// Cumulative count after the attempted sequence.
        attempted: u64,
        /// Maximum cumulative element count.
        limit: u64,
    },
    /// Cumulative allocation accounting exceeds the active decode budget.
    #[error("cumulative allocation {attempted} bytes exceeds decode limit {limit}")]
    TotalAllocationExceeded {
        /// Cumulative byte count after the attempted allocation.
        attempted: u64,
        /// Maximum cumulative byte count.
        limit: u64,
    },
    /// Original decode-budget refusal with private, non-wire admission provenance.
    #[error(transparent)]
    ScopedDecodeResource(ScopedDecodeResourceError),
    /// A fallible raw allocation failed.
    #[error("failed to allocate {bytes} bytes while decoding")]
    AllocationFailed {
        /// Requested allocation size.
        bytes: u64,
    },
    /// A data-dependent recursive value exceeded the deterministic decode bound.
    #[error("{context} nesting depth {depth} exceeds limit {limit}")]
    NestingDepthExceeded {
        /// Attempted absolute recursive depth.
        depth: usize,
        /// Maximum recursive depth accepted for this value family.
        limit: usize,
        /// Value family whose recursive decoder reached the bound.
        context: &'static str,
    },
    /// Checksum verification failed.
    #[error("checksum mismatch")]
    ChecksumMismatch,
    /// Schema hash does not match expected type.
    #[error("schema mismatch")]
    SchemaMismatch,
    /// Encountered a payload that uses a feature not supported by this build.
    #[error("unsupported feature: {0}")]
    UnsupportedFeature(&'static str),
    /// Missing payload context for pointer-based decode path.
    #[error("missing payload context")]
    MissingPayloadContext,
    /// Layout flags were not provided, so the payload cannot be framed deterministically.
    #[error("missing layout flags")]
    MissingLayoutFlags,
    /// Header layout flags conflict with an active decode-flag guard.
    #[error("decode flags mismatch (header={header_flags:#04x}, active={active_flags:#04x})")]
    DecodeFlagsMismatch { header_flags: u8, active_flags: u8 },
    /// The frame is not the one canonical V1 representation accepted by an exact-encoding boundary.
    #[error("non-canonical encoding")]
    NonCanonicalEncoding,
    /// Invalid UTF-8 in string-like value.
    #[error("invalid utf8")]
    InvalidUtf8,
    /// JSON helper error (only available when the `json` feature is enabled).
    #[cfg(feature = "json")]
    #[error("json error: {0}")]
    Json(#[from] crate::json::Error),
    /// Invalid tag/discriminant during decode (Option/Result/enum).
    #[error("invalid tag {tag} while decoding {context}")]
    InvalidTag { context: &'static str, tag: u8 },
    /// A decoded value failed its fixed semantic validation. This category owns
    /// no dynamic diagnostic and does not alter any serialized wire layout.
    #[error("invalid {context}")]
    InvalidValue {
        /// Statically named value family whose validator rejected the input.
        context: &'static str,
    },
    /// NonZero value decoded as zero.
    #[error("non-zero value expected")]
    InvalidNonZero,
    /// A panic occurred during decode; returned when a decode guard intercepted a panic.
    #[error("panic during decode of {context}")]
    DecodePanic { context: &'static str },
    /// Payload base pointer does not satisfy a caller-required alignment.
    ///
    /// V1 decoders borrow payloads at any address and never return this error;
    /// it remains only for callers' exhaustive error mappings.
    #[error("payload misaligned (requires {align}-byte alignment, addr={addr:#x})")]
    Misaligned { align: usize, addr: usize },
    /// Custom error message.
    #[error("{0}")]
    Message(String),
}
/// Exact decode resource refusal, retained without allocating an error message.
///
/// This copyable value lets an enclosing error preserve the original refusal and
/// reconstruct [`Error`] at a nested codec boundary. It is not a wire type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeResourceError {
    /// A validated slice exceeds the configured ceiling on this node.
    ConfiguredArchiveLimit(ArchiveLimitRefusal),
    /// Archive byte length exceeds an explicit bound or a stream's early allocation limit.
    ArchiveLengthExceeded {
        /// Declared archive byte length.
        length: u64,
        /// Admitted archive byte limit.
        limit: u64,
    },
    /// Sequence element count exceeds the admitted limit.
    SequenceLengthExceeded {
        /// Declared element count.
        length: u64,
        /// Admitted element limit.
        limit: u64,
    },
    /// Field byte length exceeds the admitted limit.
    FieldLengthExceeded {
        /// Declared field byte length.
        length: u64,
        /// Admitted field byte limit.
        limit: u64,
    },
    /// Cumulative decoded elements exceed the admitted budget.
    TotalElementsExceeded {
        /// Attempted cumulative element count.
        attempted: u64,
        /// Admitted cumulative element limit.
        limit: u64,
    },
    /// Cumulative decode allocations exceed the admitted budget.
    TotalAllocationExceeded {
        /// Attempted cumulative allocation bytes.
        attempted: u64,
        /// Admitted cumulative allocation byte limit.
        limit: u64,
    },
    /// An admitted fallible allocation was refused.
    AllocationFailed {
        /// Requested allocation byte length.
        bytes: u64,
    },
    /// Recursive decoding exceeds the admitted depth.
    NestingDepthExceeded {
        /// Attempted absolute recursive depth.
        depth: usize,
        /// Admitted recursive depth limit.
        limit: usize,
        /// Statically named value family.
        context: &'static str,
    },
}

impl From<DecodeResourceError> for Error {
    fn from(error: DecodeResourceError) -> Self {
        match error {
            DecodeResourceError::ConfiguredArchiveLimit(original) => {
                Self::ConfiguredArchiveLimit(original)
            }
            DecodeResourceError::ArchiveLengthExceeded { length, limit } => {
                Self::ArchiveLengthExceeded { length, limit }
            }
            DecodeResourceError::SequenceLengthExceeded { length, limit } => {
                Self::SequenceLengthExceeded { length, limit }
            }
            DecodeResourceError::FieldLengthExceeded { length, limit } => {
                Self::FieldLengthExceeded { length, limit }
            }
            DecodeResourceError::TotalElementsExceeded { attempted, limit } => {
                Self::TotalElementsExceeded { attempted, limit }
            }
            DecodeResourceError::TotalAllocationExceeded { attempted, limit } => {
                Self::TotalAllocationExceeded { attempted, limit }
            }
            DecodeResourceError::AllocationFailed { bytes } => Self::AllocationFailed { bytes },
            DecodeResourceError::NestingDepthExceeded {
                depth,
                limit,
                context,
            } => Self::NestingDepthExceeded {
                depth,
                limit,
                context,
            },
        }
    }
}

impl std::fmt::Display for DecodeResourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&Error::from(*self), f)
    }
}

impl std::error::Error for DecodeResourceError {}

/// Errors returned by [`to_bytes_bounded`].
#[derive(Debug, thiserror::Error)]
pub enum BoundedEncodeError {
    /// The real counting pass exceeded the caller's complete frame budget.
    #[error("encoded frame requires {encoded_bytes} bytes but the limit is {max_bytes} bytes")]
    FrameTooLarge {
        /// Exact canonical frame length produced by the counting pass.
        encoded_bytes: usize,
        /// Maximum complete frame length accepted by the caller.
        max_bytes: usize,
    },
    /// Reserving the admitted complete frame failed.
    #[error("failed to reserve {bytes} bytes for bounded Norito encoding")]
    AllocationFailed {
        /// Complete frame allocation that was attempted.
        bytes: usize,
    },
    /// Canonical serialization failed or disagreed with its counting pass.
    #[error(transparent)]
    Serialization(#[from] Error),
}
impl Error {
    /// Return whether this error represents a terminal decode resource boundary.
    ///
    /// A caller must treat these failures as terminal rather than attempting
    /// more allocation or structural work after a budget rejected the input.
    #[doc(hidden)]
    #[must_use]
    pub const fn is_decode_resource_limit(&self) -> bool {
        self.decode_resource_error().is_some()
    }

    /// Copy the exact resource refusal without formatting or allocating.
    #[must_use]
    pub const fn decode_resource_error(&self) -> Option<DecodeResourceError> {
        Some(match *self {
            Self::ConfiguredArchiveLimit(original) => {
                DecodeResourceError::ConfiguredArchiveLimit(original)
            }
            Self::ArchiveLengthExceeded { length, limit } => {
                DecodeResourceError::ArchiveLengthExceeded { length, limit }
            }
            Self::SequenceLengthExceeded { length, limit } => {
                DecodeResourceError::SequenceLengthExceeded { length, limit }
            }
            Self::FieldLengthExceeded { length, limit } => {
                DecodeResourceError::FieldLengthExceeded { length, limit }
            }
            Self::TotalElementsExceeded { attempted, limit } => {
                DecodeResourceError::TotalElementsExceeded { attempted, limit }
            }
            Self::TotalAllocationExceeded { attempted, limit } => {
                DecodeResourceError::TotalAllocationExceeded { attempted, limit }
            }
            Self::ScopedDecodeResource(ref origin) => origin.resource(),
            Self::AllocationFailed { bytes } => DecodeResourceError::AllocationFailed { bytes },
            Self::NestingDepthExceeded {
                depth,
                limit,
                context,
            } => DecodeResourceError::NestingDepthExceeded {
                depth,
                limit,
                context,
            },
            _ => return None,
        })
    }
}
impl From<String> for Error {
    fn from(msg: String) -> Self {
        Self::Message(msg)
    }
}
impl From<&str> for Error {
    fn from(msg: &str) -> Self {
        msg.to_owned().into()
    }
}
impl Error {
    /// Construct a detailed length mismatch error while preserving the canonical variant.
    pub fn length_mismatch_detail(
        context: &'static str,
        offset: usize,
        required: usize,
        available: usize,
    ) -> Self {
        prepaid_validation_error(context, || {
            Self::Message(format!(
                "{context}: need {required} bytes at offset {offset}, but only {available} remain"
            ))
        })
    }
    /// Construct an invalid tag error with contextual information.
    pub fn invalid_tag(context: &'static str, tag: u8) -> Self {
        Self::InvalidTag { context, tag }
    }
    /// Construct a decode panic error annotated with the type being decoded.
    pub fn decode_panic(context: &'static str) -> Self {
        Self::DecodePanic { context }
    }
    /// Construct a misalignment error including the offending address.
    pub fn misaligned(align: usize, addr: *const u8) -> Self {
        Self::Misaligned {
            align,
            addr: addr as usize,
        }
    }
    fn supported_compressions() -> &'static [Compression] {
        #[cfg(feature = "compression")]
        {
            const SUPPORTED: &[Compression] = &[Compression::None, Compression::Zstd];
            SUPPORTED
        }
        #[cfg(not(feature = "compression"))]
        {
            const SUPPORTED: &[Compression] = &[Compression::None];
            SUPPORTED
        }
    }
    /// Construct an unsupported compression error using the default supported set.
    pub fn unsupported_compression(found: u8) -> Self {
        Self::UnsupportedCompression {
            found,
            supported: Self::supported_compressions(),
        }
    }
    /// Construct an unsupported compression error with an explicit supported list.
    pub fn unsupported_compression_with(found: u8, supported: &'static [Compression]) -> Self {
        Self::UnsupportedCompression { found, supported }
    }
}
/// Metadata header that prefixes every archive.
///
/// All serialized objects start with this structure.  It allows the
/// deserializer to validate the data before interpreting the payload.
#[derive(Debug, Clone, Copy)]
pub struct Header {
    /// Magic bytes for detection.
    pub magic: [u8; 4],
    /// Major format version.
    pub major: u8,
    /// Minor format version.
    pub minor: u8,
    /// Schema hash of serialized type.
    pub schema: [u8; 16],
    /// Compression algorithm used for the payload.
    pub compression: Compression,
    /// Uncompressed payload length.
    pub length: u64,
    /// CRC64 checksum of the payload.
    pub checksum: u64,
    /// Feature flags (stored in the final padding byte).
    pub flags: u8,
}
impl Header {
    /// Size of the serialized header in bytes.
    ///
    /// All fields add up to 40 bytes. We include a single padding byte at the end so that future
    /// extensions can reuse it without shifting the payload layout.
    pub const SIZE: usize = 4 + 1 + 1 + 16 + 1 + 8 + 8 + 1;
}
#[inline]
const fn payload_alignment_padding_for_align(align: usize) -> usize {
    if align <= 1 {
        return 0;
    }
    let remainder = Header::SIZE % align;
    if remainder == 0 { 0 } else { align - remainder }
}
#[inline]
pub(crate) fn payload_alignment_padding_for<T>() -> usize {
    payload_alignment_padding_for_align(archived_payload_align::<T>())
}
/// Padding between the header and the payload of a `T` frame in `layout`: the
/// type's alignment padding for minor-0 frames, none for dense frames.
///
/// Code that sizes or slices frames by hand uses this instead of recomputing
/// `Header::SIZE % align`, so dense frames are measured without padding.
#[must_use]
pub fn payload_padding_for_layout<T>(layout: WireLayout) -> usize {
    payload_padding_for::<T>(layout.code())
}
/// Padding between the header and the payload of a `T` frame in the layout
/// selected by `code`: the type's alignment padding for minor-0 frames, none
/// for dense frames.
#[inline]
pub(crate) fn payload_padding_for<T>(code: u8) -> usize {
    if is_dense_layout_code(code) {
        0
    } else {
        payload_alignment_padding_for::<T>()
    }
}
impl Default for Header {
    fn default() -> Self {
        Self::new([0; 16], 0, 0)
    }
}
impl Header {
    /// Create a new header with provided fields.
    ///
    /// This helper sets the magic bytes and current version while allowing the
    /// caller to specify the schema hash, payload length and checksum.
    pub fn new(schema: [u8; 16], length: u64, checksum: u64) -> Self {
        Self {
            magic: MAGIC,
            major: VERSION_MAJOR,
            minor: VERSION_MINOR,
            schema,
            compression: Compression::None,
            length,
            checksum,
            flags: 0,
        }
    }
    /// Create a header for a frame written in the layout selected by `code`.
    ///
    /// A minor-0 frame records `COMPACT_LEN` only when its payload emitted a
    /// compact length. A dense frame always carries minor `1` and flags `0x00`.
    pub(crate) fn for_layout_code(
        schema: [u8; 16],
        length: u64,
        checksum: u64,
        code: u8,
        compact_len_used: bool,
    ) -> Self {
        let mut header = Self::new(schema, length, checksum);
        if is_dense_layout_code(code) {
            header.minor = VERSION_MINOR_DENSE;
        } else {
            header.flags = finalized_encode_flags(code, compact_len_used);
        }
        header
    }
    /// Apply an already finalized context layout code: the dense code selects
    /// minor `1` with no flags, a minor-0 code is the flag byte itself.
    pub(crate) fn set_layout_code(&mut self, code: u8) {
        if is_dense_layout_code(code) {
            self.minor = VERSION_MINOR_DENSE;
            self.flags = 0;
        } else {
            self.minor = VERSION_MINOR;
            self.flags = code;
        }
    }
    /// The layout this header declares.
    ///
    /// [`Header::read`] admits only valid minor/flag pairs, so the result of a
    /// read header is always one of the three layouts.
    #[must_use]
    pub fn layout(&self) -> WireLayout {
        if self.minor == VERSION_MINOR_DENSE {
            WireLayout::Dense
        } else {
            WireLayout::from_code(self.flags)
        }
    }
    /// Context layout code of this header's layout (see [`WireLayout::code`]).
    #[must_use]
    pub fn layout_code(&self) -> u8 {
        self.layout().code()
    }
    /// Write the header to the given writer.
    fn write(&self, mut w: impl Write) -> Result<(), Error> {
        WireLayout::from_header(self.minor, self.flags)?;
        w.write_all(&self.magic)?;
        w.write_all(&[self.major])?;
        w.write_all(&[self.minor])?;
        w.write_all(&self.schema)?;
        w.write_all(&[self.compression as u8])?;
        w.write_all(&self.length.to_le_bytes())?;
        w.write_all(&self.checksum.to_le_bytes())?;
        w.write_all(&[self.flags])?; // flags in padding byte
        Ok(())
    }
    /// Read and validate one fixed-size Norito archive header.
    ///
    /// # Errors
    ///
    /// Returns an archive-header error when the magic, version, compression,
    /// feature flags, or fixed-width fields are invalid or incomplete.
    pub fn read(mut r: impl Read) -> Result<Self, Error> {
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if magic != MAGIC {
            return Err(Error::InvalidMagic);
        }
        let mut byte = [0u8; 1];
        r.read_exact(&mut byte)?;
        let major = byte[0];
        if major != VERSION_MAJOR {
            return Err(Error::UnsupportedVersion {
                found: major,
                expected: VERSION_MAJOR,
            });
        }
        r.read_exact(&mut byte)?;
        let minor = byte[0];
        if minor != VERSION_MINOR && minor != VERSION_MINOR_DENSE {
            return Err(Error::UnsupportedMinorVersion {
                found: minor,
                supported: VERSION_MINOR,
            });
        }
        let mut schema = [0u8; 16];
        r.read_exact(&mut schema)?;
        r.read_exact(&mut byte)?;
        let compression = Compression::from_u8(byte[0])?;
        // Fixed stack buffers retain the header's field-by-field validation and
        // short-read semantics without exposing a general byte-order API.
        let mut word = [0u8; 8];
        r.read_exact(&mut word)?;
        let length = u64::from_le_bytes(word);
        r.read_exact(&mut word)?;
        let checksum = u64::from_le_bytes(word);
        r.read_exact(&mut byte)?;
        let flags = byte[0];
        WireLayout::from_header(minor, flags)?;
        Ok(Self {
            magic,
            major,
            minor,
            schema,
            compression,
            length,
            checksum,
            flags,
        })
    }
}
/// Typed frame serialization with one declared protocol identity.
///
/// Implement [`SerializePayload`] for bytes and [`crate::NoritoSchema`] for
/// identity. The blanket implementation makes that pair the sole framing
/// contract; [`crate::schema::identity::frame_hash`] selects the header digest.
/// Erased field writers use [`SerializePayload`] directly.
pub trait NoritoSerialize: SerializePayload + crate::NoritoSchema {}

impl<T: SerializePayload + crate::NoritoSchema + ?Sized> NoritoSerialize for T {}
/// Object-safe serialization of bare Norito payloads.
///
/// This contract owns bytes and encoded-size hints. It carries no root-frame
/// identity; borrowed field views and erased writers use it directly.
/// Use [`NoritoSerialize`] for a type that can be written as a typed frame.
/// A payload-only derived struct supports bare encoding:
///
/// ```
/// #[derive(norito::SerializePayload)]
/// struct Field<T>(T);
/// struct Leaf(u32);
/// impl norito::SerializePayload for Leaf {
///     fn serialize(
///         &self,
///         writer: &mut norito::core::Encoder<'_>,
///     ) -> Result<(), norito::Error> {
///         norito::SerializePayload::serialize(&self.0, writer)
///     }
/// }
/// let payload = norito::codec::Encode::encode(&Field(Leaf(7)));
/// assert!(!payload.is_empty());
/// ```
///
/// Frame identities belong to `NoritoSchema`; the old codec attribute is rejected:
///
/// ```compile_fail
/// #[derive(norito::SerializePayload)]
/// #[norito(schema_name = "example.Field")]
/// struct Field(u32);
/// ```
///
/// Payload derives support structs and enums, and reject unions:
///
/// ```compile_fail
/// #[derive(norito::SerializePayload)]
/// union Field {
///     value: u32,
/// }
/// ```
///
/// A payload-only derive cannot enter a typed frame:
///
/// ```compile_fail
/// #[derive(norito::SerializePayload)]
/// struct Field(u32);
/// let _ = norito::to_bytes(&Field(7));
/// ```
pub trait SerializePayload {
    /// Serialize `self` into the encoder.
    fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), Error>;
    /// Optional hint: estimated encoded byte length for `self`.
    ///
    /// Implementations should return `Some(len)` when the exact or a tight upper-bound length is
    /// cheap to compute, otherwise return `None`. Canonical encoders do not trust this value for
    /// framing, admission, or allocation; callers may use it only as a diagnostic estimate.
    fn encoded_len_hint(&self) -> Option<usize> {
        None
    }
    /// Exact encoded length for this value, if cheaply computable.
    ///
    /// Returns the exact number of bytes that `serialize()` will write for the archived payload
    /// (excluding the outer Norito header). Implementations should avoid expensive work; return
    /// `None` when exact sizing is not readily available.
    fn encoded_len_exact(&self) -> Option<usize> {
        None
    }
    /// Codec-internal byte view of one-byte element payloads.
    ///
    /// Only `u8` returns `Some(values)`: each value's complete payload is that one byte. Element
    /// framed sequences and arrays use it to emit `[len = 1][byte]` framing in blocks instead of
    /// measuring every element; the emitted bytes are identical. Other implementations must keep
    /// this default, because a different view would change the wire bytes.
    #[doc(hidden)]
    #[inline]
    fn __norito_byte_elements(values: &[Self]) -> Option<&[u8]>
    where
        Self: Sized,
    {
        let _ = values;
        None
    }
}
/// Serialize a value into an arbitrary writer after erasing its concrete type.
///
/// This is intended for codec internals and generated implementations. Normal
/// callers should use the framed encoding helpers such as [`to_bytes`].
#[doc(hidden)]
pub fn serialize_to_writer(
    value: &dyn SerializePayload,
    writer: &mut dyn Write,
) -> Result<(), Error> {
    let mut encoder = Encoder::new(writer);
    value.serialize(&mut encoder)
}
/// Serialize a value directly and reject a mismatch with its counted length.
///
/// This is a codec-internal seam used by counted length-prefixed writers (`write_counted_payload`).
/// Callers count the payload first and emit its length, then use this helper to ensure a stateful
/// serializer cannot invalidate the emitted length without retaining a second payload-sized buffer.
/// A write beyond `expected_len` is rejected before it reaches `writer`; a shorter successful pass
/// is rejected by the final equality check.
#[doc(hidden)]
pub fn serialize_to_writer_exact<W: Write>(
    value: &dyn SerializePayload,
    writer: &mut W,
    expected_len: usize,
) -> Result<(), Error> {
    let mut exact = ExactLengthWriter::new(writer, expected_len);
    let result = serialize_to_writer(value, &mut exact);
    if exact.rejected_write() {
        return Err(Error::LengthMismatch);
    }
    result?;
    (exact.written_len() == expected_len)
        .then_some(())
        .ok_or_else(|| Error::LengthMismatch)
}
// Call only after this codec path has measured this same value. The public
// serialize_to_writer_exact seam deliberately always validates actual bytes:
// its caller-supplied expected_len is not evidence for a counting destination.
fn write_counted_payload(
    value: &dyn SerializePayload,
    writer: &mut Encoder<'_>,
    measured_len: usize,
) -> Result<(), Error> {
    if writer.count_measured_bytes(measured_len)? {
        Ok(())
    } else {
        writer.with_exact_length(measured_len, |writer| {
            let _work = encode_work::ValueGuard::enter()?;
            value.serialize(writer)
        })
    }
}
/// Serialize a value by appending directly to a byte vector.
///
/// This is the buffer-specialized counterpart to [`serialize_to_writer`] used
/// by generated length-delimited field encoders.
#[doc(hidden)]
pub fn serialize_to_buffer(
    value: &dyn SerializePayload,
    buffer: &mut Vec<u8>,
) -> Result<(), Error> {
    let mut encoder = Encoder::for_buffer(buffer);
    value.serialize(&mut encoder)
}
/// Typed frame decoding contract.
///
/// Framed readers validate this identity before invoking payload reconstruction.
/// Bare fields implement [`DeserializePayload`] without a frame identity.
pub trait NoritoDeserialize<'a>: DeserializePayload<'a> + crate::NoritoSchema {}

impl<'a, T: DeserializePayload<'a> + crate::NoritoSchema> NoritoDeserialize<'a> for T {}

/// Reconstruct a value from its bounded archived payload, without a frame identity.
///
/// The archived reference is an address marker into the active payload context;
/// it is never a reference to a reconstructed Rust value. Fallible implementations
/// must reject invalid fields and preserve the active resource limits.
///
/// A payload implementation alone cannot be used as a typed frame decoder:
///
/// ```compile_fail
/// #[derive(norito::SerializePayload, norito::DeserializePayload)]
/// struct Field(u32);
/// let _ = norito::core::from_bytes::<Field>(&[]);
/// ```
///
/// This restriction also applies through collections:
///
/// ```compile_fail
/// #[derive(norito::SerializePayload, norito::DeserializePayload)]
/// struct Field(u32);
/// let _ = norito::core::from_bytes::<Vec<Field>>(&[]);
/// ```
pub trait DeserializePayload<'a>: Sized {
    /// Reconstruct a valid value, panicking if a fallible decoder rejects it.
    /// Prefer [`Self::try_deserialize`] for untrusted input.
    fn deserialize(archived: &'a Archived<Self>) -> Self;

    /// Reconstruct a value while preserving typed validation failures.
    ///
    /// Infallible implementations may inherit this default. Implementations
    /// that can reject input must override it instead of relying on a panic.
    fn try_deserialize(archived: &'a Archived<Self>) -> Result<Self, Error> {
        Ok(Self::deserialize(archived))
    }

    /// Codec-internal reconstruction of one-byte element payloads.
    ///
    /// Only `u8` returns `Ok`: element-framed byte sequences validate their canonical
    /// `[len = 1][byte]` framing, then reuse the decoded bytes without a per-element field
    /// decoder. Other implementations must keep this default and return the bytes unchanged.
    #[doc(hidden)]
    #[inline]
    fn __norito_from_byte_elements(bytes: Vec<u8>) -> Result<Vec<Self>, Vec<u8>> {
        Err(bytes)
    }

    /// Codec-internal payload width of a fixed-width scalar.
    ///
    /// `Some(width)` declares that every canonical payload of this type is
    /// exactly `width` bytes and that [`Self::__norito_scalar`] reconstructs it
    /// from those bytes alone, exactly as [`Self::try_deserialize`] does and
    /// without panicking. Field framing then decodes it in place instead of
    /// installing a nested payload context. Only the codec's own scalars set
    /// this; every other implementation must keep `None`.
    #[doc(hidden)]
    const __NORITO_SCALAR_WIDTH: Option<usize> = None;

    /// Codec-internal reconstruction from exactly [`Self::__NORITO_SCALAR_WIDTH`] bytes.
    #[doc(hidden)]
    #[inline]
    fn __norito_scalar(_payload: &[u8]) -> Result<Self, Error> {
        Err(Error::LengthMismatch)
    }
}
/// The exact bytes of a fixed-width scalar payload.
#[inline]
fn scalar_payload<const N: usize>(payload: &[u8]) -> Result<[u8; N], Error> {
    match payload.first_chunk::<N>() {
        Some(bytes) if payload.len() == N => Ok(*bytes),
        _ => Err(Error::LengthMismatch),
    }
}
/// Opaque address marker for the archived bytes of `T`.
///
/// This type deliberately does not contain a `T`. Archived payload bytes are wire data and may not
/// be a valid in-memory Rust value (for example, before a fallible decoder validates a niche or
/// enum tag). Decoders use this marker's address together with the active payload context; they
/// must not treat the marker itself as a reconstructed `T`.
///
/// A marker exists only by reference, and only for borrowed bytes:
/// [`Archived::start_of`] (behind [`archived_from_slice`], [`ArchivedFrame`] and
/// [`ArchivedBox`]) places it at the first byte of a non-empty slice, and every
/// empty slice maps to one shared dangling address that locates no bytes. The
/// type has no public constructor and is neither `Clone` nor `Copy`, so safe
/// code cannot conjure a marker at another address. [`payload_slice`] and
/// [`payload_range`] rely on this to bound what they return by the marker's
/// lifetime.
#[repr(C)]
pub struct Archived<T: ?Sized> {
    _marker: PhantomData<T>,
}
/// The one address shared by every marker taken from an empty slice.
#[inline]
fn empty_marker_ptr() -> *const u8 {
    core::ptr::NonNull::<u8>::dangling().as_ptr()
}
/// The marker of an empty slice.
#[inline]
pub(crate) fn empty_archived_marker<'a, T: ?Sized>() -> &'a Archived<T> {
    // SAFETY: every `Archived<_>` is a zero-sized, byte-aligned marker, so the
    // non-null dangling pointer is a valid reference to one. The marker
    // borrows nothing, and the accessors map its address to empty slices only.
    unsafe { &*empty_marker_ptr().cast::<Archived<T>>() }
}
/// Return the archived marker at the start of a borrowed payload span.
///
/// A non-empty span yields a marker at its first byte, which lies inside the
/// span's allocation. An empty span yields the shared empty marker instead of
/// its own address: that address may be one past the end of a buffer and
/// coincide with the first byte of an adjacent payload, whose bytes the marker
/// does not borrow.
#[inline]
pub(crate) fn borrowed_archived_marker<T: ?Sized>(bytes: &[u8]) -> &Archived<T> {
    if bytes.is_empty() {
        return empty_archived_marker();
    }
    // SAFETY: a non-empty slice's pointer is non-null and in bounds, and a
    // zero-sized, byte-aligned marker is dereferenceable there. The marker
    // borrows the span, so it cannot outlive the payload bytes.
    unsafe { &*bytes.as_ptr().cast::<Archived<T>>() }
}
/// Decode one declared child span of a composite payload in place.
///
/// The enclosing context records the complete declared span before the child
/// context covering exactly `field` is installed. The child cannot read sibling
/// bytes, and neither an alignment copy nor its allocation charge is needed.
fn decode_borrowed_child<'a, T: DeserializePayload<'a> + 'a>(field: &'a [u8]) -> Result<T, Error> {
    record_slice_access(field, field.len());
    let _child = PayloadCtxGuard::enter(field);
    let archived = borrowed_archived_marker::<T>(field);
    guarded_try_deserialize(|| T::try_deserialize(archived))
}
/// Return the logical archived-storage footprint associated with `T`.
///
/// This is intentionally separate from `size_of::<Archived<T>>()`: an
/// [`Archived`] value is only an address marker, while payload allocation and
/// framing still use the wire type's established storage footprint.
#[inline]
pub const fn archived_payload_size<T>() -> usize {
    core::mem::size_of::<T>()
}
/// Return the archived payload alignment associated with `T`.
///
/// The marker itself has byte alignment. Framing and temporary-storage code
/// must use this function when preserving the canonical payload layout.
#[inline]
pub const fn archived_payload_align<T>() -> usize {
    core::mem::align_of::<T>()
}
#[inline]
fn try_read_archived_bytes<T: ?Sized, const N: usize>(
    archived: &Archived<T>,
) -> Result<[u8; N], Error> {
    let payload = payload_range(archived, N)?;
    let mut bytes = [0_u8; N];
    bytes.copy_from_slice(payload);
    Ok(bytes)
}
#[inline]
fn read_archived_bytes<T: ?Sized, const N: usize>(archived: &Archived<T>) -> [u8; N] {
    try_read_archived_bytes(archived).expect("archived scalar footprint")
}
impl<T: ?Sized> Archived<T> {
    /// The marker at the start of `bytes`, borrowing them.
    ///
    /// This validates nothing: decoders still read through the active payload
    /// context, which must cover `bytes` while they run (see
    /// [`with_payload_ctx`]). A marker for an empty slice locates no bytes.
    #[inline]
    pub fn start_of(bytes: &[u8]) -> &Archived<T> {
        borrowed_archived_marker(bytes)
    }
    /// Retag this archived-byte address for another decoder.
    ///
    /// Every `Archived<_>` is the same opaque zero-sized address marker, so this
    /// operation does not reinterpret a Rust `T` as a Rust `U`. The target
    /// decoder remains responsible for validating the wire bytes at the
    /// marker's address against its own schema and payload bounds.
    #[allow(unsafe_code)]
    pub fn cast<U>(&self) -> &Archived<U> {
        // SAFETY: `Archived<T>` and `Archived<U>` are both zero-sized,
        // byte-aligned markers; changing the phantom type preserves the
        // reference's layout and address.
        unsafe { &*core::ptr::from_ref(self).cast::<Archived<U>>() }
    }
}
/// Borrowed handle to an archived value at the start of a byte slice.
///
/// The marker is zero-sized and byte-aligned, and decoders read only through
/// the bounded payload context, so the input is borrowed in place at any address.
pub struct ArchivedRef<'a, T: ?Sized> {
    bytes: &'a [u8],
    _marker: PhantomData<&'a Archived<T>>,
}
impl<'a, T: ?Sized> ArchivedRef<'a, T> {
    /// Return the typed marker at the start of the archived payload.
    ///
    /// The marker does not contain a `T` and borrows [`Self::bytes`]. Decoders
    /// read through it only while a payload context covers those bytes:
    /// [`Self::try_deserialize`] installs one, or see [`with_payload_ctx`].
    #[inline]
    pub fn archived(&self) -> &'a Archived<T> {
        borrowed_archived_marker(self.bytes)
    }
    /// Underlying byte slice backing the archived value.
    #[inline]
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
    /// Retag the payload-start marker for a different decoder.
    ///
    /// This preserves only the marker address; it neither validates the bytes
    /// nor grants the target decoder access beyond [`Self::bytes`].
    #[inline]
    pub fn cast<U>(&self) -> &'a Archived<U> {
        self.archived().cast::<U>()
    }
}
impl<'a, T: DeserializePayload<'a>> ArchivedRef<'a, T> {
    /// Decode the value with [`Self::bytes`] installed as the payload context,
    /// keeping the schema and layout flags already in force.
    ///
    /// # Errors
    ///
    /// Returns the decoder's validation or resource error.
    #[inline]
    pub fn try_deserialize(&self) -> Result<T, Error> {
        with_payload_ctx(self.bytes, || T::try_deserialize(self.archived()))
    }
    /// [`Self::try_deserialize`], panicking if the decoder rejects the bytes.
    #[inline]
    pub fn deserialize(&self) -> T {
        with_payload_ctx(self.bytes, || T::deserialize(self.archived()))
    }
}
impl<T: ?Sized> std::convert::AsRef<Archived<T>> for ArchivedRef<'_, T> {
    #[inline]
    fn as_ref(&self) -> &Archived<T> {
        self.archived()
    }
}
impl<T: ?Sized> std::ops::Deref for ArchivedRef<'_, T> {
    type Target = Archived<T>;
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.archived()
    }
}
/// A validated typed frame borrowed from the input, returned by [`from_bytes`].
///
/// The header, checksum, schema and padding are checked; the payload is
/// decoded by [`Self::try_deserialize`], which installs the frame's payload,
/// schema and layout flags as the context only while the decoder runs. The
/// handle deliberately does not dereference to [`Archived`]: decoding a marker
/// outside such a context fails with [`Error::MissingPayloadContext`].
pub struct ArchivedFrame<'a, T> {
    payload: &'a [u8],
    schema: [u8; 16],
    flags: u8,
    _marker: PhantomData<fn() -> T>,
}
impl<'a, T> ArchivedFrame<'a, T> {
    /// The validated payload bytes after the header and its padding.
    #[inline]
    pub fn bytes(&self) -> &'a [u8] {
        self.payload
    }
    /// The header's layout flags.
    #[inline]
    pub fn flags(&self) -> u8 {
        self.flags
    }
    /// The header's frame schema hash.
    #[inline]
    pub fn schema(&self) -> [u8; 16] {
        self.schema
    }
    /// The marker at the start of the payload, for decoding inside
    /// [`with_payload_ctx_schema_and_flags`] with [`Self::schema`] and
    /// [`Self::flags`].
    #[inline]
    pub fn archived(&self) -> &'a Archived<T> {
        borrowed_archived_marker(self.payload)
    }
}
impl<'a, T: DeserializePayload<'a> + 'a> ArchivedFrame<'a, T> {
    /// Decode the payload under the frame's schema and layout flags.
    ///
    /// # Errors
    ///
    /// Returns the decoder's validation or resource error.
    #[inline]
    pub fn try_deserialize(&self) -> Result<T, Error> {
        with_payload_ctx_schema_and_flags(self.payload, self.schema, self.flags, || {
            T::try_deserialize(self.archived())
        })
    }
    /// [`Self::try_deserialize`], panicking if the decoder rejects the payload.
    #[inline]
    pub fn deserialize(&self) -> T {
        with_payload_ctx_schema_and_flags(self.payload, self.schema, self.flags, || {
            T::deserialize(self.archived())
        })
    }
}
/// Owned archived payload, returned by [`from_compressed_bytes`].
///
/// This owns the decompressed payload bytes with their frame's schema and
/// layout flags. Like [`ArchivedFrame`] it installs the payload context only
/// while [`Self::try_deserialize`] runs and does not dereference to
/// [`Archived`].
pub struct ArchivedBox<T> {
    buffer: Vec<u8>,
    schema: [u8; 16],
    flags: u8,
    _marker: PhantomData<fn() -> T>,
}
impl<T> ArchivedBox<T> {
    #[inline]
    pub(crate) fn from_payload(payload: Vec<u8>, schema: [u8; 16], flags: u8) -> Self {
        Self {
            buffer: payload,
            schema,
            flags,
            _marker: PhantomData,
        }
    }
    /// The marker at the start of the owned payload, for decoding inside
    /// [`with_payload_ctx_schema_and_flags`] with [`Self::schema`] and
    /// [`Self::flags`].
    #[inline]
    pub fn archived(&self) -> &Archived<T> {
        borrowed_archived_marker(&self.buffer)
    }
    /// Underlying archived bytes.
    #[inline]
    pub fn bytes(&self) -> &[u8] {
        &self.buffer
    }
    /// The header's layout flags.
    #[inline]
    pub fn flags(&self) -> u8 {
        self.flags
    }
    /// The header's frame schema hash.
    #[inline]
    pub fn schema(&self) -> [u8; 16] {
        self.schema
    }
    /// Decode the payload under the frame's schema and layout flags.
    ///
    /// # Errors
    ///
    /// Returns the decoder's validation or resource error.
    #[inline]
    pub fn try_deserialize<'a>(&'a self) -> Result<T, Error>
    where
        T: DeserializePayload<'a>,
    {
        with_payload_ctx_schema_and_flags(&self.buffer, self.schema, self.flags, || {
            T::try_deserialize(self.archived())
        })
    }
    /// [`Self::try_deserialize`], panicking if the decoder rejects the payload.
    #[inline]
    pub fn deserialize<'a>(&'a self) -> T
    where
        T: DeserializePayload<'a>,
    {
        with_payload_ctx_schema_and_flags(&self.buffer, self.schema, self.flags, || {
            T::deserialize(self.archived())
        })
    }
}
/// Interpret `bytes` as an archived value and ensure the slice is large enough.
///
/// This validates the archived footprint and borrows the payload in place;
/// input alignment is irrelevant. Payload structure and offsets are validated
/// by the subsequent fallible [`DeserializePayload::try_deserialize`] call.
///
/// # Errors
///
/// Returns an error if `bytes` is shorter than the minimum archived footprint for `T`.
#[inline]
pub fn archived_from_slice<'a, T>(bytes: &'a [u8]) -> Result<ArchivedRef<'a, T>, Error> {
    let min = archived_payload_size::<T>();
    if min > 0 && bytes.len() < min {
        return Err(Error::LengthMismatch);
    }
    Ok(ArchivedRef {
        bytes,
        _marker: PhantomData,
    })
}

/// Borrowed payload prepared for a derive-generated slice decoder.
///
/// The caller's bytes are used in place: archived markers are byte-aligned and
/// decoders read only through the bounded payload context, so neither alignment
/// copies nor zero padding beyond the logical payload are needed.
#[doc(hidden)]
pub struct PreparedDecodeSlice<'a> {
    bytes: &'a [u8],
}

impl PreparedDecodeSlice<'_> {
    /// Return the logical length of the caller-provided payload.
    #[doc(hidden)]
    #[inline]
    pub fn logical_len(&self) -> usize {
        self.bytes.len()
    }

    /// Return the caller-provided payload bytes.
    #[doc(hidden)]
    #[inline]
    pub fn bytes(&self) -> &[u8] {
        self.bytes
    }

    /// Return an archived marker at the start of the prepared payload.
    #[doc(hidden)]
    #[inline]
    pub fn archived<T>(&self) -> &Archived<T> {
        borrowed_archived_marker(self.bytes)
    }
}

/// Prepare one derive-generated archived payload.
///
/// A type with a nonzero in-memory footprint still rejects an empty payload.
/// The alignment argument is retained for existing generated call sites; it no
/// longer selects a copy because the payload is always borrowed in place.
#[doc(hidden)]
#[inline]
pub fn prepare_decode_from_slice(
    bytes: &[u8],
    minimum_size: usize,
    _alignment: usize,
) -> Result<PreparedDecodeSlice<'_>, Error> {
    if minimum_size > 0 && bytes.is_empty() {
        return Err(Error::LengthMismatch);
    }
    Ok(PreparedDecodeSlice { bytes })
}

/// Decode a prepared prefix through its layout-aware payload implementation.
///
/// Generated named-record decoders report their consumed offset through
/// [`finish_context_fields`]. A fresh prefix context permits trailing caller
/// bytes while retaining that exact offset, including a valid zero-byte value.
/// Nested fields retain their canonical boundaries and the caller's resource
/// budgets. This boundary does not require a serializer or frame identity.
#[doc(hidden)]
#[inline]
pub fn decode_prepared_slice_prefix<'de, T>(
    prepared: &'de PreparedDecodeSlice<'_>,
) -> Result<(T, usize), Error>
where
    T: DeserializePayload<'de> + 'de,
{
    let _flags = enter_field_codec_flags();
    let _payload = PayloadCtxGuard::enter(prepared.bytes());
    let _boundary = FieldDecodeBoundaryGuard::enter(FieldDecodeBoundary::Prefix);
    let value = T::try_deserialize(prepared.archived::<T>())?;
    let used = payload_ctx_max_access().ok_or_else(|| Error::MissingPayloadContext)?;
    if used > prepared.logical_len() {
        return Err(Error::LengthMismatch);
    }
    Ok((value, used))
}

impl SerializePayload for u8 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&[*self])?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(1)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(1)
    }
    #[inline]
    fn __norito_byte_elements(values: &[Self]) -> Option<&[u8]> {
        Some(values)
    }
}

impl<'a> DeserializePayload<'a> for u8 {
    fn deserialize(archived: &'a Archived<u8>) -> Self {
        read_archived_bytes::<_, 1>(archived)[0]
    }
    fn try_deserialize(archived: &'a Archived<u8>) -> Result<Self, Error> {
        byte_sequence::read_byte_value(&try_read_archived_bytes::<_, 1>(archived)?)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(1);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        byte_sequence::read_byte_value(&scalar_payload::<1>(payload)?)
    }
    #[inline]
    fn __norito_from_byte_elements(bytes: Vec<u8>) -> Result<Vec<Self>, Vec<u8>> {
        Ok(bytes)
    }
}

impl SerializePayload for i8 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&[*self as u8])?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(1)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(1)
    }
}

impl<'a> DeserializePayload<'a> for i8 {
    fn deserialize(archived: &'a Archived<i8>) -> Self {
        i8::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<i8>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(i8::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(1);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(i8::from_le_bytes)
    }
}

impl SerializePayload for u16 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(2)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(2)
    }
}

impl<'a> DeserializePayload<'a> for u16 {
    fn deserialize(archived: &'a Archived<u16>) -> Self {
        u16::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<u16>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(u16::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(2);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(u16::from_le_bytes)
    }
}

impl SerializePayload for NonZeroU16 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.get().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.get().encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.get().encoded_len_exact()
    }
}

impl<'a> DeserializePayload<'a> for NonZeroU16 {
    fn deserialize(archived: &'a Archived<NonZeroU16>) -> Self {
        let val_arch: &Archived<u16> = archived.cast();
        let value = <u16 as DeserializePayload>::deserialize(val_arch);
        NonZeroU16::new(value).expect("non-zero")
    }
    fn try_deserialize(archived: &'a Archived<NonZeroU16>) -> Result<Self, Error> {
        let val_arch: &Archived<u16> = archived.cast();
        let value = <u16 as DeserializePayload>::try_deserialize(val_arch)?;
        NonZeroU16::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(2);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        let value = <u16 as DeserializePayload>::__norito_scalar(payload)?;
        NonZeroU16::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
}

impl SerializePayload for i16 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(2)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(2)
    }
}

impl<'a> DeserializePayload<'a> for i16 {
    fn deserialize(archived: &'a Archived<i16>) -> Self {
        i16::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<i16>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(i16::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(2);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(i16::from_le_bytes)
    }
}

impl SerializePayload for u32 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(4)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(4)
    }
}

impl<'a> DeserializePayload<'a> for u32 {
    fn deserialize(archived: &'a Archived<u32>) -> Self {
        u32::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<u32>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(u32::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(4);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(u32::from_le_bytes)
    }
}

impl SerializePayload for NonZeroU32 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.get().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.get().encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.get().encoded_len_exact()
    }
}

impl<'a> DeserializePayload<'a> for NonZeroU32 {
    fn deserialize(archived: &'a Archived<NonZeroU32>) -> Self {
        let val_arch: &Archived<u32> = archived.cast();
        let value = <u32 as DeserializePayload>::deserialize(val_arch);
        NonZeroU32::new(value).expect("non-zero")
    }
    fn try_deserialize(archived: &'a Archived<NonZeroU32>) -> Result<Self, Error> {
        let val_arch: &Archived<u32> = archived.cast();
        let value = <u32 as DeserializePayload>::try_deserialize(val_arch)?;
        NonZeroU32::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(4);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        let value = <u32 as DeserializePayload>::__norito_scalar(payload)?;
        NonZeroU32::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
}

impl SerializePayload for bool {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&[*self as u8])?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(1)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(1)
    }
}

impl<'a> DeserializePayload<'a> for bool {
    fn deserialize(archived: &'a Archived<bool>) -> Self {
        Self::try_deserialize(archived).expect("invalid bool")
    }
    fn try_deserialize(archived: &'a Archived<bool>) -> Result<Self, Error> {
        bool_from_tag(<u8 as DeserializePayload>::try_deserialize(
            archived.cast(),
        )?)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(1);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        bool_from_tag(<u8 as DeserializePayload>::__norito_scalar(payload)?)
    }
}
/// The canonical boolean for a wire tag; only `0` and `1` are values.
#[inline]
fn bool_from_tag(tag: u8) -> Result<bool, Error> {
    match tag {
        0 => Ok(false),
        1 => Ok(true),
        tag => Err(Error::invalid_tag("bool", tag)),
    }
}

impl SerializePayload for char {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&(*self as u32).to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(4)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(4)
    }
}

impl<'a> DeserializePayload<'a> for char {
    fn deserialize(archived: &'a Archived<char>) -> Self {
        let v = <u32 as DeserializePayload>::deserialize(archived.cast());
        char::from_u32(v).expect("invalid char")
    }
    fn try_deserialize(archived: &'a Archived<char>) -> Result<Self, Error> {
        char_from_scalar(<u32 as DeserializePayload>::try_deserialize(
            archived.cast(),
        )?)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(4);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        char_from_scalar(<u32 as DeserializePayload>::__norito_scalar(payload)?)
    }
}
/// The character for a wire value; surrogates and out-of-range values are rejected.
#[inline]
fn char_from_scalar(value: u32) -> Result<char, Error> {
    char::from_u32(value).ok_or_else(|| {
        prepaid_validation_error("invalid Unicode scalar value", || {
            Error::Message(format!("invalid Unicode scalar value {value:#x}"))
        })
    })
}

impl SerializePayload for () {
    fn serialize(&self, _encoder: &mut Encoder<'_>) -> Result<(), Error> {
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(0)
    }
}

impl<'a> DeserializePayload<'a> for () {
    fn deserialize(_archived: &'a Archived<()>) -> Self {
        // unit type has no data
    }
}

impl<T> SerializePayload for PhantomData<T> {
    fn serialize(&self, _encoder: &mut Encoder<'_>) -> Result<(), Error> {
        Ok(())
    }
}

impl<'a, T> DeserializePayload<'a> for PhantomData<T> {
    fn deserialize(_archived: &'a Archived<PhantomData<T>>) -> Self {
        PhantomData
    }
}
impl<'a, T> DecodeFromSlice<'a> for PhantomData<T> {
    fn decode_from_slice(_bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        Ok((PhantomData, 0))
    }
}

impl SerializePayload for i32 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(4)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(4)
    }
}

impl<'a> DeserializePayload<'a> for i32 {
    fn deserialize(archived: &'a Archived<i32>) -> Self {
        i32::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<i32>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(i32::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(4);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(i32::from_le_bytes)
    }
}

impl SerializePayload for u64 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(8)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(8)
    }
}

impl<'a> DeserializePayload<'a> for u64 {
    fn deserialize(archived: &'a Archived<u64>) -> Self {
        u64::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<u64>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(u64::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(u64::from_le_bytes)
    }
}

impl SerializePayload for NonZeroU64 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.get().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.get().encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.get().encoded_len_exact()
    }
}

impl<'a> DeserializePayload<'a> for NonZeroU64 {
    fn deserialize(archived: &'a Archived<NonZeroU64>) -> Self {
        let val_arch: &Archived<u64> = archived.cast();
        let value = <u64 as DeserializePayload>::deserialize(val_arch);
        NonZeroU64::new(value).expect("non-zero")
    }
    fn try_deserialize(archived: &'a Archived<NonZeroU64>) -> Result<Self, Error> {
        let val_arch: &Archived<u64> = archived.cast();
        let value = <u64 as DeserializePayload>::try_deserialize(val_arch)?;
        NonZeroU64::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        let value = <u64 as DeserializePayload>::__norito_scalar(payload)?;
        NonZeroU64::new(value).ok_or_else(|| Error::InvalidNonZero)
    }
}

impl SerializePayload for i64 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(8)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(8)
    }
}

impl<'a> DeserializePayload<'a> for i64 {
    fn deserialize(archived: &'a Archived<i64>) -> Self {
        i64::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<i64>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(i64::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(i64::from_le_bytes)
    }
}

impl SerializePayload for usize {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&(*self as u64).to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(8)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(8)
    }
}

impl<'a> DeserializePayload<'a> for usize {
    fn deserialize(archived: &'a Archived<usize>) -> Self {
        Self::try_deserialize(archived).expect("archived usize does not fit this target")
    }
    fn try_deserialize(archived: &'a Archived<usize>) -> Result<Self, Error> {
        let value = u64::from_le_bytes(try_read_archived_bytes(archived)?);
        usize::try_from(value).map_err(|_| Error::LengthMismatch)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        let value = u64::from_le_bytes(scalar_payload(payload)?);
        usize::try_from(value).map_err(|_| Error::LengthMismatch)
    }
}

impl SerializePayload for isize {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&(*self as i64).to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(8)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(8)
    }
}

impl<'a> DeserializePayload<'a> for isize {
    fn deserialize(archived: &'a Archived<isize>) -> Self {
        Self::try_deserialize(archived).expect("archived isize does not fit this target")
    }
    fn try_deserialize(archived: &'a Archived<isize>) -> Result<Self, Error> {
        let value = i64::from_le_bytes(try_read_archived_bytes(archived)?);
        isize::try_from(value).map_err(|_| Error::LengthMismatch)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        let value = i64::from_le_bytes(scalar_payload(payload)?);
        isize::try_from(value).map_err(|_| Error::LengthMismatch)
    }
}

impl SerializePayload for u128 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(16)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(16)
    }
}

impl<'a> DeserializePayload<'a> for u128 {
    fn deserialize(archived: &'a Archived<u128>) -> Self {
        u128::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<u128>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(u128::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(16);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(u128::from_le_bytes)
    }
}

impl SerializePayload for i128 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(16)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(16)
    }
}

impl<'a> DeserializePayload<'a> for i128 {
    fn deserialize(archived: &'a Archived<i128>) -> Self {
        i128::from_le_bytes(read_archived_bytes(archived))
    }
    fn try_deserialize(archived: &'a Archived<i128>) -> Result<Self, Error> {
        try_read_archived_bytes(archived).map(i128::from_le_bytes)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(16);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        scalar_payload(payload).map(i128::from_le_bytes)
    }
}

impl SerializePayload for f32 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_bits().to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(4)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(4)
    }
}

impl<'a> DeserializePayload<'a> for f32 {
    fn deserialize(archived: &'a Archived<f32>) -> Self {
        Self::from_bits(<u32 as DeserializePayload>::deserialize(archived.cast()))
    }
    fn try_deserialize(archived: &'a Archived<f32>) -> Result<Self, Error> {
        <u32 as DeserializePayload>::try_deserialize(archived.cast()).map(Self::from_bits)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(4);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        <u32 as DeserializePayload>::__norito_scalar(payload).map(Self::from_bits)
    }
}

impl SerializePayload for f64 {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_array(&self.to_bits().to_le_bytes())?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(8)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(8)
    }
}

impl<'a> DeserializePayload<'a> for f64 {
    fn deserialize(archived: &'a Archived<f64>) -> Self {
        Self::from_bits(<u64 as DeserializePayload>::deserialize(archived.cast()))
    }
    fn try_deserialize(archived: &'a Archived<f64>) -> Result<Self, Error> {
        <u64 as DeserializePayload>::try_deserialize(archived.cast()).map(Self::from_bits)
    }
    const __NORITO_SCALAR_WIDTH: Option<usize> = Some(8);
    #[inline]
    fn __norito_scalar(payload: &[u8]) -> Result<Self, Error> {
        <u64 as DeserializePayload>::__norito_scalar(payload).map(Self::from_bits)
    }
}

impl SerializePayload for String {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let bytes = self.as_bytes();
        let len = u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?;
        write_len_with_flags(writer, len, effective_layout_flags())?;
        writer.write_all(bytes)?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
}

include!("core/owned_string_allocation.rs");

impl<'a> DeserializePayload<'a> for String {
    fn deserialize(archived: &'a Archived<String>) -> Self {
        Self::try_deserialize(archived)
            .unwrap_or_else(|err| panic!("norito: invalid archived String: {err:?}"))
    }
    fn try_deserialize(archived: &'a Archived<String>) -> Result<Self, Error> {
        let payload = payload_slice(archived)?;
        let (value, _) = prepared_string::string_payload(payload, |body| {
            record_payload_access(body.as_ptr(), body.len());
        })?;
        try_copy_string_for_decode(value)
    }
}

impl SerializePayload for &str {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let bytes = self.as_bytes();
        let len = u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?;
        write_len_with_flags(writer, len, effective_layout_flags())?;
        writer.write_all(bytes)?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
}

impl<'a> DeserializePayload<'a> for &'a str {
    fn deserialize(archived: &'a Archived<&'a str>) -> Self {
        Self::try_deserialize(archived)
            .unwrap_or_else(|err| panic!("norito: invalid archived &str: {err:?}"))
    }
    fn try_deserialize(archived: &'a Archived<&'a str>) -> Result<Self, Error> {
        // The text borrows the payload for the marker's lifetime `'a`.
        let payload = payload_slice(archived)?;
        let (len, hdr) = read_len_dyn_slice(payload)?;
        record_payload_access(payload.as_ptr(), hdr);
        let end = hdr.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
        let bytes = payload.get(hdr..end).ok_or_else(|| Error::LengthMismatch)?;
        record_payload_access(bytes.as_ptr(), len);
        std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)
    }
}
// Bounded implementations for decoding from slices (no raw pointers)
impl<'a> DecodeFromSlice<'a> for String {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (value, used) = prepared_string::string_payload(bytes, |_| {})?;
        let owned = try_copy_string_for_decode(value)?;
        record_slice_access(bytes, used);
        Ok((owned, used))
    }
}
impl<'a> DecodeFromSlice<'a> for &'a str {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), Error> {
        let (len, hdr) = read_len_dyn_slice(bytes)?;
        let end = hdr.checked_add(len).ok_or_else(|| Error::LengthMismatch)?;
        let data = bytes.get(hdr..end).ok_or_else(|| Error::LengthMismatch)?;
        let s = std::str::from_utf8(data).map_err(|_| {
            prepaid_validation_error("invalid utf8", || Error::Message("invalid utf8".into()))
        })?;
        record_slice_access(bytes, end);
        Ok((s, end))
    }
}

impl SerializePayload for Cow<'_, str> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let bytes = self.as_ref().as_bytes();
        let len = u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?;
        write_len_with_flags(writer, len, effective_layout_flags())?;
        writer.write_all(bytes)?;
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
}

impl<'a> DeserializePayload<'a> for Cow<'a, str> {
    fn deserialize(archived: &'a Archived<Cow<'a, str>>) -> Self {
        let s = <&'a str as DeserializePayload>::deserialize(archived.cast());
        Cow::Borrowed(s)
    }
}

impl SerializePayload for Box<str> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.as_ref().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        len_prefixed_payload_len(self.len())
    }
}

impl<'a> DeserializePayload<'a> for Box<str> {
    fn deserialize(archived: &'a Archived<Box<str>>) -> Self {
        let s = String::deserialize(archived.cast());
        s.into_boxed_str()
    }
    fn try_deserialize(archived: &'a Archived<Box<str>>) -> Result<Self, Error> {
        guarded_try_deserialize(|| String::try_deserialize(archived.cast()))
            .map(|s| s.into_boxed_str())
    }
}

impl<T: SerializePayload> SerializePayload for Box<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        serialize_owned(writer, &**self)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .or_else(|| (**self).encoded_len_hint())
            .and_then(len_prefixed_payload_len)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .and_then(len_prefixed_payload_len)
    }
}

impl<'a, T> DeserializePayload<'a> for Box<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn deserialize(archived: &'a Archived<Box<T>>) -> Self {
        Self::try_deserialize(archived).expect("Box decode")
    }
    fn try_deserialize(archived: &'a Archived<Box<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (value, _) = <Box<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(value)
    }
}

impl<T: SerializePayload> SerializePayload for Rc<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        serialize_owned(writer, &**self)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .or_else(|| (**self).encoded_len_hint())
            .and_then(len_prefixed_payload_len)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .and_then(len_prefixed_payload_len)
    }
}

impl<'a, T> DeserializePayload<'a> for Rc<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn deserialize(archived: &'a Archived<Rc<T>>) -> Self {
        Self::try_deserialize(archived).expect("Rc decode")
    }
    fn try_deserialize(archived: &'a Archived<Rc<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (value, _) = <Rc<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(value)
    }
}

impl<T: SerializePayload> SerializePayload for Arc<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        serialize_owned(writer, &**self)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .or_else(|| (**self).encoded_len_hint())
            .and_then(len_prefixed_payload_len)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        (**self)
            .encoded_len_exact()
            .and_then(len_prefixed_payload_len)
    }
}

impl<'a, T> DeserializePayload<'a> for Arc<T>
where
    T: SerializePayload + for<'de> DeserializePayload<'de>,
{
    fn deserialize(archived: &'a Archived<Arc<T>>) -> Self {
        Self::try_deserialize(archived).expect("Arc decode")
    }
    fn try_deserialize(archived: &'a Archived<Arc<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (value, _) = <Arc<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(value)
    }
}

impl<T: SerializePayload + Copy> SerializePayload for Cell<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.get().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        Some(core::mem::size_of::<T>())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        Some(core::mem::size_of::<T>())
    }
}

impl<'a, T: DeserializePayload<'a> + Copy> DeserializePayload<'a> for Cell<T> {
    fn deserialize(archived: &'a Archived<Cell<T>>) -> Self {
        Cell::new(T::deserialize(archived.cast()))
    }
    fn try_deserialize(archived: &'a Archived<Cell<T>>) -> Result<Self, Error> {
        guarded_try_deserialize(|| T::try_deserialize(archived.cast())).map(Cell::new)
    }
}

impl<T: SerializePayload> SerializePayload for RefCell<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        self.borrow().serialize(writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        self.borrow().encoded_len_hint()
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        self.borrow().encoded_len_exact()
    }
}

impl<'a, T: DeserializePayload<'a>> DeserializePayload<'a> for RefCell<T> {
    fn deserialize(archived: &'a Archived<RefCell<T>>) -> Self {
        RefCell::new(T::deserialize(archived.cast()))
    }
    fn try_deserialize(archived: &'a Archived<RefCell<T>>) -> Result<Self, Error> {
        guarded_try_deserialize(|| T::try_deserialize(archived.cast())).map(RefCell::new)
    }
}

impl<T: SerializePayload> SerializePayload for Option<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        match self {
            Some(value) => {
                writer.write_array(&[1])?;
                write_len_prefixed(writer, value)?;
            }
            None => {
                writer.write_array(&[0])?;
            }
        }
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        match self {
            Some(v) => v
                .encoded_len_exact()
                .or_else(|| v.encoded_len_hint())
                .and_then(tagged_len_prefixed_payload_len),
            None => Some(1),
        }
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        match self {
            Some(v) => v
                .encoded_len_exact()
                .and_then(tagged_len_prefixed_payload_len),
            None => Some(1),
        }
    }
}

impl<'a, T> DeserializePayload<'a> for Option<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<Option<T>>) -> Self {
        match Self::try_deserialize(archived) {
            Ok(value) => value,
            Err(err) => panic!("norito: Option decode failed: {err:?}"),
        }
    }
    fn try_deserialize(archived: &'a Archived<Option<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (payload, used) = prepared_option::option_payload_prefix(bytes, |tag| {
            Error::invalid_tag("Option::try_deserialize", tag)
        })?;
        let value = match payload {
            // The prefix parser already recorded the complete absence tag.
            None => return Ok(None),
            Some(payload) => {
                let (value, consumed) = decode_field_canonical::<T>(payload)?;
                if consumed != payload.len() {
                    return Err(Error::LengthMismatch);
                }
                Some(value)
            }
        };
        record_slice_access(bytes, used);
        Ok(value)
    }
}

impl<T: SerializePayload, E: SerializePayload> SerializePayload for Result<T, E> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        match self {
            Ok(value) => {
                writer.write_array(&[0])?;
                write_len_prefixed(writer, value)?;
            }
            Err(err) => {
                writer.write_array(&[1])?;
                write_len_prefixed(writer, err)?;
            }
        }
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        match self {
            Ok(v) => v
                .encoded_len_exact()
                .or_else(|| v.encoded_len_hint())
                .and_then(tagged_len_prefixed_payload_len),
            Err(e) => e
                .encoded_len_exact()
                .or_else(|| e.encoded_len_hint())
                .and_then(tagged_len_prefixed_payload_len),
        }
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        match self {
            Ok(v) => v
                .encoded_len_exact()
                .and_then(tagged_len_prefixed_payload_len),
            Err(e) => e
                .encoded_len_exact()
                .and_then(tagged_len_prefixed_payload_len),
        }
    }
}

impl<'a, T, E> DeserializePayload<'a> for Result<T, E>
where
    T: DeserializePayload<'a> + DecodeFromSlice<'a>,
    E: DeserializePayload<'a> + DecodeFromSlice<'a>,
{
    fn deserialize(archived: &'a Archived<Result<T, E>>) -> Self {
        match Self::try_deserialize(archived) {
            Ok(value) => value,
            Err(err) => panic!("norito: Result decode failed: {err:?}"),
        }
    }
    fn try_deserialize(archived: &'a Archived<Result<T, E>>) -> Result<Self, Error> {
        let payload = payload_slice(archived)?;
        let tag = *payload.first().ok_or_else(|| Error::LengthMismatch)?;
        let (len, hdr) =
            read_len_dyn_slice(payload.get(1..).ok_or_else(|| Error::LengthMismatch)?)?;
        let data_start = 1usize
            .checked_add(hdr)
            .ok_or_else(|| Error::LengthMismatch)?;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| Error::LengthMismatch)?;
        let field = payload
            .get(data_start..data_end)
            .ok_or_else(|| Error::LengthMismatch)?;
        match tag {
            0 => {
                let _depth = DecodeDepthGuard::enter()?;
                decode_borrowed_child::<T>(field).map(Ok)
            }
            1 => {
                let _depth = DecodeDepthGuard::enter()?;
                decode_borrowed_child::<E>(field).map(Err)
            }
            _ => Err(Error::invalid_tag("Result::try_deserialize", tag)),
        }
    }
}

impl<T: SerializePayload, const N: usize> SerializePayload for [T; N] {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let flags = effective_layout_flags();
        if let Some(bytes) = T::__norito_byte_elements(self) {
            return write_byte_element_array(writer, bytes, flags);
        }
        for item in self {
            write_framed_payload(writer, item, LengthPrefix::Layout(flags))?;
        }
        Ok(())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        let flags = effective_layout_flags();
        if is_dense_layout_code(flags) && T::__norito_byte_elements(&[]).is_some() {
            return Some(N);
        }
        let mut total = 0usize;
        for item in self {
            let elem_len = item
                .encoded_len_exact()
                .or_else(|| item.encoded_len_hint())?;
            total = total
                .checked_add(len_prefix_len_with_flags(elem_len, flags))?
                .checked_add(elem_len)?;
        }
        Some(total)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        let flags = effective_layout_flags();
        if is_dense_layout_code(flags) && T::__norito_byte_elements(&[]).is_some() {
            return Some(N);
        }
        let mut total = 0usize;
        for item in self {
            let elem_len = item.encoded_len_exact()?;
            total = total
                .checked_add(len_prefix_len_with_flags(elem_len, flags))?
                .checked_add(elem_len)?;
        }
        Some(total)
    }
}

impl<'a, T: DeserializePayload<'a> + SerializePayload + 'static, const N: usize>
    DeserializePayload<'a> for [T; N]
{
    fn deserialize(archived: &'a Archived<[T; N]>) -> Self {
        match Self::try_deserialize(archived) {
            Ok(value) => value,
            Err(err) => panic!("norito: array decode failed: {err:?}"),
        }
    }
    fn try_deserialize(archived: &'a Archived<[T; N]>) -> Result<Self, Error> {
        if TypeId::of::<T>() == TypeId::of::<u8>() {
            let slice = payload_slice(archived)?;
            let (value_u8, used) = <[u8; N] as DecodeFromSlice>::decode_from_slice(slice)?;
            record_payload_access(slice.as_ptr(), used);
            let mut arr = core::mem::MaybeUninit::<[T; N]>::uninit();
            unsafe {
                core::ptr::copy_nonoverlapping(
                    value_u8.as_ptr() as *const T,
                    arr.as_mut_ptr() as *mut T,
                    N,
                );
                return Ok(arr.assume_init());
            }
        }
        let mut offset = 0usize;
        let bytes = payload_slice(archived)?;
        let out = try_decode_array(|| {
            let remaining = bytes.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
            // The prefix and element are borrowed in place; no copy is charged.
            let (elem_len, hdr) = inspect_len_from_slice(remaining)?;
            offset = offset
                .checked_add(hdr)
                .ok_or_else(|| Error::LengthMismatch)?;
            let end = offset
                .checked_add(elem_len)
                .ok_or_else(|| Error::LengthMismatch)?;
            let field = bytes
                .get(offset..end)
                .ok_or_else(|| Error::LengthMismatch)?;
            let _depth = DecodeDepthGuard::enter()?;
            record_slice_access(field, elem_len);
            let _child = PayloadCtxGuard::enter(field);
            let archived = borrowed_archived_marker::<T>(field);
            let value = guarded_try_deserialize(|| {
                let decoded = T::try_deserialize(archived);
                let used_ctx = payload_ctx_max_access();
                let value = decoded?;
                if used_ctx.is_some_and(|used| used > elem_len) {
                    return Err(Error::LengthMismatch);
                }
                if used_ctx != Some(elem_len) {
                    // Preserve custom decoders that report partial or no access,
                    // while proving the original field is exactly canonical.
                    match_canonical_payload(&value, field, true)?;
                }
                Ok(value)
            })?;
            offset = end;
            Ok(value)
        })?;
        Ok(out)
    }
}
pub mod stream {
    use super::{
        Compression, DecodeFlagsGuard, DeserializePayload, Error, Header, PayloadCtxGuard,
        archived_payload_align, archived_payload_size, borrowed_archived_marker,
        empty_archived_marker, header_flags,
    };
    use crate::guarded_try_deserialize;
    #[cfg(feature = "compression")]
    use std::io::BufReader;
    use std::{
        alloc::{Layout, alloc, dealloc},
        io::{self, Read},
    };
    pub(crate) fn inspect_sequence_len_from_reader<R>(
        mut reader: R,
        expected_schema: [u8; 16],
        padding: usize,
        max_elements: usize,
    ) -> Result<usize, Error>
    where
        R: Read,
    {
        let header = Header::read(&mut reader)?;
        super::prepare_header_decode(header.layout_code(), false)?;
        if header.schema != expected_schema {
            return Err(Error::SchemaMismatch);
        }
        let payload_len = super::payload_len_to_usize(header.length)?;
        let padding = match (header.compression, header.layout()) {
            (Compression::None, super::WireLayout::Fixed | super::WireLayout::Compact) => padding,
            (Compression::None, super::WireLayout::Dense) | (Compression::Zstd, _) => 0,
        };
        if padding != 0 {
            skip_padding(&mut reader, padding)?;
        }
        let _flags = DecodeFlagsGuard::enter(header.layout_code());
        let limits = super::DecodeLimits::new(
            max_elements,
            usize::MAX,
            usize::MAX,
            usize::MAX,
            super::MAX_VALUE_NESTING_DEPTH,
        );
        super::with_decode_limits(limits, || {
            let mut payload = DigestingReader::new(PayloadStream::new(reader, header.compression)?);
            let decoder = SeqLenDecoder::new(&mut payload, header.layout_code(), payload_len)?;
            Ok(decoder.total_len())
        })
    }
    pub(crate) fn fold_sequence_from_reader<R, T, Acc, Init, F>(
        mut reader: R,
        init: Init,
        mut f: F,
        expected_schema: [u8; 16],
        padding: usize,
    ) -> Result<Acc, Error>
    where
        R: Read,
        T: for<'de> DeserializePayload<'de>,
        Init: FnOnce(usize) -> Result<Acc, Error>,
        F: FnMut(Acc, T) -> Acc,
    {
        let header = Header::read(&mut reader)?;
        super::prepare_header_decode(header.layout_code(), false)?;
        if header.schema != expected_schema {
            return Err(Error::SchemaMismatch);
        }
        let payload_len = super::payload_len_to_usize(header.length)?;
        let padding = match (header.compression, header.layout()) {
            (Compression::None, super::WireLayout::Fixed | super::WireLayout::Compact) => padding,
            (Compression::None, super::WireLayout::Dense) | (Compression::Zstd, _) => 0,
        };
        if padding != 0 {
            skip_padding(&mut reader, padding)?;
        }
        let _fg = DecodeFlagsGuard::enter(header.layout_code());
        let mut payload = DigestingReader::new(PayloadStream::new(reader, header.compression)?);
        let mut len_decoder = SeqLenDecoder::new(&mut payload, header.layout_code(), payload_len)?;
        let mut acc = init(len_decoder.total_len())?;
        let mut scratch = AlignedScratch::new();
        let archived_align = archived_payload_align::<T>();
        while let Some(elem_len) = len_decoder.next_len(&mut payload)? {
            let available = payload_len
                .checked_sub(payload.consumed)
                .ok_or_else(|| Error::LengthMismatch)?;
            if elem_len > available {
                return Err(Error::LengthMismatch);
            }
            let _depth = super::DecodeDepthGuard::enter()?;
            if elem_len == 0 {
                if archived_payload_size::<T>() != 0 {
                    return Err(Error::LengthMismatch);
                }
                let _pg = PayloadCtxGuard::enter(&[]);
                let archived = empty_archived_marker::<T>();
                let val = guarded_try_deserialize(|| {
                    <T as DeserializePayload>::try_deserialize(archived)
                })?;
                acc = f(acc, val);
            } else {
                unsafe {
                    let ptr = scratch.ensure(elem_len, archived_align)?;
                    let tmp_slice_mut = std::slice::from_raw_parts_mut(ptr, elem_len);
                    payload.read_exact_into(tmp_slice_mut)?;
                    let tmp_slice = std::slice::from_raw_parts(ptr as *const u8, elem_len);
                    let _pg = PayloadCtxGuard::enter(tmp_slice);
                    let archived = borrowed_archived_marker::<T>(tmp_slice);
                    let val = guarded_try_deserialize(|| {
                        <T as DeserializePayload>::try_deserialize(archived)
                    })?;
                    acc = f(acc, val);
                }
            }
        }
        if len_decoder.remaining() != 0 {
            return Err(Error::LengthMismatch);
        }
        let remaining_tail = payload_len
            .checked_sub(payload.consumed)
            .ok_or_else(|| Error::LengthMismatch)?;
        len_decoder.finish(&mut payload, remaining_tail)?;
        let _ = payload.finalize(payload_len, header.checksum)?;
        Ok(acc)
    }
    #[inline]
    pub(crate) fn u64_to_usize(value: u64) -> Result<usize, Error> {
        super::payload_len_to_usize(value)
    }
    #[inline]
    pub(crate) fn skip_padding<R: Read>(reader: &mut R, mut padding: usize) -> Result<(), Error> {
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
    pub(crate) struct AlignedScratch {
        ptr: *mut u8,
        layout: Option<Layout>,
        capacity: usize,
        align: usize,
    }
    impl AlignedScratch {
        pub(crate) fn new() -> Self {
            Self {
                ptr: std::ptr::null_mut(),
                layout: None,
                capacity: 0,
                align: 1,
            }
        }
        pub(crate) unsafe fn ensure(&mut self, len: usize, align: usize) -> Result<*mut u8, Error> {
            if len == 0 {
                return Ok(std::ptr::NonNull::<u8>::dangling().as_ptr());
            }
            if len <= self.capacity && align <= self.align {
                return Ok(self.ptr);
            }
            let layout = Layout::from_size_align(len, align).map_err(|_| Error::LengthMismatch)?;
            super::reserve_decode_allocation(len)?;
            let ptr = unsafe { alloc(layout) };
            if ptr.is_null() {
                return Err(Error::AllocationFailed {
                    bytes: super::limit_to_u64(len),
                });
            }
            if !self.ptr.is_null()
                && let Some(previous_layout) = self.layout.take()
            {
                unsafe { dealloc(self.ptr, previous_layout) };
            }
            self.ptr = ptr;
            self.capacity = len;
            self.align = align;
            self.layout = Some(layout);
            Ok(ptr)
        }
    }
    impl Drop for AlignedScratch {
        fn drop(&mut self) {
            if let Some(layout) = self.layout.take()
                && !self.ptr.is_null()
            {
                unsafe { dealloc(self.ptr, layout) };
            }
        }
    }
    pub(super) enum PayloadStream<R: Read> {
        Plain(R),
        #[cfg(feature = "compression")]
        Zstd(zstd::Decoder<'static, BufReader<R>>),
    }
    impl<R: Read> PayloadStream<R> {
        pub(super) fn new(reader: R, compression: Compression) -> Result<Self, Error> {
            match compression {
                Compression::None => Ok(Self::Plain(reader)),
                Compression::Zstd => {
                    #[cfg(feature = "compression")]
                    {
                        Ok(Self::Zstd(zstd::Decoder::new(reader)?))
                    }
                    #[cfg(not(feature = "compression"))]
                    {
                        let _ = reader;
                        Err(io::Error::other("compression support disabled").into())
                    }
                }
            }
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
    pub(crate) struct DigestingReader<R> {
        inner: R,
        // Element prefixes are read a byte at a time; batch them for the digest.
        digest: super::PayloadChecksum,
        consumed: usize,
    }
    impl<R: Read> DigestingReader<R> {
        pub(crate) fn new(inner: R) -> Self {
            Self {
                inner,
                digest: super::PayloadChecksum::new(),
                consumed: 0,
            }
        }
        pub(crate) fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
            self.inner.read_exact(buf)?;
            self.digest.update(buf);
            self.consumed += buf.len();
            Ok(())
        }
        pub(crate) fn read_exact_into(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.read_exact(buf)?;
            Ok(buf.len())
        }
        pub(crate) fn read_u64(&mut self) -> io::Result<u64> {
            let mut b = [0u8; 8];
            self.read_exact(&mut b)?;
            Ok(u64::from_le_bytes(b))
        }
        pub(crate) fn read_varint_u64(&mut self) -> Result<u64, Error> {
            let mut result = 0u64;
            let mut shift = 0u32;
            let mut used = 0usize;
            for _ in 0..super::MAX_VARINT_BYTES {
                let mut byte = [0u8; 1];
                self.read_exact(&mut byte)?;
                used += 1;
                let b = byte[0];
                let payload = (b & 0x7f) as u64;
                if shift == 63 && payload > 1 {
                    return Err(Error::LengthMismatch);
                }
                result |= payload << shift;
                if b & 0x80 == 0 {
                    if used != super::varint_encoded_len(result) {
                        return Err(Error::LengthMismatch);
                    }
                    return Ok(result);
                }
                shift += 7;
                if shift >= 64 {
                    break;
                }
            }
            Err(Error::LengthMismatch)
        }
        pub(crate) fn read_varint_len(&mut self) -> Result<usize, Error> {
            let raw = self.read_varint_u64()?;
            super::len_u64_to_usize(raw)
        }
        pub(crate) fn finalize(mut self, expected_len: usize, checksum: u64) -> Result<R, Error> {
            if self.consumed != expected_len {
                return Err(Error::LengthMismatch);
            }
            if self.digest.sum64() != checksum {
                return Err(Error::ChecksumMismatch);
            }
            Ok(self.inner)
        }
        pub(crate) fn consumed(&self) -> usize {
            self.consumed
        }
    }
    /// Streaming reader for the per-element length prefixes of one sequence.
    pub(crate) struct SeqLenDecoder {
        flags: u8,
        total: usize,
        remaining: usize,
    }
    impl SeqLenDecoder {
        #[inline]
        fn read_u64_len<R: Read>(reader: &mut DigestingReader<R>) -> Result<u64, Error> {
            reader.read_u64().map_err(|err| {
                if err.kind() == io::ErrorKind::UnexpectedEof {
                    Error::LengthMismatch
                } else {
                    Error::Io(err)
                }
            })
        }
        #[inline]
        fn map_unexpected_eof(err: Error) -> Error {
            match err {
                Error::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof => Error::LengthMismatch,
                other => other,
            }
        }
        pub(crate) fn new<R: Read>(
            reader: &mut DigestingReader<R>,
            flags: u8,
            payload_len: usize,
        ) -> Result<Self, Error> {
            super::validate_layout_code(flags)?;
            let len = if super::is_dense_layout_code(flags) {
                reader.read_varint_u64().map_err(Self::map_unexpected_eof)?
            } else {
                Self::read_u64_len(reader)?
            };
            super::enforce_decode_sequence_length(len)?;
            let total = u64_to_usize(len)?;
            let remaining_payload = payload_len
                .checked_sub(reader.consumed())
                .ok_or_else(|| Error::LengthMismatch)?;
            let prefix_bytes = if (flags & header_flags::COMPACT_LEN) != 0 {
                1usize
            } else {
                8usize
            };
            let minimum_headers = total
                .checked_mul(prefix_bytes)
                .ok_or_else(|| Error::LengthMismatch)?;
            if minimum_headers > remaining_payload {
                return Err(Error::LengthMismatch);
            }
            Ok(Self {
                flags,
                total,
                remaining: total,
            })
        }
        pub(crate) fn next_len<R: Read>(
            &mut self,
            reader: &mut DigestingReader<R>,
        ) -> Result<Option<usize>, Error> {
            if self.remaining == 0 {
                return Ok(None);
            }
            let len = if (self.flags & header_flags::COMPACT_LEN) != 0 {
                let len = reader.read_varint_len().map_err(Self::map_unexpected_eof)?;
                super::enforce_decode_field_length(
                    u64::try_from(len).map_err(|_| Error::LengthMismatch)?,
                )?;
                len
            } else {
                let raw = Self::read_u64_len(reader)?;
                super::enforce_decode_field_length(raw)?;
                super::len_u64_to_usize(raw)?
            };
            self.remaining -= 1;
            Ok(Some(len))
        }
        pub(crate) fn remaining(&self) -> usize {
            self.remaining
        }
        pub(crate) fn total_len(&self) -> usize {
            self.total
        }
        pub(crate) fn finish<R: Read>(
            &self,
            _reader: &mut DigestingReader<R>,
            remaining_bytes: usize,
        ) -> Result<(), Error> {
            if self.remaining() != 0 || remaining_bytes != 0 {
                return Err(Error::LengthMismatch);
            }
            Ok(())
        }
    }
}

impl<T: SerializePayload> SerializePayload for VecDeque<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        encode_seq_payloads::<T, _>(writer, self.iter())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        sequence_encoded_len_exact(self.iter())
    }
}

impl<'a, T> DeserializePayload<'a> for VecDeque<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<VecDeque<T>>) -> Self {
        Self::try_deserialize(archived).expect("norito: VecDeque decode failed")
    }
    fn try_deserialize(archived: &'a Archived<VecDeque<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (deque, _used) = <VecDeque<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(deque)
    }
}

impl<T: SerializePayload> SerializePayload for LinkedList<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        encode_seq_payloads::<T, _>(writer, self.iter())
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        sequence_encoded_len_exact(self.iter())
    }
}

impl<'a, T> DeserializePayload<'a> for LinkedList<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<LinkedList<T>>) -> Self {
        Self::try_deserialize(archived).expect("norito: LinkedList decode failed")
    }
    fn try_deserialize(archived: &'a Archived<LinkedList<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (list, _used) = <LinkedList<T> as DecodeFromSlice>::decode_from_slice(bytes)?;
        Ok(list)
    }
}

impl<T> SerializePayload for BinaryHeap<T>
where
    T: SerializePayload + Ord,
{
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        heap_payload::serialize(self, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        sequence_encoded_len_exact(self.iter())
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
        let (len, hdr) = read_seq_len_at(archived)?;
        ensure_len_within_remaining(len, payload.len().saturating_sub(hdr))?;
        validate_current_sequence_reservation(payload, len)?;
        let mut offset = hdr;
        let output_bytes = len
            .checked_mul(core::mem::size_of::<T>())
            .ok_or_else(|| Error::LengthMismatch)?;
        reserve_decode_allocation(output_bytes)?;
        let mut out = BinaryHeap::new();
        out.try_reserve(len).map_err(|_| Error::AllocationFailed {
            bytes: limit_to_u64(output_bytes),
        })?;
        for _ in 0..len {
            let remaining = payload.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
            let (elem_len, hdr) = read_len_dyn_slice(remaining)?;
            offset = offset
                .checked_add(hdr)
                .ok_or_else(|| Error::LengthMismatch)?;
            let end = offset
                .checked_add(elem_len)
                .ok_or_else(|| Error::LengthMismatch)?;
            let field = payload
                .get(offset..end)
                .ok_or_else(|| Error::LengthMismatch)?;
            let _depth = DecodeDepthGuard::enter()?;
            // Each element is borrowed in place under its own exact context.
            out.push(decode_borrowed_child::<T>(field)?);
            offset = end;
        }
        Ok(out)
    }
}

// Borrowed bytes use the same fixed-count payload as Vec<u8>, without copying
// private preimages into an additional owned allocation.
impl SerializePayload for &[u8] {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let len = u64::try_from(self.len()).map_err(|_| Error::LengthMismatch)?;
        write_seq_len(writer, len)?;
        writer.write_all(self)?;
        Ok(())
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.len().checked_add(seq_len_prefix_len(self.len()))
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        self.len().checked_add(seq_len_prefix_len(self.len()))
    }
}

impl<T: SerializePayload> SerializePayload for Vec<T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        // `Vec<u8>` is the raw-byte layout. The hook borrows the bytes through
        // the type system instead of casting on the strength of a type name.
        if let Some(bytes) = T::__norito_byte_elements(self) {
            return bytes.serialize(writer);
        }
        encode_slice_payloads(writer, self)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        if T::__norito_byte_elements(&[]).is_some() {
            return self.len().checked_add(seq_len_prefix_len(self.len()));
        }
        sequence_encoded_len_hint(self.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        if T::__norito_byte_elements(&[]).is_some() {
            return self.len().checked_add(seq_len_prefix_len(self.len()));
        }
        sequence_encoded_len_exact(self.iter())
    }
}

impl<'a, T> DeserializePayload<'a> for Vec<T>
where
    T: for<'de> DeserializePayload<'de> + SerializePayload,
{
    fn deserialize(archived: &'a Archived<Vec<T>>) -> Self {
        Self::try_deserialize(archived).expect("Vec decode")
    }
    fn try_deserialize(archived: &'a Archived<Vec<T>>) -> Result<Self, Error> {
        let bytes = payload_slice(archived)?;
        let (vec, _used) = decode_vec_from_slice_with::<T, _>(bytes, |_, _, _| Ok(None))?;
        Ok(vec)
    }
}
#[inline]
fn tuple_serialization_flags() -> u8 {
    effective_layout_flags()
}
macro_rules! impl_tuple {
    ($( $name:ident $var:ident $idx:tt ),+ $(,)?) => {
impl<$( $name: SerializePayload ),+> SerializePayload for ( $( $name, )+ ) {
            fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
                // Ensure inner element serializers observe the same layout
                // defaults as the bare codec path (compact lengths when
                // enabled). This keeps nested encodings
                // like `Vec<u8>` consistent with the decoder's expectations.
                let __merged = tuple_serialization_flags();
                let __guard = DecodeFlagsGuard::enter(__merged);
                // Measure each field before streaming it directly to the destination.
                #[cfg(debug_assertions)]
                if crate::debug_trace_enabled() {
                    eprintln!(
                        "norito.tuple.serialize: flags=0x{:02x}",
                        get_decode_flags()
                    );
                }
                $(
                    write_len_prefixed(writer, &self.$idx)?;
                )+
                Ok(())
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                let mut total = 0usize;
                let flags = tuple_serialization_flags();
                let _guard = DecodeFlagsGuard::enter(flags);
                $(
                    let elem_len = self.$idx
                        .encoded_len_exact()
                        .or_else(|| self.$idx.encoded_len_hint())?;
                    total = total
                        .checked_add(len_prefix_len_with_flags(elem_len, flags))?
                        .checked_add(elem_len)?;
                )+
                Some(total)
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                let mut total = 0usize;
                let flags = tuple_serialization_flags();
                let _guard = DecodeFlagsGuard::enter(flags);
                $(
                    let elem_len = self.$idx.encoded_len_exact()?;
                    total = total
                        .checked_add(len_prefix_len_with_flags(elem_len, flags))?
                        .checked_add(elem_len)?;
                )+
                Some(total)
            }
        }
impl<'a, $( $name: DeserializePayload<'a> ),+> DeserializePayload<'a> for ( $( $name, )+ ) {
            fn deserialize(archived: &'a Archived<( $( $name, )+ )>) -> Self {
                Self::try_deserialize(archived)
                    .unwrap_or_else(|err| panic!("norito: tuple decode failed: {err:?}"))
            }
            fn try_deserialize(archived: &'a Archived<( $( $name, )+ )>) -> Result<Self, Error> {
                let payload = payload_slice(archived)?;
                let mut offset = 0usize;
                $(
                    let remaining = payload.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
                    let (elem_len, hdr) = read_len_dyn_slice(remaining)?;
                    offset = offset.checked_add(hdr).ok_or_else(|| Error::LengthMismatch)?;
                    let end = offset.checked_add(elem_len).ok_or_else(|| Error::LengthMismatch)?;
                    let field = payload.get(offset..end).ok_or_else(|| Error::LengthMismatch)?;
                    let _depth = DecodeDepthGuard::enter()?;
                    let $var = decode_borrowed_child::<$name>(field)?;
                    drop(_depth);
                    offset = end;
                )+
                let _ = offset;
                Ok(( $( $var ),+ ))
            }
        }
    };
}
impl_tuple!(A a 0, B b 1);
impl_tuple!(A a 0, B b 1, C c 2);
impl_tuple!(A a 0, B b 1, C c 2, D d 3);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10);
impl_tuple!(A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11);
/// Internal byte sink with amortized growth.
///
/// ByteSink implements `Write` and is optimized for small, frequent writes by using a growth policy
/// and typed little-endian writers. It can reserve initial headroom for the Norito header. It keeps
/// no running checksum: framed encoders compute CRC64 once over the finished payload, and bare
/// payloads need none.
pub(crate) struct ByteSink {
    buf: Vec<u8>,
    headroom: usize,
}
impl ByteSink {
    /// Create a new sink with capacity hint for payload and reserved headroom.
    pub(crate) fn with_headroom(payload_capacity: usize, headroom: usize) -> Self {
        // Ensure a minimal capacity to avoid early reallocations on tiny values.
        let mut buf = Vec::with_capacity(headroom + payload_capacity.max(1024));
        buf.resize(headroom, 0); // reserve header space
        Self { buf, headroom }
    }
    /// Reuse an existing buffer while reserving headroom and payload capacity.
    fn with_headroom_from(mut buf: Vec<u8>, payload_capacity: usize, headroom: usize) -> Self {
        buf.clear();
        // Keep an exact caller reservation even for small transport records.
        // After clear(), reserve takes the full size needed from length zero.
        let initial = if buf.capacity() == 0 { 1024 } else { 0 };
        buf.reserve(headroom + payload_capacity.max(initial));
        buf.resize(headroom, 0);
        Self { buf, headroom }
    }
    #[inline]
    fn ensure_capacity(&mut self, extra: usize) {
        let needed = self.buf.len() + extra;
        if self.buf.capacity() < needed {
            // Growth: round up to the next power-of-two-like step to amortize.
            let mut cap = self.buf.capacity().max(self.headroom + 1024);
            while cap < needed {
                cap = cap.saturating_mul(2);
            }
            self.buf.reserve(cap - self.buf.capacity());
        }
    }
    #[inline]
    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) {
        self.ensure_capacity(bytes.len());
        self.buf.extend_from_slice(bytes);
    }
    #[inline]
    pub(crate) fn write_u8(&mut self, v: u8) {
        self.ensure_capacity(1);
        self.buf.push(v);
    }
    #[inline]
    pub(crate) fn write_u32_le(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }
    #[inline]
    pub(crate) fn write_u64_le(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }
    #[inline]
    pub(crate) fn write_var_u64(&mut self, mut v: u64) {
        let mut buf = [0u8; 10];
        let mut idx = 0usize;
        while v >= 0x80 {
            buf[idx] = (v as u8) | 0x80;
            v >>= 7;
            idx += 1;
        }
        buf[idx] = v as u8;
        self.write_bytes(&buf[..=idx]);
    }
    /// Align the payload to `align` bytes by writing zero padding.
    #[inline]
    pub(crate) fn align_to(&mut self, align: usize) {
        debug_assert!(align.is_power_of_two());
        let len = self.buf.len();
        let mis = len & (align - 1);
        if mis != 0 {
            let pad = align - mis;
            self.ensure_capacity(pad);
            self.buf.resize(len + pad, 0);
        }
    }
    /// Payload bytes written after the reserved headroom.
    #[inline]
    fn payload(&self) -> &[u8] {
        &self.buf[self.headroom..]
    }
    /// CRC64-XZ of the payload, computed once over the finished bytes.
    #[inline]
    fn checksum(&self) -> u64 {
        crc64(self.payload())
    }
    #[inline]
    pub(crate) fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}
impl Write for ByteSink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.write_bytes(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(crate) fn encode_bare_with_flags<T: SerializePayload>(
    value: &T,
) -> Result<(Vec<u8>, u8), Error> {
    let encode_guard = EncodeContextGuard::enter();
    let base_flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    validate_layout_code(base_flags)?;
    let flags = base_flags;
    let mut sink = ByteSink::with_headroom(0, 0);
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut encoder = Encoder::for_byte_sink(&mut sink);
        value.serialize(&mut encoder)?;
    }
    let payload = sink.into_inner();
    let compact_len_used = compact_len_used();
    drop(encode_guard);
    let final_flags = finalized_encode_flags(flags, compact_len_used);
    Ok((payload, final_flags))
}
/// Return the exact payload length under the active layout without allocating an output buffer.
///
/// This deliberately counts a real serialization pass instead of trusting
/// [`SerializePayload::encoded_len_exact`], because that method is only an optimization hint and an
/// incorrect implementation must not understate a resource-admission bound.
/// Length-only destinations count each nested child once, then account for those measured bytes
/// without traversing the same child again. Actual byte destinations still perform a checked write.
///
/// # Errors
///
/// Returns the underlying serialization error.
pub fn encoded_payload_len(value: &dyn SerializePayload) -> Result<usize, Error> {
    encoded_payload_len_recording(value, None)
}

fn encoded_payload_len_recording(
    value: &dyn SerializePayload,
    lengths: Option<&mut encoder::ChildLengths>,
) -> Result<usize, Error> {
    let _work = encode_work::ValueGuard::enter()?;
    let encode_guard = EncodeContextGuard::enter();
    let flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    validate_layout_code(flags)?;
    let mut counted = LengthCountingWriter::default();
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut encoder = Encoder::for_counting(&mut counted);
        encoder.record_lengths(lengths);
        value.serialize(&mut encoder)?;
    }
    let payload_len = counted.finish()?;
    drop(encode_guard);
    Ok(payload_len)
}
/// Count a payload while limiting the bytes visited by nested measurement writers.
///
/// Every leaf and framing byte consumes the shared allowance once. A measured
/// child's length is incorporated without a second charge or traversal. The
/// refusal remains sticky even if a serializer ignores a failed write.
///
/// # Errors
/// A propagated finite-count writer refusal is an allocation-free [`Error::Io`]
/// with [`std::io::ErrorKind::Other`]. If the serializer suppresses that refusal,
/// the sticky count check returns [`Error::LengthMismatch`] instead. Other codec
/// and scoped resource errors propagate unchanged; an I/O kind is not authority
/// to rewrite them. Arbitrary work performed before a serializer writes bytes
/// still belongs to the source owner's separate work boundary.
pub fn encoded_payload_len_bounded(
    value: &dyn SerializePayload,
    maximum: usize,
) -> Result<usize, Error> {
    let guard = encode_writers::CountBudgetGuard::enter(maximum);
    let length = encoded_payload_len(value)?;
    guard.check()?;
    if length > maximum {
        return Err(Error::LengthMismatch);
    }
    Ok(length)
}
/// Count a complete frame under a finite header, padding and payload allowance.
///
/// # Errors
/// Returns [`Error::LengthMismatch`] if framing alone or the measured payload
/// exceeds `maximum`, or the underlying serialization error.
pub fn encoded_frame_len_bounded<T: NoritoSerialize>(
    value: &T,
    maximum: usize,
) -> Result<usize, Error> {
    let framing = Header::SIZE
        .checked_add(payload_padding_for::<T>(effective_layout_flags()))
        .ok_or_else(|| Error::LengthMismatch)?;
    let payload_maximum = maximum
        .checked_sub(framing)
        .ok_or_else(|| Error::LengthMismatch)?;
    framing
        .checked_add(encoded_payload_len_bounded(value, payload_maximum)?)
        .ok_or_else(|| Error::LengthMismatch)
}
/// Return the exact framed length under the active layout without allocating an output buffer.
///
/// Like [`encoded_payload_len`], this counts a real serialization pass instead
/// of trusting length hints.
///
/// # Errors
///
/// Returns a serialization error or [`Error::LengthMismatch`] if the framed
/// length cannot be represented by `usize`.
pub fn encoded_frame_len<T: NoritoSerialize>(value: &T) -> Result<usize, Error> {
    let framing = Header::SIZE
        .checked_add(payload_padding_for::<T>(effective_layout_flags()))
        .ok_or_else(|| Error::LengthMismatch)?;
    // A framed child contributes header bytes even when its payload is empty.
    encode_writers::charge_counted_bytes(framing)?;
    framing
        .checked_add(encoded_payload_len(value)?)
        .ok_or_else(|| Error::LengthMismatch)
}
include!("core/exact_byte_vec.rs");

/// Copy an already encoded value with the same single exact allocation as
/// [`to_bytes_bounded`]. This copies bytes without validating their contents.
///
/// # Errors
/// Returns the original allocation budget refusal or allocation failure.
#[doc(hidden)]
pub fn copy_encoded_bytes(bytes: &[u8]) -> Result<Vec<u8>, BoundedEncodeError> {
    let mut owned = exact_byte_vec_with_capacity(bytes.len())?;
    owned.extend_from_slice(bytes);
    Ok(owned)
}

/// Serialize one canonical frame without allowing the output buffer to grow
/// beyond a caller-provided byte limit.
///
/// A real serialization pass determines the complete framed length before any output allocation.
/// The admitted frame is then reserved once and a second pass writes through a hard-cap
/// destination. This deliberately does not trust [`SerializePayload::encoded_len_exact`] or capacity
/// hints: a serializer that emits a different length on the second pass is rejected and its
/// incomplete output is discarded.
///
/// # Errors
///
/// Returns [`BoundedEncodeError::FrameTooLarge`] before allocation when the counted frame exceeds
/// `max_frame_bytes`, [`BoundedEncodeError::AllocationFailed`] when its one output reservation
/// fails, or [`BoundedEncodeError::Serialization`] for codec errors and count mismatches.
pub fn to_bytes_bounded<T: NoritoSerialize>(
    value: &T,
    max_frame_bytes: usize,
) -> Result<Vec<u8>, BoundedEncodeError> {
    let encoded_bytes = encoded_frame_len(value)?;
    if encoded_bytes > max_frame_bytes {
        return Err(BoundedEncodeError::FrameTooLarge {
            encoded_bytes,
            max_bytes: max_frame_bytes,
        });
    }
    let padding = payload_padding_for::<T>(effective_layout_flags());
    let headroom = Header::SIZE
        .checked_add(padding)
        .ok_or_else(|| Error::LengthMismatch)?;
    let expected_payload_len = encoded_bytes
        .checked_sub(headroom)
        .ok_or_else(|| Error::LengthMismatch)?;
    let header_payload_len =
        u64::try_from(expected_payload_len).map_err(|_| Error::LengthMismatch)?;
    let mut out = exact_byte_vec_with_capacity(encoded_bytes)?;
    out.resize(headroom, 0);
    let encode_guard = EncodeContextGuard::enter();
    let base_flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    validate_layout_code(base_flags)?;
    let mut bounded = FixedCapacityVecWriter::new(&mut out, encoded_bytes);
    let serialize_result = {
        let _guard = DecodeFlagsGuard::enter(base_flags);
        let mut encoder = Encoder::new(&mut bounded);
        value.serialize(&mut encoder)
    };
    if bounded.rejected_write {
        return Err(Error::LengthMismatch.into());
    }
    serialize_result?;
    if bounded.len() != encoded_bytes {
        return Err(Error::LengthMismatch.into());
    }
    // The complete payload is in `out`; one accelerated pass replaces per-write digests.
    let checksum = crc64(&out[headroom..]);
    debug_assert_eq!(out.len() - headroom, expected_payload_len);
    let compact_len_used = compact_len_used();
    drop(encode_guard);
    let header = Header::for_layout_code(
        crate::schema::identity::frame_hash::<T>(),
        header_payload_len,
        checksum,
        base_flags,
        compact_len_used,
    );
    {
        let mut header_slice = &mut out[..Header::SIZE];
        header.write(&mut header_slice)?;
    }
    Ok(out)
}
/// Serialize an object to a new byte vector.
///
/// The returned buffer begins with [`Header::SIZE`] bytes reserved for the metadata header followed
/// by the archived payload. The header is populated after serialization so that the checksum and
/// length fields reflect the final payload.
pub fn to_bytes<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    to_bytes_in(value, &mut out)?;
    Ok(out)
}
/// Serialize an object into the provided byte buffer.
///
/// The output buffer will be overwritten with a Norito-framed payload containing
/// the header, alignment padding, and archived bytes.
pub fn to_bytes_in<T: NoritoSerialize>(value: &T, out: &mut Vec<u8>) -> Result<(), Error> {
    to_bytes_in_with_prefix(value, out, &[])
}

/// Try encoding the complete canonical frame of an immutable, repeatable value
/// into caller-owned storage. Only `Ok(Some(n))` makes the first `n` bytes valid.
///
/// A short destination or an active work, count or decode scope returns
/// `Ok(None)`. Discard the scratch on any miss. Callers must be able to repeat
/// the ordinary traversal unchanged after a partial encoding. The serializer
/// remains responsible for any internal allocations.
///
/// # Errors
/// Returns serializer or framing errors encountered while the destination fits.
#[doc(hidden)]
pub fn try_canonical_frame_into_scratch<T: NoritoSerialize>(
    value: &T,
    bytes: &mut [u8],
) -> Result<Option<usize>, Error> {
    let flags = default_encode_flags();
    let headroom = Header::SIZE + payload_padding_for::<T>(flags);
    let Some((head, body)) = bytes.split_at_mut_checked(headroom) else {
        return Ok(None);
    };
    let Some((len, compact)) = Encoder::try_scratch(value, body)? else {
        return Ok(None);
    };
    let header = Header::for_layout_code(
        crate::schema::identity::frame_hash::<T>(),
        u64::try_from(len).map_err(|_| Error::LengthMismatch)?,
        crc64(&body[..len]),
        flags,
        compact,
    );
    let (header_bytes, padding) = head.split_at_mut(Header::SIZE);
    header.write(header_bytes)?;
    padding.fill(0);
    Ok(Some(headroom + len))
}

/// Overwrite `out` with `prefix` followed by the frame produced by [`to_bytes_in`].
/// The prefix is outside the frame's alignment, length and checksum. Callers
/// can preallocate space for both parts and any later transport trailer.
///
/// # Errors
/// Returns the serialization error or a length overflow. Discard the output
/// on error.
pub fn to_bytes_in_with_prefix<T: NoritoSerialize>(
    value: &T,
    out: &mut Vec<u8>,
    prefix: &[u8],
) -> Result<(), Error> {
    let encode_guard = EncodeContextGuard::enter();
    let base_flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    validate_layout_code(base_flags)?;
    let flags = base_flags;
    let padding = payload_padding_for::<T>(flags);
    let headroom = prefix
        .len()
        .checked_add(Header::SIZE + padding)
        .ok_or(Error::LengthMismatch)?;
    let mut sink = ByteSink::with_headroom_from(std::mem::take(out), 0, headroom);
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut encoder = Encoder::for_byte_sink(&mut sink);
        value.serialize(&mut encoder)?;
    }
    let payload_len = sink.payload().len() as u64;
    // One accelerated pass over the finished payload replaces per-write digest updates.
    let checksum = sink.checksum();
    let compact_len_used = compact_len_used();
    drop(encode_guard);
    let header = Header::for_layout_code(
        crate::schema::identity::frame_hash::<T>(),
        payload_len,
        checksum,
        flags,
        compact_len_used,
    );
    {
        let (prefix_out, frame) = sink.buf.split_at_mut(prefix.len());
        prefix_out.copy_from_slice(prefix);
        let mut header_slice = &mut frame[..Header::SIZE];
        header.write(&mut header_slice)?;
    }
    *out = sink.into_inner();
    Ok(())
}
/// Serialize an object with a Norito header directly into a seekable writer.
///
/// This is the file-backed equivalent of [`to_bytes`]. It writes a placeholder
/// header first, streams the payload while computing its checksum and final
/// layout flags, then seeks back to fill in the header.
pub fn to_writer_seek<T, W>(writer: &mut W, value: &T) -> Result<(), Error>
where
    T: NoritoSerialize,
    W: Write + Seek,
{
    let start = writer.stream_position()?;
    let encode_guard = EncodeContextGuard::enter();
    let base_flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    validate_layout_code(base_flags)?;
    let flags = base_flags;
    let zero_header = [0u8; Header::SIZE];
    writer.write_all(&zero_header)?;
    let mut padding = payload_padding_for::<T>(flags);
    if padding != 0 {
        const ZEROS: [u8; 64] = [0; 64];
        while padding != 0 {
            let chunk = padding.min(ZEROS.len());
            writer.write_all(&ZEROS[..chunk])?;
            padding -= chunk;
        }
    }
    let mut payload_writer = FramedPayloadWriter::new(writer);
    {
        let _guard = DecodeFlagsGuard::enter(flags);
        let mut encoder = Encoder::new(&mut payload_writer);
        value.serialize(&mut encoder)?;
    }
    let payload_len = u64::try_from(payload_writer.len).map_err(|_| Error::LengthMismatch)?;
    let checksum = payload_writer.digest.sum64();
    let compact_len_used = compact_len_used();
    drop(encode_guard);
    let end = payload_writer.inner.stream_position()?;
    let header = Header::for_layout_code(
        crate::schema::identity::frame_hash::<T>(),
        payload_len,
        checksum,
        flags,
        compact_len_used,
    );
    payload_writer.inner.seek(SeekFrom::Start(start))?;
    header.write(&mut payload_writer.inner)?;
    payload_writer.inner.seek(SeekFrom::Start(end))?;
    Ok(())
}
/// Serialize one canonical Norito frame directly into a non-seekable writer.
///
/// A first, allocation-free pass counts the payload, computes its checksum, and records the layout
/// flags needed by the header. After writing that header and its alignment padding, a second pass
/// writes the payload directly. The second pass is rejected if its length, checksum, or finalized
/// flags differ from the first pass, so a stateful serializer cannot silently invalidate the
/// emitted frame.
///
/// This helper does not allocate output-sized scratch, but callers still need to audit any scratch
/// allocation performed inside `T::serialize` itself. An error after the header has been written
/// leaves a partial frame in `writer`; callers must discard that output.
///
/// # Errors
///
/// Returns the underlying writer or serializer error. It returns [`Error::LengthMismatch`],
/// [`Error::ChecksumMismatch`], or [`Error::NonCanonicalEncoding`] when the second serialization
/// pass changes its payload length, payload bytes, or layout flags, respectively.
#[doc(hidden)]
pub fn write_canonical_to_writer<T, W>(value: &T, writer: &mut W) -> Result<(), Error>
where
    T: NoritoSerialize,
    W: Write + ?Sized,
{
    write_frame_to_writer_with_flags(value, writer, default_encode_flags())
}
/// Serialize one Norito frame directly using the active layout flags.
///
/// This is the non-seekable, allocation-free-output counterpart to [`to_writer_seek`]. It preserves
/// ambient layout selection for serializers such as nested instruction frames. Callers that require
/// the canonical V1 layout independent of ambient state must use [`write_canonical_to_writer`].
/// Serializer-internal scratch still requires source auditing.
///
/// # Errors
///
/// Returns writer and serializer errors and rejects second-pass length,
/// checksum, or finalized-layout drift.
#[doc(hidden)]
pub fn write_frame_to_writer<T, W>(value: &T, writer: &mut W) -> Result<(), Error>
where
    T: NoritoSerialize,
    W: Write + ?Sized,
{
    let base_flags = current_decode_flags_effective().unwrap_or_else(default_encode_flags);
    write_frame_to_writer_with_flags(value, writer, base_flags)
}

#[cfg(test)]
mod write_canonical_tests {
    include!("core/write_canonical_tests.rs");
}
/// Bytes buffered by [`PayloadChecksum`] before one digest update.
const PAYLOAD_CHECKSUM_BLOCK: usize = 512;
/// Streaming CRC64-XZ that batches small serializer writes.
///
/// Serializers emit many short slices (tags, varint prefixes and scalars). Coalescing them
/// in a fixed stack block lets the accelerated kernel run over whole blocks instead of paying
/// a dispatch and a table walk for every tiny write. CRC64 is a streaming checksum, so the
/// result is identical to one pass over the concatenated bytes.
pub(crate) struct PayloadChecksum {
    digest: Crc64Digest,
    pending: [u8; PAYLOAD_CHECKSUM_BLOCK],
    filled: usize,
}
impl PayloadChecksum {
    pub(crate) fn new() -> Self {
        Self {
            digest: Crc64Digest::new(),
            pending: [0; PAYLOAD_CHECKSUM_BLOCK],
            filled: 0,
        }
    }
    #[inline]
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        if bytes.len() <= PAYLOAD_CHECKSUM_BLOCK - self.filled {
            self.pending[self.filled..self.filled + bytes.len()].copy_from_slice(bytes);
            self.filled += bytes.len();
            return;
        }
        self.flush_pending();
        if bytes.len() >= PAYLOAD_CHECKSUM_BLOCK {
            self.digest.write(bytes);
        } else {
            self.pending[..bytes.len()].copy_from_slice(bytes);
            self.filled = bytes.len();
        }
    }
    fn flush_pending(&mut self) {
        if self.filled != 0 {
            self.digest.write(&self.pending[..self.filled]);
            self.filled = 0;
        }
    }
    /// Return the checksum of every byte supplied so far.
    pub(crate) fn sum64(&mut self) -> u64 {
        self.flush_pending();
        self.digest.sum64()
    }
}
struct FramedPayloadWriter<'a, W: ?Sized> {
    inner: &'a mut W,
    len: usize,
    digest: PayloadChecksum,
}
impl<'a, W: ?Sized> FramedPayloadWriter<'a, W> {
    fn new(inner: &'a mut W) -> Self {
        Self {
            inner,
            len: 0,
            digest: PayloadChecksum::new(),
        }
    }
}
impl<W: Write + ?Sized> Write for FramedPayloadWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        encode_work::charge(bytes.len())?;
        self.inner.write_all(bytes)?;
        self.len = self.len.saturating_add(bytes.len());
        self.digest.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
/// Vec destination whose capacity was reserved before construction.
///
/// Every write checks both the semantic frame limit and the already-reserved capacity before
/// calling `extend_from_slice`, so that call cannot trigger a further allocation.
struct FixedCapacityVecWriter<'a> {
    out: &'a mut Vec<u8>,
    max_len: usize,
    rejected_write: bool,
}
impl<'a> FixedCapacityVecWriter<'a> {
    fn new(out: &'a mut Vec<u8>, max_len: usize) -> Self {
        Self {
            out,
            max_len,
            rejected_write: false,
        }
    }
    fn len(&self) -> usize {
        self.out.len()
    }
}
impl Write for FixedCapacityVecWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let Some(end) = self.out.len().checked_add(bytes.len()) else {
            self.rejected_write = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "bounded Norito frame length overflow",
            ));
        };
        if end > self.max_len || end > self.out.capacity() {
            self.rejected_write = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "bounded Norito frame capacity exceeded",
            ));
        }
        self.out.extend_from_slice(bytes);
        Ok(())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// Frame a bare payload with a Norito header and explicitly supplied layout flags.
///
/// The caller supplies the flags of the payload's one declared encoding. This
/// helper does not infer them from ambient state or validate the payload's fields.
pub fn frame_bare_with_header_flags<T: NoritoSerialize>(
    payload: &[u8],
    flags: u8,
) -> Result<Vec<u8>, Error> {
    let padding = payload_padding_for::<T>(flags);
    let frame_len = Header::SIZE
        .checked_add(padding)
        .and_then(|len| len.checked_add(payload.len()))
        .ok_or_else(|| Error::LengthMismatch)?;
    let mut out = Vec::with_capacity(frame_len);
    write_bare_frame_with_header_flags::<T, _>(&mut out, payload, flags)?;
    Ok(out)
}
/// Write a bare payload with a Norito header directly to `writer`.
///
/// This is the streaming equivalent of [`frame_bare_with_header_flags`]. It is
/// useful when the framed payload is embedded immediately into a larger archive
/// and materializing a temporary `Vec<u8>` would add avoidable copy traffic.
pub fn write_bare_frame_with_header_flags<T, W>(
    writer: &mut W,
    payload: &[u8],
    flags: u8,
) -> Result<(), Error>
where
    T: NoritoSerialize,
    W: Write + ?Sized,
{
    fixed_frame::write_bare_frame(
        writer,
        payload,
        crate::schema::identity::frame_hash::<T>(),
        payload_padding_for::<T>(flags),
        flags,
    )
}
/// Convenience: frame the currently-decoding bare payload (from payload context) with a Norito
/// header using the active decode flags so it can be decoded via `from_bytes`. Returns
/// `Error::MissingPayloadContext` when no payload context is active and `Error::MissingLayoutFlags`
/// if the decoder did not negotiate layout flags.
pub fn frame_current_payload_with_default_header<T: NoritoSerialize>() -> Result<Vec<u8>, Error> {
    if let Some(state) = payload_ctx_state() {
        if let Some(schema) = state.schema
            && schema != crate::schema::identity::frame_hash::<T>()
        {
            return Err(Error::SchemaMismatch);
        }
        // SAFETY: an installed state describes a live, borrowed slice (see
        // `PayloadCtxState`), and the bytes are copied into the new frame
        // before this function returns.
        let bytes = unsafe { core::slice::from_raw_parts(state.base, state.len) };
        let header_flags = if state.flags_active {
            state.flags
        } else if let Some(flags) = current_decode_flags_effective() {
            flags
        } else {
            return Err(Error::MissingLayoutFlags);
        };
        frame_bare_with_header_flags::<T>(bytes, header_flags)
    } else {
        Err(Error::MissingPayloadContext)
    }
}
#[cfg(test)]
mod bytesink_tests {
    use super::*;
    #[test]
    fn bytesink_crc_matches_direct() {
        let mut s = ByteSink::with_headroom(4, Header::SIZE);
        s.write_all(&[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(s.checksum(), crc64(&[1, 2, 3, 4, 5]));
    }
    #[test]
    fn bytesink_typed_writes_le() {
        let mut s = ByteSink::with_headroom(0, 0);
        s.write_u8(0x5A);
        s.write_u32_le(0x89ABCDEF);
        s.write_u64_le(0x0123456789ABCDEF);
        s.write_var_u64(300);
        let b = s.into_inner();
        assert_eq!(b.len(), 1 + 4 + 8 + 2);
        assert_eq!(b[0], 0x5A);
        assert_eq!(&b[1..5], &0x89ABCDEFu32.to_le_bytes());
        assert_eq!(&b[5..13], &0x0123456789ABCDEFu64.to_le_bytes());
        assert_eq!(&b[13..15], &[0xAC, 0x02]);
    }
    #[test]
    fn payload_checksum_batches_writes_without_changing_the_crc() {
        let data = (0..4096_u32)
            .map(|index| (index.wrapping_mul(31) ^ (index >> 3)) as u8)
            .collect::<Vec<_>>();
        let expected = crc64_fallback(&data);
        // Chunk sizes straddle the internal block boundary in every position.
        for chunk in [
            1,
            2,
            7,
            PAYLOAD_CHECKSUM_BLOCK - 1,
            PAYLOAD_CHECKSUM_BLOCK,
            PAYLOAD_CHECKSUM_BLOCK + 1,
            3000,
        ] {
            let mut checksum = PayloadChecksum::new();
            for piece in data.chunks(chunk) {
                checksum.update(piece);
                checksum.update(&[]);
            }
            assert_eq!(checksum.sum64(), expected, "chunk {chunk}");
            // Reading the sum is idempotent and later updates extend the stream.
            assert_eq!(checksum.sum64(), expected, "chunk {chunk}");
            checksum.update(&[0xAA]);
            let mut extended = data.clone();
            extended.push(0xAA);
            assert_eq!(checksum.sum64(), crc64_fallback(&extended), "chunk {chunk}");
        }
        assert_eq!(PayloadChecksum::new().sum64(), crc64_fallback(&[]));
    }
    #[test]
    fn bytesink_checksum_covers_only_the_finished_payload() {
        let mut s = ByteSink::with_headroom(0, Header::SIZE);
        for chunk in [&[1_u8][..], &[2, 3], &[], &[4, 5, 6, 7, 8, 9]] {
            s.write_all(chunk).unwrap();
        }
        assert_eq!(s.payload(), &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(s.checksum(), crc64_fallback(&[1, 2, 3, 4, 5, 6, 7, 8, 9]));
        let empty = ByteSink::with_headroom(0, Header::SIZE);
        assert_eq!(empty.checksum(), crc64_fallback(&[]));
    }
    #[test]
    fn bytesink_align_to() {
        let mut s = ByteSink::with_headroom(0, 0);
        s.write_u8(0xAA);
        s.align_to(8);
        let before = s.buf.len();
        // Next write starts at 8-byte boundary
        s.write_u8(0xBB);
        let b = s.into_inner();
        assert_eq!(before, 8);
        assert_eq!(b[0], 0xAA);
        assert!(b[1..8].iter().all(|&x| x == 0));
        assert_eq!(b[8], 0xBB);
    }
}
/// Configuration for compression.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompressionConfig {
    /// Compression level for zstd.
    pub level: i32,
}
// Lightweight telemetry for compression decisions and cost.
// Always counts calls and bytes; timing is gated behind `adaptive-telemetry`.
mod telemetry_compress {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static NONE_SELECTED: AtomicU64 = AtomicU64::new(0);
    static ZSTD_SELECTED: AtomicU64 = AtomicU64::new(0);
    static BYTES_IN_TOTAL: AtomicU64 = AtomicU64::new(0);
    static BYTES_OUT_TOTAL: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "adaptive-telemetry")]
    static COMPRESS_TIME_NS_TOTAL: AtomicU64 = AtomicU64::new(0);
    #[derive(Clone, Copy, Debug)]
    pub struct Snapshot {
        pub calls: u64,
        pub none_selected: u64,
        pub zstd_selected: u64,
        pub bytes_in_total: u64,
        pub bytes_out_total: u64,
        #[cfg(feature = "adaptive-telemetry")]
        pub compress_time_ns_total: u64,
    }
    #[inline]
    pub fn record(is_zstd: bool, bytes_in: usize, bytes_out: usize, _time_ns: u64) {
        CALLS.fetch_add(1, Ordering::Relaxed);
        if is_zstd {
            ZSTD_SELECTED.fetch_add(1, Ordering::Relaxed);
        } else {
            NONE_SELECTED.fetch_add(1, Ordering::Relaxed);
        }
        BYTES_IN_TOTAL.fetch_add(bytes_in as u64, Ordering::Relaxed);
        BYTES_OUT_TOTAL.fetch_add(bytes_out as u64, Ordering::Relaxed);
        #[cfg(feature = "adaptive-telemetry")]
        {
            COMPRESS_TIME_NS_TOTAL.fetch_add(_time_ns, Ordering::Relaxed);
        }
    }
    pub fn snapshot() -> Snapshot {
        Snapshot {
            calls: CALLS.load(Ordering::Relaxed),
            none_selected: NONE_SELECTED.load(Ordering::Relaxed),
            zstd_selected: ZSTD_SELECTED.load(Ordering::Relaxed),
            bytes_in_total: BYTES_IN_TOTAL.load(Ordering::Relaxed),
            bytes_out_total: BYTES_OUT_TOTAL.load(Ordering::Relaxed),
            #[cfg(feature = "adaptive-telemetry")]
            compress_time_ns_total: COMPRESS_TIME_NS_TOTAL.load(Ordering::Relaxed),
        }
    }
    pub fn reset() {
        CALLS.store(0, Ordering::Relaxed);
        NONE_SELECTED.store(0, Ordering::Relaxed);
        ZSTD_SELECTED.store(0, Ordering::Relaxed);
        BYTES_IN_TOTAL.store(0, Ordering::Relaxed);
        BYTES_OUT_TOTAL.store(0, Ordering::Relaxed);
        #[cfg(feature = "adaptive-telemetry")]
        {
            COMPRESS_TIME_NS_TOTAL.store(0, Ordering::Relaxed);
        }
    }
    pub(crate) use Snapshot as CompressSnapshot;
}
/// Return a snapshot of compression telemetry metrics.
pub fn compression_metrics_snapshot() -> telemetry_compress::CompressSnapshot {
    telemetry_compress::snapshot()
}
/// Reset compression telemetry metrics.
#[allow(dead_code)]
pub fn compression_metrics_reset() {
    telemetry_compress::reset()
}
/// JSON: export compression telemetry metrics as a compact JSON value.
#[cfg(feature = "json")]
pub fn compression_metrics_json_value() -> crate::json::Value {
    let s = compression_metrics_snapshot();
    let mut map = crate::json::Map::new();
    map.insert("calls".into(), crate::json::Value::from(s.calls));
    map.insert(
        "none_selected".into(),
        crate::json::Value::from(s.none_selected),
    );
    map.insert(
        "zstd_selected".into(),
        crate::json::Value::from(s.zstd_selected),
    );
    map.insert(
        "bytes_in_total".into(),
        crate::json::Value::from(s.bytes_in_total),
    );
    map.insert(
        "bytes_out_total".into(),
        crate::json::Value::from(s.bytes_out_total),
    );
    #[cfg(feature = "adaptive-telemetry")]
    {
        map.insert(
            "compress_time_ns_total".into(),
            crate::json::Value::from(s.compress_time_ns_total),
        );
    }
    crate::json::Value::Object(map)
}
/// JSON: export compression telemetry metrics as a compact JSON string.
#[cfg(feature = "json")]
pub fn compression_metrics_json_string() -> String {
    let v = compression_metrics_json_value();
    crate::json::to_string(&v).unwrap_or_else(|_| String::from("{}"))
}
/// JSON: compute fieldwise delta between two compression telemetry JSON maps.
#[cfg(feature = "json")]
pub fn compression_metrics_delta_json(
    prev: &crate::json::Value,
    curr: &crate::json::Value,
) -> crate::json::Value {
    use crate::json::Value;
    let mut out = crate::json::Map::new();
    let empty = crate::json::Map::new();
    let p = prev.as_object().unwrap_or(&empty);
    let c = curr.as_object().unwrap_or(&empty);
    for k in [
        "calls",
        "none_selected",
        "zstd_selected",
        "bytes_in_total",
        "bytes_out_total",
        #[cfg(feature = "adaptive-telemetry")]
        "compress_time_ns_total",
    ] {
        if let (Some(Value::Number(a)), Some(Value::Number(b))) = (p.get(k), c.get(k)) {
            let av = a.as_u64().unwrap_or(0);
            let bv = b.as_u64().unwrap_or(0);
            out.insert(k.to_string(), Value::from(bv.saturating_sub(av)));
        }
    }
    Value::Object(out)
}
/// Serialize an object and adaptively choose compression based on payload size
/// and hardware availability.
///
/// Emit zstd only if its body is smaller than the plain payload plus frame padding.
/// The header identifies the selected compression and payload layout.
pub fn to_bytes_auto<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    encode_adaptive_frame(value, heuristics::compress_auto_with_padding)
}

/// Encode one independently readable storage record using the dense layout.
///
/// With compression enabled, try CPU zstd level 6 and keep it only if it
/// shortens the frame. Each record carries its own schema, layout, length
/// and checksum and is read directly by [`crate::decode_from_bytes`]. For
/// trusted records whose expansion exceeds the default allocation budget,
/// use [`crate::decode_from_bytes_with_limits`] with an explicit finite budget.
/// Both readers enforce [`max_archive_len`] on the uncompressed payload.
/// Use the model's canonical encoder when signing or producing protocol wire.
pub fn to_storage_bytes<T: NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    let _layout = DecodeFlagsGuard::enter(WireLayout::Dense.code());
    encode_adaptive_frame(value, heuristics::compress_for_storage)
}

fn encode_adaptive_frame<T: NoritoSerialize>(
    value: &T,
    compress: impl FnOnce(Vec<u8>, usize) -> std::io::Result<(Compression, Vec<u8>)>,
) -> Result<Vec<u8>, Error> {
    let (payload, flags) = encode_bare_with_flags(value)?;
    let checksum = crc64(&payload);
    let len = payload.len() as u64;
    #[cfg(feature = "adaptive-telemetry")]
    let __t0 = std::time::Instant::now();
    let plain_padding = payload_padding_for::<T>(flags);
    let (algorithm, body) = compress(payload, plain_padding)?;
    #[cfg(feature = "adaptive-telemetry")]
    let __ns = __t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    #[cfg(not(feature = "adaptive-telemetry"))]
    let __ns: u64 = 0;
    telemetry_compress::record(
        matches!(algorithm, Compression::Zstd),
        len as usize,
        body.len(),
        __ns,
    );
    let padding = if matches!(algorithm, Compression::None) {
        plain_padding
    } else {
        0
    };
    let mut out = Vec::with_capacity(Header::SIZE + padding + body.len());
    let mut header = Header::new(crate::schema::identity::frame_hash::<T>(), len, checksum);
    header.compression = algorithm;
    header.set_layout_code(flags);
    header.write(&mut out)?;
    if padding != 0 {
        let len = out.len();
        out.resize(len + padding, 0);
    }
    out.extend_from_slice(&body);
    Ok(out)
}
/// Serialize an object using optional compression.
///
/// When the `gpu-compression` feature is enabled, the zstd encoder is executed on the GPU (CUDA on
/// most platforms, Metal on Apple silicon). Otherwise, the CPU implementation is used.
pub fn to_compressed_bytes<T: NoritoSerialize>(
    value: &T,
    compression: Option<CompressionConfig>,
) -> Result<Vec<u8>, Error> {
    let (payload, flags) = encode_bare_with_flags(value)?;
    let checksum = crc64(&payload);
    let len = payload.len() as u64;
    #[cfg(feature = "adaptive-telemetry")]
    let __t0 = std::time::Instant::now();
    let (algorithm, body) = match compression {
        None => (Compression::None, payload),
        Some(cfg) => {
            #[cfg(not(feature = "compression"))]
            {
                let _ = cfg;
                return Err(std::io::Error::other("compression support disabled").into());
            }
            #[cfg(all(feature = "compression", feature = "gpu-compression"))]
            {
                (Compression::Zstd, gpu_zstd::encode_all(payload, cfg.level)?)
            }
            #[cfg(all(feature = "compression", not(feature = "gpu-compression")))]
            {
                (
                    Compression::Zstd,
                    zstd::encode_all(std::io::Cursor::new(payload), cfg.level)?,
                )
            }
        }
    };
    #[cfg(feature = "adaptive-telemetry")]
    let __ns = __t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    #[cfg(not(feature = "adaptive-telemetry"))]
    let __ns: u64 = 0;
    telemetry_compress::record(
        matches!(algorithm, Compression::Zstd),
        len as usize,
        body.len(),
        __ns,
    );
    let padding = if matches!(algorithm, Compression::None) {
        payload_padding_for::<T>(flags)
    } else {
        0
    };
    let mut out = Vec::with_capacity(Header::SIZE + padding + body.len());
    let mut header = Header::new(crate::schema::identity::frame_hash::<T>(), len, checksum);
    header.compression = algorithm;
    header.set_layout_code(flags);
    header.write(&mut out)?;
    if padding != 0 {
        let len = out.len();
        out.resize(len + padding, 0);
    }
    out.extend_from_slice(&body);
    Ok(out)
}
#[cfg(feature = "compression")]
fn validate_zstd_stream(compressed: &[u8]) -> Result<(), Error> {
    if compressed.is_empty() {
        return Err(Error::LengthMismatch);
    }
    let frame_len = zstd::zstd_safe::find_frame_compressed_size(compressed)
        .map_err(|_| Error::LengthMismatch)?;
    if frame_len != compressed.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}
/// Validate one complete compressed frame after charging its expansion budget. Above the
/// configured ceiling, consume the same decoder into a fixed buffer and hash incrementally.
/// Only a complete expansion of the right length and checksum may report a local refusal.
#[cfg(feature = "compression")]
pub(crate) fn read_zstd_payload<R: Read>(
    reader: R,
    header: &Header,
    window_log_max: Option<u32>,
    limit: u64,
) -> Result<Vec<u8>, Error> {
    let payload_len = len_u64_to_usize(header.length)?;
    let mut payload = Vec::new();
    let mut digest = Crc64Digest::new();
    let retain = header.length <= limit;
    if retain {
        payload
            .try_reserve_exact(payload_len)
            .map_err(|_| Error::AllocationFailed {
                bytes: header.length,
            })?;
    }
    let mut decoder = zstd::Decoder::new(reader)?.single_frame();
    if let Some(log) = window_log_max {
        decoder.window_log_max(log)?;
    }
    let mut buf = [0u8; 64 * 1024];
    let mut remaining = payload_len;
    while remaining > 0 {
        let chunk = remaining.min(buf.len());
        let read = decoder.read(&mut buf[..chunk])?;
        if read == 0 {
            return Err(Error::LengthMismatch);
        }
        if retain {
            payload.extend_from_slice(&buf[..read]);
        } else {
            digest.write(&buf[..read]);
        }
        remaining -= read;
    }
    if decoder.read(&mut [0u8; 1])? != 0 || decoder.finish().read(&mut [0u8; 1])? != 0 {
        return Err(Error::LengthMismatch);
    }
    let checksum = if retain {
        crc64(&payload)
    } else {
        digest.sum64()
    };
    if checksum != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    check_validated_archive_limit(header.length, limit)?;
    Ok(payload)
}

/// Decompress bytes produced by [`to_compressed_bytes`].
///
/// If the `gpu-compression` feature is enabled, decompression runs on the GPU
/// (CUDA or Metal depending on the target). Otherwise the CPU path is used.
///
/// Returns an owning archive wrapper whose [`ArchivedBox::try_deserialize`]
/// decodes the payload under the frame's schema and layout flags. No payload
/// context is installed until then.
pub fn from_compressed_bytes<T: for<'de> NoritoDeserialize<'de>>(
    bytes: &[u8],
) -> Result<ArchivedBox<T>, Error> {
    let mut cursor = std::io::Cursor::new(bytes);
    let header = Header::read(&mut cursor)?;
    check_active_header_flags(header.layout_code())?;
    if header.schema != crate::schema::identity::frame_hash::<T>() {
        return Err(Error::SchemaMismatch);
    }
    let payload_len = len_u64_to_usize(header.length)?;
    let compressed = &bytes[Header::SIZE..];
    let payload = match header.compression {
        Compression::None => {
            let padding = payload_padding_for::<T>(header.layout_code());
            let trimmed = payload_without_leading_padding_exact(compressed, payload_len, padding)?;
            if crc64(trimmed) != header.checksum {
                return Err(Error::ChecksumMismatch);
            }
            check_validated_archive_limit(header.length, max_archive_len())?;
            let mut owned = Vec::new();
            owned
                .try_reserve_exact(payload_len)
                .map_err(|_| Error::AllocationFailed {
                    bytes: header.length,
                })?;
            owned.extend_from_slice(trimmed);
            owned
        }
        Compression::Zstd => {
            #[cfg(feature = "compression")]
            {
                with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
                    reserve_decode_allocation(payload_len)
                })?;
                validate_zstd_stream(compressed)?;
                let limit = max_archive_len();
                #[cfg(feature = "gpu-compression")]
                if header.length <= limit {
                    let payload = gpu_zstd::decode_all(compressed, header.length)?;
                    if payload.len() != payload_len {
                        return Err(Error::LengthMismatch);
                    }
                    if crc64(&payload) != header.checksum {
                        return Err(Error::ChecksumMismatch);
                    }
                    return Ok(ArchivedBox::from_payload(
                        payload,
                        header.schema,
                        header.layout_code(),
                    ));
                }
                read_zstd_payload(compressed, &header, None, limit)?
            }
            #[cfg(not(feature = "compression"))]
            {
                return Err(std::io::Error::other("compression support disabled").into());
            }
        }
    };
    Ok(ArchivedBox::from_payload(
        payload,
        header.schema,
        header.layout_code(),
    ))
}
/// Validate a typed frame borrowed from `bytes`.
///
/// The function validates the frame header, checksum, schema hash, payload
/// length, and exact alignment padding without allocating, and returns the
/// borrowed payload as an [`ArchivedFrame`]. The input buffer's address does not
/// affect acceptance. Type-specific payload bounds and structure are checked by
/// [`ArchivedFrame::try_deserialize`], which installs the payload context only
/// while it decodes.
///
/// # Errors
///
/// Returns a header, compression, schema, length, padding or checksum error,
/// and [`Error::DecodeFlagsMismatch`] when an explicit layout selection in
/// force differs from the header's flags.
pub fn from_bytes<'a, T: NoritoDeserialize<'a>>(
    bytes: &'a [u8],
) -> Result<ArchivedFrame<'a, T>, Error> {
    let mut cursor = std::io::Cursor::new(bytes);
    let header = Header::read(&mut cursor)?;
    check_active_header_flags(header.layout_code())?;
    if header.compression != Compression::None {
        return Err(Error::unsupported_compression_with(
            header.compression as u8,
            &[Compression::None],
        ));
    }
    if header.schema != crate::schema::identity::frame_hash::<T>() {
        return Err(Error::SchemaMismatch);
    }
    let pos = cursor.position() as usize;
    let slice = &bytes[pos..];
    let payload_len = len_u64_to_usize(header.length)?;
    let padding = payload_padding_for::<T>(header.layout_code());
    let payload = payload_without_leading_padding_exact(slice, payload_len, padding)?;
    if crc64(payload) != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    check_validated_archive_limit(header.length, max_archive_len())?;
    Ok(ArchivedFrame {
        payload,
        schema: header.schema,
        flags: header.layout_code(),
        _marker: PhantomData,
    })
}
/// A validated view over an archived payload.
///
/// This contains a reference to the payload bytes (after the header) and carries the decode flags
/// set from the header. Constructing a view is observational: it does not install payload or layout
/// state in thread-local decode context. Decode methods scope that state to the operation and
/// restore the caller's state on success, error, or unwind.
#[derive(Clone, Copy)]
pub struct ArchiveView<'a> {
    bytes: &'a [u8],
    padding_len: usize,
    flags: u8,
    schema: [u8; 16],
}
impl<'a> ArchiveView<'a> {
    /// Payload bytes (already validated by checksum and header length).
    pub fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }
    /// Expose header layout flags.
    pub fn flags(&self) -> u8 {
        self.flags
    }
    /// Expose the schema hash stored in the header.
    pub fn schema(&self) -> [u8; 16] {
        self.schema
    }
    fn decode_with<T, F>(&self, decode: F) -> Result<T, Error>
    where
        F: FnOnce(&'a [u8]) -> Result<(T, usize), Error>,
    {
        let _ctx =
            PayloadCtxGuard::enter_with_schema_and_flags(self.bytes, self.schema, self.flags);
        let (value, used) = decode(self.bytes)?;
        validate_decode_consumption(self.bytes, used)?;
        Ok(value)
    }
    fn decode_inner<T: DecodeFromSlice<'a>>(&self) -> Result<T, Error> {
        self.decode_with(T::decode_from_slice)
    }
    /// Decode a value from the payload using the bounded slice-based path,
    /// enforcing the header schema hash and payload-derived resource limits.
    pub fn decode<T>(&self) -> Result<T, Error>
    where
        T: DecodeFromSlice<'a> + NoritoDeserialize<'a>,
    {
        if self.schema != crate::schema::identity::frame_hash::<T>() {
            return Err(Error::SchemaMismatch);
        }
        if self.padding_len != payload_padding_for::<T>(self.flags) {
            return Err(Error::LengthMismatch);
        }
        with_decode_limits(crate::canonical_decode_limits(self.bytes.len()), || {
            self.decode_inner()
        })
    }
    /// Decode a value under payload-derived resource limits while requiring the
    /// slice decoder to consume the complete payload.
    ///
    /// This explicit name is retained for call sites that emphasize canonical
    /// framing. All V1 archive-view decoders require complete payload consumption.
    pub fn decode_exact<T>(&self) -> Result<T, Error>
    where
        T: DecodeFromSlice<'a> + NoritoDeserialize<'a>,
    {
        if self.schema != crate::schema::identity::frame_hash::<T>() {
            return Err(Error::SchemaMismatch);
        }
        if self.padding_len != payload_padding_for::<T>(self.flags) {
            return Err(Error::LengthMismatch);
        }
        with_decode_limits(crate::canonical_decode_limits(self.bytes.len()), || {
            self.decode_inner()
        })
    }
    /// Decode a value with a custom payload decoder while enforcing the header schema,
    /// type-specific padding, payload-derived resource limits, and complete payload consumption.
    ///
    /// `T` is the original wire type and determines schema and padding. `R` may retain borrowed
    /// payload views or independently prepaid allocations instead of reconstructing `T`. The
    /// callback remains responsible for field structure and canonical validation; a frame view
    /// never authenticates the decoded value. It must report complete payload consumption.
    ///
    /// The view's payload context and layout flags are installed only while `decode` runs and are
    /// restored even if the decoder returns an error or unwinds. Payload-derived limits compose
    /// with any stricter outer decoder budget regardless of the callback's result type.
    pub fn decode_exact_with<T, R, F>(&self, decode: F) -> Result<R, Error>
    where
        T: NoritoDeserialize<'a>,
        F: FnOnce(&'a [u8]) -> Result<(R, usize), Error>,
    {
        if self.schema != crate::schema::identity::frame_hash::<T>() {
            return Err(Error::SchemaMismatch);
        }
        if self.padding_len != payload_padding_for::<T>(self.flags) {
            return Err(Error::LengthMismatch);
        }
        with_decode_limits(crate::canonical_decode_limits(self.bytes.len()), || {
            self.decode_with(decode)
        })
    }
    /// Decode a value under payload-derived resource limits without enforcing the schema hash.
    pub fn decode_unchecked<T: DecodeFromSlice<'a>>(&self) -> Result<T, Error> {
        with_decode_limits(crate::canonical_decode_limits(self.bytes.len()), || {
            self.decode_inner()
        })
    }
}
fn validate_decode_consumption(bytes: &[u8], used: usize) -> Result<(), Error> {
    if used == bytes.len() {
        return Ok(());
    }
    Err(Error::LengthMismatch)
}
/// Validate bytes and return an archive view over the payload slice.
pub fn from_bytes_view<'a>(bytes: &'a [u8]) -> Result<ArchiveView<'a>, Error> {
    let view = validate_archive_view(bytes)?;
    check_validated_archive_limit(view.bytes.len() as u64, max_archive_len())?;
    Ok(view)
}

fn validate_archive_view(bytes: &[u8]) -> Result<ArchiveView<'_>, Error> {
    let mut cursor = std::io::Cursor::new(bytes);
    let header = Header::read(&mut cursor)?;
    if header.compression != Compression::None {
        return Err(Error::unsupported_compression_with(
            header.compression as u8,
            &[Compression::None],
        ));
    }
    let pos = cursor.position() as usize;
    let slice = &bytes[pos..];
    let payload_len = len_u64_to_usize(header.length)?;
    // A dense frame has no padding; a minor-0 frame read without its type may
    // carry up to `MAX_HEADER_PADDING` zero bytes, checked by typed decoders.
    let max_padding = match header.layout() {
        WireLayout::Dense => 0,
        WireLayout::Fixed | WireLayout::Compact => MAX_HEADER_PADDING,
    };
    let payload = payload_without_leading_padding(slice, payload_len, max_padding)?;
    let padding_len = slice.len() - payload.len();
    if crc64(payload) != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    Ok(ArchiveView {
        bytes: payload,
        padding_len,
        flags: header.layout_code(),
        schema: header.schema,
    })
}
/// Decode a value of `T` directly from bytes via an archive view under a
/// payload-derived resource budget.
pub fn decode_from_bytes<'a, T>(bytes: &'a [u8]) -> Result<T, Error>
where
    T: crate::NoritoDeserialize<'a> + DecodeFromSlice<'a> + 'a,
{
    with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
        decode_from_bytes_inner(bytes)
    })
}
fn decode_from_bytes_inner<'a, T>(bytes: &'a [u8]) -> Result<T, Error>
where
    T: crate::NoritoDeserialize<'a> + DecodeFromSlice<'a> + 'a,
{
    let _state_guard = IsolatedDecodeGuard::enter();
    let view = validate_archive_view(bytes)?;
    if view.schema() != crate::schema::identity::frame_hash::<T>() {
        return Err(Error::SchemaMismatch);
    }
    if view.padding_len != payload_padding_for::<T>(view.flags) {
        return Err(Error::LengthMismatch);
    }
    check_validated_archive_limit(view.bytes.len() as u64, max_archive_len())?;
    let payload_src = view.as_bytes();
    let flags = view.flags;
    crate::guarded_try_deserialize(|| {
        let _guard = PayloadCtxGuard::enter_with_flags(payload_src, flags);
        let (value, used) = <T as DecodeFromSlice>::decode_from_slice(payload_src)?;
        validate_decode_consumption(payload_src, used)?;
        Ok(value)
    })
}
/// Bounded slice decode with an explicit resource budget.
///
/// This enters the private decoder directly, allowing a caller to select a larger, still-finite
/// budget without inheriting the payload-derived default. Nested calls cannot relax a limit already
/// active in the calling decode scope.
///
/// # Errors
///
/// Returns an archive-validation, deserialization, or resource-budget error.
pub fn decode_from_bytes_with_limits<'a, T>(
    bytes: &'a [u8],
    limits: DecodeLimits,
) -> Result<T, Error>
where
    T: crate::NoritoDeserialize<'a> + DecodeFromSlice<'a> + 'a,
{
    with_decode_limits(limits, || decode_from_bytes_inner(bytes))
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldDecodeBoundary {
    Canonical,
    Prefix,
}
struct FieldDecodeBoundaryGuard {
    previous: FieldDecodeBoundary,
}
impl FieldDecodeBoundaryGuard {
    fn enter(boundary: FieldDecodeBoundary) -> Self {
        let previous = FIELD_DECODE_BOUNDARY.with(|slot| slot.replace(boundary));
        Self { previous }
    }
}
impl Drop for FieldDecodeBoundaryGuard {
    fn drop(&mut self) {
        FIELD_DECODE_BOUNDARY.with(|slot| slot.set(self.previous));
    }
}
trait ErasedFieldSlot {
    fn archived_size(&self) -> usize;
    fn type_name(&self) -> &'static str;
    /// Decode the field payload `field`, under a context that covers it.
    fn try_decode(&mut self, field: &[u8]) -> Result<(), Error>;
    fn canonical_match(&self, expected: &[u8], require_complete: bool) -> Result<usize, Error>;
}
/// Compare `value`'s payload, serialized under the active layout, with the
/// start of `expected`, as serializing it into an [`ExactSliceWriter`] does.
///
/// Outside a bounded work or count scope each length-prefixed child is
/// compared against the length the expected bytes declare instead of being
/// measured first, so nesting does not multiply the work; the verdict is the
/// same. Inside such a scope the measured path keeps its fixed charges.
pub(crate) fn compare_payload<'e>(
    value: &dyn SerializePayload,
    expected: &'e [u8],
) -> (Result<(), Error>, ExactSliceWriter<'e>) {
    if encode_work::thread_accounting_active() {
        let mut exact = ExactSliceWriter::new(expected);
        let result = serialize_to_writer(value, &mut exact);
        return (result, exact);
    }
    Encoder::compare_against(expected, |encoder| value.serialize(encoder))
}
fn match_canonical_payload(
    value: &dyn SerializePayload,
    expected: &[u8],
    require_complete: bool,
) -> Result<usize, Error> {
    let (encode_result, exact) = compare_payload(value, expected);
    if exact.mismatched() {
        return Err(Error::LengthMismatch);
    }
    encode_result?;
    if require_complete && !exact.is_complete() {
        return Err(Error::LengthMismatch);
    }
    Ok(exact.matched_len())
}
pub(crate) struct TypedFieldSlot<T> {
    value: Option<T>,
}
impl<T> TypedFieldSlot<T> {
    pub(crate) fn new() -> Self {
        Self { value: None }
    }
    pub(crate) fn into_value(mut self) -> Result<T, Error> {
        self.take_value()
    }
    pub(crate) fn take_value(&mut self) -> Result<T, Error> {
        self.value.take().ok_or_else(|| Error::LengthMismatch)
    }
    pub(crate) fn value(&self) -> Result<&T, Error> {
        self.value.as_ref().ok_or_else(|| Error::LengthMismatch)
    }
}
impl<T> ErasedFieldSlot for TypedFieldSlot<T>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    fn archived_size(&self) -> usize {
        archived_payload_size::<T>()
    }
    fn type_name(&self) -> &'static str {
        core::any::type_name::<T>()
    }
    fn try_decode(&mut self, field: &[u8]) -> Result<(), Error> {
        let value = T::try_deserialize(borrowed_archived_marker::<T>(field))?;
        self.value = Some(value);
        Ok(())
    }
    fn canonical_match(&self, expected: &[u8], require_complete: bool) -> Result<usize, Error> {
        let value = self.value.as_ref().ok_or_else(|| Error::LengthMismatch)?;
        match_canonical_payload(value, expected, require_complete)
    }
}
fn resolve_erased_field_used(
    boundary: FieldDecodeBoundary,
    slot: &dyn ErasedFieldSlot,
    payload: &[u8],
    used_ctx: Option<usize>,
) -> Result<usize, Error> {
    let payload_len = payload.len();
    match boundary {
        FieldDecodeBoundary::Canonical => match used_ctx {
            Some(used) if used != 0 => {
                if used == payload_len {
                    Ok(used)
                } else if used > payload_len {
                    Err(Error::LengthMismatch)
                } else {
                    slot.canonical_match(payload, true)
                }
            }
            _ => slot.canonical_match(payload, true),
        },
        FieldDecodeBoundary::Prefix => {
            if let Some(used) = used_ctx.filter(|used| *used != 0) {
                if used > payload_len {
                    return Err(Error::LengthMismatch);
                }
                let canonical = slot.canonical_match(payload, false)?;
                if used > canonical {
                    return Err(Error::LengthMismatch);
                }
                Ok(canonical)
            } else {
                slot.canonical_match(payload, false)
            }
        }
    }
}
/// Thread state displaced while one field decodes, restored on return and unwind.
struct FieldScope<'tls> {
    tls: &'tls DecodeTls,
    depth: usize,
    flags: Option<DecodeFlags>,
    boundary: Option<FieldDecodeBoundary>,
}
impl Drop for FieldScope<'_> {
    fn drop(&mut self) {
        if let Some(boundary) = self.boundary {
            self.tls.boundary.set(boundary);
        }
        if let Some(flags) = self.flags {
            self.tls.flags.set(flags);
        }
        self.tls.nesting_depth.set(self.depth);
    }
}
/// The field's payload context, left before its consumption is resolved.
///
/// Like [`PayloadCtxGuard`], it is dropped inside [`DecodeTls::decode_field`],
/// before the borrow of the field bytes it installed ends.
struct FieldPayload<'tls> {
    tls: &'tls DecodeTls,
    frame: PayloadFrame,
}
impl Drop for FieldPayload<'_> {
    fn drop(&mut self) {
        self.tls.leave_payload(&self.frame);
    }
}
/// Panic-suppression depth held while one field decoder runs.
struct SuppressedPanics<'tls>(&'tls Cell<u32>);
impl Drop for SuppressedPanics<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}
impl DecodeTls {
    /// Run a type-erased field decoder with the panic policy of
    /// [`crate::guarded_try_deserialize`]. One non-generic body serves every
    /// field type while keeping the concrete type name in diagnostics.
    /// Keep the unwind boundary inside the shared caller in optimized builds.
    /// Returning its nested result out of line copies an entire codec error
    /// even for the successful, zero-sized case.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn invoke_field_decoder(
        &self,
        slot: &mut dyn ErasedFieldSlot,
        field: &[u8],
    ) -> Result<(), Error> {
        crate::install_decode_panic_hook();
        self.panic_depth
            .set(self.panic_depth.get().saturating_add(1));
        let _suppressed = SuppressedPanics(&self.panic_depth);
        let decode = std::panic::AssertUnwindSafe(|| slot.try_decode(field));
        match std::panic::catch_unwind(decode) {
            Ok(result) => result,
            Err(panic) => Err(crate::suppressed_decode_panic(slot.type_name(), &*panic)),
        }
    }
    /// Borrow the length-prefixed field at `offset` of `payload`.
    ///
    /// Framing borrows the original payload; it owns no body or alignment
    /// buffer. Concrete child decoders charge the storage they construct.
    fn take_length_prefixed_field<'a>(
        &self,
        payload: &'a [u8],
        offset: usize,
    ) -> Result<(&'a [u8], usize), Error> {
        let Some(remaining) = payload.get(offset..) else {
            return Err(Error::LengthMismatch);
        };
        let flags = self.effective_flags().unwrap_or_else(default_encode_flags);
        let (length, header_len) = if compact_len_enabled_for_flags(flags) {
            decode_varint_from_slice(remaining)?
        } else {
            let Some(prefix) = remaining.first_chunk::<8>() else {
                return Err(Error::LengthMismatch);
            };
            (u64::from_le_bytes(*prefix), 8)
        };
        self.record_access(remaining.as_ptr(), header_len);
        self.check_field_length(length)?;
        let Ok(field_len) = usize::try_from(length) else {
            return Err(Error::LengthMismatch);
        };
        let Some(data_start) = offset.checked_add(header_len) else {
            return Err(Error::LengthMismatch);
        };
        let Some(data_end) = data_start.checked_add(field_len) else {
            return Err(Error::LengthMismatch);
        };
        let Some(field) = payload.get(data_start..data_end) else {
            return Err(Error::LengthMismatch);
        };
        Ok((field, data_end))
    }
    /// Admit the canonical field `bytes` of a `width`-byte scalar.
    ///
    /// These are the checks [`Self::decode_field`] makes before a scalar
    /// reads its bytes, in the same order: the per-field ceiling, the nesting
    /// level the field occupies and a body of at least `width` bytes. A
    /// scalar neither recurses nor frames children, so the level is checked
    /// without being entered and no nested context or layout is installed.
    #[inline]
    fn admit_scalar_field(
        &self,
        bytes: &[u8],
        width: usize,
        length_admitted: bool,
    ) -> Result<(), Error> {
        if !length_admitted {
            self.check_field_length(
                u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?,
            )?;
        }
        match self.nesting_depth.get().checked_add(1) {
            Some(depth) if depth <= self.tightest_limits().depth_ceiling => {}
            // The ordered walk reports the refusing layer or the overflow.
            _ => {
                checked_decode_depth(1)?;
            }
        }
        if bytes.len() < width {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }
    /// Settle a scalar field whose first `width` bytes were just decoded.
    ///
    /// The enclosing payload records those bytes as read. A field longer than
    /// its scalar is not canonical; a value error, reported by the caller,
    /// takes precedence over that, as it does in [`Self::decode_field`].
    #[inline]
    fn settle_scalar_field(&self, bytes: &[u8], width: usize, decoded: bool) -> Result<(), Error> {
        if decoded && bytes.len() == width {
            self.record_access(bytes.as_ptr(), width);
            return Ok(());
        }
        self.absorb_nested_access(bytes.as_ptr(), bytes.len(), width);
        if decoded {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }
    /// Decode one field payload through `slot`; see [`decode_field_erased`].
    ///
    /// `framed_in_parent` means the caller borrowed this exact field from
    /// the active payload and checked its length against the field ceilings.
    fn decode_field(
        &self,
        bytes: &[u8],
        boundary: FieldDecodeBoundary,
        slot: &mut dyn ErasedFieldSlot,
        framed_in_parent: bool,
    ) -> Result<usize, Error> {
        if matches!(boundary, FieldDecodeBoundary::Canonical) && !framed_in_parent {
            // The canonical field slice is borrowed. Check its wire-size ceiling
            // here; concrete decoders charge only buffers and owned values they
            // actually allocate.
            self.check_field_length(
                u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?,
            )?;
        }
        let mut scope = FieldScope {
            tls: self,
            depth: self.enter_depth()?,
            flags: None,
            boundary: None,
        };
        if bytes.is_empty() {
            if slot.archived_size() != 0 {
                return Err(Error::LengthMismatch);
            }
            let _payload = FieldPayload {
                tls: self,
                frame: self.enter_inherited_payload(&[], 0),
            };
            self.invoke_field_decoder(slot, &[])?;
            return Ok(0);
        }
        if !self.flags.get().active {
            let flags = self.effective_flags().unwrap_or_else(default_encode_flags);
            scope.flags = Some(self.select_flags(flags));
        }
        if crate::debug_trace_enabled() && matches!(boundary, FieldDecodeBoundary::Canonical) {
            eprintln!(
                "decode_field_canonical::<{}> len={}",
                slot.type_name(),
                bytes.len()
            );
        }
        // `Archived<T>` is a byte-aligned marker and every decoder reads through
        // the bounds-checked payload context, so the original field is borrowed in
        // place at any address. No alignment copy is allocated or charged.
        let payload = FieldPayload {
            tls: self,
            frame: self.enter_inherited_payload(bytes, bytes.len()),
        };
        scope.boundary = Some(self.boundary.replace(boundary));
        self.invoke_field_decoder(slot, bytes)?;
        let used_ctx = self.payload.get().map(|state| state.max_access);
        drop(payload);
        // A nonempty subfield of this parent has already propagated its
        // entire observed range through leave_payload. A detached slice or
        // a prefix still needs explicit reconciliation below.
        if framed_in_parent
            && boundary == FieldDecodeBoundary::Canonical
            && used_ctx == Some(bytes.len())
        {
            return Ok(bytes.len());
        }
        let used = resolve_erased_field_used(boundary, slot, bytes, used_ctx)?;
        // Scalar decoders may not record an access at all. Record the resolved
        // canonical consumption against the original field.
        self.record_access(bytes.as_ptr(), used.min(bytes.len()));
        Ok(used)
    }
}
#[inline(never)]
fn decode_field_erased(
    bytes: &[u8],
    boundary: FieldDecodeBoundary,
    slot: &mut dyn ErasedFieldSlot,
) -> Result<usize, Error> {
    DECODE.with(|tls| tls.decode_field(bytes, boundary, slot, false))
}
/// Payload width of `T` when field framing may decode it as a fixed-width scalar.
///
/// Tracing reports every field through the general decoder, so it turns this off.
#[inline]
fn scalar_field_width<T>() -> Option<usize>
where
    T: for<'de> DeserializePayload<'de>,
{
    <T as DeserializePayload<'static>>::__NORITO_SCALAR_WIDTH
        .filter(|_| !crate::debug_trace_enabled())
}
/// Decode into one caller-retained value slot, returning no large owned temporary through
/// the framing and resource-scope stack. The slot owns cleanup on every failure or unwind.
pub(crate) fn decode_field_canonical_into_slot<T>(
    bytes: &[u8],
    slot: &mut TypedFieldSlot<T>,
) -> Result<(), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    let used = decode_field_erased(bytes, FieldDecodeBoundary::Canonical, slot)?;
    if used != bytes.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}
/// Decode a field payload using the canonical codec implementation without
/// requiring a specialized `DecodeFromSlice` implementation.
///
/// Returns both the decoded value and the number of bytes that were consumed from `bytes`.
pub fn decode_field_canonical<T>(bytes: &[u8]) -> Result<(T, usize), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    if let Some(width) = scalar_field_width::<T>() {
        return DECODE.with(|tls| {
            tls.admit_scalar_field(bytes, width, false)?;
            let value = <T as DeserializePayload<'static>>::__norito_scalar(&bytes[..width]);
            tls.settle_scalar_field(bytes, width, value.is_ok())?;
            Ok((value?, bytes.len()))
        });
    }
    let mut slot = TypedFieldSlot::<T>::new();
    let used = decode_field_erased(bytes, FieldDecodeBoundary::Canonical, &mut slot)?;
    Ok((slot.into_value()?, used))
}
/// Decode a single field from the front of `bytes`, permitting trailing bytes after the field.
///
/// This is intended for callers that decode a self-delimiting value followed by bytes they own
/// (for example an outer frame's trailer). The returned `usize` is the canonical byte length
/// consumed by the decoded field; the caller decides whether the remainder is permitted.
pub fn decode_field_prefix<T>(bytes: &[u8]) -> Result<(T, usize), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    let mut slot = TypedFieldSlot::<T>::new();
    let used = decode_field_erased(bytes, FieldDecodeBoundary::Prefix, &mut slot)?;
    Ok((slot.into_value()?, used))
}
/// Borrow `len` bytes at `offset` of the active payload from `archived`, with
/// the next offset.
#[inline]
fn take_context_field(
    archived: &Archived<()>,
    offset: usize,
    len: usize,
) -> Result<(&[u8], usize), Error> {
    let payload = payload_slice(archived)?;
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::LengthMismatch)?;
    let field = payload
        .get(offset..end)
        .ok_or_else(|| Error::LengthMismatch)?;
    Ok((field, end))
}
#[inline]
fn take_length_prefixed_context_field(
    archived: &Archived<()>,
    offset: usize,
) -> Result<(&[u8], usize), Error> {
    DECODE.with(|tls| {
        let payload = tls.payload_from(archived)?;
        tls.take_length_prefixed_field(payload, offset)
    })
}
fn take_length_prefixed_field(payload: &[u8], offset: usize) -> Result<(&[u8], usize), Error> {
    let remaining = payload.get(offset..).ok_or_else(|| Error::LengthMismatch)?;
    // Framing borrows the original payload; it owns no body or alignment buffer.
    // Concrete child decoders charge the storage they actually construct.
    let (field_len, header_len) = inspect_len_from_slice(remaining)?;
    let data_start = offset
        .checked_add(header_len)
        .ok_or_else(|| Error::LengthMismatch)?;
    let data_end = data_start
        .checked_add(field_len)
        .ok_or_else(|| Error::LengthMismatch)?;
    let field = payload
        .get(data_start..data_end)
        .ok_or_else(|| Error::LengthMismatch)?;
    Ok((field, data_end))
}
/// Decode one length-prefixed field at `offset` of the active payload from
/// `archived`.
///
/// This is a shared implementation detail for derive-generated decoders. It
/// advances `offset` past the framing header and the canonically consumed
/// field, while keeping all range validation in one path that is generic only
/// in the field type.
#[doc(hidden)]
#[inline]
pub fn decode_context_field_canonical<T>(
    archived: &Archived<impl Sized>,
    offset: &mut usize,
) -> Result<T, Error>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    decode_context_field_canonical_at(archived.cast(), offset)
}
#[inline(never)]
fn decode_context_field_canonical_at<T>(
    archived: &Archived<()>,
    offset: &mut usize,
) -> Result<T, Error>
where
    T: for<'de> crate::DeserializePayload<'de> + crate::SerializePayload,
{
    if let Some(width) = scalar_field_width::<T>() {
        return DECODE.with(|tls| {
            let payload = tls.payload_from(archived)?;
            let (field, next_offset) = tls.take_length_prefixed_field(payload, *offset)?;
            // Framing admitted this exact length against the per-field ceilings.
            tls.admit_scalar_field(field, width, true)?;
            let value = <T as DeserializePayload<'static>>::__norito_scalar(&field[..width]);
            tls.settle_scalar_field(field, width, value.is_ok())?;
            let value = value?;
            *offset = next_offset;
            Ok(value)
        });
    }
    // Retain one decoded owner here instead of propagating `(T, usize)` through
    // another generic return frame. Fixed arrays can make each such temporary
    // several KiB, accumulated at every nested record field in debug builds.
    let mut slot = TypedFieldSlot::<T>::new();
    decode_context_field_into(archived, offset, &mut slot)?;
    slot.into_value()
}
/// Frame and canonically decode the field at `offset` into `slot`.
///
/// Framing, the per-field ceiling, the child's context and its exact
/// consumption share one lookup of the thread's decoder state, and one
/// non-generic body serves every field type.
#[inline(never)]
fn decode_context_field_into(
    archived: &Archived<()>,
    offset: &mut usize,
    slot: &mut dyn ErasedFieldSlot,
) -> Result<(), Error> {
    DECODE.with(|tls| {
        let payload = tls.payload_from(archived)?;
        let (field, next_offset) = tls.take_length_prefixed_field(payload, *offset)?;
        // Framing admitted this exact length against the per-field ceilings.
        let used = tls.decode_field(field, FieldDecodeBoundary::Canonical, slot, true)?;
        if used != field.len() {
            return Err(Error::LengthMismatch);
        }
        *offset = next_offset;
        Ok(())
    })
}
/// Copy one fixed-width byte-array field at `offset` of the active payload from
/// `archived`.
///
/// The field has no length prefix; hand-written decoders use this for raw `[u8; N]` members.
#[doc(hidden)]
#[inline]
pub fn decode_context_byte_array<const N: usize>(
    archived: &Archived<impl Sized>,
    offset: &mut usize,
) -> Result<[u8; N], Error> {
    decode_context_byte_array_at(archived.cast(), offset)
}
#[inline(never)]
fn decode_context_byte_array_at<const N: usize>(
    archived: &Archived<()>,
    offset: &mut usize,
) -> Result<[u8; N], Error> {
    let (field, next_offset) = take_context_field(archived, *offset, N)?;
    let mut value = [0; N];
    value.copy_from_slice(field);
    *offset = next_offset;
    Ok(value)
}
/// Copy one length-prefixed byte-array field at `offset` of the active payload
/// from `archived`.
///
/// The prefix follows the active `COMPACT_LEN` layout and must declare exactly `N` bytes.
#[doc(hidden)]
#[inline]
pub fn decode_context_framed_byte_array<const N: usize>(
    archived: &Archived<impl Sized>,
    offset: &mut usize,
) -> Result<[u8; N], Error> {
    decode_context_framed_byte_array_at(archived.cast(), offset)
}
#[inline(never)]
fn decode_context_framed_byte_array_at<const N: usize>(
    archived: &Archived<()>,
    offset: &mut usize,
) -> Result<[u8; N], Error> {
    let (field, next_offset) = take_length_prefixed_context_field(archived, *offset)?;
    if field.len() != N {
        return Err(Error::LengthMismatch);
    }
    let mut value = [0; N];
    value.copy_from_slice(field);
    *offset = next_offset;
    Ok(value)
}
/// Finish a derive-generated field sequence that starts at `archived`, at the
/// active decode boundary.
///
/// Canonical field decodes must consume the complete payload. Prefix decodes may leave trailing
/// bytes for the caller and report their exact offset.
#[doc(hidden)]
#[inline]
pub fn finish_context_fields(archived: &Archived<impl Sized>, offset: usize) -> Result<(), Error> {
    finish_context_fields_at(archived.cast(), offset)
}
#[inline(never)]
fn finish_context_fields_at(archived: &Archived<()>, offset: usize) -> Result<(), Error> {
    DECODE.with(|tls| {
        let payload = tls.payload_from(archived)?;
        if offset > payload.len()
            || (tls.boundary.get() == FieldDecodeBoundary::Canonical && offset != payload.len())
        {
            return Err(Error::LengthMismatch);
        }
        tls.record_access(payload.as_ptr(), offset);
        Ok(())
    })
}
/// Decode a field using its `DecodeFromSlice` implementation, ensuring full
/// consumption without re-encoding for canonical byte checks.
///
/// This is intended for hot paths where re-serializing is too costly and the
/// slice-based decoder already guarantees canonical consumption.
fn decode_field_with_slice_decoder<T>(
    bytes: &[u8],
    require_full_consumption: bool,
) -> Result<(T, usize), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + for<'de> DecodeFromSlice<'de>,
{
    if bytes.is_empty() {
        if archived_payload_size::<T>() == 0 {
            let _guard = PayloadCtxGuard::enter(&[]);
            let value =
                crate::guarded_try_deserialize(
                    || T::try_deserialize(empty_archived_marker::<T>()),
                )?;
            return Ok((value, 0));
        }
        return Err(Error::LengthMismatch);
    }
    let _flags_guard = enter_field_codec_flags();
    let payload_guard = PayloadCtxGuard::enter(bytes);
    let (value, used) = <T as DecodeFromSlice>::decode_from_slice(bytes)?;
    if require_full_consumption && used != bytes.len() {
        return Err(Error::LengthMismatch);
    }
    note_payload_access(bytes, used);
    drop(payload_guard);
    Ok((value, used))
}
pub fn decode_field_canonical_slice<T>(bytes: &[u8]) -> Result<(T, usize), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + for<'de> DecodeFromSlice<'de>,
{
    decode_field_with_slice_decoder(bytes, true)
}
/// Decode a field using its `DecodeFromSlice` implementation, ensuring full
/// consumption without re-encoding for canonical byte checks.
///
/// This is intended for hot paths where re-serializing is too costly and the
/// slice-based decoder already guarantees canonical consumption.
pub fn decode_field_canonical_from_slice<T>(bytes: &[u8]) -> Result<(T, usize), Error>
where
    T: for<'de> crate::DeserializePayload<'de> + for<'de> DecodeFromSlice<'de>,
{
    decode_field_canonical_slice(bytes)
}
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "core/budget_context_tests.rs"]
mod budget_context_tests;

#[cfg(test)]
#[path = "core/history_owned_serialization_tests.rs"]
mod history_owned_serialization_tests;

/// Stream a canonical original-T frame from a borrowed payload through one finite
/// work scope. `prepare` receives the codec's checked full frame length after
/// its checksum pass and before any output; it must acquire original storage
/// charge before allocation. The same allowance remains active through nested
/// measurement, preparation and final output. Nested bounded entries refuse.
///
/// T selects real schema and alignment. Bounded entry requires T's literal
/// static frame identity and prepays hashing; dynamic identities refuse even if
/// previously memoized. The caller must prove P is T's original payload and
/// separately bound/fund source work and all
/// serializer-internal scratch before entry. This codec boundary grants no
/// semantic validation, source authentication or journal/custody authority.
/// On error, discard incomplete output. No default allowance is supplied.
pub fn write_canonical_payload_bounded<T, P, W, F>(
    payload: &P,
    writer: &mut W,
    limits: EncodeWorkLimits,
    prepare: F,
) -> Result<(), BoundedEncodeWorkError>
where
    T: NoritoSerialize,
    P: SerializePayload + ?Sized,
    W: Write + ?Sized,
    F: FnOnce(&mut W, usize) -> Result<(), Error>,
{
    let guard = encode_work::Guard::enter(limits)?;
    let mut output = encode_work::Output { inner: writer };
    let result = encode_frames::write_typed_payload_frame_with_prefix::<T, P, _, _>(
        payload,
        &mut output,
        default_encode_flags(),
        |output, frame_len| {
            guard.check()?;
            encode_work::admit_frame(frame_len, limits.max_frame_bytes)?;
            prepare(&mut *output.inner, frame_len)?;
            guard.check()
        },
    );
    guard.finish(result)
}

#[cfg(test)]
#[path = "core/encode_work_tests.rs"]
mod bounded_encode_work_tests;
