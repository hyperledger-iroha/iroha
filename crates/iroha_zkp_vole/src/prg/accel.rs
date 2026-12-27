//! AES-256 counter mode on the CPU's AES instructions.
//!
//! The generator keys one cipher per tree node and one per leaf, so key setup
//! counts as much as encryption. Only the 15 encryption round keys are derived
//! (FIPS 197 section 5.2). Nothing is allocated.
//!
//! The round keys and the blocks being encrypted are secret. Both live in one
//! [`Aes256`], which is made blank, is written in place, is never moved once it holds
//! a secret and is erased on drop. Copies the compiler keeps in registers or spills
//! from them are outside the reach of this code.
//!
//! Every instruction used runs in constant time. Lengths and counters are public.

use zeroize::{Zeroize, ZeroizeOnDrop};

use self::lanes::{
    Lane, encrypt, increment, load, prefix_xor, store, sub_last_word, sub_rotate_last_word, xor,
    zero,
};
use super::BLOCK_BYTES;

/// Round keys of AES-256.
const ROUND_KEYS: usize = 15;
/// Blocks encrypted side by side.
const LANES: usize = 8;

/// The operations on one 128-bit register, in the byte order of the AES state.
#[cfg(target_arch = "aarch64")]
mod lanes {
    use core::arch::aarch64::{
        uint8x16_t, vaddq_u32, vaeseq_u8, vaesmcq_u8, vcombine_u64, vcreate_u64, vdupq_laneq_u32,
        vdupq_n_u8, vdupq_n_u32, veorq_u8, veorq_u32, vextq_u8, vgetq_lane_u64, vorrq_u32,
        vreinterpretq_u8_u32, vreinterpretq_u8_u64, vreinterpretq_u32_u8, vreinterpretq_u64_u8,
        vsetq_lane_u32, vshlq_n_u32, vshrq_n_u32,
    };

    use super::ROUND_KEYS;

    /// One AES block or round key.
    pub(super) type Lane = uint8x16_t;

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn zero() -> Lane {
        vdupq_n_u8(0)
    }

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn xor(left: Lane, right: Lane) -> Lane {
        veorq_u8(left, right)
    }

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn load(low: [u8; 8], high: [u8; 8]) -> Lane {
        vreinterpretq_u8_u64(vcombine_u64(
            vcreate_u64(u64::from_le_bytes(low)),
            vcreate_u64(u64::from_le_bytes(high)),
        ))
    }

    /// The low and the high half of the register's bytes.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn store(lane: Lane) -> ([u8; 8], [u8; 8]) {
        let words = vreinterpretq_u64_u8(lane);
        (
            vgetq_lane_u64::<0>(words).to_le_bytes(),
            vgetq_lane_u64::<1>(words).to_le_bytes(),
        )
    }

    /// Add 1 to word 0 modulo `2^32`, leaving the other words alone.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn increment(block: Lane) -> Lane {
        let one = vsetq_lane_u32::<0>(1, vdupq_n_u32(0));
        vreinterpretq_u8_u32(vaddq_u32(vreinterpretq_u32_u8(block), one))
    }

    /// Encrypt `N` blocks in place. `AESE` adds its key before `SubBytes` and `ShiftRows`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn encrypt<const N: usize>(keys: &[Lane; ROUND_KEYS], blocks: &mut [Lane; N]) {
        for key in &keys[..ROUND_KEYS - 2] {
            for block in &mut *blocks {
                *block = vaesmcq_u8(vaeseq_u8(*block, *key));
            }
        }
        for block in blocks {
            *block = veorq_u8(
                vaeseq_u8(*block, keys[ROUND_KEYS - 2]),
                keys[ROUND_KEYS - 1],
            );
        }
    }

    /// `SubWord(w3)` in every word, for `key = w0 || w1 || w2 || w3`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn sub_last_word(key: Lane) -> Lane {
        // `ShiftRows` leaves a state of four equal columns unchanged.
        let words = vdupq_laneq_u32::<3>(vreinterpretq_u32_u8(key));
        vaeseq_u8(vreinterpretq_u8_u32(words), vdupq_n_u8(0))
    }

    /// `SubWord(RotWord(w3)) + constant` in every word.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn sub_rotate_last_word(key: Lane, constant: u32) -> Lane {
        let words = vreinterpretq_u32_u8(sub_last_word(key));
        let rotated = vorrq_u32(vshrq_n_u32::<8>(words), vshlq_n_u32::<24>(words));
        vreinterpretq_u8_u32(veorq_u32(rotated, vdupq_n_u32(constant)))
    }

    /// `(w0, w0 + w1, w0 + w1 + w2, w0 + w1 + w2 + w3)`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn prefix_xor(key: Lane) -> Lane {
        let pairs = veorq_u8(key, vextq_u8::<12>(vdupq_n_u8(0), key));
        veorq_u8(pairs, vextq_u8::<8>(vdupq_n_u8(0), pairs))
    }
}

/// The operations on one 128-bit register, in the byte order of the AES state.
#[cfg(target_arch = "x86_64")]
mod lanes {
    use core::arch::x86_64::{
        __m128i, _mm_add_epi32, _mm_aesenc_si128, _mm_aesenclast_si128, _mm_cvtsi128_si64,
        _mm_or_si128, _mm_set_epi32, _mm_set_epi64x, _mm_set1_epi32, _mm_setzero_si128,
        _mm_shuffle_epi32, _mm_slli_epi32, _mm_slli_si128, _mm_srli_epi32, _mm_unpackhi_epi64,
        _mm_xor_si128,
    };

    use super::ROUND_KEYS;

    /// One AES block or round key.
    pub(super) type Lane = __m128i;

    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn zero() -> Lane {
        _mm_setzero_si128()
    }

    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn xor(left: Lane, right: Lane) -> Lane {
        _mm_xor_si128(left, right)
    }

    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn load(low: [u8; 8], high: [u8; 8]) -> Lane {
        _mm_set_epi64x(i64::from_le_bytes(high), i64::from_le_bytes(low))
    }

    /// The low and the high half of the register's bytes.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn store(lane: Lane) -> ([u8; 8], [u8; 8]) {
        (
            _mm_cvtsi128_si64(lane).to_le_bytes(),
            _mm_cvtsi128_si64(_mm_unpackhi_epi64(lane, lane)).to_le_bytes(),
        )
    }

    /// Add 1 to word 0 modulo `2^32`, leaving the other words alone.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn increment(block: Lane) -> Lane {
        _mm_add_epi32(block, _mm_set_epi32(0, 0, 0, 1))
    }

    /// Encrypt `N` blocks in place. `AESENC` adds its key after `MixColumns`.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn encrypt<const N: usize>(keys: &[Lane; ROUND_KEYS], blocks: &mut [Lane; N]) {
        for block in &mut *blocks {
            *block = _mm_xor_si128(*block, keys[0]);
        }
        for key in &keys[1..ROUND_KEYS - 1] {
            for block in &mut *blocks {
                *block = _mm_aesenc_si128(*block, *key);
            }
        }
        for block in blocks {
            *block = _mm_aesenclast_si128(*block, keys[ROUND_KEYS - 1]);
        }
    }

    /// `SubWord(w3)` in every word, for `key = w0 || w1 || w2 || w3`.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn sub_last_word(key: Lane) -> Lane {
        // `ShiftRows` leaves a state of four equal columns unchanged.
        _mm_aesenclast_si128(_mm_shuffle_epi32::<0xff>(key), _mm_setzero_si128())
    }

    /// `SubWord(RotWord(w3)) + constant` in every word.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn sub_rotate_last_word(key: Lane, constant: u32) -> Lane {
        let words = sub_last_word(key);
        let rotated = _mm_or_si128(_mm_srli_epi32::<8>(words), _mm_slli_epi32::<24>(words));
        _mm_xor_si128(rotated, _mm_set1_epi32(constant.cast_signed()))
    }

    /// `(w0, w0 + w1, w0 + w1 + w2, w0 + w1 + w2 + w3)`.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn prefix_xor(key: Lane) -> Lane {
        let pairs = _mm_xor_si128(key, _mm_slli_si128::<4>(key));
        _mm_xor_si128(pairs, _mm_slli_si128::<8>(pairs))
    }
}

/// Whether this CPU has the instructions of [`Aes256`].
fn available() -> bool {
    #[cfg(target_arch = "aarch64")]
    let available = std::arch::is_aarch64_feature_detected!("neon")
        && std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(target_arch = "x86_64")]
    let available = std::arch::is_x86_feature_detected!("aes");
    available
}

/// The working memory of AES-256 in counter mode: the encryption key schedule and the
/// blocks being encrypted. Exists only on a CPU with AES instructions. **Secret** once
/// used; erased on drop.
pub(super) struct Aes256 {
    keys: [Lane; ROUND_KEYS],
    lanes: [Lane; LANES],
}

impl Aes256 {
    /// Zeros, or `None` on a CPU without AES instructions. There is no secret in the
    /// value yet, so it may be moved.
    #[inline]
    pub(super) fn blank() -> Option<Self> {
        if !available() {
            return None;
        }
        // SAFETY: `available` has checked the target features of `zero`.
        let zero = unsafe { zero() };
        Some(Self {
            keys: [zero; ROUND_KEYS],
            lanes: [zero; LANES],
        })
    }

    /// Expand `seed` in place and encrypt `block`, `block + 1`, ... into `out`, the
    /// counter being the little-endian word at bytes `[0, 4)` of the block, modulo
    /// `2^32`. The last block is truncated.
    #[inline]
    pub(super) fn fill(&mut self, seed: &[u8; 32], block: &[u8; BLOCK_BYTES], out: &mut [u8]) {
        // SAFETY: a value is made by `blank` only, after `available` has checked the
        // target features of both functions.
        unsafe {
            expand(&mut self.keys, seed);
            stream(&self.keys, &mut self.lanes, block, out);
        }
    }
}

impl Drop for Aes256 {
    #[inline]
    fn drop(&mut self) {
        self.keys.zeroize();
        self.lanes.zeroize();
    }
}

impl ZeroizeOnDrop for Aes256 {}

/// `KeyExpansion` of FIPS 197 section 5.2 for a 256-bit key.
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "aes"))]
fn expand(keys: &mut [Lane; ROUND_KEYS], seed: &[u8; 32]) {
    let (words, _) = seed.as_chunks::<8>();
    keys[0] = load(words[0], words[1]);
    keys[1] = load(words[2], words[3]);
    let mut constant = 1;
    for index in 2..ROUND_KEYS {
        let word = if index % 2 == 0 {
            let word = sub_rotate_last_word(keys[index - 1], constant);
            constant <<= 1;
            word
        } else {
            sub_last_word(keys[index - 1])
        };
        keys[index] = xor(prefix_xor(keys[index - 2]), word);
    }
}

/// Counter mode under the round keys `keys`, with the blocks in `lanes`.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "aes"))]
fn stream(
    keys: &[Lane; ROUND_KEYS],
    lanes: &mut [Lane; LANES],
    block: &[u8; BLOCK_BYTES],
    out: &mut [u8],
) {
    #[inline]
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
    #[cfg_attr(target_arch = "x86_64", target_feature(enable = "aes"))]
    fn write(out: &mut [u8; BLOCK_BYTES], lane: Lane) {
        let (halves, _) = out.as_chunks_mut::<8>();
        let (low, high) = store(lane);
        halves[0] = low;
        halves[1] = high;
    }

    let (words, _) = block.as_chunks::<8>();
    // Counter blocks are public. At most 2^32 are used, so the wrap never repeats one.
    let mut next = load(words[0], words[1]);
    let (blocks, tail) = out.as_chunks_mut::<BLOCK_BYTES>();
    let (batches, rest) = blocks.as_chunks_mut::<LANES>();
    for batch in batches {
        for lane in &mut *lanes {
            *lane = next;
            next = increment(next);
        }
        encrypt(keys, lanes);
        for (out, lane) in batch.iter_mut().zip(&*lanes) {
            write(out, *lane);
        }
    }
    let [lane, ..] = lanes;
    let single = std::array::from_mut(lane);
    for out in rest {
        single[0] = next;
        next = increment(next);
        encrypt(keys, single);
        write(out, single[0]);
    }
    if !tail.is_empty() {
        single[0] = next;
        encrypt(keys, single);
        let mut last = [0u8; BLOCK_BYTES];
        write(&mut last, single[0]);
        tail.copy_from_slice(&last[..tail.len()]);
        last.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use std::mem::ManuallyDrop;

    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len() / 2)
            .map(|index| u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).expect("hex"))
            .collect()
    }

    /// FIPS 197 Appendix A.3: the whole expanded key.
    #[test]
    fn the_schedule_is_the_published_expansion() {
        let seed = bytes("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        let expected = bytes(concat!(
            "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
            "9ba354118e6925afa51a8b5f2067fcdea8b09c1a93d194cdbe49846eb75d5b9a",
            "d59aecb85bf3c917fee94248de8ebe96b5a9328a2678a647983122292f6c79b3",
            "812c81addadf48ba24360af2fab8b46498c5bfc9bebd198e268c3ba709e04214",
            "68007bacb2df331696e939e46c518d80c814e20476a9fb8a5025c02d59c58239",
            "de1369676ccc5a71fa2563959674ee155886ca5d2e2f31d77e0af1fa27cf73c3",
            "749c47ab18501ddae2757e4f7401905acafaaae3e4d59b349adf6acebd10190d",
            "fe4890d1e6188d0b046df344706c631e",
        ));
        let Some(mut cipher) = Aes256::blank() else {
            assert!(!available());
            return;
        };
        cipher.fill(
            seed.as_slice().try_into().expect("32 bytes"),
            &[0; 16],
            &mut [],
        );
        for (key, expected) in cipher.keys.iter().zip(expected.chunks(16)) {
            // SAFETY: `blank` returned a value, so the CPU has the features.
            let (low, high) = unsafe { store(*key) };
            assert_eq!([low, high].concat(), expected);
        }
    }

    /// Every length leaves round keys and output behind in the working memory. After
    /// the drop all of it is zero.
    #[test]
    fn the_schedule_and_the_blocks_are_erased_on_drop() {
        const BYTES: usize = size_of::<Aes256>();
        assert_eq!(BYTES, 16 * (ROUND_KEYS + LANES));
        for len in [0, 1, 16, 64, 128, 144] {
            let Some(cipher) = Aes256::blank() else {
                assert!(!available());
                return;
            };
            let mut cipher = ManuallyDrop::new(cipher);
            let mut out = vec![0; len];
            cipher.fill(&[0x5a; 32], &[1; 16], &mut out);
            let storage = &raw mut cipher;
            let content = storage.cast::<[u8; BYTES]>();
            // SAFETY: `storage` is a live local: registers without padding, all of them
            // written. It stays live when the value in it is dropped, which happens
            // once, and any content is valid as bytes.
            let (used, dropped) = unsafe {
                let used = content.read();
                ManuallyDrop::drop(&mut *storage);
                (used, content.read())
            };
            // The compiler chooses the order of the two fields.
            let keys = &used[core::mem::offset_of!(Aes256, keys)..][..16 * ROUND_KEYS];
            let lanes = &used[core::mem::offset_of!(Aes256, lanes)..][..16 * LANES];
            assert!(keys.as_chunks::<16>().0.iter().all(|key| *key != [0; 16]));
            assert_eq!(lanes.iter().any(|byte| *byte != 0), len > 0, "{len}");
            assert_eq!(dropped, [0; BYTES], "{len}");
        }
    }

    #[test]
    fn the_stream_is_the_block_by_block_encryption_across_a_counter_wrap() {
        let seed: [u8; 32] = core::array::from_fn(|index| u8::try_from(index).expect("small"));
        let Some(mut cipher) = Aes256::blank() else {
            assert!(!available());
            return;
        };
        // FIPS 197 Appendix C.3.
        let block: [u8; 16] =
            core::array::from_fn(|index| u8::try_from(index).expect("small") * 0x11);
        let mut out = [0u8; 16];
        cipher.fill(&seed, &block, &mut out);
        assert_eq!(out.to_vec(), bytes("8ea2b7ca516745bfeafc49904b496089"));

        let mut start = block;
        start[..4].copy_from_slice(&(u32::MAX - 10).to_le_bytes());
        let mut expected = Vec::new();
        for count in 0..40u32 {
            let mut one = start;
            one[..4].copy_from_slice(&(u32::MAX - 10).wrapping_add(count).to_le_bytes());
            let mut out = [0u8; 16];
            cipher.fill(&seed, &one, &mut out);
            expected.extend(out);
        }
        for len in 0..=expected.len() {
            let mut out = vec![0xa5u8; len + 1];
            cipher.fill(&seed, &start, &mut out[..len]);
            assert_eq!(out[..len], expected[..len], "{len}");
            assert_eq!(out[len], 0xa5);
        }
    }
}
