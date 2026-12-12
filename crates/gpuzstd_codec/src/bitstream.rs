//! Little-endian bitstreams used by deterministic Zstd entropy coding.

/// A bitstream input or output boundary violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitstreamError {
    /// The requested bit width exceeds the supported width.
    InvalidBits,
    /// A value does not fit its declared bit width.
    ValueOverflow,
    /// The output capacity is exhausted.
    NoSpace,
    /// The input ends before the requested bits are available.
    UnexpectedEof,
}

// Keep room for up to seven unflushed bits in the 64-bit buffer.
pub(crate) const MAX_BITS: u32 = 56;

fn bit_mask(bits: u32) -> Result<u64, BitstreamError> {
    if bits > MAX_BITS {
        return Err(BitstreamError::InvalidBits);
    }
    Ok((1u64 << bits) - 1)
}

pub(crate) struct BitWriter {
    buffer: u64,
    bit_count: u32,
    out: Vec<u8>,
    max_bytes: usize,
}

impl BitWriter {
    pub(crate) fn with_capacity(max_bytes: usize) -> Self {
        Self {
            buffer: 0,
            bit_count: 0,
            out: Vec::with_capacity(max_bytes.min(128)),
            max_bytes,
        }
    }

    /// FSE states include high bits that are deliberately omitted on the wire.
    pub(crate) fn write_low_bits(&mut self, value: u64, bits: u32) -> Result<(), BitstreamError> {
        let mask = bit_mask(bits)?;
        self.write_bits(value & mask, bits)
    }

    /// Write an exact value, rejecting high bits in a nonempty field.
    fn write_bits(&mut self, value: u64, bits: u32) -> Result<(), BitstreamError> {
        if bits == 0 {
            return Ok(());
        }
        if value > bit_mask(bits)? {
            return Err(BitstreamError::ValueOverflow);
        }
        self.buffer |= value << self.bit_count;
        self.bit_count += bits;
        while self.bit_count >= 8 {
            self.push_byte()?;
        }
        Ok(())
    }

    fn push_byte(&mut self) -> Result<(), BitstreamError> {
        if self.out.len() >= self.max_bytes {
            return Err(BitstreamError::NoSpace);
        }
        self.out.push(self.buffer as u8);
        self.buffer >>= 8;
        self.bit_count = self.bit_count.saturating_sub(8);
        Ok(())
    }

    /// The FSE parity fixture stores an explicit bit count and zero-pads the last byte.
    pub(crate) fn finish(mut self) -> Result<Vec<u8>, BitstreamError> {
        if self.bit_count != 0 {
            self.push_byte()?;
        }
        Ok(self.out)
    }

    /// Zstd terminates both its literal and sequence streams with one set bit.
    pub(crate) fn finish_zstd(mut self) -> Result<Vec<u8>, BitstreamError> {
        self.write_bits(1, 1)?;
        self.finish()
    }
}

/// FSE consumes fields in reverse order, retaining the bit order within each field.
pub(crate) struct ReverseBitReader<'a> {
    data: &'a [u8],
    remaining: u32,
}

impl<'a> ReverseBitReader<'a> {
    pub(crate) fn new(data: &'a [u8], bit_len: u32) -> Self {
        Self {
            data,
            remaining: bit_len,
        }
    }

    pub(crate) fn read_bits(&mut self, bits: u32) -> Result<u64, BitstreamError> {
        let mask = bit_mask(bits)?;
        if bits == 0 {
            return Ok(0);
        }
        let start = self
            .remaining
            .checked_sub(bits)
            .ok_or(BitstreamError::UnexpectedEof)?;
        let bytes = self
            .data
            .get((start / 8) as usize..self.remaining.div_ceil(8) as usize)
            .ok_or(BitstreamError::UnexpectedEof)?;
        // Even at bit offset seven, a MAX_BITS field fits in one word.
        let mut word = [0; 8];
        word[..bytes.len()].copy_from_slice(bytes);
        self.remaining = start;
        Ok((u64::from_le_bytes(word) >> (start % 8)) & mask)
    }
}

pub(crate) struct BitReader<'a> {
    buffer: u64,
    bit_count: u32,
    data: &'a [u8],
    pos: usize,
}
impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            buffer: 0,
            bit_count: 0,
            data,
            pos: 0,
        }
    }
    pub(crate) fn read_bits(&mut self, bits: u32) -> Result<u64, BitstreamError> {
        let mask = bit_mask(bits)?;
        if bits == 0 {
            return Ok(0);
        }
        while self.bit_count < bits {
            if self.pos >= self.data.len() {
                return Err(BitstreamError::UnexpectedEof);
            }
            self.buffer |= (self.data[self.pos] as u64) << self.bit_count;
            self.bit_count += 8;
            self.pos += 1;
        }
        let value = self.buffer & mask;
        self.buffer >>= bits;
        self.bit_count -= bits;
        Ok(value)
    }
    #[cfg(test)]
    pub(crate) fn align_to_byte(&mut self) {
        let skip = self.bit_count & 7;
        self.buffer >>= skip;
        self.bit_count -= skip;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const GOLDEN_STEPS: &[(u64, u32)] = &[
        (0b101, 3),
        (0b10011, 5),
        (0b1110001, 7),
        (0b10, 2),
        (0b101111000011, 12),
        (0b111111, 6),
    ];
    const GOLDEN_BYTES: [u8; 5] = [0x9d, 0x71, 0x87, 0xf7, 0x07];
    #[test]
    fn bitwriter_packs_lsb_first_golden() {
        let mut writer = BitWriter::with_capacity(16);
        for (value, bits) in GOLDEN_STEPS {
            writer.write_bits(*value, *bits).expect("write bits");
        }
        let bytes = writer.finish().expect("finish writer");
        assert_eq!(bytes, GOLDEN_BYTES);
    }
    #[test]
    fn bitreader_roundtrips_golden() {
        let mut reader = BitReader::new(&GOLDEN_BYTES);
        for (value, bits) in GOLDEN_STEPS {
            let got = reader.read_bits(*bits).expect("read bits");
            assert_eq!(got, *value);
        }
        reader.align_to_byte();
        assert_eq!(reader.read_bits(1), Err(BitstreamError::UnexpectedEof));
    }
    #[test]
    fn bitwriter_flush_aligns_to_byte() {
        let mut writer = BitWriter::with_capacity(4);
        writer.write_bits(0b101, 3).expect("write bits");
        assert_eq!(writer.bit_count, 3);
        assert_eq!(writer.finish().unwrap(), [0b101]);
    }
    #[test]
    fn bitwriter_rejects_overflow_and_invalid_bits() {
        let mut writer = BitWriter::with_capacity(4);
        assert_eq!(
            writer.write_bits(0b10, 1),
            Err(BitstreamError::ValueOverflow)
        );
        assert_eq!(
            writer.write_bits(0, MAX_BITS + 1),
            Err(BitstreamError::InvalidBits)
        );
    }
    #[test]
    fn bitwriter_reports_no_space() {
        let mut writer = BitWriter::with_capacity(1);
        assert_eq!(writer.write_bits(0xffff, 16), Err(BitstreamError::NoSpace));
        let mut full = BitWriter::with_capacity(1);
        full.write_low_bits(0x1234, 8).unwrap();
        assert_eq!(full.finish_zstd(), Err(BitstreamError::NoSpace));
    }

    #[test]
    fn zstd_fields_roundtrip_at_every_width_and_alignment() {
        let value = 0xfedc_ba98_7654_3210u64;
        for prefix in 0..8 {
            for width in 0..=MAX_BITS {
                let expected = value & ((1 << width) - 1);
                let end = prefix + width;
                let mut writer = BitWriter::with_capacity(8);
                writer.write_low_bits(0, prefix).unwrap();
                writer.write_low_bits(value, width).unwrap();
                let bytes = writer.finish_zstd().unwrap();
                let word = (expected << prefix) | (1 << end);
                assert_eq!(bytes, word.to_le_bytes()[..(end / 8 + 1) as usize]);

                let mut reverse = ReverseBitReader::new(&bytes, end);
                assert_eq!(reverse.read_bits(width), Ok(expected));
                assert_eq!(reverse.read_bits(prefix), Ok(0));
                assert_eq!(reverse.read_bits(1), Err(BitstreamError::UnexpectedEof));
            }
        }
    }

    #[test]
    fn reverse_reader_checks_width_and_both_input_bounds() {
        let mut reader = ReverseBitReader::new(&[0xff], 7);
        assert_eq!(reader.read_bits(57), Err(BitstreamError::InvalidBits));
        assert_eq!(reader.read_bits(8), Err(BitstreamError::UnexpectedEof));
        assert_eq!(reader.read_bits(7), Ok(127));
        let mut truncated = ReverseBitReader::new(&[0xff], 9);
        assert_eq!(truncated.read_bits(1), Err(BitstreamError::UnexpectedEof));
    }
    #[test]
    fn bitreader_reports_unexpected_eof() {
        let mut reader = BitReader::new(&[0xaa]);
        assert_eq!(reader.read_bits(9), Err(BitstreamError::UnexpectedEof));
    }
}
