//! Four independent big-endian SM4 counter blocks per NEON round.

use core::arch::aarch64::*;
use zeroize::Zeroizing;

use super::{is_supported, round_keys, round_transform, sbox_tables};

/// Encrypt the zero block and the first three GCM counters in four parallel lanes.
/// Returns H, the tag mask and the first two payload keystream blocks in order.
pub fn gcm_initial_blocks(key: &[u8; 16], nonce: &[u8; 12]) -> Option<[[u8; 16]; 4]> {
    if !is_supported() {
        return None;
    }
    // SAFETY: the runtime check above establishes NEON support.
    Some(unsafe { initial_blocks(key, nonce) })
}

#[target_feature(enable = "neon")]
fn initial_blocks(key: &[u8; 16], nonce: &[u8; 12]) -> [[u8; 16]; 4] {
    let (words, _) = nonce.as_chunks::<4>();
    let prefix = |word| vsetq_lane_u32::<0>(0, vdupq_n_u32(word));
    let [a, b, c] = core::array::from_fn(|i| prefix(u32::from_be_bytes(words[i])));
    // SAFETY: the array contains four consecutive u32 values.
    let d = unsafe { vld1q_u32([0, 1, 2, 3].as_ptr()) };
    let mask = encrypt_group(key, [a, b, c, d]);
    let mut result = [[0; 16]; 4];
    xor_transposed(&mut result, mask);
    result
}

/// Encrypt CCM's B0 and the first three counter blocks in four independent lanes.
/// The supplied A0 has zeroes in its L-byte counter field (at least two bytes).
pub fn ccm_initial_blocks(key: &[u8; 16], b0: &[u8; 16], a0: &[u8; 16]) -> Option<[[u8; 16]; 4]> {
    if !is_supported() {
        return None;
    }
    // SAFETY: the runtime check above establishes NEON support.
    Some(unsafe { initial_ccm(key, b0, a0) })
}

#[target_feature(enable = "neon")]
fn initial_ccm(key: &[u8; 16], b0: &[u8; 16], a0: &[u8; 16]) -> [[u8; 16]; 4] {
    let (mac, _) = b0.as_chunks::<4>();
    let (ctr, _) = a0.as_chunks::<4>();
    let mut words = core::array::from_fn(|i| {
        vsetq_lane_u32::<0>(
            u32::from_be_bytes(mac[i]),
            vdupq_n_u32(u32::from_be_bytes(ctr[i])),
        )
    });
    // A0, A1 and A2 use the same nonce for every legal value of L.
    // SAFETY: the literal array contains four u32 counter offsets.
    words[3] = vaddq_u32(words[3], unsafe { vld1q_u32([0, 0, 1, 2].as_ptr()) });
    let mut result = [[0; 16]; 4];
    xor_transposed(&mut result, encrypt_group(key, words));
    result
}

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
    unsafe {
        let (pairs, tail) = groups.as_chunks_mut::<2>();
        if let [pair] = pairs {
            xor_one_pair(key, prefix, first, pair, tail.first_mut());
        } else {
            xor_groups(key, prefix, first, groups);
        }
    }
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

#[inline]
#[target_feature(enable = "neon")]
fn counter_words(prefix: &[u8; 12], first: u32) -> ([uint32x4_t; 3], uint32x4_t) {
    let (words, _) = prefix.as_chunks::<4>();
    let prefix: [uint32x4_t; 3] =
        core::array::from_fn(|i| vdupq_n_u32(u32::from_be_bytes(words[i])));
    // SAFETY: the literal array holds four consecutive u32 values.
    let counters = vaddq_u32(vdupq_n_u32(first), unsafe {
        vld1q_u32([0, 1, 2, 3].as_ptr())
    });
    (prefix, counters)
}

// Keep the reusable expanded schedule out of the single-pair frame.
#[inline(never)]
#[target_feature(enable = "neon")]
fn xor_one_pair(
    key: &[u8; 16],
    prefix: &[u8; 12],
    first: u32,
    pair: &mut [[u8; 64]; 2],
    tail: Option<&mut [u8; 64]>,
) {
    let (prefix, counters) = counter_words(prefix, first);
    let tables = sbox_tables();
    let [first, second] = pair;
    let mut left = [prefix[0], prefix[1], prefix[2], counters];
    let mut right = [
        prefix[0],
        prefix[1],
        prefix[2],
        vaddq_u32(counters, vdupq_n_u32(4)),
    ];
    for key in round_keys(key) {
        let key = vdupq_n_u32(key);
        left = round_words(left, key, &tables);
        right = round_words(right, key, &tables);
    }
    left.reverse();
    right.reverse();
    xor_transposed(first.as_chunks_mut::<16>().0, left);
    xor_transposed(second.as_chunks_mut::<16>().0, right);
    if let Some(last) = tail {
        let counters = vaddq_u32(counters, vdupq_n_u32(8));
        let mask = encrypt_group(key, [prefix[0], prefix[1], prefix[2], counters]);
        xor_transposed(last.as_chunks_mut::<16>().0, mask);
    }
}

#[target_feature(enable = "neon")]
fn xor_groups(key: &[u8; 16], prefix: &[u8; 12], first: u32, groups: &mut [[u8; 64]]) {
    let (prefix, mut counters) = counter_words(prefix, first);
    let (pairs, tail) = groups.as_chunks_mut::<2>();
    if !pairs.is_empty() {
        let tables = sbox_tables();
        let mut expanded = Zeroizing::new([0u32; 32]);
        for (word, round_key) in expanded.iter_mut().zip(round_keys(key)) {
            *word = round_key;
        }
        // Keep the bulk round loop over the expanded slice: LLVM generates a slower
        // register allocation when this loop is generalized over the key iterator.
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
            xor_transposed(first.as_chunks_mut::<16>().0, left);
            xor_transposed(second.as_chunks_mut::<16>().0, right);
            counters = vaddq_u32(counters, vdupq_n_u32(8));
        }
    }
    if let [last] = tail {
        // Generate the keys in step with this final group of four counters.
        let mask = encrypt_group(key, [prefix[0], prefix[1], prefix[2], counters]);
        xor_transposed(last.as_chunks_mut::<16>().0, mask);
    }
}
#[inline]
#[target_feature(enable = "neon")]
fn encrypt_group(key: &[u8; 16], mut words: [uint32x4_t; 4]) -> [uint32x4_t; 4] {
    let tables = sbox_tables();
    for key in round_keys(key) {
        words = round_words(words, vdupq_n_u32(key), &tables);
    }
    words.reverse();
    words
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
fn xor_transposed(group: &mut [[u8; 16]], [a, b, c, d]: [uint32x4_t; 4]) {
    // ST4 interleaves the four word vectors back into block order.
    let mut stream = [[0u32; 4]; 4];
    // SAFETY: the aligned output contains sixteen contiguous u32 words.
    unsafe { vst4q_u32(stream.as_mut_ptr().cast(), uint32x4x4_t(a, b, c, d)) };
    for (block, mask) in group.iter_mut().zip(stream) {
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
