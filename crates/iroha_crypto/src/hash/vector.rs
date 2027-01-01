//! RFC 7693 §§2–3, unkeyed, sequential mode, digest length 32. Each SIMD lane
//! is one whole message. There is no tree-mode parameter or cross-lane mixing.
//! The single schedule below is expanded in both instruction sets so message
//! indices and rotation immediates are constants throughout the round function.

use super::{Hash, WIDTH};

/// BLAKE2b block size in bytes.
const BLOCK: usize = 128;

/// Initialization vector from RFC 7693 §2.6.
const IV: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

/// Message word permutations from §2.7. Rounds ten and eleven repeat zero and one.
const SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// Mixing function G. Each add wraps separately in each 64-bit lane.
macro_rules! mix {
    ($v:ident, $rotate:ident, $a:literal, $b:literal, $c:literal, $d:literal, $x:expr, $y:expr) => {{
        $v[$a] = add(add($v[$a], $x), $v[$b]);
        $v[$d] = $rotate::<32>($v[$d], $v[$a]);
        $v[$c] = add($v[$c], $v[$d]);
        $v[$b] = $rotate::<24>($v[$b], $v[$c]);
        $v[$a] = add(add($v[$a], $y), $v[$b]);
        $v[$d] = $rotate::<16>($v[$d], $v[$a]);
        $v[$c] = add($v[$c], $v[$d]);
        $v[$b] = $rotate::<63>($v[$b], $v[$c]);
    }};
}

/// Four column Gs followed by four diagonal Gs per round.
macro_rules! rounds {
    ($v:ident, $m:ident, $rotate:ident, $($r:literal),+) => {
        $({
            const S: [usize; 16] = SIGMA[$r];
            mix!($v, $rotate, 0, 4, 8, 12, $m[S[0]], $m[S[1]]);
            mix!($v, $rotate, 1, 5, 9, 13, $m[S[2]], $m[S[3]]);
            mix!($v, $rotate, 2, 6, 10, 14, $m[S[4]], $m[S[5]]);
            mix!($v, $rotate, 3, 7, 11, 15, $m[S[6]], $m[S[7]]);
            mix!($v, $rotate, 0, 5, 10, 15, $m[S[8]], $m[S[9]]);
            mix!($v, $rotate, 1, 6, 11, 12, $m[S[10]], $m[S[11]]);
            mix!($v, $rotate, 2, 7, 8, 13, $m[S[12]], $m[S[13]]);
            mix!($v, $rotate, 3, 4, 9, 14, $m[S[14]], $m[S[15]]);
        })+
    };
}

/// Generate a complete kernel inside its feature boundary. Full blocks are
/// borrowed even when unaligned. Only a short final block needs a padded copy.
macro_rules! kernel {
    ($name:ident, $features:literal, $rotate:ident) => {
        /// Hash four equal-length slices after runtime feature detection.
        #[target_feature(enable = $features)]
        pub(super) fn $name(messages: [&[u8]; WIDTH]) -> [Hash; WIDTH] {
            let mut h = [
                splat(IV[0] ^ 0x0101_0020),
                splat(IV[1]),
                splat(IV[2]),
                splat(IV[3]),
                splat(IV[4]),
                splat(IV[5]),
                splat(IV[6]),
                splat(IV[7]),
            ];
            let len = messages[0].len();
            let mut offset = 0;
            loop {
                let bytes = (len - offset).min(BLOCK);
                let end = offset + bytes;
                let last = end == len;
                let mut padded;
                let blocks = if bytes == BLOCK {
                    messages.map(|message| message[offset..end].first_chunk::<BLOCK>().unwrap())
                } else {
                    padded = [[0_u8; BLOCK]; WIDTH];
                    for (block, message) in padded.iter_mut().zip(messages) {
                        block[..bytes].copy_from_slice(&message[offset..end]);
                    }
                    padded.each_ref()
                };
                let mut m = [splat(0); 16];
                for (i, word) in m.iter_mut().enumerate() {
                    *word = gather(blocks, i);
                }
                // Each lane counts its own unpadded bytes, never the sum over the
                // group. Equal strides make all four counters and flags equal.
                // No Rust slice on these targets can carry into the high word.
                let mut v = [
                    h[0],
                    h[1],
                    h[2],
                    h[3],
                    h[4],
                    h[5],
                    h[6],
                    h[7],
                    splat(IV[0]),
                    splat(IV[1]),
                    splat(IV[2]),
                    splat(IV[3]),
                    splat(IV[4] ^ end as u64),
                    splat(IV[5]),
                    splat(if last { !IV[6] } else { IV[6] }),
                    splat(IV[7]),
                ];
                rounds!(v, m, $rotate, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1);
                for i in 0..8 {
                    h[i] = xor(h[i], xor(v[i], v[i + 8]));
                }
                if last {
                    break;
                }
                offset = end;
            }
            let mut out = [[0_u8; Hash::LENGTH]; WIDTH];
            for (i, word) in h[..4].iter().enumerate() {
                for (digest, bytes) in out.iter_mut().zip(scatter(*word)) {
                    digest[i * 8..][..8].copy_from_slice(&bytes);
                }
            }
            out.map(Hash::prehashed)
        }
    };
}

#[cfg(target_arch = "aarch64")]
use std::arch::aarch64::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

/// Two independent NEON vectors per word, one for messages 0–1 and one for 2–3.
#[cfg(target_arch = "aarch64")]
type Word = [uint64x2_t; 2];

/// Broadcast one parameter to both pairs.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn splat(value: u64) -> Word {
    [vdupq_n_u64(value); 2]
}

/// Load one unaligned little-endian word from each message.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn gather(blocks: [&[u8; BLOCK]; WIDTH], word: usize) -> Word {
    let [a, b, c, d] = blocks.map(|block| u64::from_le_bytes(block.as_chunks::<8>().0[word]));
    [
        vcombine_u64(vcreate_u64(a), vcreate_u64(b)),
        vcombine_u64(vcreate_u64(c), vcreate_u64(d)),
    ]
}

/// Invert the gather in message order.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn scatter([a, b]: Word) -> [[u8; 8]; WIDTH] {
    [
        vgetq_lane_u64::<0>(a).to_le_bytes(),
        vgetq_lane_u64::<1>(a).to_le_bytes(),
        vgetq_lane_u64::<0>(b).to_le_bytes(),
        vgetq_lane_u64::<1>(b).to_le_bytes(),
    ]
}

/// Add the two vector pairs independently.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn add(a: Word, b: Word) -> Word {
    [vaddq_u64(a[0], b[0]), vaddq_u64(a[1], b[1])]
}

/// XOR the two vector pairs independently.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn xor(a: Word, b: Word) -> Word {
    [veorq_u64(a[0], b[0]), veorq_u64(a[1], b[1])]
}

/// Rotate a single pair without SHA3. SRI retains the high bits of the left shift.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn rotate<const R: i32>(x: uint64x2_t) -> uint64x2_t {
    match R {
        32 => vreinterpretq_u64_u32(vrev64q_u32(vreinterpretq_u32_u64(x))),
        24 => vsriq_n_u64::<24>(vshlq_n_u64::<40>(x), x),
        16 => vsriq_n_u64::<16>(vshlq_n_u64::<48>(x), x),
        63 => vsriq_n_u64::<63>(vshlq_n_u64::<1>(x), x),
        _ => unreachable!("fixed BLAKE2b rotation"),
    }
}

/// NEON exclusive-or followed by a lane-wise rotate right.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn neon_rotate<const R: i32>(a: Word, b: Word) -> Word {
    let [lo, hi] = xor(a, b);
    [rotate::<R>(lo), rotate::<R>(hi)]
}

/// FEAT_SHA3 fuses each exclusive-or and rotate right into one XAR.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon,sha3")]
fn xar_rotate<const R: i32>(a: Word, b: Word) -> Word {
    [vxarq_u64::<R>(a[0], b[0]), vxarq_u64::<R>(a[1], b[1])]
}

#[cfg(target_arch = "aarch64")]
kernel!(neon, "neon", neon_rotate);
#[cfg(target_arch = "aarch64")]
kernel!(xar, "neon,sha3", xar_rotate);

/// Broadcast one parameter to all four lanes, preserving every bit.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
fn splat(value: u64) -> __m256i {
    _mm256_set1_epi64x(value.cast_signed())
}

/// Load one unaligned little-endian word from each message.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
fn gather(blocks: [&[u8; BLOCK]; WIDTH], word: usize) -> __m256i {
    let [a, b, c, d] = blocks.map(|block| i64::from_le_bytes(block.as_chunks::<8>().0[word]));
    _mm256_setr_epi64x(a, b, c, d)
}

/// Invert the gather in message order.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
fn scatter(x: __m256i) -> [[u8; 8]; WIDTH] {
    [
        _mm256_extract_epi64::<0>(x).to_le_bytes(),
        _mm256_extract_epi64::<1>(x).to_le_bytes(),
        _mm256_extract_epi64::<2>(x).to_le_bytes(),
        _mm256_extract_epi64::<3>(x).to_le_bytes(),
    ]
}

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{_mm256_add_epi64 as add, _mm256_xor_si256 as xor};

/// Byte shuffles stay within each 128-bit half. The mask for the second
/// 64-bit word in a half therefore adds eight to every byte index.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
fn avx_rotate<const R: i32>(a: __m256i, b: __m256i) -> __m256i {
    let x = xor(a, b);
    match R {
        32 => _mm256_shuffle_epi32::<0xb1>(x),
        24 | 16 => {
            let low = if R == 24 {
                0x0201_0007_0605_0403
            } else {
                0x0100_0706_0504_0302
            };
            let high = low + 0x0808_0808_0808_0808;
            _mm256_shuffle_epi8(x, _mm256_setr_epi64x(low, high, low, high))
        }
        63 => _mm256_or_si256(add(x, x), _mm256_srli_epi64::<63>(x)),
        _ => unreachable!("fixed BLAKE2b rotation"),
    }
}

#[cfg(target_arch = "x86_64")]
kernel!(avx2, "avx2", avx_rotate);
