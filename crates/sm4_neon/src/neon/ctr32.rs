//! Four independent big-endian SM4 counter blocks per NEON round.

use core::arch::aarch64::*;
use zeroize::Zeroizing;

use super::{is_supported, round_keys, round_transform, sbox_tables};

/// XOR 64-byte groups with consecutive counters under the supplied 96-bit prefix.
/// Returns the number of blocks consumed. Counter wrap or unavailable NEON
/// returns `None` before any byte is modified.
pub fn xor_ctr32_groups(
    key: &[u8; 16],
    prefix: &[u8; 12],
    first: u32,
    groups: &mut [[u8; 64]],
) -> Option<u32> {
    let blocks = block_count(first, groups.len())?;
    if !is_supported() {
        return None;
    }
    // SAFETY: the runtime check above establishes NEON support.
    unsafe { xor_groups(key, prefix, first, groups) };
    Some(blocks)
}

// The final used counter is inclusive. Only groups with a single prefix
// can share the three high words across all four NEON lanes.
fn block_count(first: u32, groups: usize) -> Option<u32> {
    let blocks = u32::try_from(groups).ok()?.checked_mul(4)?;
    if blocks != 0 {
        first.checked_add(blocks - 1)?;
    }
    Some(blocks)
}

#[target_feature(enable = "neon")]
fn xor_groups(key: &[u8; 16], prefix: &[u8; 12], first: u32, groups: &mut [[u8; 64]]) {
    let (words, _) = prefix.as_chunks::<4>();
    let prefix: [uint32x4_t; 3] =
        core::array::from_fn(|i| vdupq_n_u32(u32::from_be_bytes(words[i])));
    // SAFETY: the literal array holds four consecutive u32 values.
    let mut counters = vaddq_u32(vdupq_n_u32(first), unsafe {
        vld1q_u32([0, 1, 2, 3].as_ptr())
    });
    let (pairs, tail) = groups.as_chunks_mut::<2>();
    if !pairs.is_empty() {
        let tables = sbox_tables();
        let mut expanded = Zeroizing::new([0u32; 32]);
        for (word, round_key) in expanded.iter_mut().zip(round_keys(key)) {
            *word = round_key;
        }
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
    }
    if let [last] = tail {
        // Generate the keys in step with this final group of four counters.
        let tables = sbox_tables();
        let mut mask = [prefix[0], prefix[1], prefix[2], counters];
        for key in round_keys(key) {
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
    use super::block_count;

    #[test]
    fn last_group_may_end_on_the_final_counter() {
        let limit = u32::MAX as usize / 4;
        assert_eq!(block_count(2, 0), Some(0));
        assert_eq!(block_count(2, limit), Some(u32::MAX - 3));
        assert_eq!(block_count(2, limit + 1), None);
        assert_eq!(block_count(1, usize::MAX), None);
        assert_eq!(block_count(u32::MAX, 0), Some(0));
        assert_eq!(block_count(u32::MAX - 3, 1), Some(4));
        assert_eq!(block_count(u32::MAX - 2, 1), None);
    }
}
