//! Losslessly pack length-one byte fields and lowercase hexadecimal runs before zstd.
use super::{Error, WireLayout, buffer, reserve_decode_allocation};
use crate::core::{read_len_from_slice_with_flags, varint_len_prefix_len, write_varint_len_to_vec};

const MIN_RUN: usize = 8;
const HEX: &[u8; 16] = b"0123456789abcdef";

fn digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

// The prefix gives the *byte length* of all run descriptors. The reader can
// advance through descriptors and literals together without an offset table.
pub(super) fn pack(wire: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    // Keep the temporary writer buffers for a 64-record window bounded.
    if !(2 * MIN_RUN..=1024 * 1024).contains(&wire.len()) {
        return Ok(None);
    }
    let mut metadata = Vec::new();
    let mut body = Vec::new();
    let mut last = 0;
    let mut pos = 0;
    while let Some(rest) = wire.get(pos..).filter(|s| s.len() >= 2 * MIN_RUN) {
        let (count, hex) = if rest[0] == 1 && rest[2] == 1 {
            (
                rest.chunks_exact(2).take_while(|p| p[0] == 1).count(),
                false,
            )
        } else if digit(rest[0]).is_some() {
            let consecutive = rest.iter().take_while(|&&b| digit(b).is_some()).count();
            if consecutive < 2 * MIN_RUN {
                pos += consecutive;
                continue;
            }
            (consecutive / 2, true)
        } else {
            pos += 1;
            continue;
        };
        if count < MIN_RUN {
            pos += 1;
            continue;
        }
        if body.capacity() == 0 {
            body = buffer(wire.len())?;
        }
        metadata
            .try_reserve(20)
            .map_err(|_| Error::AllocationFailed {
                bytes: (metadata.len() + 20) as u64,
            })?;
        write_varint_len_to_vec(&mut metadata, (pos - last) as u64);
        write_varint_len_to_vec(&mut metadata, (2 * count + usize::from(hex)) as u64);
        body.extend_from_slice(&wire[last..pos]);
        let pairs = rest[..2 * count].chunks_exact(2);
        if hex {
            body.extend(pairs.map(|p| (digit(p[0]).unwrap() << 4) | digit(p[1]).unwrap()));
        } else {
            body.extend(pairs.map(|p| p[1]));
        }
        pos += 2 * count;
        last = pos;
    }
    let header = varint_len_prefix_len(metadata.len());
    let size = header + metadata.len() + body.len() + wire.len() - last;
    if size >= wire.len() {
        return Ok(None);
    }
    let mut packed = buffer(size)?;
    write_varint_len_to_vec(&mut packed, metadata.len() as u64);
    packed.extend_from_slice(&metadata);
    packed.extend_from_slice(&body);
    packed.extend_from_slice(&wire[last..]);
    Ok(Some(packed))
}

fn number(input: &mut &[u8]) -> Result<usize, Error> {
    let (value, used) = read_len_from_slice_with_flags(input, WireLayout::Dense.code())?;
    *input = &input[used..];
    Ok(value)
}

pub(super) fn restore(mut packed: &[u8], expected: usize) -> Result<Vec<u8>, Error> {
    let meta_len = number(&mut packed)?;
    let (mut metadata, mut body) = packed
        .split_at_checked(meta_len)
        .ok_or(Error::LengthMismatch)?;
    if metadata.is_empty() {
        return Err(Error::LengthMismatch);
    }
    reserve_decode_allocation(expected)?;
    let mut out = buffer(expected)?;
    while !metadata.is_empty() {
        let literal = number(&mut metadata)?;
        let kind = number(&mut metadata)?;
        let count = kind / 2;
        let produced = literal
            .checked_add(kind & !1)
            .ok_or(Error::LengthMismatch)?;
        if count < MIN_RUN || produced > expected - out.len() {
            return Err(Error::LengthMismatch);
        }
        let (unchanged, rest) = body
            .split_at_checked(literal)
            .ok_or(Error::LengthMismatch)?;
        let (values, tail) = rest.split_at_checked(count).ok_or(Error::LengthMismatch)?;
        out.extend_from_slice(unchanged);
        if kind & 1 == 0 {
            out.extend(values.iter().flat_map(|&value| [1, value]));
        } else {
            out.extend(
                values
                    .iter()
                    .flat_map(|&v| [HEX[usize::from(v >> 4)], HEX[usize::from(v & 15)]]),
            );
        }
        body = tail;
    }
    if body.len() != expected - out.len() {
        return Err(Error::LengthMismatch);
    }
    out.extend_from_slice(body);
    Ok(out)
}
