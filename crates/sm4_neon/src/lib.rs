#![allow(clippy::missing_const_for_fn)]
//! NEON-accelerated helpers for the SM4 block cipher.
//!
//! The functions exposed here are safe wrappers around unsafe NEON intrinsics.
//! They return `None` when NEON is unavailable so upstream callers can fall
//! back to the scalar RustCrypto implementation without panicking.
#[cfg(all(test, target_arch = "aarch64"))]
const CK: [u32; 32] = [
    0x0007_0E15,
    0x1C23_2A31,
    0x383F_464D,
    0x545B_6269,
    0x7077_7E85,
    0x8C93_9AA1,
    0xA8AF_B6BD,
    0xC4CB_D2D9,
    0xE0E7_EEF5,
    0xFC03_0A11,
    0x181F_262D,
    0x343B_4249,
    0x5057_5E65,
    0x6C73_7A81,
    0x888F_969D,
    0xA4AB_B2B9,
    0xC0C7_CED5,
    0xDCE3_EAF1,
    0xF8FF_060D,
    0x141B_2229,
    0x3037_3E45,
    0x4C53_5A61,
    0x686F_767D,
    0x848B_9299,
    0xA0A7_AEB5,
    0xBCC3_CAD1,
    0xD8DF_E6ED,
    0xF4FB_0209,
    0x1017_1E25,
    0x2C33_3A41,
    0x484F_565D,
    0x646B_7279,
];
#[cfg(target_arch = "aarch64")]
#[rustfmt::skip]
const SM4_SBOX: [u8; 256] = [
    0xD6, 0x90, 0xE9, 0xFE, 0xCC, 0xE1, 0x3D, 0xB7, 0x16, 0xB6, 0x14, 0xC2, 0x28, 0xFB, 0x2C, 0x05,
    0x2B, 0x67, 0x9A, 0x76, 0x2A, 0xBE, 0x04, 0xC3, 0xAA, 0x44, 0x13, 0x26, 0x49, 0x86, 0x06, 0x99,
    0x9C, 0x42, 0x50, 0xF4, 0x91, 0xEF, 0x98, 0x7A, 0x33, 0x54, 0x0B, 0x43, 0xED, 0xCF, 0xAC, 0x62,
    0xE4, 0xB3, 0x1C, 0xA9, 0xC9, 0x08, 0xE8, 0x95, 0x80, 0xDF, 0x94, 0xFA, 0x75, 0x8F, 0x3F, 0xA6,
    0x47, 0x07, 0xA7, 0xFC, 0xF3, 0x73, 0x17, 0xBA, 0x83, 0x59, 0x3C, 0x19, 0xE6, 0x85, 0x4F, 0xA8,
    0x68, 0x6B, 0x81, 0xB2, 0x71, 0x64, 0xDA, 0x8B, 0xF8, 0xEB, 0x0F, 0x4B, 0x70, 0x56, 0x9D, 0x35,
    0x1E, 0x24, 0x0E, 0x5E, 0x63, 0x58, 0xD1, 0xA2, 0x25, 0x22, 0x7C, 0x3B, 0x01, 0x21, 0x78, 0x87,
    0xD4, 0x00, 0x46, 0x57, 0x9F, 0xD3, 0x27, 0x52, 0x4C, 0x36, 0x02, 0xE7, 0xA0, 0xC4, 0xC8, 0x9E,
    0xEA, 0xBF, 0x8A, 0xD2, 0x40, 0xC7, 0x38, 0xB5, 0xA3, 0xF7, 0xF2, 0xCE, 0xF9, 0x61, 0x15, 0xA1,
    0xE0, 0xAE, 0x5D, 0xA4, 0x9B, 0x34, 0x1A, 0x55, 0xAD, 0x93, 0x32, 0x30, 0xF5, 0x8C, 0xB1, 0xE3,
    0x1D, 0xF6, 0xE2, 0x2E, 0x82, 0x66, 0xCA, 0x60, 0xC0, 0x29, 0x23, 0xAB, 0x0D, 0x53, 0x4E, 0x6F,
    0xD5, 0xDB, 0x37, 0x45, 0xDE, 0xFD, 0x8E, 0x2F, 0x03, 0xFF, 0x6A, 0x72, 0x6D, 0x6C, 0x5B, 0x51,
    0x8D, 0x1B, 0xAF, 0x92, 0xBB, 0xDD, 0xBC, 0x7F, 0x11, 0xD9, 0x5C, 0x41, 0x1F, 0x10, 0x5A, 0xD8,
    0x0A, 0xC1, 0x31, 0x88, 0xA5, 0xCD, 0x7B, 0xBD, 0x2D, 0x74, 0xD0, 0x12, 0xB8, 0xE5, 0xB4, 0xB0,
    0x89, 0x69, 0x97, 0x4A, 0x0C, 0x96, 0x77, 0x7E, 0x65, 0xB9, 0xF1, 0x09, 0xC5, 0x6E, 0xC6, 0x84,
    0x18, 0xF0, 0x7D, 0xEC, 0x3A, 0xDC, 0x4D, 0x20, 0x79, 0xEE, 0x5F, 0x3E, 0xD7, 0xCB, 0x39, 0x48,
];
#[cfg(target_arch = "aarch64")]
mod neon {
    mod ctr32;
    pub use ctr32::{ccm_initial_blocks, gcm_initial_blocks, xor_ctr32_groups};

    use super::SM4_SBOX;
    use core::arch::aarch64::*;
    #[inline]
    pub fn is_supported() -> bool {
        cfg!(feature = "force-neon") || std::arch::is_aarch64_feature_detected!("neon")
    }
    #[allow(unsafe_code)]
    pub fn encrypt_block(key: &[u8; 16], block: &[u8; 16]) -> Option<[u8; 16]> {
        if !is_supported() {
            return None;
        }
        // SAFETY: is_supported checked NEON availability before entering the backend.
        Some(unsafe { encrypt_block_neon(key, block) })
    }
    #[allow(unsafe_code)]
    pub fn decrypt_block(key: &[u8; 16], block: &[u8; 16]) -> Option<[u8; 16]> {
        if !is_supported() {
            return None;
        }
        // SAFETY: is_supported checked NEON availability before entering the backend.
        Some(unsafe { decrypt_block_neon(key, block) })
    }
    #[target_feature(enable = "neon")]
    fn encrypt_block_neon(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        apply_round_keys(block, round_keys(key))
    }
    #[target_feature(enable = "neon")]
    fn decrypt_block_neon(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        let mut expanded = [0; 32];
        for (slot, word) in expanded.iter_mut().zip(round_keys(key)) {
            *slot = word;
        }
        apply_round_keys(block, expanded.iter().rev().copied())
    }
    #[target_feature(enable = "neon")]
    fn apply_round_keys(block: &[u8; 16], rk: impl Iterator<Item = u32>) -> [u8; 16] {
        let (words, _) = block.as_chunks::<4>();
        let [mut x0, mut x1, mut x2, mut x3] =
            core::array::from_fn(|i| vdupq_n_u32(u32::from_be_bytes(words[i])));
        let tables = sbox_tables();
        for round_key in rk {
            let tmp = veorq_u32(veorq_u32(x1, x2), veorq_u32(x3, vdupq_n_u32(round_key)));
            let transformed = round_transform(tmp, &tables);
            let new = veorq_u32(x0, transformed);
            x0 = x1;
            x1 = x2;
            x2 = x3;
            x3 = new;
        }
        let mut out = [0u8; 16];
        for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip([x3, x2, x1, x0]) {
            *slot = vgetq_lane_u32::<0>(word).to_be_bytes();
        }
        out
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn round_transform(value: uint32x4_t, tables: &[uint8x16x4_t; 4]) -> uint32x4_t {
        let b = vreinterpretq_u32_u8(sub_bytes(vreinterpretq_u8_u32(value), tables));
        let r2 = vsriq_n_u32::<30>(vshlq_n_u32::<2>(b), b);
        let r10 = vsriq_n_u32::<22>(vshlq_n_u32::<10>(b), b);
        let r18 = vsriq_n_u32::<14>(vshlq_n_u32::<18>(b), b);
        let r24 = vsriq_n_u32::<8>(vshlq_n_u32::<24>(b), b);
        veorq_u32(b, veorq_u32(veorq_u32(r2, r10), veorq_u32(r18, r24)))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn sub_bytes(indices: uint8x16_t, tables: &[uint8x16x4_t; 4]) -> uint8x16_t {
        // TBL returns zero outside a 64-byte table. Exactly one lookup contributes
        // to each byte, so the four independent results combine with XOR.
        let q0 = vqtbl4q_u8(tables[0], indices);
        let q1 = vqtbl4q_u8(tables[1], vsubq_u8(indices, vdupq_n_u8(64)));
        let q2 = vqtbl4q_u8(tables[2], veorq_u8(indices, vdupq_n_u8(128)));
        let q3 = vqtbl4q_u8(tables[3], vaddq_u8(indices, vdupq_n_u8(64)));
        veorq_u8(veorq_u8(q0, q1), veorq_u8(q2, q3))
    }
    #[inline]
    fn round_keys(key: &[u8; 16]) -> impl Iterator<Item = u32> {
        const FK: [u32; 4] = [0xA3B1_BAC6, 0x56AA_3350, 0x677D_9197, 0xB270_22DC];
        let mut k = [0u32; 4];
        for (slot, chunk) in k.iter_mut().zip(key.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*chunk);
        }
        for (slot, fk) in k.iter_mut().zip(FK) {
            *slot ^= fk;
        }
        // CK[i][j] = 7 * (4*i + j) mod 256. Each byte advances by 28.
        let mut constant = 0x0007_0e15;
        (0..32).map(move |_| {
            let temp = k[1] ^ k[2] ^ k[3] ^ constant;
            let round_key = k[0] ^ key_schedule_transform(temp);
            // Removing bit 7 before the addition prevents carries between bytes.
            constant = ((constant & 0x7f7f_7f7f) + 0x1c1c_1c1c) ^ (constant & 0x8080_8080);
            k = [k[1], k[2], k[3], round_key];
            round_key
        })
    }
    #[inline]
    fn key_schedule_transform(value: u32) -> u32 {
        let substituted = substitute_word(value);
        substituted ^ substituted.rotate_left(13) ^ substituted.rotate_left(23)
    }
    #[inline]
    fn substitute_word(value: u32) -> u32 {
        let b0 = u32::from(SM4_SBOX[(value >> 24) as usize]);
        let b1 = u32::from(SM4_SBOX[((value >> 16) & 0xFF) as usize]);
        let b2 = u32::from(SM4_SBOX[((value >> 8) & 0xFF) as usize]);
        let b3 = u32::from(SM4_SBOX[(value & 0xFF) as usize]);
        (b0 << 24) | (b1 << 16) | (b2 << 8) | b3
    }
    // Load one copy of the S-box for the forward, reverse and bulk kernels.
    #[inline(never)]
    #[target_feature(enable = "neon")]
    fn sbox_tables() -> [uint8x16x4_t; 4] {
        let (quarters, _) = SM4_SBOX.as_chunks::<64>();
        core::array::from_fn(|i| {
            // SAFETY: each quarter contains exactly four contiguous 16-byte vectors.
            unsafe { vld1q_u8_x4(quarters[i].as_ptr()) }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn generated_keys_match_the_literal_round_constants() {
            for seed in 0..=u8::MAX {
                let (key, _) = crate::tests::render_case(seed);
                assert!(round_keys(&key).eq(crate::tests::scalar_round_keys(&key)));
            }
        }

        #[test]
        fn register_lookup_matches_all_sbox_entries() {
            if !is_supported() {
                return;
            }
            // SAFETY: NEON is available and both arrays are exactly 16 bytes.
            unsafe {
                let tables = sbox_tables();
                for base in 0..=u8::MAX {
                    let bytes: [u8; 16] =
                        core::array::from_fn(|i| base.wrapping_add((i * 31) as u8));
                    let mut result = [0; 16];
                    vst1q_u8(
                        result.as_mut_ptr(),
                        sub_bytes(vld1q_u8(bytes.as_ptr()), &tables),
                    );
                    assert_eq!(result, bytes.map(|b| SM4_SBOX[usize::from(b)]));
                }
            }
        }
    }
}
#[cfg(target_arch = "aarch64")]
pub use neon::{
    ccm_initial_blocks, decrypt_block, encrypt_block, gcm_initial_blocks, is_supported,
    xor_ctr32_groups,
};
#[cfg(not(target_arch = "aarch64"))]
/// Initial CCM blocks are unavailable on this architecture.
pub fn ccm_initial_blocks(_: &[u8; 16], _: &[u8; 16], _: &[u8; 16]) -> Option<[[u8; 16]; 4]> {
    None
}
#[cfg(not(target_arch = "aarch64"))]
/// Initial GCM blocks are unavailable on this architecture.
pub fn gcm_initial_blocks(_: &[u8; 16], _: &[u8; 12]) -> Option<[[u8; 16]; 4]> {
    None
}
#[cfg(not(target_arch = "aarch64"))]
/// Return `None` when ARM NEON is unavailable.
pub fn xor_ctr32_groups(_: &[u8; 16], _: &[u8; 12], _: u32, _: &mut [[u8; 64]]) -> Option<u32> {
    None
}
#[cfg(not(target_arch = "aarch64"))]
#[inline]
pub fn is_supported() -> bool {
    false
}
#[cfg(not(target_arch = "aarch64"))]
#[allow(clippy::unused_unit)]
pub fn encrypt_block(_: &[u8; 16], _: &[u8; 16]) -> Option<[u8; 16]> {
    None
}
#[cfg(not(target_arch = "aarch64"))]
#[allow(clippy::unused_unit)]
pub fn decrypt_block(_: &[u8; 16], _: &[u8; 16]) -> Option<[u8; 16]> {
    None
}
#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::{CK, SM4_SBOX, decrypt_block, encrypt_block, is_supported};
    #[test]
    fn neon_round_trip_matches_scalar() {
        if !is_supported() {
            eprintln!("skipping NEON SM4 test: NEON not available");
            return;
        }
        for seed in 0..=u8::MAX {
            let (key, block) = render_case(seed);
            let scalar_enc = sm4_scalar_encrypt(&key, &block);
            let neon_enc = encrypt_block(&key, &block).expect("NEON encrypt");
            assert_eq!(
                scalar_enc, neon_enc,
                "SM4 NEON encrypt mismatch for seed {seed:#04x}"
            );
            let neon_dec =
                decrypt_block(&key, &scalar_enc).expect("NEON decrypt must succeed when enabled");
            assert_eq!(
                block, neon_dec,
                "SM4 NEON decrypt mismatch for seed {seed:#04x}"
            );
            let scalar_dec = sm4_scalar_decrypt(&key, &neon_enc);
            assert_eq!(
                block, scalar_dec,
                "SM4 scalar decrypt mismatch for seed {seed:#04x}"
            );
        }
    }
    #[test]
    fn single_and_repeated_pairs_can_end_on_the_last_counter() {
        if !is_supported() {
            return;
        }
        let (key, seed) = render_case(0x6b);
        let prefix: [u8; 12] = seed[..12].try_into().unwrap();
        for count in [2, 3, 4, 5] {
            let blocks = (4 * count) as u32;
            let first = u32::MAX - (blocks - 1);
            let mut groups = [[0u8; 64]; 5];
            let data = &mut groups[..count];
            assert_eq!(
                super::xor_ctr32_groups(&key, &prefix, first, data),
                Some(blocks)
            );
            for (i, actual) in data.as_flattened().as_chunks::<16>().0.iter().enumerate() {
                let mut counter = [0; 16];
                counter[..12].copy_from_slice(&prefix);
                counter[12..].copy_from_slice(&(first + i as u32).to_be_bytes());
                assert_eq!(*actual, sm4_scalar_encrypt(&key, &counter));
            }
            let before = groups;
            assert_eq!(
                super::xor_ctr32_groups(&key, &prefix, first + 1, &mut groups[..count]),
                None
            );
            assert_eq!(groups, before);
        }
    }

    #[test]
    fn ctr32_groups_match_scalar_at_carries_and_the_final_counter() {
        if !is_supported() {
            return;
        }
        let (key, seed) = render_case(0xc7);
        let prefix: [u8; 12] = seed[..12].try_into().unwrap();
        let input: [[u8; 64]; 66] = core::array::from_fn(|i| {
            core::array::from_fn(|j| (i as u8).wrapping_mul(37).wrapping_add(j as u8))
        });
        for first in [1, 2, 0xbac0_0001, u32::MAX - 263] {
            let mut groups = input;
            let mut expected = input;
            for (index, block) in expected
                .as_flattened_mut()
                .as_chunks_mut::<16>()
                .0
                .iter_mut()
                .enumerate()
            {
                let mut counter = [0; 16];
                counter[..12].copy_from_slice(&prefix);
                counter[12..].copy_from_slice(&(first + index as u32).to_be_bytes());
                for (byte, mask) in block.iter_mut().zip(sm4_scalar_encrypt(&key, &counter)) {
                    *byte ^= mask;
                }
            }
            for count in [0, 1, 2, 3, 65, 66] {
                groups.copy_from_slice(&input);
                assert_eq!(
                    super::xor_ctr32_groups(&key, &prefix, first, &mut groups[..count]),
                    Some(4 * count as u32)
                );
                assert_eq!(groups[..count], expected[..count]);
                assert_eq!(groups[count..], input[count..]);
            }
        }
        let mut groups = input;
        assert_eq!(
            super::xor_ctr32_groups(&key, &prefix, u32::MAX - 262, &mut groups),
            None
        );
        assert_eq!(groups, input);
    }
    #[test]
    fn standard_single_block_vector() {
        if !is_supported() {
            return;
        }
        let key = 0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210_u128.to_be_bytes();
        let expected = 0x681E_DF34_D206_965E_86B3_E94F_536E_4246_u128.to_be_bytes();
        assert_eq!(encrypt_block(&key, &key), Some(expected));
        assert_eq!(decrypt_block(&key, &expected), Some(key));
    }
    pub(super) fn render_case(seed: u8) -> ([u8; 16], [u8; 16]) {
        let mut key = [0u8; 16];
        let mut block = [0u8; 16];
        for (idx, slot) in key.iter_mut().enumerate() {
            *slot = seed
                .wrapping_mul(0x11)
                .wrapping_add((idx as u8).wrapping_mul(0x07));
        }
        for (idx, slot) in block.iter_mut().enumerate() {
            *slot = seed
                .wrapping_mul(0x31)
                .wrapping_add((idx as u8).wrapping_mul(0x0B));
        }
        (key, block)
    }
    fn sm4_scalar_encrypt(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        let round_keys = scalar_round_keys(key);
        scalar_apply_rounds(block, &round_keys)
    }
    fn sm4_scalar_decrypt(key: &[u8; 16], block: &[u8; 16]) -> [u8; 16] {
        let mut round_keys = scalar_round_keys(key);
        round_keys.reverse();
        scalar_apply_rounds(block, &round_keys)
    }
    #[test]
    fn initial_ccm_lanes_match_scalar_blocks_for_every_nonce_width() {
        if !is_supported() {
            return;
        }
        for seed in 0..32u8 {
            let key = core::array::from_fn(|i| (i as u8).wrapping_mul(37).wrapping_add(seed));
            let rk = scalar_round_keys(&key);
            for n in 7..=13 {
                let mut a0 = [0; 16];
                a0[0] = (14 - n) as u8;
                for (i, byte) in a0[1..=n].iter_mut().enumerate() {
                    *byte = (i as u8).wrapping_mul(51).wrapping_sub(seed);
                }
                let mut b0 = a0;
                b0[0] |= 0x78;
                b0[15] = seed;
                let encrypted = super::ccm_initial_blocks(&key, &b0, &a0).unwrap();
                assert_eq!(encrypted[0], scalar_apply_rounds(&b0, &rk));
                for (index, actual) in encrypted[1..].iter().enumerate() {
                    a0[15] = index as u8;
                    assert_eq!(*actual, scalar_apply_rounds(&a0, &rk));
                }
            }
        }
    }

    #[test]
    fn initial_gcm_lanes_match_scalar_blocks() {
        if !is_supported() {
            return;
        }
        for seed in 0..64u8 {
            let key = core::array::from_fn(|i| (i as u8).wrapping_mul(37).wrapping_add(seed));
            let nonce = core::array::from_fn(|i| (i as u8).wrapping_mul(51).wrapping_sub(seed));
            let rk = scalar_round_keys(&key);
            let initial = super::gcm_initial_blocks(&key, &nonce).unwrap();
            for (i, block) in initial.iter().enumerate() {
                let mut counter = [0; 16];
                if i != 0 {
                    counter[..12].copy_from_slice(&nonce);
                    counter[15] = i as u8;
                }
                assert_eq!(*block, scalar_apply_rounds(&counter, &rk));
            }
        }
    }

    pub(super) fn scalar_round_keys(key: &[u8; 16]) -> [u32; 32] {
        const FK: [u32; 4] = [0xA3B1_BAC6, 0x56AA_3350, 0x677D_9197, 0xB270_22DC];
        let mut k = [0u32; 4];
        for (slot, chunk) in k.iter_mut().zip(key.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*chunk);
        }
        for (slot, fk) in k.iter_mut().zip(FK) {
            *slot ^= fk;
        }
        let mut rk = [0u32; 32];
        for (i, entry) in rk.iter_mut().enumerate() {
            let temp = k[1] ^ k[2] ^ k[3] ^ CK[i];
            let transformed = scalar_key_schedule_transform(temp);
            k[0] ^= transformed;
            *entry = k[0];
            k.rotate_left(1);
        }
        rk
    }
    fn scalar_apply_rounds(block: &[u8; 16], rk: &[u32; 32]) -> [u8; 16] {
        let mut x0 = u32::from_be_bytes(block[0..4].try_into().expect("SM4 block"));
        let mut x1 = u32::from_be_bytes(block[4..8].try_into().expect("SM4 block"));
        let mut x2 = u32::from_be_bytes(block[8..12].try_into().expect("SM4 block"));
        let mut x3 = u32::from_be_bytes(block[12..16].try_into().expect("SM4 block"));
        for &rk_i in rk {
            let tmp = x1 ^ x2 ^ x3 ^ rk_i;
            let transformed = scalar_round_transform(tmp);
            let new = x0 ^ transformed;
            x0 = x1;
            x1 = x2;
            x2 = x3;
            x3 = new;
        }
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&x3.to_be_bytes());
        out[4..8].copy_from_slice(&x2.to_be_bytes());
        out[8..12].copy_from_slice(&x1.to_be_bytes());
        out[12..16].copy_from_slice(&x0.to_be_bytes());
        out
    }
    fn scalar_key_schedule_transform(value: u32) -> u32 {
        let substituted = scalar_substitute_word(value);
        substituted ^ substituted.rotate_left(13) ^ substituted.rotate_left(23)
    }
    fn scalar_round_transform(value: u32) -> u32 {
        let substituted = scalar_substitute_word(value);
        substituted
            ^ substituted.rotate_left(2)
            ^ substituted.rotate_left(10)
            ^ substituted.rotate_left(18)
            ^ substituted.rotate_left(24)
    }
    fn scalar_substitute_word(value: u32) -> u32 {
        let b0 = u32::from(SM4_SBOX[(value >> 24) as usize]);
        let b1 = u32::from(SM4_SBOX[((value >> 16) & 0xFF) as usize]);
        let b2 = u32::from(SM4_SBOX[((value >> 8) & 0xFF) as usize]);
        let b3 = u32::from(SM4_SBOX[(value & 0xFF) as usize]);
        (b0 << 24) | (b1 << 16) | (b2 << 8) | b3
    }
}
