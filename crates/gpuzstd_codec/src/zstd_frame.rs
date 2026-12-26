//! Deterministic Zstd frame assembly and decoding shared by GPU backends.

use crate::{
    GpuZstdSequence,
    backend::MIN_MATCH,
    bitstream::{BitWriter, BitstreamError},
    fse::{self, FseCTable},
    huffman::{self, HuffmanError, HuffmanTable},
};
use std::{io::Read, sync::OnceLock};

/// Invalid frame input, output capacity or entropy coding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZstdEncodeError {
    /// Input sequences or chunk metadata are inconsistent.
    InvalidInput,
    /// The encoded frame exceeds a representable capacity.
    Capacity,
    /// Huffman literal encoding failed.
    Huffman(HuffmanError),
    /// Finite-state entropy encoding failed.
    Fse(fse::FseError),
}
impl From<HuffmanError> for ZstdEncodeError {
    fn from(err: HuffmanError) -> Self {
        ZstdEncodeError::Huffman(err)
    }
}
impl From<fse::FseError> for ZstdEncodeError {
    fn from(err: fse::FseError) -> Self {
        ZstdEncodeError::Fse(err)
    }
}
/// Invalid or unsupported frame data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZstdDecodeError {
    /// The frame structure, sequence data or checksum is invalid.
    InvalidInput,
    /// A dictionary is required. GPU frames are self-contained.
    Unsupported,
    /// The decoded payload exceeds the caller's limit.
    Capacity,
}

const ZSTD_MAGICNUMBER: u32 = 0xFD2FB528;
const ZSTD_WINDOWLOG_ABSOLUTEMIN: u8 = 10;
const MAX_LL: usize = 35;
const MAX_ML: usize = 52;
const DEFAULT_MAX_OFF: usize = 28;
// Explicit offsets store offset + 3 using the code's leading bit and its extra bits.
const MAX_OFFSET: u32 = ((1 << (DEFAULT_MAX_OFF + 1)) - 1) - 3;
const LONGNBSEQ: usize = 0x7F00;
const LL_BITS: [u8; MAX_LL + 1] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11,
    12, 13, 14, 15, 16,
];
const ML_BITS: [u8; MAX_ML + 1] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
];
const LL_BASE: [u32; MAX_LL + 1] = length_bases(LL_BITS);
const ML_BASE: [u32; MAX_ML + 1] = length_bases(ML_BITS);

// A code with n extra bits covers exactly 2^n consecutive lengths.
const fn length_bases<const N: usize>(widths: [u8; N]) -> [u32; N] {
    let mut bases = [0; N];
    let mut i = 1;
    while i < N {
        bases[i] = bases[i - 1] + (1 << widths[i - 1]);
        i += 1;
    }
    bases
}

const LL_DEFAULT_NORM: [i16; MAX_LL + 1] = [
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
const ML_DEFAULT_NORM: [i16; MAX_ML + 1] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];
const OF_DEFAULT_NORM: [i16; DEFAULT_MAX_OFF + 1] = [
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];
const LL_DEFAULT_NORM_LOG: u8 = 6;
const ML_DEFAULT_NORM_LOG: u8 = 6;
const OF_DEFAULT_NORM_LOG: u8 = 5;
const LL_CODE: [u8; 64] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 16, 17, 17, 18, 18, 19, 19, 20, 20,
    20, 20, 21, 21, 21, 21, 22, 22, 22, 22, 22, 22, 22, 22, 23, 23, 23, 23, 23, 23, 23, 23, 24, 24,
    24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24,
];
const ML_CODE: [u8; 128] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, 32, 32, 33, 33, 34, 34, 35, 35, 36, 36, 36, 36, 37, 37, 37, 37, 38, 38,
    38, 38, 38, 38, 38, 38, 39, 39, 39, 39, 39, 39, 39, 39, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40,
    40, 40, 40, 40, 40, 40, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 42, 42,
    42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42,
    42, 42, 42, 42, 42, 42,
];
const MAX_BLOCK_SIZE: usize = 128 * 1024;

/// Assemble one deterministic frame from input bytes and per-chunk GPU sequences.
///
/// Offsets and counts partition the sequence buffer in chunk order. Each
/// match must refer to earlier bytes of the same chunk, and a literal-only
/// record, when present, must be last. Blocks are limited to 128 KiB.
pub fn encode_frame(
    input: &[u8],
    chunk_size: usize,
    counts: &[u32],
    offsets: &[u32],
    sequences: &[GpuZstdSequence],
    checksum: bool,
) -> Result<Vec<u8>, ZstdEncodeError> {
    if chunk_size == 0 || chunk_size.min(input.len()) > MAX_BLOCK_SIZE {
        return Err(ZstdEncodeError::InvalidInput);
    }
    let chunks = input.chunks(chunk_size);
    let count = chunks.len();
    if counts.len() != count || offsets.len() != count {
        return Err(ZstdEncodeError::InvalidInput);
    }

    let mut out = Vec::with_capacity(input.len().saturating_add(64));
    write_frame_header(&mut out, input.len(), chunk_size, checksum);
    if input.is_empty() {
        write_block(&mut out, &Block::Raw(&[]), true);
    }
    let mut consumed = 0;
    for (i, chunk) in chunks.enumerate() {
        if offsets[i] as usize != consumed {
            return Err(ZstdEncodeError::InvalidInput);
        }
        let end = consumed
            .checked_add(counts[i] as usize)
            .ok_or(ZstdEncodeError::InvalidInput)?;
        let seqs = sequences
            .get(consumed..end)
            .ok_or(ZstdEncodeError::InvalidInput)?;
        let block = encode_block(chunk, seqs)?;
        write_block(&mut out, &block, i + 1 == count);
        consumed = end;
    }
    if consumed != sequences.len() {
        return Err(ZstdEncodeError::InvalidInput);
    }
    if checksum {
        out.extend_from_slice(&xxh32(input).to_le_bytes());
    }
    Ok(out)
}

/// Decode exactly one self-contained Zstd frame, including its checksum if present.
pub fn decode_frame(input: &[u8]) -> Result<Vec<u8>, ZstdDecodeError> {
    decode_frame_with_limit(input, usize::MAX)
}

/// Decode a single standard frame, reading at most one byte beyond the output
/// limit to distinguish a full buffer from an oversized payload. Never reserve
/// memory based on an unverified frame content size.
pub fn decode_frame_with_limit(input: &[u8], limit: usize) -> Result<Vec<u8>, ZstdDecodeError> {
    use ZstdDecodeError::{Capacity, InvalidInput, Unsupported};

    if !input.starts_with(&ZSTD_MAGICNUMBER.to_le_bytes())
        || zstd::zstd_safe::find_frame_compressed_size(input) != Ok(input.len())
    {
        return Err(InvalidInput);
    }
    if zstd::zstd_safe::get_dict_id_from_frame(input).is_some() {
        return Err(Unsupported);
    }
    let decoder = zstd::Decoder::with_buffer(input).map_err(|_| InvalidInput)?;
    let mut decoded = Vec::new();
    decoder
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut decoded)
        .map_err(|_| InvalidInput)?;
    if decoded.len() > limit {
        return Err(Capacity);
    }
    Ok(decoded)
}

fn write_frame_header(out: &mut Vec<u8>, size: usize, chunk_size: usize, checksum: bool) {
    // A window descriptor starts at 1 KiB even when the caller uses smaller chunks.
    let window = chunk_size
        .clamp(1 << ZSTD_WINDOWLOG_ABSOLUTEMIN, MAX_BLOCK_SIZE)
        .next_power_of_two();
    let single = size <= window;
    let size_code = match size {
        0..=255 => 0,
        256..=65791 => 1,
        _ if size < u32::MAX as usize => 2,
        _ => 3,
    };
    out.extend_from_slice(&ZSTD_MAGICNUMBER.to_le_bytes());
    out.push((size_code << 6) | (u8::from(single) << 5) | (u8::from(checksum) << 2));
    if !single {
        out.push((window.ilog2() as u8 - ZSTD_WINDOWLOG_ABSOLUTEMIN) << 3);
    }
    match size_code {
        0 if single => out.push(size as u8),
        0 => {}
        1 => out.extend_from_slice(&((size - 256) as u16).to_le_bytes()),
        2 => out.extend_from_slice(&(size as u32).to_le_bytes()),
        _ => out.extend_from_slice(&(size as u64).to_le_bytes()),
    }
}

#[derive(Debug)]
enum Block<'a> {
    Raw(&'a [u8]),
    Rle { byte: u8, len: usize },
    Compressed(Vec<u8>),
}
fn encode_block<'a>(
    input: &'a [u8],
    sequences: &[GpuZstdSequence],
) -> Result<Block<'a>, ZstdEncodeError> {
    let (literals, seqs) = collect_literals_and_seqs(input, sequences)?;
    if input.iter().all(|b| *b == input[0]) {
        return Ok(Block::Rle {
            byte: input[0],
            len: input.len(),
        });
    }
    let mut compressed = build_literal_section(&literals)?;
    write_sequence_section(&mut compressed, seqs)?;
    if compressed.len() >= input.len() {
        return Ok(Block::Raw(input));
    }
    Ok(Block::Compressed(compressed))
}

fn collect_literals_and_seqs<'a>(
    input: &[u8],
    sequences: &'a [GpuZstdSequence],
) -> Result<(Vec<u8>, &'a [GpuZstdSequence]), ZstdEncodeError> {
    use ZstdEncodeError::InvalidInput;

    let mut literals = Vec::new();
    let mut pos = 0usize;
    for (index, seq) in sequences.iter().enumerate() {
        if seq.reserved != 0 || seq.lit_len as usize > input.len() - pos {
            return Err(InvalidInput);
        }
        let end = pos + seq.lit_len as usize;
        literals.extend_from_slice(&input[pos..end]);
        pos = end;
        if seq.match_len == 0 {
            if seq.offset != 0 || pos != input.len() || index + 1 != sequences.len() {
                return Err(InvalidInput);
            }
            return Ok((literals, &sequences[..index]));
        }

        // Each kernel matches within one chunk. Compare against the original
        // input so overlapping matches are checked without expanding a copy.
        let start = pos.checked_sub(seq.offset as usize).ok_or(InvalidInput)?;
        let len = seq.match_len as usize;
        if seq.offset == 0
            || seq.match_len < MIN_MATCH
            || len > input.len() - pos
            || input[start..start + len] != input[pos..pos + len]
        {
            return Err(InvalidInput);
        }
        pos += len;
    }
    if pos != input.len() {
        return Err(InvalidInput);
    }
    Ok((literals, sequences))
}

fn build_literal_section(literals: &[u8]) -> Result<Vec<u8>, ZstdEncodeError> {
    let size = literals.len();
    let rle = size > 0 && literals.iter().all(|&b| b == literals[0]);
    // Direct weight descriptions cover symbols through 128. Larger alphabets
    // would need FSE-compressed weights, so skip constructing a table for them.
    if size == 0 || rle || literals.iter().any(|&symbol| symbol > 128) {
        return Ok(plain_literals(literals, rle));
    }
    let table = huffman::build_table_for_input(literals)?;
    if table.max_len > 11 {
        return Ok(plain_literals(literals, false));
    }

    let (format, width) = match size {
        0..1024 => (0, 10),
        1024..16384 => (2, 14),
        _ => (3, 18),
    };
    let header_len = (4 + width * 2) / 8;
    let mut out = vec![0; header_len];
    write_weights(&mut out, &table)?;
    if format == 0 {
        out.extend_from_slice(&huffman::encode_with_table(literals, &table)?);
    } else {
        // Four streams share a table. The jump table stores the first three lengths.
        let jump = out.len();
        out.resize(jump + 6, 0);
        for (i, segment) in literals.chunks(size.div_ceil(4)).enumerate() {
            let stream = huffman::encode_with_table(segment, &table)?;
            if i < 3 {
                let len = u16::try_from(stream.len()).map_err(|_| ZstdEncodeError::Capacity)?;
                out[jump + i * 2..jump + i * 2 + 2].copy_from_slice(&len.to_le_bytes());
            }
            out.extend_from_slice(&stream);
        }
    }
    let encoded_size = out.len() - header_len;
    // A large weight table can outweigh a short literal run. Keep the matches
    // in that case. A smaller encoded size always fits the same field width.
    if encoded_size >= size {
        return Ok(plain_literals(literals, false));
    }
    let header = 2 | (format << 2) | ((size as u64) << 4) | ((encoded_size as u64) << (4 + width));
    out[..header_len].copy_from_slice(&header.to_le_bytes()[..header_len]);
    Ok(out)
}

/// Raw and RLE literals have identical size fields and differ only in the
/// low type bit and the number of payload bytes.
fn plain_literals(literals: &[u8], rle: bool) -> Vec<u8> {
    let size = literals.len() as u32;
    let (header, header_len) = match size {
        0..=31 => (size << 3, 1),
        32..=4095 => ((size << 4) | 4, 2),
        _ => ((size << 4) | 12, 3),
    };
    let payload = if rle { &literals[..1] } else { literals };
    let mut out = Vec::with_capacity(header_len + payload.len());
    out.extend_from_slice(&(header | u32::from(rle)).to_le_bytes()[..header_len]);
    out.extend_from_slice(payload);
    out
}

fn write_weights(out: &mut Vec<u8>, table: &HuffmanTable) -> Result<(), ZstdEncodeError> {
    let last = table
        .lengths
        .iter()
        .rposition(|&len| len != 0)
        .ok_or(ZstdEncodeError::InvalidInput)?;
    if !(1..=128).contains(&last) {
        return Err(ZstdEncodeError::InvalidInput);
    }
    // The decoder infers the final weight. A spare low nibble is always zero.
    out.push(127 + last as u8);
    let weight = |len: u8| if len == 0 { 0 } else { table.max_len + 1 - len };
    for pair in table.lengths[..last].chunks(2) {
        out.push((weight(pair[0]) << 4) | weight(pair.get(1).copied().unwrap_or(0)));
    }
    Ok(())
}

fn write_sequence_section(
    out: &mut Vec<u8>,
    seqs: &[GpuZstdSequence],
) -> Result<(), ZstdEncodeError> {
    let nb_seq = seqs.len();
    if nb_seq < 128 {
        out.push(nb_seq as u8);
    } else if nb_seq < LONGNBSEQ {
        out.push(((nb_seq >> 8) as u8) + 0x80);
        out.push(nb_seq as u8);
    } else {
        out.push(0xFF);
        let adj = (nb_seq - LONGNBSEQ) as u16;
        out.extend_from_slice(&adj.to_le_bytes());
    }
    if nb_seq != 0 {
        out.push(0);
        out.extend_from_slice(&encode_sequences_bitstream(seqs)?);
    }
    Ok(())
}
fn encode_sequences_bitstream(seqs: &[GpuZstdSequence]) -> Result<Vec<u8>, ZstdEncodeError> {
    // Invalid matches take precedence over capacity errors during reverse emission.
    if seqs
        .iter()
        .any(|seq| seq.match_len < MIN_MATCH || seq.offset > MAX_OFFSET)
    {
        return Err(ZstdEncodeError::InvalidInput);
    }
    let [ll_table, ml_table, of_table] = default_tables()?;
    let mut writer = BitWriter::with_capacity(seqs.len().saturating_mul(8).saturating_add(8));
    let mut states = None;
    for seq in seqs.iter().rev() {
        let match_base = seq.match_len - MIN_MATCH;
        let offset_base = seq.offset + 3;
        let ll = ll_code(seq.lit_len) as usize;
        let ml = ml_code(match_base) as usize;
        let of = offset_base.ilog2() as usize;
        if ll > MAX_LL || ml > MAX_ML || seq.lit_len < LL_BASE[ll] || match_base < ML_BASE[ml] {
            return Err(ZstdEncodeError::InvalidInput);
        }

        // The last sequence seeds the three states. Every sequence writes
        // its extra bits in the same order, including the seed.
        if let Some((state_ll, state_ml, state_of)) = &mut states {
            fse_encode_symbol(&mut writer, of_table, state_of, of)?;
            fse_encode_symbol(&mut writer, ml_table, state_ml, ml)?;
            fse_encode_symbol(&mut writer, ll_table, state_ll, ll)?;
        } else {
            states = Some((
                ll_table.initial_state(ll),
                ml_table.initial_state(ml),
                of_table.initial_state(of),
            ));
        }
        writer
            .write_low_bits(seq.lit_len.into(), LL_BITS[ll].into())
            .map_err(sequence_write_error)?;
        writer
            .write_low_bits(match_base.into(), ML_BITS[ml].into())
            .map_err(sequence_write_error)?;
        writer
            .write_low_bits(offset_base.into(), of as u32)
            .map_err(sequence_write_error)?;
    }
    let (state_ll, state_ml, state_of) = states.ok_or(ZstdEncodeError::InvalidInput)?;
    fse_flush_state(&mut writer, ml_table, state_ml)?;
    fse_flush_state(&mut writer, of_table, state_of)?;
    fse_flush_state(&mut writer, ll_table, state_ll)?;
    writer.finish_zstd().map_err(sequence_write_error)
}

fn write_block(out: &mut Vec<u8>, block: &Block<'_>, last: bool) {
    let (block_type, content_len, content) = match block {
        Block::Raw(data) => (0u8, data.len(), *data),
        Block::Rle { byte, len } => (1u8, *len, std::slice::from_ref(byte)),
        Block::Compressed(data) => (2u8, data.len(), data.as_slice()),
    };
    let header = ((content_len as u32) << 3) | ((block_type as u32) << 1) | u32::from(last);
    out.extend_from_slice(&header.to_le_bytes()[..3]);
    out.extend_from_slice(content);
}

fn ll_code(lit_len: u32) -> u32 {
    if lit_len > 63 {
        lit_len.ilog2() + 19
    } else {
        LL_CODE[lit_len as usize] as u32
    }
}
fn ml_code(ml_base: u32) -> u32 {
    if ml_base > 127 {
        ml_base.ilog2() + 36
    } else {
        ML_CODE[ml_base as usize] as u32
    }
}

// The default Zstd tables are immutable and shared by all blocks.
fn default_tables() -> Result<&'static [FseCTable; 3], fse::FseError> {
    static TABLES: OnceLock<Result<[FseCTable; 3], fse::FseError>> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            Ok([
                fse::build_encoder(&LL_DEFAULT_NORM, MAX_LL, LL_DEFAULT_NORM_LOG)?,
                fse::build_encoder(&ML_DEFAULT_NORM, MAX_ML, ML_DEFAULT_NORM_LOG)?,
                fse::build_encoder(&OF_DEFAULT_NORM, DEFAULT_MAX_OFF, OF_DEFAULT_NORM_LOG)?,
            ])
        })
        .as_ref()
        .map_err(|&err| err)
}

fn sequence_write_error(err: BitstreamError) -> ZstdEncodeError {
    match err {
        BitstreamError::NoSpace => ZstdEncodeError::Capacity,
        _ => ZstdEncodeError::InvalidInput,
    }
}

fn fse_encode_symbol(
    writer: &mut BitWriter,
    ct: &FseCTable,
    state: &mut u32,
    symbol: usize,
) -> Result<(), ZstdEncodeError> {
    let (next, nb_bits_out) = ct.transition(*state, symbol)?;
    writer
        .write_low_bits((*state).into(), nb_bits_out)
        .map_err(sequence_write_error)?;
    *state = next;
    Ok(())
}
fn fse_flush_state(
    writer: &mut BitWriter,
    ct: &FseCTable,
    state: u32,
) -> Result<(), ZstdEncodeError> {
    writer
        .write_low_bits(state.into(), ct.table_log.into())
        .map_err(sequence_write_error)
}
fn xxh32(data: &[u8]) -> u32 {
    xxh64(data) as u32
}
fn xxh64(data: &[u8]) -> u64 {
    const PRIME1: u64 = 0x9E3779B185EBCA87;
    const PRIME2: u64 = 0xC2B2AE3D27D4EB4F;
    const PRIME3: u64 = 0x165667B19E3779F9;
    const PRIME4: u64 = 0x85EBCA77C2B2AE63;
    const PRIME5: u64 = 0x27D4EB2F165667C5;
    let mut hash;
    let mut idx = 0usize;
    if data.len() >= 32 {
        let mut v1 = PRIME1.wrapping_add(PRIME2);
        let mut v2 = PRIME2;
        let mut v3 = 0u64;
        let mut v4 = PRIME1.wrapping_neg();
        while idx + 32 <= data.len() {
            v1 = round64(v1, read_u64(data, idx));
            v2 = round64(v2, read_u64(data, idx + 8));
            v3 = round64(v3, read_u64(data, idx + 16));
            v4 = round64(v4, read_u64(data, idx + 24));
            idx += 32;
        }
        hash = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        hash = merge_round(hash, v1);
        hash = merge_round(hash, v2);
        hash = merge_round(hash, v3);
        hash = merge_round(hash, v4);
    } else {
        hash = PRIME5;
    }
    hash = hash.wrapping_add(data.len() as u64);
    while idx + 8 <= data.len() {
        let k1 = round64(0, read_u64(data, idx));
        idx += 8;
        hash ^= k1;
        hash = hash
            .rotate_left(27)
            .wrapping_mul(PRIME1)
            .wrapping_add(PRIME4);
    }
    if idx + 4 <= data.len() {
        hash ^= (read_u32(data, idx) as u64).wrapping_mul(PRIME1);
        idx += 4;
        hash = hash
            .rotate_left(23)
            .wrapping_mul(PRIME2)
            .wrapping_add(PRIME3);
    }
    while idx < data.len() {
        hash ^= (data[idx] as u64).wrapping_mul(PRIME5);
        hash = hash.rotate_left(11).wrapping_mul(PRIME1);
        idx += 1;
    }
    avalanche64(hash)
}
fn round64(acc: u64, input: u64) -> u64 {
    const PRIME1: u64 = 0x9E3779B185EBCA87;
    const PRIME2: u64 = 0xC2B2AE3D27D4EB4F;
    let mut acc = acc.wrapping_add(input.wrapping_mul(PRIME2));
    acc = acc.rotate_left(31);
    acc.wrapping_mul(PRIME1)
}
fn merge_round(acc: u64, val: u64) -> u64 {
    const PRIME1: u64 = 0x9E3779B185EBCA87;
    const PRIME4: u64 = 0x85EBCA77C2B2AE63;
    let val = round64(0, val);
    let acc = acc ^ val;
    acc.wrapping_mul(PRIME1).wrapping_add(PRIME4)
}
fn avalanche64(mut hash: u64) -> u64 {
    const PRIME2: u64 = 0xC2B2AE3D27D4EB4F;
    const PRIME3: u64 = 0x165667B19E3779F9;
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(PRIME2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(PRIME3);
    hash ^= hash >> 32;
    hash
}
fn read_u64(data: &[u8], idx: usize) -> u64 {
    u64::from_le_bytes([
        data[idx],
        data[idx + 1],
        data[idx + 2],
        data[idx + 3],
        data[idx + 4],
        data[idx + 5],
        data[idx + 6],
        data[idx + 7],
    ])
}
fn read_u32(data: &[u8], idx: usize) -> u32 {
    u32::from_le_bytes([data[idx], data[idx + 1], data[idx + 2], data[idx + 3]])
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::GpuZstdSequence;
    use std::io::Write;
    fn literal_sequences(
        input_len: usize,
        chunk_size: usize,
    ) -> (Vec<GpuZstdSequence>, Vec<u32>, Vec<u32>) {
        let mut seqs = Vec::new();
        let mut counts = Vec::new();
        let mut offsets = Vec::new();
        let mut offset = 0u32;
        let mut start = 0usize;
        while start < input_len {
            let end = (start + chunk_size).min(input_len);
            let len = end - start;
            offsets.push(offset);
            counts.push(1);
            seqs.push(GpuZstdSequence {
                lit_len: len as u32,
                match_len: 0,
                offset: 0,
                reserved: 0,
            });
            offset = offset.saturating_add(1);
            start = end;
        }
        (seqs, counts, offsets)
    }
    fn fill_lcg(buf: &mut [u8], mut seed: u32) -> u32 {
        for byte in buf.iter_mut() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *byte = (seed >> 24) as u8;
        }
        seed
    }
    fn hash4(input: &[u8], pos: usize) -> usize {
        let mut value = input[pos] as u32
            | ((input[pos + 1] as u32) << 8)
            | ((input[pos + 2] as u32) << 16)
            | ((input[pos + 3] as u32) << 24);
        value ^= value >> 16;
        value = value.wrapping_mul(0x7feb_352d);
        value ^= value >> 15;
        value = value.wrapping_mul(0x846c_a68b);
        value ^= value >> 16;
        (value as usize) & (4096 - 1)
    }
    fn simple_match_sequences(input: &[u8]) -> (Vec<GpuZstdSequence>, Vec<u32>, Vec<u32>) {
        let mut hash_table = [-1isize; 4096];
        let mut seqs = Vec::new();
        let mut lit_start = 0usize;
        let mut pos = 0usize;
        while pos + 3 <= input.len() {
            let mut match_len = 0usize;
            let mut offset = 0usize;
            if pos + 4 <= input.len() {
                let hash = hash4(input, pos);
                let match_pos = hash_table[hash];
                hash_table[hash] = pos as isize;
                if match_pos >= 0 && pos > match_pos as usize {
                    let match_pos = match_pos as usize;
                    let max_len = 64usize.min(input.len() - pos).min(input.len() - match_pos);
                    while match_len < max_len
                        && input[match_pos + match_len] == input[pos + match_len]
                    {
                        match_len += 1;
                    }
                    if match_len >= 3 {
                        offset = pos - match_pos;
                    } else {
                        match_len = 0;
                    }
                }
            }
            if match_len >= 3 {
                seqs.push(GpuZstdSequence {
                    lit_len: (pos - lit_start) as u32,
                    match_len: match_len as u32,
                    offset: offset as u32,
                    reserved: 0,
                });
                pos += match_len;
                lit_start = pos;
            } else {
                pos += 1;
            }
        }
        seqs.push(GpuZstdSequence {
            lit_len: (input.len() - lit_start) as u32,
            match_len: 0,
            offset: 0,
            reserved: 0,
        });
        let counts = vec![seqs.len() as u32];
        let offsets = vec![0u32];
        (seqs, counts, offsets)
    }
    #[test]
    fn length_bases_match_every_code_boundary() {
        for (code, &base) in LL_BASE.iter().enumerate() {
            assert_eq!(ll_code(base) as usize, code);
            assert_eq!(ll_code(base + (1 << LL_BITS[code]) - 1) as usize, code);
        }
        for (code, &base) in ML_BASE.iter().enumerate() {
            assert_eq!(ml_code(base) as usize, code);
            assert_eq!(ml_code(base + (1 << ML_BITS[code]) - 1) as usize, code);
        }
    }

    #[test]
    fn default_tables_are_shared_across_blocks() {
        let tables = default_tables().unwrap();
        assert!(std::ptr::eq(tables, default_tables().unwrap()));
        assert_eq!(tables.each_ref().map(|t| t.table_log), [6, 6, 5]);
    }

    #[test]
    fn sequence_stream_preserves_extra_bits_and_state_order() {
        let seq = GpuZstdSequence {
            lit_len: 3,
            match_len: 29,
            offset: 3,
            reserved: 0,
        };
        assert_eq!(
            encode_sequences_bitstream(&[seq]).unwrap(),
            [0xde, 0x6e, 0x08]
        );
        for count in [1, 2, 17] {
            let payload = b"abcabcabcabcabcabcabcabcabcabcab".repeat(count);
            let frame = encode_frame(
                &payload,
                1024,
                &[count as u32],
                &[0],
                &vec![seq; count],
                false,
            )
            .unwrap();
            assert_eq!(decode_frame(&frame).unwrap(), payload);
        }
    }

    #[test]
    fn literal_tail_is_excluded_from_the_borrowed_match_slice() {
        let seqs = [
            GpuZstdSequence {
                lit_len: 3,
                match_len: 3,
                offset: 3,
                reserved: 0,
            },
            GpuZstdSequence {
                lit_len: 1,
                ..Default::default()
            },
        ];
        let (literals, matches) = collect_literals_and_seqs(b"abcabc!", &seqs).unwrap();
        assert_eq!(literals, b"abc!");
        assert!(std::ptr::eq(matches, &seqs[..1]));
        let mut block = vec![0x10, b'a', b'b'];
        write_sequence_section(&mut block, &[]).unwrap();
        assert_eq!(block, [0x10, b'a', b'b', 0]);
    }

    #[test]
    fn compressed_frame_matches_golden_bytes_and_decodes_with_zstd() {
        // All three fields have extra bits, so the frame checks their on-wire order.
        let payload: Vec<_> = (0..53).map(|i| 200 + i % 3).collect();
        let seq = GpuZstdSequence {
            lit_len: 17,
            match_len: 36,
            offset: 3,
            reserved: 0,
        };
        let frame = encode_frame(&payload, 1024, &[1], &[0], &[seq], false).unwrap();
        assert_eq!(
            frame,
            [
                0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x35, 0xbd, 0, 0, 0x88, 0xc8, 0xc9, 0xca, 0xc8, 0xc9,
                0xca, 0xc8, 0xc9, 0xca, 0xc8, 0xc9, 0xca, 0xc8, 0xc9, 0xca, 0xc8, 0xc9, 1, 0, 0x4b,
                0xba, 0x25,
            ]
        );
        assert_eq!(zstd::decode_all(frame.as_slice()).unwrap(), payload);
    }

    #[test]
    fn sequence_bitstream_errors_keep_frame_diagnostics() {
        assert_eq!(
            sequence_write_error(BitstreamError::NoSpace),
            ZstdEncodeError::Capacity
        );
        assert_eq!(
            sequence_write_error(BitstreamError::InvalidBits),
            ZstdEncodeError::InvalidInput
        );
        for (lit_len, match_len, offset) in [
            (0, 2, 1),
            (0, 3, u32::MAX),
            (0, 3, 1 << 29),
            (1 << 17, 3, 1),
            (0, 3 + (1 << 17), 1),
        ] {
            assert_eq!(
                encode_sequences_bitstream(&[GpuZstdSequence {
                    lit_len,
                    match_len,
                    offset,
                    reserved: 0,
                }]),
                Err(ZstdEncodeError::InvalidInput)
            );
        }
    }

    #[test]
    fn invalid_match_precedes_reverse_writer_capacity_error() {
        let mut seqs = [GpuZstdSequence {
            lit_len: 65536,
            match_len: 65539,
            offset: 1 << 28,
            reserved: 0,
        }; 13];
        assert_eq!(
            encode_sequences_bitstream(&seqs),
            Err(ZstdEncodeError::Capacity)
        );
        seqs[0].match_len = 2;
        assert_eq!(
            encode_sequences_bitstream(&seqs),
            Err(ZstdEncodeError::InvalidInput)
        );
    }

    #[test]
    fn encode_frame_roundtrip_no_matches() {
        let payload = b"zstd frame no matches payload";
        let chunk_size = 1 << 15;
        let sequences = vec![GpuZstdSequence {
            lit_len: payload.len() as u32,
            match_len: 0,
            offset: 0,
            reserved: 0,
        }];
        let counts = vec![1u32];
        let offsets = vec![0u32];
        let encoded = encode_frame(payload, chunk_size, &counts, &offsets, &sequences, false)
            .expect("encode");
        let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn encode_frame_empty_payload_writes_valid_last_block() {
        let encoded = encode_frame(&[], 1 << 15, &[], &[], &[], true).expect("encode");
        let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
        assert!(decoded.is_empty());
        assert_eq!(
            decode_frame(&encoded).expect("local decode"),
            Vec::<u8>::new()
        );
    }
    #[test]
    fn encode_frame_rejects_invalid_chunk_metadata() {
        let payload = b"metadata";
        let sequences = vec![GpuZstdSequence {
            lit_len: payload.len() as u32,
            match_len: 0,
            offset: 0,
            reserved: 0,
        }];
        let err = encode_frame(payload, 0, &[1], &[0], &sequences, false)
            .expect_err("zero chunk size should be invalid");
        assert!(matches!(err, ZstdEncodeError::InvalidInput));
        let err = encode_frame(payload, 1 << 15, &[1], &[], &sequences, false)
            .expect_err("missing offsets should be invalid");
        assert!(matches!(err, ZstdEncodeError::InvalidInput));
        let err = encode_frame(payload, 4, &[1], &[0], &sequences, false)
            .expect_err("wrong chunk count should be invalid");
        assert!(matches!(err, ZstdEncodeError::InvalidInput));
        let err = encode_frame(payload, payload.len(), &[1], &[1], &sequences, false)
            .expect_err("sequence offset outside range should be invalid");
        assert!(matches!(err, ZstdEncodeError::InvalidInput));
    }
    #[test]
    fn xxh32_matches_zstd_checksum() {
        let payload = b"zstd checksum match payload";
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).expect("encoder");
        encoder.include_checksum(true).expect("checksum");
        encoder.write_all(payload).expect("write");
        let compressed = encoder.finish().expect("finish");
        let checksum_bytes = &compressed[compressed.len().saturating_sub(4)..];
        let expected = u32::from_le_bytes(
            checksum_bytes
                .try_into()
                .expect("checksum bytes should be 4"),
        );
        assert_eq!(xxh32(payload), expected);
    }
    #[test]
    fn encode_frame_roundtrip_multi_chunk_checksum() {
        let chunk_size = 1 << 10;
        let mut payload = vec![0u8; chunk_size * 2 + 137];
        fill_lcg(&mut payload, 0x1234_5678);
        let (sequences, counts, offsets) = literal_sequences(payload.len(), chunk_size);
        let encoded = encode_frame(&payload, chunk_size, &counts, &offsets, &sequences, true)
            .expect("encode");
        let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn encode_frame_roundtrip_with_match() {
        let payload = b"abcabcabc";
        let sequences = vec![
            GpuZstdSequence {
                lit_len: 3,
                match_len: 6,
                offset: 3,
                reserved: 0,
            },
            GpuZstdSequence {
                lit_len: 0,
                match_len: 0,
                offset: 0,
                reserved: 0,
            },
        ];
        let counts = vec![2u32];
        let offsets = vec![0u32];
        let encoded =
            encode_frame(payload, 1 << 15, &counts, &offsets, &sequences, false).expect("encode");
        let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn encode_frame_roundtrip_with_many_sequence_extra_bits() {
        let mut payload = Vec::with_capacity(8 * 1024);
        for idx in 0..(8 * 1024) {
            payload.push(match idx % 17 {
                0..=7 => b'A',
                8..=11 => b'B',
                12..=14 => (idx as u8).wrapping_mul(31),
                _ => b'\n',
            });
        }
        let (sequences, counts, offsets) = simple_match_sequences(&payload);
        assert!(sequences.len() > 128);
        let encoded = encode_frame(
            &payload,
            payload.len(),
            &counts,
            &offsets,
            &sequences,
            false,
        )
        .expect("encode");
        let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn decode_frame_roundtrip_with_match() {
        let payload = b"abcabcabc";
        let sequences = vec![
            GpuZstdSequence {
                lit_len: 3,
                match_len: 6,
                offset: 3,
                reserved: 0,
            },
            GpuZstdSequence {
                lit_len: 0,
                match_len: 0,
                offset: 0,
                reserved: 0,
            },
        ];
        let counts = vec![2u32];
        let offsets = vec![0u32];
        let encoded =
            encode_frame(payload, 1 << 15, &counts, &offsets, &sequences, false).expect("encode");
        let decoded = decode_frame(&encoded).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn decode_frame_roundtrip_large_multi_chunk_checksum() {
        let chunk_size = 1 << 15;
        let mut payload = vec![0u8; chunk_size * 2 + 137];
        fill_lcg(&mut payload, 0xCAFE_BABE);
        let (sequences, counts, offsets) = literal_sequences(payload.len(), chunk_size);
        let encoded = encode_frame(&payload, chunk_size, &counts, &offsets, &sequences, true)
            .expect("encode");
        let decoded = decode_frame(&encoded).expect("decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn decode_frame_rejects_bad_checksum() {
        let payload = b"checksum payload";
        let sequences = vec![GpuZstdSequence {
            lit_len: payload.len() as u32,
            match_len: 0,
            offset: 0,
            reserved: 0,
        }];
        let counts = vec![1u32];
        let offsets = vec![0u32];
        let mut encoded =
            encode_frame(payload, 1 << 15, &counts, &offsets, &sequences, true).expect("encode");
        let last = encoded.len().saturating_sub(1);
        encoded[last] ^= 0xFF;
        let err = decode_frame(&encoded).expect_err("bad checksum");
        assert!(matches!(err, ZstdDecodeError::InvalidInput));
    }
    #[test]
    fn decode_frame_rejects_truncated_header_and_bad_magic() {
        let err = decode_frame(&[]).expect_err("empty input");
        assert!(matches!(err, ZstdDecodeError::InvalidInput));
        let err = decode_frame(&[0u8; 5]).expect_err("bad magic");
        assert!(matches!(err, ZstdDecodeError::InvalidInput));
    }
    #[test]
    fn encode_frame_is_deterministic() {
        let payload = b"abcabcabcabc";
        let sequences = vec![
            GpuZstdSequence {
                lit_len: 3,
                match_len: 9,
                offset: 3,
                reserved: 0,
            },
            GpuZstdSequence {
                lit_len: 0,
                match_len: 0,
                offset: 0,
                reserved: 0,
            },
        ];
        let counts = vec![2u32];
        let offsets = vec![0u32];
        let first =
            encode_frame(payload, 1 << 10, &counts, &offsets, &sequences, false).expect("encode");
        let second =
            encode_frame(payload, 1 << 10, &counts, &offsets, &sequences, false).expect("encode");
        assert_eq!(first, second);
    }
    #[test]
    fn encode_frame_rejects_invalid_sequences() {
        let payload = b"short";
        let sequences = vec![GpuZstdSequence {
            lit_len: 10,
            match_len: 0,
            offset: 0,
            reserved: 0,
        }];
        let counts = vec![1u32];
        let offsets = vec![0u32];
        let err = encode_frame(payload, 1 << 10, &counts, &offsets, &sequences, false)
            .expect_err("invalid sequences should fail");
        assert!(matches!(err, ZstdEncodeError::InvalidInput));
    }
    #[test]
    fn encode_frame_roundtrip_corpus() {
        let chunk_size = 1 << 10;
        let mut seed = 0x9E37_79B9;
        for size in [1usize, 3, 7, 15, 31, 64, 128, 1024, 2048] {
            let mut payload = vec![0u8; size];
            seed = fill_lcg(&mut payload, seed);
            let (sequences, counts, offsets) = literal_sequences(size, chunk_size);
            let encoded = encode_frame(&payload, chunk_size, &counts, &offsets, &sequences, false)
                .expect("encode");
            let decoded = zstd::decode_all(std::io::Cursor::new(&encoded)).expect("decode");
            assert_eq!(decoded, payload);
        }
    }
}
