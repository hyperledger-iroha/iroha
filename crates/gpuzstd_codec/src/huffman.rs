//! Deterministic Huffman tables and literal coding for Zstd frames.

use std::{cmp::Reverse, collections::BinaryHeap};

use crate::bitstream::{BitWriter, BitstreamError, MAX_BITS};

/// Invalid literal input, Huffman tables or encoded bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuffmanError {
    /// A code would exceed the supported tree depth.
    TooDeep,
    /// Reading or writing encoded bits failed.
    Bitstream(BitstreamError),
    /// The code table is inconsistent.
    InvalidTable,
}

impl From<BitstreamError> for HuffmanError {
    fn from(err: BitstreamError) -> Self {
        HuffmanError::Bitstream(err)
    }
}

const MAX_SYMBOLS: usize = 256;
const MAX_NODES: usize = 2 * MAX_SYMBOLS;

#[derive(Debug)]
pub(crate) struct HuffmanTable {
    pub(crate) lengths: [u8; MAX_SYMBOLS],
    pub(crate) codes: [u64; MAX_SYMBOLS],
    pub(crate) max_len: u8,
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn encode_literals(input: &[u8]) -> Result<(Vec<u8>, HuffmanTable), HuffmanError> {
    let table = build_table_for_input(input)?;
    let encoded = encode_with_table(input, &table)?;
    Ok((encoded, table))
}

pub(crate) fn encode_with_table(
    input: &[u8],
    table: &HuffmanTable,
) -> Result<Vec<u8>, HuffmanError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let capacity_bits = input.len() as u64 * u64::from(table.max_len) + 1;
    let mut writer = BitWriter::with_capacity(capacity_bits.div_ceil(8) as usize);
    for &byte in input.iter().rev() {
        let symbol = usize::from(byte);
        writer.write_low_bits(table.codes[symbol], u32::from(table.lengths[symbol]))?;
    }
    Ok(writer.finish_zstd()?)
}

pub(crate) fn build_table_for_input(input: &[u8]) -> Result<HuffmanTable, HuffmanError> {
    let mut counts = [0u32; MAX_SYMBOLS];
    for &byte in input {
        let count = &mut counts[usize::from(byte)];
        *count = count.saturating_add(1);
    }

    // Match the GPU's ordering by weight, then smallest symbol in the subtree,
    // then node index. Leaves occupy their symbol's index, followed by at most
    // MAX_SYMBOLS - 1 internal nodes in merge order.
    let mut nodes = BinaryHeap::with_capacity(MAX_SYMBOLS);
    for (symbol, &weight) in counts.iter().enumerate() {
        if weight > 0 {
            let index = symbol as u16;
            nodes.push(Reverse((weight, index, index)));
        }
    }
    let mut parents = [None; MAX_NODES];
    let mut next = MAX_SYMBOLS as u16;
    while nodes.len() > 1 {
        let Reverse((a_weight, a_min, a)) = nodes.pop().ok_or(HuffmanError::InvalidTable)?;
        let Reverse((b_weight, b_min, b)) = nodes.pop().ok_or(HuffmanError::InvalidTable)?;
        parents[usize::from(a)] = Some(next);
        parents[usize::from(b)] = Some(next);
        nodes.push(Reverse((
            a_weight.saturating_add(b_weight),
            a_min.min(b_min),
            next,
        )));
        next += 1;
    }

    let mut lengths = [0u8; MAX_SYMBOLS];
    let mut max_len = 0u8;
    for (symbol, &weight) in counts.iter().enumerate() {
        if weight == 0 {
            continue;
        }
        let mut depth = 0u8;
        let mut node = symbol;
        while let Some(parent) = parents[node] {
            node = usize::from(parent);
            depth += 1;
        }
        // A one-symbol alphabet still consumes one bit per occurrence.
        lengths[symbol] = depth.max(1);
        max_len = max_len.max(lengths[symbol]);
    }
    let codes = canonical_codes(&lengths)?;
    Ok(HuffmanTable {
        lengths,
        codes,
        max_len,
    })
}

/// Zstd assigns the lowest codes to the longest lengths, with symbols in
/// increasing order within each length. The decoder reads the stream backwards.
fn canonical_codes(lengths: &[u8; MAX_SYMBOLS]) -> Result<[u64; MAX_SYMBOLS], HuffmanError> {
    let mut ranks = [0u64; MAX_BITS as usize + 1];
    for &len in lengths {
        *ranks
            .get_mut(usize::from(len))
            .ok_or(HuffmanError::TooDeep)? += 1;
    }
    let mut start = 0;
    for rank in ranks[1..].iter_mut().rev() {
        let count = *rank;
        *rank = start;
        start = (start + count) >> 1;
    }
    let mut codes = [0; MAX_SYMBOLS];
    for (code, &len) in codes.iter_mut().zip(lengths) {
        if len != 0 {
            let rank = &mut ranks[usize::from(len)];
            *code = *rank;
            *rank += 1;
        }
    }
    Ok(codes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huffman_roundtrip() {
        let payload = b"gpuzstd huffman roundtrip literals";
        let (encoded, table) = encode_literals(payload).unwrap();
        // Check every emitted field in decoder order, including the end marker.
        let bit_count: u32 = payload
            .iter()
            .map(|&b| u32::from(table.lengths[b as usize]))
            .sum();
        let mut reader = crate::bitstream::ReverseBitReader::new(&encoded, bit_count + 1);
        assert_eq!(reader.read_bits(1), Ok(1));
        for &b in payload {
            let index = b as usize;
            assert_eq!(
                reader.read_bits(table.lengths[index].into()),
                Ok(table.codes[index])
            );
        }
        assert_eq!(reader.read_bits(1), Err(BitstreamError::UnexpectedEof));
    }

    #[test]
    fn huffman_empty_input() {
        let (encoded, table) = encode_literals(b"").expect("empty input");
        assert!(encoded.is_empty());
        assert_eq!(table.max_len, 0);
        assert_eq!(table.lengths, [0; MAX_SYMBOLS]);
        assert_eq!(table.codes, [0; MAX_SYMBOLS]);
    }

    #[test]
    fn huffman_single_symbol() {
        let payload = vec![0xaa; 32];
        let (encoded, table) = encode_literals(&payload).expect("encode");
        assert_eq!(encoded, [0, 0, 0, 0, 1]);
        assert_eq!(table.lengths[0xaa], 1);
        assert_eq!(table.codes[0xaa], 0);
    }

    #[test]
    fn tied_subtree_matches_canonical_bytes() {
        // The merged a/b node weighs as much as c or d. Its minimum symbol wins.
        let payload = b"abccdd";
        let (encoded, table) = encode_literals(payload).unwrap();
        let symbols = usize::from(b'a')..=usize::from(b'd');
        assert_eq!(&table.lengths[symbols.clone()], &[3, 3, 2, 1]);
        assert_eq!(&table.codes[symbols], &[0, 1, 1, 1]);
        assert_eq!(encoded, [0x57, 0x10]);
    }

    #[test]
    fn full_alphabet_uses_eight_bit_symbols_and_excess_depth_is_rejected() {
        let payload: Vec<_> = (0..=u8::MAX).collect();
        let (encoded, table) = encode_literals(&payload).unwrap();
        assert_eq!(table.lengths, [8; MAX_SYMBOLS]);
        assert!(encoded[..MAX_SYMBOLS].iter().rev().eq(&payload));
        assert_eq!(encoded[MAX_SYMBOLS], 1);
        assert_eq!(
            canonical_codes(&[MAX_BITS as u8 + 1; MAX_SYMBOLS]),
            Err(HuffmanError::TooDeep)
        );
    }
}
