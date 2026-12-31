//! Six-lane Poseidon-x7 digest over the Goldilocks field.
//!
//! This is the canonical native-STARK commitment and transcript digest for the
//! first release.  It runs six independent width-three Poseidon permutations
//! over the same canonical frame.  Each lane has independently generated round
//! constants and an independently generated initial state, so the result is
//! not six squeezes from one capacity-one sponge.

use std::{fmt, sync::OnceLock};
use zeroize::{Zeroize, Zeroizing};

use crate::poseidon::{FIELD_MODULUS, MDS, RATE, STATE_WIDTH};

#[cfg(test)]
pub(crate) const DIGEST384_REFERENCE_V1: &str = include_str!("assets/digest384_reference_v1.tsv");

/// Number of independent Goldilocks lanes in the canonical digest.
pub const GOLDILOCKS_DIGEST384_LANES_V1: usize = 6;
/// Canonical encoded size of a six-lane digest.
pub const GOLDILOCKS_DIGEST384_BYTES_V1: usize = GOLDILOCKS_DIGEST384_LANES_V1 * 8;
/// Width-three Poseidon full rounds.
const FULL_ROUNDS_HALF_V1: usize = 4;
/// Width-three Poseidon partial rounds.
const PARTIAL_ROUNDS_V1: usize = 57;
/// Total width-three Poseidon rounds.
const TOTAL_ROUNDS_V1: usize = FULL_ROUNDS_HALF_V1 * 2 + PARTIAL_ROUNDS_V1;
/// Number of Poseidon rounds in every canonical digest lane.
pub const GOLDILOCKS_DIGEST384_ROUNDS_V1: usize = TOTAL_ROUNDS_V1;
/// Maximum byte length accepted for one framed field.
const MAX_FRAMED_FIELD_BYTES_V1: usize = u32::MAX as usize;
/// Parameter-generation algorithm identifier.
pub const GOLDILOCKS_DIGEST384_PARAMETER_GENERATOR_V1: &[u8] =
    b"shake256-rejection-sampling-u64le-below-goldilocks-v1";
/// Public seed for independently generating every lane's constants and IV.
pub const GOLDILOCKS_DIGEST384_PARAMETER_SEED_V1: &[u8] =
    b"iroha:first-release:native-stark:goldilocks-digest384:2026-08-28:v1";
const PARAMETER_GENERATOR_DOMAIN_V1: &[u8] =
    b"iroha:goldilocks-digest384:poseidon-x7:parameter-generator:v1";
#[cfg(test)]
const PARAMETER_ASSET_DOMAIN_V1: &[u8] = b"iroha:goldilocks-digest384:parameter-asset:v1";
const MESSAGE_FRAME_DOMAIN_V1: &[u8] = b"iroha:goldilocks-digest384:message-frame:v1";

/// SHA3-256 of the generated IVs, round constants, and shared MDS matrix.
///
/// The digest is checked by tests against an independently reproduced
/// generator.  It is metadata identity, not a native-STARK commitment hash.
pub const GOLDILOCKS_DIGEST384_PARAMETER_SHA3_256_V1: [u8; 32] = [
    0x84, 0xc5, 0x05, 0x5b, 0x47, 0xcc, 0x72, 0x89, 0x83, 0x5e, 0x0a, 0x5f, 0x31, 0xd4, 0x56, 0x38,
    0x49, 0x24, 0x4f, 0xfd, 0xdb, 0xf5, 0x1f, 0x5d, 0x67, 0xb1, 0xdb, 0x95, 0x22, 0x2c, 0xe3, 0xe6,
];

/// Complete typed domain for a native-STARK digest invocation.
///
/// Empty byte strings are valid values, but their field positions remain
/// explicit in the canonical frame.  Tree level and index are always present,
/// including for transcript roles where both are zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GoldilocksDigestDomainV1<'a> {
    /// Exact final catalog identity.
    pub catalog: &'a [u8],
    /// Exact protocol identity.
    pub protocol: &'a [u8],
    /// Exact proof profile identity.
    pub profile: &'a [u8],
    /// Tree, oracle, or transcript role.
    pub role: &'a [u8],
    /// Protocol phase within that role.
    pub phase: &'a [u8],
    /// Merkle or FRI level; zero for non-tree roles.
    pub level: u64,
    /// Leaf, node, query, or challenge index; zero when not applicable.
    pub index: u64,
    /// Monotonic transcript/challenge counter.
    pub counter: u64,
}

/// Borrowed canonical input frame shared by CPU and hardware digest backends.
///
/// Construction does not copy or allocate payload data. The complete frame
/// includes the final `1` element and, when needed, one zero rate-padding word.
/// Every lane consumes the same frame except for the word at
/// [`Self::lane_word_index`]. Hardware backends must additionally use that
/// lane's independently generated initial state and round constants.
#[derive(Clone, Copy)]
pub struct GoldilocksDigest384FrameV1<'a> {
    domain: GoldilocksDigestDomainV1<'a>,
    fields: &'a [&'a [u8]],
    word_count: usize,
    lane_word_index: usize,
}

impl fmt::Debug for GoldilocksDigest384FrameV1<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GoldilocksDigest384FrameV1")
            .field("field_count", &self.fields.len())
            .field("word_count", &self.word_count)
            .finish_non_exhaustive()
    }
}

impl<'a> GoldilocksDigest384FrameV1<'a> {
    /// Validate a typed domain and ordered byte fields without allocating.
    ///
    /// Returns `None` when a field or field count exceeds the canonical 32-bit
    /// limit, or the total framed word count cannot be represented by `usize`.
    #[must_use]
    pub fn new(domain: GoldilocksDigestDomainV1<'a>, fields: &'a [&'a [u8]]) -> Option<Self> {
        let (word_count, lane_word_index) = canonical_frame_geometry_v1(
            domain,
            fields.len(),
            fields.iter().map(|field| field.len()),
        )?;
        Some(Self {
            domain,
            fields,
            word_count,
            lane_word_index,
        })
    }

    /// Exact canonical word count from public field lengths, without allocating payloads.
    ///
    /// Uses the same domain, field-count, field-size and rate-padding checks as
    /// [`Self::new`]. Domain integer values do not change their fixed-width encoding.
    /// Returns `None` if canonical length bounds or checked arithmetic fail.
    #[must_use]
    pub fn word_count_for_field_lengths_v1(
        domain: GoldilocksDigestDomainV1<'_>,
        field_lengths: &[usize],
    ) -> Option<usize> {
        canonical_frame_geometry_v1(domain, field_lengths.len(), field_lengths.iter().copied())
            .map(|(word_count, _)| word_count)
    }

    /// Exact number of canonical words, including complete rate padding.
    ///
    /// A backend must apply its own batch/resource limit before allocating a
    /// buffer of this size; a valid protocol frame is not an allocation budget.
    #[must_use]
    pub const fn word_count(&self) -> usize {
        self.word_count
    }

    /// Offset of the only frame word that differs between the six lanes.
    ///
    /// This word equals the lane index in `0..6`. The lane's eight-byte field
    /// length, remaining byte and field terminator remain identical.
    #[must_use]
    pub const fn lane_word_index(&self) -> usize {
        self.lane_word_index
    }

    /// Write the complete canonical frame for one lane into an exact buffer.
    ///
    /// Returns `false` without modifying the buffer for an invalid lane or
    /// incorrect buffer length. The caller owns the output and must erase it
    /// when it contains secret witness data.
    #[must_use]
    pub fn write_lane_words(&self, lane: usize, output: &mut [u64]) -> bool {
        if lane >= GOLDILOCKS_DIGEST384_LANES_V1 || output.len() != self.word_count {
            return false;
        }
        let mut position = 0;
        self.emit_lane_words(lane, &mut |word| {
            output[position] = word;
            position += 1;
        });
        debug_assert_eq!(position, output.len());
        true
    }

    /// Test a leading-zero target of at most 63 bits on the canonical digest bytes.
    ///
    /// Such a target depends only on the first eight little-endian digest bytes.
    /// Compute that exact lane once; the other five coordinates cannot change
    /// this predicate. This is a predicate, never a shortened commitment digest.
    /// Returns `None` for targets outside the supported 0..=63 range.
    #[must_use]
    pub fn matches_leading_zero_bits_v1(&self, target_bits: u8) -> Option<bool> {
        if target_bits > 63 {
            return None;
        }
        let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[0]);
        self.emit_lane_words(0, &mut |word| sponge.absorb(word));
        debug_assert_eq!(sponge.pending_len, 0);
        // The wire is little endian; its leading bit count is that of the
        // byte-reversed integer, not the native numerical leading-zero count.
        Some(sponge.state[0].swap_bytes().leading_zeros() >= u32::from(target_bits))
    }

    /// Prepare a reusable first-coordinate predicate with only the domain index varying.
    ///
    /// The cached permutation state ends at a complete rate block before the
    /// first index byte. All other domain fields and payload fields stay bound
    /// to this frame. No witness bytes are copied into the cache.
    #[must_use]
    pub fn indexed_predicate_v1(&self) -> GoldilocksDigest384IndexedPredicateV1<'a> {
        // Index and counter are both framed eight-byte fields, each four words.
        let index_word = self.lane_word_index
            - 2 * framed_byte_word_count_v1(8).expect("fixed-size index frame");
        let prefix_words = index_word - index_word % RATE;
        let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[0]);
        let mut position = 0;
        self.emit_lane_words(0, &mut |word| {
            if position < prefix_words {
                sponge.absorb(word);
            }
            position += 1;
        });
        debug_assert_eq!(sponge.pending_len, 0);
        GoldilocksDigest384IndexedPredicateV1 {
            frame: *self,
            prefix_state: sponge.state,
            prefix_words,
        }
    }

    /// Compute all six lanes with the canonical CPU permutation.
    ///
    /// Internal lane/rate arrays and byte-packing scratch are erased on return
    /// or unwind. Input slices remain owned by the caller. This does not promise
    /// erasure of compiler-created scalar copies or register temporaries.
    #[must_use]
    pub fn hash(&self) -> GoldilocksDigest384V1 {
        let words = core::array::from_fn(|lane| {
            let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[lane]);
            self.emit_lane_words(lane, &mut |word| sponge.absorb(word));
            debug_assert_eq!(sponge.pending_len, 0);
            // The emitted frame already includes termination and rate padding.
            sponge.state[0]
        });
        GoldilocksDigest384V1::new(words)
            .expect("Poseidon permutations preserve canonical Goldilocks elements")
    }

    fn emit_lane_words(&self, lane: usize, emit: &mut impl FnMut(u64)) {
        let mut emitted = 0;
        let mut counted_emit = |word| {
            emitted += 1;
            emit(word);
        };
        emit_domain_v1(
            self.domain,
            u64::try_from(lane).expect("six-lane index fits u64"),
            &mut counted_emit,
        )
        .expect("typed frame validated domain lengths");
        counted_emit(11);
        counted_emit(u64::try_from(self.fields.len()).expect("validated field count fits u64"));
        for (index, field) in self.fields.iter().enumerate() {
            emit_byte_field_v1(
                12 + u64::try_from(index).expect("validated field index fits u64"),
                field,
                &mut counted_emit,
            )
            .expect("typed frame validated field lengths");
        }
        counted_emit(1);
        debug_assert!(emitted <= self.word_count && self.word_count - emitted < RATE);
        if emitted != self.word_count {
            emit(0);
        }
    }
}

/// Reusable canonical first-coordinate predicate for a frame with a varying index.
///
/// This is a bounded leading-bit predicate, never a replacement commitment digest.
/// It borrows the fixed payload and caches only the public domain prefix state.
pub struct GoldilocksDigest384IndexedPredicateV1<'a> {
    frame: GoldilocksDigest384FrameV1<'a>,
    prefix_state: [u64; STATE_WIDTH],
    prefix_words: usize,
}
impl GoldilocksDigest384IndexedPredicateV1<'_> {
    /// Exact bounded-device cache length: three prefix-state words, index offset,
    /// suffix length, then every canonical lane-zero suffix word.
    #[must_use]
    pub fn staged_word_count_v1(&self) -> Option<usize> {
        self.frame
            .word_count
            .checked_sub(self.prefix_words)?
            .checked_add(5)
    }
    /// Write the exact indexed cache into a caller-owned, exact-length buffer.
    /// Invalid lengths return false before any write. The caller must wipe this
    /// buffer if the original frame contains private fields.
    #[must_use]
    pub fn write_staged_words_v1(&self, output: &mut [u64]) -> bool {
        if self.staged_word_count_v1() != Some(output.len()) {
            return false;
        }
        let index_word = self.frame.lane_word_index
            - 2 * framed_byte_word_count_v1(8).expect("fixed index frame");
        output[..3].copy_from_slice(&self.prefix_state);
        output[3] = (index_word - self.prefix_words) as u64;
        output[4] = (self.frame.word_count - self.prefix_words) as u64;
        let mut position = 0;
        self.frame.emit_lane_words(0, &mut |word| {
            if position >= self.prefix_words {
                output[5 + position - self.prefix_words] = word;
            }
            position += 1;
        });
        true
    }
    /// Check the identical canonical digest predicate after changing only its index.
    ///
    /// Targets 0–63 have the same meaning as the complete digest bytes; larger
    /// targets return `None`. Every nonce retains its complete eight-byte framing.
    #[must_use]
    pub fn matches_index_v1(&self, index: u64, target_bits: u8) -> Option<bool> {
        if target_bits > 63 {
            return None;
        }
        Some(self.first_coordinate_v1(index).swap_bytes().leading_zeros() >= u32::from(target_bits))
    }
    /// Exact first coordinate of the full canonical digest after replacing only its index.
    /// This value is not a commitment digest; only a bounded leading-bit predicate may use it.
    #[must_use]
    pub fn first_coordinate_v1(&self, index: u64) -> u64 {
        let mut frame = self.frame;
        frame.domain.index = index;
        let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[0]);
        sponge.state = self.prefix_state;
        let mut position = 0;
        frame.emit_lane_words(0, &mut |word| {
            if position >= self.prefix_words {
                sponge.absorb(word);
            }
            position += 1;
        });
        debug_assert_eq!(sponge.pending_len, 0);
        sponge.state[0]
    }
}

fn canonical_frame_geometry_v1(
    domain: GoldilocksDigestDomainV1<'_>,
    field_count: usize,
    field_lengths: impl Iterator<Item = usize>,
) -> Option<(usize, usize)> {
    if field_count > MAX_FRAMED_FIELD_BYTES_V1 {
        return None;
    }
    let mut word_count = 0_usize;
    for field in [
        MESSAGE_FRAME_DOMAIN_V1,
        domain.catalog,
        domain.protocol,
        domain.profile,
        domain.role,
        domain.phase,
    ] {
        word_count = word_count.checked_add(framed_byte_word_count_v1(field.len())?)?;
    }
    // Level, index, and counter precede the lane's eight-byte field.
    word_count = word_count.checked_add(3 * framed_byte_word_count_v1(8)?)?;
    let lane_word_index = word_count.checked_add(2)?;
    word_count = word_count.checked_add(framed_byte_word_count_v1(8)?)?;
    word_count = word_count.checked_add(2)?; // Field-count tag and value.
    for length in field_lengths {
        word_count = word_count.checked_add(framed_byte_word_count_v1(length)?)?;
    }
    word_count = word_count.checked_add(1)?; // Final frame terminator.
    word_count = word_count.checked_add(word_count % RATE)?;
    Some((word_count, lane_word_index))
}

fn framed_byte_word_count_v1(byte_count: usize) -> Option<usize> {
    if byte_count > MAX_FRAMED_FIELD_BYTES_V1 {
        return None;
    }
    // Tag, length, complete seven-byte chunks, and one terminated remainder.
    (byte_count / 7).checked_add(3)
}

/// Canonical six-field-element Goldilocks digest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GoldilocksDigest384V1([u64; GOLDILOCKS_DIGEST384_LANES_V1]);

impl Zeroize for GoldilocksDigest384V1 {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl GoldilocksDigest384V1 {
    /// Construct a digest only when every word is a canonical field element.
    #[must_use]
    pub fn new(words: [u64; GOLDILOCKS_DIGEST384_LANES_V1]) -> Option<Self> {
        words
            .iter()
            .all(|word| *word < FIELD_MODULUS)
            .then_some(Self(words))
    }

    /// Decode six canonical little-endian Goldilocks elements.
    #[must_use]
    pub fn from_le_bytes(bytes: [u8; GOLDILOCKS_DIGEST384_BYTES_V1]) -> Option<Self> {
        let mut words = [0_u64; GOLDILOCKS_DIGEST384_LANES_V1];
        for (word, chunk) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*chunk);
        }
        Self::new(words)
    }

    /// Return all six canonical field elements in lane order.
    #[must_use]
    pub const fn words(self) -> [u64; GOLDILOCKS_DIGEST384_LANES_V1] {
        self.0
    }

    /// Encode the six field elements as canonical little-endian words.
    #[must_use]
    pub fn to_le_bytes(self) -> [u8; GOLDILOCKS_DIGEST384_BYTES_V1] {
        let mut bytes = [0_u8; GOLDILOCKS_DIGEST384_BYTES_V1];
        for (index, word) in self.0.iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

/// Failure returned by the incremental final-field digest builder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoldilocksDigest384LastFieldStreamErrorV1 {
    /// A domain field, prefix field, final-field length, or total field count
    /// exceeds the canonical 32-bit framing ceiling.
    FramingLimitExceeded,
    /// An update would consume more bytes than the length bound at construction.
    InputOverrun {
        /// Exact final-field length bound at construction.
        expected: usize,
        /// Bytes already accepted before the rejected update.
        received: usize,
        /// Bytes in the rejected update.
        additional: usize,
    },
    /// Finalization was requested before the bound final-field length was met.
    InputUnderrun {
        /// Exact final-field length bound at construction.
        expected: usize,
        /// Bytes accepted before finalization.
        received: usize,
    },
}

impl fmt::Display for GoldilocksDigest384LastFieldStreamErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FramingLimitExceeded => {
                formatter.write_str("Goldilocks digest framing limit exceeded")
            }
            Self::InputOverrun {
                expected,
                received,
                additional,
            } => write!(
                formatter,
                "Goldilocks digest final field expects {expected} bytes, but {received} were already received and the update contains {additional} more"
            ),
            Self::InputUnderrun { expected, received } => write!(
                formatter,
                "Goldilocks digest final field expects {expected} bytes, but only {received} were received"
            ),
        }
    }
}

impl std::error::Error for GoldilocksDigest384LastFieldStreamErrorV1 {}

/// Cloneable incremental builder for the final byte field of a typed digest.
///
/// The domain, all preceding fields, and the exact final-field byte length are
/// bound by [`Self::new`]. The builder keeps only the six lane permutation
/// states plus one shared rate block and one shared seven-byte input chunk.
/// Each owner erases those buffers on drop, including failed finalization and
/// unwinding. Forking requires an explicit clone, which owns its own cleanup.
/// Compiler-created copies and registers are outside this memory-erasure claim.
#[derive(Clone)]
pub struct GoldilocksDigest384LastFieldStreamV1 {
    lane_states: [[u64; STATE_WIDTH]; GOLDILOCKS_DIGEST384_LANES_V1],
    pending: [u64; RATE],
    pending_len: usize,
    byte_chunk: [u8; 7],
    byte_chunk_len: usize,
    expected_final_field_len: usize,
    received_final_field_len: usize,
}

impl Drop for GoldilocksDigest384LastFieldStreamV1 {
    fn drop(&mut self) {
        self.lane_states.zeroize();
        self.pending.zeroize();
        self.byte_chunk.zeroize();
        #[cfg(test)]
        observe_stream_erasure_v1(self);
    }
}

impl fmt::Debug for GoldilocksDigest384LastFieldStreamV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GoldilocksDigest384LastFieldStreamV1")
            .field("expected_len", &self.expected_len())
            .field("received_len", &self.received_len())
            .finish_non_exhaustive()
    }
}

/// Read-only AIR handoff for one canonical digest lane after the typed prefix.
///
/// `state` includes any already-buffered rate words, while
/// `next_rate_position` identifies where the first word of the final byte
/// field must be added.  The next permutation is performed when that position
/// advances to the rate.  Keeping the fields private prevents callers from
/// constructing an invalid prefix snapshot.
#[derive(Clone, PartialEq, Eq)]
pub struct GoldilocksDigest384LanePrefixV1 {
    state: [u64; STATE_WIDTH],
    next_rate_position: usize,
}

impl Drop for GoldilocksDigest384LanePrefixV1 {
    fn drop(&mut self) {
        self.state.zeroize();
        #[cfg(test)]
        observe_prefix_erasure_v1(&self.state);
    }
}

impl fmt::Debug for GoldilocksDigest384LanePrefixV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GoldilocksDigest384LanePrefixV1")
            .field("next_rate_position", &self.next_rate_position)
            .finish_non_exhaustive()
    }
}

impl GoldilocksDigest384LanePrefixV1 {
    /// Borrow the prefix state with all pending rate words folded in.
    /// Any deliberate copy made by an AIR or accelerator has its own cleanup responsibility.
    #[must_use]
    pub const fn state(&self) -> &[u64; STATE_WIDTH] {
        &self.state
    }

    /// Rate position for the first final-field word.
    #[must_use]
    pub const fn next_rate_position(&self) -> usize {
        self.next_rate_position
    }
}

#[derive(Clone)]
struct LaneParametersV1 {
    initial_state: [u64; STATE_WIDTH],
    round_constants: [[u64; STATE_WIDTH]; TOTAL_ROUNDS_V1],
}

static LANE_PARAMETERS_V1: OnceLock<[LaneParametersV1; GOLDILOCKS_DIGEST384_LANES_V1]> =
    OnceLock::new();

fn shake256_reader_v1(fields: &[&[u8]]) -> crate::keccak256::Shake256ReaderV1 {
    let mut sponge = crate::keccak256::Shake256V1::new();
    for field in fields {
        sponge.update(field);
    }
    sponge.finalize()
}

#[cfg(test)]
fn sha3_256_v1(fields: &[&[u8]]) -> [u8; 32] {
    let mut sponge = crate::keccak256::Sha3_256V1::new();
    for field in fields {
        sponge.update(field);
    }
    sponge.finalize().into_bytes()
}

fn lane_parameters_v1() -> &'static [LaneParametersV1; GOLDILOCKS_DIGEST384_LANES_V1] {
    LANE_PARAMETERS_V1.get_or_init(generate_lane_parameters_v1)
}

/// Return the generated initial state of one canonical digest lane.
///
/// `None` is returned for every lane index outside `0..6`.
#[must_use]
pub fn goldilocks_digest384_lane_initial_state_v1(lane: usize) -> Option<[u64; STATE_WIDTH]> {
    lane_parameters_v1()
        .get(lane)
        .map(|parameters| parameters.initial_state)
}

/// Return one generated round-constant row for a canonical digest lane.
///
/// `None` is returned when either the lane or round is outside the fixed
/// first-release profile.
#[must_use]
pub fn goldilocks_digest384_lane_round_constants_v1(
    lane: usize,
    round: usize,
) -> Option<[u64; STATE_WIDTH]> {
    lane_parameters_v1()
        .get(lane)
        .and_then(|parameters| parameters.round_constants.get(round))
        .copied()
}

fn generate_lane_parameters_v1() -> [LaneParametersV1; GOLDILOCKS_DIGEST384_LANES_V1] {
    core::array::from_fn(|lane| {
        let generator_length = u64::try_from(GOLDILOCKS_DIGEST384_PARAMETER_GENERATOR_V1.len())
            .expect("fixed generator identifier length fits u64")
            .to_le_bytes();
        let seed_length = u64::try_from(GOLDILOCKS_DIGEST384_PARAMETER_SEED_V1.len())
            .expect("fixed parameter seed length fits u64")
            .to_le_bytes();
        let lane = u64::try_from(lane)
            .expect("six-lane index fits u64")
            .to_le_bytes();
        let mut reader = shake256_reader_v1(&[
            PARAMETER_GENERATOR_DOMAIN_V1,
            &generator_length,
            GOLDILOCKS_DIGEST384_PARAMETER_GENERATOR_V1,
            &seed_length,
            GOLDILOCKS_DIGEST384_PARAMETER_SEED_V1,
            &lane,
        ]);
        let mut next_field = || loop {
            let mut bytes = [0_u8; 8];
            reader.read(&mut bytes);
            let candidate = u64::from_le_bytes(bytes);
            if candidate < FIELD_MODULUS {
                break candidate;
            }
        };
        LaneParametersV1 {
            initial_state: core::array::from_fn(|_| next_field()),
            round_constants: core::array::from_fn(|_| core::array::from_fn(|_| next_field())),
        }
    })
}

#[inline]
fn add_v1(left: u64, right: u64) -> u64 {
    let sum = left.wrapping_add(right);
    let mut reduced = sum;
    if sum < left {
        reduced = reduced.wrapping_sub(FIELD_MODULUS);
    }
    if reduced >= FIELD_MODULUS {
        reduced - FIELD_MODULUS
    } else {
        reduced
    }
}

/// `2^64` modulo the field order.
const WORD_CARRY_V1: u64 = 0xffff_ffff;

/// Any 64-bit word congruent to `value`; it is not necessarily below the field order.
///
/// `2^64 = 2^32 - 1` and `2^96 = -1` modulo the field order, so the product word above bit 96 is
/// subtracted and the one above bit 64 is added `2^32 - 1` times. A borrow leaves at least
/// `2^64 - (2^32 - 1)` and a carry leaves at most `(2^32 - 1)^2 - 1`, so neither correction by
/// `2^32 - 1` wraps again.
#[inline]
fn reduce_wide_lazy_v1(value: u128) -> u64 {
    let low =
        u64::try_from(value & u128::from(u64::MAX)).expect("masked low product word fits u64");
    let high = u64::try_from(value >> 64).expect("high product word fits u64");
    let (word, borrow) = low.overflowing_sub(high >> 32);
    let word = word.wrapping_sub(WORD_CARRY_V1 * u64::from(borrow));
    let (word, carry) = word.overflowing_add((high & WORD_CARRY_V1) * WORD_CARRY_V1);
    word.wrapping_add(WORD_CARRY_V1 * u64::from(carry))
}

/// The canonical representative of any 64-bit word. Twice the field order exceeds `2^64`.
#[inline]
fn canonical_word_v1(word: u64) -> u64 {
    let (reduced, borrow) = word.overflowing_sub(FIELD_MODULUS);
    if borrow { word } else { reduced }
}

#[cfg(test)]
fn reduce_wide_v1(value: u128) -> u64 {
    canonical_word_v1(reduce_wide_lazy_v1(value))
}

#[cfg(test)]
fn multiply_v1(left: u64, right: u64) -> u64 {
    canonical_word_v1(multiply_lazy_v1(left, right))
}

#[inline]
fn multiply_lazy_v1(left: u64, right: u64) -> u64 {
    reduce_wide_lazy_v1(u128::from(left) * u128::from(right))
}

/// Add a canonical constant to any 64-bit word, without canonicalizing the sum.
#[inline]
fn add_constant_lazy_v1(word: u64, constant: u64) -> u64 {
    let (sum, carry) = word.overflowing_add(constant);
    // A wrapped sum is below the constant, so adding `2^64 mod p` cannot wrap again.
    sum.wrapping_add(WORD_CARRY_V1 * u64::from(carry))
}

#[inline]
fn pow7_lazy_v1(value: u64) -> u64 {
    let square = multiply_lazy_v1(value, value);
    let fourth = multiply_lazy_v1(square, square);
    multiply_lazy_v1(multiply_lazy_v1(fourth, square), value)
}

/// One MDS row: three full products, one reduction.
#[inline]
fn mds_row_lazy_v1(row: &[u64; STATE_WIDTH], state: &[u64; STATE_WIDTH]) -> u64 {
    let mut sum = 0_u128;
    let mut carries = 0_u64;
    for (coefficient, word) in row.iter().zip(state) {
        let (next, carry) = sum.overflowing_add(u128::from(*coefficient) * u128::from(*word));
        sum = next;
        carries += u64::from(carry);
    }
    // Each carry stands for `2^128 = -2^32`; at most two occur.
    let (word, borrow) = reduce_wide_lazy_v1(sum).overflowing_sub(carries << 32);
    word.wrapping_sub(WORD_CARRY_V1 * u64::from(borrow))
}

/// Permute a canonical state into a canonical state.
///
/// Words stay unreduced between the rounds; only the results are canonicalized.
fn permute_v1(state: &mut [u64; STATE_WIDTH], parameters: &LaneParametersV1) {
    let mut words = Zeroizing::new(*state);
    for (round, constants) in parameters.round_constants.iter().enumerate() {
        for (word, constant) in words.iter_mut().zip(constants) {
            *word = add_constant_lazy_v1(*word, *constant);
        }
        let is_full =
            !(FULL_ROUNDS_HALF_V1..FULL_ROUNDS_HALF_V1 + PARTIAL_ROUNDS_V1).contains(&round);
        if is_full {
            for word in words.iter_mut() {
                *word = pow7_lazy_v1(*word);
            }
        } else {
            words[0] = pow7_lazy_v1(words[0]);
        }
        *words = [
            mds_row_lazy_v1(&MDS[0], &words),
            mds_row_lazy_v1(&MDS[1], &words),
            mds_row_lazy_v1(&MDS[2], &words),
        ];
    }
    for (word, result) in state.iter_mut().zip(words.iter()) {
        *word = canonical_word_v1(*result);
    }
}

struct LaneSpongeV1<'a> {
    state: [u64; STATE_WIDTH],
    pending: [u64; RATE],
    pending_len: usize,
    parameters: &'a LaneParametersV1,
}

impl Drop for LaneSpongeV1<'_> {
    fn drop(&mut self) {
        self.state.zeroize();
        self.pending.zeroize();
        #[cfg(test)]
        observe_sponge_erasure_v1(&self.state, &self.pending);
    }
}

#[cfg(test)]
std::thread_local! {
    static SPONGE_ERASURES_V1: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
    static STREAM_ERASURES_V1: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
    static PREFIX_ERASURES_V1: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
fn observe_stream_erasure_v1(stream: &GoldilocksDigest384LastFieldStreamV1) {
    let clean = stream
        .lane_states
        .iter()
        .flatten()
        .chain(&stream.pending)
        .all(|word| *word == 0)
        && stream.byte_chunk.iter().all(|byte| *byte == 0);
    STREAM_ERASURES_V1.with(|observed| {
        let (cleared, uncleared) = observed.get();
        observed.set((
            cleared + usize::from(clean),
            uncleared + usize::from(!clean),
        ));
    });
}

#[cfg(test)]
fn observe_prefix_erasure_v1(state: &[u64; STATE_WIDTH]) {
    let clean = state.iter().all(|word| *word == 0);
    PREFIX_ERASURES_V1.with(|observed| {
        let (cleared, uncleared) = observed.get();
        observed.set((
            cleared + usize::from(clean),
            uncleared + usize::from(!clean),
        ));
    });
}

#[cfg(test)]
fn observe_sponge_erasure_v1(state: &[u64; STATE_WIDTH], pending: &[u64; RATE]) {
    SPONGE_ERASURES_V1.with(|observed| {
        let (cleared, uncleared) = observed.get();
        let clean = state.iter().chain(pending).all(|word| *word == 0);
        observed.set((
            cleared + usize::from(clean),
            uncleared + usize::from(!clean),
        ));
    });
}

impl<'a> LaneSpongeV1<'a> {
    fn new(parameters: &'a LaneParametersV1) -> Self {
        Self {
            state: parameters.initial_state,
            pending: [0; RATE],
            pending_len: 0,
            parameters,
        }
    }

    fn absorb(&mut self, value: u64) {
        debug_assert!(value < FIELD_MODULUS);
        self.pending[self.pending_len] = value;
        self.pending_len += 1;
        if self.pending_len == RATE {
            self.flush();
        }
    }

    fn flush(&mut self) {
        for (state, value) in self.state.iter_mut().zip(&self.pending) {
            *state = add_v1(*state, *value);
        }
        permute_v1(&mut self.state, self.parameters);
        self.pending.zeroize();
        self.pending_len = 0;
    }
}

fn emit_byte_field_v1(tag: u64, bytes: &[u8], emit: &mut impl FnMut(u64)) -> Option<()> {
    if bytes.len() > MAX_FRAMED_FIELD_BYTES_V1 {
        return None;
    }
    emit(tag);
    emit(u64::try_from(bytes.len()).ok()?);
    let (chunks, remainder) = bytes.as_chunks::<7>();
    for chunk in chunks {
        let mut word = Zeroizing::new([0_u8; 8]);
        word[..7].copy_from_slice(chunk);
        emit(u64::from_le_bytes(*word));
    }
    let mut terminal = Zeroizing::new([0_u8; 8]);
    terminal[..remainder.len()].copy_from_slice(remainder);
    terminal[remainder.len()] = 1;
    emit(u64::from_le_bytes(*terminal));
    Some(())
}

fn emit_domain_v1(
    domain: GoldilocksDigestDomainV1<'_>,
    lane: u64,
    emit: &mut impl FnMut(u64),
) -> Option<()> {
    emit_byte_field_v1(1, MESSAGE_FRAME_DOMAIN_V1, emit)?;
    emit_byte_field_v1(2, domain.catalog, emit)?;
    emit_byte_field_v1(3, domain.protocol, emit)?;
    emit_byte_field_v1(4, domain.profile, emit)?;
    emit_byte_field_v1(5, domain.role, emit)?;
    emit_byte_field_v1(6, domain.phase, emit)?;
    emit_byte_field_v1(7, &domain.level.to_le_bytes(), emit)?;
    emit_byte_field_v1(8, &domain.index.to_le_bytes(), emit)?;
    emit_byte_field_v1(9, &domain.counter.to_le_bytes(), emit)?;
    emit_byte_field_v1(10, &lane.to_le_bytes(), emit)?;
    Some(())
}

impl GoldilocksDigest384LastFieldStreamV1 {
    /// Bind a typed domain, all fields preceding the streamed final field, and
    /// the final field's exact byte length.
    ///
    /// The prefix fields are absorbed during construction and need not remain
    /// alive afterward. An empty final field is valid and can be finalized
    /// without an update.
    ///
    /// # Errors
    ///
    /// Returns
    /// [`GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded`] when
    /// any byte field or the resulting field count exceeds the canonical
    /// 32-bit framing ceiling.
    pub fn new(
        domain: GoldilocksDigestDomainV1<'_>,
        prefix_fields: &[&[u8]],
        final_field_len: usize,
    ) -> Result<Self, GoldilocksDigest384LastFieldStreamErrorV1> {
        let field_count = prefix_fields
            .len()
            .checked_add(1)
            .ok_or(GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded)?;
        let domain_fields = [
            domain.catalog,
            domain.protocol,
            domain.profile,
            domain.role,
            domain.phase,
        ];
        if field_count > MAX_FRAMED_FIELD_BYTES_V1
            || final_field_len > MAX_FRAMED_FIELD_BYTES_V1
            || prefix_fields
                .iter()
                .chain(domain_fields.iter())
                .any(|field| field.len() > MAX_FRAMED_FIELD_BYTES_V1)
        {
            return Err(GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded);
        }

        let lanes: [LaneSpongeV1<'_>; GOLDILOCKS_DIGEST384_LANES_V1] =
            core::array::from_fn(|lane| {
                let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[lane]);
                emit_domain_v1(
                    domain,
                    u64::try_from(lane).expect("six-lane index fits u64"),
                    &mut |word| sponge.absorb(word),
                )
                .expect("domain fields passed the shared size check");
                sponge
            });
        let pending = lanes[0].pending;
        let pending_len = lanes[0].pending_len;
        debug_assert!(
            lanes
                .iter()
                .all(|lane| lane.pending == pending && lane.pending_len == pending_len)
        );

        let mut stream = Self {
            lane_states: core::array::from_fn(|lane| lanes[lane].state),
            pending,
            pending_len,
            byte_chunk: [0; 7],
            byte_chunk_len: 0,
            expected_final_field_len: final_field_len,
            received_final_field_len: 0,
        };
        stream.absorb_element(11);
        stream.absorb_element(
            u64::try_from(field_count).expect("field count passed the framing ceiling"),
        );
        for (index, field) in prefix_fields.iter().enumerate() {
            stream.absorb_framed_byte_field(
                12 + u64::try_from(index).expect("field count passed the framing ceiling"),
                field,
            );
        }
        stream.absorb_element(
            12 + u64::try_from(prefix_fields.len())
                .expect("prefix field count passed the framing ceiling"),
        );
        stream.absorb_element(
            u64::try_from(final_field_len).expect("final field length passed the framing ceiling"),
        );
        Ok(stream)
    }

    // Only a typed immutable domain cache can create the opaque handoff. Keep
    // the independent new()/one-shot domain construction unchanged as an oracle.
    pub(crate) fn from_cached_domain(
        domain: crate::poseidon_digest384_prefix::CachedDomainSuffix,
        prefix_fields: &[&[u8]],
        final_field_len: usize,
    ) -> Result<Self, GoldilocksDigest384LastFieldStreamErrorV1> {
        let field_count = prefix_fields
            .len()
            .checked_add(1)
            .filter(|count| *count <= MAX_FRAMED_FIELD_BYTES_V1)
            .ok_or(GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded)?;
        if final_field_len > MAX_FRAMED_FIELD_BYTES_V1
            || prefix_fields
                .iter()
                .any(|field| field.len() > MAX_FRAMED_FIELD_BYTES_V1)
        {
            return Err(GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded);
        }
        let (lane_states, pending, pending_len) = domain.into_parts();
        let mut stream = Self {
            lane_states,
            pending,
            pending_len,
            byte_chunk: [0; 7],
            byte_chunk_len: 0,
            expected_final_field_len: final_field_len,
            received_final_field_len: 0,
        };
        stream.absorb_element(11);
        stream.absorb_element(field_count as u64);
        for (index, field) in prefix_fields.iter().enumerate() {
            stream.absorb_framed_byte_field(12 + index as u64, field);
        }
        stream.absorb_element(12 + prefix_fields.len() as u64);
        stream.absorb_element(final_field_len as u64);
        Ok(stream)
    }

    /// Return the exact final-field byte length bound at construction.
    #[must_use]
    pub const fn expected_len(&self) -> usize {
        self.expected_final_field_len
    }

    /// Return the number of final-field bytes accepted so far.
    #[must_use]
    pub const fn received_len(&self) -> usize {
        self.received_final_field_len
    }

    /// Return the number of final-field bytes that remain before finalization.
    #[must_use]
    pub const fn remaining_len(&self) -> usize {
        self.expected_final_field_len - self.received_final_field_len
    }

    /// Return the canonical post-prefix state for one lane.
    ///
    /// The returned state has the shared pending rate block folded into its
    /// corresponding state words, but has not performed the next permutation.
    /// This is the exact boundary consumed by AIR implementations that prove
    /// the streamed final field without reimplementing typed-domain framing.
    #[must_use]
    pub fn lane_prefix_v1(&self, lane: usize) -> Option<GoldilocksDigest384LanePrefixV1> {
        let mut prefix = GoldilocksDigest384LanePrefixV1 {
            state: *self.lane_states.get(lane)?,
            next_rate_position: self.pending_len,
        };
        for (state_word, pending_word) in prefix
            .state
            .iter_mut()
            .zip(&self.pending)
            .take(self.pending_len)
        {
            *state_word = add_v1(*state_word, *pending_word);
        }
        Some(prefix)
    }

    /// Absorb the next bytes of the final field.
    ///
    /// A rejected update is atomic: no bytes from it are absorbed, so the
    /// builder can still accept an update that fits the remaining length.
    ///
    /// # Errors
    ///
    /// Returns
    /// [`GoldilocksDigest384LastFieldStreamErrorV1::InputOverrun`] when `bytes`
    /// is longer than the unfilled portion of the length bound at construction.
    pub fn update(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), GoldilocksDigest384LastFieldStreamErrorV1> {
        if bytes.len() > self.remaining_len() {
            return Err(GoldilocksDigest384LastFieldStreamErrorV1::InputOverrun {
                expected: self.expected_final_field_len,
                received: self.received_final_field_len,
                additional: bytes.len(),
            });
        }

        let mut remaining = bytes;
        while !remaining.is_empty() {
            let copied = (self.byte_chunk.len() - self.byte_chunk_len).min(remaining.len());
            self.byte_chunk[self.byte_chunk_len..self.byte_chunk_len + copied]
                .copy_from_slice(&remaining[..copied]);
            self.byte_chunk_len += copied;
            remaining = &remaining[copied..];
            if self.byte_chunk_len == self.byte_chunk.len() {
                let mut word = Zeroizing::new([0_u8; 8]);
                word[..self.byte_chunk.len()].copy_from_slice(&self.byte_chunk);
                self.absorb_element(u64::from_le_bytes(*word));
                self.byte_chunk.zeroize();
                self.byte_chunk_len = 0;
            }
        }
        self.received_final_field_len += bytes.len();
        Ok(())
    }

    /// Finalize the canonical frame and return its six-lane digest.
    ///
    /// # Errors
    ///
    /// Returns
    /// [`GoldilocksDigest384LastFieldStreamErrorV1::InputUnderrun`] unless the
    /// exact final-field byte length bound at construction has been absorbed.
    pub fn finalize(
        mut self,
    ) -> Result<GoldilocksDigest384V1, GoldilocksDigest384LastFieldStreamErrorV1> {
        if self.received_final_field_len != self.expected_final_field_len {
            return Err(GoldilocksDigest384LastFieldStreamErrorV1::InputUnderrun {
                expected: self.expected_final_field_len,
                received: self.received_final_field_len,
            });
        }

        let mut terminal = Zeroizing::new([0_u8; 8]);
        terminal[..self.byte_chunk_len].copy_from_slice(&self.byte_chunk[..self.byte_chunk_len]);
        terminal[self.byte_chunk_len] = 1;
        self.absorb_element(u64::from_le_bytes(*terminal));
        // Match the complete typed frame: a final field element equal to one
        // makes the complete field-element stream prefix-free.
        self.absorb_element(1);
        if self.pending_len != 0 {
            self.flush_pending();
        }
        let words = core::array::from_fn(|lane| self.lane_states[lane][0]);
        Ok(GoldilocksDigest384V1::new(words)
            .expect("Poseidon permutations preserve canonical Goldilocks elements"))
    }

    fn absorb_framed_byte_field(&mut self, tag: u64, bytes: &[u8]) {
        emit_byte_field_v1(tag, bytes, &mut |word| self.absorb_element(word))
            .expect("byte field length passed the framing ceiling");
    }

    fn absorb_element(&mut self, value: u64) {
        debug_assert!(value < FIELD_MODULUS);
        self.pending[self.pending_len] = value;
        self.pending_len += 1;
        if self.pending_len == RATE {
            self.flush_pending();
        }
    }

    fn flush_pending(&mut self) {
        debug_assert!((1..=RATE).contains(&self.pending_len));
        let parameters = lane_parameters_v1();
        for (lane, state) in self.lane_states.iter_mut().enumerate() {
            for (state_word, value) in state.iter_mut().zip(&self.pending) {
                *state_word = add_v1(*state_word, *value);
            }
            permute_v1(state, &parameters[lane]);
        }
        self.pending.zeroize();
        self.pending_len = 0;
    }
}

/// Hash a typed domain and ordered byte fields into six independent lanes.
///
/// Returns `None` only if the part count or one field length exceeds the
/// canonical 32-bit framing ceiling, or the complete frame's word count
/// overflows `usize`.
#[must_use]
pub fn hash_bytes_384_v1(
    domain: GoldilocksDigestDomainV1<'_>,
    fields: &[&[u8]],
) -> Option<GoldilocksDigest384V1> {
    Some(GoldilocksDigest384FrameV1::new(domain, fields)?.hash())
}

#[cfg(test)]
fn parameter_asset_sha3_256_v1() -> [u8; 32] {
    let mut bytes = Vec::with_capacity(
        PARAMETER_ASSET_DOMAIN_V1.len()
            + GOLDILOCKS_DIGEST384_PARAMETER_GENERATOR_V1.len()
            + GOLDILOCKS_DIGEST384_PARAMETER_SEED_V1.len()
            + GOLDILOCKS_DIGEST384_LANES_V1 * (1 + STATE_WIDTH + TOTAL_ROUNDS_V1 * STATE_WIDTH) * 8
            + STATE_WIDTH * STATE_WIDTH * 8,
    );
    bytes.extend_from_slice(PARAMETER_ASSET_DOMAIN_V1);
    bytes.extend_from_slice(GOLDILOCKS_DIGEST384_PARAMETER_GENERATOR_V1);
    bytes.extend_from_slice(GOLDILOCKS_DIGEST384_PARAMETER_SEED_V1);
    for (lane, parameters) in lane_parameters_v1().iter().enumerate() {
        bytes.extend_from_slice(
            &u64::try_from(lane)
                .expect("six-lane index fits u64")
                .to_le_bytes(),
        );
        for value in parameters
            .initial_state
            .iter()
            .chain(parameters.round_constants.iter().flatten())
        {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    for value in MDS.iter().flatten() {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    sha3_256_v1(&[&bytes])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_digest_erasure_clears_all_six_canonical_coordinates() {
        let mut digest = GoldilocksDigest384V1::new([1, 2, 3, 5, 7, 11]).unwrap();
        digest.zeroize();
        assert_eq!(digest.words(), [0; GOLDILOCKS_DIGEST384_LANES_V1]);
    }

    #[test]
    fn private_one_shot_sponge_storage_is_erased_on_return_and_unwind() {
        let before = SPONGE_ERASURES_V1.with(core::cell::Cell::get);
        let digest = hash_bytes_384_v1(domain(), &[b"private identity root and blinding"])
            .expect("bounded private fields");
        assert_ne!(
            digest,
            hash_bytes_384_v1(domain(), &[b"another identity"]).unwrap()
        );
        let after = SPONGE_ERASURES_V1.with(core::cell::Cell::get);
        assert_eq!(after.0 - before.0, 2 * GOLDILOCKS_DIGEST384_LANES_V1);
        assert_eq!(after.1, before.1, "all observed arrays were erased");

        let result = std::panic::catch_unwind(|| {
            let mut sponge = LaneSpongeV1::new(&lane_parameters_v1()[0]);
            sponge.absorb(0x1234);
            sponge.absorb(0x5678);
            sponge.absorb(0x9abc); // Leave a private pending rate word too.
            panic!("injected private hash caller unwind");
        });
        assert!(result.is_err());
        let unwound = SPONGE_ERASURES_V1.with(core::cell::Cell::get);
        assert_eq!(unwound.0, after.0 + 1);
        assert_eq!(unwound.1, after.1, "unwind erased state and pending words");
    }

    fn reference_bytes(encoded: &str) -> Vec<u8> {
        assert!(
            encoded.len().is_multiple_of(2),
            "reference hex must be even length"
        );
        encoded
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("reference ASCII"), 16)
                    .expect("reference hexadecimal byte")
            })
            .collect()
    }

    #[test]
    fn independent_python_digest384_vectors_match_one_shot_and_streaming() {
        // Generated by scripts/fastpq/reference_digest384.py using hashlib
        // SHAKE256 and Python bigint arithmetic, with no calls into this crate.
        let fixture = DIGEST384_REFERENCE_V1;
        let parameter_digest = fixture
            .lines()
            .find_map(|line| line.strip_prefix("# parameter_sha3_256="))
            .expect("independent parameter identity");
        assert_eq!(
            reference_bytes(parameter_digest),
            GOLDILOCKS_DIGEST384_PARAMETER_SHA3_256_V1
        );
        let mut count = 0;
        for line in fixture.lines().filter(|line| !line.starts_with('#')) {
            let columns = line.split('\t').collect::<Vec<_>>();
            assert_eq!(columns.len(), 11, "reference fixture column count");
            let domain_bytes = columns[1..=5]
                .iter()
                .map(|encoded| reference_bytes(encoded))
                .collect::<Vec<_>>();
            let digest_domain = GoldilocksDigestDomainV1 {
                catalog: &domain_bytes[0],
                protocol: &domain_bytes[1],
                profile: &domain_bytes[2],
                role: &domain_bytes[3],
                phase: &domain_bytes[4],
                level: columns[6].parse().expect("reference level"),
                index: columns[7].parse().expect("reference index"),
                counter: columns[8].parse().expect("reference counter"),
            };
            let fields = if columns[9] == "-" {
                Vec::new()
            } else {
                columns[9]
                    .split(',')
                    .map(reference_bytes)
                    .collect::<Vec<_>>()
            };
            let borrowed = fields.iter().map(Vec::as_slice).collect::<Vec<_>>();
            let expected = GoldilocksDigest384V1::from_le_bytes(
                reference_bytes(columns[10])
                    .try_into()
                    .expect("reference digest has 48 bytes"),
            )
            .expect("reference digest is canonical");
            assert_eq!(
                hash_bytes_384_v1(digest_domain, &borrowed),
                Some(expected),
                "independent one-shot vector {}",
                columns[0]
            );
            if let Some((final_field, prefix_fields)) = borrowed.split_last() {
                for chunk_size in [1, 7, 13] {
                    let mut stream = GoldilocksDigest384LastFieldStreamV1::new(
                        digest_domain,
                        prefix_fields,
                        final_field.len(),
                    )
                    .expect("bounded reference frame");
                    for chunk in final_field.chunks(chunk_size) {
                        stream.update(chunk).expect("bounded reference chunk");
                    }
                    assert_eq!(
                        stream.finalize().unwrap(),
                        expected,
                        "independent streaming vector {}, chunk size {chunk_size}",
                        columns[0]
                    );
                }
            }
            count += 1;
        }
        assert_eq!(count, 31, "all independent vectors must be exercised");
    }

    #[test]
    fn lazy_permutation_matches_direct_modular_arithmetic() {
        let edges = [0, 1, WORD_CARRY_V1, FIELD_MODULUS - 1];
        let mut word = 0x9e37_79b9_7f4a_7c15_u64;
        for case in 0..256_usize {
            let state = core::array::from_fn(|column| {
                if case < 64 {
                    edges[case >> (2 * column) & 3]
                } else {
                    word ^= word << 13;
                    word ^= word >> 7;
                    word ^= word << 17;
                    word % FIELD_MODULUS
                }
            });
            for (lane, parameters) in lane_parameters_v1().iter().enumerate() {
                let (mut permuted, mut expected) = (state, state);
                permute_v1(&mut permuted, parameters);
                permute_from_public_parameters(lane, &mut expected);
                assert_eq!(permuted, expected, "lane {lane}, {state:?}");
            }
        }
    }

    #[test]
    fn lazy_steps_stay_congruent_at_carry_and_borrow_boundaries() {
        let modulus = u128::from(FIELD_MODULUS);
        let words = [
            0,
            1,
            WORD_CARRY_V1,
            WORD_CARRY_V1 + 1,
            FIELD_MODULUS - 1,
            FIELD_MODULUS,
            FIELD_MODULUS + 1,
            u64::MAX,
        ];
        for left in words {
            assert_eq!(
                u128::from(canonical_word_v1(left)),
                u128::from(left) % modulus
            );
            for right in words {
                let wide = u128::from(left) << 64 | u128::from(right);
                assert_eq!(
                    u128::from(reduce_wide_lazy_v1(wide)) % modulus,
                    wide % modulus
                );
                if right < FIELD_MODULUS {
                    assert_eq!(
                        u128::from(add_constant_lazy_v1(left, right)) % modulus,
                        (u128::from(left) + u128::from(right)) % modulus
                    );
                }
                for third in words {
                    let row = [left, right, third];
                    let state = [u64::MAX, right, left];
                    let expected = row.iter().zip(&state).fold(0, |sum, (a, b)| {
                        (sum + u128::from(*a) * u128::from(*b) % modulus) % modulus
                    });
                    assert_eq!(
                        u128::from(mds_row_lazy_v1(&row, &state)) % modulus,
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn wide_reduction_matches_modulo_at_limb_and_modulus_boundaries() {
        let modulus = u128::from(FIELD_MODULUS);
        let low_words = [
            0,
            1,
            (1_u64 << 32) - 1,
            1_u64 << 32,
            FIELD_MODULUS - 1,
            FIELD_MODULUS,
            u64::MAX,
        ];
        let high_limbs = [0_u32, 1, u32::MAX - 1, u32::MAX];
        for low in low_words {
            for high_low in high_limbs {
                for high_high in high_limbs {
                    let value = u128::from(low)
                        | (u128::from(high_low) << 64)
                        | (u128::from(high_high) << 96);
                    assert_eq!(
                        u128::from(reduce_wide_v1(value)),
                        value % modulus,
                        "limb boundary {value:#034x}"
                    );
                }
            }
        }
        for multiplier in [
            1,
            2,
            FIELD_MODULUS - 1,
            FIELD_MODULUS,
            FIELD_MODULUS + 1,
            u64::MAX,
        ] {
            let multiple = modulus * u128::from(multiplier);
            for value in [multiple - 1, multiple, multiple + 1] {
                assert_eq!(
                    u128::from(reduce_wide_v1(value)),
                    value % modulus,
                    "modulus boundary {value:#034x}"
                );
            }
        }
    }

    #[test]
    fn wide_reduction_matches_modulo_for_full_width_inputs() {
        // Deterministic xorshift samples exercise both halves of the entire u128
        // input domain, independent of the canonical field multiplication path.
        let mut value = 0x6a09_e667_f3bc_c908_bb67_ae85_84ca_a73b_u128;
        for _ in 0..65_536 {
            value ^= value << 13;
            value ^= value >> 7;
            value ^= value << 17;
            assert_eq!(
                u128::from(reduce_wide_v1(value)),
                value % u128::from(FIELD_MODULUS),
                "full-width input {value:#034x}"
            );
        }
    }

    #[test]
    fn multiplication_matches_modulo_for_canonical_boundaries() {
        let values = [
            0,
            1,
            2,
            (1_u64 << 32) - 1,
            1_u64 << 32,
            FIELD_MODULUS / 2,
            FIELD_MODULUS - 2,
            FIELD_MODULUS - 1,
        ];
        for left in values {
            for right in values {
                let product = u128::from(left) * u128::from(right);
                assert_eq!(
                    u128::from(multiply_v1(left, right)),
                    product % u128::from(FIELD_MODULUS)
                );
            }
        }
    }

    fn domain() -> GoldilocksDigestDomainV1<'static> {
        GoldilocksDigestDomainV1 {
            catalog: b"iroha-privacy-exact12-v1",
            protocol: b"test-protocol-v1",
            profile: b"stark-fri-poseidon-x7-goldilocks-6x64-v1",
            role: b"trace-merkle",
            phase: b"leaf",
            level: 0,
            index: 7,
            counter: 0,
        }
    }

    fn patterned_bytes(length: usize) -> Vec<u8> {
        (0..length)
            .map(|index| {
                let mixed = index.wrapping_mul(73).wrapping_add(length.wrapping_mul(19)) ^ 0xa5;
                u8::try_from(mixed & 0xff).expect("pattern byte is masked to eight bits")
            })
            .collect()
    }

    fn one_shot_with_final_field(
        digest_domain: GoldilocksDigestDomainV1<'_>,
        prefix_fields: &[&[u8]],
        final_field: &[u8],
    ) -> GoldilocksDigest384V1 {
        let mut fields = Vec::with_capacity(prefix_fields.len() + 1);
        fields.extend_from_slice(prefix_fields);
        fields.push(final_field);
        hash_bytes_384_v1(digest_domain, &fields).expect("test fields fit the framing ceiling")
    }

    /// The permutation in plain modular arithmetic, from the public parameters alone.
    fn permute_from_public_parameters(lane: usize, state: &mut [u64; STATE_WIDTH]) {
        let modulus = u128::from(FIELD_MODULUS);
        let mut words = state.map(u128::from);
        for round in 0..GOLDILOCKS_DIGEST384_ROUNDS_V1 {
            let constants = goldilocks_digest384_lane_round_constants_v1(lane, round)
                .expect("canonical lane and round");
            for (word, constant) in words.iter_mut().zip(constants) {
                *word = (*word + u128::from(constant)) % modulus;
            }
            let full =
                !(FULL_ROUNDS_HALF_V1..FULL_ROUNDS_HALF_V1 + PARTIAL_ROUNDS_V1).contains(&round);
            for word in words.iter_mut().take(if full { STATE_WIDTH } else { 1 }) {
                let value = *word;
                for _ in 1..7 {
                    *word = *word * value % modulus;
                }
            }
            words = core::array::from_fn(|row| {
                (0..STATE_WIDTH).fold(0, |sum, column| {
                    (sum + u128::from(MDS[row][column]) * words[column] % modulus) % modulus
                })
            });
        }
        *state = words.map(|word| u64::try_from(word).expect("canonical field word"));
    }

    #[test]
    fn length_only_frame_geometry_matches_real_frames_across_boundaries() {
        for length in [0, 1, 6, 7, 8, 13, 14, 15, 48, 63, 64, 65, 4448] {
            let payload = patterned_bytes(length);
            let domain_bytes = patterned_bytes(length % 16);
            let mut changed_domain = domain();
            changed_domain.catalog = &domain_bytes;
            changed_domain.role = &domain_bytes;
            changed_domain.phase = &domain_bytes;
            changed_domain.level = u64::MAX;
            changed_domain.index = u64::MAX;
            changed_domain.counter = u64::MAX;
            for digest_domain in [domain(), changed_domain] {
                for fields in [
                    vec![],
                    vec![payload.as_slice()],
                    vec![b"".as_slice(), b"1234567", payload.as_slice()],
                ] {
                    let lengths: Vec<_> = fields.iter().map(|field| field.len()).collect();
                    let frame = GoldilocksDigest384FrameV1::new(digest_domain, &fields).unwrap();
                    let predicted = GoldilocksDigest384FrameV1::word_count_for_field_lengths_v1(
                        digest_domain,
                        &lengths,
                    )
                    .unwrap();
                    assert_eq!(predicted, frame.word_count());
                    assert_eq!(predicted % RATE, 0);
                    let mut words = vec![0; predicted];
                    assert!(frame.write_lane_words(0, &mut words));
                    assert_eq!(words[frame.lane_word_index()], 0);
                }
            }
        }
    }

    #[test]
    fn length_only_frame_geometry_preserves_limits_without_allocating_payloads() {
        assert!(
            GoldilocksDigest384FrameV1::word_count_for_field_lengths_v1(
                domain(),
                &[MAX_FRAMED_FIELD_BYTES_V1],
            )
            .is_some()
        );
        if let Some(over_limit) = MAX_FRAMED_FIELD_BYTES_V1.checked_add(1) {
            assert_eq!(
                GoldilocksDigest384FrameV1::word_count_for_field_lengths_v1(
                    domain(),
                    &[over_limit],
                ),
                None
            );
            assert_eq!(
                canonical_frame_geometry_v1(domain(), over_limit, core::iter::empty()),
                None
            );
        }
    }

    #[test]
    fn prepared_frames_match_streaming_and_lane_parameter_replay() {
        for length in (0..=16).chain([27, 28, 29, 48, 63, 64, 65]) {
            let payload = patterned_bytes(length);
            let prefix_fields: [&[u8]; 2] = [b"", b"1234567"];
            let fields: [&[u8]; 3] = [prefix_fields[0], prefix_fields[1], &payload];
            let mut digest_domain = domain();
            digest_domain.level = u64::MAX;
            digest_domain.index = FIELD_MODULUS;
            digest_domain.counter = 1 << 63;
            let frame = GoldilocksDigest384FrameV1::new(digest_domain, &fields).unwrap();
            let mut stream = GoldilocksDigest384LastFieldStreamV1::new(
                digest_domain,
                &prefix_fields,
                payload.len(),
            )
            .unwrap();
            stream.update(&payload).unwrap();
            let expected = stream.finalize().unwrap();
            assert_eq!(frame.hash(), expected, "payload length {length}");
            assert_eq!(frame.word_count() % RATE, 0);
            let mut common = vec![0; frame.word_count()];
            assert!(frame.write_lane_words(0, &mut common));
            assert_eq!(common[frame.lane_word_index()], 0);
            for lane in 0..GOLDILOCKS_DIGEST384_LANES_V1 {
                let mut lane_words = vec![0; frame.word_count()];
                assert!(frame.write_lane_words(lane, &mut lane_words));
                common[frame.lane_word_index()] = u64::try_from(lane).unwrap();
                assert_eq!(lane_words, common, "exact one-word lane substitution");
                assert!(lane_words.iter().all(|word| *word < FIELD_MODULUS));
                let mut state = goldilocks_digest384_lane_initial_state_v1(lane).unwrap();
                for block in lane_words.as_chunks::<RATE>().0 {
                    for (word, input) in state.iter_mut().zip(block) {
                        *word = add_v1(*word, *input);
                    }
                    permute_from_public_parameters(lane, &mut state);
                }
                assert_eq!(state[0], expected.words()[lane]);
            }
        }
    }

    #[test]
    fn prepared_frame_rejects_invalid_output_atomically_and_redacts_payload() {
        let fields: [&[u8]; 1] = [b"private witness bytes"];
        let frame = GoldilocksDigest384FrameV1::new(domain(), &fields).unwrap();
        for length in [0, frame.word_count() - 1, frame.word_count() + 1] {
            let mut output = vec![u64::MAX; length];
            assert!(!frame.write_lane_words(0, &mut output));
            assert!(output.iter().all(|word| *word == u64::MAX));
        }
        for lane in [GOLDILOCKS_DIGEST384_LANES_V1, usize::MAX] {
            let mut output = vec![u64::MAX; frame.word_count()];
            assert!(!frame.write_lane_words(lane, &mut output));
            assert!(output.iter().all(|word| *word == u64::MAX));
        }
        assert_eq!(
            format!("{frame:?}"),
            format!(
                "GoldilocksDigest384FrameV1 {{ field_count: 1, word_count: {}, .. }}",
                frame.word_count()
            )
        );
        assert_ne!(
            GoldilocksDigest384FrameV1::new(domain(), &[])
                .unwrap()
                .hash(),
            GoldilocksDigest384FrameV1::new(domain(), &[b""])
                .unwrap()
                .hash(),
            "an absent field and one empty field are distinct frames"
        );
    }

    #[test]
    fn framed_word_counts_preserve_exact_32_bit_field_limit() {
        assert_eq!(framed_byte_word_count_v1(0), Some(3));
        assert_eq!(framed_byte_word_count_v1(6), Some(3));
        assert_eq!(framed_byte_word_count_v1(7), Some(4));
        assert_eq!(framed_byte_word_count_v1(8), Some(4));
        assert_eq!(
            framed_byte_word_count_v1(MAX_FRAMED_FIELD_BYTES_V1),
            Some(MAX_FRAMED_FIELD_BYTES_V1 / 7 + 3)
        );
        if let Some(over_limit) = MAX_FRAMED_FIELD_BYTES_V1.checked_add(1) {
            assert_eq!(framed_byte_word_count_v1(over_limit), None);
        }
    }

    #[test]
    fn prepared_frame_matches_independent_python_framing_kat() {
        let fields: [&[u8]; 1] = [b"payload"];
        let frame = GoldilocksDigest384FrameV1::new(domain(), &fields).unwrap();
        assert_eq!(frame.word_count(), 58);
        assert_eq!(frame.lane_word_index(), 49);
        let mut words = vec![0; frame.word_count()];
        assert!(frame.write_lane_words(0, &mut words));
        let bytes = words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        // Independently framed with Python integers and hashlib.sha3_256.
        // SHA3 identifies these frame bytes; it is not a STARK commitment.
        assert_eq!(
            sha3_256_v1(&[&bytes]),
            [
                0xac, 0xaf, 0x7b, 0x7d, 0x92, 0x7a, 0xab, 0x8e, 0x24, 0xda, 0x3a, 0x9f, 0x8e, 0xa8,
                0xbd, 0x50, 0x2a, 0xbf, 0x2b, 0xa8, 0x58, 0xe1, 0x7f, 0xe9, 0x2e, 0xdd, 0xc4, 0x2d,
                0xbe, 0x7a, 0x95, 0x32,
            ]
        );
    }

    #[test]
    fn stream_and_prefix_owners_erase_on_success_error_and_unwind() {
        STREAM_ERASURES_V1.with(|observed| observed.set((0, 0)));
        PREFIX_ERASURES_V1.with(|observed| observed.set((0, 0)));
        let mut stream =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &[b"private"], 8).unwrap();
        stream.update(b"secret").unwrap();
        let prefix = stream.lane_prefix_v1(0).unwrap();
        assert!(prefix.state().iter().any(|word| *word != 0));
        drop(prefix.clone());
        drop(prefix);
        assert!(stream.clone().finalize().is_err());
        assert!(stream.update(b"too long").is_err());
        let unfinished = stream.clone();
        stream.update(b"!!").unwrap();
        assert_eq!(
            stream.finalize().unwrap(),
            hash_bytes_384_v1(domain(), &[b"private", b"secret!!"]).unwrap()
        );
        let unwind = std::panic::catch_unwind(move || {
            let _stream = unfinished;
            panic!("test stream cleanup");
        });
        assert!(unwind.is_err());
        assert_eq!(STREAM_ERASURES_V1.with(core::cell::Cell::get), (3, 0));
        assert_eq!(PREFIX_ERASURES_V1.with(core::cell::Cell::get), (2, 0));
    }

    #[test]
    fn stream_and_air_prefix_diagnostics_hide_buffered_witnesses() {
        let mut stream =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &[b"private prefix"], 14).unwrap();
        stream.update(b"secret").unwrap();
        assert_eq!(
            stream.byte_chunk[..6],
            *b"secret",
            "the diagnostic regression covers an actual buffered private chunk"
        );
        assert_eq!(
            format!("{stream:?}"),
            "GoldilocksDigest384LastFieldStreamV1 { expected_len: 14, received_len: 6, .. }"
        );
        for lane in 0..GOLDILOCKS_DIGEST384_LANES_V1 {
            let prefix = stream.lane_prefix_v1(lane).unwrap();
            assert_eq!(
                format!("{prefix:?}"),
                format!(
                    "GoldilocksDigest384LanePrefixV1 {{ next_rate_position: {}, .. }}",
                    prefix.next_rate_position()
                )
            );
        }
    }

    #[test]
    fn public_air_accessors_reconstruct_the_canonical_stream_digest() {
        let prefix_fields: [&[u8]; 2] = [b"public-prefix", b"second-prefix"];
        let payload = patterned_bytes(64);
        let stream =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, payload.len())
                .expect("bounded typed prefix");
        let expected = one_shot_with_final_field(domain(), &prefix_fields, &payload);

        let mut final_words = payload
            .as_chunks::<7>()
            .0
            .iter()
            .map(|chunk| {
                let mut word = [0_u8; 8];
                word[..7].copy_from_slice(chunk);
                u64::from_le_bytes(word)
            })
            .collect::<Vec<_>>();
        let remainder = payload.as_chunks::<7>().1;
        let mut terminal = [0_u8; 8];
        terminal[..remainder.len()].copy_from_slice(remainder);
        terminal[remainder.len()] = 1;
        final_words.push(u64::from_le_bytes(terminal));
        final_words.push(1);

        for lane in 0..GOLDILOCKS_DIGEST384_LANES_V1 {
            assert_eq!(
                goldilocks_digest384_lane_initial_state_v1(lane),
                Some(lane_parameters_v1()[lane].initial_state)
            );
            let prefix = stream.lane_prefix_v1(lane).expect("canonical lane");
            let mut state = Zeroizing::new(*prefix.state());
            let mut position = prefix.next_rate_position();
            for word in &final_words {
                state[position] = add_v1(state[position], *word);
                position += 1;
                if position == RATE {
                    permute_from_public_parameters(lane, &mut state);
                    position = 0;
                }
            }
            if position != 0 {
                permute_from_public_parameters(lane, &mut state);
            }
            assert_eq!(state[0], expected.words()[lane]);
        }

        assert!(
            goldilocks_digest384_lane_initial_state_v1(GOLDILOCKS_DIGEST384_LANES_V1).is_none()
        );
        assert!(
            goldilocks_digest384_lane_round_constants_v1(0, GOLDILOCKS_DIGEST384_ROUNDS_V1)
                .is_none()
        );
        assert!(
            stream
                .lane_prefix_v1(GOLDILOCKS_DIGEST384_LANES_V1)
                .is_none()
        );
    }

    #[test]
    fn internal_keccak_matches_empty_string_kats() {
        assert_eq!(
            sha3_256_v1(&[b""]),
            [
                0xa7, 0xff, 0xc6, 0xf8, 0xbf, 0x1e, 0xd7, 0x66, 0x51, 0xc1, 0x47, 0x56, 0xa0, 0x61,
                0xd6, 0x62, 0xf5, 0x80, 0xff, 0x4d, 0xe4, 0x3b, 0x49, 0xfa, 0x82, 0xd8, 0x0a, 0x4b,
                0x80, 0xf8, 0x43, 0x4a,
            ]
        );
        let mut shake = shake256_reader_v1(&[b""]);
        let mut output = [0_u8; 32];
        shake.read(&mut output);
        assert_eq!(
            output,
            [
                0x46, 0xb9, 0xdd, 0x2b, 0x0b, 0xa8, 0x8d, 0x13, 0x23, 0x3b, 0x3f, 0xeb, 0x74, 0x3e,
                0xeb, 0x24, 0x3f, 0xcd, 0x52, 0xea, 0x62, 0xb8, 0x1b, 0x82, 0xb5, 0x0c, 0x27, 0x64,
                0x6e, 0xd5, 0x76, 0x2f,
            ]
        );
    }

    #[test]
    fn digest_wire_rejects_noncanonical_words() {
        assert!(GoldilocksDigest384V1::new([0; 6]).is_some());
        let mut invalid = [0_u64; 6];
        invalid[4] = FIELD_MODULUS;
        assert!(GoldilocksDigest384V1::new(invalid).is_none());
        let mut bytes = [0_u8; 48];
        bytes[16..24].copy_from_slice(&FIELD_MODULUS.to_le_bytes());
        assert!(GoldilocksDigest384V1::from_le_bytes(bytes).is_none());
    }

    #[test]
    fn generated_parameters_are_canonical_and_independent() {
        let parameters = lane_parameters_v1();
        for lane in parameters {
            assert!(lane.initial_state.iter().all(|word| *word < FIELD_MODULUS));
            assert!(
                lane.round_constants
                    .iter()
                    .flatten()
                    .all(|word| *word < FIELD_MODULUS)
            );
        }
        for left in 0..parameters.len() {
            for right in left + 1..parameters.len() {
                assert_ne!(
                    parameters[left].initial_state,
                    parameters[right].initial_state
                );
                assert_ne!(
                    parameters[left].round_constants,
                    parameters[right].round_constants
                );
            }
        }
    }

    #[test]
    fn parameter_asset_digest_is_pinned() {
        assert_eq!(
            parameter_asset_sha3_256_v1(),
            GOLDILOCKS_DIGEST384_PARAMETER_SHA3_256_V1
        );
    }

    #[test]
    fn byte_field_boundaries_are_unambiguous() {
        let split = hash_bytes_384_v1(domain(), &[b"abc", b"def"]).unwrap();
        let joined = hash_bytes_384_v1(domain(), &[b"abcdef"]).unwrap();
        let trailing_zero = hash_bytes_384_v1(domain(), &[b"abcdef\0"]).unwrap();
        assert_ne!(split, joined);
        assert_ne!(joined, trailing_zero);
    }

    #[test]
    fn last_field_stream_matches_one_shot_at_every_boundary_split() {
        let prefix_fields: [&[u8]; 3] = [b"", b"12345678901234", b"fixed-prefix"];
        // These cover both sides of every seven-byte packing boundary and
        // repeated two-element Poseidon rate boundaries.
        let lengths = [
            0, 1, 2, 5, 6, 7, 8, 9, 12, 13, 14, 15, 16, 20, 21, 22, 27, 28, 29, 41, 42, 43, 55, 56,
            57,
        ];
        for length in lengths {
            let final_field = patterned_bytes(length);
            let expected = one_shot_with_final_field(domain(), &prefix_fields, &final_field);
            for split in 0..=length {
                let mut stream =
                    GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, length)
                        .unwrap();
                stream.update(&final_field[..split]).unwrap();
                stream.update(&final_field[split..]).unwrap();
                assert_eq!(
                    stream.finalize().unwrap().to_le_bytes(),
                    expected.to_le_bytes(),
                    "length {length}, split {split}"
                );
            }
        }
    }

    #[test]
    fn last_field_stream_matches_deterministic_multisplit_patterns() {
        let prefix_fields: [&[u8]; 2] = [b"prefix-a", b"prefix-b-with-rate-shift"];
        for length in (0..=32).chain([47, 48, 49, 63, 64, 65, 97, 98, 99]) {
            let final_field = patterned_bytes(length);
            let expected = one_shot_with_final_field(domain(), &prefix_fields, &final_field);
            for seed in 0..8_u64 {
                let mut stream =
                    GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, length)
                        .unwrap();
                stream.update(&[]).unwrap();
                let mut state = seed
                    ^ u64::try_from(length)
                        .expect("small test length fits u64")
                        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let mut offset = 0;
                while offset < length {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let chunk_len = usize::try_from((state >> 32) % 17 + 1)
                        .expect("bounded test chunk length fits usize")
                        .min(length - offset);
                    stream
                        .update(&final_field[offset..offset + chunk_len])
                        .unwrap();
                    offset += chunk_len;
                }
                assert_eq!(
                    stream.finalize().unwrap().to_le_bytes(),
                    expected.to_le_bytes(),
                    "length {length}, deterministic split seed {seed}"
                );
            }
        }
    }

    #[test]
    fn last_field_stream_clone_preserves_and_can_fork_state() {
        let prefix_fields: [&[u8]; 1] = [b"clone-prefix"];
        let common = b"common-";
        let final_a = b"common-alpha-tail";
        let final_b = b"common-bravo-tail";
        assert_eq!(final_a.len(), final_b.len());

        let mut original =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, final_a.len())
                .unwrap();
        assert_eq!(original.expected_len(), final_a.len());
        original.update(common).unwrap();
        assert_eq!(original.received_len(), common.len());
        assert_eq!(original.remaining_len(), final_a.len() - common.len());
        let mut fork = Clone::clone(&original);
        original.update(&final_a[common.len()..]).unwrap();
        fork.update(&final_b[common.len()..]).unwrap();

        let digest_a = original.finalize().unwrap();
        let digest_b = fork.finalize().unwrap();
        assert_eq!(
            digest_a,
            one_shot_with_final_field(domain(), &prefix_fields, final_a)
        );
        assert_eq!(
            digest_b,
            one_shot_with_final_field(domain(), &prefix_fields, final_b)
        );
        assert_ne!(digest_a, digest_b);
    }

    #[test]
    fn last_field_stream_rejects_overrun_atomically_and_underrun() {
        let prefix_fields: [&[u8]; 1] = [b"length-prefix"];
        let mut stream =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, 3).unwrap();
        assert_eq!(
            stream.update(b"four"),
            Err(GoldilocksDigest384LastFieldStreamErrorV1::InputOverrun {
                expected: 3,
                received: 0,
                additional: 4,
            })
        );
        assert_eq!(stream.received_len(), 0);
        stream.update(b"ab").unwrap();
        assert_eq!(
            stream.update(b"cd"),
            Err(GoldilocksDigest384LastFieldStreamErrorV1::InputOverrun {
                expected: 3,
                received: 2,
                additional: 2,
            })
        );
        assert_eq!(stream.received_len(), 2);
        assert_eq!(
            Clone::clone(&stream).finalize(),
            Err(GoldilocksDigest384LastFieldStreamErrorV1::InputUnderrun {
                expected: 3,
                received: 2,
            })
        );
        stream.update(b"c").unwrap();
        assert_eq!(
            stream.finalize().unwrap(),
            one_shot_with_final_field(domain(), &prefix_fields, b"abc")
        );
    }

    #[test]
    fn last_field_stream_accepts_an_exact_empty_final_field() {
        let prefix_fields: [&[u8]; 0] = [];
        let stream =
            GoldilocksDigest384LastFieldStreamV1::new(domain(), &prefix_fields, 0).unwrap();
        assert_eq!(stream.expected_len(), 0);
        assert_eq!(stream.remaining_len(), 0);
        assert_eq!(
            stream.finalize().unwrap(),
            one_shot_with_final_field(domain(), &prefix_fields, b"")
        );
    }

    #[test]
    fn last_field_stream_rejects_lengths_above_the_framing_ceiling() {
        if let Some(too_long) = MAX_FRAMED_FIELD_BYTES_V1.checked_add(1) {
            assert_eq!(
                GoldilocksDigest384LastFieldStreamV1::new(domain(), &[], too_long).unwrap_err(),
                GoldilocksDigest384LastFieldStreamErrorV1::FramingLimitExceeded
            );
        }
    }

    #[test]
    fn last_field_stream_binds_every_typed_domain_coordinate() {
        let prefix_fields: [&[u8]; 1] = [b"domain-prefix"];
        let payload = b"domain-payload";
        let digest_for = |digest_domain| {
            let mut stream = GoldilocksDigest384LastFieldStreamV1::new(
                digest_domain,
                &prefix_fields,
                payload.len(),
            )
            .unwrap();
            stream.update(payload).unwrap();
            stream.finalize().unwrap()
        };
        let original = digest_for(domain());
        let variants = [
            GoldilocksDigestDomainV1 {
                catalog: b"other-catalog-v1",
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                protocol: b"other-protocol-v1",
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                profile: b"other-profile-v1",
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                role: b"other-role-v1",
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                phase: b"other-phase-v1",
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                level: 1,
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                index: 8,
                ..domain()
            },
            GoldilocksDigestDomainV1 {
                counter: 1,
                ..domain()
            },
        ];
        for variant in variants {
            assert_ne!(original, digest_for(variant));
        }
    }

    #[test]
    fn every_typed_domain_coordinate_is_binding() {
        let original = hash_bytes_384_v1(domain(), &[b"payload"]).unwrap();
        let mut changed = domain();
        changed.protocol = b"other-protocol-v1";
        assert_ne!(original, hash_bytes_384_v1(changed, &[b"payload"]).unwrap());
        changed = domain();
        changed.level = 1;
        assert_ne!(original, hash_bytes_384_v1(changed, &[b"payload"]).unwrap());
        changed = domain();
        changed.index = 8;
        assert_ne!(original, hash_bytes_384_v1(changed, &[b"payload"]).unwrap());
        changed = domain();
        changed.counter = 1;
        assert_ne!(original, hash_bytes_384_v1(changed, &[b"payload"]).unwrap());
    }

    #[test]
    fn digest_has_six_independent_canonical_outputs() {
        let digest = hash_bytes_384_v1(domain(), &[b"payload"]).unwrap();
        let words = digest.words();
        assert_eq!(
            words,
            [
                0x0a08_4d27_65a9_990b,
                0xd59f_602c_37b6_9e1b,
                0xde9b_b335_7209_fa18,
                0x3faf_16ba_65a6_7ba3,
                0xe68c_cc7d_9933_b79d,
                0xcad6_6b94_7931_4d52,
            ]
        );
        assert!(words.iter().all(|word| *word < FIELD_MODULUS));
        for left in 0..words.len() {
            for right in left + 1..words.len() {
                assert_ne!(words[left], words[right]);
            }
        }
        assert_eq!(
            GoldilocksDigest384V1::from_le_bytes(digest.to_le_bytes()),
            Some(digest)
        );
    }
}

#[cfg(test)]
mod grinding_prefix_tests {
    use super::*;

    #[test]
    fn bounded_grinding_predicate_matches_full_digest_at_all_targets() {
        let mut passing_nonzero = 0;
        let mut failing = 0;
        for (ordinal, length) in [0, 1, 6, 7, 8, 13, 14, 48, 952, 4448]
            .into_iter()
            .enumerate()
        {
            let payload: Vec<u8> = (0..length)
                .map(|i| u8::try_from((i * 73 + length) % 256).expect("fixture byte modulo 256"))
                .collect();
            let fields: &[&[u8]] = &[b"", &payload];
            let frame = GoldilocksDigest384FrameV1::new(
                GoldilocksDigestDomainV1 {
                    catalog: b"iroha-privacy-exact12-v1",
                    protocol: b"test-protocol-v1",
                    profile: b"stark-fri-poseidon-x7-goldilocks-6x64-v1",
                    role: b"iroha:privacy:transparent-stark:grinding:v1",
                    phase: b"proof-of-work-nonce",
                    level: 0,
                    index: ordinal as u64,
                    counter: 0,
                },
                fields,
            )
            .unwrap();
            let digest = frame.hash().to_le_bytes();
            let mut bits = 0;
            for byte in digest {
                bits += byte.leading_zeros();
                if byte != 0 {
                    break;
                }
            }
            for target in 0..=63 {
                let expected = bits >= u32::from(target);
                assert_eq!(frame.matches_leading_zero_bits_v1(target), Some(expected));
                passing_nonzero += usize::from(expected && target > 0);
                failing += usize::from(!expected);
            }
            for target in 64..=255 {
                assert_eq!(frame.matches_leading_zero_bits_v1(target), None);
            }
        }
        assert!(passing_nonzero > 0 && failing > 0);
    }
}

#[cfg(test)]
mod indexed_predicate_tests {
    #[test]
    fn indexed_staging_is_exact_and_invalid_lengths_do_not_write() {
        use super::*;
        let domain = GoldilocksDigestDomainV1 {
            catalog: b"catalog",
            protocol: b"protocol",
            profile: b"profile",
            role: b"grinding",
            phase: b"nonce",
            level: 0,
            index: 0,
            counter: 7,
        };
        let fields: &[&[u8]] = &[b"public seed"];
        let frame = GoldilocksDigest384FrameV1::new(domain, fields).unwrap();
        let cached = frame.indexed_predicate_v1();
        let mut words = vec![0; cached.staged_word_count_v1().unwrap()];
        assert!(cached.write_staged_words_v1(&mut words));
        let mut complete = vec![0; frame.word_count()];
        assert!(frame.write_lane_words(0, &mut complete));
        let prefix = complete.len() - usize::try_from(words[4]).expect("fixture suffix length");
        assert_eq!(prefix % RATE, 0);
        assert_eq!(&words[..3], &cached.prefix_state);
        assert_eq!(&words[5..], &complete[prefix..]);
        assert_eq!(
            usize::try_from(words[3]).expect("fixture index offset") + prefix,
            frame.lane_word_index() - 8
        );
        let mut invalid = vec![0x1234; words.len() - 1];
        assert!(!cached.write_staged_words_v1(&mut invalid));
        assert!(invalid.iter().all(|word| *word == 0x1234));
    }
    use super::*;
    #[test]
    fn indexed_prefix_matches_full_digest_at_byte_and_rate_boundaries() {
        for role_len in [1, 6, 7, 8, 13, 14, 15, 41] {
            let role = vec![b'x'; role_len];
            let seed = [0x91; 48];
            let fields: &[&[u8]] = &[&seed];
            let mut domain = GoldilocksDigestDomainV1 {
                catalog: b"test-catalog",
                protocol: b"test-protocol",
                profile: b"test-profile",
                role: &role,
                phase: b"proof-of-work-nonce",
                level: 19,
                index: 0,
                counter: 23,
            };
            let frame = GoldilocksDigest384FrameV1::new(domain, fields).unwrap();
            let cached = frame.indexed_predicate_v1();
            for index in [
                0,
                1,
                127,
                128,
                255,
                256,
                65535,
                65536,
                (1 << 56) - 1,
                1 << 56,
                u64::MAX,
            ] {
                domain.index = index;
                let reference = GoldilocksDigest384FrameV1::new(domain, fields)
                    .unwrap()
                    .hash();
                assert_eq!(cached.first_coordinate_v1(index), reference.words()[0]);
                for target in 0..=63 {
                    let expected =
                        reference.words()[0].swap_bytes().leading_zeros() >= u32::from(target);
                    assert_eq!(cached.matches_index_v1(index, target), Some(expected));
                }
                for target in [64, 255] {
                    assert_eq!(cached.matches_index_v1(index, target), None);
                }
            }
        }
    }
}
