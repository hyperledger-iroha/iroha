//! Deterministic Huffman tables and literal coding for Zstd frames.

use std::{cmp::Reverse, collections::BinaryHeap};

use crate::bitstream::{BitReader, BitWriter, BitstreamError, MAX_BITS};

/// Invalid literal input, Huffman tables or encoded bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuffmanError {
    /// A table cannot be constructed from empty input.
    EmptyInput,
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

#[derive(Debug, Clone)]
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
    let mut codes = [0; MAX_SYMBOLS];
    if max_len > 0 {
        for (symbol, _, bits) in canonical_codes(&lengths)? {
            codes[usize::from(symbol)] = bits;
        }
    }
    Ok(HuffmanTable {
        lengths,
        codes,
        max_len,
    })
}

/// Assign codes by increasing (length, symbol), reversing each for LSB-first I/O.
/// Parsed headers supply only lengths, so both coding directions use this rule.
fn canonical_codes(
    lengths: &[u8; MAX_SYMBOLS],
) -> Result<impl Iterator<Item = (u8, u8, u64)>, HuffmanError> {
    let mut pairs = Vec::new();
    for (symbol, &len) in lengths.iter().enumerate() {
        if u32::from(len) > MAX_BITS {
            return Err(HuffmanError::TooDeep);
        }
        if len != 0 {
            pairs.push((len, symbol as u8));
        }
    }
    if pairs.is_empty() {
        return Err(HuffmanError::EmptyInput);
    }
    pairs.sort_unstable();
    let mut code = 0u64;
    let mut previous_len = 0;
    Ok(pairs.into_iter().map(move |(len, symbol)| {
        code <<= len - previous_len;
        previous_len = len;
        let bits = code.reverse_bits() >> (u64::BITS - u32::from(len));
        code = code.saturating_add(1);
        (symbol, len, bits)
    }))
}

#[derive(Default)]
struct DecodeNode {
    children: [Option<u16>; 2],
    symbol: Option<u8>,
}

fn decode_tree(lengths: &[u8; MAX_SYMBOLS]) -> Result<Vec<DecodeNode>, HuffmanError> {
    let mut tree = Vec::with_capacity(MAX_NODES);
    tree.push(DecodeNode::default());
    for (symbol, len, bits) in canonical_codes(lengths)? {
        let mut node = 0usize;
        for index in 0..len {
            let bit = ((bits >> index) & 1) as usize;
            if let Some(child) = tree[node].children[bit] {
                node = usize::from(child);
            } else {
                if tree.len() >= MAX_NODES {
                    return Err(HuffmanError::InvalidTable);
                }
                tree[node].children[bit] = Some(tree.len() as u16);
                node = tree.len();
                tree.push(DecodeNode::default());
            }
        }
        tree[node].symbol = Some(symbol);
    }
    Ok(tree)
}

pub(crate) fn decode_literals(
    encoded: &[u8],
    table: &HuffmanTable,
    output_len: usize,
) -> Result<Vec<u8>, HuffmanError> {
    if output_len == 0 {
        return Ok(Vec::new());
    }
    let mut reader = BitReader::new(encoded);
    let tree = decode_tree(&table.lengths)?;
    let mut output = Vec::with_capacity(output_len);
    for _ in 0..output_len {
        let mut node = &tree[0];
        loop {
            if let Some(symbol) = node.symbol {
                output.push(symbol);
                break;
            }
            let bit = reader.read_bits(1)? as usize;
            let child = node.children[bit].ok_or(HuffmanError::InvalidTable)?;
            node = &tree[usize::from(child)];
        }
    }
    output.reverse();
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huffman_roundtrip() {
        let payload = b"gpuzstd huffman roundtrip literals";
        let (encoded, table) = encode_literals(payload).expect("encode");
        let decoded = decode_literals(&encoded, &table, payload.len()).expect("decode");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn huffman_empty_input() {
        let (encoded, table) = encode_literals(b"").expect("empty input");
        assert!(encoded.is_empty());
        assert_eq!(table.max_len, 0);
        assert_eq!(table.lengths, [0; MAX_SYMBOLS]);
        assert_eq!(table.codes, [0; MAX_SYMBOLS]);
        assert!(decode_literals(&[], &table, 0).unwrap().is_empty());
        assert_eq!(
            decode_literals(&[], &table, 1),
            Err(HuffmanError::EmptyInput)
        );
    }

    #[test]
    fn huffman_single_symbol() {
        let payload = vec![0xaa; 32];
        let (encoded, table) = encode_literals(&payload).expect("encode");
        assert_eq!(encoded, [0, 0, 0, 0, 1]);
        let decoded = decode_literals(&encoded, &table, payload.len()).expect("decode");
        assert_eq!(decoded, payload);
        assert_eq!(table.lengths[0xaa], 1);
        assert_eq!(
            decode_literals(&[1], &table, 1),
            Err(HuffmanError::InvalidTable)
        );
    }

    #[test]
    fn tied_subtree_matches_canonical_bytes_and_decodes_from_lengths() {
        // The merged a/b node weighs as much as c or d. Its minimum symbol wins.
        let payload = b"abccdd";
        let (encoded, mut table) = encode_literals(payload).unwrap();
        let symbols = usize::from(b'a')..=usize::from(b'd');
        assert_eq!(&table.lengths[symbols.clone()], &[3, 3, 2, 1]);
        assert_eq!(&table.codes[symbols], &[3, 7, 1, 0]);
        assert_eq!(encoded, [0xd4, 0x17]);

        // Frame headers carry lengths only.
        table.codes.fill(0);
        assert_eq!(
            decode_literals(&encoded, &table, payload.len()).unwrap(),
            payload
        );
    }

    #[test]
    fn full_alphabet_fits_the_tree_and_excess_nodes_are_rejected() {
        let payload: Vec<_> = (0..=u8::MAX).collect();
        let (encoded, table) = encode_literals(&payload).unwrap();
        assert_eq!(table.lengths, [8; MAX_SYMBOLS]);
        assert_eq!(
            decode_literals(&encoded, &table, payload.len()).unwrap(),
            payload
        );
        // 256 leaves with ten-bit codes require two nodes above the full tree.
        assert!(matches!(
            decode_tree(&[10; MAX_SYMBOLS]),
            Err(HuffmanError::InvalidTable)
        ));
        assert!(matches!(
            decode_tree(&[MAX_BITS as u8 + 1; MAX_SYMBOLS]),
            Err(HuffmanError::TooDeep)
        ));
    }
}
