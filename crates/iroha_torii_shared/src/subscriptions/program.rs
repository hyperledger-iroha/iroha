//! Canonical V1 literal tables for the two subscription programs.
//! Inspectors must rebuild and compare the complete program after decoding.
use ivm_abi::{
    codec::encode_canonical_norito,
    metadata::{
        LITERAL_SECTION_MAGIC, LiteralKindV1, MAX_PROGRAM_IMAGE_BYTES_V1, ProgramMetadata,
        decode_literal_descriptor, encode_literal_descriptor,
    },
    pointer_abi::{PointerType, encode_tlv, validate_tlv_bytes},
};
pub(super) fn literal(kind: PointerType, value: &impl norito::NoritoSerialize) -> Option<Vec<u8>> {
    encode_tlv(kind, &encode_canonical_norito(value).ok()?).ok()
}

pub(super) fn encode<const N: usize>(
    literals: [Vec<u8>; N],
    instructions: &[u32],
) -> Option<Vec<u8>> {
    let size = literals
        .iter()
        .try_fold(0_usize, |n, bytes| n.checked_add(bytes.len()))?;
    let pad = (4 - size % 4) % 4;
    // Descriptors are section-relative. Each follows the four-word table header.
    let mut offset = N.checked_mul(8)?.checked_add(16)?;
    let image_len = offset
        .checked_add(size)?
        .checked_add(pad)?
        .checked_add(instructions.len().checked_mul(4)?)?;
    if image_len > MAX_PROGRAM_IMAGE_BYTES_V1 {
        return None;
    }
    let mut bytes = ProgramMetadata::default().encode();
    bytes.try_reserve_exact(image_len).ok()?;
    bytes.extend_from_slice(&LITERAL_SECTION_MAGIC);
    for n in [literals.len(), pad, size] {
        bytes.extend_from_slice(&u32::try_from(n).ok()?.to_le_bytes());
    }
    for entry in &literals {
        let descriptor =
            encode_literal_descriptor(LiteralKindV1::PointerTlv, u64::try_from(offset).ok()?)?;
        bytes.extend_from_slice(&descriptor.to_le_bytes());
        offset += entry.len();
    }
    for entry in literals {
        bytes.extend_from_slice(&entry);
    }
    bytes.extend(std::iter::repeat_n(0, pad));
    for word in instructions {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    Some(bytes)
}

pub(super) fn payloads<'a, const N: usize>(
    bytes: &'a [u8],
    types: &[PointerType; N],
) -> Option<[&'a [u8]; N]> {
    // Only the canonical header immediately followed by the literal section
    // is allowed. Do not decode a foreign contract or debug section.
    let header = ProgramMetadata::default().encode();
    if !bytes
        .strip_prefix(header.as_slice())?
        .starts_with(&LITERAL_SECTION_MAGIC)
    {
        return None;
    }
    let section = ProgramMetadata::parse(bytes).ok()?.literal_section?;
    if section.count != N {
        return None;
    }
    let descriptors = bytes.get(section.entries_start..section.data_start)?;
    let mut offsets = [section.data_end; N];
    for (offset, raw) in offsets.iter_mut().zip(descriptors.chunks_exact(8)) {
        let (kind, relative) =
            decode_literal_descriptor(u64::from_le_bytes(raw.try_into().ok()?)).ok()?;
        if kind != LiteralKindV1::PointerTlv {
            return None;
        }
        *offset = section.start.checked_add(usize::try_from(relative).ok()?)?;
        if !(section.data_start..section.data_end).contains(offset) {
            return None;
        }
    }
    if offsets.first().copied() != Some(section.data_start) {
        return None;
    }
    let mut values = [&[][..]; N];
    for (index, kind) in types.iter().enumerate() {
        let tlv = validate_tlv_bytes(
            bytes
                .get(offsets[index]..offsets.get(index + 1).copied().unwrap_or(section.data_end))?,
        )
        .ok()?;
        if tlv.type_id != *kind {
            return None;
        }
        values[index] = tlv.payload;
    }
    Some(values)
}
