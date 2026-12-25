//! AES-CTR based pseudorandom generator (FAEST v3.0 section 3.3, Figure 3.6).
//!
//! `PRG(sd, iv, twk; m)` encrypts counter blocks with AES-`lambda` keyed by the seed
//! `sd`. The 128-bit `iv` is four little-endian 32-bit words. The tweak is added to
//! word 3 and the block counter `0, 1, 2, ...` to word 0, each modulo `2^32` and
//! without carry into a neighbouring word. The ciphertext blocks are concatenated
//! and truncated to `m` bits; when `m` is not a multiple of 8 the last byte keeps
//! its low-order bits and the bits above are zero.
//!
//! # Backends
//!
//! [`Prg::new`] uses the portable, constant-time fixsliced AES unless the crate's
//! `accel` feature is enabled, in which case it uses AES instructions wherever the
//! CPU has them: AES-256, the only key size of the 256-bit rows, through this
//! crate's encrypt-only schedule, AES-128 and AES-192 through the autodetecting
//! ciphers of the `aes` crate. [`Prg::new_portable`] always uses the portable AES.
//! Both produce identical bytes.
//!
//! The key schedule is held in the generator itself: keying one allocates nothing.
//! It is erased on drop. [`prg`] keys, runs and erases a generator in one call,
//! which is how the trees and the small VOLEs use it.

use core::fmt;

use aes::{
    Block,
    cipher::{BlockCipherEncrypt, KeyInit},
};
use thiserror::Error;
use zeroize::Zeroize;

use crate::params::{IV_BYTES, SecurityLevel};

#[cfg(all(
    feature = "accel",
    target_endian = "little",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[allow(unsafe_code)]
mod accel;

/// The same interface on targets without an AES instruction path: no schedule
/// exists, so every caller takes the portable cipher.
#[cfg(not(all(
    feature = "accel",
    target_endian = "little",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
mod accel {
    use core::convert::Infallible;

    use super::BLOCK_BYTES;

    /// Has no values.
    pub(super) struct Aes256(Infallible);

    impl Aes256 {
        pub(super) const fn new(_seed: &[u8; 32]) -> Option<Self> {
            None
        }

        pub(super) const fn fill(&self, _block: &[u8; BLOCK_BYTES], _out: &mut [u8]) {
            match self.0 {}
        }
    }
}

/// AES block size in bytes.
const BLOCK_BYTES: usize = 16;
/// Number of counter blocks encrypted per batch.
const BATCH_BLOCKS: usize = 8;
/// Largest output in bytes: `2^32` blocks.
const MAX_OUTPUT_BYTES: u64 = (1 << 32) * 16;

/// Errors of the pseudorandom generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PrgError {
    /// The seed is not 16, 24 or 32 bytes long.
    #[error("the seed must be 16, 24 or 32 bytes long, got {actual}")]
    InvalidSeedLength {
        /// Supplied length in bytes.
        actual: usize,
    },
    /// The output buffer does not hold exactly the requested number of bits.
    #[error("{bits} output bits need a buffer of {expected} bytes, got {actual}")]
    InvalidOutputLength {
        /// Requested output length in bits.
        bits: usize,
        /// Required buffer length in bytes.
        expected: usize,
        /// Supplied buffer length in bytes.
        actual: usize,
    },
    /// More than `2^32` blocks were requested from one call.
    #[error("one call yields at most 2^32 blocks, {bytes} bytes requested")]
    OutputTooLong {
        /// Requested output length in bytes.
        bytes: usize,
    },
}

/// Which AES implementation a [`Prg`] runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Backend {
    /// Portable constant-time fixsliced AES; always available.
    Portable,
    /// AES instructions where the CPU has them, detected at run time; only with the
    /// `accel` feature.
    Accelerated,
}

impl Backend {
    /// The backend [`Prg::new`] selects in this build.
    pub const DEFAULT: Self = if cfg!(feature = "accel") {
        Self::Accelerated
    } else {
        Self::Portable
    };
}

/// The key schedule of one seed. **Secret**; every variant erases itself on drop.
enum Cipher {
    Portable128(aes::soft::Aes128),
    Portable192(aes::soft::Aes192),
    Portable256(aes::soft::Aes256),
    #[cfg(feature = "accel")]
    Detected128(aes::Aes128Enc),
    #[cfg(feature = "accel")]
    Detected192(aes::Aes192Enc),
    #[cfg(feature = "accel")]
    Hardware256(accel::Aes256),
}

impl Cipher {
    /// The portable cipher of `seed`, or `None` for another seed length.
    fn portable(seed: &[u8]) -> Option<Self> {
        match seed.len() {
            16 => aes::soft::Aes128::new_from_slice(seed)
                .ok()
                .map(Self::Portable128),
            24 => aes::soft::Aes192::new_from_slice(seed)
                .ok()
                .map(Self::Portable192),
            32 => aes::soft::Aes256::new_from_slice(seed)
                .ok()
                .map(Self::Portable256),
            _ => None,
        }
    }

    /// The fastest cipher this CPU has for `seed`, or `None` for another seed
    /// length.
    #[cfg(feature = "accel")]
    fn detected(seed: &[u8]) -> Option<Self> {
        match seed.len() {
            16 => aes::Aes128Enc::new_from_slice(seed)
                .ok()
                .map(Self::Detected128),
            24 => aes::Aes192Enc::new_from_slice(seed)
                .ok()
                .map(Self::Detected192),
            _ => hardware_256(seed)
                .map(Self::Hardware256)
                .or_else(|| Self::portable(seed)),
        }
    }

    /// Encrypt `block`, `block + 1`, ... into `out`, adding the count to the
    /// little-endian word at bytes `[0, 4)` modulo `2^32`. The last block is
    /// truncated.
    fn fill(&self, block: &[u8; BLOCK_BYTES], out: &mut [u8]) {
        match self {
            Self::Portable128(cipher) => counter_mode(cipher, block, out),
            Self::Portable192(cipher) => counter_mode(cipher, block, out),
            Self::Portable256(cipher) => counter_mode(cipher, block, out),
            #[cfg(feature = "accel")]
            Self::Detected128(cipher) => counter_mode(cipher, block, out),
            #[cfg(feature = "accel")]
            Self::Detected192(cipher) => counter_mode(cipher, block, out),
            #[cfg(feature = "accel")]
            Self::Hardware256(cipher) => cipher.fill(block, out),
        }
    }
}

/// The AES-256 instruction schedule of a 32-byte `seed`, where the build and the
/// CPU have one.
fn hardware_256(seed: &[u8]) -> Option<accel::Aes256> {
    let seed: &[u8; 32] = seed.try_into().ok()?;
    accel::Aes256::new(seed)
}

/// [`Cipher::fill`] for a block cipher of the `aes` crate.
fn counter_mode(
    cipher: &impl BlockCipherEncrypt<BlockSize = aes::cipher::consts::U16>,
    block: &[u8; BLOCK_BYTES],
    out: &mut [u8],
) {
    let [w0, w1, w2, w3, rest @ ..] = *block;
    let low = u32::from_le_bytes([w0, w1, w2, w3]);
    let mut counter = 0u32;
    let mut encrypt = |blocks: &mut [Block]| {
        for block in &mut *blocks {
            block[..4].copy_from_slice(&low.wrapping_add(counter).to_le_bytes());
            block[4..].copy_from_slice(&rest);
            // At most 2^32 blocks are produced, so the wrap never repeats a block.
            counter = counter.wrapping_add(1);
        }
        cipher.encrypt_blocks(blocks);
    };
    // A full batch can be encrypted directly into the caller's buffer.
    // Keep the same provider calls and counter order even across a wrap.
    let (batches, tail) = out.as_chunks_mut::<{ BATCH_BLOCKS * BLOCK_BYTES }>();
    for batch in batches {
        let (blocks, _) = Block::slice_as_chunks_mut(batch);
        encrypt(blocks);
    }
    if !tail.is_empty() {
        let mut blocks = [Block::default(); BATCH_BLOCKS];
        encrypt(&mut blocks[..tail.len().div_ceil(BLOCK_BYTES)]);
        let bytes = Block::slice_as_flattened_mut(&mut blocks);
        tail.copy_from_slice(&bytes[..tail.len()]);
        bytes.zeroize();
    }
}

/// The first counter block of `PRG(., iv, tweak; .)`.
fn first_block(iv: &[u8; IV_BYTES], tweak: u32) -> [u8; BLOCK_BYTES] {
    let [head @ .., i12, i13, i14, i15] = *iv;
    let mut block = [0u8; BLOCK_BYTES];
    let (low, high) = block.split_at_mut(head.len());
    low.copy_from_slice(&head);
    high.copy_from_slice(
        &u32::from_le_bytes([i12, i13, i14, i15])
            .wrapping_add(tweak)
            .to_le_bytes(),
    );
    block
}

/// [`PrgError::OutputTooLong`] if `bytes` is more than `2^32` blocks.
fn check_output(bytes: usize) -> Result<(), PrgError> {
    if u64::try_from(bytes).is_ok_and(|bytes| bytes <= MAX_OUTPUT_BYTES) {
        Ok(())
    } else {
        Err(PrgError::OutputTooLong { bytes })
    }
}

/// [`PrgError::InvalidOutputLength`] unless `bits` output bits fill `actual` bytes.
fn check_bits(bits: usize, actual: usize) -> Result<(), PrgError> {
    let expected = bits.div_ceil(8);
    if actual == expected {
        Ok(())
    } else {
        Err(PrgError::InvalidOutputLength {
            bits,
            expected,
            actual,
        })
    }
}

/// Clear the bits of the last byte at or above `bits mod 8`.
fn clear_spare_bits(bits: usize, out: &mut [u8]) {
    if let Some(last) = out.last_mut() {
        *last &= 0xff >> ((8 - bits % 8) % 8);
    }
}

/// The FAEST pseudorandom generator keyed by one seed.
pub struct Prg {
    cipher: Cipher,
    level: SecurityLevel,
    backend: Backend,
}

impl fmt::Debug for Prg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prg")
            .field("level", &self.level)
            .field("backend", &self.backend)
            .finish_non_exhaustive()
    }
}

fn level_of(seed: &[u8]) -> Result<SecurityLevel, PrgError> {
    SecurityLevel::from_bytes(seed.len()).ok_or(PrgError::InvalidSeedLength { actual: seed.len() })
}

fn invalid_seed(seed: &[u8]) -> PrgError {
    PrgError::InvalidSeedLength { actual: seed.len() }
}

impl Prg {
    /// Key the generator with `seed`, whose length selects AES-128, AES-192 or
    /// AES-256, on the default backend of this build ([`Backend::DEFAULT`]).
    ///
    /// # Errors
    /// Returns [`PrgError::InvalidSeedLength`] unless `seed` is 16, 24 or 32 bytes.
    pub fn new(seed: &[u8]) -> Result<Self, PrgError> {
        #[cfg(feature = "accel")]
        {
            let level = level_of(seed)?;
            let cipher = Cipher::detected(seed).ok_or_else(|| invalid_seed(seed))?;
            Ok(Self {
                cipher,
                level,
                backend: Backend::Accelerated,
            })
        }
        #[cfg(not(feature = "accel"))]
        {
            Self::new_portable(seed)
        }
    }

    /// Key the generator with `seed` on the portable constant-time AES, whatever
    /// features are enabled.
    ///
    /// # Errors
    /// Returns [`PrgError::InvalidSeedLength`] unless `seed` is 16, 24 or 32 bytes.
    pub fn new_portable(seed: &[u8]) -> Result<Self, PrgError> {
        let level = level_of(seed)?;
        let cipher = Cipher::portable(seed).ok_or_else(|| invalid_seed(seed))?;
        Ok(Self {
            cipher,
            level,
            backend: Backend::Portable,
        })
    }

    /// The security level selected by the seed length.
    pub fn level(&self) -> SecurityLevel {
        self.level
    }

    /// The AES implementation in use.
    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// Fill `out` with the first `8 * out.len()` output bits of
    /// `PRG(sd, iv, tweak; .)`.
    ///
    /// # Errors
    /// Returns [`PrgError::OutputTooLong`] if `out` is longer than `2^32` blocks.
    pub fn fill(&self, iv: &[u8; IV_BYTES], tweak: u32, out: &mut [u8]) -> Result<(), PrgError> {
        check_output(out.len())?;
        self.cipher.fill(&first_block(iv, tweak), out);
        Ok(())
    }

    /// Write `PRG(sd, iv, tweak; bits)` to `out`: `ceil(bits / 8)` bytes, with the
    /// bits of the last byte at or above `bits mod 8` cleared when `bits` is not a
    /// multiple of 8.
    ///
    /// # Errors
    /// Returns [`PrgError::InvalidOutputLength`] unless `out` is exactly
    /// `ceil(bits / 8)` bytes long and [`PrgError::OutputTooLong`] if that exceeds
    /// `2^32` blocks.
    pub fn fill_bits(
        &self,
        iv: &[u8; IV_BYTES],
        tweak: u32,
        bits: usize,
        out: &mut [u8],
    ) -> Result<(), PrgError> {
        check_bits(bits, out.len())?;
        self.fill(iv, tweak, out)?;
        clear_spare_bits(bits, out);
        Ok(())
    }
}

/// One-shot `PRG(seed, iv, tweak; bits)` on the default backend. The key schedule
/// is erased before the call returns.
///
/// # Errors
/// As [`Prg::new`] and [`Prg::fill_bits`], in that order.
pub fn prg(
    seed: &[u8],
    iv: &[u8; IV_BYTES],
    tweak: u32,
    bits: usize,
    out: &mut [u8],
) -> Result<(), PrgError> {
    // The schedule is used where it is built: no generator is moved.
    let Some(cipher) = hardware_256(seed) else {
        return Prg::new(seed)?.fill_bits(iv, tweak, bits, out);
    };
    check_bits(bits, out.len())?;
    check_output(out.len())?;
    cipher.fill(&first_block(iv, tweak), out);
    clear_spare_bits(bits, out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IV: [u8; 16] = [
        0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe,
        0xff,
    ];

    fn seed(level: SecurityLevel) -> Vec<u8> {
        (0u8..32).take(level.bytes()).collect()
    }

    fn output(prg: &Prg, iv: &[u8; 16], tweak: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        prg.fill(iv, tweak, &mut out).expect("short output");
        out
    }

    #[test]
    fn level_of_maps_seed_lengths() {
        assert_eq!(level_of(&[0; 16]), Ok(SecurityLevel::L128));
        assert_eq!(level_of(&[0; 24]), Ok(SecurityLevel::L192));
        assert_eq!(level_of(&[0; 32]), Ok(SecurityLevel::L256));
        assert_eq!(
            level_of(&[0; 17]),
            Err(PrgError::InvalidSeedLength { actual: 17 })
        );
        assert_eq!(
            invalid_seed(&[0; 3]),
            PrgError::InvalidSeedLength { actual: 3 }
        );
    }

    #[test]
    fn construction_rejects_bad_seed_lengths() {
        for len in [0, 15, 17, 31, 33, 64] {
            let seed = vec![0u8; len];
            assert_eq!(
                Prg::new(&seed).map(|_| ()),
                Err(PrgError::InvalidSeedLength { actual: len })
            );
            assert_eq!(
                Prg::new_portable(&seed).map(|_| ()),
                Err(PrgError::InvalidSeedLength { actual: len })
            );
        }
    }

    #[test]
    fn construction_reports_level_and_backend() {
        for level in SecurityLevel::ALL {
            let default = Prg::new(&seed(level)).expect("valid seed");
            assert_eq!(default.level(), level);
            assert_eq!(default.backend(), Backend::DEFAULT);
            let portable = Prg::new_portable(&seed(level)).expect("valid seed");
            assert_eq!(portable.level(), level);
            assert_eq!(portable.backend(), Backend::Portable);
            assert!(format!("{default:?}").starts_with("Prg { level: "));
        }
        assert_eq!(
            Backend::DEFAULT == Backend::Accelerated,
            cfg!(feature = "accel")
        );
    }

    /// FIPS 197 Appendix C: with a zero counter word and zero tweak the first block
    /// is the plain AES encryption of the IV.
    #[test]
    fn first_block_is_the_aes_encryption_of_the_iv() {
        let plaintext: [u8; 16] = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let expected: [(SecurityLevel, [u8; 16]); 3] = [
            (
                SecurityLevel::L128,
                [
                    0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70,
                    0xb4, 0xc5, 0x5a,
                ],
            ),
            (
                SecurityLevel::L192,
                [
                    0xdd, 0xa9, 0x7c, 0xa4, 0x86, 0x4c, 0xdf, 0xe0, 0x6e, 0xaf, 0x70, 0xa0, 0xec,
                    0x0d, 0x71, 0x91,
                ],
            ),
            (
                SecurityLevel::L256,
                [
                    0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b,
                    0x49, 0x60, 0x89,
                ],
            ),
        ];
        for (level, ciphertext) in expected {
            for prg in [
                Prg::new(&seed(level)).expect("valid seed"),
                Prg::new_portable(&seed(level)).expect("valid seed"),
            ] {
                assert_eq!(output(&prg, &plaintext, 0, 16), ciphertext, "{level:?}");
            }
        }
    }

    #[test]
    fn counter_and_tweak_are_added_to_separate_words_modulo_2_to_32() {
        for level in SecurityLevel::ALL {
            let prg = Prg::new(&seed(level)).expect("valid seed");
            let stream = output(&prg, &IV, 0, 64);
            // Block i is the first block of the IV whose word 0 is advanced by i,
            // wrapping inside the word: f3f2f1f0 + 1, then + 2, ...
            for (i, block) in stream.chunks(16).enumerate() {
                let mut iv = IV;
                let word = u32::from_le_bytes([iv[0], iv[1], iv[2], iv[3]])
                    .wrapping_add(u32::try_from(i).expect("small"));
                iv[..4].copy_from_slice(&word.to_le_bytes());
                assert_eq!(output(&prg, &iv, 0, 16), block);
            }
            // Word 0 wraps without carrying into word 1.
            let mut wrapping = IV;
            wrapping[..4].copy_from_slice(&[0xff; 4]);
            let mut wrapped = IV;
            wrapped[..4].copy_from_slice(&[0x00; 4]);
            assert_eq!(
                output(&prg, &wrapping, 0, 32)[16..],
                output(&prg, &wrapped, 0, 16)[..]
            );
            // The tweak is added to word 3, wrapping inside the word.
            let tweak = 0x0102_0304;
            let mut tweaked = IV;
            let word = u32::from_le_bytes([IV[12], IV[13], IV[14], IV[15]]).wrapping_add(tweak);
            tweaked[12..].copy_from_slice(&word.to_le_bytes());
            assert_eq!(output(&prg, &IV, tweak, 48), output(&prg, &tweaked, 0, 48));
            assert_ne!(output(&prg, &IV, tweak, 16), output(&prg, &IV, 0, 16));
        }
    }

    #[test]
    fn in_place_batches_and_every_short_tail_match_individual_portable_blocks() {
        const BATCH: usize = BATCH_BLOCKS * BLOCK_BYTES;
        for level in SecurityLevel::ALL {
            let key = seed(level);
            let portable = Prg::new_portable(&key).expect("valid seed");
            let mut iv = IV;
            let start = u32::MAX - 9;
            iv[..4].copy_from_slice(&start.to_le_bytes());
            let mut expected = Vec::new();
            for index in 0..24 {
                let mut block_iv = iv;
                block_iv[..4].copy_from_slice(&start.wrapping_add(index).to_le_bytes());
                expected.extend(output(&portable, &block_iv, u32::MAX, BLOCK_BYTES));
            }
            for generator in [Prg::new(&key).expect("valid seed"), portable] {
                for len in 0..=3 * BATCH {
                    // The borrowed output may start at any byte alignment.
                    let mut buffer = [0xa5; 3 * BATCH + 2];
                    generator
                        .fill(&iv, u32::MAX, &mut buffer[1..=len])
                        .expect("short");
                    assert_eq!(&buffer[1..=len], &expected[..len]);
                    assert_eq!(buffer[0], 0xa5);
                    assert!(buffer[1 + len..].iter().all(|&byte| byte == 0xa5));
                }
            }
        }
    }

    #[test]
    fn output_is_prefix_consistent_across_lengths() {
        for level in SecurityLevel::ALL {
            let prg = Prg::new(&seed(level)).expect("valid seed");
            let long = output(&prg, &IV, 7, 16 * 19 + 5);
            for len in [0, 1, 15, 16, 17, 127, 128, 129, 200, long.len()] {
                assert_eq!(output(&prg, &IV, 7, len), long[..len], "{level:?} {len}");
            }
        }
    }

    #[test]
    fn bit_lengths_truncate_the_last_byte_to_its_low_bits() {
        let prg = Prg::new(&seed(SecurityLevel::L128)).expect("valid seed");
        let full = output(&prg, &IV, 3, 134);
        for bits in [1usize, 7, 8, 9, 127, 128, 129, 750, 1070] {
            let mut out = vec![0xffu8; bits.div_ceil(8)];
            prg.fill_bits(&IV, 3, bits, &mut out).expect("exact buffer");
            let (last, head) = out.split_last().expect("non-empty");
            assert_eq!(head, &full[..head.len()]);
            let mask = 0xffu8 >> ((8 - bits % 8) % 8);
            assert_eq!(*last, full[head.len()] & mask, "{bits}");
        }
        let mut empty = [];
        assert_eq!(prg.fill_bits(&IV, 3, 0, &mut empty), Ok(()));
    }

    #[test]
    fn wrong_output_buffers_are_rejected() {
        let keyed = Prg::new(&seed(SecurityLevel::L192)).expect("valid seed");
        let mut out = [0u8; 4];
        assert_eq!(
            keyed.fill_bits(&IV, 0, 33, &mut out),
            Err(PrgError::InvalidOutputLength {
                bits: 33,
                expected: 5,
                actual: 4
            })
        );
        assert_eq!(
            keyed.fill_bits(&IV, 0, 24, &mut out),
            Err(PrgError::InvalidOutputLength {
                bits: 24,
                expected: 3,
                actual: 4
            })
        );
        assert_eq!(
            prg(&[0; 5], &IV, 0, 32, &mut out),
            Err(PrgError::InvalidSeedLength { actual: 5 })
        );
    }

    #[test]
    fn one_shot_matches_the_keyed_generator() {
        for level in SecurityLevel::ALL {
            let keyed = Prg::new(&seed(level)).expect("valid seed");
            let mut expected = [0u8; 94];
            keyed
                .fill_bits(&IV, 99, 750, &mut expected)
                .expect("exact buffer");
            let mut out = [0u8; 94];
            prg(&seed(level), &IV, 99, 750, &mut out).expect("valid call");
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn default_and_portable_backends_agree() {
        for level in SecurityLevel::ALL {
            let default = Prg::new(&seed(level)).expect("valid seed");
            let portable = Prg::new_portable(&seed(level)).expect("valid seed");
            for (tweak, len) in [
                (0u32, 1usize),
                (1, 16),
                (u32::MAX, 129),
                (0x8000_0000, 1000),
            ] {
                assert_eq!(
                    output(&default, &IV, tweak, len),
                    output(&portable, &IV, tweak, len),
                    "{level:?} {tweak} {len}"
                );
            }
        }
    }

    #[test]
    fn first_blocks_add_the_tweak_to_word_3_only() {
        assert_eq!(first_block(&IV, 0), IV);
        let mut iv = [0xffu8; 16];
        iv[..12].copy_from_slice(&IV[..12]);
        let mut expected = iv;
        expected[12..].copy_from_slice(&[4, 0, 0, 0]);
        assert_eq!(first_block(&iv, 5), expected);
    }

    #[test]
    fn output_checks_name_the_violated_bound() {
        assert_eq!(check_bits(0, 0), Ok(()));
        assert_eq!(check_bits(9, 2), Ok(()));
        assert_eq!(
            check_bits(9, 1),
            Err(PrgError::InvalidOutputLength {
                bits: 9,
                expected: 2,
                actual: 1
            })
        );
        let most = usize::try_from(MAX_OUTPUT_BYTES).expect("64-bit target");
        assert_eq!(check_output(most), Ok(()));
        assert_eq!(
            check_output(most + 1),
            Err(PrgError::OutputTooLong { bytes: most + 1 })
        );
        let mut out = [0xff; 3];
        clear_spare_bits(19, &mut out);
        assert_eq!(out, [0xff, 0xff, 0x07]);
        clear_spare_bits(24, &mut out);
        assert_eq!(out, [0xff, 0xff, 0x07]);
        clear_spare_bits(0, &mut []);
    }

    /// A 256-bit seed runs on the CPU's AES instructions where the build has them;
    /// every other seed length has no such schedule.
    #[test]
    fn hardware_schedules_exist_for_256_bit_seeds_only() {
        for level in [SecurityLevel::L128, SecurityLevel::L192] {
            assert!(hardware_256(&seed(level)).is_none());
        }
        assert!(hardware_256(&[0; 33]).is_none());
        let key = seed(SecurityLevel::L256);
        let portable = Prg::new_portable(&key).expect("valid seed");
        if let Some(cipher) = hardware_256(&key) {
            assert_eq!(Backend::DEFAULT, Backend::Accelerated);
            for len in [0, 1, 16, 64, 144, 6_698] {
                let mut out = vec![0u8; len];
                cipher.fill(&first_block(&IV, 9), &mut out);
                assert_eq!(out, output(&portable, &IV, 9, len), "{len}");
            }
        }
        assert!(Cipher::portable(&[0; 20]).is_none());
        #[cfg(feature = "accel")]
        assert!(Cipher::detected(&[0; 20]).is_none());
    }

    /// The generator is held by value: the fold and the trees key 19,133 of them in
    /// one vote verification and none reaches the allocator.
    #[test]
    fn a_generator_holds_its_schedule_inline() {
        assert!(size_of::<Prg>() >= size_of::<aes::soft::Aes256>());
        assert!(size_of::<Prg>() <= size_of::<aes::soft::Aes256>() + 64);
    }
}
