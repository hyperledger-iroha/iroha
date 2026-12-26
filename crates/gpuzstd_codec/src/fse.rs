//! Finite-state entropy tables used by deterministic Zstd sequence coding.

use crate::bitstream::BitstreamError;
#[cfg(any(test, feature = "test-fixtures"))]
use crate::bitstream::{BitWriter, ReverseBitReader};
/// Invalid entropy tables, symbols or encoded bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FseError {
    /// A table or encoded state is inconsistent.
    InvalidTable,
    /// A symbol is outside the table alphabet.
    InvalidSymbol,
    /// Reading or writing encoded bits failed.
    Bitstream(BitstreamError),
}
impl From<BitstreamError> for FseError {
    fn from(err: BitstreamError) -> Self {
        FseError::Bitstream(err)
    }
}
const MAX_SYMBOLS: usize = 256;
const MAX_TABLE_LOG: u8 = 12;
pub(crate) struct FseCTable {
    pub(crate) table_log: u8,
    state_table: Vec<u16>,
    symbol_tt: Vec<SymbolTransform>,
}
#[derive(Clone, Copy)]
struct SymbolTransform {
    delta_find_state: i32,
    delta_nb_bits: u32,
}

impl FseCTable {
    /// Seed a Zstd stream with the last symbol, without emitting any bits.
    pub(crate) fn initial_state(&self, symbol: usize) -> u32 {
        let tt = self.symbol_tt[symbol];
        let bits = (tt.delta_nb_bits + (1 << 15)) >> 16;
        let value = (bits << 16).wrapping_sub(tt.delta_nb_bits);
        let index = ((value >> bits) as i32 + tt.delta_find_state) as usize;
        self.state_table[index] as u32
    }

    /// Return the next state and the number of low bits to emit from the old state.
    pub(crate) fn transition(&self, state: u32, symbol: usize) -> Result<(u32, u32), FseError> {
        let tt = self.symbol_tt.get(symbol).ok_or(FseError::InvalidSymbol)?;
        let bits = (state + tt.delta_nb_bits) >> 16;
        let index = (state >> bits) as i32 + tt.delta_find_state;
        let next = self
            .state_table
            .get(index as usize)
            .ok_or(FseError::InvalidTable)?;
        Ok((u32::from(*next), bits))
    }
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn normalize_counts(counts: &[u32], table_log: u8) -> Result<Vec<i16>, FseError> {
    if table_log > MAX_TABLE_LOG {
        return Err(FseError::InvalidTable);
    }
    let table_size = 1u64 << table_log;
    let total: u64 = counts.iter().map(|&v| v as u64).sum();
    if total == 0 {
        return Err(FseError::InvalidTable);
    }
    let mut norm = vec![0i16; counts.len()];
    let mut residuals = vec![0u64; counts.len()];
    let mut sum_norm: u64 = 0;
    for (i, &count) in counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let scaled = u64::from(count) * table_size;
        let n = (scaled / total).max(1);
        norm[i] = n as i16;
        sum_norm += n;
        residuals[i] = scaled % total;
    }
    // Residuals are fixed. Ties go to the lowest symbol in both directions.
    if sum_norm < table_size {
        let idx = (0..norm.len())
            .filter(|&i| norm[i] > 0)
            .min_by_key(|&i| std::cmp::Reverse(residuals[i]))
            .ok_or(FseError::InvalidTable)?;
        norm[idx] += (table_size - sum_norm) as i16;
    }
    while sum_norm > table_size {
        let idx = (0..norm.len())
            .filter(|&i| norm[i] > 1)
            .min_by_key(|&i| residuals[i])
            .ok_or(FseError::InvalidTable)?;
        norm[idx] -= 1;
        sum_norm -= 1;
    }
    Ok(norm)
}

/// Spread the declared alphabet once for whichever direction the caller needs.
/// A -1 count reserves one slot at the top of the table, outside the normal walk.
fn spread_symbols(
    normalized: &[i16],
    max_symbol: usize,
    table_log: u8,
) -> Result<Vec<u16>, FseError> {
    if max_symbol >= MAX_SYMBOLS
        || max_symbol >= normalized.len()
        || !(1..=MAX_TABLE_LOG).contains(&table_log)
    {
        return Err(FseError::InvalidTable);
    }
    let normalized = &normalized[..=max_symbol];
    let table_size = 1usize << table_log;
    let mut symbols = vec![u16::MAX; table_size];
    let mut regular_slots = table_size;
    let mut total = 0;
    for (symbol, &count) in normalized.iter().enumerate() {
        total += usize::from(count.unsigned_abs());
        if count < -1 || total > table_size {
            return Err(FseError::InvalidTable);
        }
        if count == -1 {
            regular_slots -= 1;
            symbols[regular_slots] = symbol as u16;
        }
    }
    if total != table_size || regular_slots == 0 {
        return Err(FseError::InvalidTable);
    }

    let mask = table_size - 1;
    let step = (table_size >> 1) + (table_size >> 3) + 3;
    let mut position = 0;
    for (symbol, &count) in normalized.iter().enumerate() {
        // A single regular symbol needs no walk, even on a tiny table where
        // the FSE step is a multiple of the table size.
        if count == regular_slots as i16 {
            symbols[..regular_slots].fill(symbol as u16);
            break;
        }
        for _ in 0..count {
            // A short cycle would leave holes and overrun a symbol's state range.
            if symbols[position] != u16::MAX {
                return Err(FseError::InvalidTable);
            }
            symbols[position] = symbol as u16;
            position = (position + step) & mask;
            while position >= regular_slots {
                position = (position + step) & mask;
            }
        }
    }
    Ok(symbols)
}

/// Build only the state transitions used to encode a Zstd sequence stream.
pub(crate) fn build_encoder(
    normalized: &[i16],
    max_symbol: usize,
    table_log: u8,
) -> Result<FseCTable, FseError> {
    let symbols = spread_symbols(normalized, max_symbol, table_log)?;
    let table_size = symbols.len() as u32;
    let log = u32::from(table_log);
    let mut starts = Vec::with_capacity(max_symbol + 1);
    let mut symbol_tt = Vec::with_capacity(max_symbol + 1);
    let mut total = 0u32;
    for &norm in &normalized[..=max_symbol] {
        let count = u32::from(norm.unsigned_abs());
        starts.push(total as usize);
        let (delta_find_state, delta_nb_bits) = match count {
            0 => (0, ((log + 1) << 16) - table_size),
            1 => (total as i32 - 1, (log << 16) - table_size),
            _ => {
                let bits = log - (count - 1).ilog2();
                (total as i32 - count as i32, (bits << 16) - (count << bits))
            }
        };
        symbol_tt.push(SymbolTransform {
            delta_find_state,
            delta_nb_bits,
        });
        total += count;
    }
    let mut state_table = vec![0u16; symbols.len()];
    for (index, symbol) in symbols.into_iter().enumerate() {
        let slot = &mut starts[usize::from(symbol)];
        state_table[*slot] = (table_size + index as u32) as u16;
        *slot += 1;
    }
    Ok(FseCTable {
        table_log,
        state_table,
        symbol_tt,
    })
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) struct FseDTable {
    table_log: u8,
    decode: Vec<DecodeEntry>,
}

#[cfg(any(test, feature = "test-fixtures"))]
struct DecodeEntry {
    symbol: u16,
    nb_bits: u8,
    new_state: u32,
}

/// Build the inverse table only for the GPU parity oracle.
#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn build_decoder(
    normalized: &[i16],
    max_symbol: usize,
    table_log: u8,
) -> Result<FseDTable, FseError> {
    let symbols = spread_symbols(normalized, max_symbol, table_log)?;
    let table_size = symbols.len() as u32;
    let mut next: Vec<_> = normalized[..=max_symbol]
        .iter()
        .map(|count| u32::from(count.unsigned_abs()))
        .collect();
    let mut decode = Vec::with_capacity(symbols.len());
    for symbol in symbols {
        let state = &mut next[usize::from(symbol)];
        let bits = u32::from(table_log) - state.ilog2();
        decode.push(DecodeEntry {
            symbol,
            nb_bits: bits as u8,
            new_state: (*state << bits) - table_size,
        });
        *state += 1;
    }
    Ok(FseDTable { table_log, decode })
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn encode_symbols(symbols: &[u16], ct: &FseCTable) -> Result<Vec<u8>, FseError> {
    if symbols.is_empty() {
        return Ok(0u32.to_le_bytes().to_vec());
    }
    let mut writer = BitWriter::with_capacity(symbols.len().saturating_mul(4).saturating_add(8));
    let mut total_bits: u32 = 0;
    let mut state = 1u32 << ct.table_log;
    for &symbol in symbols.iter().rev() {
        let (next, nb_bits_out) = ct.transition(state, symbol.into())?;
        total_bits = total_bits
            .checked_add(nb_bits_out)
            .ok_or(FseError::InvalidTable)?;
        writer.write_low_bits(state.into(), nb_bits_out)?;
        state = next;
    }
    let flush_bits = ct.table_log as u32;
    total_bits = total_bits
        .checked_add(flush_bits)
        .ok_or(FseError::InvalidTable)?;
    writer.write_low_bits(state.into(), flush_bits)?;
    let payload = writer.finish()?;
    let mut out = Vec::with_capacity(payload.len().saturating_add(4));
    out.extend_from_slice(&total_bits.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}
/// Decode an `encode_symbols` payload; test oracle for the FSE encoder.
#[cfg(any(test, feature = "test-fixtures"))]
pub(crate) fn decode_symbols(
    encoded: &[u8],
    out_len: usize,
    dt: &FseDTable,
) -> Result<Vec<u16>, FseError> {
    if out_len == 0 {
        return Ok(Vec::new());
    }
    if encoded.len() < 4 {
        return Err(FseError::InvalidTable);
    }
    let bit_len = u32::from_le_bytes([encoded[0], encoded[1], encoded[2], encoded[3]]);
    let payload = &encoded[4..];
    if bit_len > payload.len().saturating_mul(8) as u32 {
        return Err(FseError::InvalidTable);
    }
    let mut reader = ReverseBitReader::new(payload, bit_len);
    let mut state = reader.read_bits(dt.table_log as u32)? as u32;
    let mut output = Vec::with_capacity(out_len);
    for _ in 0..out_len {
        let entry = dt
            .decode
            .get(state as usize)
            .ok_or(FseError::InvalidTable)?;
        output.push(entry.symbol);
        let bits = reader.read_bits(entry.nb_bits as u32)? as u32;
        state = entry.new_state + bits;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_adjusts_the_lowest_tied_symbol() {
        assert_eq!(normalize_counts(&[0, 1, 1, 1], 5).unwrap(), [0, 12, 10, 10]);
        assert_eq!(
            normalize_counts(&[10, 10, 1, 1, 1], 3).unwrap(),
            [2, 3, 1, 1, 1]
        );
        assert_eq!(normalize_counts(&[1, 1, 1], 1), Err(FseError::InvalidTable));
    }

    #[test]
    fn initial_states_decode_to_their_symbols() {
        let norm = [15, 10, 6, -1];
        let ct = build_encoder(&norm, 3, 5).unwrap();
        let dt = build_decoder(&norm, 3, 5).unwrap();
        for symbol in 0..4 {
            let state = ct.initial_state(symbol);
            let index = state - (1 << ct.table_log);
            assert_eq!(dt.decode[index as usize].symbol as usize, symbol);
        }
        assert_eq!(ct.transition(32, 4), Err(FseError::InvalidSymbol));
        assert!(dt.decode.get(32).is_none());
        assert!(matches!(
            build_encoder(&[32], 1, 5),
            Err(FseError::InvalidTable)
        ));
    }

    #[test]
    fn table_builders_reject_invalid_counts_and_incomplete_spreads() {
        for (normalized, max_symbol, log) in [
            (&[][..], 0, 5),
            (&[32], MAX_SYMBOLS, 5),
            (&[1], 0, 0),
            (&[32], 0, MAX_TABLE_LOG + 1),
            (&[31], 0, 5),
            (&[33], 0, 5),
            (&[32, -2], 1, 5),
            (&[i16::MIN], 0, 5),
            (&[-1; 32], 31, 5),
            (&[4, 4], 1, 3),
        ] {
            assert!(matches!(
                build_encoder(normalized, max_symbol, log),
                Err(FseError::InvalidTable)
            ));
            assert!(matches!(
                build_decoder(normalized, max_symbol, log),
                Err(FseError::InvalidTable)
            ));
        }
    }

    #[test]
    fn reserved_slots_and_zero_counts_preserve_state_order() {
        let normalized = [0, -1, 2, -1];
        let ct = build_encoder(&normalized, 3, 2).unwrap();
        let dt = build_decoder(&normalized, 3, 2).unwrap();
        assert_eq!(ct.state_table, [7, 4, 5, 6]);
        let symbols = [2, 3, 1, 2, 2, 1];
        let encoded = encode_symbols(&symbols, &ct).unwrap();
        assert_eq!(
            decode_symbols(&encoded, symbols.len(), &dt).unwrap(),
            symbols
        );
    }

    #[test]
    fn single_symbol_needs_only_the_final_state() {
        let ct = build_encoder(&[8], 0, 3).unwrap();
        let dt = build_decoder(&[8], 0, 3).unwrap();
        let encoded = encode_symbols(&[0; 5], &ct).unwrap();
        assert_eq!(encoded, [3, 0, 0, 0, 0]);
        assert_eq!(decode_symbols(&encoded, 5, &dt).unwrap(), [0; 5]);
    }

    #[test]
    fn fse_roundtrip() {
        let symbols = vec![0u16, 1, 2, 3, 2, 1, 0, 3, 3, 2, 1];
        let mut counts = vec![0u32; 4];
        for &sym in &symbols {
            counts[sym as usize] += 1;
        }
        let norm = normalize_counts(&counts, 5).expect("normalize");
        let ct = build_encoder(&norm, 3, 5).expect("encoder");
        let dt = build_decoder(&norm, 3, 5).expect("decoder");
        let encoded = encode_symbols(&symbols, &ct).expect("encode");
        assert_eq!(encoded, [27, 0, 0, 0, 0x38, 0xe4, 0xb0, 0x02]);
        let decoded = decode_symbols(&encoded, symbols.len(), &dt).expect("decode");
        assert_eq!(decoded, symbols);
    }
    #[test]
    fn fse_empty_payload_is_header_only() {
        let counts = vec![1u32, 1, 1, 1];
        let norm = normalize_counts(&counts, 5).expect("normalize");
        let ct = build_encoder(&norm, 3, 5).expect("encoder");
        let dt = build_decoder(&norm, 3, 5).expect("decoder");
        let encoded = encode_symbols(&[], &ct).expect("encode");
        assert_eq!(encoded, vec![0u8, 0, 0, 0]);
        let decoded = decode_symbols(&encoded, 0, &dt).expect("decode");
        assert!(decoded.is_empty());
    }
}
