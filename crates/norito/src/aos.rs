//! Array-of-Structs (AoS) bodies for Norito's adaptive row encoding.
//!
//! Owned decoders consume an exact body, using fixed chunks for integer
//! rows and a bounds-checked cursor for variable-width rows. Views read the
//! declared rows from a prefix and validate each string when accessed.
//!
//! Format
//! - Standard bodies start with `[len][ver]`. Enum bodies omit the version byte.
//!   Both layouts use the active length encoding for `len` (`COMPACT_LEN`
//!   varints when enabled, fixed u64 otherwise). The low nibble of `ver`
//!   carries the version number (currently `0x1`) and the high nibble must be zero.
//! - After the header, rows are laid out sequentially without padding.
//! - Length prefixes for AoS bodies honor the active decode/layout flags so
//!   embedded AoS payloads stay consistent with their parent Norito header.
//!
//! Notes
//! - These helpers are intentionally `pub` so tests and other crates can use
//!   them for building/inspecting AoS bodies in isolation when needed.
use crate::{
    columnar::{ColumnRow, EnumBorrow, RowEnumOwned, TAG_CODE, TAG_NAME},
    core::{self, Error},
};

/// Owned decoders require an exact body and report truncation offsets.
/// Views consume a prefix and report plain length errors for short rows.
enum ReadMode {
    Owned,
    View,
}

/// A row cursor over the original body, including its header in error offsets.
pub(crate) struct Cursor<'a> {
    body: &'a [u8],
    offset: usize,
    flags: u8,
    mode: ReadMode,
}

impl<'a> Cursor<'a> {
    fn new(body: &'a [u8], offset: usize, mode: ReadMode) -> Self {
        Self {
            body,
            offset,
            flags: core::effective_layout_flags(),
            mode,
        }
    }

    fn mismatch(&self, context: &'static str, required: usize) -> Error {
        match self.mode {
            ReadMode::Owned => Error::length_mismatch_detail(
                context,
                self.offset,
                required,
                self.body.len().saturating_sub(self.offset),
            ),
            ReadMode::View => Error::LengthMismatch,
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| self.mismatch("advancing AoS cursor", len))?;
        let bytes = self
            .body
            .get(self.offset..end)
            .ok_or_else(|| self.mismatch("reading AoS slice", len))?;
        self.offset = end;
        Ok(bytes)
    }

    /// Consume one tag or flag.
    pub(crate) fn read_byte(&mut self) -> Result<u8, Error> {
        let byte = *self
            .body
            .get(self.offset)
            .ok_or_else(|| self.mismatch("reading AoS byte", 1))?;
        self.offset += 1;
        Ok(byte)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut bytes = [0; N];
        bytes.copy_from_slice(self.take(N)?);
        Ok(bytes)
    }

    /// Consume a little-endian value.
    pub(crate) fn read_u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.read_array()?))
    }

    /// Borrow a complete length-prefixed field after charging its declared length.
    pub(crate) fn read_bytes(&mut self) -> Result<&'a [u8], Error> {
        let (len, used) =
            core::read_len_from_slice_with_flags(&self.body[self.offset..], self.flags)?;
        self.offset += used;
        self.take(len)
    }

    fn read_string(&mut self) -> Result<String, Error> {
        let text = std::str::from_utf8(self.read_bytes()?).map_err(|_| Error::InvalidUtf8)?;
        core::try_copy_string_for_decode(text)
    }

    /// Views interpret any nonzero presence byte as set. Owned decoding
    /// requires a canonical discriminant.
    pub(crate) fn read_option<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        match self.read_byte()? {
            0 => Ok(None),
            tag if tag == 1 || matches!(self.mode, ReadMode::View) => read(self).map(Some),
            tag => Err(Error::invalid_tag("decoding AoS option discriminant", tag)),
        }
    }

    fn finish(self) -> Result<(), Error> {
        if matches!(self.mode, ReadMode::Owned) && self.offset != self.body.len() {
            return Err(self.mismatch("unexpected trailing AoS bytes", 0));
        }
        Ok(())
    }
}

fn read_rows<'a, T, Row>(
    body: &'a [u8],
    (count, offset): (usize, usize),
    mode: ReadMode,
    mut read_value: impl FnMut(&mut Cursor<'a>) -> Result<T, Error>,
    mut assemble: impl FnMut(u64, T, bool) -> Row,
) -> Result<Vec<Row>, Error> {
    let mut cursor = Cursor::new(body, offset, mode);
    let mut rows = core::try_decode_exact_vec(count)?;
    for _ in 0..count {
        let id = u64::from_le_bytes(cursor.read_array()?);
        let value = read_value(&mut cursor)?;
        let flag = cursor.read_byte()? != 0;
        rows.push(assemble(id, value, flag));
    }
    cursor.finish()?;
    Ok(rows)
}

/// Read rows after a header validated by `read_len_and_ver` or `read_enum_len`.
pub(crate) fn view_rows<'a, T, Row>(
    body: &'a [u8],
    header: (usize, usize),
    read_value: impl FnMut(&mut Cursor<'a>) -> Result<T, Error>,
    assemble: impl FnMut(u64, T, bool) -> Row,
) -> Result<Vec<Row>, Error> {
    read_rows(body, header, ReadMode::View, read_value, assemble)
}

fn decode_rows<'a, T>(
    body: &'a [u8],
    header: (usize, usize),
    read_value: impl FnMut(&mut Cursor<'a>) -> Result<T, Error>,
) -> Result<Vec<(u64, T, bool)>, Error> {
    read_rows(
        body,
        header,
        ReadMode::Owned,
        read_value,
        |id, value, flag| (id, value, flag),
    )
}

// Between the ID and the flag a row can carry a discriminant, a prefixed
// byte field, and a little-endian integer, always in that order.
#[derive(Default)]
pub(super) struct Fields<'a> {
    tag: Option<u8>,
    bytes: Option<&'a [u8]>,
    number: Option<u32>,
}

pub(super) trait Row: ColumnRow {
    const VERSION: Option<u8> = Some(AOS_FORMAT_VERSION);
    fn fields(&self) -> Fields<'_>;
}

impl Row for (u64, u32, bool) {
    fn fields(&self) -> Fields<'_> {
        Fields {
            number: Some(self.1),
            ..Fields::default()
        }
    }
}

impl<T: AsRef<[u8]> + ?Sized> Row for (u64, &T, bool) {
    fn fields(&self) -> Fields<'_> {
        Fields {
            bytes: Some(self.1.as_ref()),
            ..Fields::default()
        }
    }
}

impl<T: AsRef<[u8]> + ?Sized> Row for (u64, &T, u32, bool) {
    fn fields(&self) -> Fields<'_> {
        Fields {
            bytes: Some(self.1.as_ref()),
            number: Some(self.2),
            tag: None,
        }
    }
}

impl Row for (u64, Option<u32>, bool) {
    fn fields(&self) -> Fields<'_> {
        Fields {
            tag: Some(u8::from(self.1.is_some())),
            number: self.1,
            bytes: None,
        }
    }
}

impl Row for (u64, Option<&str>, bool) {
    fn fields(&self) -> Fields<'_> {
        Fields {
            tag: Some(u8::from(self.1.is_some())),
            bytes: self.1.map(str::as_bytes),
            number: None,
        }
    }
}

impl Row for (u64, EnumBorrow<'_>, bool) {
    const VERSION: Option<u8> = None;

    fn fields(&self) -> Fields<'_> {
        match self.1 {
            EnumBorrow::Name(name) => Fields {
                tag: Some(TAG_NAME),
                bytes: Some(name.as_bytes()),
                number: None,
            },
            EnumBorrow::Code(code) => Fields {
                tag: Some(TAG_CODE),
                number: Some(code),
                bytes: None,
            },
        }
    }
}

pub(super) fn body_len<R: Row>(rows: &[R], flags: u8) -> usize {
    let header =
        core::len_prefix_len_with_flags(rows.len(), flags) + usize::from(R::VERSION.is_some());
    rows.iter()
        .try_fold(header, |total, row| {
            let Fields { tag, bytes, number } = row.fields();
            let fixed = 8 + usize::from(tag.is_some()) + 4 * usize::from(number.is_some()) + 1;
            let total = total.checked_add(fixed)?;
            match bytes {
                Some(data) => total
                    .checked_add(core::len_prefix_len_with_flags(data.len(), flags))?
                    .checked_add(data.len()),
                None => Some(total),
            }
        })
        .expect("AoS row body exceeds addressable length")
}

pub(super) fn encode_rows(rows: &[impl Row], tag: Option<u8>) -> Vec<u8> {
    let flags = core::effective_layout_flags();
    write_rows(rows, flags, body_len(rows, flags), tag)
}

pub(super) fn write_rows<R: Row>(
    rows: &[R],
    flags: u8,
    capacity: usize,
    tag: Option<u8>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(capacity + usize::from(tag.is_some()));
    if let Some(tag) = tag {
        out.push(tag);
    }
    let compact = core::compact_len_enabled_for_flags(flags);
    core::write_len_to_vec_with_flags(&mut out, rows.len() as u64, flags);
    if let Some(version) = R::VERSION {
        out.push(version);
    }
    for row in rows {
        out.extend_from_slice(&row.id().to_le_bytes());
        let fields = row.fields();
        if let Some(tag) = fields.tag {
            out.push(tag);
        }
        if let Some(bytes) = fields.bytes {
            // The count prefix already recorded compact-length use for this body.
            if compact {
                core::write_varint_len_to_vec(&mut out, bytes.len() as u64);
            } else {
                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            }
            out.extend_from_slice(bytes);
        }
        if let Some(value) = fields.number {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(u8::from(row.flag()));
    }
    debug_assert!(out.len() <= capacity + usize::from(tag.is_some()));
    out
}

/// Version byte for ad‑hoc AoS bodies emitted by adaptive helpers.
///
/// The low nibble encodes the version of the AoS body layout, starting at 0x1.
/// High nibble is reserved (must be 0 for now).
pub const AOS_FORMAT_VERSION: u8 = 0x1;
const MIN_AOS_ROW_BYTES: usize = 10;

/// Write the count and version of a standard AoS body.
#[inline]
pub fn write_len_and_ver(buf: &mut Vec<u8>, n: usize) {
    // Length prefix honoring active layout flags, followed by a single
    // version byte (low nibble = 0x1, high nibble reserved 0).
    core::write_len_to_vec(buf, n as u64);
    buf.push(AOS_FORMAT_VERSION);
}
/// Read a standard AoS header, returning the count and the first row offset.
#[inline]
pub fn read_len_and_ver(body: &[u8]) -> Result<(usize, usize), Error> {
    let (count, offset) = core::read_sequence_len_from_slice(body)?;
    let mut cursor = Cursor::new(body, offset, ReadMode::Owned);
    let ver = cursor.read_byte()?;
    // Exact equality also rejects any reserved high bits.
    if ver != AOS_FORMAT_VERSION {
        return Err(Error::UnsupportedVersion {
            found: ver,
            expected: AOS_FORMAT_VERSION,
        });
    }
    if count > (body.len() - cursor.offset) / MIN_AOS_ROW_BYTES {
        return Err(Error::LengthMismatch);
    }
    Ok((count, cursor.offset))
}

// === (u64, u32, bool) ===
/// Encode AoS rows shaped as `(u64, u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_u32_bool(rows: &[(u64, u32, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, u32, bool)` from an ad-hoc body.
pub fn decode_rows_u64_u32_bool(body: &[u8]) -> Result<Vec<(u64, u32, bool)>, Error> {
    const WIDTH: usize = 8 + 4 + 1;
    let (count, offset) = read_len_and_ver(body)?;
    // Keep the budget check ahead of row errors, but allocate only for an exact body.
    core::reserve_decode_sequence_storage::<(u64, u32, bool)>(count)?;
    let (rows, tail) = body[offset..].as_chunks::<WIDTH>();
    if rows.len() != count || !tail.is_empty() {
        // Skip complete rows and report the first missing field or trailing byte.
        let end = offset + rows.len().min(count) * WIDTH;
        let mut cursor = Cursor::new(body, end, ReadMode::Owned);
        if rows.len() >= count {
            return Err(cursor.mismatch("unexpected trailing AoS bytes", 0));
        }
        cursor.take(8)?;
        cursor.take(4)?;
        return Err(cursor.mismatch("reading AoS byte", 1));
    }
    let mut out = core::try_exact_vec(count)?;
    out.extend(rows.iter().map(|row| {
        let (id, rest) = row.split_first_chunk::<8>().expect("complete AoS row ID");
        let value = rest.first_chunk::<4>().expect("complete AoS row value");
        (
            u64::from_le_bytes(*id),
            u32::from_le_bytes(*value),
            row[WIDTH - 1] != 0,
        )
    }));
    Ok(out)
}
// === (u64, bytes/str, bool) ===
/// Encode AoS rows shaped as `(u64, &[u8], bool)` into an ad-hoc body.
pub fn encode_rows_u64_bytes_bool(rows: &[(u64, &[u8], bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, Vec<u8>, bool)` from an ad-hoc body.
pub fn decode_rows_u64_bytes_bool(body: &[u8]) -> Result<Vec<(u64, Vec<u8>, bool)>, Error> {
    decode_field_rows(
        body,
        core::try_copy_bytes_for_decode,
        |id, data, _: [u8; 0], flag| (id, data, flag),
    )
}

// Plain string rows give structural and budget errors precedence over bad
// UTF-8. After the first invalid name keep reading and charging prefixes,
// but skip further validation and copying. No partial result can escape.
#[derive(Default)]
struct PlainNames {
    invalid_utf8: bool,
}

impl PlainNames {
    #[inline]
    fn copy(&mut self, bytes: &[u8]) -> Result<String, Error> {
        if !self.invalid_utf8 {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return core::try_copy_string_for_decode(text);
            }
            self.invalid_utf8 = true;
        }
        Ok(String::new())
    }

    fn finish<Row>(self, rows: Vec<Row>) -> Result<Vec<Row>, Error> {
        if self.invalid_utf8 {
            Err(Error::InvalidUtf8)
        } else {
            Ok(rows)
        }
    }
}

/// Encode AoS rows shaped as `(u64, &str, bool)` into an ad-hoc body.
pub fn encode_rows_u64_str_bool(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, String, bool)` from an ad-hoc body.
pub fn decode_rows_u64_str_bool(body: &[u8]) -> Result<Vec<(u64, String, bool)>, Error> {
    let mut names = PlainNames::default();
    let rows = decode_field_rows(
        body,
        |bytes| names.copy(bytes),
        |id, name, _: [u8; 0], flag| (id, name, flag),
    )?;
    names.finish(rows)
}
// === (u64, bytes/str, u32, bool) ===
/// Encode AoS rows shaped as `(u64, &[u8], u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_bytes_u32_bool(rows: &[(u64, &[u8], u32, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}

// Read a leading run of equal, one-byte compact lengths with a fixed row stride.
// Each complete row still admits its own declared length through the ordinary
// prefix reader. A different prefix or incomplete row stays with the cursor.
fn decode_equal_short_fields<T, Row, const EXTRA: usize>(
    rows: &[u8],
    count: usize,
    decoder: core::SliceRecordDecoder<'_>,
    out: &mut Vec<Row>,
    copy: &mut impl FnMut(&[u8]) -> Result<T, Error>,
    assemble: &impl Fn(u64, T, [u8; EXTRA], bool) -> Row,
) -> Result<usize, Error> {
    let Some(&length) = rows.get(8) else {
        return Ok(0);
    };
    let stride = 8 + 1 + usize::from(length) + EXTRA + 1;
    if length >= 128 || rows.get(stride + 8) != Some(&length) {
        return Ok(0);
    }
    let mut consumed = 0;
    for row in rows.chunks_exact(stride).take(count) {
        if row[8] != length {
            break;
        }
        let admitted = decoder.read_field_len(&row[8..9])?;
        debug_assert_eq!(admitted, (usize::from(length), 1));
        let (id, rest) = row.split_first_chunk::<8>().expect("complete AoS row ID");
        let (field, extra) = rest[1..rest.len() - 1]
            .split_last_chunk::<EXTRA>()
            .expect("complete AoS row suffix");
        out.push(assemble(
            u64::from_le_bytes(*id),
            copy(field)?,
            *extra,
            row[stride - 1] != 0,
        ));
        consumed += stride;
    }
    Ok(consumed)
}

// After the field, three-column rows have only the flag. Four-column
// rows have an extra little-endian u32 before it.
fn decode_field_rows<T, Row, const EXTRA: usize>(
    body: &[u8],
    mut copy: impl FnMut(&[u8]) -> Result<T, Error>,
    assemble: impl Fn(u64, T, [u8; EXTRA], bool) -> Row,
) -> Result<Vec<Row>, Error> {
    let (count, offset) = read_len_and_ver(body)?;
    let mut cursor = Cursor::new(body, offset, ReadMode::Owned);
    let mut out = core::try_decode_exact_vec(count)?;
    if count >= 2 && core::compact_len_enabled_for_flags(cursor.flags) {
        cursor.offset += core::with_slice_record_decoder(|decoder| {
            decode_equal_short_fields(
                &body[offset..],
                count,
                decoder,
                &mut out,
                &mut copy,
                &assemble,
            )
        })?;
    }
    for _ in out.len()..count {
        let id = u64::from_le_bytes(cursor.read_array()?);
        let field = copy(cursor.read_bytes()?)?;
        let extra = cursor.read_array()?;
        let flag = cursor.read_byte()? != 0;
        out.push(assemble(id, field, extra, flag));
    }
    cursor.finish()?;
    Ok(out)
}
/// Decode AoS rows `(u64, Vec<u8>, u32, bool)` from an ad-hoc body.
#[allow(clippy::type_complexity)]
pub fn decode_rows_u64_bytes_u32_bool(
    body: &[u8],
) -> Result<Vec<(u64, Vec<u8>, u32, bool)>, Error> {
    decode_field_rows(
        body,
        core::try_copy_bytes_for_decode,
        |id, data, value, flag| (id, data, u32::from_le_bytes(value), flag),
    )
}
/// Encode AoS rows shaped as `(u64, &str, u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_str_u32_bool(rows: &[(u64, &str, u32, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, String, u32, bool)` from an ad-hoc body.
pub fn decode_rows_u64_str_u32_bool(body: &[u8]) -> Result<Vec<(u64, String, u32, bool)>, Error> {
    let mut names = PlainNames::default();
    let rows = decode_field_rows(
        body,
        |bytes| names.copy(bytes),
        |id, name, value, flag| (id, name, u32::from_le_bytes(value), flag),
    )?;
    names.finish(rows)
}
// === (u64, Option<&str>, bool) and (u64, Option<u32>, bool) ===
/// Encode AoS rows `(u64, Option<&str>, bool)` using the standard ad‑hoc body.
pub fn encode_rows_u64_optstr_bool(rows: &[(u64, Option<&str>, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, Option<String>, bool)` from the ad‑hoc body.
pub fn decode_rows_u64_optstr_bool(body: &[u8]) -> Result<Vec<(u64, Option<String>, bool)>, Error> {
    decode_rows(body, read_len_and_ver(body)?, |cursor| {
        cursor.read_option(Cursor::read_string)
    })
}
/// Encode AoS rows `(u64, Option<u32>, bool)` using the standard ad‑hoc body.
pub fn encode_rows_u64_optu32_bool(rows: &[(u64, Option<u32>, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, Option<u32>, bool)` from the ad‑hoc body.
pub fn decode_rows_u64_optu32_bool(body: &[u8]) -> Result<Vec<(u64, Option<u32>, bool)>, Error> {
    decode_rows(body, read_len_and_ver(body)?, |cursor| {
        cursor.read_option(Cursor::read_u32)
    })
}

// === (u64, enum(Name(String)|Code(u32)), bool) ===
/// Read the count-only enum header and bound rows by the smaller variant.
pub(crate) fn read_enum_len(body: &[u8]) -> Result<(usize, usize), Error> {
    let (count, offset) = core::read_sequence_len_from_slice(body)?;
    // Even an empty name needs a length prefix. A code always needs four bytes.
    let min_row = 8 + 1 + core::len_prefix_len(0).min(4) + 1;
    if count > (body.len() - offset) / min_row {
        return Err(Error::LengthMismatch);
    }
    Ok((count, offset))
}

/// Encode AoS rows `(u64, enum{Name|Code}, bool)` with a count-only header.
pub fn encode_rows_u64_enum_bool(rows: &[(u64, EnumBorrow<'_>, bool)]) -> Vec<u8> {
    encode_rows(rows, None)
}
/// Decode AoS rows `(u64, RowEnumOwned, bool)` from the ad-hoc body.
pub fn decode_rows_u64_enum_bool(body: &[u8]) -> Result<Vec<(u64, RowEnumOwned, bool)>, Error> {
    decode_rows(body, read_enum_len(body)?, |cursor| {
        match cursor.read_byte()? {
            TAG_NAME => cursor.read_string().map(RowEnumOwned::Name),
            TAG_CODE => cursor.read_u32().map(RowEnumOwned::Code),
            tag => Err(Error::invalid_tag("decoding AoS enum discriminant", tag)),
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{WireLayout, WireLayoutGuard};

    #[test]
    fn owned_rows_require_an_exact_body_while_views_read_a_prefix() {
        use crate::columnar::view_aos_u64_bytes_bool;

        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut body = encode_rows_u64_bytes_bool(&[(7, b"abc", false)]);
            let last = body.len() - 1;
            body[last] = 2;
            body.push(9);
            let view = view_aos_u64_bytes_bool(&body).unwrap();
            assert_eq!(view.len(), 1);
            assert_eq!(
                (view.id(0), view.data(0), view.flag(0)),
                (7, b"abc".as_slice(), true)
            );
            let trailing = decode_rows_u64_bytes_bool(&body).unwrap_err();
            let expected =
                Error::length_mismatch_detail("unexpected trailing AoS bytes", last + 1, 0, 1);
            assert_eq!(trailing.to_string(), expected.to_string());

            for (end, context, start, need, left) in [
                (last, "reading AoS byte", last, 1, 0),
                (last - 1, "reading AoS slice", last - 3, 3, 2),
            ] {
                assert!(matches!(
                    view_aos_u64_bytes_bool(&body[..end]),
                    Err(Error::LengthMismatch)
                ));
                let short = decode_rows_u64_bytes_bool(&body[..end]).unwrap_err();
                let expected = Error::length_mismatch_detail(context, start, need, left);
                assert_eq!(short.to_string(), expected.to_string());
            }
        }
    }

    #[test]
    fn enum_count_only_header_and_tag_validation_follow_the_active_layout() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut body = encode_rows_u64_enum_bool(&[
                (8, EnumBorrow::Name("雪"), true),
                (9, EnumBorrow::Code(u32::MAX), false),
            ]);
            let offset = core::len_prefix_len(2);
            assert_eq!(read_enum_len(&body).unwrap(), (2, offset));
            assert_eq!(
                decode_rows_u64_enum_bool(&body).unwrap(),
                [
                    (8, RowEnumOwned::Name("雪".into()), true),
                    (9, RowEnumOwned::Code(u32::MAX), false),
                ]
            );
            body[offset + 8] = 2;
            assert!(matches!(
                decode_rows_u64_enum_bool(&body),
                Err(Error::InvalidTag {
                    context: "decoding AoS enum discriminant",
                    tag: 2
                })
            ));
        }
    }

    #[test]
    fn aos_bytes_bool_roundtrip() {
        let rows: Vec<(u64, Vec<u8>, bool)> = vec![
            (1, b"abc".to_vec(), true),
            (2, b"".to_vec(), false),
            (3, vec![0, 1, 2, 3, 4], true),
        ];
        let borrowed: Vec<(u64, &[u8], bool)> = rows
            .iter()
            .map(|(id, v, b)| (*id, v.as_slice(), *b))
            .collect();
        let enc = encode_rows_u64_bytes_bool(&borrowed);
        let dec = decode_rows_u64_bytes_bool(&enc).expect("decode");
        assert_eq!(rows, dec);
    }
    #[test]
    fn aos_str_bool_roundtrip() {
        let rows_owned: Vec<(u64, String, bool)> = vec![
            (1, "alpha".into(), true),
            (2, "".into(), false),
            (3, "βeta".into(), true),
        ];
        let borrowed: Vec<(u64, &str, bool)> = rows_owned
            .iter()
            .map(|(id, s, b)| (*id, s.as_str(), *b))
            .collect();
        let enc = encode_rows_u64_str_bool(&borrowed);
        let dec = decode_rows_u64_str_bool(&enc).expect("decode");
        assert_eq!(rows_owned, dec);
    }
    #[test]
    fn aos_u32_bool_roundtrip() {
        let rows = [(1, 5, true), (2, 17, false), (9, 0, true)];
        let many = [(u64::MAX, u32::MAX, true); 129];
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            for expected in [&[][..], &rows[..], &many[..]] {
                let body = encode_rows_u64_u32_bool(expected);
                let decoded = decode_rows_u64_u32_bool(&body).unwrap();
                assert_eq!(decoded, expected);
                assert_eq!(decoded.capacity(), expected.len());
            }
            let mut body = encode_rows_u64_u32_bool(&rows);
            *body.last_mut().unwrap() = 2;
            assert_eq!(decode_rows_u64_u32_bool(&body).unwrap(), rows);
        }
    }

    #[test]
    fn fixed_rows_report_the_first_incomplete_field_or_trailing_byte() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            // Four complete rows already meet the common minimum for five rows.
            let mut body = encode_rows_u64_u32_bool(&[(1, 2, true); 5]);
            let end = body.len();
            let last = end - 13;
            for len in 0..13 {
                let error = decode_rows_u64_u32_bool(&body[..last + len]).unwrap_err();
                let expected = match len {
                    0..=7 => Error::length_mismatch_detail("reading AoS slice", last, 8, len),
                    8..=11 => {
                        Error::length_mismatch_detail("reading AoS slice", last + 8, 4, len - 8)
                    }
                    _ => Error::length_mismatch_detail("reading AoS byte", last + 12, 1, 0),
                };
                assert_eq!(error.to_string(), expected.to_string());
            }
            for extra in [1, 13, 14] {
                body.resize(end + extra, 0);
                let error = decode_rows_u64_u32_bool(&body).unwrap_err();
                let expected =
                    Error::length_mismatch_detail("unexpected trailing AoS bytes", end, 0, extra);
                assert_eq!(error.to_string(), expected.to_string());
            }
        }
    }

    #[test]
    fn fixed_rows_charge_exact_storage_before_reporting_row_errors() {
        let rows = [(1, 2, true), (3, 4, false)];
        let body = encode_rows_u64_u32_bool(&rows);
        let total = rows.len() + std::mem::size_of_val(&rows);
        let run = |bytes: &[u8], budget| {
            core::with_decode_limits_measured(core::DecodeLimits::new(2, 1, 2, budget, 8), || {
                decode_rows_u64_u32_bool(bytes)
            })
        };
        let (result, usage) = run(&body, total);
        assert_eq!(result.unwrap(), rows);
        assert_eq!(usage.total_elements(), rows.len());
        assert_eq!(usage.total_allocated_bytes(), total);
        let short = &body[..body.len() - 1];
        let (result, usage) = run(short, total);
        assert!(result.is_err());
        assert_eq!(usage.total_allocated_bytes(), total);
        for bytes in [&body[..], short] {
            let (result, usage) = run(bytes, total - 1);
            assert!(matches!(
                result,
                Err(Error::TotalAllocationExceeded { attempted, limit })
                    if attempted == total as u64 && limit == (total - 1) as u64
            ));
            assert_eq!(usage.total_allocated_bytes(), rows.len());
        }
    }
    #[test]
    fn aos_str_u32_bool_roundtrip() {
        let rows_owned: Vec<(u64, String, u32, bool)> =
            vec![(10, "name".into(), 5, true), (11, "x".into(), 0, false)];
        let borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
            .iter()
            .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
            .collect();
        let enc = encode_rows_u64_str_u32_bool(&borrowed);
        let dec = decode_rows_u64_str_u32_bool(&enc).expect("decode");
        assert_eq!(rows_owned, dec);
    }

    #[test]
    fn plain_names_charge_once_and_defer_invalid_utf8_until_the_body_is_complete() {
        fn check<Row: std::fmt::Debug + PartialEq>(
            mut body: Vec<u8>,
            expected: [Row; 2],
            decode: impl Fn(&[u8]) -> Result<Vec<Row>, Error>,
        ) {
            let storage = 2 + 2 * size_of::<Row>();
            let total = storage + 6;
            let run = |body: &[u8], budget| {
                core::with_decode_limits_measured(
                    core::DecodeLimits::new(2, 3, 2, budget, 8),
                    || decode(body),
                )
            };
            let (result, usage) = run(&body, total);
            let rows = result.unwrap();
            assert_eq!(rows, expected);
            assert_eq!(rows.capacity(), 2);
            assert_eq!(usage.total_allocated_bytes(), total);

            let first_name = core::len_prefix_len(2) + 1 + 8 + core::len_prefix_len(3);
            body[first_name] = 0xff;
            let (result, usage) = run(&body, total - 1);
            assert!(matches!(
                result,
                Err(Error::TotalAllocationExceeded { attempted, limit })
                    if attempted == total as u64 && limit == (total - 1) as u64
            ));
            assert_eq!(usage.total_allocated_bytes(), storage + 3);
            let (result, usage) = run(&body, total);
            assert!(matches!(result, Err(Error::InvalidUtf8)));
            assert_eq!(usage.total_allocated_bytes(), total);
            body.push(0);
            let trailing = run(&body, total).0.unwrap_err();
            let expected = Error::length_mismatch_detail(
                "unexpected trailing AoS bytes",
                body.len() - 1,
                0,
                1,
            );
            assert_eq!(trailing.to_string(), expected.to_string());
        }
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let names = [(1, "雪", true), (2, "abc", false)];
            check(
                encode_rows_u64_str_bool(&names),
                names.map(|(id, name, flag)| (id, name.to_owned(), flag)),
                decode_rows_u64_str_bool,
            );
            let names = [(1, "雪", 7, true), (2, "abc", 17, false)];
            check(
                encode_rows_u64_str_u32_bool(&names),
                names.map(|(id, name, val, flag)| (id, name.to_owned(), val, flag)),
                decode_rows_u64_str_u32_bool,
            );
        }
    }

    #[test]
    fn borrowed_rows_admit_storage_before_reading_fields() {
        let body = encode_rows_u64_bytes_bool(&[(1, b"abc", true)]);
        let storage = 1 + size_of::<(u64, &[u8], bool)>();
        let run = |budget| {
            core::with_decode_limits_measured(core::DecodeLimits::new(1, 3, 1, budget, 8), || {
                view_rows(
                    &body,
                    read_len_and_ver(&body)?,
                    Cursor::read_bytes,
                    |id, data, flag| (id, data, flag),
                )
            })
        };
        let (result, usage) = run(storage - 1);
        assert!(matches!(
            result,
            Err(Error::TotalAllocationExceeded { attempted, .. }) if attempted == storage as u64
        ));
        assert_eq!(usage.total_allocated_bytes(), 1);
        let (result, usage) = run(storage + 3);
        let rows = result.unwrap();
        assert_eq!(rows, [(1, b"abc".as_slice(), true)]);
        assert!(body.as_ptr_range().contains(&rows[0].1.as_ptr()));
        assert_eq!(usage.total_allocated_bytes(), storage + 3);
    }

    #[test]
    fn three_column_short_fields_resume_at_the_first_different_or_incomplete_row() {
        let _layout = WireLayoutGuard::enter(WireLayout::Compact);
        let long = "雪".repeat(43);
        for short in ["", "abc"] {
            let rows = [
                (u64::MAX, short, false),
                (0, short, true),
                (7, long.as_str(), false),
                (9, "", true),
            ];
            let body = encode_rows_u64_str_bool(&rows);
            assert_eq!(
                decode_rows_u64_str_bool(&body).unwrap(),
                rows.map(|(id, text, flag)| (id, text.to_owned(), flag))
            );
            assert_eq!(
                decode_rows_u64_bytes_bool(&body).unwrap(),
                rows.map(|(id, text, flag)| (id, text.as_bytes().to_vec(), flag))
            );
        }
        let mut body = encode_rows_u64_str_bool(&[(1, "abc", true); 3]);
        body.pop();
        let error = decode_rows_u64_str_bool(&body).unwrap_err();
        let expected = Error::length_mismatch_detail("reading AoS byte", body.len(), 1, 0);
        assert_eq!(error.to_string(), expected.to_string());
    }

    #[test]
    fn equal_short_fields_preserve_decode_charges_and_prefix_access() {
        use crate::core::DecodeLimits;

        for layout in [WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let rows: &[(u64, &[u8], u32, bool)] = &[
                (u64::MAX, &[0xff, 0, 3, 4], u32::MAX, true),
                (0, &[4, 3, 0, 0xff], 17, false),
                (91, &[1, 2, 3, 4], 0, true),
            ];
            let body = encode_rows_u64_bytes_u32_bool(rows);
            let storage = rows.len() * size_of::<(u64, Vec<u8>, u32, bool)>();
            let inspect = |bytes: &[u8], max_field, max_allocation: usize| {
                let limits = DecodeLimits::new(3, max_field, 3, storage + max_allocation, 8);
                core::with_payload_ctx_flags(bytes, layout.code(), || {
                    let (result, usage) = core::with_decode_limits_measured(limits, || {
                        decode_rows_u64_bytes_u32_bool(bytes)
                    });
                    assert_eq!(usage.total_elements(), 3);
                    (
                        result,
                        usage.total_allocated_bytes(),
                        core::payload_ctx_max_access().unwrap(),
                    )
                })
            };
            // Header size 2, row stride 18, length prefixes end at 11, 29 and 47.
            let (result, allocated, accessed) = inspect(&body, 4, 15);
            let decoded = result.unwrap();
            assert!(
                decoded
                    .iter()
                    .map(|(id, field, val, flag)| (*id, field.as_slice(), *val, *flag))
                    .eq(rows.iter().copied())
            );
            assert_eq!((allocated, accessed), (storage + 15, 47));

            let (result, allocated, accessed) = inspect(&body, 3, 15);
            assert!(matches!(
                result,
                Err(Error::FieldLengthExceeded {
                    length: 4,
                    limit: 3
                })
            ));
            assert_eq!((allocated, accessed), (storage + 3, 11));
            let (result, allocated, accessed) = inspect(&body, 4, 10);
            assert!(matches!(
                result,
                Err(Error::TotalAllocationExceeded { attempted, limit })
                    if attempted == (storage + 11) as u64 && limit == (storage + 10) as u64
            ));
            assert_eq!((allocated, accessed), (storage + 7, 29));

            // A complete prefix still charges its field before a truncated body fails.
            let truncated = &body[..49];
            let (result, allocated, accessed) = inspect(truncated, 4, 15);
            let expected = Error::length_mismatch_detail("reading AoS slice", 47, 4, 2);
            assert_eq!(
                format!("{:?}", result.unwrap_err()),
                format!("{expected:?}")
            );
            assert_eq!((allocated, accessed), (storage + 15, 47));

            // A mismatching final prefix resumes the ordinary variable-width parser.
            let mut varied = body[..46].to_vec();
            varied.extend_from_slice(&[0x80, 1]);
            varied.extend_from_slice(&[0x81; 128]);
            varied.extend_from_slice(&[0xfe, 0, 0, 0, 2]);
            let (result, allocated, accessed) = inspect(&varied, 128, 139);
            assert_eq!(result.unwrap()[2], (91, vec![0x81; 128], 254, true));
            assert_eq!((allocated, accessed), (storage + 139, 48));
            varied[47] = 0;
            let (result, allocated, accessed) = inspect(&varied, 128, 139);
            assert!(matches!(result, Err(Error::LengthMismatch)));
            assert_eq!((allocated, accessed), (storage + 11, 29));
        }
    }
    #[test]
    fn aos_opt_str_bool_roundtrip() {
        let rows: Vec<(u64, Option<&str>, bool)> = vec![(1, Some("x"), true), (2, None, false)];
        let bytes = encode_rows_u64_optstr_bool(&rows);
        let decoded = decode_rows_u64_optstr_bool(&bytes).expect("decode");
        let expected: Vec<(u64, Option<String>, bool)> =
            vec![(1, Some("x".to_string()), true), (2, None, false)];
        assert_eq!(decoded, expected);
    }
    #[test]
    fn aos_opt_u32_bool_roundtrip() {
        let rows: Vec<(u64, Option<u32>, bool)> = vec![(10, Some(7), true), (11, None, false)];
        let bytes = encode_rows_u64_optu32_bool(&rows);
        let decoded = decode_rows_u64_optu32_bool(&bytes).expect("decode");
        assert_eq!(decoded, vec![(10, Some(7), true), (11, None, false)]);
    }
    #[test]
    fn aos_opt_str_rejects_noncanonical_option_tag() {
        let mut bytes = encode_rows_u64_optstr_bool(&[(1, Some("x"), true)]);
        let tag_offset = core::len_prefix_len(1) + 1 + 8;
        bytes[tag_offset] = 2;
        let err = decode_rows_u64_optstr_bool(&bytes).expect_err("invalid option tag");
        assert!(matches!(
            err,
            Error::InvalidTag {
                context: "decoding AoS option discriminant",
                tag: 2
            }
        ));
    }
    #[test]
    fn aos_opt_u32_rejects_noncanonical_option_tag() {
        let mut bytes = encode_rows_u64_optu32_bool(&[(1, Some(7), true)]);
        let tag_offset = core::len_prefix_len(1) + 1 + 8;
        bytes[tag_offset] = 2;
        let err = decode_rows_u64_optu32_bool(&bytes).expect_err("invalid option tag");
        assert!(matches!(
            err,
            Error::InvalidTag {
                context: "decoding AoS option discriminant",
                tag: 2
            }
        ));
    }
    #[test]
    fn aos_header_rejects_excessive_row_count() {
        let mut body = Vec::new();
        write_len_and_ver(&mut body, 1);
        let result = read_len_and_ver(&body);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    }
    #[test]
    fn aos_enum_rejects_excessive_row_count() {
        let mut body = Vec::new();
        core::write_len_to_vec(&mut body, 1);
        let result = decode_rows_u64_enum_bool(&body);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    }
}
