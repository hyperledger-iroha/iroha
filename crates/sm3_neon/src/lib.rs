#![allow(clippy::missing_const_for_fn)]
//! NEON helpers for the SM3 hash function.
//!
//! Complete blocks are borrowed directly. The compression function expands four message words
//! at a time in a rolling NEON schedule.
#[cfg(target_arch = "aarch64")]
mod neon {
    use core::arch::aarch64::*;

    #[inline]
    pub fn is_supported() -> bool {
        cfg!(feature = "force-neon") || std::arch::is_aarch64_feature_detected!("neon")
    }
    /// Compute an SM3 digest using the NEON path. Returns `None` when NEON is
    /// unavailable so callers can fall back to the scalar routine.
    pub fn digest(message: &[u8]) -> Option<[u8; 32]> {
        if !is_supported() {
            return None;
        }
        Some(unsafe { digest_neon(message) })
    }
    #[target_feature(enable = "neon")]
    fn digest_neon(message: &[u8]) -> [u8; 32] {
        const IV: [u32; 8] = [
            0x7380_166F,
            0x4914_B2B9,
            0x1724_42D7,
            0xDA8A_0600,
            0xA96F_30BC,
            0x1631_38AA,
            0xE38D_EE4D,
            0xB0FB_0E4E,
        ];
        let mut state = IV;
        let (blocks, tail) = message.as_chunks::<64>();
        let final_index = blocks.len() + usize::from(tail.len() >= 56);
        let mut last = [0u8; 64];
        last[..tail.len()].copy_from_slice(tail);
        last[tail.len()] = 0x80;
        // Full blocks and the one or two padding blocks share a compression
        // loop, so the chaining state can stay in registers between blocks.
        for index in 0..=final_index {
            let block = if let Some(block) = blocks.get(index) {
                block
            } else {
                if index == final_index {
                    if index > blocks.len() {
                        last.fill(0);
                    }
                    last[56..]
                        .copy_from_slice(&(message.len() as u64).wrapping_mul(8).to_be_bytes());
                }
                &last
            };
            compress_block(&mut state, block);
        }
        let mut out = [0u8; 32];
        for (slot, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(state.iter()) {
            slot.copy_from_slice(&value.to_be_bytes());
        }
        out
    }
    // W[j..j+4] from the preceding 16 words. Each vector holds four words,
    // oldest first. For each index k, the SM3 recurrence reads W[k-d] for
    // d = 16, 13, 9, 6, 3.
    #[inline]
    #[target_feature(enable = "neon")]
    fn expand(a: uint32x4_t, b: uint32x4_t, c: uint32x4_t, d: uint32x4_t) -> uint32x4_t {
        let zero = vdupq_n_u32(0);
        let minus_13 = vextq_u32::<3>(a, b);
        let minus_9 = vextq_u32::<3>(b, c);
        let minus_6 = vextq_u32::<2>(c, d);
        let minus_3 = vextq_u32::<1>(d, zero);
        let rotated_3 = vsriq_n_u32::<17>(vshlq_n_u32::<15>(minus_3), minus_3);
        let x = veorq_u32(veorq_u32(a, minus_9), rotated_3);
        let rot15 = vsriq_n_u32::<17>(vshlq_n_u32::<15>(x), x);
        let rot23 = vsriq_n_u32::<9>(vshlq_n_u32::<23>(x), x);
        let p1 = veorq_u32(veorq_u32(x, rot15), rot23);
        let rot7 = vsriq_n_u32::<25>(vshlq_n_u32::<7>(minus_13), minus_13);
        let next = veorq_u32(p1, veorq_u32(rot7, minus_6));

        // The last lane depends on the newly computed first lane. P1 is linear
        // over XOR, so we can add its missing P1(ROL15(W[j])) contribution now.
        // Place W[j] in the last lane with zeros in the other lanes.
        let first = vextq_u32::<1>(zero, next);
        let rot6 = vsriq_n_u32::<26>(vshlq_n_u32::<6>(first), first);
        let rot15 = vsriq_n_u32::<17>(vshlq_n_u32::<15>(first), first);
        let rot30 = vsriq_n_u32::<2>(vshlq_n_u32::<30>(first), first);
        veorq_u32(next, veorq_u32(rot6, veorq_u32(rot15, rot30)))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
        let (chunks, _) = block.as_chunks::<16>();
        let [mut w0, mut w4, mut w8, mut w12] = core::array::from_fn(|i| {
            // SAFETY: each chunk contains 16 bytes and NEON accepts unaligned loads.
            let native = unsafe { vld1q_u8(chunks[i].as_ptr()) };
            #[cfg(target_endian = "little")]
            let native = vrev32q_u8(native);
            vreinterpretq_u32_u8(native)
        });
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        // Within a four-round group the round constants differ by a one-bit
        // rotation. Advance the base by four bits for the next group.
        let mut group_constant = 0x79CC_4519u32;
        for group in 0..16 {
            if group == 4 {
                group_constant = 0x7A87_9D8Au32.rotate_left(16);
            }
            let [words, primes] = [w0, veorq_u32(w0, w4)].map(|v| {
                [
                    vgetq_lane_u32::<0>(v),
                    vgetq_lane_u32::<1>(v),
                    vgetq_lane_u32::<2>(v),
                    vgetq_lane_u32::<3>(v),
                ]
            });
            // Groups 0..13 produce W[16..68]. The last three groups consume the
            // remaining window, including W[64..68] for the final four XORs.
            let next = if group < 13 {
                expand(w0, w4, w8, w12)
            } else {
                vdupq_n_u32(0)
            };
            (w0, w4, w8, w12) = (w4, w8, w12, next);
            for lane in 0..4 {
                let (ff, gg) = if group < 4 {
                    (a ^ b ^ c, e ^ f ^ g)
                } else {
                    ((a & b) | ((a | b) & c), g ^ (e & (f ^ g)))
                };
                let a12 = a.rotate_left(12);
                let ss1 = a12
                    .wrapping_add(e)
                    .wrapping_add(group_constant.rotate_left(lane as u32))
                    .rotate_left(7);
                let tt1 = d
                    .wrapping_add(primes[lane])
                    .wrapping_add(ff)
                    .wrapping_add(ss1 ^ a12);
                let tt2 = h
                    .wrapping_add(words[lane])
                    .wrapping_add(gg)
                    .wrapping_add(ss1);
                d = c;
                c = b.rotate_left(9);
                b = a;
                a = tt1;
                h = g;
                g = f.rotate_left(19);
                f = e;
                e = tt2 ^ tt2.rotate_left(9) ^ tt2.rotate_left(17);
            }
            group_constant = group_constant.rotate_left(4);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot ^= value;
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn four_word_expansion_matches_scalar_on_every_basis_vector() {
            if !is_supported() {
                return;
            }
            // The recurrence is linear over XOR. These 512 windows span all
            // possible inputs, including the just-computed W[16] in W[19].
            for bit in 0..512 {
                let mut words = [0u32; 20];
                words[bit / 32] = 1 << (bit % 32);
                for j in 16..20 {
                    let x = words[j - 16] ^ words[j - 9] ^ words[j - 3].rotate_left(15);
                    words[j] = x
                        ^ x.rotate_left(15)
                        ^ x.rotate_left(23)
                        ^ words[j - 13].rotate_left(7)
                        ^ words[j - 6];
                }
                let mut expanded = [0u32; 4];
                // SAFETY: NEON is available. All four input loads and the
                // four-word output store fit in their respective arrays.
                unsafe {
                    let [a, b, c, d] = core::array::from_fn(|i| vld1q_u32(words[4 * i..].as_ptr()));
                    vst1q_u32(expanded.as_mut_ptr(), expand(a, b, c, d));
                }
                assert_eq!(expanded, words[16..20], "input bit {bit}");
            }
        }
    }
}
#[cfg(target_arch = "aarch64")]
pub use neon::{digest, is_supported};
#[cfg(not(target_arch = "aarch64"))]
#[inline]
pub fn is_supported() -> bool {
    false
}
#[cfg(not(target_arch = "aarch64"))]
#[inline]
pub fn digest(_: &[u8]) -> Option<[u8; 32]> {
    None
}
#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::*;
    use rand::{RngExt, SeedableRng, rngs::StdRng};
    use sm3::{Digest, Sm3};
    #[test]
    fn digest_matches_scalar() {
        if !is_supported() {
            eprintln!("skipping SM3 NEON test: NEON not available");
            return;
        }
        let vectors = [
            b"".as_slice(),
            b"abc".as_slice(),
            b"abcdefghijklmnopqrstuvwxyz0123456789".as_slice(),
            &[0u8; 128],
        ];
        for message in vectors {
            assert_eq!(
                scalar_digest(message),
                digest(message).expect("NEON path"),
                "SM3 NEON mismatch for vector {message:?}"
            );
        }
        let mut rng = StdRng::seed_from_u64(0xDEADBEEFCAFEBABE);
        for size in [
            1usize, 3, 7, 16, 31, 63, 64, 65, 127, 255, 256, 511, 512, 513,
        ] {
            let mut msg = vec![0u8; size];
            rng.fill(&mut msg[..]);
            assert_eq!(
                scalar_digest(&msg),
                digest(&msg).expect("NEON path"),
                "SM3 NEON mismatch for random len {size}"
            );
        }
    }
    #[test]
    fn digest_matches_golden_vectors() {
        if !is_supported() {
            eprintln!("skipping SM3 NEON golden test: NEON not available");
            return;
        }
        const LONG_BLOCK: &[u8] =
            b"abcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcd";
        const GOLDEN: [(&[u8], [u8; 32]); 3] = [
            (
                b"",
                [
                    0x1a, 0xb2, 0x1d, 0x83, 0x55, 0xcf, 0xa1, 0x7f, 0x8e, 0x61, 0x19, 0x48, 0x31,
                    0xe8, 0x1a, 0x8f, 0x22, 0xbe, 0xc8, 0xc7, 0x28, 0xfe, 0xfb, 0x74, 0x7e, 0xd0,
                    0x35, 0xeb, 0x50, 0x82, 0xaa, 0x2b,
                ],
            ),
            (
                b"abc",
                [
                    0x66, 0xc7, 0xf0, 0xf4, 0x62, 0xee, 0xed, 0xd9, 0xd1, 0xf2, 0xd4, 0x6b, 0xdc,
                    0x10, 0xe4, 0xe2, 0x41, 0x67, 0xc4, 0x87, 0x5c, 0xf2, 0xf7, 0xa2, 0x29, 0x7d,
                    0xa0, 0x2b, 0x8f, 0x4b, 0xa8, 0xe0,
                ],
            ),
            (
                LONG_BLOCK,
                [
                    0xde, 0xbe, 0x9f, 0xf9, 0x22, 0x75, 0xb8, 0xa1, 0x38, 0x60, 0x48, 0x89, 0xc1,
                    0x8e, 0x5a, 0x4d, 0x6f, 0xdb, 0x70, 0xe5, 0x38, 0x7e, 0x57, 0x65, 0x29, 0x3d,
                    0xcb, 0xa3, 0x9c, 0x0c, 0x57, 0x32,
                ],
            ),
        ];
        for (message, expected) in GOLDEN {
            let digest = super::digest(message).expect("NEON path");
            assert_eq!(
                digest, expected,
                "SM3 NEON digest mismatch for message {message:?}"
            );
        }
    }
    #[test]
    fn every_padding_offset_matches_scalar() {
        if !is_supported() {
            return;
        }
        let input: Vec<u8> = (0..4225).map(|i| (i * 23) as u8).collect();
        for blocks in [0, 1, 2, 3, 7, 16, 63, 64] {
            for tail in 0..64 {
                let len = blocks * 64 + tail;
                let message = &input[1..1 + len];
                assert_eq!(digest(message), Some(scalar_digest(message)), "len {len}");
            }
        }
    }
    #[test]
    fn single_bit_blocks_match_scalar() {
        if !is_supported() {
            return;
        }
        for bit in 0..512 {
            let mut message = [0u8; 64];
            message[bit / 8] = 1 << (bit % 8);
            assert_eq!(digest(&message), Some(scalar_digest(&message)), "bit {bit}");
        }
    }
    fn scalar_digest(message: &[u8]) -> [u8; 32] {
        let mut hasher = Sm3::new();
        hasher.update(message);
        let mut out = [0u8; 32];
        out.copy_from_slice(&hasher.finalize());
        out
    }
}
