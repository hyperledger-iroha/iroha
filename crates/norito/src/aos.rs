//! AoS (ad‑hoc) helpers for adaptive columnar paths
//!
//! This module centralizes the small, headerless Array‑of‑Structs encoders and
//! decoders used by the adaptive helpers in `columnar.rs` when they choose the
//! AoS representation for small inputs. Keeping these routines in one place
//! reduces duplication and ensures consistent error reporting and length/format
//! handling.
//!
//! Format
//! - Bodies start with `[len][ver]` where `len` is encoded using Norito's
//!   active length encoding rules (`COMPACT_LEN` varints when enabled, fixed
//!   u64 otherwise) and `ver` is a single byte where the low nibble carries the
//!   version number (currently `0x1`) and the high nibble is reserved and must
//!   be zero.
//! - After the header, rows are laid out sequentially without padding.
//! - Length prefixes for AoS bodies honor the active decode/layout flags so
//!   embedded AoS payloads stay consistent with their parent Norito header.
//!
//! Notes
//! - These helpers are intentionally `pub` so tests and other crates can use
//!   them for building/inspecting AoS bodies in isolation when needed.
use crate::core::{self, Error};
#[inline]
fn take_bytes<'a>(body: &'a [u8], off: &mut usize, len: usize) -> Result<&'a [u8], Error> {
    let end = (*off).checked_add(len).ok_or_else(|| {
        Error::length_mismatch_detail(
            "advancing AoS cursor",
            *off,
            len,
            body.len().saturating_sub(*off),
        )
    })?;
    let slice = body.get(*off..end).ok_or_else(|| {
        Error::length_mismatch_detail(
            "reading AoS slice",
            *off,
            len,
            body.len().saturating_sub(*off),
        )
    })?;
    *off = end;
    Ok(slice)
}
#[inline]
fn take_byte(body: &[u8], off: &mut usize) -> Result<u8, Error> {
    let b = *body.get(*off).ok_or_else(|| {
        Error::length_mismatch_detail("reading AoS byte", *off, 1, body.len().saturating_sub(*off))
    })?;
    *off = (*off).checked_add(1).ok_or_else(|| {
        Error::length_mismatch_detail(
            "incrementing AoS cursor",
            *off,
            1,
            body.len().saturating_sub(*off),
        )
    })?;
    Ok(b)
}
#[inline]
fn read_len_prefix(body: &[u8], off: &mut usize, flags: u8) -> Result<usize, Error> {
    let tail = body.get(*off..).ok_or_else(|| {
        Error::length_mismatch_detail(
            "taking AoS length prefix tail",
            *off,
            body.len().saturating_sub(*off),
            body.len().saturating_sub(*off),
        )
    })?;
    let (len, used) = core::read_len_from_slice_with_flags(tail, flags)?;
    *off = (*off).checked_add(used).ok_or_else(|| {
        Error::length_mismatch_detail(
            "advancing AoS length prefix cursor",
            *off,
            used,
            body.len().saturating_sub(*off),
        )
    })?;
    Ok(len)
}
#[inline]
fn read_sequence_len_prefix(body: &[u8], off: &mut usize) -> Result<usize, Error> {
    let tail = body.get(*off..).ok_or_else(|| {
        Error::length_mismatch_detail(
            "taking AoS sequence length prefix tail",
            *off,
            body.len().saturating_sub(*off),
            body.len().saturating_sub(*off),
        )
    })?;
    let (len, used) = core::read_sequence_len_from_slice(tail)?;
    *off = (*off).checked_add(used).ok_or_else(|| {
        Error::length_mismatch_detail(
            "advancing AoS sequence length prefix cursor",
            *off,
            used,
            body.len().saturating_sub(*off),
        )
    })?;
    Ok(len)
}
#[inline]
fn ensure_no_trailing(body: &[u8], off: usize) -> Result<(), Error> {
    if off == body.len() {
        Ok(())
    } else {
        Err(Error::length_mismatch_detail(
            "unexpected trailing AoS bytes",
            off,
            0,
            body.len().saturating_sub(off),
        ))
    }
}
/// Version byte for ad‑hoc AoS bodies emitted by adaptive helpers.
///
/// The low nibble encodes the version of the AoS body layout, starting at 0x1.
/// High nibble is reserved (must be 0 for now).
pub const AOS_FORMAT_VERSION: u8 = 0x1;
const MIN_AOS_ROW_BYTES: usize = 10;
#[inline]
pub fn write_len_and_ver(buf: &mut Vec<u8>, n: usize) {
    // Length prefix honoring active layout flags, followed by a single
    // version byte (low nibble = 0x1, high nibble reserved 0).
    core::write_len_to_vec(buf, n as u64);
    buf.push(AOS_FORMAT_VERSION);
}
#[inline]
pub fn read_len_and_ver(body: &[u8]) -> Result<(usize, usize), Error> {
    let mut off = 0usize;
    let n = read_sequence_len_prefix(body, &mut off)?;
    let ver = take_byte(body, &mut off)?;
    // Require low nibble to match; high nibble must be zero for now.
    let low = ver & 0x0F;
    let high = ver & 0xF0;
    if low != AOS_FORMAT_VERSION || high != 0 {
        // Report the encountered version byte for diagnostics.
        return Err(Error::UnsupportedVersion {
            found: ver,
            expected: AOS_FORMAT_VERSION,
        });
    }
    let remaining = body.len().saturating_sub(off);
    let max_rows = remaining / MIN_AOS_ROW_BYTES;
    if n > max_rows {
        return Err(Error::LengthMismatch);
    }
    Ok((n, off))
}
// === (u64, u32, bool) ===
/// Encode AoS rows shaped as `(u64, u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_u32_bool(rows: &[(u64, u32, bool)]) -> Vec<u8> {
    let mut buf = Vec::new();
    write_len_and_ver(&mut buf, rows.len());
    for &(id, val, flag) in rows {
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&val.to_le_bytes());
        buf.push(if flag { 1 } else { 0 });
    }
    buf
}
/// Decode AoS rows `(u64, u32, bool)` from an ad-hoc body.
pub fn decode_rows_u64_u32_bool(body: &[u8]) -> Result<Vec<(u64, u32, bool)>, Error> {
    let (n, mut off) = read_len_and_ver(body)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let mut vb = [0u8; 4];
        vb.copy_from_slice(take_bytes(body, &mut off, 4)?);
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, u32::from_le_bytes(vb), flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
// === (u64, bytes/str, bool) ===
// The three-column layouts have an empty suffix. The four-column layouts
// append a little-endian u32 between the byte field and the flag.
fn encode_byte_rows<'a, const SUFFIX_BYTES: usize>(
    rows: impl ExactSizeIterator<Item = (u64, &'a [u8], [u8; SUFFIX_BYTES], bool)> + Clone,
) -> Vec<u8> {
    let flags = core::effective_layout_flags();
    let count = rows.len();
    let header_bytes = core::len_prefix_len_with_flags(count, flags) + 1;
    let capacity = rows
        .clone()
        .try_fold(header_bytes, |total, (_, bytes, _, _)| {
            let fixed = 8 + SUFFIX_BYTES + 1 + core::len_prefix_len_with_flags(bytes.len(), flags);
            total.checked_add(fixed)?.checked_add(bytes.len())
        })
        .expect("AoS row body exceeds addressable length");
    let mut out = Vec::with_capacity(capacity);
    write_byte_rows(&mut out, rows, flags);
    debug_assert_eq!(out.len(), capacity);
    out
}

fn write_byte_rows<'a, const SUFFIX_BYTES: usize>(
    out: &mut Vec<u8>,
    rows: impl ExactSizeIterator<Item = (u64, &'a [u8], [u8; SUFFIX_BYTES], bool)>,
    flags: u8,
) {
    let compact = core::compact_len_enabled_for_flags(flags);
    core::write_len_to_vec_with_flags(out, rows.len() as u64, flags);
    out.push(AOS_FORMAT_VERSION);
    for (id, bytes, suffix, flag) in rows {
        out.extend_from_slice(&id.to_le_bytes());
        // The count prefix already recorded compact-length use for this body.
        if compact {
            core::write_varint_len_to_vec(out, bytes.len() as u64);
        } else {
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        }
        out.extend_from_slice(bytes);
        out.extend_from_slice(&suffix);
        out.push(u8::from(flag));
    }
}

/// Encode AoS rows shaped as `(u64, &[u8], bool)` into an ad-hoc body.
pub fn encode_rows_u64_bytes_bool(rows: &[(u64, &[u8], bool)]) -> Vec<u8> {
    encode_byte_rows(rows.iter().map(|&(id, bytes, flag)| (id, bytes, [], flag)))
}
/// Decode AoS rows `(u64, Vec<u8>, bool)` from an ad-hoc body.
pub fn decode_rows_u64_bytes_bool(body: &[u8]) -> Result<Vec<(u64, Vec<u8>, bool)>, Error> {
    let (n, mut off) = read_len_and_ver(body)?;
    let flags = core::effective_layout_flags();
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let blen = read_len_prefix(body, &mut off, flags)?;
        let bytes = take_bytes(body, &mut off, blen)?.to_vec();
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, bytes, flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
/// Encode AoS rows shaped as `(u64, &str, bool)` into an ad-hoc body.
pub fn encode_rows_u64_str_bool(rows: &[(u64, &str, bool)]) -> Vec<u8> {
    encode_byte_rows(
        rows.iter()
            .map(|&(id, name, flag)| (id, name.as_bytes(), [], flag)),
    )
}
/// Decode AoS rows `(u64, String, bool)` from an ad-hoc body.
pub fn decode_rows_u64_str_bool(body: &[u8]) -> Result<Vec<(u64, String, bool)>, Error> {
    decode_rows_u64_bytes_bool(body)?
        .into_iter()
        .map(|(id, bytes, flag)| {
            let name = String::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
            Ok((id, name, flag))
        })
        .collect()
}
// === (u64, bytes/str, u32, bool) ===
/// Encode AoS rows shaped as `(u64, &[u8], u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_bytes_u32_bool(rows: &[(u64, &[u8], u32, bool)]) -> Vec<u8> {
    encode_byte_rows(
        rows.iter()
            .map(|&(id, bytes, value, flag)| (id, bytes, value.to_le_bytes(), flag)),
    )
}

/// Write the selected AoS body after its adaptive tag into the planned allocation.
pub(crate) fn encode_tagged_rows_u64_bytes_u32_bool(
    rows: &[(u64, &[u8], u32, bool)],
    flags: u8,
    tag: u8,
    body_capacity: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + body_capacity);
    out.push(tag);
    write_byte_rows(
        &mut out,
        rows.iter()
            .map(|&(id, bytes, value, flag)| (id, bytes, value.to_le_bytes(), flag)),
        flags,
    );
    debug_assert!(out.len() - 1 <= body_capacity);
    out
}
// Read a leading run of equal, one-byte compact lengths with a fixed row stride.
// Each complete row still admits its own declared length through the ordinary
// prefix reader. A different prefix or incomplete row stays with the cursor.
fn decode_equal_short_fields(
    rows: &[u8],
    count: usize,
    flags: u8,
    out: &mut Vec<(u64, Vec<u8>, u32, bool)>,
) -> Result<usize, Error> {
    let Some(&length) = rows.get(8) else {
        return Ok(0);
    };
    let stride = 8 + 1 + usize::from(length) + 4 + 1;
    if length >= 128 || rows.get(stride + 8) != Some(&length) {
        return Ok(0);
    }
    let mut consumed = 0;
    for row in rows.chunks_exact(stride).take(count) {
        if row[8] != length {
            break;
        }
        let admitted = core::read_len_from_slice_with_flags(&row[8..9], flags)?;
        debug_assert_eq!(admitted, (usize::from(length), 1));
        let (id, rest) = row.split_first_chunk::<8>().expect("complete AoS row ID");
        let (field, &[a, b, c, d, flag]) = rest[1..]
            .split_last_chunk::<5>()
            .expect("complete AoS row suffix");
        out.push((
            u64::from_le_bytes(*id),
            field.to_vec(),
            u32::from_le_bytes([a, b, c, d]),
            flag != 0,
        ));
        consumed += stride;
    }
    Ok(consumed)
}
/// Decode AoS rows `(u64, Vec<u8>, u32, bool)` from an ad-hoc body.
#[allow(clippy::type_complexity)]
pub fn decode_rows_u64_bytes_u32_bool(
    body: &[u8],
) -> Result<Vec<(u64, Vec<u8>, u32, bool)>, Error> {
    let (n, mut off) = read_len_and_ver(body)?;
    let flags = core::effective_layout_flags();
    let mut out = Vec::with_capacity(n);
    if n >= 2 && core::compact_len_enabled_for_flags(flags) {
        off += decode_equal_short_fields(&body[off..], n, flags, &mut out)?;
    }
    for _ in out.len()..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let blen = read_len_prefix(body, &mut off, flags)?;
        let bytes = take_bytes(body, &mut off, blen)?.to_vec();
        let mut vb = [0u8; 4];
        vb.copy_from_slice(take_bytes(body, &mut off, 4)?);
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, bytes, u32::from_le_bytes(vb), flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
/// Encode AoS rows shaped as `(u64, &str, u32, bool)` into an ad-hoc body.
pub fn encode_rows_u64_str_u32_bool(rows: &[(u64, &str, u32, bool)]) -> Vec<u8> {
    encode_byte_rows(
        rows.iter()
            .map(|&(id, name, value, flag)| (id, name.as_bytes(), value.to_le_bytes(), flag)),
    )
}
/// Decode AoS rows `(u64, String, u32, bool)` from an ad-hoc body.
pub fn decode_rows_u64_str_u32_bool(body: &[u8]) -> Result<Vec<(u64, String, u32, bool)>, Error> {
    decode_rows_u64_bytes_u32_bool(body)?
        .into_iter()
        .map(|(id, bytes, value, flag)| {
            let name = String::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
            Ok((id, name, value, flag))
        })
        .collect()
}
// === (u64, Option<&str>, bool) and (u64, Option<u32>, bool) ===
/// Encode AoS rows `(u64, Option<&str>, bool)` using the standard ad‑hoc body.
pub fn encode_rows_u64_optstr_bool(rows: &[(u64, Option<&str>, bool)]) -> Vec<u8> {
    let mut buf = Vec::new();
    write_len_and_ver(&mut buf, rows.len());
    for &(id, opt, flag) in rows {
        buf.extend_from_slice(&id.to_le_bytes());
        match opt {
            None => buf.push(0u8),
            Some(s) => {
                buf.push(1u8);
                core::write_len_to_vec(&mut buf, s.len() as u64);
                buf.extend_from_slice(s.as_bytes());
            }
        }
        buf.push(if flag { 1 } else { 0 });
    }
    buf
}
/// Decode AoS rows `(u64, Option<String>, bool)` from the ad‑hoc body.
pub fn decode_rows_u64_optstr_bool(body: &[u8]) -> Result<Vec<(u64, Option<String>, bool)>, Error> {
    let (n, mut off) = read_len_and_ver(body)?;
    let flags = core::effective_layout_flags();
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let tag = take_byte(body, &mut off)?;
        let opt = match tag {
            0 => None,
            1 => {
                let slen = read_len_prefix(body, &mut off, flags)?;
                let bytes = take_bytes(body, &mut off, slen)?;
                let s = std::str::from_utf8(bytes)
                    .map_err(|_| Error::InvalidUtf8)?
                    .to_string();
                Some(s)
            }
            _ => return Err(Error::invalid_tag("decoding AoS option discriminant", tag)),
        };
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, opt, flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
/// Encode AoS rows `(u64, Option<u32>, bool)` using the standard ad‑hoc body.
pub fn encode_rows_u64_optu32_bool(rows: &[(u64, Option<u32>, bool)]) -> Vec<u8> {
    let mut buf = Vec::new();
    write_len_and_ver(&mut buf, rows.len());
    for &(id, opt, flag) in rows {
        buf.extend_from_slice(&id.to_le_bytes());
        match opt {
            None => buf.push(0u8),
            Some(v) => {
                buf.push(1u8);
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        buf.push(if flag { 1 } else { 0 });
    }
    buf
}
/// Decode AoS rows `(u64, Option<u32>, bool)` from the ad‑hoc body.
pub fn decode_rows_u64_optu32_bool(body: &[u8]) -> Result<Vec<(u64, Option<u32>, bool)>, Error> {
    let (n, mut off) = read_len_and_ver(body)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let tag = take_byte(body, &mut off)?;
        let opt = match tag {
            0 => None,
            1 => {
                let mut vb = [0u8; 4];
                vb.copy_from_slice(take_bytes(body, &mut off, 4)?);
                Some(u32::from_le_bytes(vb))
            }
            _ => return Err(Error::invalid_tag("decoding AoS option discriminant", tag)),
        };
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, opt, flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
// === (u64, enum(Name(String)|Code(u32)), bool) ===
use crate::columnar::{EnumBorrow, RowEnumOwned};
/// Encode AoS rows `(u64, enum{Name|Code}, bool)` using the historical ad-hoc body.
///
/// Note: enum AoS keeps a minimal header without the version byte to match
/// golden vectors and existing tests.
pub fn encode_rows_u64_enum_bool(rows: &[(u64, EnumBorrow<'_>, bool)]) -> Vec<u8> {
    let mut buf = Vec::new();
    // Length prefix only (no version byte) for enum AoS
    core::write_len_to_vec(&mut buf, rows.len() as u64);
    for (id, en, flag) in rows.iter() {
        buf.extend_from_slice(&id.to_le_bytes());
        match en {
            EnumBorrow::Name(s) => {
                buf.push(0u8);
                core::write_len_to_vec(&mut buf, s.len() as u64);
                buf.extend_from_slice(s.as_bytes());
            }
            EnumBorrow::Code(v) => {
                buf.push(1u8);
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        buf.push(if *flag { 1 } else { 0 });
    }
    buf
}
/// Decode AoS rows `(u64, RowEnumOwned, bool)` from the ad-hoc body.
pub fn decode_rows_u64_enum_bool(body: &[u8]) -> Result<Vec<(u64, RowEnumOwned, bool)>, Error> {
    let flags = core::effective_layout_flags();
    // Read length without version byte for enum AoS
    let mut off = 0usize;
    let n = read_sequence_len_prefix(body, &mut off)?;
    let prefix_len = core::len_prefix_len(0);
    let name_min = 8usize + 1 + prefix_len + 1;
    let code_min = 8usize + 1 + 4 + 1;
    let min_row = name_min.min(code_min);
    let remaining = body.len().saturating_sub(off);
    let max_rows = remaining / min_row;
    if n > max_rows {
        return Err(Error::LengthMismatch);
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut idb = [0u8; 8];
        idb.copy_from_slice(take_bytes(body, &mut off, 8)?);
        let id = u64::from_le_bytes(idb);
        let tag = take_byte(body, &mut off)?;
        let en = if tag == 0 {
            let slen = read_len_prefix(body, &mut off, flags)?;
            let bytes = take_bytes(body, &mut off, slen)?;
            let name = std::str::from_utf8(bytes)
                .map_err(|_| Error::InvalidUtf8)?
                .to_string();
            RowEnumOwned::Name(name)
        } else if tag == 1 {
            let mut vb = [0u8; 4];
            vb.copy_from_slice(take_bytes(body, &mut off, 4)?);
            RowEnumOwned::Code(u32::from_le_bytes(vb))
        } else {
            return Err(Error::invalid_tag("decoding AoS enum discriminant", tag));
        };
        let flag = take_byte(body, &mut off)? != 0;
        out.push((id, en, flag));
    }
    ensure_no_trailing(body, off)?;
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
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
        let rows: Vec<(u64, u32, bool)> = vec![(1, 5, true), (2, 17, false), (9, 0, true)];
        let enc = encode_rows_u64_u32_bool(&rows);
        let dec = decode_rows_u64_u32_bool(&enc).expect("decode");
        assert_eq!(rows, dec);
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
    fn equal_short_fields_preserve_decode_charges_and_prefix_access() {
        use crate::core::{DecodeLimits, WireLayout};

        for layout in [WireLayout::Compact, WireLayout::Dense] {
            let _layout = core::WireLayoutGuard::enter(layout);
            let rows: &[(u64, &[u8], u32, bool)] = &[
                (u64::MAX, &[0xff, 0, 3, 4], u32::MAX, true),
                (0, &[4, 3, 0, 0xff], 17, false),
                (91, &[1, 2, 3, 4], 0, true),
            ];
            let body = encode_rows_u64_bytes_u32_bool(rows);
            let inspect = |bytes: &[u8], max_field, max_allocation| {
                let limits = DecodeLimits::new(3, max_field, 3, max_allocation, 8);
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
            assert_eq!((allocated, accessed), (15, 47));

            let (result, allocated, accessed) = inspect(&body, 3, 15);
            assert!(matches!(
                result,
                Err(Error::FieldLengthExceeded {
                    length: 4,
                    limit: 3
                })
            ));
            assert_eq!((allocated, accessed), (3, 11));
            let (result, allocated, accessed) = inspect(&body, 4, 10);
            assert!(matches!(
                result,
                Err(Error::TotalAllocationExceeded {
                    attempted: 11,
                    limit: 10
                })
            ));
            assert_eq!((allocated, accessed), (7, 29));

            // A complete prefix still charges its field before a truncated body fails.
            let truncated = &body[..49];
            let (result, allocated, accessed) = inspect(truncated, 4, 15);
            let expected = Error::length_mismatch_detail("reading AoS slice", 47, 4, 2);
            assert_eq!(
                format!("{:?}", result.unwrap_err()),
                format!("{expected:?}")
            );
            assert_eq!((allocated, accessed), (15, 47));

            // A mismatching final prefix resumes the ordinary variable-width parser.
            let mut varied = body[..46].to_vec();
            varied.extend_from_slice(&[0x80, 1]);
            varied.extend_from_slice(&[0x81; 128]);
            varied.extend_from_slice(&[0xfe, 0, 0, 0, 2]);
            let (result, allocated, accessed) = inspect(&varied, 128, 139);
            assert_eq!(result.unwrap()[2], (91, vec![0x81; 128], 254, true));
            assert_eq!((allocated, accessed), (139, 48));
            varied[47] = 0;
            let (result, allocated, accessed) = inspect(&varied, 128, 139);
            assert!(matches!(result, Err(Error::LengthMismatch)));
            assert_eq!((allocated, accessed), (11, 29));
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
