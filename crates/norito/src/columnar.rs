//! Norito Column Blocks (adaptive, internal)
//!
//! This module implements a columnar block layout for homogeneous sequences and
//! exposes an adaptive API that automatically chooses between the traditional
//! Array-of-Structs (AoS) Norito encoding and the columnar layout based on
//! simple heuristics. To developers, this is just “Norito” – the layout choice
//! is an internal detail selected for performance and size.
//!
//! Layout (NCB v1) for a specific row shape `(u64, &str, bool)`:
//! - `n: u32` rows
//! - descriptor byte `0x13` (u64 | str | bool) for sanity checking
//! - Column 1 (u64): pad to 8-byte alignment, then `[u64; n]` little-endian
//! - Column 2 (str): pad to 4-byte alignment, `[u32; n+1]` offsets then
//!   `data: [u8; offsets[n]]` (UTF-8 bytes, not NUL-terminated)
//!   Offsets start at zero, increase monotonically along UTF-8 character
//!   boundaries (empty names may repeat an offset), and end at the blob length.
//! - Column 3 (bool): packed bitset of length `ceil(n/8)` bytes (LSB-first)
//!
//! All padding bytes are zeroed and at most 7 bytes are inserted before a
//! column to meet alignment.
//!
//! Adaptive API
//! - Helpers in this module produce a one-byte tagged payload and hide the
//!   AoS vs NCB choice from callers.
//! - For small inputs (AoS path), encoders use compact, ad-hoc AoS formats that
//!   honor the active decode/layout flags. Lengths follow `COMPACT_LEN` (varint
//!   when enabled, fixed u64 otherwise).
//! - Tag values are an internal detail: `0x00` = AoS, `0x01` = columnar.

use std::borrow::Cow;

use crate::{
    aos,
    core::{self, ByteSink, Error},
    telemetry::{Timer, columnar as telemetry},
};

#[inline]
fn read_row_count_prefix(bytes: &[u8]) -> Result<usize, Error> {
    let raw = bytes.get(..4).ok_or_else(|| Error::LengthMismatch)?;
    let mut prefix = [0u8; 4];
    prefix.copy_from_slice(raw);
    let count = u32::from_le_bytes(prefix);
    // Every NCB row represented by this module contributes at least one byte
    // after the shared count prefix.  Enforce that local structural bound
    // before callers reserve `count` elements; ambient decode limits are an
    // additional policy boundary, not a prerequisite for memory safety.
    if count as usize > bytes.len().saturating_sub(prefix.len()) {
        return Err(Error::LengthMismatch);
    }
    crate::core::enforce_decode_sequence_length(u64::from(count))?;
    Ok(count as usize)
}

/// Reads columns in wire order, keeping the row count and alignment origin
/// with the input. Returned slices borrow the block, never the cursor.
struct ColumnReader<'a> {
    bytes: &'a [u8],
    offset: usize,
    rows: usize,
}

impl<'a> ColumnReader<'a> {
    #[inline]
    fn block(bytes: &'a [u8]) -> Result<(Self, u8), Error> {
        let &descriptor = bytes.get(4).ok_or_else(|| Error::LengthMismatch)?;
        let reader = Self {
            bytes,
            offset: 5,
            rows: read_row_count_prefix(bytes)?,
        };
        Ok((reader, descriptor))
    }

    fn standalone(bytes: &'a [u8], rows: usize) -> Result<Self, Error> {
        core::enforce_decode_sequence_length(
            u64::try_from(rows).map_err(|_| Error::LengthMismatch)?,
        )?;
        check_cache_rows(rows, "rank cache rows limit")?;
        Ok(Self {
            bytes,
            offset: 0,
            rows,
        })
    }

    #[inline]
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| Error::LengthMismatch)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| Error::LengthMismatch)?;
        self.offset = end;
        Ok(bytes)
    }

    #[inline]
    fn array(&mut self, count: usize, width: usize) -> Result<&'a [u8], Error> {
        let len = count
            .checked_mul(width)
            .ok_or_else(|| Error::LengthMismatch)?;
        self.take(len)
    }

    #[inline]
    fn padding(&mut self, position: usize, alignment: usize) -> Result<(), Error> {
        let pad = position.next_multiple_of(alignment) - position;
        if pad != 0 && self.take(pad)?.iter().any(|&byte| byte != 0) {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }

    #[inline]
    fn align(&mut self, alignment: usize) -> Result<(), Error> {
        self.padding(self.offset, alignment)
    }

    #[inline]
    fn finish(self) -> Result<(), Error> {
        if self.offset == self.bytes.len() {
            Ok(())
        } else {
            Err(Error::LengthMismatch)
        }
    }

    #[inline]
    fn bitmap(&mut self) -> Result<&'a [u8], Error> {
        let bits = self.take(self.rows.div_ceil(8))?;
        let used = self.rows % 8;
        if used != 0 && bits[bits.len() - 1] >> used != 0 {
            return Err(Error::LengthMismatch);
        }
        Ok(bits)
    }

    #[inline]
    fn flags(mut self) -> Result<&'a [u8], Error> {
        let bits = self.bitmap()?;
        self.finish()?;
        Ok(bits)
    }

    fn presence(&mut self) -> Result<(&'a [u8], usize), Error> {
        let bits = self.bitmap()?;
        // This padding is relative to the bitmap, even after unaligned deltas.
        self.padding(bits.len(), 4)?;
        let present = bits.iter().map(|byte| byte.count_ones() as usize).sum();
        Ok((bits, present))
    }

    fn optional_values(&mut self) -> Result<(&'a [u8], &'a [u8]), Error> {
        let (presence, present) = self.presence()?;
        Ok((presence, self.array(present, 4)?))
    }

    // Adjacent offsets delimit a field. Once the table is monotone, bounding
    // its last entry bounds every field, including empty ones.
    fn offsets(&mut self, count: usize) -> Result<(&'a [u8], u32), Error> {
        let entries = count.checked_add(1).ok_or_else(|| Error::LengthMismatch)?;
        let offsets = self.array(entries, 4)?;
        let (words, _) = offsets.as_chunks::<4>();
        if words[0] != [0; 4] {
            return Err(Error::LengthMismatch);
        }
        let mut last = 0;
        for &word in &words[1..] {
            let next = u32::from_le_bytes(word);
            if next < last {
                return Err(Error::LengthMismatch);
            }
            last = next;
        }
        Ok((offsets, last))
    }

    #[inline]
    fn byte_column(&mut self) -> Result<(&'a [u8], &'a [u8]), Error> {
        self.align(4)?;
        let (offsets, len) = self.offsets(self.rows)?;
        Ok((offsets, self.take(len as usize)?))
    }

    fn name_data(&mut self, count: usize) -> Result<(&'a [u8], &'a [u8]), Error> {
        let (offsets, len) = self.offsets(count)?;
        core::enforce_decode_field_length(u64::from(len))?;
        Ok((offsets, self.take(len as usize)?))
    }

    fn names(
        &mut self,
        rows: usize,
        dictionary: Option<CheckCodes>,
    ) -> Result<NameColumn<'a>, Error> {
        self.align(4)?;
        let count = if dictionary.is_some() {
            let count = read_u32_at(self.take(4)?, 0);
            core::enforce_decode_sequence_length(u64::from(count))?;
            count as usize
        } else {
            rows
        };
        let (offsets, data) = self.name_data(count)?;
        let codes = if let Some(check) = dictionary {
            self.align(4)?;
            let codes = self.array(rows, 4)?.as_chunks::<4>().0;
            if matches!(check, CheckCodes::OnRead) {
                validate_dictionary_codes(codes, count)?;
            }
            Some(codes)
        } else {
            None
        };
        Ok(NameColumn {
            offsets,
            blob: validated_name_blob(offsets, data)?,
            codes,
        })
    }

    #[inline]
    fn ids(&mut self, delta: bool) -> Result<Words<'a, 8>, Error> {
        self.integers(self.rows, delta, u64::from_le_bytes, u64::to_le_bytes)
    }

    #[inline]
    fn values(&mut self, count: usize, delta: bool) -> Result<Words<'a, 4>, Error> {
        self.integers(count, delta, u32::from_le_bytes, u32::to_le_bytes)
    }

    #[inline]
    fn integers<T, const WIDTH: usize>(
        &mut self,
        count: usize,
        delta: bool,
        from_le_bytes: impl Fn([u8; WIDTH]) -> T,
        to_le_bytes: impl Fn(T) -> [u8; WIDTH],
    ) -> Result<Words<'a, WIDTH>, Error>
    where
        T: Copy + Into<u64> + TryFrom<u64>,
    {
        self.align(WIDTH)?;
        if !delta {
            let raw = self.array(count, WIDTH)?;
            return Ok(Cow::Borrowed(raw.as_chunks::<WIDTH>().0));
        }
        if count == 0 {
            return Ok(Cow::Owned(Vec::new()));
        }
        // Check for the base and at least one byte per difference before
        // reserving an indexed view's expanded storage.
        if self.bytes.len() - self.offset < WIDTH + (count - 1) {
            return Err(Error::LengthMismatch);
        }
        let mut values = core::try_decode_exact_vec(count)?;
        self.read_deltas(count, from_le_bytes, |_, value| {
            values.push(to_le_bytes(value))
        })?;
        Ok(Cow::Owned(values))
    }

    // The caller has aligned the column. Views fill an index, while owned
    // integer rows write directly to the result. Both use the same checked
    // recurrence, including for i64::MIN and decreasing unsigned values.
    #[inline]
    fn read_deltas<T, const WIDTH: usize>(
        &mut self,
        count: usize,
        from_le_bytes: impl Fn([u8; WIDTH]) -> T,
        mut emit: impl FnMut(usize, T),
    ) -> Result<(), Error>
    where
        T: Copy + Into<u64> + TryFrom<u64>,
    {
        if count == 0 {
            return Ok(());
        }
        let base = self.take(WIDTH)?.try_into().expect("fixed-width base");
        let mut value = from_le_bytes(base);
        emit(0, value);
        let advance = |previous: T, encoded| {
            let next = previous.into().checked_add_signed(zigzag_decode(encoded))?;
            T::try_from(next).ok()
        };
        let mut tail = &self.bytes[self.offset..];
        // is_ascii tests exactly the continuation bits. When they are all
        // clear each byte is a complete, shortest-form varint.
        if let Some((steps, rest)) = tail.split_at_checked(count - 1)
            && steps.is_ascii()
        {
            for (i, &byte) in steps.iter().enumerate() {
                value = advance(value, u64::from(byte)).ok_or(Error::LengthMismatch)?;
                emit(i + 1, value);
            }
            tail = rest;
        } else {
            for row in 1..count {
                let (encoded, used) = core::decode_varint_from_slice(tail)?;
                tail = &tail[used..];
                value = advance(value, encoded).ok_or(Error::LengthMismatch)?;
                emit(row, value);
            }
        }
        self.offset = self.bytes.len() - tail.len();
        Ok(())
    }
}

// Byte arrays have alignment one. Fixed columns therefore borrow even if the
// enclosing tag or frame shifts the start of the block by an odd byte.
type Words<'a, const WIDTH: usize> = Cow<'a, [[u8; WIDTH]]>;

fn native_ids<'a>(ids: &Words<'a, 8>) -> Option<&'a [u64]> {
    if cfg!(target_endian = "little")
        && let Cow::Borrowed(words) = ids
    {
        // SAFETY: All u64 bit patterns are valid. align_to ensures alignment,
        // and only a complete column borrowed from the input may escape.
        let ([], native, []) = (unsafe { words.as_flattened().align_to::<u64>() }) else {
            return None;
        };
        return Some(native);
    }
    None
}

/// Infallible scans require validated codes. Four-column string views only
/// expose fallible lookups and check the requested code at that point.
enum CheckCodes {
    OnRead,
    OnAccess,
}

fn validate_dictionary_codes(codes: &[[u8; 4]], entries: usize) -> Result<(), Error> {
    if codes
        .iter()
        .any(|&code| u32::from_le_bytes(code) as usize >= entries)
    {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}

#[inline]
fn bit_at(bits: &[u8], i: usize) -> bool {
    bits[i / 8] & (1 << (i % 8)) != 0
}

// A valid blob can still contain an offset inside a multibyte character.
// Validate every split before exposing a view or an infallible iterator.
fn validated_name_blob<'a>(offsets: &[u8], data: &'a [u8]) -> Result<&'a str, Error> {
    let blob = validated_str(data)?;
    for &word in offsets.as_chunks::<4>().0 {
        if !blob.is_char_boundary(u32::from_le_bytes(word) as usize) {
            return Err(Error::InvalidUtf8);
        }
    }
    Ok(blob)
}
/// Descriptor for `(u64, str, bool)` columns.
const DESC_U64_STR_BOOL: u8 = 0x13;
/// Descriptor for `(u64, dict(str), bool)` columns (dictionary-coded strings).
const DESC_U64_DICT_STR_BOOL: u8 = 0x93;
/// Descriptor for `(u64 delta+zigzag, str, bool)` columns.
const DESC_U64_DELTA_STR_BOOL: u8 = 0x53;

/// Descriptor for `(u64, Option<str>, bool)` columns.
const DESC_U64_OPTSTR_BOOL: u8 = 0x1B;
/// Descriptor for `(u64 delta+zigzag, Option<str>, bool)` columns.
const DESC_U64_DELTA_OPTSTR_BOOL: u8 = 0x5B;
/// Descriptor for `(u64, Option<u32>, bool)` columns.
const DESC_U64_OPTU32_BOOL: u8 = 0x1C;
/// Descriptor for `(u64 delta+zigzag, Option<u32>, bool)` columns.
const DESC_U64_DELTA_OPTU32_BOOL: u8 = 0x5C;

/// Variant tags in the enum payload.
pub(super) const TAG_NAME: u8 = 0;
pub(super) const TAG_CODE: u8 = 1;

/// Descriptor for `(u64, bytes, bool)` columns (offsets+blob; no dict).
const DESC_U64_BYTES_BOOL: u8 = 0x14;
/// Descriptor for `(u64 delta+zigzag, bytes, bool)` columns.
const DESC_U64_DELTA_BYTES_BOOL: u8 = 0x54;

// Each group of four lists fixed, delta IDs, delta values, then both deltas.
// A second group lists the same choices with dictionary names. These are
// table indices only. The wire bytes do not share a common delta bit mask.
struct DeltaDescriptors(&'static [u8]);

const U32_DESCRIPTORS: DeltaDescriptors = DeltaDescriptors(&[0x21, 0x23, 0x25, 0x27]);
const ENUM_DESCRIPTORS: DeltaDescriptors =
    DeltaDescriptors(&[0x61, 0x63, 0x65, 0x67, 0xE1, 0xE3, 0xE5, 0xE7]);
const STR_U32_DESCRIPTORS: DeltaDescriptors =
    DeltaDescriptors(&[0x33, 0x73, 0x37, 0x77, 0xB3, 0xF3, 0xB7, 0xF7]);
const BYTES_U32_DESCRIPTORS: DeltaDescriptors = DeltaDescriptors(&[0x34, 0x74, 0x38, 0x78]);

impl DeltaDescriptors {
    fn encode(&self, delta_ids: bool, delta_values: bool, dictionary: bool) -> u8 {
        self.0[usize::from(delta_ids) + 2 * usize::from(delta_values) + 4 * usize::from(dictionary)]
    }

    fn decode(&self, byte: u8) -> Option<(bool, bool, bool)> {
        let index = self.0.iter().position(|&candidate| byte == candidate)?;
        Some((index & 1 != 0, index & 2 != 0, index & 4 != 0))
    }
}

/// Policy overrides for combo encoders (`(u64, &str, u32, bool)` rows).
///
/// By default the encoder chooses the shorter eligible name representation and uses
/// size heuristics for integer deltas. Hosts may force individual choices.
#[derive(Clone, Copy, Debug, Default)]
pub struct ComboPolicy {
    /// Request a dictionary up to the entry cap (`Some(true)`), disable it
    /// (`Some(false)`) or select by encoded size (`None`).
    pub force_dictionary: Option<bool>,
    /// Force ID-delta encoding (`Some(true)`), disable (`Some(false)`) or defer (`None`).
    pub force_id_delta: Option<bool>,
    /// Force u32-delta encoding (`Some(true)`), disable (`Some(false)`) or defer (`None`).
    pub force_u32_delta: Option<bool>,
}

impl ComboPolicy {
    /// Create a new policy with the given dictionary override.
    #[must_use]
    pub fn with_dictionary(mut self, enabled: bool) -> Self {
        self.force_dictionary = Some(enabled);
        self
    }

    /// Create a new policy with the given ID-delta override.
    #[must_use]
    pub fn with_id_delta(mut self, enabled: bool) -> Self {
        self.force_id_delta = Some(enabled);
        self
    }

    /// Create a new policy with the given u32-delta override.
    #[must_use]
    pub fn with_u32_delta(mut self, enabled: bool) -> Self {
        self.force_u32_delta = Some(enabled);
        self
    }
}

/// Encode a Norito Column Block for rows shaped as `(u64, &str, bool)`.
///
/// Chooses the shortest eligible offsets, delta-ID or dictionary layout.
/// Equal-size name representations use offsets.
///
/// # Panics
/// Panics if no eligible layout can represent the row count and name offsets.
pub fn encode_ncb_u64_str_bool(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    plan_str(rows, plain_blob_bytes(rows.iter().map(|row| row.1)))
        .expect("NCB row count or name offsets exceed the wire or address limit")
        .encode(None)
}

fn plan_str(
    rows: &[(u64, &str, bool)],
    plain_len: Option<u32>,
) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let n = rows.len();
    u32::try_from(n).ok()?;
    let h = crate::core::heuristics::get();
    let ids = field_ids(rows, h);
    if h.combo_enable_name_dict {
        // A dictionary requires fixed IDs. Charge it the aligned ID savings
        // it gives up, then compare the remaining name budget in whole words.
        let id_savings = 8 * n as u64 - ids.len.next_multiple_of(4);
        let budget =
            plain_len.map(|len| u64::from(len).saturating_sub(id_savings).div_ceil(4) as usize);
        if let Some(dict) =
            build_name_dictionary(rows.iter().map(|row| row.1), rows.len(), 0, budget)
        {
            return str_block(
                rows,
                IntegerColumn::ids(rows, Some(false)),
                EncodedStrNames::Dictionary(dict),
            );
        }
    }
    str_block(rows, ids, EncodedStrNames::Offsets(plain_len?))
}

/// UTF-8 strings share the same validated offset table in both layouts.
/// Dictionary rows have one extra step to find the entry in that table.
struct NameColumn<'a> {
    offsets: &'a [u8],
    blob: &'a str,
    codes: Option<&'a [[u8; 4]]>,
}

impl<'a> NameColumn<'a> {
    // The input blob was charged when reading the view. An owned result
    // copies each occurrence, including repeated dictionary entries. Admit
    // that expansion before allocating any rows, even for a prebuilt view.
    fn reserve_owned_bytes(&self, check: CheckCodes) -> Result<(), Error> {
        let entries = self.offsets.len() / 4 - 1;
        if !core::decode_limits_active() {
            // A four-column view defers validation to the requested row.
            // Ownership requests every row. Reject a late invalid code
            // before copying any repeated name, even without a budget.
            if let (CheckCodes::OnAccess, Some(codes)) = (check, self.codes) {
                validate_dictionary_codes(codes, entries)?;
            }
            return Ok(());
        }
        let bytes = match self.codes {
            None => self.blob.len(),
            Some(codes) => codes.iter().try_fold(0usize, |sum, &code| {
                let entry = u32::from_le_bytes(code) as usize;
                if entry >= entries {
                    return Err(Error::LengthMismatch);
                }
                // Offsets and UTF-8 boundaries were checked on input.
                sum.checked_add(field_range(self.offsets, entry).len())
                    .ok_or_else(|| Error::LengthMismatch)
            })?,
        };
        core::reserve_decode_allocation(bytes)
    }

    fn entry(&self, row: usize) -> usize {
        self.codes
            .map_or(row, |codes| u32::from_le_bytes(codes[row]) as usize)
    }

    // Four-column views defer dictionary code checks until lookup. Check
    // both the requested row and its entry before indexing either slice.
    fn get(&self, row: usize) -> Result<&'a str, Error> {
        if self.codes.is_some_and(|codes| row >= codes.len()) {
            return Err(Error::LengthMismatch);
        }
        let entry = self.entry(row);
        if entry >= self.offsets.len() / 4 - 1 {
            return Err(Error::LengthMismatch);
        }
        Ok(&self.blob[field_range(self.offsets, entry)])
    }

    // Scans only use in-bounds rows from views with prevalidated codes.
    fn name(&self, row: usize) -> &'a str {
        &self.blob[field_range(self.offsets, self.entry(row))]
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = &'a str> + ExactSizeIterator {
        let count = match self.codes {
            Some(codes) => codes.len(),
            None => self.offsets.len() / 4 - 1,
        };
        (0..count).map(|row| self.name(row))
    }
}

// All NCB layouts decode exactly one ID per row, including delta-coded IDs.
macro_rules! ncb_view_accessors {
    () => {
        /// Number of rows.
        pub fn len(&self) -> usize {
            self.ids.len()
        }

        /// True if there are no rows.
        pub fn is_empty(&self) -> bool {
            self.ids.is_empty()
        }

        /// Row identifier.
        pub fn id(&self, i: usize) -> u64 {
            u64::from_le_bytes(self.ids[i])
        }

        /// Row flag.
        pub fn flag(&self, i: usize) -> bool {
            bit_at(self.bits, i)
        }
    };
}

/// Borrowed view over an NCB `(u64, str, bool)` block.
pub struct NcbU64StrBoolView<'a> {
    ids: Words<'a, 8>,
    names: NameColumn<'a>,
    bits: &'a [u8],
}

impl<'a> NcbU64StrBoolView<'a> {
    ncb_view_accessors!();

    /// Borrow a name from the shared blob. Out-of-range rows return `Error::LengthMismatch`.
    pub fn name(&self, i: usize) -> Result<&'a str, Error> {
        self.names.get(i)
    }
    /// Return IDs when the encoded column can be borrowed directly as native integers.
    pub fn ids_slice(&self) -> Option<&'a [u64]> {
        native_ids(&self.ids)
    }
}

/// Parse a byte slice into an NCB `(u64, str, bool)` view.
pub fn view_ncb_u64_str_bool(bytes: &[u8]) -> Result<NcbU64StrBoolView<'_>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    let ids = reader.ids(desc == DESC_U64_DELTA_STR_BOOL)?;
    let dictionary = match desc {
        DESC_U64_STR_BOOL | DESC_U64_DELTA_STR_BOOL => None,
        DESC_U64_DICT_STR_BOOL => Some(CheckCodes::OnRead),
        _ => return Err(Error::Message("invalid NCB descriptor".into())),
    };
    let names = reader.names(reader.rows, dictionary)?;
    let bits = reader.flags()?;

    Ok(NcbU64StrBoolView { ids, names, bits })
}

/// Copy rows from the view under the current decode allocation limits.
pub fn materialize_ncb(view: NcbU64StrBoolView<'_>) -> Result<Vec<(u64, String, bool)>, Error> {
    view.names.reserve_owned_bytes(CheckCodes::OnRead)?;
    materialize_rows(view.len(), |i| {
        let name = core::try_copy_string_for_decode(view.names.name(i))?;
        Ok((view.id(i), name, view.flag(i)))
    })
}

/// Simple heuristic to pick columnar layout over AoS based on row count.
pub fn should_use_columnar(n: usize) -> bool {
    n > small_smart_n()
}

/// Tag used to mark AoS encoding inside adaptive payloads.
pub const ADAPTIVE_TAG_AOS: u8 = 0u8;
/// Tag used to mark Columnar (NCB) encoding inside adaptive payloads.
pub const ADAPTIVE_TAG_NCB: u8 = 1u8;

/// Tag used to mark AoS encoding for the enum-shaped adaptive payloads.
pub const ADAPTIVE_ENUM_TAG_AOS: u8 = 0u8;
/// Tag used to mark Columnar (NCB) encoding for the enum-shaped adaptive payloads.
pub const ADAPTIVE_ENUM_TAG_NCB: u8 = 1u8;

// Simple helper to log two-pass decisions when requested.
#[cfg(feature = "adaptive-telemetry-log")]
#[inline]
fn log_two_pass(kind: &str, tag: u8, aos_len: usize, ncb_len: usize, aos_ns: u64, ncb_ns: u64) {
    let choice = if tag == ADAPTIVE_TAG_NCB || tag == ADAPTIVE_ENUM_TAG_NCB {
        "NCB"
    } else {
        "AOS"
    };
    if crate::debug_trace_enabled() {
        eprintln!(
            "norito.adapt(kind={}): choice={} aos_len={} ncb_len={} aos_ns={} ncb_ns={}",
            kind, choice, aos_len, ncb_len, aos_ns, ncb_ns
        );
    }
}

/// A sized NCB body. The writer borrows its rows until the layout is chosen.
struct NcbBlock<W> {
    len: usize,
    write: W,
}

impl<W: FnOnce(&mut ByteSink)> NcbBlock<W> {
    // AoS repeats every name. If those bytes alone exceed u32, a dictionary
    // block that fits u32 is already smaller.
    fn needs_probe(&self, plain_overflow: bool) -> bool {
        !plain_overflow || u32::try_from(self.len).is_err()
    }

    fn encode(self, tag: Option<u8>) -> Vec<u8> {
        let mut sink = ByteSink::with_layout_tag(self.len, tag);
        (self.write)(&mut sink);
        let bytes = sink.into_inner();
        debug_assert_eq!(bytes.len(), self.len + usize::from(tag.is_some()));
        bytes
    }
}

fn compare_layouts(
    _kind: &str,
    start: Timer,
    ncb: NcbBlock<impl FnOnce(&mut ByteSink)>,
    rows: &[impl aos::Row],
) -> Vec<u8> {
    let mut _ncb_ns = start.elapsed_ns();
    let timer = Timer::start();
    let flags = core::effective_layout_flags();
    let aos_len = aos::body_len(rows, flags);
    let ncb_len = ncb.len;
    let tag = if ncb_len < aos_len {
        ADAPTIVE_TAG_NCB
    } else {
        ADAPTIVE_TAG_AOS
    };
    let (_aos_ns, payload) = if tag == ADAPTIVE_TAG_NCB {
        // The probe's count prefix affects the enclosing header even
        // when we skip writing the AoS body.
        if core::compact_len_enabled_for_flags(flags) {
            core::note_compact_len_emitted();
        }
        let aos_ns = timer.elapsed_ns();
        let timer = Timer::start();
        let bytes = ncb.encode(Some(tag));
        _ncb_ns = _ncb_ns.saturating_add(timer.elapsed_ns());
        (aos_ns, bytes)
    } else {
        let aos = aos::write_rows(rows, flags, aos_len, Some(tag));
        (timer.elapsed_ns(), aos)
    };
    telemetry::record_probe(tag, aos_len, ncb_len);
    #[cfg(feature = "adaptive-telemetry")]
    telemetry::record_probe_times(_aos_ns, _ncb_ns);
    #[cfg(feature = "adaptive-telemetry-log")]
    log_two_pass(_kind, tag, aos_len, ncb_len, _aos_ns, _ncb_ns);
    payload
}

fn select_adaptive(
    kind: &str,
    timer: Option<Timer>,
    ncb: Option<NcbBlock<impl FnOnce(&mut ByteSink)>>,
    plain_overflow: bool,
    rows: &[impl aos::Row],
) -> Vec<u8> {
    let Some(ncb) = ncb else {
        return finish_aos(rows);
    };
    if let Some(start) = timer
        && ncb.needs_probe(plain_overflow)
    {
        return compare_layouts(kind, start, ncb, rows);
    }
    finish_ncb(ncb)
}

fn finish_aos(rows: &[impl aos::Row]) -> Vec<u8> {
    let payload = aos::encode_rows(rows, Some(ADAPTIVE_TAG_AOS));
    telemetry::record_selection(ADAPTIVE_TAG_AOS);
    payload
}

fn finish_ncb(payload: NcbBlock<impl FnOnce(&mut ByteSink)>) -> Vec<u8> {
    telemetry::record_selection(ADAPTIVE_TAG_NCB);
    payload.encode(Some(ADAPTIVE_TAG_NCB))
}

fn decode_adaptive<Row>(
    bytes: &[u8],
    context: &'static str,
    decode_aos: impl FnOnce(&[u8]) -> Result<Vec<Row>, Error>,
    decode_ncb: impl FnOnce(&[u8]) -> Result<Vec<Row>, Error>,
) -> Result<Vec<Row>, Error> {
    let (&tag, body) = bytes.split_first().ok_or(Error::LengthMismatch)?;
    match tag {
        ADAPTIVE_TAG_AOS => decode_aos(body),
        ADAPTIVE_TAG_NCB => decode_ncb(body),
        _ => Err(Error::invalid_tag(context, tag)),
    }
}

// Keep the exact reservation even when converting a name can fail.
fn materialize_rows<Row>(
    count: usize,
    mut read: impl FnMut(usize) -> Result<Row, Error>,
) -> Result<Vec<Row>, Error> {
    let mut rows = core::try_decode_exact_vec(count)?;
    for i in 0..count {
        rows.push(read(i)?);
    }
    Ok(rows)
}

/// Encode rows using an adaptive payload that embeds a 1-byte tag followed by
/// the chosen layout bytes. Tag values are internal and may change; callers
/// should treat this as an opaque Norito payload.
pub fn encode_rows_u64_str_bool_adaptive(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    let plain_len = plain_blob_bytes(rows.iter().map(|row| row.1));
    select_adaptive(
        "u64_str_bool",
        timer,
        plan_str(rows, plain_len),
        plain_len.is_none(),
        rows,
    )
}

/// Decode an adaptive payload produced by
/// `encode_rows_u64_str_bool_adaptive(rows)` back into owned rows.
pub fn decode_rows_u64_str_bool_adaptive(bytes: &[u8]) -> Result<Vec<(u64, String, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,str,bool rows",
        aos::decode_rows_u64_str_bool,
        |body| materialize_ncb(view_ncb_u64_str_bool(body)?),
    )
}

/// Encode `(u64, Option<&str>, bool)` rows into an NCB payload (auto delta).
///
/// # Panics
/// Panics if the row count, string offsets or body exceed the wire or address limit.
pub fn encode_ncb_u64_optstr_bool(rows: &[(u64, Option<&str>, bool)]) -> Vec<u8> {
    plan_optional_rows(rows)
        .expect("NCB row count, string offsets or body exceed the wire or address limit")
        .encode(None)
}

// Validate the columns once for both access patterns. Only indexed views
// need a rank cache. In row order each set bit consumes one dense value.
struct OptionalRows<'a, T> {
    ids: Words<'a, 8>,
    presence: &'a [u8],
    values: T,
    bits: &'a [u8],
}

impl<T> OptionalRows<'_, T> {
    fn materialize<U>(
        &self,
        read: impl Fn(usize) -> Result<U, Error>,
    ) -> Result<Vec<(u64, Option<U>, bool)>, Error> {
        let mut dense = 0;
        materialize_rows(self.ids.len(), |i| {
            let value = if bit_at(self.presence, i) {
                let value = read(dense)?;
                dense += 1;
                Some(value)
            } else {
                None
            };
            Ok((u64::from_le_bytes(self.ids[i]), value, bit_at(self.bits, i)))
        })
    }
}

pub struct NcbU64OptStrBoolView<'a> {
    ids: Words<'a, 8>,
    opt: OptStrColView<'a>,
    bits: &'a [u8],
}

impl<'a> NcbU64OptStrBoolView<'a> {
    ncb_view_accessors!();

    #[inline]
    pub fn name(&self, i: usize) -> Result<Option<&'a str>, Error> {
        self.opt.get(i)
    }
}

fn read_optstr_rows(bytes: &[u8]) -> Result<OptionalRows<'_, NameColumn<'_>>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    if desc != DESC_U64_OPTSTR_BOOL && desc != DESC_U64_DELTA_OPTSTR_BOOL {
        return Err(Error::Message("invalid NCB optstr descriptor".into()));
    }
    check_cache_rows(reader.rows, "rank cache rows limit")?;
    let ids = reader.ids(desc == DESC_U64_DELTA_OPTSTR_BOOL)?;
    let (presence, present) = reader.presence()?;
    let (offsets, len) = reader.offsets(present)?;
    // An embedded column must fit in the block before its field is charged.
    let blob = reader.take(len as usize)?;
    core::enforce_decode_field_length(u64::from(len))?;
    let values = NameColumn {
        offsets,
        blob: validated_name_blob(offsets, blob)?,
        codes: None,
    };
    let bits = reader.flags()?;
    Ok(OptionalRows {
        ids,
        presence,
        values,
        bits,
    })
}

pub fn view_ncb_u64_optstr_bool(bytes: &[u8]) -> Result<NcbU64OptStrBoolView<'_>, Error> {
    let OptionalRows {
        ids,
        presence,
        values,
        bits,
    } = read_optstr_rows(bytes)?;
    let opt = OptStrColView {
        rank: Rank256Cache::build(presence, ids.len())?,
        offs_bytes: values.offsets,
        blob: values.blob,
    };
    Ok(NcbU64OptStrBoolView { ids, opt, bits })
}

/// Encode `(u64, Option<u32>, bool)` rows into an NCB payload (auto delta).
///
/// # Panics
/// Panics if the row count or body exceed the wire or address limit.
pub fn encode_ncb_u64_optu32_bool(rows: &[(u64, Option<u32>, bool)]) -> Vec<u8> {
    plan_optional_rows(rows)
        .expect("NCB row count or body exceed the wire or address limit")
        .encode(None)
}

pub struct NcbU64OptU32BoolView<'a> {
    ids: Words<'a, 8>,
    opt: OptU32ColView<'a>,
    bits: &'a [u8],
}

impl<'a> NcbU64OptU32BoolView<'a> {
    ncb_view_accessors!();

    #[inline]
    pub fn val(&self, i: usize) -> Option<u32> {
        self.opt.get(i)
    }
}

fn read_optu32_rows(bytes: &[u8]) -> Result<OptionalRows<'_, &[u8]>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    if desc != DESC_U64_OPTU32_BOOL && desc != DESC_U64_DELTA_OPTU32_BOOL {
        return Err(Error::Message("invalid NCB optu32 descriptor".into()));
    }
    check_cache_rows(reader.rows, "rank cache rows limit")?;
    let ids = reader.ids(desc == DESC_U64_DELTA_OPTU32_BOOL)?;
    let (presence, values) = reader.optional_values()?;
    let bits = reader.flags()?;
    Ok(OptionalRows {
        ids,
        presence,
        values,
        bits,
    })
}

pub fn view_ncb_u64_optu32_bool(bytes: &[u8]) -> Result<NcbU64OptU32BoolView<'_>, Error> {
    let OptionalRows {
        ids,
        presence,
        values,
        bits,
    } = read_optu32_rows(bytes)?;
    let opt = OptU32ColView {
        rank: Rank256Cache::build(presence, ids.len())?,
        vals_bytes: values,
    };
    Ok(NcbU64OptU32BoolView { ids, opt, bits })
}

/// Adaptive AoS/NCB for `(u64, Option<&str>, bool)`
pub fn encode_rows_u64_optstr_bool_adaptive(rows: &[(u64, Option<&str>, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    select_adaptive(
        "u64_optstr_bool",
        timer,
        plan_optional_rows(rows),
        false,
        rows,
    )
}

pub fn decode_rows_u64_optstr_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, Option<String>, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,optstr,bool rows",
        aos::decode_rows_u64_optstr_bool,
        |body| {
            let rows = read_optstr_rows(body)?;
            core::reserve_decode_allocation(rows.values.blob.len())?;
            rows.materialize(|k| core::try_copy_string_for_decode(rows.values.name(k)))
        },
    )
}

/// Adaptive AoS/NCB for `(u64, Option<u32>, bool)`
pub fn encode_rows_u64_optu32_bool_adaptive(rows: &[(u64, Option<u32>, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    select_adaptive(
        "u64_optu32_bool",
        timer,
        plan_optional_rows(rows),
        false,
        rows,
    )
}

pub fn decode_rows_u64_optu32_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, Option<u32>, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,optu32,bool rows",
        aos::decode_rows_u64_optu32_bool,
        |body| {
            let rows = read_optu32_rows(body)?;
            rows.materialize(|k| Ok(read_u32_at(rows.values, k)))
        },
    )
}

// ===== (u64, bytes, bool) =====

pub struct NcbU64BytesBoolView<'a> {
    ids: Words<'a, 8>,
    offs_bytes: &'a [u8],
    blob: &'a [u8],
    bits: &'a [u8],
}

impl<'a> NcbU64BytesBoolView<'a> {
    ncb_view_accessors!();

    pub fn data(&self, i: usize) -> &'a [u8] {
        &self.blob[field_range(self.offs_bytes, i)]
    }
}

/// Encode three-column byte rows with plain or delta-coded IDs.
///
/// # Panics
/// Panics if the row count, blob offsets or body exceed the wire or address limit.
pub fn encode_ncb_u64_bytes_bool(rows: &[(u64, &[u8], bool)]) -> Vec<u8> {
    plan_bytes(rows)
        .expect("NCB row count, byte offsets or body length exceed the wire or address limit")
        .encode(None)
}

fn plan_bytes(rows: &[(u64, &[u8], bool)]) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let count = u32::try_from(rows.len()).ok()?;
    let blob_len = plain_blob_bytes(rows.iter().map(|row| row.1))?;
    let h = crate::core::heuristics::get();
    let ids = field_ids(rows, h);
    let data = 4 * (u64::from(count) + 1) + u64::from(blob_len);
    let capacity = block_len(count, ids.len.next_multiple_of(4) + data)?;
    let desc = if ids.delta {
        DESC_U64_DELTA_BYTES_BOOL
    } else {
        DESC_U64_BYTES_BOOL
    };
    Some(plan_block(rows, desc, ids.delta, capacity, |sink| {
        sink.align_to(4);
        write_offset_blobs(sink, rows.iter().map(|row| row.1));
    }))
}

pub fn view_ncb_u64_bytes_bool(bytes: &[u8]) -> Result<NcbU64BytesBoolView<'_>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    if desc != DESC_U64_BYTES_BOOL && desc != DESC_U64_DELTA_BYTES_BOOL {
        return Err(Error::Message("invalid NCB bytes descriptor".into()));
    }
    let ids = reader.ids(desc == DESC_U64_DELTA_BYTES_BOOL)?;
    let (offs_bytes, blob) = reader.byte_column()?;
    let bits = reader.flags()?;
    Ok(NcbU64BytesBoolView {
        ids,
        offs_bytes,
        blob,
        bits,
    })
}

pub fn encode_rows_u64_bytes_bool_adaptive(rows: &[(u64, &[u8], bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    select_adaptive("u64_bytes_bool", timer, plan_bytes(rows), false, rows)
}

pub fn decode_rows_u64_bytes_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, Vec<u8>, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,bytes,bool rows",
        aos::decode_rows_u64_bytes_bool,
        |body| {
            let view = view_ncb_u64_bytes_bool(body)?;
            core::enforce_decode_field_length(view.blob.len() as u64)?;
            materialize_rows(view.len(), |i| {
                Ok((
                    view.id(i),
                    core::try_copy_bytes_for_decode(view.data(i))?,
                    view.flag(i),
                ))
            })
        },
    )
}

// ===== (u64, u32, bool) =====

pub struct NcbU64U32BoolView<'a> {
    ids: Words<'a, 8>,
    vals: Words<'a, 4>,
    bits: &'a [u8],
}
impl<'a> NcbU64U32BoolView<'a> {
    ncb_view_accessors!();

    pub fn val(&self, i: usize) -> u32 {
        u32::from_le_bytes(self.vals[i])
    }
}

pub fn encode_ncb_u64_u32_bool(
    rows: &[(u64, u32, bool)],
    use_id_delta: bool,
    use_u32_delta: bool,
) -> Vec<u8> {
    plan_integer_rows(rows, Some(use_id_delta), Some(use_u32_delta))
        .expect("NCB row count or body exceeds the wire or address limit")
        .encode(None)
}

fn plan_integer_rows(
    rows: &[(u64, u32, bool)],
    force_ids: Option<bool>,
    force_values: Option<bool>,
) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let count = u32::try_from(rows.len()).ok()?;
    let ids = IntegerColumn::ids(rows, force_ids);
    let values = IntegerColumn::values(rows.iter().map(|row| row.1), rows.len(), force_values);
    let desc = U32_DESCRIPTORS.encode(ids.delta, values.delta, false);
    let capacity = block_len(count, ids.len.next_multiple_of(4) + values.len)?;
    Some(plan_block(rows, desc, ids.delta, capacity, move |sink| {
        write_u32_values(sink, rows.iter().map(|row| row.1), values.delta);
    }))
}

// Integer blocks have exactly two columns and a trailing flag bitmap. Bound
// both columns together before allocating either an index or owned rows.
fn integer_block(bytes: &[u8]) -> Result<(ColumnReader<'_>, bool, bool, &[u8]), Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    let (id_delta, value_delta, _) = U32_DESCRIPTORS
        .decode(desc)
        .ok_or_else(|| Error::Message("invalid NCB u64-u32 descriptor".into()))?;
    reader.align(8)?;
    let count = reader.rows as u64;
    let minimum = |width: u64, delta| {
        if delta && count != 0 {
            width + count - 1
        } else {
            width * count
        }
    };
    let columns = minimum(8, id_delta).next_multiple_of(4) + minimum(4, value_delta);
    let required = columns + count.div_ceil(8);
    let available = (bytes.len() - reader.offset) as u64;
    if available < required || (!id_delta && !value_delta && available != required) {
        return Err(Error::LengthMismatch);
    }
    // Exclude the bitmap from the varint reader. A truncated final delta
    // cannot borrow a terminator from the first byte of flags.
    let end = bytes.len() - reader.rows.div_ceil(8);
    let flags = ColumnReader {
        offset: end,
        ..reader
    }
    .flags()?;
    reader.bytes = &bytes[..end];
    Ok((reader, id_delta, value_delta, flags))
}

pub fn view_ncb_u64_u32_bool(bytes: &[u8]) -> Result<NcbU64U32BoolView<'_>, Error> {
    let (mut reader, id_delta, value_delta, bits) = integer_block(bytes)?;
    let ids = reader.ids(id_delta)?;
    let vals = reader.values(reader.rows, value_delta)?;
    reader.finish()?;
    Ok(NcbU64U32BoolView { ids, vals, bits })
}

/// Encode integer rows, using AoS when the row count exceeds the NCB `u32` limit.
pub fn encode_rows_u64_u32_bool_adaptive(rows: &[(u64, u32, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    select_adaptive(
        "u64_u32_bool",
        timer,
        plan_integer_rows(rows, None, None),
        false,
        rows,
    )
}

pub fn decode_rows_u64_u32_bool_adaptive(bytes: &[u8]) -> Result<Vec<(u64, u32, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,u32,bool rows",
        aos::decode_rows_u64_u32_bool,
        decode_integer_block,
    )
}

fn decode_integer_block(bytes: &[u8]) -> Result<Vec<(u64, u32, bool)>, Error> {
    let (mut reader, id_delta, value_delta, flags) = integer_block(bytes)?;
    let n = reader.rows;
    let mut rows = core::try_decode_exact_vec(n)?;
    if id_delta {
        reader.read_deltas(n, u64::from_le_bytes, |i, id| {
            rows.push((id, 0, bit_at(flags, i)));
        })?;
        if value_delta {
            reader.align(4)?;
            reader.read_deltas(n, u32::from_le_bytes, |i, value| rows[i].1 = value)?;
        } else {
            let values = reader.values(n, false)?;
            for (row, &value) in rows.iter_mut().zip(values.iter()) {
                row.1 = u32::from_le_bytes(value);
            }
        }
    } else {
        let ids = reader.ids(false)?;
        let mut push = |i: usize, value| {
            rows.push((u64::from_le_bytes(ids[i]), value, bit_at(flags, i)));
        };
        if value_delta {
            reader.read_deltas(n, u32::from_le_bytes, push)?;
        } else {
            let values = reader.values(n, false)?;
            for (i, &value) in values.iter().enumerate() {
                push(i, u32::from_le_bytes(value));
            }
        }
    }
    reader.finish()?;
    Ok(rows)
}

// The two four-column layouts have the same ID and number columns.
fn combo_integers<T: AsRef<[u8]> + ?Sized>(
    rows: &[(u64, &T, u32, bool)],
    h: core::heuristics::Heuristics,
    allow_value_delta: bool,
    policy: ComboPolicy,
) -> (IntegerColumn, IntegerColumn) {
    let allow = rows.len() > h.combo_no_delta_small_n_if_empty
        || rows.iter().all(|row| !row.1.as_ref().is_empty());
    let allow_ids = allow && h.combo_enable_id_delta && rows.len() >= h.combo_id_delta_min_rows;
    let allow_values = allow && allow_value_delta && rows.len() >= h.combo_u32_delta_min_rows;
    let ids = IntegerColumn::ids(
        rows,
        policy.force_id_delta.or((!allow_ids).then_some(false)),
    );
    let values = IntegerColumn::values(
        rows.iter().map(|row| row.2),
        rows.len(),
        policy.force_u32_delta.or((!allow_values).then_some(false)),
    );
    (ids, values)
}

struct NameDictionary<'a> {
    names: Vec<&'a str>,
    blob_len: u32,
    /// The dictionary code for every row, already in little-endian wire order.
    codes: Vec<u8>,
}

fn combo_plain_blob_len(rows: &[(u64, &str, u32, bool)]) -> Option<u32> {
    plain_blob_bytes(rows.iter().map(|row| row.1))
}

fn plain_blob_bytes(mut fields: impl Iterator<Item = impl AsRef<[u8]>>) -> Option<u32> {
    fields.try_fold(0u32, |len, field| {
        len.checked_add(u32::try_from(field.as_ref().len()).ok()?)
    })
}

impl<'a> NameDictionary<'a> {
    fn insert_name(
        &mut self,
        name: &'a str,
        max_entries: usize,
        plain_blob_words: Option<usize>,
    ) -> Option<u32> {
        if max_entries != 0 && self.names.len() == max_entries {
            return None;
        }
        let id = self.names.len() as u32;
        self.names.push(name);
        self.blob_len = self.blob_len.checked_add(u32::try_from(name.len()).ok()?)?;
        // After cancelling the common n+1 words, the dictionary pays one count,
        // one offset per distinct name and its padded blob. This lower bound
        // can only grow as new names arrive.
        if plain_blob_words
            .is_some_and(|words| 1 + self.names.len() + self.blob_len.div_ceil(4) as usize >= words)
        {
            return None;
        }
        Some(id)
    }
}

fn build_dict_str_u32<'a>(
    rows: &[(u64, &'a str, u32, bool)],
    plain_blob_len: Option<u32>,
    policy: Option<bool>,
) -> Option<NameDictionary<'a>> {
    let h = crate::core::heuristics::get();
    if rows.is_empty() || !policy.unwrap_or(h.combo_enable_name_dict) {
        return None;
    }
    let plain_words = plain_blob_len
        .filter(|_| policy.is_none())
        .map(|len| len.div_ceil(4) as usize);
    build_name_dictionary(
        rows.iter().map(|row| row.1),
        rows.len(),
        h.combo_dict_max_entries,
        plain_words,
    )
}

fn build_name_dictionary<'a>(
    names: impl Iterator<Item = &'a str>,
    count: usize,
    max_entries: usize,
    plain_blob_words: Option<usize>,
) -> Option<NameDictionary<'a>> {
    use std::collections::{HashMap, hash_map::Entry};
    // A single name cannot shrink. Even one distinct nonempty name
    // needs three extra words (count, offset, data) before it can save space.
    if plain_blob_words.is_some_and(|words| count < 2 || words <= 3) {
        return None;
    }
    let initial_capacity = count.min(1024);
    let mut dict = NameDictionary {
        names: Vec::new(),
        blob_len: 0,
        codes: Vec::with_capacity(4 * initial_capacity),
    };
    // Scan at most four short labels without allocating a hash table. On the
    // first longer label or fifth distinct one, promote the existing entries
    // and continue at that row, preserving first-occurrence code order.
    let mut remaining = names.peekable();
    while let Some(&name) = remaining.peek() {
        if name.len() > 8 {
            break;
        }
        let last = name.as_bytes().last();
        let id = match dict
            .names
            .iter()
            .position(|known| known.as_bytes().last() == last && *known == name)
        {
            Some(id) => id as u32,
            None if dict.names.len() == 4 => break,
            None => dict.insert_name(name, max_entries, plain_blob_words)?,
        };
        dict.codes.extend_from_slice(&id.to_le_bytes());
        remaining.next();
    }
    if remaining.peek().is_some() {
        let mut ids = HashMap::with_capacity(initial_capacity);
        ids.extend(
            dict.names
                .iter()
                .enumerate()
                .map(|(id, &name)| (name, id as u32)),
        );
        while let Some(name) = remaining.next() {
            let id = match ids.entry(name) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    *entry.insert(dict.insert_name(name, max_entries, plain_blob_words)?)
                }
            };
            let code = id.to_le_bytes();
            dict.codes.extend_from_slice(&code);
            // Borrowed rows can repeat the very same long slice thousands of
            // times. Pointer equality includes the slice length. Distinct
            // slices still use the content lookup, including equal strings.
            while remaining
                .next_if(|&next| std::ptr::eq(name, next))
                .is_some()
            {
                dict.codes.extend_from_slice(&code);
            }
        }
    }
    Some(dict)
}

enum EncodedStrNames<'a> {
    Offsets(u32),
    Dictionary(NameDictionary<'a>),
}

impl<'a> EncodedStrNames<'a> {
    fn select(dictionary: Option<NameDictionary<'a>>, plain_len: Option<u32>) -> Option<Self> {
        dictionary
            .map(Self::Dictionary)
            .or_else(|| plain_len.map(Self::Offsets))
    }

    fn byte_len(&self, count: usize) -> u64 {
        match self {
            Self::Offsets(len) => 4 * (count as u64 + 1) + u64::from(*len),
            Self::Dictionary(dict) => {
                4 * (dict.names.len() as u64 + 2)
                    + u64::from(dict.blob_len).next_multiple_of(4)
                    + dict.codes.len() as u64
            }
        }
    }

    fn write_to(self, sink: &mut ByteSink, names: impl Iterator<Item = &'a str> + Clone) {
        sink.align_to(4);
        match self {
            Self::Offsets(_) => write_offset_blobs(sink, names.map(str::as_bytes)),
            Self::Dictionary(dict) => {
                sink.write_u32_le(dict.names.len() as u32);
                write_offset_blobs(sink, dict.names.iter().map(|name| name.as_bytes()));
                sink.align_to(4);
                sink.write_bytes(&dict.codes);
            }
        }
    }
}

fn write_offset_blobs<'a>(sink: &mut ByteSink, fields: impl Iterator<Item = &'a [u8]> + Clone) {
    let mut offset = 0u32;
    sink.write_u32_le(offset);
    for field in fields.clone() {
        // Layout selection has already checked the combined blob fits a u32 offset.
        offset += field.len() as u32;
        sink.write_u32_le(offset);
    }
    for field in fields {
        sink.write_bytes(field);
    }
}

/// Encode `(u64, str, u32, bool)` rows using automatic column selection.
///
/// # Panics
/// Panics when the row count or the name offsets of every eligible representation
/// exceed the NCB `u32` wire limit.
pub fn encode_ncb_u64_str_u32_bool(rows: &[(u64, &str, u32, bool)]) -> Vec<u8> {
    encode_ncb_u64_str_u32_bool_with_policy(rows, ComboPolicy::default())
}

/// Encode `(u64, &str, u32, bool)` rows with an explicit policy override.
///
/// # Panics
/// Panics when the row count or the name offsets of every representation allowed
/// by the policy exceed the NCB `u32` wire limit.
pub fn encode_ncb_u64_str_u32_bool_with_policy(
    rows: &[(u64, &str, u32, bool)],
    policy: ComboPolicy,
) -> Vec<u8> {
    plan_str_u32(rows, policy, combo_plain_blob_len(rows))
        .expect("NCB row count or name offsets exceed u32")
        .encode(None)
}

fn plan_str_u32(
    rows: &[(u64, &str, u32, bool)],
    policy: ComboPolicy,
    plain_blob_len: Option<u32>,
) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let count = u32::try_from(rows.len()).ok()?;
    let dictionary = build_dict_str_u32(rows, plain_blob_len, policy.force_dictionary);
    let h = core::heuristics::get();
    let (ids, values) = combo_integers(rows, h, h.combo_enable_u32_delta_names, policy);
    let desc = STR_U32_DESCRIPTORS.encode(ids.delta, values.delta, dictionary.is_some());
    let names = EncodedStrNames::select(dictionary, plain_blob_len)?;
    let columns =
        ids.len.next_multiple_of(4) + names.byte_len(rows.len()).next_multiple_of(4) + values.len;
    let capacity = block_len(count, columns)?;
    Some(plan_block(rows, desc, ids.delta, capacity, move |sink| {
        names.write_to(sink, rows.iter().map(|row| row.1));
        write_u32_values(sink, rows.iter().map(|row| row.2), values.delta);
    }))
}

pub struct NcbU64StrU32BoolView<'a> {
    ids: Words<'a, 8>,
    names: NameColumn<'a>,
    vals: Words<'a, 4>,
    bits: &'a [u8],
}

impl<'a> NcbU64StrU32BoolView<'a> {
    ncb_view_accessors!();

    /// Borrow a name, checking the row and any dictionary code on access.
    pub fn name(&self, i: usize) -> Result<&'a str, Error> {
        self.names.get(i)
    }
    pub fn val(&self, i: usize) -> u32 {
        u32::from_le_bytes(self.vals[i])
    }
}

pub fn view_ncb_u64_str_u32_bool(bytes: &[u8]) -> Result<NcbU64StrU32BoolView<'_>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    let (id_delta, u32_delta, dictionary) = STR_U32_DESCRIPTORS
        .decode(desc)
        .ok_or_else(|| Error::Message("invalid NCB u64-str-u32-bool descriptor".into()))?;
    let ids = reader.ids(id_delta)?;
    let names = reader.names(reader.rows, dictionary.then_some(CheckCodes::OnAccess))?;
    let vals = reader.values(reader.rows, u32_delta)?;
    let bits = reader.flags()?;
    Ok(NcbU64StrU32BoolView {
        ids,
        names,
        vals,
        bits,
    })
}

pub fn encode_rows_u64_str_u32_bool_adaptive(rows: &[(u64, &str, u32, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    let plain_len = combo_plain_blob_len(rows);
    select_adaptive(
        "u64_str_u32_bool",
        timer,
        plan_str_u32(rows, ComboPolicy::default(), plain_len),
        plain_len.is_none(),
        rows,
    )
}

pub fn decode_rows_u64_str_u32_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, String, u32, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,str,u32,bool rows",
        aos::decode_rows_u64_str_u32_bool,
        |body| {
            let view = view_ncb_u64_str_u32_bool(body)?;
            view.names.reserve_owned_bytes(CheckCodes::OnAccess)?;
            materialize_rows(view.len(), |i| {
                Ok((
                    view.id(i),
                    core::try_copy_string_for_decode(view.names.name(i))?,
                    view.val(i),
                    view.flag(i),
                ))
            })
        },
    )
}

// encode/decode AoS for (u64, str, u32, bool) moved to `crate::aos`

pub struct NcbU64BytesU32BoolView<'a> {
    ids: Words<'a, 8>,
    offs_bytes: &'a [u8],
    blob: &'a [u8],
    vals: Words<'a, 4>,
    bits: &'a [u8],
}

impl<'a> NcbU64BytesU32BoolView<'a> {
    ncb_view_accessors!();

    pub fn data(&self, i: usize) -> &'a [u8] {
        &self.blob[field_range(self.offs_bytes, i)]
    }
    pub fn val(&self, i: usize) -> u32 {
        u32::from_le_bytes(self.vals[i])
    }
}

struct BytesU32Columns {
    count: u32,
    blob_len: u32,
    delta_ids: bool,
    delta_values: bool,
    body_len: usize,
}

impl BytesU32Columns {
    fn plan(
        rows: &[(u64, &[u8], u32, bool)],
        h: crate::core::heuristics::Heuristics,
    ) -> Option<Self> {
        let count = u32::try_from(rows.len()).ok()?;
        let blob_len = plain_blob_bytes(rows.iter().map(|row| row.1))?;
        let (ids, values) = combo_integers(
            rows,
            h,
            h.combo_enable_u32_delta_bytes,
            ComboPolicy::default(),
        );
        let data = 4 * (u64::from(count) + 1) + u64::from(blob_len);
        let columns = ids.len.next_multiple_of(4) + data.next_multiple_of(4) + values.len;
        Some(Self {
            count,
            blob_len,
            delta_ids: ids.delta,
            delta_values: values.delta,
            body_len: block_len(count, columns)?,
        })
    }

    fn smaller_aos_capacity(&self, rows: &[(u64, &[u8], u32, bool)], flags: u8) -> Option<usize> {
        let minimum_prefix = core::len_prefix_len_with_flags(0, flags) as u64;
        let minimum = core::len_prefix_len_with_flags(rows.len(), flags) as u64
            + 1
            + (13 + minimum_prefix) * u64::from(self.count)
            + u64::from(self.blob_len);
        let ncb_len = self.body_len as u64;
        if minimum >= ncb_len {
            return None;
        }
        // Each extra prefix byte requires at least another 128 payload bytes, and a
        // field bounded by the u32 blob limit has at most four extra prefix bytes.
        let slack = ncb_len - minimum;
        let upper_extra = if core::compact_len_enabled_for_flags(flags) {
            (u64::from(self.blob_len) / 128).min(4 * u64::from(self.count))
        } else {
            0
        };
        if upper_extra < slack {
            return Some((minimum + upper_extra) as usize);
        }
        let mut extra = 0;
        for row in rows {
            extra += core::len_prefix_len_with_flags(row.1.len(), flags) as u64 - 1;
            if extra >= slack {
                return None;
            }
        }
        Some((minimum + extra) as usize)
    }

    fn block(self, rows: &[(u64, &[u8], u32, bool)]) -> NcbBlock<impl FnOnce(&mut ByteSink)> {
        let desc = BYTES_U32_DESCRIPTORS.encode(self.delta_ids, self.delta_values, false);
        plan_block(rows, desc, self.delta_ids, self.body_len, move |sink| {
            sink.align_to(4);
            write_offset_blobs(sink, rows.iter().map(|row| row.1));
            write_u32_values(sink, rows.iter().map(|row| row.2), self.delta_values);
        })
    }
}

/// Encode four-column byte rows as a columnar block.
///
/// # Panics
/// Panics if the row count or total blob size exceeds the NCB `u32` limit,
/// or the encoded block exceeds the target's addressable size.
pub fn encode_ncb_u64_bytes_u32_bool(rows: &[(u64, &[u8], u32, bool)]) -> Vec<u8> {
    BytesU32Columns::plan(rows, crate::core::heuristics::get())
        .expect("NCB row count, blob offsets or body length exceed the wire or address limit")
        .block(rows)
        .encode(None)
}

pub fn view_ncb_u64_bytes_u32_bool(bytes: &[u8]) -> Result<NcbU64BytesU32BoolView<'_>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    let (id_delta, u32_delta, _) = BYTES_U32_DESCRIPTORS
        .decode(desc)
        .ok_or_else(|| Error::Message("invalid NCB u64-bytes-u32-bool descriptor".into()))?;
    let ids = reader.ids(id_delta)?;
    let (offs_bytes, blob) = reader.byte_column()?;
    let vals = reader.values(reader.rows, u32_delta)?;
    let bits = reader.flags()?;
    Ok(NcbU64BytesU32BoolView {
        ids,
        offs_bytes,
        blob,
        vals,
        bits,
    })
}

pub fn encode_rows_u64_bytes_u32_bool_adaptive(rows: &[(u64, &[u8], u32, bool)]) -> Vec<u8> {
    let h = crate::core::heuristics::get();
    let timer = (rows.len() <= h.aos_ncb_small_n).then(Timer::start);
    let Some(columns) = BytesU32Columns::plan(rows, h) else {
        return finish_aos(rows);
    };
    if let Some(timer) = timer {
        return compare_layouts("u64_bytes_u32_bool", timer, columns.block(rows), rows);
    }
    let flags = core::effective_layout_flags();
    if let Some(capacity) = columns.smaller_aos_capacity(rows, flags) {
        let result = aos::write_rows(rows, flags, capacity, Some(ADAPTIVE_TAG_AOS));
        telemetry::record_selection(ADAPTIVE_TAG_AOS);
        result
    } else {
        finish_ncb(columns.block(rows))
    }
}

#[allow(clippy::type_complexity)]
pub fn decode_rows_u64_bytes_u32_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, Vec<u8>, u32, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive u64,bytes,u32,bool rows",
        aos::decode_rows_u64_bytes_u32_bool,
        |body| {
            let view = view_ncb_u64_bytes_u32_bool(body)?;
            core::enforce_decode_field_length(view.blob.len() as u64)?;
            materialize_rows(view.len(), |i| {
                Ok((
                    view.id(i),
                    core::try_copy_bytes_for_decode(view.data(i))?,
                    view.val(i),
                    view.flag(i),
                ))
            })
        },
    )
}

// ===== Borrowed AoS views =====

// Retain slices into the input. Structural checks happen once, while UTF-8
// validation stays local to the requested row.
struct AosRow<T> {
    id: u64,
    value: T,
    flag: bool,
}

impl<T> AosRow<T> {
    fn new(id: u64, value: T, flag: bool) -> Self {
        Self { id, value, flag }
    }
}

macro_rules! aos_view_accessors {
    () => {
        /// Number of rows.
        pub fn len(&self) -> usize {
            self.rows.len()
        }

        /// True if there are no rows.
        pub fn is_empty(&self) -> bool {
            self.rows.is_empty()
        }

        /// Row identifier.
        pub fn id(&self, i: usize) -> u64 {
            self.rows[i].id
        }

        /// Row flag.
        pub fn flag(&self, i: usize) -> bool {
            self.rows[i].flag
        }
    };
}

/// Borrowed rows of `(u64, &[u8], bool)`.
pub struct AosU64BytesBoolView<'a> {
    rows: Vec<AosRow<&'a [u8]>>,
}

impl<'a> AosU64BytesBoolView<'a> {
    aos_view_accessors!();

    /// Borrow the byte field from the input.
    pub fn data(&self, i: usize) -> &'a [u8] {
        self.rows[i].value
    }
}

/// Read the declared rows from an AoS byte body.
pub fn view_aos_u64_bytes_bool(body: &[u8]) -> Result<AosU64BytesBoolView<'_>, Error> {
    let rows = aos::view_rows(
        body,
        aos::read_len_and_ver(body)?,
        aos::Cursor::read_bytes,
        AosRow::new,
    )?;
    Ok(AosU64BytesBoolView { rows })
}

/// Borrowed rows of `(u64, &str, bool)`.
pub struct AosU64StrBoolView<'a> {
    rows: Vec<AosRow<&'a [u8]>>,
}

impl<'a> AosU64StrBoolView<'a> {
    aos_view_accessors!();

    /// Validate and borrow this row's name.
    pub fn name(&self, i: usize) -> Result<&'a str, Error> {
        validated_str(self.rows[i].value)
    }
}

/// Read the declared rows from an AoS string body.
pub fn view_aos_u64_str_bool(body: &[u8]) -> Result<AosU64StrBoolView<'_>, Error> {
    let rows = view_aos_u64_bytes_bool(body)?.rows;
    Ok(AosU64StrBoolView { rows })
}

struct AosBytesU32Row<'a> {
    id: u64,
    data: &'a [u8],
    val: u32,
    flag: bool,
}

/// Borrowed rows of `(u64, &[u8], u32, bool)`.
pub struct AosU64BytesU32BoolView<'a> {
    rows: Vec<AosBytesU32Row<'a>>,
}

impl<'a> AosU64BytesU32BoolView<'a> {
    aos_view_accessors!();

    /// Borrow the byte field from the input.
    pub fn data(&self, i: usize) -> &'a [u8] {
        self.rows[i].data
    }

    /// Numeric value.
    pub fn val(&self, i: usize) -> u32 {
        self.rows[i].val
    }
}

/// Read the declared rows from a four-column AoS byte body.
pub fn view_aos_u64_bytes_u32_bool(body: &[u8]) -> Result<AosU64BytesU32BoolView<'_>, Error> {
    let rows = aos::view_rows(
        body,
        aos::read_len_and_ver(body)?,
        |cursor| Ok((cursor.read_bytes()?, cursor.read_u32()?)),
        |id, (data, val), flag| AosBytesU32Row {
            id,
            data,
            val,
            flag,
        },
    )?;
    Ok(AosU64BytesU32BoolView { rows })
}

/// Borrowed rows of `(u64, &str, u32, bool)`.
///
/// A short row yields `Error::LengthMismatch` during construction. UTF-8
/// validation runs when the caller requests a name.
pub struct AosU64StrU32BoolView<'a> {
    rows: Vec<AosBytesU32Row<'a>>,
}

impl<'a> AosU64StrU32BoolView<'a> {
    aos_view_accessors!();

    /// Validate and borrow this row's name.
    pub fn name(&self, i: usize) -> Result<&'a str, Error> {
        validated_str(self.rows[i].data)
    }

    /// Numeric value.
    pub fn val(&self, i: usize) -> u32 {
        self.rows[i].val
    }
}

/// Read the declared rows from a four-column AoS string body.
pub fn view_aos_u64_str_u32_bool(body: &[u8]) -> Result<AosU64StrU32BoolView<'_>, Error> {
    let rows = view_aos_u64_bytes_u32_bool(body)?.rows;
    Ok(AosU64StrU32BoolView { rows })
}

/// Borrowed rows of `(u64, Option<&str>, bool)`.
pub struct AosU64OptStrBoolView<'a> {
    rows: Vec<AosRow<Option<&'a [u8]>>>,
}

impl<'a> AosU64OptStrBoolView<'a> {
    aos_view_accessors!();

    /// Validate and borrow this row's name if present.
    pub fn name(&self, i: usize) -> Result<Option<&'a str>, Error> {
        self.rows[i].value.map(validated_str).transpose()
    }
}

/// Read the declared rows from an AoS optional string body.
pub fn view_aos_u64_optstr_bool(body: &[u8]) -> Result<AosU64OptStrBoolView<'_>, Error> {
    let rows = aos::view_rows(
        body,
        aos::read_len_and_ver(body)?,
        |cursor| cursor.read_option(aos::Cursor::read_bytes),
        AosRow::new,
    )?;
    Ok(AosU64OptStrBoolView { rows })
}

// Keep both flags beside the u32 to avoid padding an Option<u32> per row.
struct AosOptU32Row {
    id: u64,
    val: u32,
    present: bool,
    flag: bool,
}

/// Indexed rows of `(u64, Option<u32>, bool)`.
pub struct AosU64OptU32BoolView {
    rows: Vec<AosOptU32Row>,
}

impl AosU64OptU32BoolView {
    aos_view_accessors!();

    /// Numeric value if present.
    pub fn val(&self, i: usize) -> Option<u32> {
        let row = &self.rows[i];
        row.present.then_some(row.val)
    }
}

/// Read the declared rows from an AoS optional integer body.
pub fn view_aos_u64_optu32_bool(body: &[u8]) -> Result<AosU64OptU32BoolView, Error> {
    let rows = aos::view_rows(
        body,
        aos::read_len_and_ver(body)?,
        |cursor| cursor.read_option(aos::Cursor::read_u32),
        |id, value, flag| AosOptU32Row {
            id,
            val: value.unwrap_or_default(),
            present: value.is_some(),
            flag,
        },
    )?;
    Ok(AosU64OptU32BoolView { rows })
}

/// Enum payload shared by the row encoders and the AoS and NCB views.
/// A borrowed name refers to the input bytes and can outlive the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumBorrow<'a> {
    /// Validated name.
    Name(&'a str),
    /// Numeric code.
    Code(u32),
}

// Preserve deferred UTF-8 validation for AoS views.
enum AosEnumValue<'a> {
    Name(&'a [u8]),
    Code(u32),
}

/// Borrowed rows of `(u64, Name | Code, bool)`.
pub struct AosU64EnumBoolView<'a> {
    rows: Vec<AosRow<AosEnumValue<'a>>>,
}

impl<'a> AosU64EnumBoolView<'a> {
    aos_view_accessors!();

    /// Read this row's variant and validate the name if present.
    pub fn payload(&self, i: usize) -> Result<EnumBorrow<'a>, Error> {
        match self.rows[i].value {
            AosEnumValue::Name(bytes) => validated_str(bytes).map(EnumBorrow::Name),
            AosEnumValue::Code(code) => Ok(EnumBorrow::Code(code)),
        }
    }
}

/// Read the declared rows from an AoS enum body with a count-only header.
pub fn view_aos_u64_enum_bool(body: &[u8]) -> Result<AosU64EnumBoolView<'_>, Error> {
    let rows = aos::view_rows(
        body,
        aos::read_enum_len(body)?,
        |cursor| match cursor.read_byte()? {
            TAG_NAME => cursor.read_bytes().map(AosEnumValue::Name),
            TAG_CODE => cursor.read_u32().map(AosEnumValue::Code),
            tag => Err(Error::invalid_tag(
                "building AoS enum view discriminant",
                tag,
            )),
        },
        AosRow::new,
    )?;
    Ok(AosU64EnumBoolView { rows })
}

/// Owned payload returned by the AoS and adaptive row decoders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowEnumOwned {
    /// Validated name.
    Name(String),
    /// Numeric code.
    Code(u32),
}

impl From<EnumBorrow<'_>> for RowEnumOwned {
    fn from(value: EnumBorrow<'_>) -> Self {
        match value {
            EnumBorrow::Name(name) => Self::Name(name.to_owned()),
            EnumBorrow::Code(code) => Self::Code(code),
        }
    }
}

/// Encode `(u64, enum{Name(String)|Code(u32)}, bool)` rows using an adaptive payload.
/// Rows are provided with borrowed enum payloads.
pub fn encode_rows_u64_enum_bool_adaptive(rows: &[(u64, EnumBorrow<'_>, bool)]) -> Vec<u8> {
    let timer = (rows.len() <= small_smart_n()).then(Timer::start);
    let Some(columns) = plan_enum_columns(rows, None, None, None) else {
        return aos::encode_rows(rows, Some(ADAPTIVE_ENUM_TAG_AOS));
    };
    if let Some(timer) = timer
        && columns.block.needs_probe(columns.plain_overflow)
    {
        return compare_layouts("u64_enum_bool", timer, columns.block, rows);
    }
    columns.block.encode(Some(ADAPTIVE_ENUM_TAG_NCB))
}

#[inline]
fn small_smart_n() -> usize {
    // Pull from heuristics (default 64); callers use `<=` for the two-pass path
    crate::core::heuristics::get().aos_ncb_small_n
}

/// Decode an adaptive enum-shaped payload back into owned rows.
pub fn decode_rows_u64_enum_bool_adaptive(
    bytes: &[u8],
) -> Result<Vec<(u64, RowEnumOwned, bool)>, Error> {
    decode_adaptive(
        bytes,
        "decoding adaptive enum rows",
        aos::decode_rows_u64_enum_bool,
        |body| {
            let rows = read_enum_rows(body, |tags| {
                let names = tags.iter().filter(|&&tag| tag == TAG_NAME).count();
                Ok((tags, names))
            })?;
            rows.names.reserve_owned_bytes(CheckCodes::OnRead)?;
            // In row order every preceding row consumed either a name or a
            // code. Only the indexed view needs a rank lookup for each tag.
            let mut names_seen = 0;
            materialize_rows(rows.ids.len(), |i| {
                let value = if rows.tags[i] == TAG_NAME {
                    let name = rows.names.name(names_seen);
                    names_seen += 1;
                    RowEnumOwned::Name(core::try_copy_string_for_decode(name)?)
                } else {
                    RowEnumOwned::Code(u32::from_le_bytes(rows.codes[i - names_seen]))
                };
                Ok((u64::from_le_bytes(rows.ids[i]), value, bit_at(rows.bits, i)))
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_probe_preserves_enclosing_length_flags_when_ncb_wins() {
        use crate::core::{EncodeContextGuard, WireLayout, WireLayoutGuard};

        let rows = [(1, 2, false); 32];
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let _context = EncodeContextGuard::enter();
            assert!(!core::compact_len_used());
            let encoded = encode_rows_u64_u32_bool_adaptive(&rows);
            assert_eq!(encoded[0], ADAPTIVE_TAG_NCB);
            assert_eq!(core::compact_len_used(), core::use_compact_len());
            assert_eq!(decode_rows_u64_u32_bool_adaptive(&encoded).unwrap(), rows);
        }
    }

    #[test]
    fn adaptive_readers_reject_missing_and_unknown_tags_before_reading_rows() {
        for (bytes, expected) in [
            (&[][..], Error::LengthMismatch),
            (
                &[2, 0, 1],
                Error::invalid_tag("decoding adaptive u64,optstr,bool rows", 2),
            ),
        ] {
            let err = decode_rows_u64_optstr_bool_adaptive(bytes).unwrap_err();
            assert_eq!(err.to_string(), expected.to_string());
        }
        let err = decode_rows_u64_enum_bool_adaptive(&[255]).unwrap_err();
        assert_eq!(
            err.to_string(),
            Error::invalid_tag("decoding adaptive enum rows", 255).to_string()
        );
    }

    #[test]
    fn delta_descriptors_accept_only_the_defined_wire_choices() {
        for (table, base, id_step, supports_dict) in [
            (U32_DESCRIPTORS, 0x21, 2, false),
            (ENUM_DESCRIPTORS, 0x61, 2, true),
            (STR_U32_DESCRIPTORS, 0x33, 0x40, true),
            (BYTES_U32_DESCRIPTORS, 0x34, 0x40, false),
        ] {
            let mut valid = [None; 256];
            for mask in 0..if supports_dict { 8 } else { 4 } {
                let ids = mask & 1 != 0;
                let values = mask & 2 != 0;
                let dict = mask & 4 != 0;
                let byte =
                    base + u8::from(ids) * id_step + u8::from(values) * 4 + u8::from(dict) * 0x80;
                assert_eq!(table.encode(ids, values, dict), byte);
                valid[usize::from(byte)] = Some((ids, values, dict));
            }
            for byte in 0..=u8::MAX {
                assert_eq!(table.decode(byte), valid[usize::from(byte)]);
            }
        }
    }

    #[test]
    fn integer_column_sizes_respect_ties_and_explicit_deltas() {
        // The first u32 costs four bytes in either representation.
        for (gap, width) in [(1 << 19, 3), (1 << 20, 4), (u32::MAX, 5)] {
            let values = [0, gap];
            let auto = IntegerColumn::values(values.into_iter(), 2, None);
            assert_eq!((auto.delta, auto.len), (width < 4, 4 + width.min(4)));
            let forced = IntegerColumn::values(values.into_iter(), 2, Some(true));
            assert_eq!((forced.delta, forced.len), (true, 4 + width));
        }
        let empty = encode_ncb_u64_u32_bool(&[], true, true);
        assert_eq!(empty[4], 0x27);
        assert_eq!(empty.len(), 8);
        assert!(block_len(1, isize::MAX as u64).is_none());
    }

    #[test]
    fn adaptive_probe_never_writes_an_unchosen_block() {
        let rows = [(1u64, 2u32, false)];
        let expected = aos::encode_rows(&rows, Some(ADAPTIVE_TAG_AOS));
        let ncb = NcbBlock {
            len: expected.len() - 1,
            write: |_: &mut ByteSink| panic!("AoS wins ties"),
        };
        assert!(ncb.needs_probe(false));
        assert!(!ncb.needs_probe(true));
        assert_eq!(
            compare_layouts("u64_u32_bool", Timer::start(), ncb, &rows),
            expected
        );
    }

    #[test]
    fn optional_string_offsets_are_checked_before_copying() {
        let field = "a".repeat(1 << 16);
        let rows = vec![(0, Some(field.as_str()), false); 1 << 16];
        assert!(plan_optional_rows(&rows).is_none());
        // A final field one byte shorter puts the last offset exactly at u32::MAX.
        let values = std::iter::repeat_n(field.as_str(), rows.len() - 1).chain([&field[1..]]);
        assert_eq!(
            <&str>::dense_size(values),
            Some((
                rows.len(),
                u64::from(u32::MAX) + 4 * (rows.len() as u64 + 1)
            ))
        );
    }

    #[test]
    fn forced_id_deltas_respect_both_signed_limits() {
        let high = 1_u64 << 63;
        for (first, second, fits) in [
            (0, high - 1, true),
            (0, high, false),
            (high, 0, true),
            (high + 1, 0, false),
            (high - 1, high, true),
        ] {
            let rows = [(first, 0, false), (second, u32::MAX, true)];
            let body = encode_ncb_u64_u32_bool(&rows, true, true);
            let expected = if fits { 0x27 } else { 0x25 };
            assert_eq!(body[4], expected);
            let view = view_ncb_u64_u32_bool(&body).unwrap();
            assert_eq!((view.id(0), view.id(1)), (first, second));
            assert_eq!(view.val(1), u32::MAX);
            assert_eq!(decode_integer_block(&body).unwrap(), rows);
        }
    }

    #[test]
    fn integer_rows_charge_only_the_result_for_every_descriptor() {
        for n in [0, 1, 2, 7, 8, 9, 65, 257] {
            let rows: Vec<_> = (0..n)
                .map(|i| {
                    let id = (i as u64 * 19) ^ 0x407f;
                    let value = if i % 9 == 2 { u32::MAX } else { i as u32 };
                    (id, value, i % 3 == 1)
                })
                .collect();
            for (ids, values) in [(false, false), (false, true), (true, false), (true, true)] {
                let mut tagged = vec![ADAPTIVE_TAG_NCB];
                tagged.extend(encode_ncb_u64_u32_bool(&rows, ids, values));
                let decode = |budget| {
                    let limits = core::DecodeLimits::new(n, 0, n, budget, 8);
                    core::with_decode_limits_measured(limits, || {
                        decode_rows_u64_u32_bool_adaptive(&tagged)
                    })
                };
                let budget = n + std::mem::size_of_val(rows.as_slice());
                let (decoded, usage) = decode(budget);
                assert_eq!(decoded.unwrap(), rows);
                assert_eq!(usage.total_allocated_bytes(), budget);
                if n > 0 {
                    let (result, usage) = decode(budget - 1);
                    assert!(matches!(
                        result,
                        Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == budget as u64
                    ));
                    assert_eq!(usage.total_allocated_bytes(), n);
                }
            }
        }
    }

    #[test]
    fn integer_rows_and_views_reject_the_same_malformed_columns() {
        let reject = |bytes: &[u8]| {
            assert!(matches!(
                decode_integer_block(bytes),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_u32_bool(bytes),
                Err(Error::LengthMismatch)
            ));
        };
        let rows = [(0, 0, false), (1, 1, true)];
        for (ids, values) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut bytes = encode_ncb_u64_u32_bool(&rows, ids, values);
            for end in 0..bytes.len() {
                reject(&bytes[..end]);
            }
            bytes.push(0);
            reject(&bytes);
        }
        let mut bytes = encode_ncb_u64_u32_bool(&rows, true, true);
        // ID base at 8, difference at 16, zero alignment padding, then
        // the value base at 20 and difference at 24. The flags follow.
        for (index, invalid) in [(16, 1), (17, 1), (24, 1), (24, 0x80), (25, 0x80)] {
            let valid = std::mem::replace(&mut bytes[index], invalid);
            reject(&bytes);
            bytes[index] = valid;
        }
        bytes[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        reject(&bytes);
        bytes[8..16].fill(0);
        bytes[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        reject(&bytes);
        bytes[20..24].fill(0);
        // Overlong varints remain invalid even with space for a terminator.
        bytes.splice(24..25, [0x82, 0]);
        reject(&bytes);

        // The flag bitmap is structural. Individual deltas are consumed
        // only after admitting the result vector.
        let tight = |input: &[u8]| {
            core::with_decode_limits(core::DecodeLimits::new(2, 0, 2, 2, 8), || {
                decode_integer_block(input)
            })
        };
        assert!(matches!(
            tight(&bytes),
            Err(Error::TotalAllocationExceeded { .. })
        ));
        *bytes.last_mut().unwrap() |= 0x80;
        assert!(matches!(tight(&bytes), Err(Error::LengthMismatch)));
    }

    #[test]
    fn byte_columns_reject_overflowing_offsets_before_copying_payloads() {
        // The slices share storage, so their combined wire size can exceed u32.
        let field = vec![0u8; 1 << 16];
        let bytes_only = vec![(0, field.as_slice(), false); 1 << 16];
        assert!(plan_bytes(&bytes_only).is_none());
        let rows = vec![(0, field.as_slice(), 0, false); 1 << 16];
        let h = crate::core::heuristics::get();
        assert!(BytesU32Columns::plan(&rows, h).is_none());
        #[cfg(target_pointer_width = "64")]
        {
            let last_fitting = BytesU32Columns::plan(&rows[1..], h).unwrap();
            assert_eq!(last_fitting.blob_len, u32::MAX - 65_535);
        }
    }

    #[test]
    fn combo_only_compares_costs_when_plain_offsets_fit() {
        // The three names together occupy the same padded space either way.
        let rows = [(1, "hello", 0, true); 3];
        assert!(build_dict_str_u32(&rows, Some(15), None).is_none());
        // Model an ineligible plain blob without hashing four GiB of input.
        let dictionary = build_dict_str_u32(&rows, None, None).expect("only eligible encoding");
        assert_eq!(dictionary.names, ["hello"]);
        assert_eq!(dictionary.codes, [0; 12]);
        assert!(plan_str_u32(&rows, ComboPolicy::default(), None).is_some());
        let offsets = ComboPolicy::default().with_dictionary(false);
        assert!(plan_str_u32(&rows, offsets, None).is_none());
    }

    #[test]
    fn combo_dictionary_keeps_codes_across_short_label_lookup_and_hashing() {
        // Separate string owners exercise content equality. Four labels
        // share their last byte and a fifth takes subsequent lookups to the map.
        let labels = [
            "aa",
            "ba",
            "",
            "éa",
            "aa",
            "éa",
            "",
            "ba",
            "ca",
            "ba",
            "aa",
            "long-label",
            "ca",
        ];
        let owned = labels.map(str::to_owned);
        let rows = owned.each_ref().map(|s| (0, s.as_str(), 0, true));
        let dict = build_dict_str_u32(&rows, combo_plain_blob_len(&rows), Some(true)).unwrap();
        assert_eq!(dict.names, ["aa", "ba", "", "éa", "ca", "long-label"]);
        let codes: Vec<u8> = [0u32, 1, 2, 3, 0, 3, 2, 1, 4, 1, 0, 5, 4]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(dict.codes, codes);

        // A long label also moves to the map before the small table fills.
        let mixed =
            ["a", "b", "a", "long-label", "b", "long-label", "a"].map(|name| (0, name, 0, false));
        let dict = build_dict_str_u32(&mixed, combo_plain_blob_len(&mixed), Some(true)).unwrap();
        assert_eq!(dict.names, ["a", "b", "long-label"]);
        let codes: Vec<u8> = [0u32, 1, 0, 2, 1, 2, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(dict.codes, codes);
    }

    #[test]
    fn ncb_row_count_prefix_rejects_truncated_inputs() {
        let prefix = [0x2a, 0, 0, 0];
        for len in 0..4 {
            let err = read_row_count_prefix(&prefix[..len]).unwrap_err();
            assert!(matches!(err, Error::LengthMismatch));
        }

        assert!(matches!(
            read_row_count_prefix(&prefix),
            Err(Error::LengthMismatch)
        ));

        let mut structurally_bounded = prefix.to_vec();
        structurally_bounded.resize(4 + 42, 0);
        assert_eq!(read_row_count_prefix(&structurally_bounded).unwrap(), 42);
    }

    #[test]
    fn ncb_row_count_prefix_rejects_disproportionate_allocation_without_limit_scope() {
        let mut forged = u32::MAX.to_le_bytes().to_vec();
        forged.push(0);

        assert!(matches!(
            read_row_count_prefix(&forged),
            Err(Error::LengthMismatch)
        ));
    }

    #[test]
    fn ncb_row_count_views_reject_truncated_headers() {
        let prefix = [0, 0, 0, 0];
        for len in 0..4 {
            let input = &prefix[..len];
            assert!(matches!(
                view_ncb_u64_str_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_optstr_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_optu32_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_bytes_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_u32_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_str_u32_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_bytes_u32_bool(input),
                Err(Error::LengthMismatch)
            ));
            assert!(matches!(
                view_ncb_u64_enum_bool(input),
                Err(Error::LengthMismatch)
            ));
        }
    }

    #[test]
    fn enum_offsets_reject_unrepresentable_plain_blob() {
        // The same 64 KiB allocation backs all four GiB of logical name bytes.
        let name = "x".repeat(1 << 16);
        let rows: Vec<_> = (0..1 << 16)
            .map(|id| (id, super::EnumBorrow::Name(name.as_str()), false))
            .collect();
        assert!(super::plan_enum_columns(&rows, Some(false), Some(false), Some(false)).is_none());
    }

    #[test]
    fn dictionary_runs_preserve_codes_across_owners_lengths_and_entry_limits() {
        let name = String::from("shared long label");
        let other = name.clone();
        let full = name.as_str();
        let prefix = &name[..11];
        let names = ["a", full, full, prefix, prefix, &other, full, "a", "a"];
        let dict = build_name_dictionary(names.into_iter(), names.len(), 3, None).unwrap();
        assert_eq!(dict.names, ["a", full, prefix]);
        assert_eq!(
            dict.codes,
            [0u32, 1, 1, 2, 2, 1, 1, 0, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        );
        assert!(build_name_dictionary(names.into_iter(), names.len(), 2, None).is_none());
    }

    #[test]
    fn three_column_dictionary_handles_repeated_names_over_u32_bytes() {
        // Four GiB of logical names, backed by a single one-MiB allocation.
        let name = "x".repeat(1 << 20);
        let rows = vec![(7, name.as_str(), true); 4096];
        assert_eq!(plain_blob_bytes(rows.iter().map(|row| row.1)), None);
        let bytes = encode_rows_u64_str_bool_adaptive(&rows);
        assert_eq!(bytes[0], ADAPTIVE_TAG_NCB);
        assert_eq!(bytes[5], DESC_U64_DICT_STR_BOOL);
        let view = view_ncb_u64_str_bool(&bytes[1..]).unwrap();
        assert_eq!(view.len(), rows.len());
        assert_eq!(view.name(rows.len() - 1).unwrap(), name);
    }

    #[test]
    fn delta_storage_and_rank_indexes_must_fit_the_decode_budget() {
        let rows: Vec<_> = (0..257u32).map(|i| (u64::from(i), i, true)).collect();
        let n = rows.len();
        let limits = |bytes| core::DecodeLimits::new(n, 32, n, bytes, 8);
        let body = encode_ncb_u64_u32_bool(&rows, true, true);
        let view = |bytes| core::with_decode_limits(limits(bytes), || view_ncb_u64_u32_bool(&body));
        for boundary in [n + 8 * n, n + 12 * n] {
            assert!(matches!(
                view(boundary - 1),
                Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == boundary as u64
            ));
        }
        let decoded = view(n + 12 * n).unwrap();
        assert_eq!((decoded.id(256), decoded.val(256)), (256, 256));

        let (column, _) = encode_opt_u32_column(&vec![Some(42); n]);
        let view =
            |bytes| core::with_decode_limits(limits(bytes), || view_opt_u32_column(&column, n));
        let budget = n + 2 * size_of::<u32>();
        assert!(matches!(
            view(budget - 1),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == budget as u64
        ));
        assert_eq!(view(budget).unwrap().get(256), Some(42));
    }

    #[test]
    fn oversized_optional_and_enum_rows_fail_before_delta_expansion() {
        let n = MAX_CACHE_ROWS + 1;
        let mut tagged = vec![0; 1 + 4 + n];
        tagged[0] = ADAPTIVE_ENUM_TAG_NCB;
        let body = &mut tagged[1..];
        body[..4].copy_from_slice(&(n as u32).to_le_bytes());
        let limits = core::DecodeLimits::new(n, n, n, n, 8);
        for descriptor in [
            DESC_U64_DELTA_OPTSTR_BOOL,
            DESC_U64_DELTA_OPTU32_BOOL,
            ENUM_DESCRIPTORS.encode(true, false, false),
        ] {
            body[4] = descriptor;
            let result = core::with_decode_limits(limits, || match descriptor {
                DESC_U64_DELTA_OPTSTR_BOOL => view_ncb_u64_optstr_bool(body).map(drop),
                DESC_U64_DELTA_OPTU32_BOOL => view_ncb_u64_optu32_bool(body).map(drop),
                _ => view_ncb_u64_enum_bool(body).map(drop),
            });
            assert!(
                matches!(result, Err(Error::UnsupportedFeature(reason)) if reason.contains("cache"))
            );
        }
        body[4] = ENUM_DESCRIPTORS.encode(true, false, false);
        let result =
            core::with_decode_limits(limits, || decode_rows_u64_enum_bool_adaptive(&tagged));
        assert!(
            matches!(result, Err(Error::UnsupportedFeature(reason)) if reason.contains("cache"))
        );
    }

    #[test]
    fn sequential_enum_rows_match_indexed_views_across_tag_words() {
        for count in [0_u32, 1, 63, 64, 65, 130] {
            let rows: Vec<_> = (0..count)
                .map(|i| {
                    let value = match i % 5 {
                        0 | 3 => EnumBorrow::Name("雪"),
                        1 => EnumBorrow::Name(""),
                        _ => EnumBorrow::Code(u32::MAX - i),
                    };
                    (u64::from(i), value, i.is_multiple_of(3))
                })
                .collect();
            for (id_delta, code_delta, dictionary) in [
                (false, false, false),
                (true, false, true),
                (false, true, false),
                (true, true, true),
            ] {
                let mut tagged = vec![ADAPTIVE_ENUM_TAG_NCB];
                tagged.extend(encode_ncb_u64_enum_bool(
                    &rows, id_delta, dictionary, code_delta,
                ));
                let view = view_ncb_u64_enum_bool(&tagged[1..]).unwrap();
                let decoded = decode_rows_u64_enum_bool_adaptive(&tagged).unwrap();
                assert_eq!(decoded.len(), rows.len());
                for (i, &(id, payload, flag)) in rows.iter().enumerate() {
                    assert_eq!(
                        (view.id(i), view.payload(i).unwrap(), view.flag(i)),
                        rows[i]
                    );
                    assert_eq!(decoded[i], (id, payload.into(), flag));
                }
            }
        }
    }

    #[test]
    fn enum_tags_are_validated_before_reserving_the_index_or_owned_rows() {
        let rows = [(7, EnumBorrow::Code(1), false); 65];
        let mut tagged = vec![ADAPTIVE_ENUM_TAG_NCB];
        tagged.extend(encode_ncb_u64_enum_bool(&rows, false, false, false));
        let n = rows.len();
        let limits = |bytes| core::DecodeLimits::new(n, 32, n, bytes, 8);
        let index = n + 2 * size_of::<TagWord>();
        let owned = n + n * size_of::<(u64, RowEnumOwned, bool)>();
        let view = |budget| {
            core::with_decode_limits(limits(budget), || view_ncb_u64_enum_bool(&tagged[1..]))
        };
        assert!(matches!(
            view(index - 1),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == index as u64
        ));
        assert_eq!(view(index).unwrap().codes_count(), n);
        let decode = |budget| {
            core::with_decode_limits(limits(budget), || {
                decode_rows_u64_enum_bool_adaptive(&tagged)
            })
        };
        assert!(matches!(
            decode(owned - 1),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == owned as u64
        ));
        assert_eq!(decode(owned).unwrap().len(), n);

        // Corrupt the last tag. Both paths must reject it before requesting
        // any storage beyond the row count, even with no budget left.
        let tags_start = 1 + 8 + 8 * n;
        tagged[tags_start + n - 1] = 2;
        for result in [
            core::with_decode_limits(limits(n), || view_ncb_u64_enum_bool(&tagged[1..]).map(drop)),
            core::with_decode_limits(limits(n), || {
                decode_rows_u64_enum_bool_adaptive(&tagged).map(drop)
            }),
        ] {
            assert!(matches!(
                result,
                Err(Error::InvalidTag {
                    context: "validating enum tags column",
                    tag: 2,
                })
            ));
        }
    }

    #[test]
    fn optional_rows_match_indexed_views_across_empty_chunks_and_partial_bytes() {
        for n in [0, 1, 63, 64, 255, 256, 257, 521] {
            let rows: Vec<_> = (0..n)
                .map(|i: u32| {
                    let value = (!(256..512).contains(&i) && i % 3 != 1).then_some(i);
                    (u64::from(i), value, i.is_multiple_of(2))
                })
                .collect();
            let mut bytes = vec![ADAPTIVE_TAG_NCB];
            bytes.extend(encode_ncb_u64_optu32_bool(&rows));
            let view = view_ncb_u64_optu32_bool(&bytes[1..]).unwrap();
            assert_eq!(decode_rows_u64_optu32_bool_adaptive(&bytes).unwrap(), rows);
            for (i, &row) in rows.iter().enumerate() {
                assert_eq!((view.id(i), view.val(i), view.flag(i)), row);
            }

            let names: Vec<_> = rows
                .iter()
                .map(|&(id, val, b)| (id, val.map(|_| if b { "雪" } else { "" }), b))
                .collect();
            let mut bytes = vec![ADAPTIVE_TAG_NCB];
            bytes.extend(encode_ncb_u64_optstr_bool(&names));
            let view = view_ncb_u64_optstr_bool(&bytes[1..]).unwrap();
            let decoded = decode_rows_u64_optstr_bool_adaptive(&bytes).unwrap();
            assert!(
                decoded
                    .iter()
                    .map(|(id, s, b)| (*id, s.as_deref(), *b))
                    .eq(names.iter().copied())
            );
            for (i, &row) in names.iter().enumerate() {
                assert_eq!((view.id(i), view.name(i).unwrap(), view.flag(i)), row);
            }
        }
    }

    #[test]
    fn dictionary_materialization_charges_expanded_names_before_copying() {
        let name = "雪".repeat(128);
        let rows = [(7, name.as_str(), true); 256];
        let body = encode_ncb_u64_str_bool_force_dict(&rows);
        let view_bytes = rows.len() + 1 + name.len();
        let expanded = rows.len() * name.len();
        let owned = expanded + rows.len() * size_of::<(u64, String, bool)>();
        let limits =
            |bytes| core::DecodeLimits::new(rows.len(), name.len(), rows.len() + 1, bytes, 8);

        // A borrowed view only needs the row and dictionary counts and the single blob.
        let view =
            core::with_decode_limits(limits(view_bytes), || view_ncb_u64_str_bool(&body)).unwrap();
        assert_eq!(view.name(255).unwrap(), name);
        let (result, usage) =
            core::with_decode_limits_measured(limits(expanded - 1), || materialize_ncb(view));
        assert!(
            matches!(result, Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == expanded as u64)
        );
        assert_eq!(usage.total_allocated_bytes(), 0);

        let mut tagged = vec![ADAPTIVE_TAG_NCB];
        tagged.extend_from_slice(&body);
        let decode = || decode_rows_u64_str_bool_adaptive(&tagged);
        assert!(matches!(
            core::with_decode_limits(limits(view_bytes + owned - 1), decode),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == (view_bytes + owned) as u64
        ));
        let decoded = core::with_decode_limits(limits(view_bytes + owned), decode).unwrap();
        assert!(
            decoded
                .iter()
                .map(|(id, name, flag)| (*id, name.as_str(), *flag))
                .eq(rows)
        );
    }

    #[test]
    fn dictionary_expansion_counts_only_name_rows_and_checks_deferred_codes() {
        let names = [(1, "雪", 9, true), (2, "", 7, false), (3, "雪", 8, false)];
        let policy = ComboPolicy::default()
            .with_dictionary(true)
            .with_id_delta(false)
            .with_u32_delta(false);
        let mut tagged = vec![ADAPTIVE_TAG_NCB];
        tagged.extend(encode_ncb_u64_str_u32_bool_with_policy(&names, policy));
        let decode = |input: &[u8], bytes| {
            core::with_decode_limits(core::DecodeLimits::new(3, 3, 5, bytes, 8), || {
                decode_rows_u64_str_u32_bool_adaptive(input)
            })
        };
        // Three rows, two dictionary entries, three blob bytes and six expanded bytes.
        assert!(matches!(
            decode(&tagged, 13),
            Err(Error::TotalAllocationExceeded { attempted: 14, .. })
        ));
        let decoded = decode(&tagged, 14 + 3 * size_of::<(u64, String, u32, bool)>()).unwrap();
        assert!(
            decoded
                .iter()
                .map(|(id, name, val, flag)| (*id, name.as_str(), *val, *flag))
                .eq(names)
        );
        // Three fixed-width values and a flag byte follow the dictionary codes.
        let last_code = tagged.len() - 1 - 3 * 4 - 4;
        tagged[last_code..last_code + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(decode(&tagged, 4096), Err(Error::LengthMismatch)));
        assert!(matches!(decode(&tagged, 8), Err(Error::LengthMismatch)));
        assert!(matches!(
            decode_rows_u64_str_u32_bool_adaptive(&tagged),
            Err(Error::LengthMismatch)
        ));
        let view = view_ncb_u64_str_u32_bool(&tagged[1..]).unwrap();
        assert_eq!(view.name(0).unwrap(), "雪");
        assert!(matches!(view.name(2), Err(Error::LengthMismatch)));
        assert!(matches!(view.name(3), Err(Error::LengthMismatch)));

        let variants = [
            (1, EnumBorrow::Name("雪"), true),
            (2, EnumBorrow::Code(7), false),
            (3, EnumBorrow::Name("雪"), false),
        ];
        let mut tagged = vec![ADAPTIVE_ENUM_TAG_NCB];
        tagged.extend(encode_ncb_u64_enum_bool(&variants, false, true, false));
        let decode = |bytes| {
            core::with_decode_limits(core::DecodeLimits::new(3, 3, 4, bytes, 8), || {
                decode_rows_u64_enum_bool_adaptive(&tagged)
            })
        };
        // Three rows, one dictionary entry, three blob bytes and six copied bytes.
        let expanded = 13;
        assert!(matches!(
            decode(expanded - 1),
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == expanded as u64
        ));
        let decoded = decode(expanded + 3 * size_of::<(u64, RowEnumOwned, bool)>()).unwrap();
        assert_eq!(
            decoded,
            variants.map(|(id, value, flag)| (id, value.into(), flag))
        );
    }

    #[test]
    fn owned_columns_charge_row_storage_and_plain_payloads() {
        fn check<Row: std::fmt::Debug + PartialEq>(
            body: Vec<u8>,
            expected: Row,
            data_bytes: usize,
            decode: impl Fn(&[u8]) -> Result<Vec<Row>, Error>,
        ) {
            let mut tagged = vec![ADAPTIVE_TAG_NCB];
            tagged.extend(body);
            let total = 1 + data_bytes + size_of::<Row>();
            let run = |budget| {
                core::with_decode_limits(core::DecodeLimits::new(1, 16, 1, budget, 8), || {
                    decode(&tagged)
                })
            };
            assert!(
                matches!(run(total - 1), Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == total as u64)
            );
            assert_eq!(run(total).unwrap(), [expected]);
        }
        check(
            encode_ncb_u64_u32_bool(&[(1, 7, true)], false, false),
            (1, 7, true),
            0,
            decode_rows_u64_u32_bool_adaptive,
        );
        check(
            encode_ncb_u64_bytes_bool(&[(1, b"ab", false)]),
            (1, b"ab".to_vec(), false),
            2,
            decode_rows_u64_bytes_bool_adaptive,
        );
        check(
            encode_ncb_u64_bytes_u32_bool(&[(1, b"xy", 7, true)]),
            (1, b"xy".to_vec(), 7, true),
            2,
            decode_rows_u64_bytes_u32_bool_adaptive,
        );
        // Plain UTF-8 columns charge both the validated source blob and the returned strings.
        check(
            encode_ncb_u64_str_bool_no_dict(&[(1, "abc", true)]),
            (1, "abc".to_owned(), true),
            6,
            decode_rows_u64_str_bool_adaptive,
        );
        check(
            encode_ncb_u64_optstr_bool(&[(1, Some("abc"), false)]),
            (1, Some("abc".to_owned()), false),
            6,
            decode_rows_u64_optstr_bool_adaptive,
        );
    }

    #[test]
    fn should_use_columnar_respects_heuristics_threshold() {
        let h = crate::core::heuristics::get();
        let t = h.aos_ncb_small_n;
        if t > 0 {
            assert!(
                !should_use_columnar(t - 1),
                "n = t-1 should stay in the AoS path while below the heuristic threshold"
            );
        }
        assert!(
            !should_use_columnar(t),
            "n = t should still use the two-pass AoS vs NCB probe"
        );
        assert!(
            should_use_columnar(t.saturating_add(1)),
            "n = t+1 should enable columnar auto-selection"
        );
    }

    #[test]
    fn small_smart_n_matches_heuristics() {
        let t = crate::core::heuristics::get().aos_ncb_small_n;
        assert_eq!(small_smart_n(), t);
    }

    #[test]
    fn u32_delta_toggle_respects_name_flag() {
        let rows: Vec<(u64, &str, u32, bool)> = vec![
            (10, "alpha", 100, false),
            (20, "bravo", 105, true),
            (30, "charlie", 111, false),
        ];
        let canonical = crate::core::heuristics::Heuristics::canonical();
        assert!(
            combo_integers(
                &rows,
                canonical,
                canonical.combo_enable_u32_delta_names,
                ComboPolicy::default()
            )
            .1
            .delta,
            "canonical heuristics should allow u32 delta for well-behaved rows"
        );
        let mut disabled = canonical;
        disabled.combo_enable_u32_delta_names = false;
        assert!(
            !combo_integers(
                &rows,
                disabled,
                disabled.combo_enable_u32_delta_names,
                ComboPolicy::default()
            )
            .1
            .delta,
            "disabling the name-column delta flag must suppress u32 delta usage"
        );
    }

    #[test]
    fn u32_delta_toggle_respects_bytes_flag() {
        let payloads: Vec<Vec<u8>> = vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()];
        let rows: Vec<(u64, &[u8], u32, bool)> = payloads
            .iter()
            .enumerate()
            .map(|(i, data)| {
                (
                    (i as u64) * 5 + 7,
                    data.as_slice(),
                    (i as u32) * 9,
                    i % 2 == 0,
                )
            })
            .collect();
        let canonical = crate::core::heuristics::Heuristics::canonical();
        assert!(
            super::BytesU32Columns::plan(&rows, canonical)
                .unwrap()
                .delta_values,
            "canonical heuristics should allow u32 delta for byte-column combos"
        );
        let mut disabled = canonical;
        disabled.combo_enable_u32_delta_bytes = false;
        assert!(
            !super::BytesU32Columns::plan(&rows, disabled)
                .unwrap()
                .delta_values,
            "disabling the byte-column delta flag must suppress u32 delta usage"
        );
    }

    include!("columnar_adaptive_test.rs");
}

#[inline]
fn read_u32_at(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes.as_chunks::<4>().0[i])
}

#[inline]
fn field_range(offsets: &[u8], i: usize) -> std::ops::Range<usize> {
    read_u32_at(offsets, i) as usize..read_u32_at(offsets, i + 1) as usize
}

#[inline]
fn validated_str(bytes: &[u8]) -> Result<&str, Error> {
    #[cfg(feature = "simdutf8-validate")]
    {
        simdutf8::basic::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)
    }
    #[cfg(not(feature = "simdutf8-validate"))]
    {
        std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)
    }
}

#[inline]
fn zigzag_encode(x: i64) -> u64 {
    // Standard zigzag: map signed to unsigned so small negative deltas
    // produce small positive integers. Matches zigzag_decode below.
    ((x << 1) ^ (x >> 63)) as u64
}
#[inline]
fn zigzag_decode(u: u64) -> i64 {
    ((u >> 1) as i64) ^ (-((u & 1) as i64))
}

/// A lightweight row reference over the NCB view.
pub struct RowRef<'a> {
    view: &'a NcbU64StrBoolView<'a>,
    idx: usize,
}

impl<'a> RowRef<'a> {
    pub fn id(&self) -> u64 {
        self.view.id(self.idx)
    }
    pub fn name(&self) -> Result<&'a str, Error> {
        self.view.name(self.idx)
    }
    pub fn flag(&self) -> bool {
        self.view.flag(self.idx)
    }
}

impl<'a> NcbU64StrBoolView<'a> {
    /// Iterate over rows as lightweight references without allocations.
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = RowRef<'_>> + ExactSizeIterator {
        (0..self.len()).map(|idx| RowRef { view: self, idx })
    }

    /// Iterate over the IDs in row order.
    pub fn iter_ids(&self) -> impl DoubleEndedIterator<Item = u64> + ExactSizeIterator {
        self.ids.iter().copied().map(u64::from_le_bytes)
    }

    /// Borrow names in row order.
    pub fn iter_names(&self) -> impl DoubleEndedIterator<Item = &'a str> + ExactSizeIterator {
        self.names.iter()
    }

    /// Iterate over the packed flags in row order.
    pub fn iter_flags(&self) -> impl DoubleEndedIterator<Item = bool> + ExactSizeIterator {
        (0..self.len()).map(|i| self.flag(i))
    }

    /// Check flags one row at a time.
    pub fn iter_true_positions(&self) -> impl DoubleEndedIterator<Item = usize> {
        (0..self.len()).filter(|&i| self.flag(i))
    }

    /// IDs of flagged rows.
    pub fn iter_ids_flag_true(&self) -> impl DoubleEndedIterator<Item = u64> {
        self.iter_true_positions().map(|i| self.id(i))
    }

    /// Names of flagged rows.
    pub fn iter_names_flag_true(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.iter_true_positions().map(|i| self.names.name(i))
    }

    /// Scan the packed flags one byte at a time.
    pub fn iter_true_positions_popcount(&self) -> impl DoubleEndedIterator<Item = usize> {
        byte_positions(self.bits)
    }

    /// Names of flagged rows using the byte scanner.
    pub fn iter_names_flag_true_popcount(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.iter_true_positions_popcount()
            .map(|i| self.names.name(i))
    }

    /// Scan little-endian words, padding the last word with zeros.
    pub fn iter_true_positions_popcount64(&self) -> impl DoubleEndedIterator<Item = usize> {
        word_positions(self.bits.chunks(8).map(flag_word))
    }

    /// Names of flagged rows using the word scanner.
    pub fn iter_names_flag_true_popcount64(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.iter_true_positions_popcount64()
            .map(|i| self.names.name(i))
    }

    /// Scan aligned words with partial words at the leading and trailing edges.
    pub fn iter_true_positions_popcount64_aligned(&self) -> impl DoubleEndedIterator<Item = usize> {
        aligned_positions(self.bits)
    }

    /// Names of flagged rows using the aligned word scanner.
    pub fn iter_names_flag_true_popcount64_aligned(
        &self,
    ) -> impl DoubleEndedIterator<Item = &'a str> {
        self.iter_true_positions_popcount64_aligned()
            .map(|i| self.names.name(i))
    }

    /// Select the flag scanner for the target pointer width.
    pub fn iter_true_positions_fast(&self) -> impl DoubleEndedIterator<Item = usize> {
        fast_positions(self.bits)
    }

    /// Names of flagged rows using the platform's flag scanner.
    pub fn iter_names_flag_true_fast(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.iter_true_positions_fast().map(|i| self.names.name(i))
    }
}

// Each word owns its remaining set bits, so a scan can alternate directions
// even when both ends reach the same byte or word.
#[derive(Default)]
struct SetBits {
    base: usize,
    word: u64,
}

impl Iterator for SetBits {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.word == 0 {
            return None;
        }
        let bit = self.word.trailing_zeros();
        self.word &= self.word - 1;
        Some(self.base + bit as usize)
    }
}

impl DoubleEndedIterator for SetBits {
    #[inline]
    fn next_back(&mut self) -> Option<usize> {
        let bit = self.word.checked_ilog2()?;
        self.word ^= 1 << bit;
        Some(self.base + bit as usize)
    }
}

// Keep the two partially consumed words on either side of the remaining
// words. When the middle empties, both directions drain the same last word.
struct Positions<I> {
    front: SetBits,
    words: I,
    back: SetBits,
}

impl<I: Iterator<Item = SetBits>> Iterator for Positions<I> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        while self.front.word == 0 {
            let Some(word) = self.words.next() else {
                return self.back.next();
            };
            self.front = word;
        }
        self.front.next()
    }
}

impl<I: DoubleEndedIterator<Item = SetBits>> DoubleEndedIterator for Positions<I> {
    #[inline]
    fn next_back(&mut self) -> Option<usize> {
        while self.back.word == 0 {
            let Some(word) = self.words.next_back() else {
                return self.front.next_back();
            };
            self.back = word;
        }
        self.back.next_back()
    }
}

fn byte_positions(bytes: &[u8]) -> impl DoubleEndedIterator<Item = usize> {
    Positions {
        front: SetBits::default(),
        words: bytes.iter().enumerate().map(|(i, &byte)| SetBits {
            base: i * 8,
            word: u64::from(byte),
        }),
        back: SetBits::default(),
    }
}

fn word_positions(
    words: impl DoubleEndedIterator<Item = u64> + ExactSizeIterator,
) -> impl DoubleEndedIterator<Item = usize> {
    Positions {
        front: SetBits::default(),
        words: words
            .enumerate()
            .map(|(i, word)| SetBits { base: i * 64, word }),
        back: SetBits::default(),
    }
}

fn aligned_positions(bytes: &[u8]) -> impl DoubleEndedIterator<Item = usize> {
    let head_len = bytes.as_ptr().align_offset(8).min(bytes.len());
    let (head, rest) = bytes.split_at(head_len);
    let (body, tail) = rest.as_chunks::<8>();
    // Each unaligned edge fits in a single partial word.
    Positions {
        front: SetBits {
            base: 0,
            word: flag_word(head),
        },
        words: body.iter().enumerate().map(move |(i, &bytes)| SetBits {
            base: head_len * 8 + i * 64,
            word: u64::from_le_bytes(bytes),
        }),
        back: SetBits {
            base: (bytes.len() - tail.len()) * 8,
            word: flag_word(tail),
        },
    }
}

fn fast_positions(bytes: &[u8]) -> impl DoubleEndedIterator<Item = usize> {
    #[cfg(target_pointer_width = "64")]
    {
        aligned_positions(bytes)
    }
    #[cfg(not(target_pointer_width = "64"))]
    {
        byte_positions(bytes)
    }
}

#[inline]
fn flag_word(chunk: &[u8]) -> u64 {
    if let Ok(word) = chunk.try_into() {
        return u64::from_le_bytes(word);
    }
    // Only partial words need zero padding.
    let mut bytes = [0; 8];
    bytes[..chunk.len()].copy_from_slice(chunk);
    u64::from_le_bytes(bytes)
}

/// Precomputed flags bitset as u64 words for repeated scans.
pub struct FlagsIndex {
    words: Vec<u64>,
}

impl FlagsIndex {
    /// Index at most the first `n` bits, ignoring any padding.
    pub fn build(bits: &[u8], n: usize) -> Self {
        let count = n.div_ceil(64);
        let mut words: Vec<_> = bits.chunks(8).take(count).map(flag_word).collect();
        let rem = n % 64;
        if rem != 0 && words.len() == count {
            words[count - 1] &= (1 << rem) - 1;
        }
        Self { words }
    }

    /// Iterate set positions in ascending order.
    pub fn iter_positions(&self) -> impl DoubleEndedIterator<Item = usize> {
        word_positions(self.words.iter().copied())
    }

    /// Iterate positions set in both indexes.
    pub fn iter_positions_and<'a>(
        &'a self,
        other: &'a FlagsIndex,
    ) -> impl DoubleEndedIterator<Item = usize> + 'a {
        word_positions(self.words.iter().zip(&other.words).map(|(a, b)| a & b))
    }
}

/// Force dictionary encoding for benchmarking or when the caller knows it helps.
///
/// # Panics
/// Panics if the row count or distinct name offsets exceed the wire or address limit.
pub fn encode_ncb_u64_str_bool_force_dict(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    u32::try_from(rows.len()).expect("NCB row count exceeds u32");
    let dict = build_name_dictionary(rows.iter().map(|row| row.1), rows.len(), 0, None)
        .expect("NCB dictionary offsets exceed u32");
    str_block(
        rows,
        IntegerColumn::ids(rows, Some(false)),
        EncodedStrNames::Dictionary(dict),
    )
    .expect("NCB row count or block length exceeds the wire or address limit")
    .encode(None)
}

/// Force fixed IDs and offsets-based names for benchmarking.
///
/// # Panics
/// Panics if the row count or plain name offsets exceed the wire or address limit.
pub fn encode_ncb_u64_str_bool_no_dict(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    let plain_len =
        plain_blob_bytes(rows.iter().map(|row| row.1)).expect("NCB name offsets exceed u32");
    str_block(
        rows,
        IntegerColumn::ids(rows, Some(false)),
        EncodedStrNames::Offsets(plain_len),
    )
    .expect("NCB row count or block length exceeds the wire or address limit")
    .encode(None)
}

/// Prefer delta IDs when their varints fit and save bytes, otherwise select automatically.
///
/// # Panics
/// Panics if no eligible layout can represent the row count and name offsets.
pub fn encode_ncb_u64_str_bool_delta(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    let plain_len = plain_blob_bytes(rows.iter().map(|row| row.1));
    let ids = IntegerColumn::ids(rows, None);
    if ids.delta
        && let Some(len) = plain_len
        && let Some(block) = str_block(rows, ids, EncodedStrNames::Offsets(len))
    {
        return block.encode(None);
    }
    plan_str(rows, plain_len)
        .expect("NCB row count or name offsets exceed the wire or address limit")
        .encode(None)
}

/// Unpadded size and encoding of one integer column.
#[derive(Clone, Copy)]
struct IntegerColumn {
    len: u64,
    delta: bool,
}

impl IntegerColumn {
    fn ids(rows: &[impl ColumnRow], force: Option<bool>) -> Self {
        Self::plan(
            rows.iter().map(|row| i128::from(row.id())),
            rows.len(),
            8,
            force,
        )
    }

    fn values(values: impl Iterator<Item = u32>, count: usize, force: Option<bool>) -> Self {
        Self::plan(values.map(i128::from), count, 4, force)
    }

    // A forced delta column may grow, but each difference must still fit i64.
    // Automatic selection keeps fixed width on ties, including empty columns.
    fn plan(
        mut values: impl Iterator<Item = i128>,
        count: usize,
        width: u64,
        force: Option<bool>,
    ) -> Self {
        let fixed = Self {
            len: width * count as u64,
            delta: false,
        };
        if force == Some(false) || (force.is_none() && count < 2) {
            return fixed;
        }
        let Some(mut previous) = values.next() else {
            return Self {
                len: 0,
                delta: true,
            };
        };
        let mut len = width;
        for value in values {
            let Ok(gap) = i64::try_from(value - previous) else {
                return fixed;
            };
            len += core::varint_encoded_len(zigzag_encode(gap)) as u64;
            if force.is_none() && len >= fixed.len {
                return fixed;
            }
            previous = value;
        }
        Self { len, delta: true }
    }
}

fn str_block(
    rows: &[(u64, &str, bool)],
    ids: IntegerColumn,
    names: EncodedStrNames<'_>,
) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let n = u32::try_from(rows.len()).ok()?;
    let desc = match &names {
        EncodedStrNames::Dictionary(_) => DESC_U64_DICT_STR_BOOL,
        EncodedStrNames::Offsets(_) if ids.delta => DESC_U64_DELTA_STR_BOOL,
        EncodedStrNames::Offsets(_) => DESC_U64_STR_BOOL,
    };
    let capacity = block_len(n, ids.len.next_multiple_of(4) + names.byte_len(rows.len()))?;
    Some(plan_block(rows, desc, ids.delta, capacity, move |sink| {
        names.write_to(sink, rows.iter().map(|row| row.1));
    }))
}

fn field_ids<T: AsRef<[u8]> + ?Sized>(
    rows: &[(u64, &T, bool)],
    h: core::heuristics::Heuristics,
) -> IntegerColumn {
    let allow = h.combo_enable_id_delta
        && rows.len() >= h.combo_id_delta_min_rows
        && (rows.len() > h.combo_no_delta_small_n_if_empty
            || rows.iter().all(|row| !row.1.as_ref().is_empty()));
    IntegerColumn::ids(rows, (!allow).then_some(false))
}

// Both row shapes start with the ID and end with the flag. The columns
// between them have their own layout and alignment rules.
pub(super) trait ColumnRow {
    fn id(&self) -> u64;
    fn flag(&self) -> bool;
}

impl<T> ColumnRow for (u64, T, bool) {
    fn id(&self) -> u64 {
        self.0
    }
    fn flag(&self) -> bool {
        self.2
    }
}

impl<T> ColumnRow for (u64, T, u32, bool) {
    fn id(&self) -> u64 {
        self.0
    }
    fn flag(&self) -> bool {
        self.3
    }
}

// Each block surrounds its columns with a padded header and trailing flags.
// Keep the arithmetic wide until we know the Vec can address the whole block.
fn block_len(count: u32, columns: u64) -> Option<usize> {
    let len = 8 + columns + u64::from(count.div_ceil(8));
    Some(isize::try_from(len).ok()? as usize)
}

fn plan_block(
    rows: &[impl ColumnRow],
    descriptor: u8,
    delta_ids: bool,
    len: usize,
    write_columns: impl FnOnce(&mut ByteSink),
) -> NcbBlock<impl FnOnce(&mut ByteSink)> {
    let count = u32::try_from(rows.len()).expect("NCB row count exceeds u32");
    NcbBlock {
        len,
        write: move |sink: &mut ByteSink| {
            sink.write_u32_le(count);
            sink.write_u8(descriptor);
            sink.align_to(8);
            if delta_ids && let Some((first, rest)) = rows.split_first() {
                sink.write_u64_le(first.id());
                let mut previous = i128::from(first.id());
                for row in rest {
                    let id = i128::from(row.id());
                    let delta = i64::try_from(id - previous).expect("checked NCB ID delta");
                    sink.write_var_u64(zigzag_encode(delta));
                    previous = id;
                }
            } else {
                for row in rows {
                    sink.write_u64_le(row.id());
                }
            }
            write_columns(sink);
            write_bitmap(sink, rows.iter().map(ColumnRow::flag));
        },
    }
}

// Pack directly into the destination. The unused high bits of the final
// byte stay zero for both flags and optional-field presence.
fn write_bitmap(sink: &mut ByteSink, bits: impl ExactSizeIterator<Item = bool>) {
    let partial = !bits.len().is_multiple_of(8);
    let mut byte = 0;
    for (i, bit) in bits.enumerate() {
        byte |= u8::from(bit) << (i % 8);
        if i % 8 == 7 {
            sink.write_u8(byte);
            byte = 0;
        }
    }
    if partial {
        sink.write_u8(byte);
    }
}

fn write_u32_values(sink: &mut ByteSink, mut values: impl Iterator<Item = u32>, delta: bool) {
    sink.align_to(4);
    if delta {
        let Some(first) = values.next() else { return };
        sink.write_u32_le(first);
        let mut previous = i64::from(first);
        for value in values {
            let current = i64::from(value);
            sink.write_var_u64(zigzag_encode(current - previous));
            previous = current;
        }
    } else {
        for value in values {
            sink.write_u32_le(value);
        }
    }
}

// ===== Option column support (presence bitset + dense values) =====

/// Maximum number of rows allowed when constructing presence/tag caches.
///
/// Caches materialize cumulative counts to ensure O(1) lookups. Extremely large
/// row counts can lead to unbounded allocations when decoding malicious
/// payloads, so we reject inputs that exceed this threshold.
pub const MAX_CACHE_ROWS: usize = 1 << 20; // 1,048,576 rows (~256 MiB worst-case blobs)

// Check before expanding deltas or scanning the presence or tag column.
fn check_cache_rows(rows: usize, reason: &'static str) -> Result<(), Error> {
    if rows > MAX_CACHE_ROWS {
        telemetry::record_cache_reject(rows);
        return Err(Error::UnsupportedFeature(reason));
    }
    Ok(())
}

/// Rank cache over a packed bitset with 256-row chunks.
/// Stores the number of set bits before each chunk start to allow O(1) row→dense index.
struct Rank256Cache<'a> {
    n: usize,
    bits: &'a [u8],
    chunks: Vec<u32>,
}

impl<'a> Rank256Cache<'a> {
    const CHUNK_WORDS: usize = 256 / 64;
    const CHUNK_BYTES: usize = Self::CHUNK_WORDS * 8;

    fn build(bits: &'a [u8], n: usize) -> Result<Self, Error> {
        let mut chunks = core::try_decode_exact_vec(bits.len().div_ceil(Self::CHUNK_BYTES))?;
        let mut present = 0;
        for chunk in bits.chunks(Self::CHUNK_BYTES) {
            chunks.push(present);
            present += chunk.iter().map(|b| b.count_ones()).sum::<u32>();
        }
        telemetry::record_cache_build(n);
        Ok(Self { n, bits, chunks })
    }

    #[inline]
    fn dense_index(&self, i: usize) -> Option<usize> {
        if i >= self.n || !bit_at(self.bits, i) {
            return None;
        }
        Some(self.present_rank(i))
    }

    /// Count earlier set bits for a row known to be present.
    fn present_rank(&self, i: usize) -> usize {
        // At most three complete words precede the row within a chunk.
        // Only the last word of the entire bitmap can need zero padding.
        let (words, tail) = self.bits.as_chunks::<8>();
        let index = i / 64;
        let chunk = index / Self::CHUNK_WORDS;
        let word = words
            .get(index)
            .map_or_else(|| flag_word(tail), |&w| u64::from_le_bytes(w));
        let lower = word & ((1 << (i % 64)) - 1);
        let count = words[chunk * Self::CHUNK_WORDS..index]
            .iter()
            .map(|&w| u64::from_le_bytes(w).count_ones())
            .sum::<u32>();
        (self.chunks[chunk] + count + lower.count_ones()) as usize
    }
}

/// Borrowed view over an optional `&str` column encoded as presence bitset + dense offsets/data.
pub struct OptStrColView<'a> {
    rank: Rank256Cache<'a>,
    /// Offsets (len = present+1) and blob backing string data.
    offs_bytes: &'a [u8],
    blob: &'a str,
}

impl<'a> OptStrColView<'a> {
    fn from_parts(
        n: usize,
        presence: &'a [u8],
        offs_bytes: &'a [u8],
        data: &'a [u8],
    ) -> Result<Self, Error> {
        let blob = validated_name_blob(offs_bytes, data)?;
        let rank = Rank256Cache::build(presence, n)?;
        Ok(Self {
            rank,
            offs_bytes,
            blob,
        })
    }

    /// Number of logical rows (including None entries).
    pub fn len(&self) -> usize {
        self.rank.n
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Get the optional string at row `i` as a borrowed `&str`.
    #[inline]
    pub fn get(&self, i: usize) -> Result<Option<&'a str>, Error> {
        Ok(self
            .rank
            .dense_index(i)
            .map(|k| &self.blob[field_range(self.offs_bytes, k)]))
    }
}

// Optional columns use the same encoding on their own and after an ID column.
// The bitmap padding is relative to the column, even after unaligned deltas.
trait OptionalValue: Copy {
    const FIXED_IDS: u8;
    const DELTA_IDS: u8;
    fn dense_size(values: impl Iterator<Item = Self>) -> Option<(usize, u64)>;
    fn write_dense(sink: &mut ByteSink, values: impl Iterator<Item = Self> + Clone);
}

impl OptionalValue for &str {
    const FIXED_IDS: u8 = DESC_U64_OPTSTR_BOOL;
    const DELTA_IDS: u8 = DESC_U64_DELTA_OPTSTR_BOOL;

    fn dense_size(values: impl Iterator<Item = Self>) -> Option<(usize, u64)> {
        let mut count = 0;
        let blob = plain_blob_bytes(values.inspect(|_| count += 1))?;
        Some((count, 4 * (count as u64 + 1) + u64::from(blob)))
    }

    fn write_dense(sink: &mut ByteSink, values: impl Iterator<Item = Self> + Clone) {
        write_offset_blobs(sink, values.map(str::as_bytes));
    }
}

impl OptionalValue for u32 {
    const FIXED_IDS: u8 = DESC_U64_OPTU32_BOOL;
    const DELTA_IDS: u8 = DESC_U64_DELTA_OPTU32_BOOL;

    fn dense_size(values: impl Iterator<Item = Self>) -> Option<(usize, u64)> {
        let count = values.count();
        Some((count, 4 * count as u64))
    }

    fn write_dense(sink: &mut ByteSink, values: impl Iterator<Item = Self> + Clone) {
        for value in values {
            sink.write_u32_le(value);
        }
    }
}

fn write_optional<T: OptionalValue>(
    sink: &mut ByteSink,
    values: impl ExactSizeIterator<Item = Option<T>> + Clone,
) {
    let bytes = values.len().div_ceil(8);
    write_bitmap(sink, values.clone().map(|v| v.is_some()));
    sink.write_bytes(&[0; 3][..bytes.next_multiple_of(4) - bytes]);
    T::write_dense(sink, values.flatten());
}

fn encode_optional_column<T: OptionalValue>(values: &[Option<T>]) -> (Vec<u8>, usize) {
    let (present, dense) = T::dense_size(values.iter().copied().flatten())
        .expect("optional string offsets exceed u32");
    let bytes = values.len().div_ceil(8).next_multiple_of(4) as u64 + dense;
    let capacity = isize::try_from(bytes).expect("optional column exceeds address limit") as usize;
    let mut sink = ByteSink::with_capacity(capacity);
    write_optional(&mut sink, values.iter().copied());
    (sink.into_inner(), present)
}

fn plan_optional_rows<T: OptionalValue>(
    rows: &[(u64, Option<T>, bool)],
) -> Option<NcbBlock<impl FnOnce(&mut ByteSink)>> {
    let count = u32::try_from(rows.len()).ok()?;
    let values = rows.iter().map(|row| row.1);
    let (_, dense) = T::dense_size(values.clone().flatten())?;
    let ids = IntegerColumn::ids(rows, None);
    let descriptor = if ids.delta {
        T::DELTA_IDS
    } else {
        T::FIXED_IDS
    };
    // The presence bitmap aligns relative to its own start.
    let presence = u64::from(count.div_ceil(8)).next_multiple_of(4);
    let capacity = block_len(count, ids.len + presence + dense)?;
    Some(plan_block(
        rows,
        descriptor,
        ids.delta,
        capacity,
        move |sink| {
            write_optional(sink, values);
        },
    ))
}

/// Encode an optional string column into presence bitset + dense offsets/blob.
/// Returns the encoded bytes and the count of present rows.
///
/// # Panics
/// Panics if the combined string bytes exceed the u32 offset limit.
pub fn encode_opt_str_column(values: &[Option<&str>]) -> (Vec<u8>, usize) {
    encode_optional_column(values)
}

/// Construct a borrowed optional string column view from `bytes`.
/// Layout: [bitset ceil(n/8)] [pad→4] [u32 offs; present+1] [utf8 blob]
pub fn view_opt_str_column(bytes: &[u8], n_rows: usize) -> Result<OptStrColView<'_>, Error> {
    let mut reader = ColumnReader::standalone(bytes, n_rows)?;
    let (presence, present) = reader.presence()?;
    let (offsets, blob) = reader.name_data(present)?;
    reader.finish()?;
    OptStrColView::from_parts(n_rows, presence, offsets, blob)
}

/// Borrowed view over an optional `u32` column encoded as presence bitset + dense u32 values.
pub struct OptU32ColView<'a> {
    rank: Rank256Cache<'a>,
    vals_bytes: &'a [u8],
}

impl OptU32ColView<'_> {
    pub fn len(&self) -> usize {
        self.rank.n
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    #[inline]
    pub fn get(&self, i: usize) -> Option<u32> {
        self.rank
            .dense_index(i)
            .map(|k| read_u32_at(self.vals_bytes, k))
    }
}

/// Encode an optional u32 column: [bitset ceil(n/8)] [pad→4] [u32; present]
pub fn encode_opt_u32_column(values: &[Option<u32>]) -> (Vec<u8>, usize) {
    encode_optional_column(values)
}

/// View an optional u32 column from bytes and logical row count.
pub fn view_opt_u32_column(bytes: &[u8], n_rows: usize) -> Result<OptU32ColView<'_>, Error> {
    let mut reader = ColumnReader::standalone(bytes, n_rows)?;
    let (presence, vals_bytes) = reader.optional_values()?;
    reader.finish()?;
    Ok(OptU32ColView {
        rank: Rank256Cache::build(presence, n_rows)?,
        vals_bytes,
    })
}

// ===== Enum column support: BenchEnum(Name(String)|Code(u32)) rows =====

/// One bit per Name row, plus the number of names in preceding words.
/// Code rows are the complement within the validated row count.
struct TagWord {
    names: u64,
    names_before: usize,
}

struct TagsView<'a> {
    tags: &'a [u8],
    words: Vec<TagWord>,
    name_count: usize,
}

impl<'a> TagsView<'a> {
    fn build(tags: &'a [u8]) -> Result<(Self, usize), Error> {
        let n = tags.len();
        let mut words = core::try_decode_exact_vec(n.div_ceil(64))?;
        let mut name_count = 0;
        for chunk in tags.chunks(64) {
            let mut names = 0u64;
            for (bit, &tag) in chunk.iter().enumerate() {
                names |= u64::from(tag == TAG_NAME) << bit;
            }
            words.push(TagWord {
                names,
                names_before: name_count,
            });
            name_count += names.count_ones() as usize;
        }
        telemetry::record_cache_build(n);
        let index = Self {
            tags,
            words,
            name_count,
        };
        Ok((index, name_count))
    }

    #[inline]
    fn tag(&self, i: usize) -> u8 {
        self.tags[i]
    }

    #[inline]
    fn dense_index_of(&self, i: usize, tag: u8) -> usize {
        let word = &self.words[i / 64];
        let preceding = (1u64 << (i % 64)) - 1;
        let names = word.names_before + (word.names & preceding).count_ones() as usize;
        if tag == TAG_NAME { names } else { i - names }
    }
}

/// View over an NCB `(u64, enum(Name(String)|Code(u32)), bool)` block.
pub struct NcbU64EnumBoolView<'a> {
    ids: Words<'a, 8>,
    tags: TagsView<'a>,
    // Name subcolumn (either offsets-based or dict-coded)
    names: NameColumn<'a>,
    // Code subcolumn
    codes: Words<'a, 4>,
    // Flags
    bits: &'a [u8],
}

impl<'a> NcbU64EnumBoolView<'a> {
    ncb_view_accessors!();

    /// Access tag for row `i` (0=Name,1=Code).
    pub fn tag(&self, i: usize) -> u8 {
        self.tags.tag(i)
    }
    /// Access payload variant for row `i` without allocation.
    pub fn payload(&self, i: usize) -> Result<EnumBorrow<'a>, Error> {
        let tag = self.tags.tag(i);
        let k = self.tags.dense_index_of(i, tag);
        match tag {
            TAG_NAME => Ok(EnumBorrow::Name(self.names.name(k))),
            TAG_CODE => Ok(EnumBorrow::Code(u32::from_le_bytes(self.codes[k]))),
            other => Err(Error::invalid_tag("projecting enum payload variant", other)),
        }
    }
    /// Project raw tags slice for projection-only scans.
    pub fn tags_slice(&self) -> &'a [u8] {
        self.tags.tags
    }
    /// Return IDs when the encoded column can be borrowed directly as native integers.
    pub fn ids_slice(&self) -> Option<&'a [u64]> {
        native_ids(&self.ids)
    }
    /// Count of `Name` variant rows.
    pub fn names_count(&self) -> usize {
        self.tags.name_count
    }
    /// Count of `Code` variant rows.
    pub fn codes_count(&self) -> usize {
        self.codes.len()
    }
    /// Access the K-th `Name` string in the `Name` subcolumn (zero-copy).
    pub fn name_k(&self, k: usize) -> Result<&'a str, Error> {
        self.names.get(k)
    }
    /// Access the K-th `Code` value in the `Code` subcolumn.
    pub fn code_k(&self, k: usize) -> Result<u32, Error> {
        if k >= self.codes_count() {
            return Err(Error::LengthMismatch);
        }
        Ok(u32::from_le_bytes(self.codes[k]))
    }
    /// Scan aligned words with partial words at the leading and trailing edges.
    pub fn iter_true_positions_popcount64_aligned(&self) -> impl DoubleEndedIterator<Item = usize> {
        aligned_positions(self.bits)
    }

    /// Scan packed flags one byte at a time.
    pub fn iter_true_positions_popcount(&self) -> impl DoubleEndedIterator<Item = usize> {
        byte_positions(self.bits)
    }

    /// Select the flag scanner for the target pointer width.
    pub fn iter_true_positions_fast(&self) -> impl DoubleEndedIterator<Item = usize> {
        fast_positions(self.bits)
    }

    // The fast scan checks the tag only at set positions. The indexed scan
    // intersects each flag word with the tag mask before visiting its rows.
    fn flagged_indices<const TAG: u8>(&self) -> impl DoubleEndedIterator<Item = usize> {
        self.iter_true_positions_fast()
            .filter(|&i| self.tag(i) == TAG)
            .map(|i| self.tags.dense_index_of(i, TAG))
    }

    fn tagged_words(
        &self,
        tag: u8,
    ) -> impl DoubleEndedIterator<Item = u64> + ExactSizeIterator + Clone {
        self.bits
            .chunks(8)
            .zip(&self.tags.words)
            .map(move |(flags, tags)| {
                // Validated flag padding clears unused bits of the complement.
                let mask = if tag == TAG_NAME {
                    tags.names
                } else {
                    !tags.names
                };
                flag_word(flags) & mask
            })
    }

    fn indexed_indices(&self, tag: u8) -> impl DoubleEndedIterator<Item = usize> {
        word_positions(self.tagged_words(tag)).map(move |i| self.tags.dense_index_of(i, tag))
    }

    /// Borrow flagged names. Use `.rev()` to scan backward without allocating.
    pub fn iter_names_flag_true_fast(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.flagged_indices::<TAG_NAME>()
            .map(|k| self.names.name(k))
    }

    /// Own the flagged names in reverse order so the view and input can be dropped.
    pub fn iter_names_flag_true_fast_rev(&self) -> std::vec::IntoIter<String> {
        owned_reverse(self.tagged_words(TAG_NAME), |i| {
            self.names
                .name(self.tags.dense_index_of(i, TAG_NAME))
                .to_owned()
        })
    }

    /// Borrow flagged names by intersecting flags with the name mask.
    pub fn iter_names_flag_true_indexed(&self) -> impl DoubleEndedIterator<Item = &'a str> {
        self.indexed_indices(TAG_NAME).map(|k| self.names.name(k))
    }

    /// Scan flagged codes. Use `.rev()` to scan backward without allocating.
    pub fn iter_codes_flag_true_fast(&self) -> impl DoubleEndedIterator<Item = u32> {
        self.flagged_indices::<TAG_CODE>()
            .map(|k| u32::from_le_bytes(self.codes[k]))
    }

    /// Own the flagged codes in reverse order, independent of the view.
    pub fn iter_codes_flag_true_fast_rev(&self) -> std::vec::IntoIter<u32> {
        owned_reverse(self.tagged_words(TAG_CODE), |i| {
            u32::from_le_bytes(self.codes[self.tags.dense_index_of(i, TAG_CODE)])
        })
    }

    /// Scan flagged codes by intersecting flags with the code mask.
    pub fn iter_codes_flag_true_indexed(&self) -> impl DoubleEndedIterator<Item = u32> {
        self.indexed_indices(TAG_CODE)
            .map(|k| u32::from_le_bytes(self.codes[k]))
    }

    /// Scan flagged IDs. Use `.rev()` to scan backward without allocating.
    pub fn iter_ids_flag_true_fast(&self) -> impl DoubleEndedIterator<Item = u64> {
        self.iter_true_positions_fast().map(|i| self.id(i))
    }

    /// Own the flagged IDs in reverse order, independent of the view.
    pub fn iter_ids_flag_true_fast_rev(&self) -> std::vec::IntoIter<u64> {
        owned_reverse(self.bits.chunks(8).map(flag_word), |i| self.id(i))
    }

    /// Borrow names in dense name-column order.
    pub fn iter_names_dense(&self) -> impl DoubleEndedIterator<Item = &'a str> + ExactSizeIterator {
        self.names.iter()
    }

    /// Scan codes in dense code-column order.
    pub fn iter_codes_dense(&self) -> impl DoubleEndedIterator<Item = u32> + ExactSizeIterator {
        self.codes.iter().copied().map(u32::from_le_bytes)
    }

    /// Visit rows without copying their fields.
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = EnumRowRef<'_>> + ExactSizeIterator {
        (0..self.len()).map(|idx| EnumRowRef { view: self, idx })
    }
}

// Count the selected bits one word at a time to reserve the exact output
// before copying any values. Borrowed scans never need this buffer.
fn owned_reverse<T>(
    words: impl DoubleEndedIterator<Item = u64> + ExactSizeIterator + Clone,
    project: impl FnMut(usize) -> T,
) -> std::vec::IntoIter<T> {
    let count = words.clone().map(|word| word.count_ones() as usize).sum();
    let mut values = Vec::with_capacity(count);
    values.extend(word_positions(words).rev().map(project));
    values.into_iter()
}

/// Convenient row ref for the enum view.
pub struct EnumRowRef<'a> {
    view: &'a NcbU64EnumBoolView<'a>,
    idx: usize,
}

impl<'a> EnumRowRef<'a> {
    pub fn id(&self) -> u64 {
        self.view.id(self.idx)
    }
    pub fn tag(&self) -> u8 {
        self.view.tag(self.idx)
    }
    pub fn payload(&self) -> Result<EnumBorrow<'a>, Error> {
        self.view.payload(self.idx)
    }
    pub fn flag(&self) -> bool {
        self.view.flag(self.idx)
    }
}
/// Encode an enum-heavy dataset into NCB.
///
/// The row count and descriptor precede eight-byte-aligned IDs. One tag per
/// row follows the IDs. The dense name and code columns each start on a
/// four-byte boundary. Names use offsets or a dictionary. IDs and codes
/// can independently use ZigZag deltas. A packed flag bitset ends the block.
///
/// # Panics
/// Panics if the row count or the name offsets for the requested layout exceed `u32`.
pub fn encode_ncb_u64_enum_bool(
    rows: &[(u64, EnumBorrow<'_>, bool)],
    use_delta_ids: bool,
    use_name_dict: bool,
    use_code_delta: bool,
) -> Vec<u8> {
    plan_enum_columns(
        rows,
        Some(use_delta_ids),
        Some(use_name_dict),
        Some(use_code_delta),
    )
    .expect("NCB row count or name offsets exceed u32")
    .block
    .encode(None)
}

struct EnumColumns<W> {
    block: NcbBlock<W>,
    plain_overflow: bool,
}

fn plan_enum_columns(
    rows: &[(u64, EnumBorrow<'_>, bool)],
    force_id_delta: Option<bool>,
    force_name_dict: Option<bool>,
    force_code_delta: Option<bool>,
) -> Option<EnumColumns<impl FnOnce(&mut ByteSink)>> {
    let count = u32::try_from(rows.len()).ok()?;
    let names = rows.iter().filter_map(|row| match row.1 {
        EnumBorrow::Name(name) => Some(name),
        EnumBorrow::Code(_) => None,
    });
    let codes = rows.iter().filter_map(|row| match row.1 {
        EnumBorrow::Name(_) => None,
        EnumBorrow::Code(value) => Some(value),
    });
    let name_count = names.clone().count();
    let code_count = rows.len() - name_count;
    // Do not rescan a homogeneous batch for a variant known to be absent.
    let names = names.take(name_count);
    let codes = codes.take(code_count);
    let ids = IntegerColumn::ids(rows, force_id_delta);
    let values = IntegerColumn::values(codes.clone(), code_count, force_code_delta);
    let plain_blob_len = plain_blob_bytes(names.clone());
    let dictionary = if force_name_dict == Some(false) {
        None
    } else {
        let limit = plain_blob_len
            .filter(|_| force_name_dict.is_none())
            .map(|len| len.div_ceil(4) as usize);
        build_name_dictionary(names.clone(), name_count, 0, limit)
    };
    let desc = ENUM_DESCRIPTORS.encode(ids.delta, values.delta, dictionary.is_some());
    let name_column = EncodedStrNames::select(dictionary, plain_blob_len)?;
    // Tags follow the last ID immediately. Only the name and code columns align.
    let columns = (ids.len + u64::from(count)).next_multiple_of(4)
        + name_column.byte_len(name_count).next_multiple_of(4)
        + values.len;
    let capacity = block_len(count, columns)?;
    let block = plan_block(rows, desc, ids.delta, capacity, move |sink| {
        for (_, variant, _) in rows {
            sink.write_u8(match variant {
                EnumBorrow::Name(_) => TAG_NAME,
                EnumBorrow::Code(_) => TAG_CODE,
            });
        }
        name_column.write_to(sink, names);
        write_u32_values(sink, codes, values.delta);
    });
    Some(EnumColumns {
        block,
        plain_overflow: plain_blob_len.is_none(),
    })
}

// Sequential readers keep the validated tags as a slice. Indexed readers
// build their cache after tag validation and before decoding either variant.
struct EnumRows<'a, Tags> {
    ids: Words<'a, 8>,
    tags: Tags,
    names: NameColumn<'a>,
    codes: Words<'a, 4>,
    bits: &'a [u8],
}

fn read_enum_rows<'a, Tags>(
    bytes: &'a [u8],
    prepare_tags: impl FnOnce(&'a [u8]) -> Result<(Tags, usize), Error>,
) -> Result<EnumRows<'a, Tags>, Error> {
    let (mut reader, desc) = ColumnReader::block(bytes)?;
    let (is_delta, code_delta, dictionary) = ENUM_DESCRIPTORS
        .decode(desc)
        .ok_or_else(|| Error::Message("invalid enum NCB descriptor".into()))?;
    check_cache_rows(reader.rows, "enum tag cache rows limit")?;
    let ids = reader.ids(is_delta)?;

    let tags = reader.take(reader.rows)?;
    for &tag in tags {
        if tag != TAG_NAME && tag != TAG_CODE {
            return Err(Error::invalid_tag("validating enum tags column", tag));
        }
    }
    let (tags, name_count) = prepare_tags(tags)?;
    let names = reader.names(name_count, dictionary.then_some(CheckCodes::OnRead))?;
    let codes = reader.values(reader.rows - name_count, code_delta)?;
    let bits = reader.flags()?;

    Ok(EnumRows {
        ids,
        tags,
        names,
        codes,
        bits,
    })
}

/// Parse a byte slice into an enum NCB view.
pub fn view_ncb_u64_enum_bool(bytes: &[u8]) -> Result<NcbU64EnumBoolView<'_>, Error> {
    let EnumRows {
        ids,
        tags,
        names,
        codes,
        bits,
    } = read_enum_rows(bytes, TagsView::build)?;
    Ok(NcbU64EnumBoolView {
        ids,
        tags,
        names,
        codes,
        bits,
    })
}
