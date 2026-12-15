//! Fixed-width FIPS 204 decoding for little-endian AArch64 with NEON.
//!
//! Each pair of groups occupies 18 or 20 bytes. Load the first and last
//! 16 bytes of that pair and adjust the second table's offsets so neither
//! load can cross the end of the input, even for the last coefficients.

use core::arch::aarch64::*;

use super::{N, Poly, T1_PACKED_BYTES};

/// Compact the public matrix candidates in place after a failed maximum check.
/// A four-bit subset selects a stable shuffle of whole 32-bit words.
#[inline(never)]
pub(super) fn compact_uniform(groups: &mut [[i32; 8]]) -> usize {
    const SHUFFLE: [[u8; 16]; 16] = {
        let mut table = [[16; 16]; 16];
        let mut mask = 0;
        while mask < 16 {
            let mut byte = 0;
            let mut dst = 0;
            while byte < 16 {
                if mask & (1 << (byte / 4)) != 0 {
                    table[mask][dst] = byte as u8;
                    dst += 1;
                }
                byte += 1;
            }
            mask += 1;
        }
        table
    };
    let mut written = 0;
    // SAFETY: this module requires NEON. Each source group holds two full
    // vectors, loaded before either store. The output cursor advances by at
    // most four per vector, so even full stores never pass the consumed input.
    // All table rows are 16 bytes, and unaligned vector stores are permitted.
    #[allow(unsafe_code)]
    unsafe {
        let q = vdupq_n_s32(super::Q);
        let weights = vld1q_u32([0x11, 0x12, 0x14, 0x18].as_ptr());
        for i in 0..groups.len() {
            let lo = vld1q_s32(groups[i].as_ptr());
            let hi = vld1q_s32(groups[i].as_ptr().add(4));
            for values in [lo, hi] {
                // Each accepted lane j adds 16 + 2^j. The distinct low
                // bits sum to at most 15, so there is no carry into the count.
                let valid = vcltq_s32(values, q);
                let code = vaddvq_u32(vandq_u32(valid, weights)) as usize;
                let shuffle = vld1q_u8(SHUFFLE[code & 15].as_ptr());
                let packed = vqtbl1q_u8(vreinterpretq_u8_s32(values), shuffle);
                vst1q_u8(
                    groups.as_flattened_mut().as_mut_ptr().add(written).cast(),
                    packed,
                );
                written += code >> 4;
            }
        }
    }
    written
}

/// Decode eight 10-bit fields per shuffle and widen without shifting.
pub(super) fn unpack_t1_into(input: &[u8], poly: &mut Poly) {
    const SHUFFLE: [u8; 16] = [0, 1, 1, 2, 2, 3, 3, 4, 5, 6, 6, 7, 7, 8, 8, 9];
    const SHIFT: [i16; 8] = [0, -2, -4, -6, 0, -2, -4, -6];
    assert_eq!(input.len(), T1_PACKED_BYTES);
    // SAFETY: this module requires NEON. The tables are exactly 16 bytes,
    // each input chunk holds both loads, and each output group holds two
    // disjoint four-lane stores. NEON permits unaligned access.
    #[allow(unsafe_code)]
    unsafe {
        let first = vld1q_u8(SHUFFLE.as_ptr());
        let second = vaddq_u8(first, vdupq_n_u8(6));
        let shifts = vld1q_s16(SHIFT.as_ptr());
        let mask = vdupq_n_u16(0x3ff);
        let decode = |src, table, dst: &mut [i32; 8]| {
            let words = vreinterpretq_u16_u8(vqtbl1q_u8(src, table));
            let fields = vandq_u16(vshlq_u16(words, shifts), mask);
            let low = vmovl_u16(vget_low_u16(fields));
            let high = vmovl_high_u16(fields);
            vst1q_u32(dst.as_mut_ptr().cast(), low);
            vst1q_u32(dst.as_mut_ptr().add(4).cast(), high);
        };
        for (src, dst) in input
            .as_chunks::<20>()
            .0
            .iter()
            .zip(poly.coeffs.as_chunks_mut::<16>().0)
        {
            let [lo, hi] = dst.as_chunks_mut::<8>().0 else {
                unreachable!()
            };
            decode(vld1q_u8(src.as_ptr()), first, lo);
            decode(vld1q_u8(src.as_ptr().add(4)), second, hi);
        }
    }
}

/// `BitUnpack` for responses and signing masks. Only the public suite determines
/// the layout. Every coefficient takes the same sequence of instructions.
pub(in super::super) fn unpack_z_into(input: &[u8], gamma1: i32, poly: &mut Poly) {
    if gamma1 == 1 << 17 {
        decode_z::<18>(input, gamma1, poly)
    } else {
        decode_z::<20>(input, gamma1, poly)
    }
}

fn decode_z<const BITS: usize>(input: &[u8], gamma1: i32, poly: &mut Poly) {
    const { assert!(BITS == 18 || BITS == 20) };
    // Each field fits in three bytes starting at floor(i * BITS / 8).
    // An out-of-range table index supplies the zero high byte of each lane.
    let (shuffle, shift) = if BITS == 18 {
        (
            [0, 1, 2, 16, 2, 3, 4, 16, 4, 5, 6, 16, 6, 7, 8, 16],
            [0, -2, -4, -6],
        )
    } else {
        (
            [0, 1, 2, 16, 2, 3, 4, 16, 5, 6, 7, 16, 7, 8, 9, 16],
            [0, -4, 0, -4],
        )
    };
    assert_eq!(input.len(), N / 8 * BITS);
    // SAFETY: this module requires NEON. Each table holds 16 bytes. Eight
    // coefficients occupy BITS bytes, enough for both overlapping loads.
    // Each output chunk is exactly eight words for the two unaligned stores.
    #[allow(unsafe_code)]
    unsafe {
        let first = vld1q_u8(shuffle.as_ptr());
        let second = vaddq_u8(first, vdupq_n_u8((16 - BITS / 2) as u8));
        let shifts = vld1q_s32(shift.as_ptr());
        let mask = vdupq_n_u32((1 << BITS) - 1);
        let gamma = vdupq_n_s32(gamma1);
        let decode = |src, table| {
            let words = vreinterpretq_u32_u8(vqtbl1q_u8(src, table));
            let fields = vandq_u32(vshlq_u32(words, shifts), mask);
            vsubq_s32(gamma, vreinterpretq_s32_u32(fields))
        };
        for (src, dst) in input
            .as_chunks::<BITS>()
            .0
            .iter()
            .zip(poly.coeffs.as_chunks_mut::<8>().0)
        {
            let lo = decode(vld1q_u8(src.as_ptr()), first);
            let hi = decode(vld1q_u8(src.as_ptr().add(BITS - 16)), second);
            vst1q_s32(dst.as_mut_ptr(), lo);
            vst1q_s32(dst.as_mut_ptr().add(4), hi);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{D, unpack_poly, unpack_t1_shifted, unpack_z},
        *,
    };

    #[test]
    fn overlapping_loads_match_portable_decoding_at_every_alignment() {
        let bytes: [u8; N * 20 / 8 + 15] = core::array::from_fn(|i| (i * 137 + i / 3 + 11) as u8);
        for start in 0..16 {
            let input = &bytes[start..start + T1_PACKED_BYTES];
            let expected = unpack_poly::<4, 5>(input, |x| (x << D) as i32).0;
            assert_eq!(unpack_t1_shifted(input).coeffs, expected.coeffs);

            let input = &bytes[start..start + N * 18 / 8];
            let expected = unpack_poly::<4, 9>(input, |x| (1 << 17) - x as i32).0;
            assert_eq!(unpack_z(input, 1 << 17).coeffs, expected.coeffs);

            let input = &bytes[start..start + N * 20 / 8];
            let expected = unpack_poly::<2, 5>(input, |x| (1 << 19) - x as i32).0;
            assert_eq!(unpack_z(input, 1 << 19).coeffs, expected.coeffs);
        }
    }
}
