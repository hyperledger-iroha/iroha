//! Preserve the ordered literal table. Resolve account literals only through
//! their own canonical controller, never through an untrusted lookup result.
use super::{Addresses, Checked, TAIRA_DISCRIMINANT};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_data_model::account::{AccountController, AccountId};
use ivm_abi::{
    SyscallPolicy,
    codec::decode_canonical_norito as decode,
    metadata::{
        LiteralDirectory, LiteralKindV1, ParsedLiteralSection, ValidatedLiteral,
        encode_literal_descriptor,
    },
    pointer_abi::{PointerType, encode_tlv},
};
use norito::core::{Header, frame_bare_with_header_flags, header_flags::COMPACT_LEN};
use std::collections::BTreeMap;

fn section(raw: &[u8], start: usize, header: usize) -> Checked<ParsedLiteralSection> {
    let prefix = raw
        .get(start..)
        .and_then(|tail| tail.first_chunk::<16>())
        .ok_or(1510u32)?;
    if &prefix[..4] != b"LTLB" || start < header {
        return Err(1510);
    }
    let u32_at = |offset: usize| -> Checked<usize> {
        let bytes = prefix[offset..].first_chunk::<4>().ok_or(1510u32)?;
        Ok(u32::from_le_bytes(*bytes) as usize)
    };
    let count = u32_at(4)?;
    let pad = u32_at(8)?;
    let size = u32_at(12)?;
    if count > usize::from(u16::MAX) + 1 || pad > 3 {
        return Err(1510);
    }
    let entries_start = start + 16;
    let data_start = entries_start.checked_add(8 * count).ok_or(1510u32)?;
    let data_end = data_start.checked_add(size).ok_or(1510u32)?;
    let code_offset = data_end.checked_add(pad).ok_or(1510u32)?;
    if code_offset >= raw.len()
        || !(code_offset - header).is_multiple_of(4)
        || raw[data_end..code_offset].iter().any(|&v| v != 0)
    {
        return Err(1510);
    }
    Ok(ParsedLiteralSection {
        start,
        entries_start,
        data_start,
        data_end,
        count,
        code_offset,
    })
}

fn account(payload: &[u8], addresses: &Addresses) -> Checked<(Vec<u8>, bool)> {
    let body = payload.get(Header::SIZE..).ok_or(1511u32)?;
    // The old AccountId had its nominal frame but the controller payload.
    if frame_bare_with_header_flags::<AccountId>(body, COMPACT_LEN).map_err(|_| 1511u32)? != payload
        || decode::<AccountId>(payload).is_ok()
    {
        return Err(1511);
    }
    let frame = frame_bare_with_header_flags::<AccountController>(body, COMPACT_LEN)
        .map_err(|_| 1512u32)?;
    let controller = decode::<AccountController>(&frame).map_err(|_| 1512u32)?;
    let id = controller.account_id().map_err(|_| 1512u32)?;
    let source = predecessor_id_bytes(&controller).map_err(|_| 1512u32)?;
    let literal = retired_literal(&source, TAIRA_DISCRIMINANT).map_err(|_| 1512u32)?;
    let mapped = addresses.get(&literal);
    if !id.is_bound_to(&controller) || mapped.is_some_and(|address| id.to_string() != *address) {
        return Err(1513);
    }
    let new = norito::encode_canonical(&id).map_err(|_| 1513u32)?;
    if decode::<AccountId>(&new).map_err(|_| 1513u32)? != id {
        return Err(1513);
    }
    Ok((new, mapped.is_none()))
}

fn append(
    out: &mut Vec<u8>,
    header: usize,
    table: &LiteralDirectory<'_>,
    mut map: impl FnMut(&[u8]) -> Checked<Vec<u8>>,
) -> Checked<()> {
    let start = out.len();
    let data = start + 16 + 8 * table.len();
    out.resize(data, 0);
    out[start..start + 4].copy_from_slice(b"LTLB");
    for (index, value) in table.iter().enumerate() {
        let (kind, bytes) = match value {
            ValidatedLiteral::I64(n) => (LiteralKindV1::I64, n.to_le_bytes().to_vec()),
            ValidatedLiteral::Pointer {
                type_id, payload, ..
            } => {
                let mapped;
                let body = match type_id {
                    PointerType::AccountId => {
                        mapped = map(payload)?;
                        mapped.as_slice()
                    }
                    PointerType::AssetId => return Err(1514),
                    _ => payload,
                };
                (
                    LiteralKindV1::PointerTlv,
                    encode_tlv(type_id, body).map_err(|_| 1514u32)?,
                )
            }
        };
        let descriptor =
            encode_literal_descriptor(kind, (out.len() - start) as u64).ok_or(1514u32)?;
        let pos = start + 16 + index * 8;
        out[pos..pos + 8].copy_from_slice(&descriptor.to_le_bytes());
        out.extend_from_slice(&bytes);
    }
    let pad = (4 - (out.len() - header) % 4) % 4;
    for (index, n) in [table.len(), pad, out.len() - data].into_iter().enumerate() {
        let pos = start + 4 + index * 4;
        out[pos..pos + 4].copy_from_slice(&u32::try_from(n).map_err(|_| 1514u32)?.to_le_bytes());
    }
    out.resize(out.len() + pad, 0);
    Ok(())
}

/// Return the first instruction offset and number of references to accounts
/// outside the migrated account map. These are literals, never registrations.
pub(super) fn project(
    old: &[u8],
    start: usize,
    header: usize,
    addresses: &Addresses,
    draft: &mut Vec<u8>,
) -> Checked<(usize, usize)> {
    let meta = section(old, start, header)?;
    let table = LiteralDirectory::validate(old, header, Some(meta), SyscallPolicy::AbiV1)
        .map_err(|_| 1515u32)?;
    let mut unmapped = 0;
    let mut reverse = BTreeMap::new();
    let dest = draft.len();
    append(draft, 48, &table, |payload| {
        let (new, external) = account(payload, addresses)?;
        unmapped += usize::from(external);
        if reverse
            .insert(new.clone(), payload.to_vec())
            .is_some_and(|prev| prev != payload)
        {
            return Err(1516);
        }
        Ok(new)
    })?;
    // The section validator requires an instruction after the final padding.
    let end = draft.len();
    draft.extend_from_slice(&old[meta.code_offset..]);
    let projected = section(draft, dest, 48)?;
    let current = LiteralDirectory::validate(draft, 48, Some(projected), SyscallPolicy::AbiV1)
        .map_err(|_| 1517u32)?;
    let mut restored = old[..start].to_vec();
    append(&mut restored, header, &current, |payload| {
        reverse.get(payload).cloned().ok_or(1517u32)
    })?;
    if restored != old[..meta.code_offset] || projected.code_offset != end {
        return Err(1517);
    }
    draft.truncate(end);
    Ok((meta.code_offset, unmapped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_foreign_literal_lengths_padding_and_account_frames() {
        let mut raw = [0; 68];
        raw[48..52].copy_from_slice(b"LTLB");
        assert_eq!(section(&raw, 48, 48).unwrap().code_offset, 64);
        for i in [52, 56, 60] {
            let mut malformed = raw;
            malformed[i..i + 4].fill(255);
            assert_eq!(section(&malformed, 48, 48), Err(1510));
        }
        assert_eq!(section(&raw, usize::MAX, 48), Err(1510));
        assert_eq!(account(&raw, &Addresses::new()), Err(1511));
    }
}
