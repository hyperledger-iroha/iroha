//! Deterministic Poseidon helpers shared across IVM and host components.
//!
//! The canonical owner uses the H.2-selected original Poseidon permutations:
//! width three has 8 full/57 partial rounds; width six has 8 full/60 partial rounds.
//! Complete parameters match circomlibjs v0.1.7. The fixed-arity sponge mode is
//! Iroha-owned: capacity coordinate zero contains `arity * 2^64`, inputs are added
//! to rate coordinates, and coordinate one is returned. Six inputs require two
//! rate-five blocks. The separate variable-length byte/word sponge retains its
//! delimiter, padding and coordinate convention with the selected width-three table.
//! TODO(F.5): implement and qualify the actual BN254 constrained consumer;
//! native helpers do not establish a constrained Halo2 relation. Low-64-bit
//! opcode results are not commitments; commitment consumers use full field bytes.
//!
//! Parameter consumers select an explicit state width:
//! ```
//! use iroha_zkp_poseidon::poseidon::{
//!     Bn254PoseidonParams, bn254_poseidon_params_width3, bn254_poseidon_params_width6,
//! };
//! let width3: Bn254PoseidonParams<3, 65> = bn254_poseidon_params_width3();
//! let width6: Bn254PoseidonParams<6, 68> = bn254_poseidon_params_width6();
//! assert_eq!(width3.round_constants.len(), 65);
//! assert_eq!(width6.round_constants.len(), 68);
//! ```
//!
//! Misnamed algorithm exports are removed in the first release:
//! ```compile_fail
//! use iroha_zkp_poseidon::poseidon::Poseidon2Params;
//! ```
//! ```compile_fail
//! use iroha_zkp_poseidon::poseidon::poseidon2_params_width3;
//! ```
//! ```compile_fail
//! use iroha_zkp_poseidon::poseidon::poseidon2_params_width6;
//! ```
#[cfg(test)]
use halo2curves::ff::Field;
use halo2curves::{bn256::Fr, ff::PrimeField};
use std::sync::OnceLock;
#[path = "poseidon/bn254_limbs.rs"]
mod bn254_limbs;
#[path = "poseidon/bn254_v1.rs"]
mod bn254_v1;
#[cfg(test)]
#[path = "poseidon/bn254_v1_reference_vectors_tests.rs"]
mod bn254_v1_reference_vectors_tests;
#[cfg(test)]
#[path = "poseidon/bn254_v1_tests.rs"]
mod bn254_v1_tests;
#[path = "poseidon/sparse_width3.rs"]
mod sparse_width3;
use bn254_limbs::{Fe, WeightedRow};
use std::io::{self, Write};
const FULL_ROUNDS: usize = 8;
const FULL_ROUNDS_HALF: usize = FULL_ROUNDS / 2;
/// Partial rounds of the selected width-three permutation.
pub const WIDTH3_PARTIAL_ROUNDS: usize = 57;
/// Partial rounds of the selected width-six permutation.
pub const WIDTH6_PARTIAL_ROUNDS: usize = 60;
/// Total rounds of the selected width-three permutation.
pub const WIDTH3_ROUNDS: usize = FULL_ROUNDS + WIDTH3_PARTIAL_ROUNDS;
/// Total rounds of the selected width-six permutation.
pub const WIDTH6_ROUNDS: usize = FULL_ROUNDS + WIDTH6_PARTIAL_ROUNDS;
type PoseidonConstants<const W: usize, const R: usize> = ([[Fr; W]; R], [[Fr; W]; W]);
/// Original BN254 Poseidon round constants and dense MDS, in canonical field bytes.
#[derive(Debug, Clone)]
pub struct Bn254PoseidonParams<const W: usize, const R: usize> {
    /// Round constants for the width.
    pub round_constants: [[[u8; 32]; W]; R],
    /// MDS matrix entries for the width.
    pub mds: [[[u8; 32]; W]; W],
}
#[inline(always)]
fn sbox(x: Fr) -> Fr {
    let x2 = x.square();
    let x4 = x2.square();
    x4 * x
}
#[cfg(test)]
fn apply_mds3(state: &mut [Fr; 3], mds: &[[Fr; 3]; 3]) {
    let s0 = state[0];
    let s1 = state[1];
    let s2 = state[2];
    let [m00, m01, m02] = mds[0];
    let [m10, m11, m12] = mds[1];
    let [m20, m21, m22] = mds[2];
    *state = [
        m00 * s0 + m01 * s1 + m02 * s2,
        m10 * s0 + m11 * s1 + m12 * s2,
        m20 * s0 + m21 * s1 + m22 * s2,
    ];
}
// Share the three full-width S-boxes and MDS across both round groups
// and the packed-word absorb and finish loops.
#[inline(never)]
fn full_round3(state: &mut [Fe; 3], rc: &[Fe; 3], mds: &[WeightedRow<3>; 3]) {
    // Feed the full residues directly into the limb-weighted MDS. The
    // three S-box outputs need no separate modular subtraction.
    let mixed = [
        state[0].add(rc[0]).pow5_words(),
        state[1].add(rc[1]).pow5_words(),
        state[2].add(rc[2]).pow5_words(),
    ];
    *state = mds.each_ref().map(|row| row.dot_words(mixed));
}
// Use the fixed four-limb constructor: generic integer conversion in the
// selected field implementation collects its limbs into a temporary Vec.
#[inline(always)]
fn fr_from_u64(value: u64) -> Fr {
    Fr::from_raw([value, 0, 0, 0])
}
#[inline(always)]
fn word_from_le_bytes(bytes: &[u8]) -> Fe {
    debug_assert!(bytes.len() >= 8);
    Fe::from_u64(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}
#[inline(always)]
fn partial_u64_from_le_bytes(bytes: &[u8; 8], len: usize) -> u64 {
    debug_assert!(len <= bytes.len());
    let word = u64::from_le_bytes(*bytes);
    match len {
        0 => 0,
        8 => word,
        _ => word & ((1u64 << (len * 8)) - 1),
    }
}
#[inline(always)]
fn partial_u64_from_le_slice(bytes: &[u8]) -> u64 {
    debug_assert!(bytes.len() < 8);
    match bytes.len() {
        0 => 0,
        1 => u64::from(bytes[0]),
        2 => u64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
        3 => u64::from(bytes[0]) | (u64::from(bytes[1]) << 8) | (u64::from(bytes[2]) << 16),
        4 => u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        5 => {
            u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                | (u64::from(bytes[4]) << 32)
        }
        6 => {
            u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                | (u64::from(u16::from_le_bytes([bytes[4], bytes[5]])) << 32)
        }
        7 => {
            u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                | (u64::from(u16::from_le_bytes([bytes[4], bytes[5]])) << 32)
                | (u64::from(bytes[6]) << 48)
        }
        _ => unreachable!("partial byte word must be shorter than a u64"),
    }
}
#[inline(always)]
fn apply_mds6(state: &mut [Fr; 6], mds: &[[Fr; 6]; 6]) {
    let s0 = state[0];
    let s1 = state[1];
    let s2 = state[2];
    let s3 = state[3];
    let s4 = state[4];
    let s5 = state[5];
    *state = [
        mds[0][0] * s0
            + mds[0][1] * s1
            + mds[0][2] * s2
            + mds[0][3] * s3
            + mds[0][4] * s4
            + mds[0][5] * s5,
        mds[1][0] * s0
            + mds[1][1] * s1
            + mds[1][2] * s2
            + mds[1][3] * s3
            + mds[1][4] * s4
            + mds[1][5] * s5,
        mds[2][0] * s0
            + mds[2][1] * s1
            + mds[2][2] * s2
            + mds[2][3] * s3
            + mds[2][4] * s4
            + mds[2][5] * s5,
        mds[3][0] * s0
            + mds[3][1] * s1
            + mds[3][2] * s2
            + mds[3][3] * s3
            + mds[3][4] * s4
            + mds[3][5] * s5,
        mds[4][0] * s0
            + mds[4][1] * s1
            + mds[4][2] * s2
            + mds[4][3] * s3
            + mds[4][4] * s4
            + mds[4][5] * s5,
        mds[5][0] * s0
            + mds[5][1] * s1
            + mds[5][2] * s2
            + mds[5][3] * s3
            + mds[5][4] * s4
            + mds[5][5] * s5,
    ];
}
fn decode_fixed_field(bytes: [u8; 32]) -> Fr {
    let field = Fr::from_repr(bytes.into()).expect("fixed V1 field is canonical");
    assert_eq!(field_to_bytes(field), bytes, "fixed V1 field round-trip");
    field
}
fn fixed_fields<const W: usize, const R: usize>(
    params: Bn254PoseidonParams<W, R>,
) -> PoseidonConstants<W, R> {
    (
        params
            .round_constants
            .map(|row| row.map(decode_fixed_field)),
        params.mds.map(|row| row.map(decode_fixed_field)),
    )
}
fn poseidon3_params() -> &'static PoseidonConstants<3, WIDTH3_ROUNDS> {
    static CONSTS: OnceLock<PoseidonConstants<3, WIDTH3_ROUNDS>> = OnceLock::new();
    CONSTS.get_or_init(|| fixed_fields(bn254_v1::WIDTH3))
}
fn poseidon6_params() -> &'static PoseidonConstants<6, WIDTH6_ROUNDS> {
    static CONSTS: OnceLock<PoseidonConstants<6, WIDTH6_ROUNDS>> = OnceLock::new();
    CONSTS.get_or_init(|| fixed_fields(bn254_v1::WIDTH6))
}
/// Width-three constants in the limb representation, derived once from the fixed V1 fields.
struct Width3 {
    first: [[Fe; 3]; FULL_ROUNDS_HALF],
    partial: sparse_width3::PartialRounds,
    last: [[Fe; 3]; FULL_ROUNDS_HALF],
    mds: [WeightedRow<3>; 3],
}
fn width3() -> &'static Width3 {
    static CONSTS: OnceLock<Width3> = OnceLock::new();
    CONSTS.get_or_init(|| {
        let (round_constants, mds) = poseidon3_params();
        let last = FULL_ROUNDS_HALF + WIDTH3_PARTIAL_ROUNDS;
        Width3 {
            first: std::array::from_fn(|round| round_constants[round].map(Fe::from_fr)),
            partial: sparse_width3::PartialRounds::from_dense(),
            last: std::array::from_fn(|round| round_constants[last + round].map(Fe::from_fr)),
            mds: mds.map(WeightedRow::new),
        }
    })
}
#[inline(always)]
fn poseidon3_permute(state: &mut [Fe; 3]) {
    let constants = width3();
    for rc in &constants.first {
        full_round3(state, rc, &constants.mds);
    }
    constants.partial.permute(state);
    for rc in &constants.last {
        full_round3(state, rc, &constants.mds);
    }
}
/// The width-three permutation on field-crate elements, for reference tests.
#[cfg(test)]
fn permute3_fields(state: [Fr; 3]) -> [Fr; 3] {
    let mut limbs = state.map(Fe::from_fr);
    poseidon3_permute(&mut limbs);
    limbs.map(Fe::to_fr)
}
#[inline(always)]
fn hash2_field(a: u64, b: u64) -> Fe {
    // Capacity tag `arity * 2^64`.
    let mut state = [
        Fe::from_canonical([0, 2, 0, 0]),
        Fe::from_u64(a),
        Fe::from_u64(b),
    ];
    poseidon3_permute(&mut state);
    state[1]
}
#[inline(always)]
fn hash6_field(inputs: [u64; 6]) -> Fr {
    let mut state = [
        Fr::from_raw([0, 6, 0, 0]),
        fr_from_u64(inputs[0]),
        fr_from_u64(inputs[1]),
        fr_from_u64(inputs[2]),
        fr_from_u64(inputs[3]),
        fr_from_u64(inputs[4]),
    ];
    poseidon6_permute(&mut state);
    state[1] += fr_from_u64(inputs[5]);
    poseidon6_permute(&mut state);
    state[1]
}
#[inline(always)]
fn poseidon6_permute(state: &mut [Fr; 6]) {
    let (round_constants, mds) = poseidon6_params();
    let rf_half = FULL_ROUNDS_HALF;
    let rp = WIDTH6_PARTIAL_ROUNDS;
    for rc in round_constants.iter().take(rf_half) {
        for (i, s) in state.iter_mut().enumerate() {
            *s = sbox(*s + rc[i]);
        }
        apply_mds6(state, mds);
    }
    for rc in round_constants.iter().skip(rf_half).take(rp) {
        for (i, s) in state.iter_mut().enumerate() {
            *s += rc[i];
        }
        state[0] = sbox(state[0]);
        apply_mds6(state, mds);
    }
    let tail_start = rf_half + rp;
    for rc in round_constants.iter().skip(tail_start).take(rf_half) {
        for (i, s) in state.iter_mut().enumerate() {
            *s = sbox(*s + rc[i]);
        }
        apply_mds6(state, mds);
    }
}
/// Export Poseidon parameters for width 3 as byte arrays.
#[must_use]
pub fn bn254_poseidon_params_width3() -> Bn254PoseidonParams<3, 65> {
    bn254_v1::WIDTH3
}
/// Export Poseidon parameters for width 6 as byte arrays.
#[must_use]
pub fn bn254_poseidon_params_width6() -> Bn254PoseidonParams<6, 68> {
    bn254_v1::WIDTH6
}
#[cfg(test)]
fn pack_bytes_to_fr_with_delimiter(bytes: &[u8]) -> Vec<Fr> {
    let (chunks, remainder) = bytes.as_chunks::<8>();
    let mut words = chunks
        .iter()
        .map(|chunk| fr_from_u64(u64::from_le_bytes(*chunk)))
        .collect::<Vec<_>>();
    let delimiter_word = partial_u64_from_le_slice(remainder) | (1u64 << (remainder.len() * 8));
    words.push(fr_from_u64(delimiter_word));
    words
}
fn hash_words_internal(words: &[Fr]) -> Fe {
    let mut state = [Fe::ZERO; 3];
    let mut index = 0;
    while index + 1 < words.len() {
        state[0] += Fe::from_fr(words[index]);
        state[1] += Fe::from_fr(words[index + 1]);
        poseidon3_permute(&mut state);
        index += 2;
    }
    if index == words.len() {
        state[0] += bn254_limbs::one();
    } else {
        state[0] += Fe::from_fr(words[index]);
        state[1] += bn254_limbs::one();
    }
    poseidon3_permute(&mut state);
    state[0]
}
/// Intermediate state after absorbing complete rate-two blocks of packed words.
/// All suffixes receive independent standard word-sponge padding. The prefix
/// carries no byte delimiter or final padding of its own.
#[derive(Clone, Copy)]
pub struct PoseidonWordPrefix([Fe; 3]);

impl PoseidonWordPrefix {
    /// Absorb a common prefix, in pairs of little-endian packed words.
    #[must_use]
    pub fn new(pairs: &[[u64; 2]]) -> Self {
        Self([Fe::ZERO; 3]).extend(pairs)
    }

    /// Absorb further complete blocks while retaining the original prefix for other suffixes.
    #[must_use]
    pub fn extend(mut self, pairs: &[[u64; 2]]) -> Self {
        absorb_u64_pairs(&mut self.0, pairs);
        self
    }

    /// Hash the full prefix and suffix with the same output as [`hash_u64_words_bytes`].
    #[must_use]
    pub fn hash_suffix(&self, words: &[u64]) -> [u8; 32] {
        finish_u64_words(self.0, words).to_bytes()
    }
}

#[inline]
fn absorb_u64_pairs(state: &mut [Fe; 3], pairs: &[[u64; 2]]) {
    for [first, second] in pairs {
        state[0] += Fe::from_u64(*first);
        state[1] += Fe::from_u64(*second);
        poseidon3_permute(state);
    }
}
fn finish_u64_words(mut state: [Fe; 3], words: &[u64]) -> Fe {
    let (pairs, remainder) = words.as_chunks::<2>();
    absorb_u64_pairs(&mut state, pairs);
    match remainder {
        [] => state[0] += bn254_limbs::one(),
        [word] => {
            state[0] += Fe::from_u64(*word);
            state[1] += bn254_limbs::one();
        }
        _ => unreachable!("u64 pair chunks can leave at most one trailing word"),
    }
    poseidon3_permute(&mut state);
    state[0]
}
/// Streaming byte hasher matching [`hash_bytes`] without materializing field words.
///
/// Finalization appends a byte-level `0x01` delimiter before the field-sponge padding. This keeps
/// distinct byte strings distinct at the packing layer, including trailing-zero extensions.
#[derive(Debug, Clone)]
pub struct PoseidonByteHasher {
    state: [Fe; 3],
    rate_len: usize,
    pending_bytes: [u8; 8],
    pending_len: usize,
}
impl Default for PoseidonByteHasher {
    fn default() -> Self {
        Self::new()
    }
}
impl PoseidonByteHasher {
    /// Create an empty streaming byte hasher.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: [Fe::ZERO; 3],
            rate_len: 0,
            pending_bytes: [0; 8],
            pending_len: 0,
        }
    }
    #[inline(always)]
    fn absorb_word(&mut self, word: Fe) {
        self.state[self.rate_len] += word;
        self.rate_len += 1;
        if self.rate_len == 2 {
            poseidon3_permute(&mut self.state);
            self.rate_len = 0;
        }
    }
    #[inline(always)]
    fn absorb_word_pair(&mut self, first: Fe, second: Fe) {
        debug_assert_eq!(self.rate_len, 0);
        self.state[0] += first;
        self.state[1] += second;
        poseidon3_permute(&mut self.state);
    }
    /// Add one already-packed little-endian `u64` byte word to the Poseidon sponge.
    #[inline(always)]
    pub fn update_u64_le_word(&mut self, word: u64) {
        if self.pending_len == 0 {
            self.absorb_word(Fe::from_u64(word));
        } else {
            self.update(&word.to_le_bytes());
        }
    }
    /// Add bytes to the Poseidon sponge.
    #[inline(always)]
    pub fn update(&mut self, mut bytes: &[u8]) {
        if self.pending_len > 0 {
            let needed = self.pending_bytes.len() - self.pending_len;
            let take = needed.min(bytes.len());
            self.pending_bytes[self.pending_len..self.pending_len + take]
                .copy_from_slice(&bytes[..take]);
            self.pending_len += take;
            bytes = &bytes[take..];
            if self.pending_len == 8 {
                self.absorb_word(Fe::from_u64(u64::from_le_bytes(self.pending_bytes)));
                self.pending_len = 0;
            }
        }
        if self.rate_len == 1 && bytes.len() >= 8 {
            self.absorb_word(word_from_le_bytes(&bytes[..8]));
            bytes = &bytes[8..];
        }
        while bytes.len() >= 16 {
            self.absorb_word_pair(
                word_from_le_bytes(&bytes[..8]),
                word_from_le_bytes(&bytes[8..16]),
            );
            bytes = &bytes[16..];
        }
        if bytes.len() >= 8 {
            self.absorb_word(word_from_le_bytes(&bytes[..8]));
            bytes = &bytes[8..];
        }
        if !bytes.is_empty() {
            self.pending_bytes[..bytes.len()].copy_from_slice(bytes);
            self.pending_len = bytes.len();
        }
    }
    /// Finish hashing and return canonical BN254 field bytes.
    #[must_use]
    #[inline(always)]
    pub fn finalize(mut self) -> [u8; 32] {
        let delimiter_word = if self.pending_len == 0 {
            1
        } else {
            partial_u64_from_le_bytes(&self.pending_bytes, self.pending_len)
                | (1u64 << (self.pending_len * 8))
        };
        self.absorb_word(Fe::from_u64(delimiter_word));
        match self.rate_len {
            0 => self.state[0] += bn254_limbs::one(),
            1 => self.state[1] += bn254_limbs::one(),
            _ => unreachable!("Poseidon byte hasher rate length cannot exceed the rate"),
        }
        poseidon3_permute(&mut self.state);
        self.state[0].to_bytes()
    }
}
impl Write for PoseidonByteHasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// Hash an arbitrary list of BN254 field elements using Poseidon (rate 2).
#[must_use]
pub fn hash_words(words: &[Fr]) -> Fr {
    hash_words_internal(words).to_fr()
}
/// Hash an arbitrary list of BN254 field elements and return canonical bytes.
#[must_use]
pub fn hash_words_bytes(words: &[Fr]) -> [u8; 32] {
    hash_words_internal(words).to_bytes()
}
/// Hash already packed little-endian `u64` byte words using the Poseidon sponge.
#[must_use]
pub fn hash_u64_words_bytes(words: &[u64]) -> [u8; 32] {
    finish_u64_words([Fe::ZERO; 3], words).to_bytes()
}
/// Hash an arbitrary byte slice using the Poseidon sponge.
///
/// Bytes are packed into little-endian `u64` field words and terminated with an unambiguous
/// byte-level `0x01` delimiter before the field-sponge padding. The delimiter is placed in a new
/// word when the input length is a multiple of eight.
#[must_use]
pub fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut state = [Fe::ZERO; 3];
    let mut bytes = bytes;
    while bytes.len() >= 16 {
        state[0] += word_from_le_bytes(&bytes[..8]);
        state[1] += word_from_le_bytes(&bytes[8..16]);
        poseidon3_permute(&mut state);
        bytes = &bytes[16..];
    }
    let mut rate_len = if bytes.len() >= 8 {
        state[0] += word_from_le_bytes(&bytes[..8]);
        bytes = &bytes[8..];
        1
    } else {
        0
    };
    debug_assert!(bytes.len() < 8);
    let delimiter_word = partial_u64_from_le_slice(bytes) | (1u64 << (bytes.len() * 8));
    state[rate_len] += Fe::from_u64(delimiter_word);
    rate_len += 1;
    if rate_len == 2 {
        poseidon3_permute(&mut state);
        rate_len = 0;
    }
    match rate_len {
        0 => state[0] += bn254_limbs::one(),
        1 => state[1] += bn254_limbs::one(),
        _ => unreachable!("Poseidon byte hash rate length cannot exceed the rate"),
    }
    poseidon3_permute(&mut state);
    state[0].to_bytes()
}
fn field_to_bytes(f: Fr) -> [u8; 32] {
    f.to_repr().into()
}
fn field_to_u64(f: Fr) -> u64 {
    let repr = f.to_repr();
    let bytes = repr.as_ref();
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}
/// Hash two 64-bit limbs with Poseidon and return the resulting field element as bytes.
#[must_use]
pub fn hash2_bytes(a: u64, b: u64) -> [u8; 32] {
    hash2_field(a, b).to_bytes()
}
/// Hash six 64-bit limbs with Poseidon (width 6) and return the resulting bytes.
#[must_use]
pub fn hash6_bytes(inputs: [u64; 6]) -> [u8; 32] {
    field_to_bytes(hash6_field(inputs))
}
/// Hash two 64-bit limbs with Poseidon and return the low 64 bits.
#[must_use]
pub fn hash2_u64(a: u64, b: u64) -> u64 {
    hash2_field(a, b).low_u64()
}
/// Hash six 64-bit limbs with Poseidon (width 6) and return the low 64 bits.
#[must_use]
pub fn hash6_u64(inputs: [u64; 6]) -> u64 {
    field_to_u64(hash6_field(inputs))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_integer_conversion_preserves_canonical_field_bytes() {
        for value in [0, 1, u64::from(u32::MAX), 1_u64 << 32, u64::MAX] {
            let mut expected = [0_u8; 32];
            expected[..8].copy_from_slice(&value.to_le_bytes());
            assert_eq!(field_to_bytes(fr_from_u64(value)), expected);
        }
    }

    #[test]
    fn hash2_samples_are_consistent() {
        let cases = [
            (0u64, 0u64),
            (1u64, 2u64),
            (u64::MAX, 123_456_789),
            (0xDEAD_BEEF_DEAD_BEEF, 0x0123_4567_89AB_CDEF),
        ];
        for (a, b) in cases {
            let bytes_first = hash2_bytes(a, b);
            let bytes_second = hash2_bytes(a, b);
            assert_eq!(bytes_first, bytes_second, "Poseidon must be deterministic");
            let low = hash2_u64(a, b);
            assert_eq!(bytes_first[..8], low.to_le_bytes());
        }
    }
    #[test]
    fn hash6_samples_are_consistent() {
        let inputs = [1u64, 2, 3, 4, 5, 6];
        let bytes_first = hash6_bytes(inputs);
        let bytes_second = hash6_bytes(inputs);
        assert_eq!(
            bytes_first, bytes_second,
            "Six-input Poseidon must be deterministic"
        );
        assert_eq!(bytes_first[..8], hash6_u64(inputs).to_le_bytes());
    }
    #[test]
    fn partial_u64_from_le_slice_matches_zero_padded_words() {
        let input = [0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76];
        for len in 0..=input.len() {
            let mut padded = [0u8; 8];
            padded[..len].copy_from_slice(&input[..len]);
            assert_eq!(
                partial_u64_from_le_slice(&input[..len]),
                u64::from_le_bytes(padded),
                "len {len}"
            );
        }
    }
    #[test]
    fn hash_bytes_known_vectors() {
        let cases: &[(&[u8], [u8; 32])] = &[
            (
                b"",
                [
                    189, 50, 155, 15, 240, 132, 85, 95, 15, 147, 197, 62, 141, 122, 0, 203, 141,
                    137, 137, 33, 79, 17, 44, 38, 229, 229, 39, 130, 187, 56, 235, 0,
                ],
            ),
            (
                b"poseidon",
                [
                    222, 164, 48, 30, 25, 145, 64, 14, 65, 94, 178, 105, 163, 229, 108, 109, 23,
                    162, 172, 209, 184, 65, 138, 158, 172, 137, 230, 4, 161, 69, 56, 14,
                ],
            ),
            (
                b"\x00\x01\x02\x03\x04\x05\x06\x07\x08",
                [
                    138, 68, 119, 254, 6, 61, 239, 209, 224, 199, 164, 116, 226, 164, 56, 12, 27,
                    146, 164, 170, 190, 224, 248, 117, 17, 40, 222, 187, 27, 237, 222, 45,
                ],
            ),
        ];
        for (input, expected) in cases {
            let digest = hash_bytes(input);
            assert_eq!(digest, *expected, "unexpected digest for input {input:?}");
        }
    }
    #[test]
    fn hash_bytes_matches_delimited_word_path() {
        for len in [
            0usize, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 96, 127, 128, 129, 255, 256, 257, 511,
        ] {
            let input = (0..len)
                .map(|idx| idx.wrapping_mul(31) as u8)
                .collect::<Vec<_>>();
            let words = pack_bytes_to_fr_with_delimiter(&input);
            assert_eq!(hash_bytes(&input), hash_words_bytes(&words), "len {len}");
            let u64_words = words
                .iter()
                .map(|word| field_to_u64(*word))
                .collect::<Vec<_>>();
            assert_eq!(
                hash_bytes(&input),
                hash_u64_words_bytes(&u64_words),
                "len {len}"
            );
        }
    }
    #[test]
    fn byte_hash_rejects_the_legacy_trailing_zero_collision() {
        for (short, extended) in [
            (b"\x01".as_slice(), b"\x01\x00".as_slice()),
            (b"1234567".as_slice(), b"1234567\x00".as_slice()),
        ] {
            assert_ne!(hash_bytes(short), hash_bytes(extended));
        }

        let mut short_stream = PoseidonByteHasher::new();
        short_stream.update(b"\x01");
        let mut extended_stream = PoseidonByteHasher::new();
        extended_stream.update(b"\x01");
        extended_stream.update(b"\x00");
        assert_ne!(short_stream.finalize(), extended_stream.finalize());
    }
    #[test]
    fn poseidon_byte_hasher_split_updates_match_one_shot() {
        for len in [0usize, 1, 7, 8, 9, 15, 16, 17, 97] {
            let input = (0..len).map(|idx| (idx * 17 + 3) as u8).collect::<Vec<_>>();
            let one_shot = hash_bytes(&input);
            for split in 0..=input.len() {
                let mut hasher = PoseidonByteHasher::new();
                hasher.update(&input[..split]);
                hasher.update(&input[split..]);
                assert_eq!(hasher.finalize(), one_shot, "len {len}, split {split}");
            }
            let mut bytewise = PoseidonByteHasher::new();
            for byte in &input {
                bytewise.update(core::slice::from_ref(byte));
            }
            assert_eq!(bytewise.finalize(), one_shot, "len {len}, bytewise");
        }
    }
    #[test]
    fn poseidon_byte_hasher_packed_word_after_partial_update_matches_one_shot() {
        let prefix = [0x10, 0x20, 0x30];
        let word = 0x8877_6655_4433_2211_u64;
        let suffix = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
        let mut input = Vec::new();
        input.extend_from_slice(&prefix);
        input.extend_from_slice(&word.to_le_bytes());
        input.extend_from_slice(&suffix);
        let mut hasher = PoseidonByteHasher::new();
        hasher.update(&prefix);
        hasher.update_u64_le_word(word);
        hasher.update(&suffix);
        assert_eq!(hasher.finalize(), hash_bytes(&input));
    }
    #[test]
    fn bn254_parameter_exports_match_captured_bytes() {
        use sha2::{Digest as _, Sha256};
        fn digest<const W: usize, const R: usize>(params: Bn254PoseidonParams<W, R>) -> String {
            let mut hash = Sha256::new();
            for round in params.round_constants {
                for word in round {
                    hash.update(word);
                }
            }
            for row in params.mds {
                for word in row {
                    hash.update(word);
                }
            }
            hash.finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        }
        // Independently generated and compared with pinned circomlibjs v0.1.7: each width's
        // round-major constants followed by row-major MDS, canonical little-endian.
        assert_eq!(
            digest(bn254_poseidon_params_width3()),
            "e4b7f120fccdc21a73dd32fb210837a733555cb831173a0210d606f1a7705975"
        );
        assert_eq!(
            digest(bn254_poseidon_params_width6()),
            "51ccbda8c3a46b0b214c9ad507fb0f5028340eb8efbf9b64aa772dbc862d7cdd"
        );
    }
    #[test]
    fn poseidon_params_exports_match_widths() {
        let params3 = bn254_poseidon_params_width3();
        assert_eq!(params3.round_constants.len(), 65,);
        assert_eq!(params3.mds.len(), 3);
        assert_eq!(params3.mds[0].len(), 3);
        let params6 = bn254_poseidon_params_width6();
        assert_eq!(params6.round_constants.len(), 68,);
        assert_eq!(params6.mds.len(), 6);
        assert_eq!(params6.mds[0].len(), 6);
    }
}

#[cfg(test)]
mod limb_reference_tests {
    use super::*;

    fn xorshift(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn random_field(seed: &mut u64) -> Fr {
        Fr::from_raw(std::array::from_fn(|_| xorshift(seed)))
    }

    /// All 65 width-three rounds evaluated densely in the field crate's arithmetic.
    fn dense_permute3_reference(mut state: [Fr; 3]) -> [Fr; 3] {
        let (round_constants, mds) = poseidon3_params();
        let partial = FULL_ROUNDS_HALF..FULL_ROUNDS_HALF + WIDTH3_PARTIAL_ROUNDS;
        for (round, rc) in round_constants.iter().enumerate() {
            for (lane, value) in state.iter_mut().enumerate() {
                *value += rc[lane];
                if lane == 0 || !partial.contains(&round) {
                    *value = sbox(*value);
                }
            }
            apply_mds3(&mut state, mds);
        }
        state
    }

    /// The variable-length word sponge evaluated with the dense reference.
    fn field_sponge_reference(words: &[Fr]) -> Fr {
        let mut state = [Fr::ZERO; 3];
        let mut pairs = words.chunks_exact(2);
        for pair in &mut pairs {
            state[0] += pair[0];
            state[1] += pair[1];
            state = dense_permute3_reference(state);
        }
        match pairs.remainder() {
            [] => state[0] += Fr::ONE,
            [word] => {
                state[0] += *word;
                state[1] += Fr::ONE;
            }
            _ => unreachable!("pairs leave at most one word"),
        }
        dense_permute3_reference(state)[0]
    }

    #[test]
    fn limb_permutation_matches_the_dense_field_reference() {
        let mut seed = 0x6a09_e667_f3bc_c908_u64;
        let mut states = vec![
            [Fr::ZERO; 3],
            [-Fr::ONE; 3],
            [Fr::ONE, Fr::ZERO, Fr::ZERO],
            [Fr::ZERO, Fr::ONE, Fr::ZERO],
            [Fr::ZERO, Fr::ZERO, Fr::ONE],
            [Fr::from_raw([0, 2, 0, 0]), Fr::from(1), Fr::from(2)],
        ];
        states.extend((0..300).map(|_| std::array::from_fn(|_| random_field(&mut seed))));
        for state in states {
            assert_eq!(permute3_fields(state), dense_permute3_reference(state));
        }
    }

    #[test]
    fn every_width_three_sponge_matches_the_dense_field_reference() {
        let mut seed = 0xbb67_ae85_84ca_a73b_u64;
        for len in 0..24 {
            for _ in 0..4 {
                let words = (0..len).map(|_| xorshift(&mut seed)).collect::<Vec<_>>();
                let fields = words.iter().copied().map(fr_from_u64).collect::<Vec<_>>();
                let expected = field_sponge_reference(&fields);
                assert_eq!(hash_u64_words_bytes(&words), field_to_bytes(expected));
                assert_eq!(hash_words_bytes(&fields), field_to_bytes(expected));
                assert_eq!(hash_words(&fields), expected);
                let wide = (0..len)
                    .map(|_| random_field(&mut seed))
                    .collect::<Vec<_>>();
                assert_eq!(hash_words(&wide), field_sponge_reference(&wide));
            }
        }
        for len in [0_usize, 1, 7, 8, 9, 15, 16, 17, 33, 64] {
            let input = (0..len).map(|i| (i * 29 + 1) as u8).collect::<Vec<_>>();
            let expected = field_to_bytes(field_sponge_reference(
                &pack_bytes_to_fr_with_delimiter(&input),
            ));
            assert_eq!(hash_bytes(&input), expected, "len {len}");
            let mut hasher = PoseidonByteHasher::new();
            hasher.update(&input);
            assert_eq!(hasher.finalize(), expected, "len {len}");
        }
        for (a, b) in [
            (0, 0),
            (1, 2),
            (u64::MAX, 7),
            (0x43e1_f593_f000_0001, u64::MAX),
        ] {
            let reference = dense_permute3_reference([
                Fr::from_raw([0, 2, 0, 0]),
                fr_from_u64(a),
                fr_from_u64(b),
            ]);
            assert_eq!(hash2_bytes(a, b), field_to_bytes(reference[1]));
            assert_eq!(hash2_u64(a, b), field_to_u64(reference[1]));
        }
    }
}

#[cfg(test)]
mod word_prefix_tests {
    use super::*;

    #[test]
    fn cloned_prefix_matches_independent_field_sponge_at_every_rate_boundary() {
        let words: Vec<_> = (0..33_u64).map(|n| u64::MAX.wrapping_sub(n * n)).collect();
        for length in 0..=words.len() {
            let (pairs, _) = words[..length].as_chunks::<2>();
            let expected = hash_words_bytes(
                &words[..length]
                    .iter()
                    .copied()
                    .map(fr_from_u64)
                    .collect::<Vec<_>>(),
            );
            for offset in 0..=pairs.len() {
                let prefix = PoseidonWordPrefix::new(&pairs[..offset]);
                assert_eq!(prefix.hash_suffix(&words[offset * 2..length]), expected);
                let split = offset / 2;
                let branched =
                    PoseidonWordPrefix::new(&pairs[..split]).extend(&pairs[split..offset]);
                assert_eq!(branched.hash_suffix(&words[offset * 2..length]), expected);
            }
        }
    }
}
