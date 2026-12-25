//! AES-256 counter mode on the CPU's AES instructions.
//!
//! The generator keys one cipher per tree node and one per leaf, so key setup
//! counts as much as encryption. Only the 15 encryption round keys are derived
//! (FIPS 197 section 5.2). They stay in one array of the caller's frame and are
//! erased with 15 vector writes. Nothing is allocated.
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

    /// Encrypt `N` blocks. `AESE` adds its key before `SubBytes` and `ShiftRows`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn encrypt<const N: usize>(
        keys: &[Lane; ROUND_KEYS],
        mut blocks: [Lane; N],
    ) -> [Lane; N] {
        for key in &keys[..ROUND_KEYS - 2] {
            for block in &mut blocks {
                *block = vaesmcq_u8(vaeseq_u8(*block, *key));
            }
        }
        for block in &mut blocks {
            *block = veorq_u8(
                vaeseq_u8(*block, keys[ROUND_KEYS - 2]),
                keys[ROUND_KEYS - 1],
            );
        }
        blocks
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

    /// Encrypt `N` blocks. `AESENC` adds its key after `MixColumns`.
    #[inline]
    #[target_feature(enable = "aes")]
    pub(super) fn encrypt<const N: usize>(
        keys: &[Lane; ROUND_KEYS],
        mut blocks: [Lane; N],
    ) -> [Lane; N] {
        for block in &mut blocks {
            *block = _mm_xor_si128(*block, keys[0]);
        }
        for key in &keys[1..ROUND_KEYS - 1] {
            for block in &mut blocks {
                *block = _mm_aesenc_si128(*block, *key);
            }
        }
        for block in &mut blocks {
            *block = _mm_aesenclast_si128(*block, keys[ROUND_KEYS - 1]);
        }
        blocks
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

/// The encryption key schedule of AES-256. Exists only on a CPU with AES
/// instructions. **Secret**; erased on drop.
pub(super) struct Aes256([Lane; ROUND_KEYS]);

impl Aes256 {
    /// Expand `seed`, or `None` on a CPU without AES instructions.
    #[inline]
    pub(super) fn new(seed: &[u8; 32]) -> Option<Self> {
        if !available() {
            return None;
        }
        // SAFETY: `available` has checked the target features of `expand`.
        Some(Self(unsafe { expand(seed) }))
    }

    /// Encrypt `block`, `block + 1`, ... into `out`, the counter being the
    /// little-endian word at bytes `[0, 4)` of the block, modulo `2^32`. The last
    /// block is truncated.
    #[inline]
    pub(super) fn fill(&self, block: &[u8; BLOCK_BYTES], out: &mut [u8]) {
        // SAFETY: a schedule is made by `new` only, after `available` has checked
        // the target features of `stream`.
        unsafe { stream(&self.0, block, out) }
    }
}

impl Drop for Aes256 {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for Aes256 {}

/// `KeyExpansion` of FIPS 197 section 5.2 for a 256-bit key.
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "aes"))]
fn expand(seed: &[u8; 32]) -> [Lane; ROUND_KEYS] {
    let (words, _) = seed.as_chunks::<8>();
    let mut keys = [zero(); ROUND_KEYS];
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
    keys
}

/// The body of [`Aes256::fill`].
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "aes"))]
fn stream(keys: &[Lane; ROUND_KEYS], block: &[u8; BLOCK_BYTES], out: &mut [u8]) {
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
    let mut next = load(words[0], words[1]);
    let (blocks, tail) = out.as_chunks_mut::<BLOCK_BYTES>();
    let (batches, rest) = blocks.as_chunks_mut::<LANES>();
    for batch in batches {
        let mut lanes = [next; LANES];
        for lane in &mut lanes {
            *lane = next;
            // At most 2^32 blocks are produced, so the wrap never repeats a block.
            next = increment(next);
        }
        for (out, lane) in batch.iter_mut().zip(encrypt(keys, lanes)) {
            write(out, lane);
        }
    }
    for out in rest {
        let [lane] = encrypt(keys, [next]);
        next = increment(next);
        write(out, lane);
    }
    if !tail.is_empty() {
        let [lane] = encrypt(keys, [next]);
        let mut last = [0u8; BLOCK_BYTES];
        write(&mut last, lane);
        tail.copy_from_slice(&last[..tail.len()]);
        last.zeroize();
    }
}

#[cfg(test)]
mod tests {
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
        let Some(cipher) = Aes256::new(seed.as_slice().try_into().expect("32 bytes")) else {
            assert!(!available());
            return;
        };
        for (key, expected) in cipher.0.iter().zip(expected.chunks(16)) {
            // SAFETY: `new` returned a schedule, so the CPU has the features.
            let (low, high) = unsafe { store(*key) };
            assert_eq!([low, high].concat(), expected);
        }
    }

    #[test]
    fn the_stream_is_the_block_by_block_encryption_across_a_counter_wrap() {
        let seed: [u8; 32] = core::array::from_fn(|index| u8::try_from(index).expect("small"));
        let Some(cipher) = Aes256::new(&seed) else {
            assert!(!available());
            return;
        };
        // FIPS 197 Appendix C.3.
        let block: [u8; 16] =
            core::array::from_fn(|index| u8::try_from(index).expect("small") * 0x11);
        let mut out = [0u8; 16];
        cipher.fill(&block, &mut out);
        assert_eq!(out.to_vec(), bytes("8ea2b7ca516745bfeafc49904b496089"));

        let mut start = block;
        start[..4].copy_from_slice(&(u32::MAX - 10).to_le_bytes());
        let mut expected = Vec::new();
        for count in 0..40u32 {
            let mut one = start;
            one[..4].copy_from_slice(&(u32::MAX - 10).wrapping_add(count).to_le_bytes());
            let mut out = [0u8; 16];
            cipher.fill(&one, &mut out);
            expected.extend(out);
        }
        for len in 0..=expected.len() {
            let mut out = vec![0xa5u8; len + 1];
            cipher.fill(&start, &mut out[..len]);
            assert_eq!(out[..len], expected[..len], "{len}");
            assert_eq!(out[len], 0xa5);
        }
    }
}
