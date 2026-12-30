//! Deterministic content-defined chunking utilities for the SoraFS stack.
//!
//! The implementation follows the profile described in the SoraFS Architecture RFC (SF-1): a
//! FastCDC-inspired rolling hash with a 256 KiB target chunk size, 64 KiB minimum, 512 KiB maximum,
//! and a 16-bit break mask. The chunker emits consistent splits across platforms by avoiding
//! architecture-specific optimisations and by deriving the gear table from a fixed SHA3-256 seed.
//! Empty inputs still emit a single zero-length chunk so that manifests preserve deterministic
//! ordering for empty files.
//!
//! # Examples
//!
//! ```rust
//! use sorafs_chunker::{ChunkProfile, chunk_bytes};
//!
//! let data = vec![42u8; 600 * 1024];
//! let chunks = chunk_bytes(&data);
//! assert_eq!(chunks.iter().map(|c| c.length).sum::<usize>(), data.len());
//! assert!(
//!     chunks
//!         .iter()
//!         .all(|c| c.length >= ChunkProfile::DEFAULT.min_size)
//! );
//! ```
pub mod por;

use sha3::{Digest, Sha3_256};
use std::{error::Error, fmt, sync::OnceLock};
/// Rolling hash mask controlling the probability of a boundary for the default profile.
const BREAK_MASK: u64 = 0x0000_FFFF;
/// Rolling hash mask used by the high-density profile (smaller target chunks).
const BREAK_MASK_SF2: u64 = 0x0000_7FFF;
/// Seed tag used when expanding the SHA3-256-based gear table.
const GEAR_TABLE_SEED: &[u8] = b"sorafs-v1-gear";
/// Default chunking profile matching the SF-1 spec.
pub const DEFAULT_PROFILE: ChunkProfile = ChunkProfile {
    min_size: 64 * 1024,
    target_size: 256 * 1024,
    max_size: 512 * 1024,
    break_mask: BREAK_MASK,
};
/// Higher-density profile used by SF-2 (smaller target size, tighter mask).
pub const HIGH_DENSITY_PROFILE: ChunkProfile = ChunkProfile {
    min_size: 32 * 1024,
    target_size: 128 * 1024,
    max_size: 384 * 1024,
    break_mask: BREAK_MASK_SF2,
};
/// Content-defined chunk produced by the chunker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    /// Absolute offset of the chunk relative to the start of the input.
    pub offset: usize,
    /// Length of the chunk in bytes.
    pub length: usize,
}
impl Chunk {
    /// Returns the end offset (`offset + length`) when it fits in `usize`.
    #[must_use]
    pub fn checked_end(&self) -> Option<usize> {
        self.offset.checked_add(self.length)
    }
    /// Returns the end offset (`offset + length`) of the chunk.
    #[must_use]
    pub fn end(&self) -> usize {
        self.checked_end().expect("chunk end overflows usize")
    }
}
/// Chunk metadata enriched with a BLAKE3 digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkDigest {
    /// Absolute offset of the chunk relative to the start of the input.
    pub offset: usize,
    /// Length of the chunk in bytes.
    pub length: usize,
    /// 32-byte BLAKE3 digest of the chunk contents.
    pub digest: [u8; 32],
}
/// Compute the canonical SHA3-256 commitment for an ordered chunk plan.
///
/// Each entry contributes its little-endian 64-bit offset, little-endian 64-bit length, and 32-byte
/// BLAKE3 content digest, in that order. Including the content digest ensures that changing bytes
/// without changing chunk boundaries also changes the plan commitment.
#[must_use]
pub fn compute_chunk_plan_digest_sha3(
    chunks: impl IntoIterator<Item = (u64, u64, [u8; 32])>,
) -> [u8; 32] {
    let mut hasher = Sha3_256::new();
    for (offset, length, digest) in chunks {
        hasher.update(offset.to_le_bytes());
        hasher.update(length.to_le_bytes());
        hasher.update(digest);
    }
    hasher.finalize().into()
}
/// Chunking configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkProfile {
    /// Minimum chunk size (bytes). Chunks smaller than this only appear at EOF.
    pub min_size: usize,
    /// Target chunk size (bytes). Breaks cluster around this value.
    pub target_size: usize,
    /// Maximum chunk size (bytes). Chunks never exceed this length.
    pub max_size: usize,
    /// Mask applied to the rolling hash; a zero result triggers a boundary.
    pub break_mask: u64,
}
/// Errors returned when chunking cannot proceed deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkerError {
    /// The minimum chunk size was zero.
    MinSizeZero,
    /// The target chunk size was smaller than the minimum chunk size.
    TargetBeforeMin {
        /// Configured minimum chunk size.
        min_size: usize,
        /// Configured target chunk size.
        target_size: usize,
    },
    /// The maximum chunk size was smaller than the target chunk size.
    MaxBeforeTarget {
        /// Configured target chunk size.
        target_size: usize,
        /// Configured maximum chunk size.
        max_size: usize,
    },
    /// The rolling-hash break mask was zero.
    BreakMaskZero,
    /// A chunk's offset plus length could not be represented as `usize`.
    ChunkRangeOverflow {
        /// Chunk start offset.
        offset: usize,
        /// Chunk length in bytes.
        length: usize,
    },
}
impl fmt::Display for ChunkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MinSizeZero => f.write_str("min_size must be greater than zero"),
            Self::TargetBeforeMin {
                min_size,
                target_size,
            } => write!(
                f,
                "target_size {target_size} is smaller than min_size {min_size}"
            ),
            Self::MaxBeforeTarget {
                target_size,
                max_size,
            } => write!(
                f,
                "max_size {max_size} is smaller than target_size {target_size}"
            ),
            Self::BreakMaskZero => f.write_str("break_mask must be non-zero"),
            Self::ChunkRangeOverflow { offset, length } => write!(
                f,
                "chunk range overflows usize: offset {offset}, length {length}"
            ),
        }
    }
}
impl Error for ChunkerError {}
impl ChunkProfile {
    /// Default profile used by SoraFS.
    pub const DEFAULT: Self = DEFAULT_PROFILE;
    /// Higher-density SF-2 profile (smaller chunk sizes for latency-sensitive workloads).
    pub const SF2: Self = HIGH_DENSITY_PROFILE;
    /// Validates that the profile respects ordering and mask requirements.
    pub fn validate(self) -> Result<(), ChunkerError> {
        if self.min_size == 0 {
            return Err(ChunkerError::MinSizeZero);
        }
        if self.min_size > self.target_size {
            return Err(ChunkerError::TargetBeforeMin {
                min_size: self.min_size,
                target_size: self.target_size,
            });
        }
        if self.target_size > self.max_size {
            return Err(ChunkerError::MaxBeforeTarget {
                target_size: self.target_size,
                max_size: self.max_size,
            });
        }
        if self.break_mask == 0 {
            return Err(ChunkerError::BreakMaskZero);
        }
        Ok(())
    }
}
/// Chunks the provided bytes with the default SoraFS profile.
#[must_use]
pub fn chunk_bytes(input: &[u8]) -> Vec<Chunk> {
    chunk_bytes_with_profile(ChunkProfile::DEFAULT, input)
}
/// Chunks the provided bytes using a custom profile.
#[must_use]
pub fn chunk_bytes_with_profile(profile: ChunkProfile, input: &[u8]) -> Vec<Chunk> {
    try_chunk_bytes_with_profile(profile, input).expect("invalid SoraFS chunk profile")
}
/// Chunks the provided bytes using a custom profile, returning validation
/// errors instead of panicking on invalid profile parameters.
pub fn try_chunk_bytes_with_profile(
    profile: ChunkProfile,
    input: &[u8],
) -> Result<Vec<Chunk>, ChunkerError> {
    profile.validate()?;
    if input.is_empty() {
        return Ok(vec![Chunk {
            offset: 0,
            length: 0,
        }]);
    }
    let table = gear_table();
    let mut offset = 0usize;
    let len = input.len();
    let mut chunks = Vec::new();
    while offset < len {
        let max_end = checked_window_end(offset, profile.max_size, len);
        let mut idx = offset;
        let mut hash = 0u64;
        let must_end = checked_window_end(offset, profile.min_size, len);
        while idx < must_end {
            hash = roll(hash, input[idx], table);
            idx += 1;
        }
        let mut chunk_end = idx;
        if idx < max_end {
            while idx < max_end {
                hash = roll(hash, input[idx], table);
                idx += 1;
                if (hash & profile.break_mask) == 0 {
                    chunk_end = idx;
                    break;
                }
            }
            if idx == max_end {
                chunk_end = idx;
            }
        } else {
            chunk_end = idx;
        }
        if chunk_end <= offset {
            // Safety net: never emit zero-length chunks.
            chunk_end = checked_window_end(offset, profile.max_size, len);
        }
        chunks.push(Chunk {
            offset,
            length: chunk_end - offset,
        });
        offset = chunk_end;
    }
    Ok(chunks)
}
/// Chunks the input and returns chunk metadata with BLAKE3 digests.
#[must_use]
pub fn chunk_bytes_with_digests(input: &[u8]) -> Vec<ChunkDigest> {
    chunk_bytes_with_digests_profile(ChunkProfile::DEFAULT, input)
}
/// Chunks the input with a custom profile and computes BLAKE3 digests per chunk.
#[must_use]
pub fn chunk_bytes_with_digests_profile(profile: ChunkProfile, input: &[u8]) -> Vec<ChunkDigest> {
    try_chunk_bytes_with_digests_profile(profile, input).expect("invalid SoraFS chunk profile")
}
/// Chunks the input with a custom profile and computes BLAKE3 digests per chunk, returning
/// validation errors instead of panicking on invalid profile parameters.
pub fn try_chunk_bytes_with_digests_profile(
    profile: ChunkProfile,
    input: &[u8],
) -> Result<Vec<ChunkDigest>, ChunkerError> {
    let chunks = try_chunk_bytes_with_profile(profile, input)?;
    chunks
        .iter()
        .map(|chunk| {
            let start = chunk.offset;
            let end = chunk
                .checked_end()
                .ok_or(ChunkerError::ChunkRangeOverflow {
                    offset: chunk.offset,
                    length: chunk.length,
                })?
                .min(input.len());
            let digest = blake3::hash(&input[start..end]).into();
            Ok(ChunkDigest {
                offset: chunk.offset,
                length: chunk.length,
                digest,
            })
        })
        .collect()
}
fn checked_window_end(offset: usize, window: usize, len: usize) -> usize {
    offset.checked_add(window).map_or(len, |end| end.min(len))
}
#[inline]
fn roll(mut hash: u64, byte: u8, table: &[u64; 256]) -> u64 {
    hash = hash.rotate_left(1);
    hash.wrapping_add(table[byte as usize])
}
fn gear_table() -> &'static [u64; 256] {
    static TABLE: OnceLock<[u64; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u64; 256];
        for (idx, slot) in table.iter_mut().enumerate() {
            let mut hasher = Sha3_256::new();
            hasher.update(GEAR_TABLE_SEED);
            hasher.update((idx as u32).to_le_bytes());
            let digest = hasher.finalize();
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&digest[..8]);
            *slot = u64::from_le_bytes(buf);
        }
        table
    })
}
/// Incremental chunker that streams input and emits deterministic chunk boundaries as data is fed.
#[derive(Debug, Clone, Copy)]
pub struct Chunker {
    profile: ChunkProfile,
    table: &'static [u64; 256],
    current_len: usize,
    current_hash: u64,
    chunk_start: usize,
}
impl Default for Chunker {
    fn default() -> Self {
        Self::new()
    }
}
impl Chunker {
    /// Creates a new chunker configured with the default SoraFS profile.
    #[must_use]
    pub fn new() -> Self {
        Self::with_profile(ChunkProfile::DEFAULT)
    }
    /// Creates a chunker configured with a custom profile.
    #[must_use]
    pub fn with_profile(profile: ChunkProfile) -> Self {
        Self::try_with_profile(profile).expect("invalid SoraFS chunk profile")
    }
    /// Creates a chunker configured with a custom profile, returning validation
    /// errors instead of panicking on invalid profile parameters.
    pub fn try_with_profile(profile: ChunkProfile) -> Result<Self, ChunkerError> {
        profile.validate()?;
        Ok(Self {
            profile,
            table: gear_table(),
            current_len: 0,
            current_hash: 0,
            chunk_start: 0,
        })
    }
    /// Feeds data into the chunker, invoking `emit` for each completed chunk.
    #[inline]
    pub fn feed(&mut self, data: &[u8], mut emit: impl FnMut(Chunk)) {
        // With short reads a scalar scan costs less than setting up prefix and mask windows.
        if data.len() <= 32 && self.profile.min_size != self.profile.max_size {
            for &byte in data {
                self.current_len += 1;
                self.current_hash = roll(self.current_hash, byte, self.table);
                if self.current_len == self.profile.max_size
                    || (self.current_len > self.profile.min_size
                        && self.current_hash & self.profile.break_mask == 0)
                {
                    emit(self.take_chunk());
                }
            }
            return;
        }
        self.feed_windows(data, emit);
    }

    fn feed_windows(&mut self, mut data: &[u8], mut emit: impl FnMut(Chunk)) {
        while !data.is_empty() {
            let window = &data[..data.len().min(self.profile.max_size - self.current_len)];
            let mut hash = self.current_hash;
            let mask_cut = if self.profile.min_size == self.profile.max_size {
                // Every boundary is fixed by length. The rolling hash cannot affect a cut.
                None
            } else {
                let remaining_prefix = self.profile.min_size.saturating_sub(self.current_len);
                let (prefix, candidates) = window.split_at(remaining_prefix.min(window.len()));
                for &byte in prefix {
                    hash = roll(hash, byte, self.table);
                }
                // The first eligible byte is the one immediately after the minimum.
                candidates
                    .iter()
                    .position(|&byte| {
                        hash = roll(hash, byte, self.table);
                        hash & self.profile.break_mask == 0
                    })
                    .map(|index| prefix.len() + index + 1)
            };
            let consumed = mask_cut.unwrap_or(window.len());
            self.current_len += consumed;
            data = &data[consumed..];
            if mask_cut.is_some() || self.current_len == self.profile.max_size {
                emit(self.take_chunk());
            } else {
                self.current_hash = hash;
            }
        }
    }
    /// Flushes any remaining buffered data as the final chunk.
    pub fn finish(&mut self, mut emit: impl FnMut(Chunk)) {
        if self.current_len > 0 || self.chunk_start == 0 {
            emit(self.take_chunk());
        }
    }

    fn take_chunk(&mut self) -> Chunk {
        let chunk = Chunk {
            offset: self.chunk_start,
            length: self.current_len,
        };
        self.chunk_start += self.current_len;
        self.current_len = 0;
        self.current_hash = 0;
        chunk
    }
}
/// Canonical fixtures for the SoraFS chunker.
pub mod fixtures {
    use super::{
        ChunkDigest, ChunkProfile, chunk_bytes_with_digests_profile, compute_chunk_plan_digest_sha3,
    };
    /// Parameters for the deterministic pseudo-random generator.
    #[derive(Debug, Clone, Copy)]
    pub struct PrngSpec {
        /// Multiplicative factor applied on each step.
        pub multiplier: u64,
        /// Additive offset applied on each step.
        pub increment: u64,
    }
    /// Fixture definition describing how to derive canonical chunking vectors.
    #[derive(Debug, Clone, Copy)]
    pub struct FixtureProfile {
        /// Human-readable profile identifier.
        pub profile_id: &'static str,
        /// Hex-encoded initial state for the PRNG.
        pub input_seed_hex: &'static str,
        /// Number of bytes generated for the fixture input.
        pub input_length: usize,
        /// Deterministic PRNG parameters.
        pub prng: PrngSpec,
        /// Chunking configuration used to derive the vectors.
        pub chunk_profile: ChunkProfile,
    }
    impl FixtureProfile {
        /// Canonical SF1 profile used by SoraFS.
        pub const SF1_V1: Self = Self {
            profile_id: "sorafs.sf1@1.0.0",
            input_seed_hex: "0x0000000000DEC0DED",
            input_length: 1 << 20,
            prng: PrngSpec {
                multiplier: 2_862_933_555_777_941_757,
                increment: 3_037_000_493,
            },
            chunk_profile: ChunkProfile::DEFAULT,
        };
        /// Generates the deterministic input bytes described by the fixture.
        #[must_use]
        pub fn generate_input(self) -> Vec<u8> {
            let mut state = parse_seed(self.input_seed_hex);
            let mut out = Vec::with_capacity(self.input_length);
            for _ in 0..self.input_length {
                state = state
                    .wrapping_mul(self.prng.multiplier)
                    .wrapping_add(self.prng.increment);
                out.push((state >> 32) as u8);
            }
            out
        }
        /// Produces the canonical chunking vectors for this fixture.
        #[must_use]
        pub fn generate_vectors(self) -> FixtureVectors {
            let input = self.generate_input();
            let chunks = chunk_bytes_with_digests_profile(self.chunk_profile, &input);
            let chunk_lengths = chunks.iter().map(|chunk| chunk.length).collect();
            let chunk_offsets = chunks.iter().map(|chunk| chunk.offset).collect();
            let chunk_digests_blake3 = chunks.iter().map(|chunk| chunk.digest).collect();
            let chunk_digest_sha3_256 = sha3_digest(&chunks);
            FixtureVectors {
                profile_id: self.profile_id,
                input_seed_hex: self.input_seed_hex,
                input_length: self.input_length,
                prng: self.prng,
                chunk_profile: self.chunk_profile,
                input,
                chunk_lengths,
                chunk_offsets,
                chunk_digests_blake3,
                chunk_digest_sha3_256,
            }
        }
    }
    /// Fully materialised fixture vectors.
    #[derive(Debug, Clone)]
    pub struct FixtureVectors {
        /// Profile identifier.
        pub profile_id: &'static str,
        /// Hex-encoded initial PRNG state.
        pub input_seed_hex: &'static str,
        /// Number of bytes in the generated input.
        pub input_length: usize,
        /// Deterministic PRNG parameters.
        pub prng: PrngSpec,
        /// Chunking parameters used to derive the fixture.
        pub chunk_profile: ChunkProfile,
        /// Raw input bytes produced by the generator.
        pub input: Vec<u8>,
        /// Chunk lengths in order of appearance.
        pub chunk_lengths: Vec<usize>,
        /// Chunk offsets matching the lengths.
        pub chunk_offsets: Vec<usize>,
        /// BLAKE3 digest per chunk.
        pub chunk_digests_blake3: Vec<[u8; 32]>,
        /// SHA3-256 chunk-plan digest over each `(offset, length, BLAKE3 digest)` triple.
        pub chunk_digest_sha3_256: [u8; 32],
    }
    impl FixtureVectors {
        /// Total number of chunks present in the fixture.
        #[must_use]
        pub fn chunk_count(&self) -> usize {
            self.chunk_lengths.len()
        }
        /// Renders the SHA3-256 digest as a lowercase hexadecimal string.
        #[must_use]
        pub fn sha3_digest_hex(&self) -> String {
            to_hex(&self.chunk_digest_sha3_256)
        }
        /// Renders each chunk BLAKE3 digest as lowercase hexadecimal strings.
        #[must_use]
        pub fn blake3_digest_hexes(&self) -> Vec<String> {
            self.chunk_digests_blake3
                .iter()
                .map(|digest| to_hex(digest))
                .collect()
        }
    }
    fn parse_seed(hex: &str) -> u64 {
        let trimmed = hex.strip_prefix("0x").unwrap_or(hex);
        u64::from_str_radix(trimmed, 16).expect("fixture seed must be valid hex")
    }
    fn sha3_digest(chunks: &[ChunkDigest]) -> [u8; 32] {
        compute_chunk_plan_digest_sha3(
            chunks
                .iter()
                .map(|chunk| (chunk.offset as u64, chunk.length as u64, chunk.digest)),
        )
    }
    /// Converts bytes to a lowercase hexadecimal string.
    #[must_use]
    pub fn to_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &byte in bytes {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn random_bytes(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut state: u64 = 0xBAD5EED;
        for _ in 0..len {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            out.push((state >> 32) as u8);
        }
        out
    }
    #[test]
    fn chunk_plan_digest_commits_to_content_with_unchanged_boundaries() {
        let original = [(0_u64, 4_u64, [0x11; 32]), (4_u64, 4_u64, [0x22; 32])];
        let mut content_changed = original;
        content_changed[1].2[31] ^= 1;
        let digest = compute_chunk_plan_digest_sha3(original);
        assert_eq!(digest, compute_chunk_plan_digest_sha3(original));
        assert_ne!(digest, compute_chunk_plan_digest_sha3(content_changed));
    }
    #[test]
    fn chunk_plan_digest_commits_to_order_and_boundaries() {
        let first = (0_u64, 4_u64, [0x11; 32]);
        let second = (4_u64, 4_u64, [0x22; 32]);
        let digest = compute_chunk_plan_digest_sha3([first, second]);
        assert_ne!(digest, compute_chunk_plan_digest_sha3([second, first]));
        assert_ne!(
            digest,
            compute_chunk_plan_digest_sha3([(0, 3, first.2), (3, 5, second.2)])
        );
    }
    #[test]
    fn empty_input_produces_zero_length_chunk() {
        let chunks = chunk_bytes(&[]);
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            chunks[0],
            Chunk {
                offset: 0,
                length: 0
            }
        );
        let digests = chunk_bytes_with_digests(&[]);
        assert_eq!(digests.len(), 1);
        assert_eq!(digests[0].offset, 0);
        assert_eq!(digests[0].length, 0);
        assert_eq!(digests[0].digest, *blake3::hash(&[]).as_bytes());
    }
    #[test]
    fn small_input_single_chunk() {
        let buf = vec![0u8; 32];
        let chunks = chunk_bytes(&buf);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].length, buf.len());
    }
    #[test]
    fn deterministic_boundaries() {
        let buf = random_bytes(2 * 1024 * 1024);
        let a = chunk_bytes(&buf);
        let b = chunk_bytes(&buf);
        assert_eq!(a, b);
    }
    #[test]
    fn respects_profile_bounds() {
        let buf = random_bytes(3 * 1024 * 1024);
        let chunks = chunk_bytes(&buf);
        assert_eq!(
            chunks.iter().map(|c| c.length).sum::<usize>(),
            buf.len(),
            "chunk lengths should sum to total input length"
        );
        for (idx, chunk) in chunks.iter().enumerate() {
            let is_last = idx == chunks.len() - 1;
            if !is_last {
                assert!(
                    chunk.length >= DEFAULT_PROFILE.min_size,
                    "chunk {} below min: {}",
                    idx,
                    chunk.length
                );
            }
            assert!(
                chunk.length <= DEFAULT_PROFILE.max_size,
                "chunk {} above max: {}",
                idx,
                chunk.length
            );
        }
    }
    #[test]
    fn streaming_matches_batch() {
        let input = random_bytes(3 * 1024 * 1024 + 17);
        let expected = chunk_bytes(&input);
        let mut chunker = Chunker::new();
        let mut actual = Vec::new();
        let mut idx = 0;
        while idx < input.len() {
            let end = (idx + 37_000).min(input.len());
            chunker.feed(&input[idx..end], |chunk| actual.push(chunk));
            idx = end;
        }
        chunker.finish(|chunk| actual.push(chunk));
        assert_eq!(expected, actual);
    }
    #[test]
    fn streaming_matches_batch_when_mask_matches_at_minimum_size() {
        let profile = ChunkProfile {
            min_size: 1,
            target_size: 2,
            max_size: 3,
            break_mask: 1,
        };
        let break_byte = (u8::MIN..=u8::MAX)
            .find(|&byte| roll(0, byte, gear_table()) & profile.break_mask == 0)
            .expect("gear table must contain an entry matching a one-bit mask");
        let input = [break_byte; 2];
        let expected = chunk_bytes_with_profile(profile, &input);
        assert_eq!(
            expected,
            vec![Chunk {
                offset: 0,
                length: 2,
            }]
        );
        let mut chunker = Chunker::with_profile(profile);
        let mut actual = Vec::new();
        chunker.feed(&input, |chunk| actual.push(chunk));
        chunker.finish(|chunk| actual.push(chunk));
        assert_eq!(expected, actual);
    }
    #[test]
    fn streaming_emits_zero_length_chunk_when_no_data() {
        let mut chunker = Chunker::new();
        let mut chunks = Vec::new();
        chunker.finish(|chunk| chunks.push(chunk));
        assert_eq!(
            chunks,
            vec![Chunk {
                offset: 0,
                length: 0
            }]
        );
    }
    #[test]
    fn invalid_profiles_return_errors_without_chunking() {
        let zero_min = ChunkProfile {
            min_size: 0,
            ..ChunkProfile::DEFAULT
        };
        assert!(matches!(
            zero_min.validate(),
            Err(ChunkerError::MinSizeZero)
        ));
        assert!(matches!(
            try_chunk_bytes_with_profile(zero_min, b"payload"),
            Err(ChunkerError::MinSizeZero)
        ));
        let target_before_min = ChunkProfile {
            min_size: 4096,
            target_size: 1024,
            max_size: 8192,
            break_mask: 1,
        };
        assert!(matches!(
            try_chunk_bytes_with_digests_profile(target_before_min, b"payload"),
            Err(ChunkerError::TargetBeforeMin { .. })
        ));
        let max_before_target = ChunkProfile {
            min_size: 1024,
            target_size: 4096,
            max_size: 2048,
            break_mask: 1,
        };
        assert!(matches!(
            Chunker::try_with_profile(max_before_target),
            Err(ChunkerError::MaxBeforeTarget { .. })
        ));
        let zero_mask = ChunkProfile {
            break_mask: 0,
            ..ChunkProfile::DEFAULT
        };
        assert!(matches!(
            try_chunk_bytes_with_profile(zero_mask, b"payload"),
            Err(ChunkerError::BreakMaskZero)
        ));
    }
    #[test]
    fn checked_chunk_end_reports_overflow() {
        let chunk = Chunk {
            offset: usize::MAX,
            length: 1,
        };
        assert_eq!(chunk.checked_end(), None);
    }
    #[test]
    fn streaming_backpressure_fuzz_matches_batch() {
        let mut state: u64 = 0xC001_FEED;
        for iteration in 0..64 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let len = (state >> 8) as usize % (2 * 1024 * 1024 + 1);
            let input = random_bytes(len);
            let expected = chunk_bytes(&input);
            let mut chunker = Chunker::new();
            let mut actual = Vec::new();
            let mut idx = 0usize;
            while idx < input.len() {
                state = state
                    .wrapping_mul(2862933555777941757)
                    .wrapping_add(3_037_000_493);
                let step = ((state >> 16) as usize % 131_072).max(1);
                let end = (idx + step).min(input.len());
                chunker.feed(&input[idx..end], |chunk| actual.push(chunk));
                idx = end;
            }
            chunker.finish(|chunk| actual.push(chunk));
            assert_eq!(expected, actual, "iteration {iteration}");
        }
    }
    #[test]
    fn digest_matches_manual_hash() {
        let buf = random_bytes(512 * 1024 + 123);
        let digests = chunk_bytes_with_digests(&buf);
        for chunk in chunk_bytes(&buf).iter().zip(digests.iter()) {
            let (plain, digest) = chunk;
            assert_eq!(plain.offset, digest.offset);
            assert_eq!(plain.length, digest.length);
            let expected = blake3::hash(&buf[plain.offset..plain.end()]);
            assert_eq!(expected.as_bytes(), &digest.digest);
        }
    }

    #[test]
    fn streaming_cuts_match_batch_at_every_pair_of_feed_splits() {
        let input: Vec<u8> = (7..88).collect();
        let masked = ChunkProfile {
            min_size: 3,
            target_size: 5,
            max_size: 7,
            break_mask: 3,
        };
        let fixed = ChunkProfile {
            min_size: 4,
            target_size: 4,
            max_size: 4,
            ..masked
        };
        for (profile, initial_lengths) in [(masked, [7, 4, 5]), (fixed, [4, 4, 4])] {
            let expected = chunk_bytes_with_profile(profile, &input);
            // A forced cut, then a first-eligible mask cut, then a later mask cut.
            assert_eq!(
                initial_lengths,
                [0, 1, 2].map(|index| expected[index].length)
            );
            assert_eq!(expected.last().unwrap().length, 1);
            // The last byte is a partial chunk emitted only by finish.
            let complete = &expected[..expected.len() - 1];
            for first in 0..=input.len() {
                for second in first..=input.len() {
                    let mut chunker = Chunker::with_profile(profile);
                    let mut chunks = Vec::new();
                    for (start, end) in [(0, first), (first, second), (second, input.len())] {
                        chunker.feed(&input[start..end], |chunk| chunks.push(chunk));
                        let count = complete.partition_point(|chunk| chunk.end() <= end);
                        assert_eq!(chunks, complete[..count], "feed splits {first}, {second}");
                    }
                    chunker.finish(|chunk| chunks.push(chunk));
                    assert_eq!(chunks, expected);
                }
            }
        }
    }

    #[test]
    fn feed_after_repeated_finish_preserves_offsets_and_restarts_hash() {
        let profile = ChunkProfile {
            min_size: 3,
            target_size: 5,
            max_size: 7,
            break_mask: 3,
        };
        let mut chunker = Chunker::with_profile(profile);
        let mut chunks = Vec::new();
        for _ in 0..2 {
            chunker.feed(&[], |chunk| chunks.push(chunk));
            chunker.finish(|chunk| chunks.push(chunk));
        }
        assert_eq!(
            chunks,
            [Chunk {
                offset: 0,
                length: 0
            }; 2]
        );
        let input: Vec<u8> = (7..28).collect();
        let mut offset = 0;
        for record in [&input[..3], &input[..7], &input[7..], &input[..]] {
            chunks.clear();
            for piece in record.chunks(2) {
                chunker.feed(piece, |chunk| chunks.push(chunk));
            }
            chunker.finish(|chunk| chunks.push(chunk));
            chunker.feed(&[], |chunk| chunks.push(chunk));
            chunker.finish(|chunk| chunks.push(chunk));
            let mut expected = chunk_bytes_with_profile(profile, record);
            for chunk in &mut expected {
                chunk.offset += offset;
            }
            assert_eq!(chunks, expected);
            offset += record.len();
        }
    }
}
