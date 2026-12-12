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

pub(crate) struct FseDTable {
    pub(crate) table_log: u8,
    decode: Vec<DecodeEntry>,
}

impl FseDTable {
    /// Decoding states are zero-based table indices.
    pub(crate) fn entry(&self, state: u32) -> Option<DecodeEntry> {
        self.decode.get(state as usize).copied()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DecodeEntry {
    pub(crate) symbol: u16,
    pub(crate) nb_bits: u8,
    pub(crate) new_state: u32,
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
pub(crate) fn build_tables(
    normalized: &[i16],
    max_symbol: usize,
    table_log: u8,
) -> Result<(FseCTable, FseDTable), FseError> {
    if max_symbol >= MAX_SYMBOLS || max_symbol >= normalized.len() || table_log > MAX_TABLE_LOG {
        return Err(FseError::InvalidTable);
    }
    let table_size = 1u32 << table_log;
    let table_mask = table_size - 1;
    let step = (table_size >> 1) + (table_size >> 3) + 3;
    let mut table_symbol = vec![0u16; table_size as usize];
    let mut high_threshold = table_size - 1;
    let mut cumul = vec![0u32; max_symbol + 2];
    for symbol in 0..=max_symbol {
        let norm = normalized[symbol];
        if norm == -1 {
            cumul[symbol + 1] = cumul[symbol] + 1;
            table_symbol[high_threshold as usize] = symbol as u16;
            if high_threshold == 0 {
                return Err(FseError::InvalidTable);
            }
            high_threshold -= 1;
        } else {
            let count = norm.max(0) as u32;
            cumul[symbol + 1] = cumul[symbol] + count;
        }
    }
    if cumul[max_symbol + 1] != table_size {
        return Err(FseError::InvalidTable);
    }
    let mut position = 0u32;
    for (symbol, &count) in normalized.iter().enumerate().take(max_symbol + 1) {
        if count <= 0 {
            continue;
        }
        for _ in 0..count {
            table_symbol[position as usize] = symbol as u16;
            position = (position + step) & table_mask;
            while position > high_threshold {
                position = (position + step) & table_mask;
            }
        }
    }
    if position != 0 {
        return Err(FseError::InvalidTable);
    }
    let mut state_table = vec![0u16; table_size as usize];
    for (u, &symbol) in table_symbol.iter().enumerate() {
        let symbol = symbol as usize;
        let pos = cumul[symbol] as usize;
        state_table[pos] = (table_size as u16).wrapping_add(u as u16);
        cumul[symbol] += 1;
    }
    let mut symbol_tt = vec![
        SymbolTransform {
            delta_find_state: 0,
            delta_nb_bits: 0,
        };
        max_symbol + 1
    ];
    let mut total = 0u32;
    for s in 0..=max_symbol {
        let norm = normalized[s];
        if norm == 0 {
            symbol_tt[s].delta_nb_bits = ((table_log as u32 + 1) << 16) - table_size;
            symbol_tt[s].delta_find_state = 0;
            continue;
        }
        if norm == -1 || norm == 1 {
            symbol_tt[s].delta_nb_bits = ((table_log as u32) << 16) - table_size;
            symbol_tt[s].delta_find_state = total as i32 - 1;
            total += 1;
            continue;
        }
        let count = norm as u32;
        let max_bits_out = table_log as u32 - highbit(count - 1);
        let min_state_plus = count << max_bits_out;
        symbol_tt[s].delta_nb_bits = (max_bits_out << 16) - min_state_plus;
        symbol_tt[s].delta_find_state = total as i32 - count as i32;
        total += count;
    }
    let mut symbol_next: Vec<u32> = vec![0; max_symbol + 1];
    for s in 0..=max_symbol {
        symbol_next[s] = if normalized[s] == -1 {
            1
        } else {
            normalized[s].max(0) as u32
        };
    }
    let mut decode = vec![
        DecodeEntry {
            symbol: 0,
            nb_bits: 0,
            new_state: 0,
        };
        table_size as usize
    ];
    for u in 0..table_size as usize {
        let symbol = table_symbol[u] as usize;
        let next_state = symbol_next[symbol];
        symbol_next[symbol] += 1;
        let nb_bits = table_log as u32 - highbit(next_state);
        let new_state = (next_state << nb_bits) - table_size;
        decode[u] = DecodeEntry {
            symbol: symbol as u16,
            nb_bits: nb_bits as u8,
            new_state,
        };
    }
    Ok((
        FseCTable {
            table_log,
            state_table,
            symbol_tt,
        },
        FseDTable { table_log, decode },
    ))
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
        let entry = dt.entry(state).ok_or(FseError::InvalidTable)?;
        output.push(entry.symbol);
        let bits = reader.read_bits(entry.nb_bits as u32)? as u32;
        state = entry.new_state + bits;
    }
    Ok(output)
}
fn highbit(value: u32) -> u32 {
    31 - value.leading_zeros()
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
        let (ct, dt) = build_tables(&[15, 10, 6, -1], 3, 5).unwrap();
        for symbol in 0..4 {
            let state = ct.initial_state(symbol);
            let index = state - (1 << ct.table_log);
            assert_eq!(dt.entry(index).unwrap().symbol as usize, symbol);
        }
        assert_eq!(ct.transition(32, 4), Err(FseError::InvalidSymbol));
        assert!(dt.entry(32).is_none());
        assert!(matches!(
            build_tables(&[32], 1, 5),
            Err(FseError::InvalidTable)
        ));
    }

    #[test]
    fn fse_roundtrip() {
        let symbols = vec![0u16, 1, 2, 3, 2, 1, 0, 3, 3, 2, 1];
        let mut counts = vec![0u32; 4];
        for &sym in &symbols {
            counts[sym as usize] += 1;
        }
        let norm = normalize_counts(&counts, 5).expect("normalize");
        let (ct, dt) = build_tables(&norm, 3, 5).expect("tables");
        let encoded = encode_symbols(&symbols, &ct).expect("encode");
        assert_eq!(encoded, [27, 0, 0, 0, 0x38, 0xe4, 0xb0, 0x02]);
        let decoded = decode_symbols(&encoded, symbols.len(), &dt).expect("decode");
        assert_eq!(decoded, symbols);
    }
    #[test]
    fn fse_empty_payload_is_header_only() {
        let counts = vec![1u32, 1, 1, 1];
        let norm = normalize_counts(&counts, 5).expect("normalize");
        let (ct, dt) = build_tables(&norm, 3, 5).expect("tables");
        let encoded = encode_symbols(&[], &ct).expect("encode");
        assert_eq!(encoded, vec![0u8, 0, 0, 0]);
        let decoded = decode_symbols(&encoded, 0, &dt).expect("decode");
        assert!(decoded.is_empty());
    }
}
