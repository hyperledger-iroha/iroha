//! The embedded descriptor contains the full signed entry followed by one
//! entry PC. Only substitute a descriptor whose entire body matches the
//! authenticated source. The manifest reader performs the typed callback
//! conversion, including optional filter owners, before this comparison.
use super::Checked;
use ivm_abi::{codec::decode_canonical_norito, metadata::EmbeddedContractInterfaceV1 as Interface};
use norito::core::{
    Header, frame_bare_with_header_flags, header_flags::COMPACT_LEN,
    read_len_from_slice_with_flags, write_len_to_vec_with_flags,
};

fn field<'a>(rest: &mut &'a [u8]) -> Checked<&'a [u8]> {
    let (len, n) = read_len_from_slice_with_flags(rest, COMPACT_LEN).map_err(|_| 1505u32)?;
    let (data, tail) = rest
        .get(n..)
        .and_then(|bytes| bytes.split_at_checked(len))
        .ok_or(1505u32)?;
    *rest = tail;
    Ok(data)
}
fn push(out: &mut Vec<u8>, field: &[u8]) {
    write_len_to_vec_with_flags(out, field.len() as u64, COMPACT_LEN);
    out.extend_from_slice(field);
}

fn entries(frame: &[u8]) -> Checked<(&[u8], &[u8], &[u8])> {
    let bare = frame.get(Header::SIZE..).ok_or(1505u32)?;
    let mut cursor = bare;
    for _ in 0..8 {
        field(&mut cursor)?;
    }
    let prefix = &bare[..bare.len() - cursor.len()];
    let vec = field(&mut cursor)?;
    Ok((prefix, vec, cursor))
}
fn signed_entries(frame: &[u8]) -> Checked<&[u8]> {
    let mut some = entries(frame)?.1.strip_prefix(&[1]).ok_or(1506u32)?;
    let vec = field(&mut some)?;
    if !some.is_empty() {
        return Err(1506);
    }
    Ok(vec)
}

fn substitute(mut data: &[u8], mut source: &[u8], mut target: &[u8]) -> Checked<Vec<u8>> {
    let count = data.first_chunk::<8>().ok_or(1506u32)?;
    let mut out = count.to_vec();
    data = &data[8..];
    source = source.strip_prefix(count).ok_or(1506u32)?;
    target = target.strip_prefix(count).ok_or(1506u32)?;
    for _ in 0..u64::from_le_bytes(*count) {
        let descriptor = field(&mut data)?;
        let old = field(&mut source)?;
        let new = field(&mut target)?;
        let pc = descriptor.strip_prefix(old).ok_or(1507u32)?;
        if pc.len() != 9 || pc[0] != 8 {
            return Err(1507);
        }
        push(&mut out, &[new, pc].concat());
    }
    if !data.is_empty() || !source.is_empty() || !target.is_empty() {
        return Err(1507);
    }
    Ok(out)
}

/// The same operation in the opposite direction must restore every byte,
/// including the predecessor checksum, schema, and entry PCs.
fn replace(frame: &[u8], source: &[u8], target: &[u8]) -> Checked<Vec<u8>> {
    let (prefix, old, suffix) = entries(frame)?;
    let mut bare = prefix.to_vec();
    push(
        &mut bare,
        &substitute(old, signed_entries(source)?, signed_entries(target)?)?,
    );
    bare.extend_from_slice(suffix);
    frame_bare_with_header_flags::<Interface>(&bare, COMPACT_LEN).map_err(|_| 1508)
}

pub(super) fn project(frame: &[u8], signed: &[u8], view: &[u8]) -> Checked<Interface> {
    let mapped = replace(frame, signed, view)?;
    if replace(&mapped, view, signed)? != frame {
        return Err(1508);
    }
    let iface = decode_canonical_norito::<Interface>(&mapped).map_err(|_| 1509u32)?;
    if norito::encode_canonical(&iface).map_err(|_| 1509u32)? != mapped {
        return Err(1509);
    }
    Ok(iface)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vec_of_one(value: &[u8]) -> Vec<u8> {
        let mut data = 1u64.to_le_bytes().to_vec();
        push(&mut data, value);
        data
    }

    #[test]
    fn no_callback_substitution_without_exact_signed_input_and_single_pc() {
        let source = vec_of_one(b"original");
        let target = vec_of_one(b"changed");
        let pc = [8, 4, 0, 0, 0, 0, 0, 0, 0];
        let old = vec_of_one(&[b"original".as_slice(), &pc].concat());
        let new = vec_of_one(&[b"changed".as_slice(), &pc].concat());
        assert_eq!(substitute(&old, &source, &target), Ok(new.clone()));
        assert_eq!(substitute(&new, &target, &source), Ok(old.clone()));
        assert_eq!(substitute(&new, &source, &target), Err(1507));
        assert_eq!(substitute(&source, &source, &target), Err(1507));
        assert_eq!(substitute(&old, &source, &[]), Err(1506));
        for i in 0..old.len() {
            assert!(substitute(&old[..i], &source, &target).is_err());
        }
    }
}
