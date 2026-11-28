//! Four independent SM4-GCM counter blocks per NEON round.

use core::arch::aarch64::*;
use zeroize::Zeroizing;

use super::{is_supported, round_keys, round_transform, sbox_tables};

/// XOR complete 64-byte groups with SM4-GCM counters beginning at 2.
/// Returns the next block offset relative to J0. On unavailable NEON or
/// counter exhaustion, returns `None` before modifying the buffer.
pub fn xor_gcm_groups(key: &[u8; 16], nonce: &[u8; 12], groups: &mut [[u8; 64]]) -> Option<u32> {
    let offset = tail_offset(groups.len())?;
    if !is_supported() {
        return None;
    }
    // SAFETY: the runtime check above establishes NEON support.
    unsafe { xor_groups(key, nonce, groups) };
    Some(offset)
}

// Counter 1 masks the tag. Full groups consume four of the remaining counters.
fn tail_offset(groups: usize) -> Option<u32> {
    u32::try_from(groups).ok()?.checked_mul(4)?.checked_add(1)
}

#[target_feature(enable = "neon")]
fn xor_groups(key: &[u8; 16], nonce: &[u8; 12], groups: &mut [[u8; 64]]) {
    let (words, _) = nonce.as_chunks::<4>();
    let prefix: [uint32x4_t; 3] =
        core::array::from_fn(|i| vdupq_n_u32(u32::from_be_bytes(words[i])));
    // SAFETY: the literal array holds four consecutive u32 values.
    let mut counters = unsafe { vld1q_u32([2, 3, 4, 5].as_ptr()) };
    let tables = sbox_tables();
    let mut expanded = Zeroizing::new([0u32; 32]);
    for (word, round_key) in expanded.iter_mut().zip(round_keys(key)) {
        *word = round_key;
    }
    let (pairs, tail) = groups.as_chunks_mut::<2>();
    for [first, second] in pairs {
        let mut left = [prefix[0], prefix[1], prefix[2], counters];
        let mut right = [
            prefix[0],
            prefix[1],
            prefix[2],
            vaddq_u32(counters, vdupq_n_u32(4)),
        ];
        for &key in expanded.iter() {
            let key = vdupq_n_u32(key);
            left = round_words(left, key, &tables);
            right = round_words(right, key, &tables);
        }
        left.reverse();
        right.reverse();
        xor_transposed(first, left);
        xor_transposed(second, right);
        counters = vaddq_u32(counters, vdupq_n_u32(8));
    }
    if let [last] = tail {
        let mut mask = [prefix[0], prefix[1], prefix[2], counters];
        for &key in expanded.iter() {
            mask = round_words(mask, vdupq_n_u32(key), &tables);
        }
        mask.reverse();
        xor_transposed(last, mask);
    }
}
#[inline]
#[target_feature(enable = "neon")]
fn round_words(
    [a, b, c, d]: [uint32x4_t; 4],
    round_key: uint32x4_t,
    tables: &[uint8x16x4_t; 4],
) -> [uint32x4_t; 4] {
    let input = veorq_u32(veorq_u32(b, c), veorq_u32(d, round_key));
    [b, c, d, veorq_u32(a, round_transform(input, tables))]
}

#[inline]
#[target_feature(enable = "neon")]
fn xor_transposed(group: &mut [u8; 64], [a, b, c, d]: [uint32x4_t; 4]) {
    // ST4 interleaves the four word vectors back into block order.
    let mut stream = [[0u32; 4]; 4];
    // SAFETY: the aligned output contains sixteen contiguous u32 words.
    unsafe { vst4q_u32(stream.as_mut_ptr().cast(), uint32x4x4_t(a, b, c, d)) };
    for (block, mask) in group.as_chunks_mut::<16>().0.iter_mut().zip(stream) {
        for (word, value) in block.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
            *word = (u32::from_be_bytes(*word) ^ value).to_be_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tail_offset;

    #[test]
    fn last_full_group_leaves_the_last_two_gcm_counters_for_the_tail() {
        let limit = u32::MAX as usize / 4;
        assert_eq!(tail_offset(0), Some(1));
        assert_eq!(tail_offset(limit), Some(u32::MAX - 2));
        assert_eq!(tail_offset(limit + 1), None);
        assert_eq!(tail_offset(usize::MAX), None);
    }
}
