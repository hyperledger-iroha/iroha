//! Protocol-neutral transparent Goldilocks STARK primitives.
//!
//! This module contains only proof-system substrate: canonical Goldilocks base and
//! quartic-extension arithmetic, FFT/coset evaluation, zero-knowledge trace masking, framed
//! Fiat–Shamir, SHA3-384 byte Merkle commitments, binary FRI folding, grinding, and exact byte
//! readers/writers. Protocol relations and AIR constraints do not belong here. ZK-ACE, zk-X509,
//! private IVM, and PQ actions can therefore share one audited implementation without sharing or
//! weakening relations.
//!
//! The historical generic `crate::zk_stark` development envelope is not used: its query schedule
//! does not establish knowledge of the witness-bearing row. Callers of this substrate must commit
//! and query every masked witness column, bind composition quotients to those same openings, and
//! perform the complete FRI terminal-degree check.
use super::privacy_outer_hash::PrivacyOuterLastFieldStreamErrorV1;
#[cfg(test)]
use super::privacy_outer_hash::PrivacyOuterLastFieldStreamV1;
use super::privacy_outer_hash::PrivacyOuterProofScopeV1;
pub use super::privacy_outer_hash::{PrivacyOuterDigestV1, PrivacyOuterProofFamilyV1};
use super::privacy_outer_hash::{
    PrivacyOuterDomainPrefixV1, PrivacyOuterDomainV1, PrivacyOuterFrameV1,
};
use iroha_data_model::privacy::{
    PRIVACY_EXACT12_CATALOG_COMMITMENT_BYTES_V1, PrivacyRuntimeProtocolIdV1,
};
use rand::TryRng;
use rayon::prelude::*;
use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;
use thiserror::Error;
use zeroize::Zeroize as _;
/// Goldilocks prime `2^64 - 2^32 + 1`.
pub const GOLDILOCKS_MODULUS_V1: u64 = 0xffff_ffff_0000_0001;
/// `2^64 - p = 2^32 - 1`, used for division-free canonical reduction.
const GOLDILOCKS_EPSILON_V1: u64 = 0xffff_ffff;
/// Canonical generator used for every compiled domain and coset.
pub const GOLDILOCKS_GENERATOR_V1: u64 = 7;
/// Two-adicity of the Goldilocks multiplicative group.
pub const GOLDILOCKS_TWO_ADICITY_V1: u32 = 32;
const TRANSCRIPT_INIT_DOMAIN_V1: &[u8] = b"iroha:privacy:transparent-stark:init:v1";
const TRANSCRIPT_ABSORB_DOMAIN_V1: &[u8] = b"iroha:privacy:transparent-stark:absorb:v1";
const TRANSCRIPT_CHALLENGE_DOMAIN_V1: &[u8] = b"iroha:privacy:transparent-stark:challenge:v1";
const TRANSCRIPT_FP4_CHALLENGE_DOMAIN_V1: &[u8] =
    b"iroha:privacy:transparent-stark:challenge:goldilocks-fp4:v1";
const QUERY_INDEX_DOMAIN_V1: &[u8] = b"iroha:privacy:transparent-stark:query-index:v1";
const GRINDING_DOMAIN_V1: &[u8] = b"iroha:privacy:transparent-stark:grinding:v1";
const MERKLE_NODE_PHASE_V1: &[u8] = b"binary-merkle-node";
/// Search canonical nonce intervals in this fixed order while parallelizing within each interval.
const GRINDING_PARALLEL_CHUNK_SIZE_V1: u64 = 4_096;
#[cfg(test)]
const FRAME_PHASE_V1: &[u8] = b"framed-message";
/// Fixed rejection budget for canonical field and transcript sampling.
pub const MAX_FIELD_REJECTION_ATTEMPTS_V1: u64 = 16;
/// Fixed rejection budget for each unbiased query-index range sample.
const MAX_QUERY_INDEX_REJECTION_ATTEMPTS_V1: u64 = 256;
/// Degree of the compiled Goldilocks extension.
pub const GOLDILOCKS_FP4_DEGREE_V1: usize = 4;
/// Canonical encoded size of one quartic-extension value.
pub const GOLDILOCKS_FP4_WIRE_BYTES_V1: usize = GOLDILOCKS_FP4_DEGREE_V1 * 8;
const GOLDILOCKS_FP4_NONRESIDUE_V1: GoldilocksFieldV1 = GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1);

/// Exact catalog/protocol/profile context for every native-STARK digest.
///
/// The Exact12 catalog commitment is pinned internally, so a caller cannot
/// substitute a different catalog while retaining the same protocol and
/// profile labels. Protocol and profile identifiers are kept as distinct
/// fields and never concatenated into an ambiguous free-form domain string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentStarkDigestContextV1 {
    protocol: PrivacyRuntimeProtocolIdV1,
    profile: &'static [u8],
    proof_scope: Option<PrivacyOuterProofScopeV1>,
}
impl TransparentStarkDigestContextV1 {
    /// Construct a typed context for one final protocol/profile pair.
    pub(crate) const fn new(protocol: PrivacyRuntimeProtocolIdV1, profile: &'static [u8]) -> Self {
        Self {
            protocol,
            profile,
            proof_scope: None,
        }
    }
    /// Required typed context for a dynamic X509 proof operation.
    pub(crate) const fn x509_scoped_v1(nonce: [u8; 32], family: PrivacyOuterProofFamilyV1) -> Self {
        Self {
            protocol: PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1,
            profile: b"iroha-zk-x509-stark-p256-release-profile-v1",
            proof_scope: Some(PrivacyOuterProofScopeV1 { nonce, family }),
        }
    }
    /// Proof byte ceiling is an admission bound, independent of cryptographic geometry.
    pub(crate) fn maximum_proof_bytes_v1() -> usize {
        iroha_data_model::privacy::TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1 as usize
    }
    pub(crate) fn catalog_v1() -> [u8; 32] {
        exact12_catalog_commitment_bytes_v1()
    }
    /// Borrow a checked canonical domain while its catalog backing remains alive.
    pub(crate) fn domain_v1<'a>(
        self,
        catalog: &'a [u8; 32],
        role: &'a [u8],
        phase: &'a [u8],
        level: u64,
        index: u64,
        counter: u64,
    ) -> Result<PrivacyOuterDomainV1<'a>, TransparentStarkErrorV1> {
        self.validate()?;
        if *catalog != crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1()
            || role.is_empty()
            || phase.is_empty()
            || u16::try_from(role.len()).is_err()
            || u16::try_from(phase.len()).is_err()
        {
            return Err(TransparentStarkErrorV1::InvalidDigestDomain);
        }
        Ok(PrivacyOuterDomainV1 {
            catalog,
            protocol: self.protocol_label_v1(),
            profile: self.profile,
            proof_scope: self.proof_scope,
            role,
            phase,
            level,
            index,
            counter,
        })
    }
    fn protocol_label_v1(self) -> &'static [u8] {
        self.protocol.canonical_label().as_bytes()
    }
    pub(crate) fn validate(self) -> Result<(), TransparentStarkErrorV1> {
        if self.profile.is_empty() || u16::try_from(self.profile.len()).is_err() {
            return Err(TransparentStarkErrorV1::InvalidDigestDomain);
        }
        Ok(())
    }
}
/// Checked zero-knowledge masking geometry for the canonical DEEP-ALI flow.
///
/// `minimum_mask_coefficients` is the dimension `h` of the randomizer space
/// `Fp[X]_<h`; consequently its largest permitted monomial degree is `h - 1`.
/// Keeping those two quantities distinct prevents the consensus profile from
/// acquiring an off-by-one error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentStarkZkMaskGeometryV1 {
    /// Reduced AIR degree (`d_air - 1` in Haböck--Al Kindi).
    pub(crate) reduced_air_degree: usize,
    /// Degree of the challenge field over the trace base field.
    pub(crate) extension_degree: usize,
    /// Number of extension-field DEEP samples.
    pub(crate) deep_query_count: usize,
    /// Number of base-domain FRI queries exposed for each witness oracle.
    pub(crate) fri_query_count: usize,
    /// Exact lower bound on the number of randomizer coefficients.
    pub(crate) minimum_mask_coefficients: usize,
    /// Largest degree of a minimum-size randomizer polynomial.
    pub(crate) minimum_mask_degree: usize,
}
/// Conservative classical-ROM work-normalized Fiat--Shamir certificate.
///
/// The caller must separately prove the supplied round-by-round soundness exponent for its concrete
/// FRI/DEEP construction. This helper checks the protocol-neutral BCS accounting
///
/// `epsilon_FS / Q <= epsilon_RBR + 3 * (Q + 1/Q) / 2^kappa`
///
/// using an exact power-of-two split of the target error budget. It deliberately does not use
/// floating-point arithmetic and makes no qROM or post-quantum claim for the Fiat--Shamir layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentStarkWorkSecurityV1 {
    /// Claimed work-normalized security level.
    pub(crate) target_bits: u16,
    /// Proven exponent in `epsilon_RBR <= 2^-round_by_round_bits`.
    pub(crate) round_by_round_bits: u16,
    /// Random-oracle digest size.
    pub(crate) random_oracle_bits: u16,
    /// Bound `Q <= 2^max_random_oracle_query_log2`.
    pub(crate) max_random_oracle_query_log2: u16,
}
/// Canonical Goldilocks field element.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GoldilocksFieldV1(pub(crate) u64);

/// Borrow field storage as words without copying or changing its allocation.
/// Canonicality remains the caller's arithmetic validation responsibility.
#[allow(unsafe_code)]
pub(crate) fn goldilocks_words_v1(values: &[GoldilocksFieldV1]) -> &[u64] {
    // SAFETY: repr(transparent) gives exactly u64 size/alignment and every u64
    // bit pattern is valid storage for this newtype. The returned slice retains
    // the input's extent and shared lifetime; no Vec header is reinterpreted.
    unsafe { core::slice::from_raw_parts(values.as_ptr().cast(), values.len()) }
}

/// Exclusively borrow existing field storage for already validated word writes.
/// This does not validate residues; transactional writers must do so before publication.
#[allow(unsafe_code)]
pub(crate) fn goldilocks_words_mut_v1(values: &mut [GoldilocksFieldV1]) -> &mut [u64] {
    // SAFETY: repr(transparent) has u64 layout and accepts every storage bit
    // pattern. The exclusive borrow covers the complete returned slice for its
    // lifetime; the original allocation, Vec header and ownership never change.
    unsafe { core::slice::from_raw_parts_mut(values.as_mut_ptr().cast(), values.len()) }
}

/// Borrow word storage as fields without changing lifetime, allocation or ownership.
/// The caller must establish canonicality before arithmetic or publication.
#[allow(unsafe_code)]
pub(crate) fn goldilocks_fields_v1(values: &[u64]) -> &[GoldilocksFieldV1] {
    // SAFETY: repr(transparent) has u64 layout and every storage bit pattern is
    // valid for this newtype. Shared extent/lifetime are unchanged; no Vec or
    // allocation-layout conversion occurs.
    unsafe { core::slice::from_raw_parts(values.as_ptr().cast(), values.len()) }
}

impl zeroize::Zeroize for GoldilocksFieldV1 {
    fn zeroize(&mut self) {
        self.zeroize_v1();
    }
}
impl GoldilocksFieldV1 {
    /// Additive identity.
    pub(crate) const ZERO: Self = Self(0);
    /// Multiplicative identity.
    pub(crate) const ONE: Self = Self(1);
    /// Decode one canonical residue.
    pub(crate) fn canonical(value: u64) -> Option<Self> {
        (value < GOLDILOCKS_MODULUS_V1).then_some(Self(value))
    }
    /// Reduce a 128-bit value modulo the Goldilocks prime.
    ///
    /// For `p = 2^64 - 2^32 + 1`, `2^64 = 2^32 - 1 (mod p)`.
    /// Splitting the high limb once more at bit 32 yields
    ///
    /// `lo + hi * 2^64 = lo - hi_hi + hi_lo * (2^32 - 1) (mod p)`.
    ///
    /// The two overflow corrections replace an implicit `2^64` with the
    /// congruent `2^32 - 1`; the final value needs at most one subtraction.
    /// This is exact for every `u128`, not only products of canonical residues.
    pub(crate) fn reduce(value: u128) -> Self {
        let low = u64::try_from(value & u128::from(u64::MAX)).expect("low limb fits u64");
        let high = (value >> 64) as u64;
        let high_high = high >> 32;
        let high_low = high & GOLDILOCKS_EPSILON_V1;
        let (reduced_low, borrowed) = low.overflowing_sub(high_high);
        let reduced_low = if borrowed {
            reduced_low.wrapping_sub(GOLDILOCKS_EPSILON_V1)
        } else {
            reduced_low
        };
        let folded_high = high_low * GOLDILOCKS_EPSILON_V1;
        let (reduced, carried) = reduced_low.overflowing_add(folded_high);
        let reduced = if carried {
            reduced.wrapping_add(GOLDILOCKS_EPSILON_V1)
        } else {
            reduced
        };
        Self(Self::canonicalize_once_v1(reduced))
    }
    /// Canonical residue as a `u64`.
    pub(crate) const fn value(self) -> u64 {
        self.0
    }
    /// Reliably overwrite this field element before releasing secret-bearing storage.
    pub(crate) fn zeroize_v1(&mut self) {
        self.0.zeroize();
    }
    /// Field addition.
    pub(crate) fn add(self, rhs: Self) -> Self {
        debug_assert!(self.0 < GOLDILOCKS_MODULUS_V1);
        debug_assert!(rhs.0 < GOLDILOCKS_MODULUS_V1);
        let (sum, carried) = self.0.overflowing_add(rhs.0);
        let sum = if carried {
            // The wrapped sum omitted one `2^64`, which is epsilon modulo p.
            sum.wrapping_add(GOLDILOCKS_EPSILON_V1)
        } else {
            sum
        };
        Self(Self::canonicalize_once_v1(sum))
    }
    /// Field subtraction.
    pub(crate) fn sub(self, rhs: Self) -> Self {
        if self.0 >= rhs.0 {
            Self(self.0 - rhs.0)
        } else {
            Self(GOLDILOCKS_MODULUS_V1 - (rhs.0 - self.0))
        }
    }
    /// Field multiplication.
    pub(crate) fn mul(self, rhs: Self) -> Self {
        debug_assert!(self.0 < GOLDILOCKS_MODULUS_V1);
        debug_assert!(rhs.0 < GOLDILOCKS_MODULUS_V1);
        Self::reduce(u128::from(self.0) * u128::from(rhs.0))
    }
    fn canonicalize_once_v1(value: u64) -> u64 {
        if value >= GOLDILOCKS_MODULUS_V1 {
            value - GOLDILOCKS_MODULUS_V1
        } else {
            value
        }
    }
    /// Exponentiation by repeated squaring.
    pub(crate) fn pow(mut self, mut exponent: u128) -> Self {
        let mut result = Self::ONE;
        while exponent != 0 {
            if exponent & 1 == 1 {
                result = result.mul(self);
            }
            self = self.mul(self);
            exponent >>= 1;
        }
        result
    }
    /// Inverse of a canonical private residue, with zero mapped to zero.
    ///
    /// This fixed addition chain has 64 squarings and 10 multiplications for
    /// every canonical input, including zero. It does not validate malformed
    /// wrappers; callers needing validation must retain the checked `inv` API
    /// or reject noncanonical inputs before entering this constructor helper.
    /// The field operations and their compiled callers still need independent
    /// side-channel review; this helper is not a whole-prover timing guarantee.
    pub(crate) fn inverse_or_zero_canonical_v1(self) -> Self {
        fn square<const N: usize>(mut value: GoldilocksFieldV1) -> GoldilocksFieldV1 {
            for _ in 0..N {
                value = value.mul(value);
            }
            value
        }
        debug_assert!(self.0 < GOLDILOCKS_MODULUS_V1);
        let x2 = self.mul(self).mul(self); // x^(2^2 - 1)
        let x4 = square::<2>(x2).mul(x2);
        let x8 = square::<4>(x4).mul(x4);
        let x16 = square::<8>(x8).mul(x8);
        let x24 = square::<8>(x16).mul(x8);
        let x28 = square::<4>(x24).mul(x4);
        let x30 = square::<2>(x28).mul(x2);
        let x31 = x30.mul(x30).mul(self);
        let x32 = x31.mul(x31).mul(self);
        // (2^31 - 1) * 2^33 + (2^32 - 1) = p - 2.
        square::<33>(x31).mul(x32)
    }
    /// Multiplicative inverse, absent for zero.
    pub(crate) fn inv(self) -> Option<Self> {
        (self != Self::ZERO && self.0 < GOLDILOCKS_MODULUS_V1)
            .then(|| self.pow(u128::from(GOLDILOCKS_MODULUS_V1 - 2)))
    }
}
/// Quartic extension of Goldilocks defined by `w^4 = 7`.
///
/// Coefficients are in ascending power order: `c[0] + c[1] w + c[2] w^2 + c[3] w^3`. Seven is a
/// quadratic non-residue in Goldilocks and the prime is one modulo four. A monic factorization of
/// `X^4 - 7` into two quadratics would therefore imply that either `7` or `-7` is a square; both
/// are impossible because `-1` is a square. Thus this quotient is a field, rather than merely a
/// ring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GoldilocksFp4V1 {
    coefficients: [GoldilocksFieldV1; GOLDILOCKS_FP4_DEGREE_V1],
}
/// Polynomial AIR operations shared by base-field and out-of-domain evaluation.
///
/// This interface deliberately exposes no ordering, equality, or conversion
/// back to an integer. Constraint control flow must depend on public layout,
/// not on a witness or selector value that changes meaning outside the trace.
pub trait PolynomialAirFieldV1: Copy {
    /// Additive identity.
    const ZERO: Self;
    /// Multiplicative identity.
    const ONE: Self;
    /// Embed a canonical base-field constant or public transcript challenge.
    fn from_base(value: GoldilocksFieldV1) -> Self;
    /// Whether every underlying base-field coefficient is canonical.
    fn is_canonical(self) -> bool;
    /// Field addition.
    fn add(self, rhs: Self) -> Self;
    /// Field subtraction.
    fn sub(self, rhs: Self) -> Self;
    /// Field multiplication.
    fn mul(self, rhs: Self) -> Self;
    /// Multiply by a base-field constant without changing the evaluation field.
    fn mul_base(self, rhs: GoldilocksFieldV1) -> Self;
    /// Evaluate the little-endian bit packing polynomial on at most 64 cells.
    /// Cells can be arbitrary field evaluations. Booleanity is a separate constraint.
    fn pack_bits_v1(cells: &[Self]) -> Self {
        assert!(cells.len() <= u64::BITS as usize);
        cells
            .iter()
            .enumerate()
            .fold(Self::ZERO, |sum, (i, &cell)| {
                sum.add(cell.mul_base(GoldilocksFieldV1(1_u64 << i)))
            })
    }
    /// Sum canonical product differences in increasing public index order.
    /// Each tuple contributes `a*b - c*d`; the default preserves scalar/Fp4
    /// arithmetic, while base-field implementations may use exact wider sums.
    fn sum_product_differences_v1(
        length: usize,
        mut terms: impl FnMut(usize) -> (Self, Self, Self, Self),
    ) -> Self {
        let mut result = Self::ZERO;
        for index in 0..length {
            let (a, b, c, d) = terms(index);
            result = result.add(a.mul(b)).sub(c.mul(d));
        }
        result
    }
}
impl PolynomialAirFieldV1 for GoldilocksFieldV1 {
    const ZERO: Self = Self::ZERO;
    const ONE: Self = Self::ONE;
    fn from_base(value: GoldilocksFieldV1) -> Self {
        value
    }
    fn is_canonical(self) -> bool {
        Self::canonical(self.0).is_some()
    }
    fn add(self, rhs: Self) -> Self {
        Self::add(self, rhs)
    }
    fn sub(self, rhs: Self) -> Self {
        Self::sub(self, rhs)
    }
    fn mul(self, rhs: Self) -> Self {
        Self::mul(self, rhs)
    }
    fn mul_base(self, rhs: GoldilocksFieldV1) -> Self {
        Self::mul(self, rhs)
    }
    #[inline]
    fn pack_bits_v1(cells: &[Self]) -> Self {
        assert!(cells.len() <= u64::BITS as usize);
        // Even with maximal u64 cells the sum is at most (2^64 - 1)^2.
        // Accumulate every cell in public order, then reduce once.
        let packed = cells
            .iter()
            .enumerate()
            .fold(0_u128, |sum, (i, cell)| sum + (u128::from(cell.0) << i));
        Self::reduce(packed)
    }
    fn sum_product_differences_v1(
        length: usize,
        terms: impl FnMut(usize) -> (Self, Self, Self, Self),
    ) -> Self {
        product_difference::sum_v1(length, terms)
    }
}
impl PolynomialAirFieldV1 for GoldilocksFp4V1 {
    const ZERO: Self = Self::ZERO;
    const ONE: Self = Self::ONE;
    fn from_base(value: GoldilocksFieldV1) -> Self {
        Self::from_base(value)
    }
    fn is_canonical(self) -> bool {
        Self::is_canonical(self)
    }
    fn add(self, rhs: Self) -> Self {
        Self::add(self, rhs)
    }
    fn sub(self, rhs: Self) -> Self {
        Self::sub(self, rhs)
    }
    fn mul(self, rhs: Self) -> Self {
        Self::mul(self, rhs)
    }
    fn mul_base(self, rhs: GoldilocksFieldV1) -> Self {
        Self::mul_base(self, rhs)
    }
}
impl zeroize::Zeroize for GoldilocksFp4V1 {
    fn zeroize(&mut self) {
        self.zeroize_v1();
    }
}
impl GoldilocksFp4V1 {
    /// Additive identity.
    pub(crate) const ZERO: Self = Self {
        coefficients: [GoldilocksFieldV1::ZERO; GOLDILOCKS_FP4_DEGREE_V1],
    };
    /// Multiplicative identity.
    pub(crate) const ONE: Self = Self {
        coefficients: [
            GoldilocksFieldV1::ONE,
            GoldilocksFieldV1::ZERO,
            GoldilocksFieldV1::ZERO,
            GoldilocksFieldV1::ZERO,
        ],
    };
    /// Construct a deliberately noncanonical coefficient fixture for rejection tests.
    ///
    /// Ordinary constructors retain their canonicality requirements. This fixed
    /// invalid value is available only to the internal test harness.
    #[cfg(test)]
    pub(crate) const fn noncanonical_fixture_v1() -> Self {
        Self {
            coefficients: [
                GoldilocksFieldV1(u64::MAX),
                GoldilocksFieldV1::ZERO,
                GoldilocksFieldV1::ZERO,
                GoldilocksFieldV1::ZERO,
            ],
        }
    }
    /// Decode four canonical residues in ascending power order.
    pub(crate) fn canonical(values: [u64; 4]) -> Option<Self> {
        Self::from_coefficients([
            GoldilocksFieldV1::canonical(values[0])?,
            GoldilocksFieldV1::canonical(values[1])?,
            GoldilocksFieldV1::canonical(values[2])?,
            GoldilocksFieldV1::canonical(values[3])?,
        ])
    }
    /// Decode the canonical fixed-width big-endian wire encoding.
    pub(crate) fn canonical_be_bytes(bytes: [u8; 32]) -> Option<Self> {
        let mut values = [0_u64; GOLDILOCKS_FP4_DEGREE_V1];
        for (index, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
            values[index] = u64::from_be_bytes(*chunk);
        }
        Self::canonical(values)
    }
    /// Construct from four already-decoded coefficients.
    pub(crate) fn from_coefficients(coefficients: [GoldilocksFieldV1; 4]) -> Option<Self> {
        coefficients
            .iter()
            .all(|coefficient| coefficient.0 < GOLDILOCKS_MODULUS_V1)
            .then_some(Self { coefficients })
    }
    /// Construct a deliberately malformed fixture for verifier rejection tests.
    /// This is unavailable to shipping decoders; canonical constructors keep their checks.
    #[cfg(test)]
    pub(crate) const fn from_raw_coefficients_for_testing(
        coefficients: [GoldilocksFieldV1; 4],
    ) -> Self {
        Self { coefficients }
    }
    /// Embed one base-field element.
    pub(crate) fn from_base(value: GoldilocksFieldV1) -> Self {
        debug_assert!(value.0 < GOLDILOCKS_MODULUS_V1);
        Self {
            coefficients: [
                value,
                GoldilocksFieldV1::ZERO,
                GoldilocksFieldV1::ZERO,
                GoldilocksFieldV1::ZERO,
            ],
        }
    }
    /// Return the four canonical coefficients in ascending power order.
    pub(crate) const fn coefficients(self) -> [GoldilocksFieldV1; 4] {
        self.coefficients
    }
    /// Return the canonical fixed-width big-endian wire encoding.
    pub(crate) fn to_be_bytes(self) -> [u8; 32] {
        let mut bytes = [0_u8; GOLDILOCKS_FP4_WIRE_BYTES_V1];
        for (index, coefficient) in self.coefficients.iter().enumerate() {
            let start = index * 8;
            bytes[start..start + 8].copy_from_slice(&coefficient.0.to_be_bytes());
        }
        bytes
    }
    /// Whether every coefficient is a canonical base-field residue.
    pub(crate) fn is_canonical(self) -> bool {
        self.coefficients
            .iter()
            .all(|coefficient| coefficient.0 < GOLDILOCKS_MODULUS_V1)
    }
    /// Reliably overwrite every coefficient before releasing secret-bearing storage.
    pub(crate) fn zeroize_v1(&mut self) {
        for coefficient in &mut self.coefficients {
            coefficient.zeroize_v1();
        }
    }
    /// Field addition.
    pub(crate) fn add(self, rhs: Self) -> Self {
        let mut coefficients = [GoldilocksFieldV1::ZERO; GOLDILOCKS_FP4_DEGREE_V1];
        for (target, (left, right)) in coefficients.iter_mut().zip(
            self.coefficients
                .iter()
                .copied()
                .zip(rhs.coefficients.iter().copied()),
        ) {
            *target = left.add(right);
        }
        Self { coefficients }
    }
    /// Field subtraction.
    pub(crate) fn sub(self, rhs: Self) -> Self {
        let mut coefficients = [GoldilocksFieldV1::ZERO; GOLDILOCKS_FP4_DEGREE_V1];
        for (target, (left, right)) in coefficients.iter_mut().zip(
            self.coefficients
                .iter()
                .copied()
                .zip(rhs.coefficients.iter().copied()),
        ) {
            *target = left.sub(right);
        }
        Self { coefficients }
    }
    /// Additive inverse.
    pub(crate) fn neg(self) -> Self {
        Self::ZERO.sub(self)
    }
    /// Field multiplication modulo `w^4 - 7`.
    pub(crate) fn mul(self, rhs: Self) -> Self {
        // Each output coefficient contains four products. At most three carry
        // the weight 7 from w^4, so either limb sum is below 22 * 2^64.
        fn coefficient<const L: usize, const H: usize>(
            low_degree: [(GoldilocksFieldV1, GoldilocksFieldV1); L],
            wrapped_degree: [(GoldilocksFieldV1, GoldilocksFieldV1); H],
        ) -> GoldilocksFieldV1 {
            fn limbs(terms: &[(GoldilocksFieldV1, GoldilocksFieldV1)]) -> (u128, u128) {
                let mut low = 0;
                let mut high = 0;
                for &(left, right) in terms {
                    debug_assert!(left.0 < GOLDILOCKS_MODULUS_V1);
                    debug_assert!(right.0 < GOLDILOCKS_MODULUS_V1);
                    let product = u128::from(left.0) * u128::from(right.0);
                    low += u128::from(product as u64);
                    high += product >> 64;
                }
                (low, high)
            }

            let (low, high) = limbs(&low_degree);
            let (wrapped_low, wrapped_high) = limbs(&wrapped_degree);
            let nonresidue = u128::from(GOLDILOCKS_FP4_NONRESIDUE_V1.0);
            let low = low + nonresidue * wrapped_low;
            let high = high + nonresidue * wrapped_high;

            // With high = q * 2^32 + r, 2^64 = epsilon and 2^96 = -1
            // modulo p. Since q < 22 * 2^32 < p, adding p keeps the
            // subtraction unsigned. The input to reduce is below 24 * 2^64.
            let epsilon = u128::from(GOLDILOCKS_EPSILON_V1);
            let folded =
                low + u128::from(GOLDILOCKS_MODULUS_V1) + (high & epsilon) * epsilon - (high >> 32);
            GoldilocksFieldV1::reduce(folded)
        }

        let [a0, a1, a2, a3] = self.coefficients;
        let [b0, b1, b2, b3] = rhs.coefficients;
        Self {
            coefficients: [
                coefficient([(a0, b0)], [(a1, b3), (a2, b2), (a3, b1)]),
                coefficient([(a0, b1), (a1, b0)], [(a2, b3), (a3, b2)]),
                coefficient([(a0, b2), (a1, b1), (a2, b0)], [(a3, b3)]),
                coefficient([(a0, b3), (a1, b2), (a2, b1), (a3, b0)], []),
            ],
        }
    }
    /// Multiply every coefficient by one base-field element.
    pub(crate) fn mul_base(self, rhs: GoldilocksFieldV1) -> Self {
        debug_assert!(rhs.0 < GOLDILOCKS_MODULUS_V1);
        let mut coefficients = self.coefficients;
        for coefficient in &mut coefficients {
            *coefficient = coefficient.mul(rhs);
        }
        Self { coefficients }
    }
    /// Exponentiation by a `u128` exponent.
    pub(crate) fn pow(mut self, mut exponent: u128) -> Self {
        let mut result = Self::ONE;
        while exponent != 0 {
            if exponent & 1 == 1 {
                result = result.mul(self);
            }
            self = self.mul(self);
            exponent >>= 1;
        }
        result
    }
    /// Multiplicative inverse, absent for zero.
    ///
    /// Write the element as `A + B w` over the quadratic subfield `Fp[u] / (u^2 - 7)`, where `u =
    /// w^2`. Then `(A + B w)^-1 = (A - B w) / (A^2 - B^2 u)`.
    pub(crate) fn inv(self) -> Option<Self> {
        if self == Self::ZERO || !self.is_canonical() {
            return None;
        }
        let even = [self.coefficients[0], self.coefficients[2]];
        let odd = [self.coefficients[1], self.coefficients[3]];
        let even_squared = goldilocks_fp2_mul_v1(even, even);
        let odd_squared = goldilocks_fp2_mul_v1(odd, odd);
        let odd_squared_times_u = [
            odd_squared[1].mul(GOLDILOCKS_FP4_NONRESIDUE_V1),
            odd_squared[0],
        ];
        let denominator = [
            even_squared[0].sub(odd_squared_times_u[0]),
            even_squared[1].sub(odd_squared_times_u[1]),
        ];
        let denominator_inverse = goldilocks_fp2_inv_v1(denominator)?;
        let inverse_even = goldilocks_fp2_mul_v1(even, denominator_inverse);
        let inverse_odd = goldilocks_fp2_mul_v1(odd, denominator_inverse);
        Some(Self {
            coefficients: [
                inverse_even[0],
                GoldilocksFieldV1::ZERO.sub(inverse_odd[0]),
                inverse_even[1],
                GoldilocksFieldV1::ZERO.sub(inverse_odd[1]),
            ],
        })
    }
}
/// Exact sum of base-field values times extension coefficients, reduced once.
///
/// Each canonical product is below `2^128` and is accumulated as two 64-bit limbs per extension
/// coefficient, so no partial sum can overflow before `2^64` terms. [`Self::finish`] reduces the
/// limbs exactly, giving the same element as folding `sum.add(alpha.mul_base(value))` term by
/// term. The order of terms does not matter, and no input-dependent branch is taken.
#[derive(Clone, Copy, Default)]
pub(crate) struct GoldilocksFp4DotV1 {
    low: [u128; GOLDILOCKS_FP4_DEGREE_V1],
    high: [u128; GOLDILOCKS_FP4_DEGREE_V1],
}
impl GoldilocksFp4DotV1 {
    /// Add `coefficient * value`.
    #[inline]
    pub(crate) fn add_product(&mut self, coefficient: GoldilocksFp4V1, value: GoldilocksFieldV1) {
        debug_assert!(value.0 < GOLDILOCKS_MODULUS_V1);
        let value = u128::from(value.0);
        for ((low, high), part) in self
            .low
            .iter_mut()
            .zip(self.high.iter_mut())
            .zip(coefficient.coefficients)
        {
            debug_assert!(part.0 < GOLDILOCKS_MODULUS_V1);
            let product = value * u128::from(part.0);
            *low += product & u128::from(u64::MAX);
            *high += product >> 64;
        }
    }
    /// Add `coefficients[i] * values[i]` for every index both slices hold.
    #[inline]
    pub(crate) fn add_products(
        &mut self,
        coefficients: &[GoldilocksFp4V1],
        values: &[GoldilocksFieldV1],
    ) {
        for (coefficient, value) in coefficients.iter().zip(values) {
            self.add_product(*coefficient, *value);
        }
    }
    /// Reduce the accumulated sum: `high * 2^64 + low`, where `2^64 = 2^32 - 1 (mod p)`.
    pub(crate) fn finish(self) -> GoldilocksFp4V1 {
        let mut coefficients = [GoldilocksFieldV1::ZERO; GOLDILOCKS_FP4_DEGREE_V1];
        for (target, (low, high)) in coefficients
            .iter_mut()
            .zip(self.low.into_iter().zip(self.high))
        {
            *target = GoldilocksFieldV1::reduce(low)
                .add(GoldilocksFieldV1::reduce(high).mul(GoldilocksFieldV1(GOLDILOCKS_EPSILON_V1)));
        }
        GoldilocksFp4V1 { coefficients }
    }
}
fn goldilocks_fp2_mul_v1(
    left: [GoldilocksFieldV1; 2],
    right: [GoldilocksFieldV1; 2],
) -> [GoldilocksFieldV1; 2] {
    [
        left[0]
            .mul(right[0])
            .add(left[1].mul(right[1]).mul(GOLDILOCKS_FP4_NONRESIDUE_V1)),
        left[0].mul(right[1]).add(left[1].mul(right[0])),
    ]
}
fn goldilocks_fp2_inv_v1(value: [GoldilocksFieldV1; 2]) -> Option<[GoldilocksFieldV1; 2]> {
    let norm = value[0]
        .mul(value[0])
        .sub(value[1].mul(value[1]).mul(GOLDILOCKS_FP4_NONRESIDUE_V1));
    let norm_inverse = norm.inv()?;
    Some([
        value[0].mul(norm_inverse),
        GoldilocksFieldV1::ZERO.sub(value[1]).mul(norm_inverse),
    ])
}
/// Failure in protocol-neutral transparent-proof machinery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TransparentStarkErrorV1 {
    /// A catalog-bound protocol/profile/role/phase digest domain is invalid.
    #[error("transparent STARK digest domain is invalid")]
    InvalidDigestDomain,
    /// A power-of-two domain shape or degree bound is invalid.
    #[error("transparent STARK domain shape is invalid")]
    InvalidDomain,
    /// The requested FFT domain exceeds Goldilocks two-adicity.
    #[error("transparent STARK domain exceeds Goldilocks two-adicity")]
    DomainTooLarge,
    /// A required inverse does not exist.
    #[error("transparent STARK attempted to invert zero")]
    DivisionByZero,
    /// An encoded field value is not canonical.
    #[error("transparent STARK field encoding is non-canonical")]
    NonCanonicalField,
    /// A Merkle tree or opening has an invalid shape.
    #[error("transparent STARK Merkle shape is invalid")]
    InvalidMerkleShape,
    /// Canonical transcript framing overflowed.
    #[error("transparent STARK transcript frame length overflow")]
    FrameLengthOverflow,
    /// Fiat–Shamir sampling exhausted its fixed rejection bound.
    #[error("transparent STARK Fiat-Shamir rejection bound exhausted")]
    ChallengeSamplingExhausted,
    /// Unique query-index derivation exhausted its fixed work bound.
    #[error("transparent STARK query-index derivation exhausted")]
    QuerySamplingExhausted,
    /// The operating-system or injected random source failed.
    #[error("transparent STARK masking randomness is unavailable")]
    RandomnessUnavailable,
    /// A complete terminal polynomial exceeds the required degree.
    #[error("transparent STARK FRI terminal degree is too high")]
    FriDegree,
    /// A proof byte stream is truncated or has a trailing suffix.
    #[error("transparent STARK proof bytes are malformed")]
    MalformedProof,
    /// Exact bounded allocation failed.
    #[error("transparent STARK bounded allocation failed")]
    AllocationFailure,
    /// The configured grinding nonce does not meet its bit target.
    #[error("transparent STARK grinding nonce is invalid")]
    InvalidGrinding,
}
/// Derive the exact minimum Protocol-3 masking geometry.
///
/// This is Equation (3) of Haböck--Al Kindi, ePrint 2024/1037:
///
/// `2 * d * (e * n_DEEP + n_FRI) + n_FRI <= h`.
///
/// Here `h` counts coefficients because the sampled randomizer belongs to
/// `Fp[X]_<h`. A DEEP-free local subproof may pass zero for
/// `deep_query_count`; FRI still requires at least one query.
pub fn transparent_stark_zk_mask_geometry_v1(
    reduced_air_degree: usize,
    extension_degree: usize,
    deep_query_count: usize,
    fri_query_count: usize,
) -> Result<TransparentStarkZkMaskGeometryV1, TransparentStarkErrorV1> {
    if reduced_air_degree == 0 || extension_degree == 0 || fri_query_count == 0 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let extension_deep_queries = extension_degree
        .checked_mul(deep_query_count)
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let revealed_queries = extension_deep_queries
        .checked_add(fri_query_count)
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let minimum_mask_coefficients = 2_usize
        .checked_mul(reduced_air_degree)
        .and_then(|factor| factor.checked_mul(revealed_queries))
        .and_then(|implicit| implicit.checked_add(fri_query_count))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let minimum_mask_degree = minimum_mask_coefficients
        .checked_sub(1)
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    Ok(TransparentStarkZkMaskGeometryV1 {
        reduced_air_degree,
        extension_degree,
        deep_query_count,
        fri_query_count,
        minimum_mask_coefficients,
        minimum_mask_degree,
    })
}
/// Check a classical-ROM work-normalized BCS/Fiat--Shamir claim without rounding.
///
/// Half of the target error budget is assigned to round-by-round soundness and
/// half to the random-oracle term. For `Q <= 2^q`,
/// `3 * (Q + 1/Q) / 2^kappa < 2^(q + 3 - kappa)`, so the checked conditions
/// are `rbr_bits >= lambda + 1` and `q <= kappa - lambda - 4`.
pub fn checked_transparent_stark_work_security_v1(
    target_bits: u16,
    round_by_round_bits: u16,
    random_oracle_bits: u16,
    max_random_oracle_query_log2: u16,
) -> Result<TransparentStarkWorkSecurityV1, TransparentStarkErrorV1> {
    if target_bits == 0 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let minimum_round_by_round_bits = target_bits
        .checked_add(1)
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let maximum_query_log2 = random_oracle_bits
        .checked_sub(target_bits)
        .and_then(|remaining| remaining.checked_sub(4))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    if round_by_round_bits < minimum_round_by_round_bits
        || max_random_oracle_query_log2 > maximum_query_log2
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    Ok(TransparentStarkWorkSecurityV1 {
        target_bits,
        round_by_round_bits,
        random_oracle_bits,
        max_random_oracle_query_log2,
    })
}
/// Compute the primitive root for an exact power-of-two order.
pub fn goldilocks_primitive_root_v1(
    log_size: u8,
) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
    if u32::from(log_size) > GOLDILOCKS_TWO_ADICITY_V1 {
        return Err(TransparentStarkErrorV1::DomainTooLarge);
    }
    let order = 1_u128 << log_size;
    let root = GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1)
        .pow((u128::from(GOLDILOCKS_MODULUS_V1) - 1) / order);
    if root.pow(order) != GoldilocksFieldV1::ONE
        || (order > 1 && root.pow(order / 2) == GoldilocksFieldV1::ONE)
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    Ok(root)
}
/// Public work grain for CPU butterflies; no twiddle or witness array is allocated.
const FFT_BUTTERFLIES_PER_TASK_V1: usize = 1 << 10;
/// Small domains retain the serial path, including one-worker callers.
const FFT_PARALLEL_MIN_VALUES_V1: usize = 1 << 14;

/// Apply one contiguous butterfly window with its exact public starting power.
fn goldilocks_fft_window_v1<T>(
    left: &mut [T],
    right: &mut [T],
    mut twiddle: GoldilocksFieldV1,
    step: GoldilocksFieldV1,
    butterfly: &impl Fn(&mut T, &mut T, GoldilocksFieldV1),
) {
    for (even, odd) in left.iter_mut().zip(right) {
        butterfly(even, odd, twiddle);
        twiddle = twiddle.mul(step);
    }
}

/// Schedule disjoint in-place butterflies using only public domain geometry.
///
/// Small stages share a task to amortize scheduling. Large stages divide both
/// halves at matching public offsets, preserving parallelism even at the last
/// stage. Every starting power is computed exactly in the base field. There is
/// no parallel reduction, additional field buffer, or witness-dependent choice.
fn goldilocks_fft_stage_v1<T: Send, const PARALLEL_INNER: bool>(
    values: &mut [T],
    width: usize,
    step: GoldilocksFieldV1,
    powers: Option<&[GoldilocksFieldV1]>,
    butterfly: impl Fn(&mut T, &mut T, GoldilocksFieldV1) + Sync,
) {
    goldilocks_fft_stage_with_grain_v1::<T, PARALLEL_INNER, FFT_BUTTERFLIES_PER_TASK_V1>(
        values, width, step, powers, butterfly,
    );
}

/// Share the exact stage arithmetic with controlled, private task-grain tests.
/// Production always enters through the fixed 1024-butterfly wrapper above.
fn goldilocks_fft_stage_with_grain_v1<
    T: Send,
    const PARALLEL_INNER: bool,
    const BUTTERFLIES_PER_TASK: usize,
>(
    values: &mut [T],
    width: usize,
    step: GoldilocksFieldV1,
    powers: Option<&[GoldilocksFieldV1]>,
    butterfly: impl Fn(&mut T, &mut T, GoldilocksFieldV1) + Sync,
) {
    const {
        assert!(BUTTERFLIES_PER_TASK.is_power_of_two());
        assert!(BUTTERFLIES_PER_TASK <= usize::MAX / 2);
    }
    let stride = values.len() / width;
    let window = |left: &mut [T], right: &mut [T], first: usize| {
        if let Some(powers) = powers {
            for (offset, (even, odd)) in left.iter_mut().zip(right).enumerate() {
                butterfly(even, odd, powers[(first + offset) * stride]);
            }
        } else {
            let initial = if first == 0 {
                GoldilocksFieldV1::ONE
            } else {
                step.pow(first as u128)
            };
            goldilocks_fft_window_v1(left, right, initial, step, &butterfly);
        }
    };
    let serial_block = |block: &mut [T]| {
        for chunk in block.chunks_exact_mut(width) {
            let (left, right) = chunk.split_at_mut(width / 2);
            window(left, right, 0);
        }
    };
    if values.len() < FFT_PARALLEL_MIN_VALUES_V1 || rayon::current_num_threads() == 1 {
        serial_block(values);
    } else if !PARALLEL_INNER {
        // The caller already distributes bounded columns across workers. Keep
        // exactly the same public windows and starting powers without nesting
        // Rayon tasks inside each column or allocating another field buffer.
        if width <= 2 * BUTTERFLIES_PER_TASK {
            for block in values.chunks_mut(2 * BUTTERFLIES_PER_TASK) {
                serial_block(block);
            }
        } else {
            for chunk in values.chunks_exact_mut(width) {
                let (left, right) = chunk.split_at_mut(width / 2);
                for (index, (left, right)) in left
                    .chunks_mut(BUTTERFLIES_PER_TASK)
                    .zip(right.chunks_mut(BUTTERFLIES_PER_TASK))
                    .enumerate()
                {
                    let first = index * BUTTERFLIES_PER_TASK;
                    window(left, right, first);
                }
            }
        }
    } else if width <= 2 * BUTTERFLIES_PER_TASK {
        // Both widths are powers of two, so no group straddles a task boundary.
        values
            .par_chunks_mut(2 * BUTTERFLIES_PER_TASK)
            .for_each(serial_block);
    } else {
        values.par_chunks_exact_mut(width).for_each(|chunk| {
            let (left, right) = chunk.split_at_mut(width / 2);
            left.par_chunks_mut(BUTTERFLIES_PER_TASK)
                .zip(right.par_chunks_mut(BUTTERFLIES_PER_TASK))
                .enumerate()
                .for_each(|(index, (left, right))| {
                    let first = index * BUTTERFLIES_PER_TASK;
                    window(left, right, first);
                });
        });
    }
}

/// In-place radix-two FFT with nested stage parallelism; the test oracle for batch kernels.
#[cfg(test)]
pub fn goldilocks_fft_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fft_with_inner_parallelism_v1::<true>(values, root)
}
/// In-place FFT for a column whose bounded batch already owns parallelism.
/// Validation and arithmetic use the same kernel as the single-column route.
pub fn goldilocks_fft_coarse_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fft_with_inner_parallelism_v1::<false>(values, root)
}

/// Immutable public root powers shared by a bounded column batch.
///
/// The caller admits both this owner and its complete allocated capacity before
/// dispatch. No coefficient, mask, or private row is retained in this table.
pub struct GoldilocksFftPowersV1 {
    values: Vec<GoldilocksFieldV1>,
    root: GoldilocksFieldV1,
    size: usize,
}
impl GoldilocksFftPowersV1 {
    /// Minimum public payload, including the inline owner, before allocation.
    pub(crate) fn required_payload_bytes_v1(size: usize) -> Result<usize, TransparentStarkErrorV1> {
        if size == 0 || !size.is_power_of_two() {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        (size / 2)
            .checked_mul(core::mem::size_of::<GoldilocksFieldV1>())
            .and_then(|bytes| bytes.checked_add(core::mem::size_of::<Self>()))
            .ok_or(TransparentStarkErrorV1::AllocationFailure)
    }
    /// Construct exact powers of a public primitive root for one domain.
    pub(crate) fn new_v1(
        size: usize,
        root: GoldilocksFieldV1,
        admitted_payload_bytes: usize,
    ) -> Result<Self, TransparentStarkErrorV1> {
        if Self::required_payload_bytes_v1(size)? > admitted_payload_bytes {
            return Err(TransparentStarkErrorV1::AllocationFailure);
        }
        if root.0 >= GOLDILOCKS_MODULUS_V1
            || root.pow(size as u128) != GoldilocksFieldV1::ONE
            || (size > 1 && root.pow((size / 2) as u128) == GoldilocksFieldV1::ONE)
        {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(size / 2)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        let actual = values
            .capacity()
            .checked_mul(core::mem::size_of::<GoldilocksFieldV1>())
            .and_then(|bytes| bytes.checked_add(core::mem::size_of::<Self>()))
            .ok_or(TransparentStarkErrorV1::AllocationFailure)?;
        if actual > admitted_payload_bytes {
            return Err(TransparentStarkErrorV1::AllocationFailure);
        }
        let mut power = GoldilocksFieldV1::ONE;
        for _ in 0..size / 2 {
            values.push(power);
            power = power.mul(root);
        }
        Ok(Self { values, root, size })
    }
    /// Actual retained capacity plus inline owner, including any allocator excess.
    pub(crate) fn allocated_payload_bytes_v1(&self) -> Result<usize, TransparentStarkErrorV1> {
        self.values
            .capacity()
            .checked_mul(core::mem::size_of::<GoldilocksFieldV1>())
            .and_then(|bytes| bytes.checked_add(core::mem::size_of::<Self>()))
            .ok_or(TransparentStarkErrorV1::AllocationFailure)
    }
}

/// Coarse FFT using an admitted public power table and the original shared kernel.
pub fn goldilocks_fft_coarse_with_powers_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    powers: &GoldilocksFftPowersV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fft_with_powers_v1::<false>(values, root, Some(powers))
}

/// Coarse inverse FFT using a table constructed from the inverse public root.
/// Original root validation, inversion, domain checks and scaling retain their order.
pub fn goldilocks_ifft_coarse_with_powers_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    powers: &GoldilocksFftPowersV1,
) -> Result<(), TransparentStarkErrorV1> {
    if root.0 >= GOLDILOCKS_MODULUS_V1 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    goldilocks_fft_with_powers_v1::<false>(
        values,
        root.inv().ok_or(TransparentStarkErrorV1::DivisionByZero)?,
        Some(powers),
    )?;
    let inverse_size = GoldilocksFieldV1::reduce(values.len() as u128)
        .inv()
        .ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    for value in values {
        *value = value.mul(inverse_size);
    }
    Ok(())
}

fn goldilocks_fft_with_inner_parallelism_v1<const PARALLEL_INNER: bool>(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fft_with_powers_v1::<PARALLEL_INNER>(values, root, None)
}

fn goldilocks_fft_butterfly_v1(
    even: &mut GoldilocksFieldV1,
    odd: &mut GoldilocksFieldV1,
    twiddle: GoldilocksFieldV1,
) {
    let scaled_odd = odd.mul(twiddle);
    let original_even = *even;
    *even = original_even.add(scaled_odd);
    *odd = original_even.sub(scaled_odd);
}

fn goldilocks_fft_with_powers_v1<const PARALLEL_INNER: bool>(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    powers: Option<&GoldilocksFftPowersV1>,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fft_with_stage_v1(values, root, powers, |values, width, step, powers| {
        goldilocks_fft_stage_v1::<_, PARALLEL_INNER>(
            values,
            width,
            step,
            powers,
            goldilocks_fft_butterfly_v1,
        );
    })
}

/// Keep domain validation, canonicality and bit reversal shared with task-grain tests.
fn goldilocks_fft_with_stage_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    powers: Option<&GoldilocksFftPowersV1>,
    mut stage: impl FnMut(
        &mut [GoldilocksFieldV1],
        usize,
        GoldilocksFieldV1,
        Option<&[GoldilocksFieldV1]>,
    ),
) -> Result<(), TransparentStarkErrorV1> {
    let size = values.len();
    if size == 0
        || !size.is_power_of_two()
        || root.0 >= GOLDILOCKS_MODULUS_V1
        || root.pow(size as u128) != GoldilocksFieldV1::ONE
        || (size > 1 && root.pow((size / 2) as u128) == GoldilocksFieldV1::ONE)
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if powers.is_some_and(|powers| powers.size != size || powers.root != root) {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if values.iter().any(|value| value.0 >= GOLDILOCKS_MODULUS_V1) {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let mut reversed = 0_usize;
    for index in 1..size {
        let mut bit = size >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if index < reversed {
            values.swap(index, reversed);
        }
    }
    let mut width = 2_usize;
    while width <= size {
        let step = root.pow((size / width) as u128);
        stage(
            values,
            width,
            step,
            powers.map(|powers| powers.values.as_slice()),
        );
        width <<= 1;
    }
    Ok(())
}
/// In-place inverse radix-two FFT.
pub fn goldilocks_ifft_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_ifft_with_inner_parallelism_v1::<true>(values, root)
}
/// In-place inverse FFT for a column in an already parallel bounded batch.
pub fn goldilocks_ifft_coarse_v1(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_ifft_with_inner_parallelism_v1::<false>(values, root)
}

fn goldilocks_ifft_with_inner_parallelism_v1<const PARALLEL_INNER: bool>(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    if root.0 >= GOLDILOCKS_MODULUS_V1 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    goldilocks_fft_with_inner_parallelism_v1::<PARALLEL_INNER>(
        values,
        root.inv().ok_or(TransparentStarkErrorV1::DivisionByZero)?,
    )?;
    let inverse_size = GoldilocksFieldV1::reduce(values.len() as u128)
        .inv()
        .ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    for value in values {
        *value = value.mul(inverse_size);
    }
    Ok(())
}
/// Evaluate coefficients over one shifted radix-two domain.
pub fn goldilocks_evaluate_coset_v1(
    coefficients: &[GoldilocksFieldV1],
    size: usize,
    root: GoldilocksFieldV1,
    shift: GoldilocksFieldV1,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    goldilocks_evaluate_coset_with_inner_parallelism_v1::<true>(coefficients, size, root, shift)
}

fn goldilocks_evaluate_coset_with_inner_parallelism_v1<const PARALLEL_INNER: bool>(
    coefficients: &[GoldilocksFieldV1],
    size: usize,
    root: GoldilocksFieldV1,
    shift: GoldilocksFieldV1,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    if coefficients.len() > size
        || size == 0
        || !size.is_power_of_two()
        || shift == GoldilocksFieldV1::ZERO
        || shift.0 >= GOLDILOCKS_MODULUS_V1
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if coefficients
        .iter()
        .any(|coefficient| coefficient.0 >= GOLDILOCKS_MODULUS_V1)
    {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    // Keep the original dense kernel for small or nearly full polynomials.
    // Large fourfold-or-greater expansions have enough public zero suffix to
    // amortize DIF traversal; MAIN's common22 geometries all meet this bound.
    let use_prefix_fft = size >= 1 << 18 && coefficients.len() <= size / 4;
    if use_prefix_fft {
        // Reject malformed roots before populating witness-bearing output.
        // Coefficient validation retains its original precedence.
        if root.0 >= GOLDILOCKS_MODULUS_V1
            || root.pow(size as u128) != GoldilocksFieldV1::ONE
            || (size > 1 && root.pow((size / 2) as u128) == GoldilocksFieldV1::ONE)
        {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
    }
    let mut evaluations = vec![GoldilocksFieldV1::ZERO; size];
    let mut shift_power = GoldilocksFieldV1::ONE;
    for (target, coefficient) in evaluations.iter_mut().zip(coefficients.iter().copied()) {
        *target = coefficient.mul(shift_power);
        shift_power = shift_power.mul(shift);
    }
    if use_prefix_fft {
        // Only the public coefficient extent selects work; neither coefficient
        // values nor masked trace contents are inspected.
        goldilocks_fft_zero_padded_v1::<PARALLEL_INNER>(&mut evaluations, root, coefficients.len());
    } else {
        goldilocks_fft_with_inner_parallelism_v1::<PARALLEL_INNER>(&mut evaluations, root)?;
    }
    Ok(evaluations)
}

/// Transform a validated coefficient prefix followed by caller-initialized zeros.
/// DIF preserves that public prefix bound in both children, allowing the zero
/// suffix butterflies to be omitted. One final in-place permutation restores
/// natural evaluation order; no field allocation or secret-dependent work is added.
fn goldilocks_fft_zero_padded_v1<const PARALLEL_INNER: bool>(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    prefix: usize,
) {
    goldilocks_fft_prefix_dif_v1::<PARALLEL_INNER>(values, root, prefix);
    let size = values.len();
    let mut reversed = 0_usize;
    for index in 1..size {
        let mut bit = size >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if index < reversed {
            values.swap(index, reversed);
        }
    }
}

/// Infallible DIF over disjoint slices after domain and coefficient validation.
fn goldilocks_fft_prefix_dif_v1<const PARALLEL_INNER: bool>(
    values: &mut [GoldilocksFieldV1],
    root: GoldilocksFieldV1,
    prefix: usize,
) {
    if values.len() == 1 || prefix == 0 {
        return;
    }
    let half = values.len() / 2;
    let pairs = prefix.min(half);
    let (left, right) = values.split_at_mut(half);
    let mut twiddle = GoldilocksFieldV1::ONE;
    for (even, odd) in left[..pairs].iter_mut().zip(&mut right[..pairs]) {
        let original_even = *even;
        let original_odd = *odd;
        *even = original_even.add(original_odd);
        *odd = original_even.sub(original_odd).mul(twiddle);
        twiddle = twiddle.mul(root);
    }
    let child_root = root.mul(root);
    // Split by the public remaining output extent, including short prefixes:
    // those prefixes still expand to the entire output domain. Coarse recursive
    // tasks avoid a second nested task set for individual butterfly windows.
    if PARALLEL_INNER && half >= FFT_PARALLEL_MIN_VALUES_V1 / 2 && rayon::current_num_threads() > 1
    {
        rayon::join(
            || goldilocks_fft_prefix_dif_v1::<PARALLEL_INNER>(left, child_root, pairs),
            || goldilocks_fft_prefix_dif_v1::<PARALLEL_INNER>(right, child_root, pairs),
        );
    } else {
        goldilocks_fft_prefix_dif_v1::<PARALLEL_INNER>(left, child_root, pairs);
        goldilocks_fft_prefix_dif_v1::<PARALLEL_INNER>(right, child_root, pairs);
    }
}

#[cfg(test)]
#[path = "transparent_stark_prefix_fft_tests.rs"]
mod prefix_fft_tests;

// Native arithmetic is production-gated; x86 test controls can still import the
// single primitive owner in feature-off builds without enabling its dispatch.
#[cfg(all(target_arch = "x86_64", any(feature = "simd", test)))]
#[path = "transparent_stark_goldilocks_avx2.rs"]
pub(crate) mod goldilocks_avx2;

/// Compile-time result policy for the shared DIF arithmetic and recursion.
///
/// Unobserved calls return unit in every build. Explicit test controls retain
/// public counts; no production observation state or runtime choice is added.
pub(crate) mod dif_output {
    #[cfg(test)]
    use super::dif_test_counts::Counts;

    mod sealed {
        /// Limit output policies to unit and the explicit test-only counters.
        pub trait Sealed {}

        impl Sealed for () {}

        #[cfg(test)]
        impl Sealed for super::Counts {}
    }

    /// Static result type; test-only methods never enter production arithmetic.
    pub(crate) trait DifOutputV1: sealed::Sealed + Copy + Default + Send + Sync {
        /// Whether an explicit test requested actual loop observation.
        #[cfg(test)]
        const OBSERVED: bool;
        /// Preserve the actual native window result in an observed traversal.
        #[cfg(all(test, feature = "simd", target_arch = "x86_64"))]
        fn from_counts(counts: Counts) -> Self;
        /// Record one completed four-field native iteration.
        #[cfg(all(test, target_arch = "x86_64"))]
        fn record_vector(&mut self);
        /// Record one completed scalar pair on the admitted native route.
        #[cfg(test)]
        fn record_scalar(&mut self);
        /// Combine disjoint public counts at existing scheduling joins.
        #[cfg(test)]
        fn plus(self, other: Self) -> Self;
    }

    impl DifOutputV1 for () {
        #[cfg(test)]
        const OBSERVED: bool = false;
        #[cfg(all(test, feature = "simd", target_arch = "x86_64"))]
        #[inline]
        fn from_counts(_: Counts) -> Self {}
        #[cfg(all(test, target_arch = "x86_64"))]
        #[inline]
        fn record_vector(&mut self) {}
        #[cfg(test)]
        #[inline]
        fn record_scalar(&mut self) {}
        #[cfg(test)]
        #[inline]
        fn plus(self, _: Self) -> Self {}
    }

    #[cfg(test)]
    impl DifOutputV1 for Counts {
        const OBSERVED: bool = true;
        #[cfg(all(test, feature = "simd", target_arch = "x86_64"))]
        #[inline]
        fn from_counts(counts: Counts) -> Self {
            counts
        }
        #[cfg(all(test, target_arch = "x86_64"))]
        #[inline]
        fn record_vector(&mut self) {
            self.vector_blocks += 1;
        }
        #[inline]
        fn record_scalar(&mut self) {
            self.scalar_pairs += 1;
        }
        #[inline]
        fn plus(self, other: Self) -> Self {
            Counts::plus(self, other)
        }
    }
}

/// Invocation-local public loop counts used only by explicit native controls.
#[cfg(test)]
pub(crate) mod dif_test_counts {
    /// Actual native iterations in an explicitly observed test invocation.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// Four-field AVX2 loop iterations.
        pub(crate) vector_blocks: usize,
        /// Scalar pairs in native tiny windows or incomplete suffixes.
        pub(crate) scalar_pairs: usize,
    }

    impl Counts {
        /// Combine disjoint public work, without reducing private field values.
        pub(crate) fn plus(self, other: Self) -> Self {
            Self {
                vector_blocks: self.vector_blocks + other.vector_blocks,
                scalar_pairs: self.scalar_pairs + other.scalar_pairs,
            }
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
#[path = "transparent_stark_avx2_test_kernel.rs"]
pub(crate) mod avx2_test_kernel;

#[cfg(test)]
#[path = "transparent_stark_fft_grain_tests.rs"]
mod fft_grain_tests;

/// In-place radix-two FFT over the quartic Goldilocks extension.
///
/// The evaluation domain remains in the base field, so roots and twiddles are
/// embedded rather than sampled from the extension.
pub fn goldilocks_fp4_fft_v1(
    values: &mut [GoldilocksFp4V1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    goldilocks_fp4_fft_with_stage_v1(values, root, |values, width, step| {
        goldilocks_fft_stage_v1::<_, true>(values, width, step, None, |even, odd, twiddle| {
            let scaled_odd = (*odd).mul_base(twiddle);
            let original_even = *even;
            *even = original_even.add(scaled_odd);
            *odd = original_even.sub(scaled_odd);
        });
    })
}

/// Preserve the extension transform's exact admission and permutation for all grains.
fn goldilocks_fp4_fft_with_stage_v1(
    values: &mut [GoldilocksFp4V1],
    root: GoldilocksFieldV1,
    mut stage: impl FnMut(&mut [GoldilocksFp4V1], usize, GoldilocksFieldV1),
) -> Result<(), TransparentStarkErrorV1> {
    let size = values.len();
    if size == 0
        || !size.is_power_of_two()
        || root.0 >= GOLDILOCKS_MODULUS_V1
        || root.pow(size as u128) != GoldilocksFieldV1::ONE
        || (size > 1 && root.pow((size / 2) as u128) == GoldilocksFieldV1::ONE)
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if values.iter().any(|value| !value.is_canonical()) {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let mut reversed = 0_usize;
    for index in 1..size {
        let mut bit = size >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if index < reversed {
            values.swap(index, reversed);
        }
    }
    let mut width = 2_usize;
    while width <= size {
        let step = root.pow((size / width) as u128);
        stage(values, width, step);
        width <<= 1;
    }
    Ok(())
}
/// In-place inverse radix-two FFT over the quartic Goldilocks extension.
pub fn goldilocks_fp4_ifft_v1(
    values: &mut [GoldilocksFp4V1],
    root: GoldilocksFieldV1,
) -> Result<(), TransparentStarkErrorV1> {
    if root.0 >= GOLDILOCKS_MODULUS_V1 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    goldilocks_fp4_fft_v1(
        values,
        root.inv().ok_or(TransparentStarkErrorV1::DivisionByZero)?,
    )?;
    let inverse_size = GoldilocksFieldV1::reduce(values.len() as u128)
        .inv()
        .ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    for value in values {
        *value = value.mul_base(inverse_size);
    }
    Ok(())
}
/// Evaluate quartic-extension coefficients over one shifted base-field domain.
pub fn goldilocks_fp4_evaluate_coset_v1(
    coefficients: &[GoldilocksFp4V1],
    size: usize,
    root: GoldilocksFieldV1,
    shift: GoldilocksFieldV1,
) -> Result<Vec<GoldilocksFp4V1>, TransparentStarkErrorV1> {
    if coefficients.len() > size
        || size == 0
        || !size.is_power_of_two()
        || shift == GoldilocksFieldV1::ZERO
        || shift.0 >= GOLDILOCKS_MODULUS_V1
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if coefficients.iter().any(|value| !value.is_canonical()) {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let mut evaluations = zeroize::Zeroizing::new(vec![GoldilocksFp4V1::ZERO; size]);
    let mut shift_power = GoldilocksFieldV1::ONE;
    for (target, coefficient) in evaluations.iter_mut().zip(coefficients.iter().copied()) {
        *target = coefficient.mul_base(shift_power);
        shift_power = shift_power.mul(shift);
    }
    goldilocks_fp4_fft_v1(&mut evaluations, root)?;
    Ok(core::mem::take(&mut *evaluations))
}
/// Batch-invert a non-empty collection using one field inversion.
pub fn goldilocks_batch_invert_v1(
    values: &mut [GoldilocksFieldV1],
) -> Result<(), TransparentStarkErrorV1> {
    if values.is_empty() {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if values.iter().any(|value| value.0 >= GOLDILOCKS_MODULUS_V1) {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let mut prefixes = Vec::new();
    prefixes
        .try_reserve_exact(values.len())
        .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
    let mut product = GoldilocksFieldV1::ONE;
    for value in values.iter().copied() {
        if value == GoldilocksFieldV1::ZERO {
            return Err(TransparentStarkErrorV1::DivisionByZero);
        }
        prefixes.push(product);
        product = product.mul(value);
    }
    let mut inverse = product
        .inv()
        .ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    for index in (0..values.len()).rev() {
        let value = values[index];
        values[index] = inverse.mul(prefixes[index]);
        inverse = inverse.mul(value);
    }
    Ok(())
}
/// Draw one unbiased canonical Goldilocks field element.
pub fn random_goldilocks_v1<R: TryRng>(
    rng: &mut R,
) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
    for _ in 0..MAX_FIELD_REJECTION_ATTEMPTS_V1 {
        let mut bytes = zeroize::Zeroizing::new([0_u8; 8]);
        rng.try_fill_bytes(bytes.as_mut())
            .map_err(|_| TransparentStarkErrorV1::RandomnessUnavailable)?;
        if let Some(value) = GoldilocksFieldV1::canonical(u64::from_le_bytes(*bytes)) {
            return Ok(value);
        }
    }
    Err(TransparentStarkErrorV1::RandomnessUnavailable)
}
/// Draw one uniform quartic-extension element, including zero.
pub fn random_goldilocks_fp4_v1<R: TryRng>(
    rng: &mut R,
) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
    let mut coefficients = zeroize::Zeroizing::new([GoldilocksFieldV1::ZERO; 4]);
    for coefficient in coefficients.iter_mut() {
        *coefficient = random_goldilocks_v1(rng)?;
    }
    GoldilocksFp4V1::from_coefficients(*coefficients)
        .ok_or(TransparentStarkErrorV1::NonCanonicalField)
}
/// Draw one uniform nonzero quartic-extension element.
#[cfg(test)]
pub fn random_nonzero_goldilocks_fp4_v1<R: TryRng>(
    rng: &mut R,
) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
    for _ in 0..MAX_FIELD_REJECTION_ATTEMPTS_V1 {
        let value = random_goldilocks_fp4_v1(rng)?;
        if value != GoldilocksFp4V1::ZERO {
            return Ok(value);
        }
    }
    Err(TransparentStarkErrorV1::RandomnessUnavailable)
}
/// Interpolate one native trace column and apply an exact replayable mask.
///
/// For a native domain of size `n`, the returned polynomial is `T(X) + r(X) * (X^n - 1)`. Its
/// ascending coefficient vector has exactly `n + r.len()` entries, including canonical trailing
/// zero coefficients. Keeping this operation separate from coset evaluation lets bounded provers
/// retain the much smaller polynomial while replaying commitments on more than one verifier-derived
/// evaluation domain.
pub fn masked_trace_coefficients_with_mask_v1(
    base_column: &[GoldilocksFieldV1],
    base_log_size: u8,
    mask: &[GoldilocksFieldV1],
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    if mask.is_empty() {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if mask
        .iter()
        .any(|coefficient| coefficient.0 >= GOLDILOCKS_MODULUS_V1)
    {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let base_size = 1_usize
        .checked_shl(u32::from(base_log_size))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let coefficient_count = base_size
        .checked_add(mask.len())
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    if base_column.len() != base_size {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let base_root = goldilocks_primitive_root_v1(base_log_size)?;
    let mut coefficients = ZeroizingGoldilocksValuesV1(Vec::new());
    coefficients
        .try_reserve_exact(coefficient_count)
        .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
    coefficients.extend_from_slice(base_column);
    goldilocks_ifft_v1(&mut coefficients, base_root)?;
    coefficients.resize(coefficient_count, GoldilocksFieldV1::ZERO);
    for (degree, random) in mask.iter().copied().enumerate() {
        coefficients[degree] = coefficients[degree].sub(random);
        coefficients[base_size + degree] = coefficients[base_size + degree].add(random);
    }
    Ok(coefficients.into_inner())
}
/// Evaluate retained masked trace coefficients on one canonical generator coset.
///
/// The evaluation domain may be smaller than the eventual commitment domain,
/// but it must contain every coefficient and remain disjoint from both the
/// native trace subgroup and its own evaluation subgroup.
pub fn masked_trace_coefficients_on_coset_v1(
    coefficients: &[GoldilocksFieldV1],
    base_log_size: u8,
    evaluation_log_size: u8,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    masked_trace_coefficients_on_coset_with_inner_parallelism_v1::<true>(
        coefficients,
        base_log_size,
        evaluation_log_size,
    )
}

/// Diagnostic-only alternative for a bounded batch that owns outer parallelism.
/// Production dispatch remains on the original inner-parallel function above.
#[cfg(test)]
pub fn masked_trace_coefficients_on_coset_coarse_for_test_v1(
    coefficients: &[GoldilocksFieldV1],
    base_log_size: u8,
    evaluation_log_size: u8,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    masked_trace_coefficients_on_coset_with_inner_parallelism_v1::<false>(
        coefficients,
        base_log_size,
        evaluation_log_size,
    )
}

fn masked_trace_coefficients_on_coset_with_inner_parallelism_v1<const PARALLEL_INNER: bool>(
    coefficients: &[GoldilocksFieldV1],
    base_log_size: u8,
    evaluation_log_size: u8,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    let base_size = 1_usize
        .checked_shl(u32::from(base_log_size))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    let evaluation_size = 1_usize
        .checked_shl(u32::from(evaluation_log_size))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    if coefficients.is_empty()
        || coefficients.len() > evaluation_size
        || evaluation_size <= base_size
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let evaluation_root = goldilocks_primitive_root_v1(evaluation_log_size)?;
    let shift = GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1);
    if shift.pow(base_size as u128) == GoldilocksFieldV1::ONE
        || shift.pow(evaluation_size as u128) == GoldilocksFieldV1::ONE
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    goldilocks_evaluate_coset_with_inner_parallelism_v1::<PARALLEL_INNER>(
        coefficients,
        evaluation_size,
        evaluation_root,
        shift,
    )
}
/// Interpolate and mask one trace column before evaluating its LDE.
///
/// The mask is `r(X) * (X^n - 1)`, so every base-domain trace value is unchanged while all queried
/// coset values are randomized. `mask_degree` is inclusive.
pub fn masked_trace_lde_column_with_mask_v1(
    base_column: &[GoldilocksFieldV1],
    base_log_size: u8,
    lde_log_size: u8,
    mask: &[GoldilocksFieldV1],
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    let coefficients = ZeroizingGoldilocksValuesV1(masked_trace_coefficients_with_mask_v1(
        base_column,
        base_log_size,
        mask,
    )?);
    // These coefficients interpolate the native witness. The guard wipes them on success,
    // ordinary failure, and unwind before a Rayon worker can return allocator storage to a
    // long-lived pool.
    masked_trace_coefficients_on_coset_v1(&coefficients, base_log_size, lde_log_size)
}
struct ZeroizingGoldilocksValuesV1(Vec<GoldilocksFieldV1>);
impl ZeroizingGoldilocksValuesV1 {
    fn into_inner(mut self) -> Vec<GoldilocksFieldV1> {
        core::mem::take(&mut self.0)
    }
}
impl core::ops::Deref for ZeroizingGoldilocksValuesV1 {
    type Target = Vec<GoldilocksFieldV1>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for ZeroizingGoldilocksValuesV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for ZeroizingGoldilocksValuesV1 {
    fn drop(&mut self) {
        for coefficient in &mut self.0 {
            coefficient.zeroize_v1();
        }
    }
}
/// Exact public tables for interpolating native columns, one column per worker.
///
/// Batch provers that spread many columns across workers transform each column on one thread.
/// A shared table of inverse-root powers replaces the kernel's running twiddle product with table
/// reads. Every result equals [`masked_trace_coefficients_with_mask_v1`] exactly.
pub(crate) struct GoldilocksColumnInterpolatorV1 {
    base_root: GoldilocksFieldV1,
    inverse_powers: GoldilocksFftPowersV1,
    base_size: usize,
}
impl GoldilocksColumnInterpolatorV1 {
    /// Tables for the native subgroup of `2^base_log_size` rows.
    pub(crate) fn new_v1(base_log_size: u8) -> Result<Self, TransparentStarkErrorV1> {
        let base_size = 1_usize
            .checked_shl(u32::from(base_log_size))
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        let base_root = goldilocks_primitive_root_v1(base_log_size)?;
        let inverse_powers = GoldilocksFftPowersV1::new_v1(
            base_size,
            base_root
                .inv()
                .ok_or(TransparentStarkErrorV1::DivisionByZero)?,
            GoldilocksFftPowersV1::required_payload_bytes_v1(base_size)?,
        )?;
        Ok(Self {
            base_root,
            inverse_powers,
            base_size,
        })
    }

    /// `T(X) + mask(X) * (X^n - 1)` for the column's interpolant `T`; an empty mask adds nothing.
    /// The witness-interpolating vector stays guarded until the caller releases it.
    fn coefficients_v1(
        &self,
        base_column: &[GoldilocksFieldV1],
        mask: &[GoldilocksFieldV1],
    ) -> Result<ZeroizingGoldilocksValuesV1, TransparentStarkErrorV1> {
        if mask
            .iter()
            .any(|coefficient| coefficient.0 >= GOLDILOCKS_MODULUS_V1)
        {
            return Err(TransparentStarkErrorV1::NonCanonicalField);
        }
        let coefficient_count = self
            .base_size
            .checked_add(mask.len())
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        if base_column.len() != self.base_size {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        let mut coefficients = ZeroizingGoldilocksValuesV1(Vec::new());
        coefficients
            .try_reserve_exact(coefficient_count)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        coefficients.extend_from_slice(base_column);
        goldilocks_ifft_coarse_with_powers_v1(
            &mut coefficients,
            self.base_root,
            &self.inverse_powers,
        )?;
        coefficients.resize(coefficient_count, GoldilocksFieldV1::ZERO);
        for (degree, random) in mask.iter().copied().enumerate() {
            coefficients[degree] = coefficients[degree].sub(random);
            coefficients[self.base_size + degree] =
                coefficients[self.base_size + degree].add(random);
        }
        Ok(coefficients)
    }

    /// Exactly [`masked_trace_coefficients_with_mask_v1`], computed on the calling worker.
    pub(crate) fn masked_coefficients_v1(
        &self,
        base_column: &[GoldilocksFieldV1],
        mask: &[GoldilocksFieldV1],
    ) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
        if mask.is_empty() {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        Ok(self.coefficients_v1(base_column, mask)?.into_inner())
    }
}
/// Multiply an ordinary field element by a public twiddle stored as `w*R mod p`.
/// For `R = 2^64` and `p = R - 2^32 + 1`, `(2^32 + 1) * p = 1 mod R`.
/// Thus `t = x*(w*R mod p)` and `m*p` have identical low limbs, and
/// `(t - m*p)/R` equals `x*w mod p`. Both high limbs are below `p`.
#[inline]
fn multiply_column_twiddle_v1(
    x: GoldilocksFieldV1,
    scaled: GoldilocksFieldV1,
) -> GoldilocksFieldV1 {
    let t = u128::from(x.0) * u128::from(scaled.0);
    let low = t as u64;
    let m = low.wrapping_add(low << 32);
    let correction = u128::from(m) * u128::from(GOLDILOCKS_MODULUS_V1);
    GoldilocksFieldV1((t >> 64) as u64).sub(GoldilocksFieldV1((correction >> 64) as u64))
}

/// The column transform keeps the witness in ordinary canonical form at every stage.
fn column_fft_butterfly_v1(
    even: &mut GoldilocksFieldV1,
    odd: &mut GoldilocksFieldV1,
    scaled_twiddle: GoldilocksFieldV1,
) {
    let scaled_odd = multiply_column_twiddle_v1(*odd, scaled_twiddle);
    let original_even = *even;
    *even = original_even.add(scaled_odd);
    *odd = original_even.sub(scaled_odd);
}

/// Exact public tables for canonical-coset LDEs of native columns, one column per worker.
///
/// Root and coset-shift power tables replace the kernels' running products. Every masked result
/// equals [`masked_trace_lde_column_with_mask_v1`] exactly, and every public result equals the
/// coset evaluation of the column's interpolant.
pub(crate) struct GoldilocksColumnLdeTablesV1 {
    interpolator: GoldilocksColumnInterpolatorV1,
    lde_root: GoldilocksFieldV1,
    /// Forward powers in Montgomery form, consumed only by `multiply_column_twiddle_v1`.
    scaled_lde_powers: Vec<GoldilocksFieldV1>,
    /// `g^0, ..., g^(n + max_mask_len - 1)` for the canonical coset generator `g`.
    shift_powers: Vec<GoldilocksFieldV1>,
    lde_size: usize,
}
impl GoldilocksColumnLdeTablesV1 {
    /// Tables for `2^base_log_size` native rows, masks of at most `max_mask_len` coefficients,
    /// and the canonical generator coset of `2^lde_log_size` points.
    pub(crate) fn new_v1(
        base_log_size: u8,
        lde_log_size: u8,
        max_mask_len: usize,
    ) -> Result<Self, TransparentStarkErrorV1> {
        let base_size = 1_usize
            .checked_shl(u32::from(base_log_size))
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        let lde_size = 1_usize
            .checked_shl(u32::from(lde_log_size))
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        let coefficient_limit = base_size
            .checked_add(max_mask_len)
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        if lde_size <= base_size || coefficient_limit > lde_size {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        let interpolator = GoldilocksColumnInterpolatorV1::new_v1(base_log_size)?;
        let lde_root = goldilocks_primitive_root_v1(lde_log_size)?;
        let shift = GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1);
        if shift.pow(base_size as u128) == GoldilocksFieldV1::ONE
            || shift.pow(lde_size as u128) == GoldilocksFieldV1::ONE
        {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        // Reuse the admitted public table allocation. Its ordinary root order
        // has already been validated, and R mod p is exactly 2^32 - 1.
        let mut scaled_lde_powers = GoldilocksFftPowersV1::new_v1(
            lde_size,
            lde_root,
            GoldilocksFftPowersV1::required_payload_bytes_v1(lde_size)?,
        )?
        .values;
        for power in &mut scaled_lde_powers {
            *power = power.mul(GoldilocksFieldV1(GOLDILOCKS_EPSILON_V1));
        }
        let mut shift_powers = Vec::new();
        shift_powers
            .try_reserve_exact(coefficient_limit)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        let mut power = GoldilocksFieldV1::ONE;
        for _ in 0..coefficient_limit {
            shift_powers.push(power);
            power = power.mul(shift);
        }
        Ok(Self {
            interpolator,
            lde_root,
            scaled_lde_powers,
            shift_powers,
            lde_size,
        })
    }

    /// Interpolate the masked column once for both the commitment and the DEEP opening.
    pub(crate) fn masked_lde_with_coefficients_v1(
        &self,
        base_column: &[GoldilocksFieldV1],
        mask: &[GoldilocksFieldV1],
    ) -> Result<(Vec<GoldilocksFieldV1>, Vec<GoldilocksFieldV1>), TransparentStarkErrorV1> {
        let coefficients = ZeroizingGoldilocksValuesV1(
            self.interpolator
                .masked_coefficients_v1(base_column, mask)?,
        );
        let evaluations = self.coset_evaluations_v1(&coefficients)?;
        Ok((evaluations, coefficients.into_inner()))
    }

    /// Unmasked canonical-coset LDE of one public column, computed on the calling worker.
    pub(crate) fn public_lde_column_v1(
        &self,
        base_column: &[GoldilocksFieldV1],
    ) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
        let coefficients = self.interpolator.coefficients_v1(base_column, &[])?;
        self.coset_evaluations_v1(&coefficients)
    }

    fn coset_evaluations_v1(
        &self,
        coefficients: &[GoldilocksFieldV1],
    ) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
        if coefficients.len() > self.shift_powers.len() {
            return Err(TransparentStarkErrorV1::InvalidDomain);
        }
        // The scaled coefficients still determine the witness polynomial; keep them guarded
        // until the transform has replaced them with committed coset values.
        let mut evaluations = ZeroizingGoldilocksValuesV1(Vec::new());
        evaluations
            .try_reserve_exact(self.lde_size)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        evaluations.resize(self.lde_size, GoldilocksFieldV1::ZERO);
        if coefficients.is_empty() {
            return Ok(evaluations.into_inner());
        }

        // With k the largest power of two <= the public coefficient count, split
        // P(X) by degree modulo k. Each residue has at most two coefficients.
        // After bit reversal, the first log2(N/k) radix-two stages therefore
        // evaluate a + bY on the (N/k)-th roots. Missing b gives a constant
        // block. Construct those blocks directly, including the coset scaling.
        let residue_count = 1_usize << coefficients.len().ilog2();
        let block_len = self.lde_size / residue_count;
        let reverse_shift = usize::BITS - self.lde_size.ilog2();
        for (index, block) in evaluations.chunks_exact_mut(block_len).enumerate() {
            // N >= 2 (the LDE strictly extends the native domain).
            let degree = (index * block_len).reverse_bits() >> reverse_shift;
            let low = coefficients[degree].mul(self.shift_powers[degree]);
            if let Some(high) = coefficients.get(degree + residue_count) {
                let high = high.mul(self.shift_powers[degree + residue_count]);
                let (left, right) = block.split_at_mut(block_len / 2);
                for (j, (even, odd)) in left.iter_mut().zip(right).enumerate() {
                    let term =
                        multiply_column_twiddle_v1(high, self.scaled_lde_powers[j * residue_count]);
                    *even = low.add(term);
                    *odd = low.sub(term);
                }
            } else {
                block.fill(low);
            }
        }

        let mut width = block_len;
        while width < self.lde_size {
            width *= 2;
            let stride = self.lde_size / width;
            let step = self.lde_root.pow(stride as u128);
            goldilocks_fft_stage_v1::<_, false>(
                &mut evaluations,
                width,
                step,
                Some(&self.scaled_lde_powers),
                column_fft_butterfly_v1,
            );
        }
        Ok(evaluations.into_inner())
    }
}
/// Replayable zero-knowledge mask for one streamed trace column.
pub struct ReplayableTraceMaskV1 {
    coefficients: Vec<GoldilocksFieldV1>,
}
impl ReplayableTraceMaskV1 {
    /// Exact coefficients in ascending degree order.
    pub(crate) fn coefficients(&self) -> &[GoldilocksFieldV1] {
        &self.coefficients
    }
}
impl Drop for ReplayableTraceMaskV1 {
    fn drop(&mut self) {
        #[cfg(test)]
        let observed_nonzero = tests::observe_trace_mask_before_erasure_v1(&self.coefficients);
        for coefficient in &mut self.coefficients {
            coefficient.zeroize_v1();
        }
        #[cfg(test)]
        tests::observe_trace_mask_after_erasure_v1(observed_nonzero, &self.coefficients);
    }
}
/// Sample and retain the exact mask coefficients for one replayable column.
///
/// Streaming provers keep these few coefficients until post-query openings are reconstructed,
/// instead of retaining the entire LDE column. Callers should drop them as soon as proof
/// construction completes; [`Drop`] overwrites the backing allocation before release.
pub fn sample_trace_mask_v1<R: TryRng>(
    mask_degree: usize,
    rng: &mut R,
) -> Result<ReplayableTraceMaskV1, TransparentStarkErrorV1> {
    let mask_len = mask_degree
        .checked_add(1)
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    // Own every draw before a later entropy failure or unwind can release it.
    let mut mask = ReplayableTraceMaskV1 {
        coefficients: Vec::new(),
    };
    mask.coefficients
        .try_reserve_exact(mask_len)
        .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
    for _ in 0..mask_len {
        mask.coefficients.push(random_goldilocks_v1(rng)?);
    }
    Ok(mask)
}
/// Interpolate, sample a fresh mask, and evaluate one trace column's LDE.
#[cfg(test)]
pub fn masked_trace_lde_column_v1<R: TryRng>(
    base_column: &[GoldilocksFieldV1],
    base_log_size: u8,
    lde_log_size: u8,
    mask_degree: usize,
    rng: &mut R,
) -> Result<Vec<GoldilocksFieldV1>, TransparentStarkErrorV1> {
    let mask = sample_trace_mask_v1(mask_degree, rng)?;
    masked_trace_lde_column_with_mask_v1(
        base_column,
        base_log_size,
        lde_log_size,
        mask.coefficients(),
    )
}
fn exact12_catalog_commitment_bytes_v1() -> [u8; 32] {
    PRIVACY_EXACT12_CATALOG_COMMITMENT_BYTES_V1
}

/// Hash one fully typed native-STARK frame with the opaque SHA3-384 digest.
pub fn privacy_outer_digest_frame_v1(
    context: TransparentStarkDigestContextV1,
    role: &[u8],
    phase: &[u8],
    level: u64,
    index: u64,
    counter: u64,
    fields: &[&[u8]],
) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1> {
    context.validate()?;
    if role.is_empty()
        || phase.is_empty()
        || u16::try_from(role.len()).is_err()
        || u16::try_from(phase.len()).is_err()
    {
        return Err(TransparentStarkErrorV1::InvalidDigestDomain);
    }
    let catalog =
        crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1();
    PrivacyOuterFrameV1::new(
        PrivacyOuterDomainV1 {
            catalog: &catalog,
            protocol: context.protocol_label_v1(),
            profile: context.profile,
            proof_scope: context.proof_scope,
            role,
            phase,
            level,
            index,
            counter,
        },
        fields,
    )
    .map(|frame| frame.hash())
    .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)
}

/// Scalar stream-framing oracle used only by byte-parity controls.
#[cfg(test)]
pub fn privacy_outer_last_field_stream_v1(
    context: TransparentStarkDigestContextV1,
    role: &[u8],
    phase: &[u8],
    position: (u64, u64, u64),
    prefix_fields: &[&[u8]],
    final_field_len: usize,
) -> Result<PrivacyOuterLastFieldStreamV1, TransparentStarkErrorV1> {
    let (level, index, counter) = position;
    context.validate()?;
    if role.is_empty()
        || phase.is_empty()
        || u16::try_from(role.len()).is_err()
        || u16::try_from(phase.len()).is_err()
    {
        return Err(TransparentStarkErrorV1::InvalidDigestDomain);
    }
    let catalog =
        crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1();
    PrivacyOuterLastFieldStreamV1::new(
        PrivacyOuterDomainV1 {
            catalog: &catalog,
            protocol: context.protocol_label_v1(),
            profile: context.profile,
            proof_scope: context.proof_scope,
            role,
            phase,
            level,
            index,
            counter,
        },
        prefix_fields,
        final_field_len,
    )
    .map_err(|_| TransparentStarkErrorV1::FrameLengthOverflow)
}

/// Map a canonical digest-stream failure without exposing an alternate hash path.
pub const fn map_digest_stream_error_v1(
    error: PrivacyOuterLastFieldStreamErrorV1,
) -> TransparentStarkErrorV1 {
    match error {
        PrivacyOuterLastFieldStreamErrorV1::FramingLimitExceeded
        | PrivacyOuterLastFieldStreamErrorV1::InputOverrun { .. }
        | PrivacyOuterLastFieldStreamErrorV1::InputUnderrun { .. } => {
            TransparentStarkErrorV1::FrameLengthOverflow
        }
    }
}

/// Domain-separated binary SHA3-384 byte Merkle tree.
#[derive(Clone, Debug)]
pub struct PrivacyOuterMerkleTreeV1 {
    levels: Vec<Vec<PrivacyOuterDigestV1>>,
}
impl PrivacyOuterMerkleTreeV1 {
    /// Commit a non-empty power-of-two leaf vector.
    pub(crate) fn from_leaves(
        leaves: Vec<PrivacyOuterDigestV1>,
        context: TransparentStarkDigestContextV1,
        node_role: &'static [u8],
    ) -> Result<Self, TransparentStarkErrorV1> {
        context.validate()?;
        if leaves.is_empty()
            || !leaves.len().is_power_of_two()
            || node_role.is_empty()
            || u16::try_from(node_role.len()).is_err()
        {
            return Err(TransparentStarkErrorV1::InvalidMerkleShape);
        }
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(
                usize::try_from(leaves.len().ilog2())
                    .ok()
                    .and_then(|depth| depth.checked_add(1))
                    .ok_or(TransparentStarkErrorV1::InvalidMerkleShape)?,
            )
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        levels.push(leaves);
        while levels.last().map_or(0, Vec::len) > 1 {
            let parent_level = u64::try_from(levels.len())
                .map_err(|_| TransparentStarkErrorV1::InvalidMerkleShape)?;
            let previous = levels
                .last()
                .ok_or(TransparentStarkErrorV1::InvalidMerkleShape)?;
            // The SHA3 sponge state through the level number is common to every parent.
            // The index and the two length-framed child digests are absorbed after the clone.
            let catalog = TransparentStarkDigestContextV1::catalog_v1();
            let prefix = PrivacyOuterDomainPrefixV1::new(context.domain_v1(
                &catalog,
                node_role,
                MERKLE_NODE_PHASE_V1,
                parent_level,
                0,
                0,
            )?)
            .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)?;
            let next = if let [left, right] = previous.as_slice() {
                vec![
                    prefix
                        .hash_at_with_counter(0, 0, &[left.as_bytes(), right.as_bytes()])
                        .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)?,
                ]
            } else {
                let paired = prefix
                    .pair_prefix_v1()
                    .map_err(map_digest_stream_error_v1)?;
                let (groups, remainder) = previous.as_chunks::<4>();
                debug_assert!(remainder.is_empty());
                let mut parents = vec![PrivacyOuterDigestV1::default(); previous.len() / 2];
                let output = parents.as_chunks_mut::<2>().0;
                let hash_pair = |(i, (out, children)): (usize, (&mut [_; 2], &[_; 4]))| {
                    *out = paired.merkle_parents_v1(2 * i as u64, children);
                };
                if groups.len() == 1 || rayon::current_num_threads() == 1 {
                    output
                        .iter_mut()
                        .zip(groups)
                        .enumerate()
                        .for_each(hash_pair);
                } else {
                    output
                        .par_iter_mut()
                        .zip(groups.par_iter())
                        .enumerate()
                        .for_each(hash_pair);
                }
                parents
            };
            levels.push(next);
        }
        Ok(Self { levels })
    }
    /// Exact allocated tree storage, including all retained vector capacities.
    /// Callers can charge this public commitment owner alongside private LDEs.
    pub(crate) fn allocated_payload_bytes_v1(&self) -> Result<usize, TransparentStarkErrorV1> {
        let lists = self
            .levels
            .capacity()
            .checked_mul(core::mem::size_of::<Vec<PrivacyOuterDigestV1>>())
            .and_then(|bytes| bytes.checked_add(core::mem::size_of::<Self>()))
            .ok_or(TransparentStarkErrorV1::AllocationFailure)?;
        self.levels.iter().try_fold(lists, |sum, level| {
            level
                .capacity()
                .checked_mul(core::mem::size_of::<PrivacyOuterDigestV1>())
                .and_then(|bytes| sum.checked_add(bytes))
                .ok_or(TransparentStarkErrorV1::AllocationFailure)
        })
    }
    /// Root digest.
    pub(crate) fn root(&self) -> PrivacyOuterDigestV1 {
        self.levels[self.levels.len() - 1][0]
    }
    /// Leaf-to-root sibling path.
    pub(crate) fn path(
        &self,
        mut index: usize,
    ) -> Result<Vec<PrivacyOuterDigestV1>, TransparentStarkErrorV1> {
        if index >= self.levels[0].len() {
            return Err(TransparentStarkErrorV1::InvalidMerkleShape);
        }
        let mut path = Vec::new();
        path.try_reserve_exact(self.levels.len() - 1)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        for level in &self.levels[..self.levels.len() - 1] {
            path.push(level[index ^ 1]);
            index >>= 1;
        }
        Ok(path)
    }
}
/// Hash one binary Merkle node with an engine-fixed role domain.
pub fn privacy_outer_merkle_node_v1(
    context: TransparentStarkDigestContextV1,
    node_role: &[u8],
    level: u64,
    index: u64,
    left: PrivacyOuterDigestV1,
    right: PrivacyOuterDigestV1,
) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1> {
    #[cfg(test)]
    if let Some(answer) =
        super::apz1_rom_model::lookup(context, node_role, level, index, left, right)
    {
        return Ok(answer);
    }
    privacy_outer_digest_frame_v1(
        context,
        node_role,
        MERKLE_NODE_PHASE_V1,
        level,
        index,
        0,
        &[&left.to_bytes(), &right.to_bytes()],
    )
}
/// Verify one exact binary Merkle path.
#[cfg(test)]
pub fn verify_privacy_outer_merkle_path_v1(
    context: TransparentStarkDigestContextV1,
    node_role: &[u8],
    root: PrivacyOuterDigestV1,
    mut leaf: PrivacyOuterDigestV1,
    mut index: usize,
    path: &[PrivacyOuterDigestV1],
    expected_depth: usize,
) -> Result<(), TransparentStarkErrorV1> {
    context.validate()?;
    if node_role.is_empty()
        || u16::try_from(node_role.len()).is_err()
        || path.len() != expected_depth
    {
        return Err(TransparentStarkErrorV1::InvalidMerkleShape);
    }
    for (path_level, sibling) in path.iter().copied().enumerate() {
        let parent_index = index >> 1;
        leaf = if index & 1 == 0 {
            privacy_outer_merkle_node_v1(
                context,
                node_role,
                u64::try_from(path_level + 1)
                    .map_err(|_| TransparentStarkErrorV1::InvalidMerkleShape)?,
                u64::try_from(parent_index)
                    .map_err(|_| TransparentStarkErrorV1::InvalidMerkleShape)?,
                leaf,
                sibling,
            )?
        } else {
            privacy_outer_merkle_node_v1(
                context,
                node_role,
                u64::try_from(path_level + 1)
                    .map_err(|_| TransparentStarkErrorV1::InvalidMerkleShape)?,
                u64::try_from(parent_index)
                    .map_err(|_| TransparentStarkErrorV1::InvalidMerkleShape)?,
                sibling,
                leaf,
            )?
        };
        index = parent_index;
    }
    if index != 0 || leaf != root {
        return Err(TransparentStarkErrorV1::InvalidMerkleShape);
    }
    Ok(())
}
/// Hash an unambiguous role-and-field frame.
#[cfg(test)]
pub fn goldilocks_frame_v1(
    context: TransparentStarkDigestContextV1,
    role: &[u8],
    level: u64,
    index: u64,
    fields: &[&[u8]],
) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1> {
    privacy_outer_digest_frame_v1(context, role, FRAME_PHASE_V1, level, index, 0, fields)
}
/// Stateful framed Fiat–Shamir transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentTranscriptV1 {
    context: TransparentStarkDigestContextV1,
    state: PrivacyOuterDigestV1,
    challenge_counter: u64,
}
impl TransparentTranscriptV1 {
    /// Initialize with the engine suite, complete profile digest, and exact public-input digest.
    pub(crate) fn new(
        context: TransparentStarkDigestContextV1,
        engine_suite: &[u8],
        profile_digest: &PrivacyOuterDigestV1,
        public_input_digest: &PrivacyOuterDigestV1,
    ) -> Result<Self, TransparentStarkErrorV1> {
        if engine_suite.is_empty() {
            return Err(TransparentStarkErrorV1::FrameLengthOverflow);
        }
        let profile_digest = profile_digest.to_bytes();
        let public_input_digest = public_input_digest.to_bytes();
        Ok(Self {
            context,
            state: privacy_outer_digest_frame_v1(
                context,
                TRANSCRIPT_INIT_DOMAIN_V1,
                b"initialize",
                0,
                0,
                0,
                &[engine_suite, &profile_digest, &public_input_digest],
            )?,
            challenge_counter: 0,
        })
    }
    /// Absorb one labeled message and reset the local challenge counter.
    pub(crate) fn absorb(
        &mut self,
        label: &[u8],
        fields: &[&[u8]],
    ) -> Result<(), TransparentStarkErrorV1> {
        if label.is_empty() {
            return Err(TransparentStarkErrorV1::InvalidDigestDomain);
        }
        let message = privacy_outer_digest_frame_v1(
            self.context,
            b"transcript-message",
            label,
            0,
            0,
            self.challenge_counter,
            fields,
        )?;
        self.state = privacy_outer_digest_frame_v1(
            self.context,
            TRANSCRIPT_ABSORB_DOMAIN_V1,
            label,
            0,
            0,
            self.challenge_counter,
            &[&self.state.to_bytes(), &message.to_bytes()],
        )?;
        self.challenge_counter = 0;
        Ok(())
    }
    /// Current transcript state for query/grinding derivation.
    pub(crate) const fn state(&self) -> PrivacyOuterDigestV1 {
        self.state
    }
    /// Exact catalog/protocol/profile context bound to this transcript.
    pub(crate) const fn context(&self) -> TransparentStarkDigestContextV1 {
        self.context
    }
    /// Derive one unbiased nonzero Goldilocks challenge.
    pub(crate) fn challenge_field(
        &mut self,
        label: &[u8],
    ) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
        let context = self.context;
        self.challenge_field_with_oracle(label, |state, label, counter, attempt| {
            privacy_outer_digest_frame_v1(
                context,
                TRANSCRIPT_CHALLENGE_DOMAIN_V1,
                label,
                0,
                attempt,
                counter,
                &[state.as_bytes()],
            )
        })
    }
    fn challenge_field_with_oracle(
        &mut self,
        label: &[u8],
        mut oracle: impl FnMut(
            PrivacyOuterDigestV1,
            &[u8],
            u64,
            u64,
        ) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1>,
    ) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
        for attempt in 0..MAX_FIELD_REJECTION_ATTEMPTS_V1 {
            let digest = oracle(self.state, label, self.challenge_counter, attempt)?;
            let candidate = u64::from_be_bytes(
                digest.as_bytes()[..8]
                    .try_into()
                    .expect("eight-byte prefix"),
            );
            if let Some(field) = GoldilocksFieldV1::canonical(candidate)
                && field != GoldilocksFieldV1::ZERO
            {
                let accepted_counter = self.challenge_counter;
                let next_counter = self
                    .challenge_counter
                    .checked_add(1)
                    .ok_or(TransparentStarkErrorV1::ChallengeSamplingExhausted)?;
                let next_state = privacy_outer_digest_frame_v1(
                    self.context,
                    TRANSCRIPT_ABSORB_DOMAIN_V1,
                    label,
                    0,
                    0,
                    accepted_counter,
                    &[&self.state.to_bytes(), &digest.to_bytes()],
                )?;
                self.state = next_state;
                self.challenge_counter = next_counter;
                return Ok(field);
            }
        }
        Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
    }
    /// Derive one uniform challenge in the quartic Goldilocks extension.
    ///
    /// Four consecutive big-endian words are accepted only when every coefficient is canonical. FRI and
    /// polynomial identity theorems sample the whole challenge field, including zero; callers that
    /// need an invertible or out-of-domain value state that as a predicate via
    /// [`Self::challenge_fp4_where`].
    pub(crate) fn challenge_fp4(
        &mut self,
        label: &[u8],
    ) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
        self.challenge_fp4_where(label, |_| true)
    }

    /// Derive the exact scalar challenge sequence while reusing its public domain prefixes.
    ///
    /// Every challenge still depends on the previously absorbed state. Only the
    /// invariant framing through level is cached; index, counter, state,
    /// all 48 accepted digest bytes and accepted-digest absorption remain unchanged.
    pub(crate) fn challenge_fp4_sequence(
        &mut self,
        label: &[u8],
        count: usize,
    ) -> Result<Vec<GoldilocksFp4V1>, TransparentStarkErrorV1> {
        if count == 0 {
            return Ok(Vec::new());
        }
        self.context.validate()?;
        let catalog =
            crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1(
            );
        let domain =
            self.context
                .domain_v1(&catalog, TRANSCRIPT_FP4_CHALLENGE_DOMAIN_V1, label, 0, 0, 0)?;
        let prefix = PrivacyOuterDomainPrefixV1::new(domain)
            .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
        for _ in 0..count {
            values.push(self.challenge_fp4_with_oracle_and_predicate(
                label,
                |state, _, counter, attempt| {
                    prefix
                        .hash_at_with_counter(attempt, counter, &[state.as_bytes()])
                        .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)
                },
                |_| true,
            )?);
        }
        Ok(values)
    }
    /// Derive a uniform quartic challenge satisfying an additional deterministic public predicate.
    ///
    /// DEEP protocols use this to exclude their base and evaluation domains
    /// without absorbing a rejected candidate or introducing modulo bias.
    pub(crate) fn challenge_fp4_where(
        &mut self,
        label: &[u8],
        predicate: impl FnMut(GoldilocksFp4V1) -> bool,
    ) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
        let context = self.context;
        self.challenge_fp4_with_oracle_and_predicate(
            label,
            |state, label, counter, attempt| {
                privacy_outer_digest_frame_v1(
                    context,
                    TRANSCRIPT_FP4_CHALLENGE_DOMAIN_V1,
                    label,
                    0,
                    attempt,
                    counter,
                    &[&state.to_bytes()],
                )
            },
            predicate,
        )
    }
    #[cfg(test)]
    fn challenge_fp4_with_oracle(
        &mut self,
        label: &[u8],
        mut oracle: impl FnMut(
            PrivacyOuterDigestV1,
            &[u8],
            u64,
            u64,
        ) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1>,
    ) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
        self.challenge_fp4_with_oracle_and_predicate(label, &mut oracle, |_| true)
    }
    fn challenge_fp4_with_oracle_and_predicate(
        &mut self,
        label: &[u8],
        mut oracle: impl FnMut(
            PrivacyOuterDigestV1,
            &[u8],
            u64,
            u64,
        ) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1>,
        mut predicate: impl FnMut(GoldilocksFp4V1) -> bool,
    ) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
        for attempt in 0..MAX_FIELD_REJECTION_ATTEMPTS_V1 {
            let digest = oracle(self.state, label, self.challenge_counter, attempt)?;
            let words = core::array::from_fn(|i| {
                u64::from_be_bytes(
                    digest.as_bytes()[8 * i..8 * i + 8]
                        .try_into()
                        .expect("eight-byte coefficient"),
                )
            });
            if let Some(field) = GoldilocksFp4V1::canonical(words)
                && predicate(field)
            {
                let accepted_counter = self.challenge_counter;
                let next_counter = self
                    .challenge_counter
                    .checked_add(1)
                    .ok_or(TransparentStarkErrorV1::ChallengeSamplingExhausted)?;
                let next_state = privacy_outer_digest_frame_v1(
                    self.context,
                    TRANSCRIPT_ABSORB_DOMAIN_V1,
                    label,
                    0,
                    0,
                    accepted_counter,
                    &[&self.state.to_bytes(), &digest.to_bytes()],
                )?;
                self.state = next_state;
                self.challenge_counter = next_counter;
                return Ok(field);
            }
        }
        Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
    }
}
/// Derive unique unbiased query indices for a power-of-two domain.
pub fn derive_unique_query_indices_v1(
    context: TransparentStarkDigestContextV1,
    seed: &PrivacyOuterDigestV1,
    domain_size: usize,
    query_count: usize,
) -> Result<Vec<usize>, TransparentStarkErrorV1> {
    context.validate()?;
    if domain_size == 0
        || !domain_size.is_power_of_two()
        || query_count == 0
        || query_count > domain_size
    {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let mut indices = Vec::new();
    indices
        .try_reserve_exact(query_count)
        .map_err(|_| TransparentStarkErrorV1::AllocationFailure)?;
    // A sparse swap table implements the first `query_count` steps of a Fisher--Yates shuffle
    // without allocating the complete domain. This gives every ordered set of distinct indices
    // the same probability and cannot exhibit coupon-collector exhaustion for dense queries.
    let mut swaps = BTreeMap::new();
    let mut counter = 0_u64;
    for query_number in 0..query_count {
        let remaining = domain_size
            .checked_sub(query_number)
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        let offset =
            derive_bounded_query_offset_v1(context, seed, query_number, &mut counter, remaining)?;
        let draw = query_number
            .checked_add(offset)
            .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
        let selected = swaps.get(&draw).copied().unwrap_or(draw);
        let replacement = swaps.get(&query_number).copied().unwrap_or(query_number);
        swaps.insert(draw, replacement);
        indices.push(selected);
    }
    Ok(indices)
}
fn derive_bounded_query_offset_v1(
    context: TransparentStarkDigestContextV1,
    seed: &PrivacyOuterDigestV1,
    query_number: usize,
    counter: &mut u64,
    bound: usize,
) -> Result<usize, TransparentStarkErrorV1> {
    let query_number =
        u64::try_from(query_number).map_err(|_| TransparentStarkErrorV1::InvalidDomain)?;
    let bound = u64::try_from(bound).map_err(|_| TransparentStarkErrorV1::InvalidDomain)?;
    let offset = bounded_query_offset_with_oracle_v1(counter, bound, |counter| {
        privacy_outer_digest_frame_v1(
            context,
            QUERY_INDEX_DOMAIN_V1,
            b"fisher-yates-offset",
            0,
            query_number,
            counter,
            &[seed.as_bytes(), &bound.to_be_bytes()],
        )
    })?;
    usize::try_from(offset).map_err(|_| TransparentStarkErrorV1::InvalidDomain)
}
fn bounded_query_offset_with_oracle_v1(
    counter: &mut u64,
    bound: u64,
    mut oracle: impl FnMut(u64) -> Result<PrivacyOuterDigestV1, TransparentStarkErrorV1>,
) -> Result<u64, TransparentStarkErrorV1> {
    if bound == 0 {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let bound = u128::from(bound);
    let source_space = 1_u128 << 64;
    let acceptance_limit = source_space - source_space % bound;
    for _ in 0..MAX_QUERY_INDEX_REJECTION_ATTEMPTS_V1 {
        let digest = oracle(*counter)?;
        *counter = counter
            .checked_add(1)
            .ok_or(TransparentStarkErrorV1::QuerySamplingExhausted)?;
        let raw = u128::from(u64::from_be_bytes(
            digest.as_bytes()[..8]
                .try_into()
                .expect("eight-byte prefix"),
        ));
        if raw < acceptance_limit {
            return u64::try_from(raw % bound).map_err(|_| TransparentStarkErrorV1::InvalidDomain);
        }
    }
    Err(TransparentStarkErrorV1::QuerySamplingExhausted)
}
/// Compute one binary FRI fold.
#[cfg(test)]
pub fn fri_fold_pair_v1(
    low: GoldilocksFieldV1,
    high: GoldilocksFieldV1,
    beta: GoldilocksFieldV1,
    x: GoldilocksFieldV1,
) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
    let inverse_x = x.inv().ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    fri_fold_pair_with_inverse_x_v1(low, high, beta, inverse_x)
}
/// Compute one binary FRI fold when the caller already tracks `x^-1`.
///
/// Provers fold an entire multiplicative coset in order and can update the inverse point with one
/// multiplication per entry. Keeping that optimization here avoids duplicating the
/// consensus-critical fold equation in each relation-specific engine.
#[cfg(test)]
pub fn fri_fold_pair_with_inverse_x_v1(
    low: GoldilocksFieldV1,
    high: GoldilocksFieldV1,
    beta: GoldilocksFieldV1,
    inverse_x: GoldilocksFieldV1,
) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
    let inverse_two = GoldilocksFieldV1(2)
        .inv()
        .ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    let even = low.add(high).mul(inverse_two);
    let odd = low.sub(high).mul(inverse_two).mul(inverse_x);
    Ok(even.add(beta.mul(odd)))
}
/// Compute one binary FRI fold over the quartic Goldilocks extension.
pub fn fri_fold_pair_fp4_v1(
    low: GoldilocksFp4V1,
    high: GoldilocksFp4V1,
    beta: GoldilocksFp4V1,
    x: GoldilocksFieldV1,
) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
    if x.0 >= GOLDILOCKS_MODULUS_V1 {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let inverse_x = x.inv().ok_or(TransparentStarkErrorV1::DivisionByZero)?;
    fri_fold_pair_with_inverse_x_fp4_v1(low, high, beta, inverse_x)
}
/// Compute one quartic-extension FRI fold with a tracked base-domain `x^-1`.
pub fn fri_fold_pair_with_inverse_x_fp4_v1(
    low: GoldilocksFp4V1,
    high: GoldilocksFp4V1,
    beta: GoldilocksFp4V1,
    inverse_x: GoldilocksFieldV1,
) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
    if !low.is_canonical()
        || !high.is_canonical()
        || !beta.is_canonical()
        || inverse_x.0 >= GOLDILOCKS_MODULUS_V1
    {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    if inverse_x == GoldilocksFieldV1::ZERO {
        return Err(TransparentStarkErrorV1::DivisionByZero);
    }
    // Factor 1/2 outside the fold. For canonical a, its field half is
    // floor(a/2) + (a mod 2) * ((p+1)/2), always in [0,p).
    let sum = low
        .add(high)
        .add(beta.mul(low.sub(high)).mul_base(inverse_x));
    Ok(GoldilocksFp4V1 {
        coefficients: sum
            .coefficients
            .map(|a| GoldilocksFieldV1((a.0 >> 1) + (a.0 & 1) * GOLDILOCKS_MODULUS_V1.div_ceil(2))),
    })
}
/// Check the entire terminal FRI polynomial against an exact degree bound.
#[cfg(test)]
pub fn ensure_fri_terminal_degree_v1(
    values: &[GoldilocksFieldV1],
    log_size: u8,
    degree_bound: usize,
) -> Result<(), TransparentStarkErrorV1> {
    let expected = 1_usize
        .checked_shl(u32::from(log_size))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    if values.len() != expected || degree_bound >= expected {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    let root = goldilocks_primitive_root_v1(log_size)?;
    let mut coefficients = values.to_vec();
    goldilocks_ifft_v1(&mut coefficients, root)?;
    if coefficients[degree_bound + 1..]
        .iter()
        .any(|coefficient| *coefficient != GoldilocksFieldV1::ZERO)
    {
        return Err(TransparentStarkErrorV1::FriDegree);
    }
    Ok(())
}
/// Check an entire quartic-extension FRI terminal against an exact degree.
pub fn ensure_fri_terminal_degree_fp4_v1(
    values: &[GoldilocksFp4V1],
    log_size: u8,
    degree_bound: usize,
) -> Result<(), TransparentStarkErrorV1> {
    let expected = 1_usize
        .checked_shl(u32::from(log_size))
        .ok_or(TransparentStarkErrorV1::InvalidDomain)?;
    if values.len() != expected || degree_bound >= expected {
        return Err(TransparentStarkErrorV1::InvalidDomain);
    }
    if values.iter().any(|value| !value.is_canonical()) {
        return Err(TransparentStarkErrorV1::NonCanonicalField);
    }
    let root = goldilocks_primitive_root_v1(log_size)?;
    let mut coefficients = values.to_vec();
    goldilocks_fp4_ifft_v1(&mut coefficients, root)?;
    if coefficients[degree_bound + 1..]
        .iter()
        .any(|coefficient| *coefficient != GoldilocksFp4V1::ZERO)
    {
        return Err(TransparentStarkErrorV1::FriDegree);
    }
    Ok(())
}
/// Search for the smallest nonce meeting an exact leading-zero-bit target.
pub fn grind_nonce_v1(
    context: TransparentStarkDigestContextV1,
    transcript_seed: &PrivacyOuterDigestV1,
    grinding_bits: u8,
) -> Result<u64, TransparentStarkErrorV1> {
    if grinding_bits > 63 {
        return Err(TransparentStarkErrorV1::InvalidGrinding);
    }
    context.validate()?;
    let catalog =
        crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1();
    let prefix = PrivacyOuterDomainPrefixV1::new(context.domain_v1(
        &catalog,
        GRINDING_DOMAIN_V1,
        b"proof-of-work-nonce",
        0,
        0,
        0,
    )?)
    .ok_or(TransparentStarkErrorV1::FrameLengthOverflow)?;
    if grinding_bits == 0 {
        return Ok(0);
    }
    let frame = prefix
        .pair_prefix_v1()
        .map_err(map_digest_stream_error_v1)?
        .nonce_frame_v1(transcript_seed);
    first_nonce_in_ordered_parallel_chunks_v1(0, |nonces| {
        frame
            .leading_words_v1(nonces)
            .map(|word| word.leading_zeros() >= u32::from(grinding_bits))
    })
    .ok_or(TransparentStarkErrorV1::InvalidGrinding)
}

fn first_nonce_in_ordered_parallel_chunks_v1<Accept>(
    mut chunk_start: u64,
    accept: Accept,
) -> Option<u64>
where
    Accept: Fn([u64; 2]) -> [bool; 2] + Sync,
{
    loop {
        let chunk_end = chunk_start.saturating_add(GRINDING_PARALLEL_CHUNK_SIZE_V1 - 1);
        let pair_count = (chunk_end - chunk_start) / 2 + 1;
        if let Some(nonce) = (0..pair_count)
            .into_par_iter()
            .filter_map(|index| {
                let first = chunk_start + 2 * index;
                let second = first.saturating_add(1).min(chunk_end);
                let [a, b] = accept([first, second]);
                a.then_some(first).or_else(|| b.then_some(second))
            })
            .min()
        {
            return Some(nonce);
        }
        if chunk_end == u64::MAX {
            return None;
        }
        chunk_start = chunk_end + 1;
    }
}
/// Verify a transcript grinding nonce.
pub fn verify_grinding_nonce_v1(
    context: TransparentStarkDigestContextV1,
    transcript_seed: &PrivacyOuterDigestV1,
    grinding_bits: u8,
    nonce: u64,
) -> Result<(), TransparentStarkErrorV1> {
    if grinding_bits > 63 {
        return Err(TransparentStarkErrorV1::InvalidGrinding);
    }
    let digest = privacy_outer_digest_frame_v1(
        context,
        GRINDING_DOMAIN_V1,
        b"proof-of-work-nonce",
        0,
        nonce,
        0,
        &[transcript_seed.as_bytes()],
    )?;
    let prefix = u64::from_be_bytes(
        digest.as_bytes()[..8]
            .try_into()
            .expect("eight-byte prefix"),
    );
    if prefix.leading_zeros() < u32::from(grinding_bits) {
        return Err(TransparentStarkErrorV1::InvalidGrinding);
    }
    Ok(())
}
/// Strict fixed-shape proof reader.
pub struct ExactProofReaderV1<'a> {
    bytes: &'a [u8],
    offset: usize,
}
impl<'a> ExactProofReaderV1<'a> {
    /// Construct over one size-capped proof slice.
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }
    /// Read an exact byte array.
    pub(crate) fn take<const N: usize>(&mut self) -> Result<[u8; N], TransparentStarkErrorV1> {
        let end = self
            .offset
            .checked_add(N)
            .ok_or(TransparentStarkErrorV1::MalformedProof)?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or(TransparentStarkErrorV1::MalformedProof)?;
        self.offset = end;
        bytes
            .try_into()
            .map_err(|_| TransparentStarkErrorV1::MalformedProof)
    }
    /// Read big-endian `u16`.
    pub(crate) fn u16(&mut self) -> Result<u16, TransparentStarkErrorV1> {
        self.take().map(u16::from_be_bytes)
    }
    /// Read big-endian `u32`.
    pub(crate) fn u32(&mut self) -> Result<u32, TransparentStarkErrorV1> {
        self.take().map(u32::from_be_bytes)
    }
    /// Read big-endian `u64`.
    pub(crate) fn u64(&mut self) -> Result<u64, TransparentStarkErrorV1> {
        self.take().map(u64::from_be_bytes)
    }
    /// Read one canonical Goldilocks value.
    pub(crate) fn field(&mut self) -> Result<GoldilocksFieldV1, TransparentStarkErrorV1> {
        GoldilocksFieldV1::canonical(self.u64()?).ok_or(TransparentStarkErrorV1::NonCanonicalField)
    }
    /// Read one canonically encoded quartic-extension value.
    pub(crate) fn fp4(&mut self) -> Result<GoldilocksFp4V1, TransparentStarkErrorV1> {
        GoldilocksFp4V1::from_coefficients([
            self.field()?,
            self.field()?,
            self.field()?,
            self.field()?,
        ])
        .ok_or(TransparentStarkErrorV1::NonCanonicalField)
    }
    /// Require exact end-of-input.
    pub(crate) fn finish(self) -> Result<(), TransparentStarkErrorV1> {
        if self.offset == self.bytes.len() {
            Ok(())
        } else {
            Err(TransparentStarkErrorV1::MalformedProof)
        }
    }
}
/// Append big-endian fixed integers to a canonical proof.
pub fn append_u16_v1(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
/// Append big-endian fixed integers to a canonical proof.
pub fn append_u32_v1(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
/// Append big-endian fixed integers to a canonical proof.
pub fn append_u64_v1(bytes: &mut Vec<u8>, value: u64) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
/// Append one canonical quartic-extension value.
pub fn append_goldilocks_fp4_v1(bytes: &mut Vec<u8>, value: GoldilocksFp4V1) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng as _;
    use rand_chacha::ChaCha12Rng;
    const TEST_DIGEST_CONTEXT_V1: TransparentStarkDigestContextV1 =
        TransparentStarkDigestContextV1::new(
            PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
            b"aggregate-test-profile-v1",
        );
    #[test]
    fn packed_air_cells_match_scalar_weights_in_both_fields() {
        use GoldilocksFieldV1 as F;
        fn check<A: PolynomialAirFieldV1 + Eq + core::fmt::Debug>(cells: &[A]) {
            for width in 0..=64 {
                // Horner evaluation is independent of both shift-based implementations.
                let expected = cells[..width]
                    .iter()
                    .rev()
                    .fold(A::ZERO, |acc, &cell| acc.add(acc).add(cell));
                assert_eq!(A::pack_bits_v1(&cells[..width]), expected, "width {width}");
            }
        }
        let max = F(GOLDILOCKS_MODULUS_V1 - 1);
        check(&[max; 64]);
        let mixed: [F; 64] =
            core::array::from_fn(|i| [F::ZERO, F::ONE, max, F(37 + i as u64)][i % 4]);
        check(&mixed);
        check(&mixed.map(|cell| {
            GoldilocksFp4V1::from_coefficients([cell, max, cell.add(F::ONE), F::ONE]).unwrap()
        }));
    }

    #[test]
    fn fp4_dot_matches_the_term_by_term_fold_including_maximal_limbs() {
        fn fold(coefficients: &[GoldilocksFp4V1], values: &[GoldilocksFieldV1]) -> GoldilocksFp4V1 {
            coefficients
                .iter()
                .zip(values)
                .fold(GoldilocksFp4V1::ZERO, |sum, (coefficient, value)| {
                    sum.add(coefficient.mul_base(*value))
                })
        }
        let maximum = GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1 - 1);
        let mut random = 0x5eed_d07d_0d07_0001_u64;
        let mut next = || {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            GoldilocksFieldV1(random % GOLDILOCKS_MODULUS_V1)
        };
        for terms in [0_usize, 1, 2, 3, 151, 1_526, 5_000] {
            let mut coefficients = Vec::with_capacity(terms);
            let mut values = Vec::with_capacity(terms);
            for _ in 0..terms {
                coefficients.push(
                    GoldilocksFp4V1::from_coefficients([next(), next(), next(), next()])
                        .expect("canonical coefficients"),
                );
                values.push(next());
            }
            let mut dot = GoldilocksFp4DotV1::default();
            dot.add_products(&coefficients, &values);
            assert_eq!(
                dot.finish(),
                fold(&coefficients, &values),
                "{terms} random terms"
            );
            // Every product is (p - 1)^2, the largest possible limb pair.
            let coefficients = vec![
                GoldilocksFp4V1::from_coefficients([maximum; 4])
                    .expect("canonical maximum");
                terms
            ];
            let values = vec![maximum; terms];
            let mut dot = GoldilocksFp4DotV1::default();
            dot.add_products(&coefficients, &values);
            let expected = fold(&coefficients, &values);
            assert_eq!(dot.finish(), expected, "{terms} maximal terms");
            assert!(expected.is_canonical());
        }
        // Slices of unequal length contribute only their common prefix, like `zip`.
        let coefficients = [GoldilocksFp4V1::ONE; 3];
        let values = [GoldilocksFieldV1(5), GoldilocksFieldV1(7)];
        let mut dot = GoldilocksFp4DotV1::default();
        dot.add_products(&coefficients, &values);
        assert_eq!(
            dot.finish(),
            GoldilocksFp4V1::from_base(GoldilocksFieldV1(12))
        );
    }
    #[test]
    fn canonical_private_inverse_or_zero_matches_independent_integer_arithmetic() {
        fn reference(value: u64) -> u64 {
            let modulus = u128::from(GOLDILOCKS_MODULUS_V1);
            let mut exponent = GOLDILOCKS_MODULUS_V1 - 2;
            let mut base = u128::from(value);
            let mut result = 1_u128;
            while exponent != 0 {
                if exponent & 1 != 0 {
                    result = result * base % modulus;
                }
                base = base * base % modulus;
                exponent >>= 1;
            }
            u64::try_from(result).expect("reduced reference residue")
        }
        let mut values = (0..=1024_u64).collect::<Vec<_>>();
        values.extend((GOLDILOCKS_MODULUS_V1 - 256)..GOLDILOCKS_MODULUS_V1);
        let mut random = 0x8341_affe_624e_0321_u64;
        for _ in 0..4096 {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            values.push(random % GOLDILOCKS_MODULUS_V1);
        }
        for value in values {
            let actual = GoldilocksFieldV1(value).inverse_or_zero_canonical_v1();
            assert_eq!(actual.0, reference(value), "{value}");
            assert!(actual.0 < GOLDILOCKS_MODULUS_V1);
            assert_eq!(
                u128::from(value) * u128::from(actual.0) % u128::from(GOLDILOCKS_MODULUS_V1),
                u128::from(value != 0)
            );
            assert_eq!(
                actual,
                GoldilocksFieldV1(value)
                    .inv()
                    .unwrap_or(GoldilocksFieldV1::ZERO)
            );
        }
    }

    #[test]
    fn private_inverse_helper_preserves_checked_inverse_rejection_policy() {
        for malformed in [
            0,
            GOLDILOCKS_MODULUS_V1,
            GOLDILOCKS_MODULUS_V1 + 1,
            u64::MAX,
        ] {
            assert_eq!(GoldilocksFieldV1(malformed).inv(), None);
        }
        assert_eq!(
            GoldilocksFieldV1::ZERO.inverse_or_zero_canonical_v1(),
            GoldilocksFieldV1::ZERO
        );
    }

    #[test]
    fn noncanonical_fp4_fixture_preserves_strict_ordinary_constructors() {
        let malformed = GoldilocksFp4V1::noncanonical_fixture_v1();
        let coefficients = [
            GoldilocksFieldV1(u64::MAX),
            GoldilocksFieldV1::ZERO,
            GoldilocksFieldV1::ZERO,
            GoldilocksFieldV1::ZERO,
        ];
        assert_eq!(malformed.coefficients(), coefficients);
        assert!(!malformed.is_canonical());
        assert!(GoldilocksFp4V1::canonical(coefficients.map(|value| value.0)).is_none());
        assert!(GoldilocksFp4V1::from_coefficients(coefficients).is_none());
        assert_eq!(
            GoldilocksFp4V1::from_base(GoldilocksFieldV1::ONE),
            GoldilocksFp4V1::ONE
        );
        assert_eq!(
            GoldilocksFp4V1::canonical([1, 0, 0, 0]),
            Some(GoldilocksFp4V1::ONE)
        );
    }
    fn fp4(coefficients: [u64; 4]) -> GoldilocksFp4V1 {
        GoldilocksFp4V1::canonical(coefficients).expect("small canonical coefficients")
    }
    #[test]
    fn malformed_fp4_fixture_preserves_raw_fields_without_canonical_admission() {
        for coefficient in 0..GOLDILOCKS_FP4_DEGREE_V1 {
            let mut raw = [GoldilocksFieldV1::ZERO; GOLDILOCKS_FP4_DEGREE_V1];
            raw[coefficient] = GoldilocksFieldV1(u64::MAX);
            assert!(GoldilocksFp4V1::from_coefficients(raw).is_none());
            let malformed = GoldilocksFp4V1::from_raw_coefficients_for_testing(raw);
            assert_eq!(malformed.coefficients(), raw);
            assert!(!malformed.is_canonical());
            assert!(GoldilocksFp4V1::canonical(raw.map(GoldilocksFieldV1::value)).is_none());
        }
    }
    fn digest_from_fp4(value: GoldilocksFp4V1) -> PrivacyOuterDigestV1 {
        let mut bytes = [0; 48];
        bytes[..32].copy_from_slice(&value.to_be_bytes());
        PrivacyOuterDigestV1::from_bytes(bytes)
    }
    fn test_transcript_v1() -> TransparentTranscriptV1 {
        let profile = PrivacyOuterDigestV1::from_bytes([1; 48]);
        let public = PrivacyOuterDigestV1::from_bytes([2; 48]);
        TransparentTranscriptV1::new(TEST_DIGEST_CONTEXT_V1, b"fp4-suite", &profile, &public)
            .expect("transcript")
    }
    #[derive(Debug)]
    struct InjectedRngError;
    impl std::error::Error for InjectedRngError {}
    impl core::fmt::Display for InjectedRngError {
        fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            formatter.write_str("injected transparent-STARK RNG failure")
        }
    }
    struct FailingTryRng;
    impl TryRng for FailingTryRng {
        type Error = InjectedRngError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Err(InjectedRngError)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Err(InjectedRngError)
        }
        fn try_fill_bytes(&mut self, _destination: &mut [u8]) -> Result<(), Self::Error> {
            Err(InjectedRngError)
        }
    }
    thread_local! {
        static TRACE_MASK_ERASURES: std::cell::RefCell<Option<Vec<(usize, usize, usize)>>> = const { std::cell::RefCell::new(None) };
    }
    /// Count initialized nonzero cells only inside this test's observation scope.
    pub(super) fn observe_trace_mask_before_erasure_v1(
        values: &[GoldilocksFieldV1],
    ) -> Option<usize> {
        TRACE_MASK_ERASURES.with_borrow(|observations| {
            observations.as_ref().map(|_| {
                values
                    .iter()
                    .filter(|value| **value != GoldilocksFieldV1::ZERO)
                    .count()
            })
        })
    }
    /// Inspect the same live allocation after erasure and before Vec destruction.
    pub(super) fn observe_trace_mask_after_erasure_v1(
        before: Option<usize>,
        values: &[GoldilocksFieldV1],
    ) {
        if let Some(before) = before {
            TRACE_MASK_ERASURES.with_borrow_mut(|observations| {
                observations.as_mut().unwrap().push((
                    values.len(),
                    before,
                    values
                        .iter()
                        .filter(|value| **value != GoldilocksFieldV1::ZERO)
                        .count(),
                ));
            });
        }
    }
    struct PartialMaskRng {
        draws: usize,
        panic_on_failure: bool,
    }
    impl TryRng for PartialMaskRng {
        type Error = InjectedRngError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            unreachable!("field sampler requests bytes")
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            unreachable!("field sampler requests bytes")
        }
        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            assert_eq!(destination.len(), 8);
            if self.draws == 2 {
                // Entropy sources may modify the output before reporting failure.
                destination.fill(0x5a);
                assert!(!self.panic_on_failure, "injected entropy-source unwind");
                return Err(InjectedRngError);
            }
            destination.copy_from_slice(&(17 + self.draws as u64).to_le_bytes());
            self.draws += 1;
            Ok(())
        }
    }
    #[test]
    fn sampled_mask_clears_initialized_cells_on_entropy_error_unwind_and_drop() {
        struct ObservationScope;
        impl Drop for ObservationScope {
            fn drop(&mut self) {
                TRACE_MASK_ERASURES.set(None);
            }
        }
        TRACE_MASK_ERASURES.set(Some(Vec::new()));
        let _scope = ObservationScope;
        let mut rng = PartialMaskRng {
            draws: 0,
            panic_on_failure: false,
        };
        assert!(matches!(
            sample_trace_mask_v1(3, &mut rng),
            Err(TransparentStarkErrorV1::RandomnessUnavailable)
        ));
        assert_eq!(rng.draws, 2);
        assert!(
            std::panic::catch_unwind(|| {
                let mut rng = PartialMaskRng {
                    draws: 0,
                    panic_on_failure: true,
                };
                let _ = sample_trace_mask_v1(3, &mut rng);
            })
            .is_err()
        );
        let mut rng = PartialMaskRng {
            draws: 0,
            panic_on_failure: false,
        };
        let mask = sample_trace_mask_v1(1, &mut rng).expect("two successful draws");
        assert_eq!(
            mask.coefficients(),
            &[GoldilocksFieldV1(17), GoldilocksFieldV1(18)]
        );
        drop(mask);
        assert!(matches!(
            sample_trace_mask_v1(usize::MAX, &mut rng),
            Err(TransparentStarkErrorV1::InvalidDomain)
        ));
        TRACE_MASK_ERASURES.with_borrow(|observations| {
            assert_eq!(observations.as_ref().unwrap(), &[(2, 2, 0); 3]);
        });
        let mut rng = PartialMaskRng {
            draws: 0,
            panic_on_failure: false,
        };
        assert_eq!(
            random_goldilocks_fp4_v1(&mut rng),
            Err(TransparentStarkErrorV1::RandomnessUnavailable)
        );
        assert_eq!(rng.draws, 2);
    }
    struct MaxValueRng;
    impl rand::TryRng for MaxValueRng {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(u32::MAX)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(u64::MAX)
        }
        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            destination.fill(0xff);
            Ok(())
        }
    }
    struct ZeroRng;
    impl rand::TryRng for ZeroRng {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(0)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(0)
        }
        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            destination.fill(0);
            Ok(())
        }
    }
    #[test]
    fn zk_mask_geometry_uses_reduced_air_degree_and_coefficient_count_exactly() {
        let zk_ace =
            transparent_stark_zk_mask_geometry_v1(1, 4, 1, 108).expect("quadratic ZK-ACE AIR");
        assert_eq!(zk_ace.minimum_mask_coefficients, 332);
        assert_eq!(zk_ace.minimum_mask_degree, 331);
        let quadratic_ca =
            transparent_stark_zk_mask_geometry_v1(1, 4, 1, 60).expect("quadratic CA census");
        assert_eq!(quadratic_ca.minimum_mask_coefficients, 188);
        assert_eq!(quadratic_ca.minimum_mask_degree, 187);
        let cubic_ca = transparent_stark_zk_mask_geometry_v1(2, 4, 1, 60).expect("cubic CA AIR");
        assert_eq!(cubic_ca.minimum_mask_coefficients, 316);
        assert_eq!(cubic_ca.minimum_mask_degree, 315);
        let quartic_main =
            transparent_stark_zk_mask_geometry_v1(3, 4, 1, 60).expect("quartic main AIR");
        assert_eq!(quartic_main.minimum_mask_coefficients, 444);
        assert_eq!(quartic_main.minimum_mask_degree, 443);
        let deep_free =
            transparent_stark_zk_mask_geometry_v1(1, 4, 0, 60).expect("DEEP-free local proof");
        assert_eq!(deep_free.minimum_mask_coefficients, 180);
        assert_eq!(deep_free.minimum_mask_degree, 179);
        for invalid in [
            transparent_stark_zk_mask_geometry_v1(0, 4, 1, 60),
            transparent_stark_zk_mask_geometry_v1(1, 0, 1, 60),
            transparent_stark_zk_mask_geometry_v1(1, 4, 1, 0),
            transparent_stark_zk_mask_geometry_v1(usize::MAX, 4, 1, 60),
            transparent_stark_zk_mask_geometry_v1(1, usize::MAX, usize::MAX, 60),
        ] {
            assert_eq!(invalid, Err(TransparentStarkErrorV1::InvalidDomain));
        }
    }
    #[test]
    fn work_normalized_fiat_shamir_certificate_is_exact_and_fail_closed() {
        let boundary = checked_transparent_stark_work_security_v1(128, 129, 384, 252)
            .expect("the exact conservative boundary must pass");
        assert_eq!(boundary.target_bits, 128);
        assert_eq!(boundary.round_by_round_bits, 129);
        assert_eq!(boundary.random_oracle_bits, 384);
        assert_eq!(boundary.max_random_oracle_query_log2, 252);
        assert_eq!(
            checked_transparent_stark_work_security_v1(128, 128, 384, 252),
            Err(TransparentStarkErrorV1::InvalidDomain),
            "the RBR term must receive half of the target error budget"
        );
        assert_eq!(
            checked_transparent_stark_work_security_v1(128, 129, 384, 253),
            Err(TransparentStarkErrorV1::InvalidDomain),
            "the random-oracle term must receive the other half"
        );
        assert_eq!(
            checked_transparent_stark_work_security_v1(128, 129, 131, 0),
            Err(TransparentStarkErrorV1::InvalidDomain),
            "a digest too short for the split must fail closed"
        );
        assert_eq!(
            checked_transparent_stark_work_security_v1(0, 129, 384, 252),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            checked_transparent_stark_work_security_v1(u16::MAX, u16::MAX, u16::MAX, 0),
            Err(TransparentStarkErrorV1::InvalidDomain),
            "bit-count overflow must fail closed"
        );
    }
    #[test]
    fn goldilocks_fp4_is_an_irreducible_field_with_exact_arithmetic() {
        assert_eq!(GOLDILOCKS_MODULUS_V1 % 4, 1);
        assert_eq!(
            GOLDILOCKS_FP4_NONRESIDUE_V1.pow(u128::from((GOLDILOCKS_MODULUS_V1 - 1) / 2)),
            GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1 - 1),
            "Euler's criterion must certify that 7 is a non-square"
        );
        let generator = fp4([0, 1, 0, 0]);
        assert_eq!(
            generator.pow(4),
            GoldilocksFp4V1::from_base(GOLDILOCKS_FP4_NONRESIDUE_V1)
        );
        let left = fp4([1, 2, 3, 4]);
        let middle = fp4([5, 6, 7, 8]);
        let right = fp4([9, 10, 11, 12]);
        assert_eq!(left.mul(middle), fp4([432, 380, 258, 60]));
        assert_eq!(
            left.inv().expect("KAT input is nonzero"),
            fp4([
                14_840_051_427_074_313_514,
                8_965_911_045_340_978_602,
                2_500_729_783_671_062_999,
                974_321_935_410_605_745,
            ])
        );
        assert_eq!(left.mul(middle).mul(right), left.mul(middle.mul(right)));
        assert_eq!(
            left.mul(middle.add(right)),
            left.mul(middle).add(left.mul(right))
        );
        assert_eq!(left.add(left.neg()), GoldilocksFp4V1::ZERO);
        assert_eq!(GoldilocksFp4V1::ZERO.inv(), None);
        for c0 in 0..4 {
            for c1 in 0..4 {
                for c2 in 0..4 {
                    for c3 in 0..4 {
                        let value = fp4([c0, c1, c2, c3]);
                        if value != GoldilocksFp4V1::ZERO {
                            let inverse =
                                value.inv().expect("every nonzero Fp4 value is invertible");
                            assert_eq!(value.mul(inverse), GoldilocksFp4V1::ONE);
                            assert_eq!(inverse.mul(value), GoldilocksFp4V1::ONE);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn goldilocks_fp4_multiplication_matches_u128_convolution() {
        let modulus = u128::from(GOLDILOCKS_MODULUS_V1);
        let check = |left: [u64; 4], right: [u64; 4]| {
            let mut expected = [0_u128; 4];
            for (i, x) in left.into_iter().enumerate() {
                for (j, y) in right.into_iter().enumerate() {
                    let degree = i + j;
                    let product = (u128::from(x) * u128::from(y)) % modulus;
                    expected[degree % 4] += if degree < 4 { product } else { 7 * product };
                }
            }
            let expected = expected.map(|value| (value % modulus) as u64);
            assert_eq!(
                fp4(left).mul(fp4(right)),
                fp4(expected),
                "left={left:?}, right={right:?}"
            );
        };

        let boundary = [
            0,
            1,
            GOLDILOCKS_EPSILON_V1,
            GOLDILOCKS_EPSILON_V1 + 1,
            GOLDILOCKS_MODULUS_V1 / 2,
            GOLDILOCKS_MODULUS_V1 - 2,
            GOLDILOCKS_MODULUS_V1 - 1,
        ];
        for a in boundary {
            for b in boundary {
                for c in boundary {
                    for d in boundary {
                        let left = [a, b, c, d];
                        check(left, [d, c, b, a]);
                        check(left, [GOLDILOCKS_MODULUS_V1 - 1; 4]);
                    }
                }
            }
        }
        let mut rng = ChaCha12Rng::from_seed([0x6E; 32]);
        for _ in 0..10_000 {
            let mut coefficient =
                |_| rng.try_next_u64().expect("test RNG draw succeeds") % GOLDILOCKS_MODULUS_V1;
            check(
                core::array::from_fn(&mut coefficient),
                core::array::from_fn(&mut coefficient),
            );
        }
    }
    #[test]
    fn division_free_goldilocks_arithmetic_matches_u128_reference() {
        let modulus = u128::from(GOLDILOCKS_MODULUS_V1);
        let boundary_values = [
            0,
            1,
            u128::from(GOLDILOCKS_EPSILON_V1 - 1),
            u128::from(GOLDILOCKS_EPSILON_V1),
            u128::from(GOLDILOCKS_EPSILON_V1 + 1),
            modulus - 1,
            modulus,
            modulus + 1,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 1,
            (1_u128 << 96) - 1,
            1_u128 << 96,
            (1_u128 << 127) - 1,
            1_u128 << 127,
            u128::MAX - 1,
            u128::MAX,
        ];
        for value in boundary_values {
            let reduced = GoldilocksFieldV1::reduce(value);
            assert_eq!(u128::from(reduced.0), value % modulus, "value={value}");
            assert!(reduced.0 < GOLDILOCKS_MODULUS_V1);
        }
        let boundary_residues = [
            0,
            1,
            2,
            GOLDILOCKS_EPSILON_V1 - 1,
            GOLDILOCKS_EPSILON_V1,
            GOLDILOCKS_EPSILON_V1 + 1,
            GOLDILOCKS_MODULUS_V1 / 2,
            GOLDILOCKS_MODULUS_V1 - GOLDILOCKS_EPSILON_V1,
            GOLDILOCKS_MODULUS_V1 - 2,
            GOLDILOCKS_MODULUS_V1 - 1,
        ];
        for left in boundary_residues {
            for right in boundary_residues {
                let left_field = GoldilocksFieldV1(left);
                let right_field = GoldilocksFieldV1(right);
                let sum = left_field.add(right_field);
                let product = left_field.mul(right_field);
                assert_eq!(
                    u128::from(sum.0),
                    (u128::from(left) + u128::from(right)) % modulus,
                    "left={left}, right={right}"
                );
                assert_eq!(
                    u128::from(product.0),
                    (u128::from(left) * u128::from(right)) % modulus,
                    "left={left}, right={right}"
                );
                assert!(sum.0 < GOLDILOCKS_MODULUS_V1);
                assert!(product.0 < GOLDILOCKS_MODULUS_V1);
            }
        }
        let mut rng = ChaCha12Rng::from_seed([0x6D; 32]);
        for sample in 0..200_000 {
            let value = (u128::from(rng.try_next_u64().expect("test RNG draw succeeds")) << 64)
                | u128::from(rng.try_next_u64().expect("test RNG draw succeeds"));
            let reduced = GoldilocksFieldV1::reduce(value);
            assert_eq!(
                u128::from(reduced.0),
                value % modulus,
                "arbitrary reduction sample {sample}"
            );
            let left = rng.try_next_u64().expect("test RNG draw succeeds") % GOLDILOCKS_MODULUS_V1;
            let right = rng.try_next_u64().expect("test RNG draw succeeds") % GOLDILOCKS_MODULUS_V1;
            let sum = GoldilocksFieldV1(left).add(GoldilocksFieldV1(right));
            let product = GoldilocksFieldV1(left).mul(GoldilocksFieldV1(right));
            assert_eq!(
                u128::from(sum.0),
                (u128::from(left) + u128::from(right)) % modulus,
                "random addition sample {sample}"
            );
            assert_eq!(
                u128::from(product.0),
                (u128::from(left) * u128::from(right)) % modulus,
                "random multiplication sample {sample}"
            );
        }
    }
    #[test]
    fn goldilocks_fp4_codec_is_fixed_order_canonical_and_exact() {
        let value = fp4([1, 2, 3, GOLDILOCKS_MODULUS_V1 - 1]);
        let bytes = value.to_be_bytes();
        assert_eq!(bytes.len(), 32);
        assert_eq!(GoldilocksFp4V1::canonical_be_bytes(bytes), Some(value));
        assert_eq!(value.coefficients()[0], GoldilocksFieldV1::ONE);
        assert_eq!(
            GoldilocksFp4V1::from_coefficients(value.coefficients()),
            Some(value)
        );
        let mut noncanonical = bytes;
        noncanonical[..8].copy_from_slice(&GOLDILOCKS_MODULUS_V1.to_be_bytes());
        assert_eq!(GoldilocksFp4V1::canonical_be_bytes(noncanonical), None);
        assert_eq!(
            GoldilocksFp4V1::canonical([0, 0, 0, GOLDILOCKS_MODULUS_V1]),
            None
        );
        let mut encoded = Vec::new();
        append_goldilocks_fp4_v1(&mut encoded, value);
        let mut reader = ExactProofReaderV1::new(&encoded);
        assert_eq!(reader.fp4().expect("canonical Fp4"), value);
        reader.finish().expect("exact Fp4 byte stream");
        let mut encoded_noncanonical = encoded;
        encoded_noncanonical[8..16].copy_from_slice(&GOLDILOCKS_MODULUS_V1.to_be_bytes());
        assert_eq!(
            ExactProofReaderV1::new(&encoded_noncanonical).fp4(),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
    }
    #[test]
    fn factored_fri_fold_matches_even_and_odd_parts() {
        let half = GoldilocksFieldV1(2).inv().unwrap();
        let p = GOLDILOCKS_MODULUS_V1;
        for word in [0, 1, 2, p / 2, p - 2, p - 1] {
            let low = fp4([word, p - 1, 1, 0]);
            let high = fp4([0, word, p - 2, 3]);
            let beta = fp4([p - 1, 0, word, 1]);
            for inv_x in [1, 3, p - 1] {
                let inv_x = GoldilocksFieldV1(inv_x);
                let even = low.add(high).mul_base(half);
                let odd = low.sub(high).mul_base(half).mul_base(inv_x);
                assert_eq!(
                    fri_fold_pair_with_inverse_x_fp4_v1(low, high, beta, inv_x),
                    Ok(even.add(beta.mul(odd)))
                );
            }
        }
    }

    #[test]
    fn goldilocks_fp4_fft_coset_terminal_and_fold_are_exact() {
        for log_size in 0..=10 {
            let root = goldilocks_primitive_root_v1(log_size).expect("primitive root");
            let size = 1_usize << log_size;
            let mut values = (0..size)
                .map(|index| {
                    let index = index as u64;
                    fp4([
                        index + 1,
                        index.wrapping_mul(3) + 2,
                        index.wrapping_mul(5) + 3,
                        index.wrapping_mul(7) + 4,
                    ])
                })
                .collect::<Vec<_>>();
            let original = values.clone();
            goldilocks_fp4_fft_v1(&mut values, root).expect("Fp4 FFT");
            goldilocks_fp4_ifft_v1(&mut values, root).expect("Fp4 IFFT");
            assert_eq!(values, original);
        }
        let root = goldilocks_primitive_root_v1(4).expect("root");
        let coefficients = vec![fp4([1, 2, 3, 4]), fp4([5, 6, 7, 8]), fp4([9, 10, 11, 12])];
        let evaluations =
            goldilocks_fp4_evaluate_coset_v1(&coefficients, 16, root, GoldilocksFieldV1::ONE)
                .expect("Fp4 evaluation");
        ensure_fri_terminal_degree_fp4_v1(&evaluations, 4, 2).expect("quadratic terminal");
        let mut high = evaluations;
        high[3] = high[3].add(GoldilocksFp4V1::ONE);
        assert_eq!(
            ensure_fri_terminal_degree_fp4_v1(&high, 4, 2),
            Err(TransparentStarkErrorV1::FriDegree)
        );
        let low = fp4([11, 12, 13, 14]);
        let high = fp4([19, 20, 21, 22]);
        let beta = fp4([23, 24, 25, 26]);
        let point = GoldilocksFieldV1(29);
        assert_eq!(
            fri_fold_pair_fp4_v1(low, high, beta, point).expect("Fp4 fold"),
            fri_fold_pair_with_inverse_x_fp4_v1(
                low,
                high,
                beta,
                point.inv().expect("nonzero point")
            )
            .expect("optimized Fp4 fold")
        );
        assert_eq!(
            fri_fold_pair_fp4_v1(low, high, beta, GoldilocksFieldV1::ZERO),
            Err(TransparentStarkErrorV1::DivisionByZero)
        );
        assert_eq!(
            fri_fold_pair_fp4_v1(low, high, beta, GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)),
            Err(TransparentStarkErrorV1::NonCanonicalField),
            "a malformed domain point must not be reduced before inversion"
        );
        assert_eq!(
            goldilocks_fp4_ifft_v1(
                &mut [GoldilocksFp4V1::ONE],
                GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)
            ),
            Err(TransparentStarkErrorV1::InvalidDomain),
            "a malformed inverse-FFT root must fail before exponentiation"
        );
    }
    fn digest_from_words(words: [u64; 6]) -> PrivacyOuterDigestV1 {
        let mut bytes = [0; 48];
        for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(words) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        PrivacyOuterDigestV1::from_bytes(bytes)
    }
    #[test]
    fn sha3_scalar_sampler_rejects_zero_and_noncanonical_without_state_change() {
        let mut sampled = test_transcript_v1();
        let initial = sampled;
        let accepted = digest_from_words([7, 11, 13, 17, u64::MAX, u64::MAX]);
        let mut seen = Vec::new();
        assert_eq!(
            sampled.challenge_field_with_oracle(b"scalar", |state, _, counter, attempt| {
                assert_eq!(state, initial.state());
                seen.push((counter, attempt));
                Ok(match attempt {
                    0 => digest_from_words([0; 6]),
                    1 => digest_from_words([GOLDILOCKS_MODULUS_V1; 6]),
                    _ => accepted,
                })
            }),
            Ok(GoldilocksFieldV1(7))
        );
        assert_eq!(seen, [(0, 0), (0, 1), (0, 2)]);
        let mut direct = initial;
        assert_eq!(
            direct.challenge_field_with_oracle(b"scalar", |_, _, _, _| Ok(accepted)),
            Ok(GoldilocksFieldV1(7))
        );
        assert_eq!(sampled, direct);
        for rejected in [0, GOLDILOCKS_MODULUS_V1, u64::MAX] {
            let mut exhausted = initial;
            let mut attempts = 0;
            assert_eq!(
                exhausted.challenge_field_with_oracle(b"scalar", |_, _, _, _| {
                    attempts += 1;
                    Ok(digest_from_words([rejected; 6]))
                }),
                Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
            );
            assert_eq!(attempts, MAX_FIELD_REJECTION_ATTEMPTS_V1);
            assert_eq!(exhausted, initial);
        }
        let mut overflow = initial;
        overflow.challenge_counter = u64::MAX;
        let before = overflow;
        assert_eq!(
            overflow.challenge_field_with_oracle(b"scalar", |_, _, _, _| Ok(accepted)),
            Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
        );
        assert_eq!(overflow, before);
    }
    #[test]
    fn sha3_fp4_sampler_rejects_whole_tuple_and_absorbs_all_accepted_bytes() {
        let initial = test_transcript_v1();
        let accepted = digest_from_words([1, 2, 3, 4, u64::MAX, u64::MAX]);
        for bad_position in 0..4 {
            let mut sampled = initial;
            let mut attempts = 0;
            let mut predicate_calls = 0;
            assert_eq!(
                sampled.challenge_fp4_with_oracle_and_predicate(
                    b"fp4",
                    |state, _, counter, attempt| {
                        assert_eq!(state, initial.state());
                        assert_eq!(counter, 0);
                        attempts += 1;
                        let mut words = [1, 2, 3, 4, u64::MAX, u64::MAX];
                        if attempt == 0 {
                            words[bad_position] = GOLDILOCKS_MODULUS_V1;
                        }
                        Ok(digest_from_words(words))
                    },
                    |_| {
                        predicate_calls += 1;
                        true
                    }
                ),
                Ok(fp4([1, 2, 3, 4]))
            );
            assert_eq!(attempts, 2);
            assert_eq!(predicate_calls, 1);
            let mut direct = initial;
            direct
                .challenge_fp4_with_oracle(b"fp4", |_, _, _, _| Ok(accepted))
                .unwrap();
            assert_eq!(sampled, direct);
            let mut altered_tail = initial;
            altered_tail
                .challenge_fp4_with_oracle(b"fp4", |_, _, _, _| {
                    Ok(digest_from_words([1, 2, 3, 4, 0, 0]))
                })
                .unwrap();
            assert_ne!(sampled.state(), altered_tail.state());
        }
        let mut exhausted = initial;
        let mut attempts = 0;
        assert_eq!(
            exhausted.challenge_fp4_with_oracle(b"fp4", |_, _, _, _| {
                attempts += 1;
                Ok(digest_from_words([u64::MAX; 6]))
            }),
            Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
        );
        assert_eq!(attempts, MAX_FIELD_REJECTION_ATTEMPTS_V1);
        assert_eq!(exhausted, initial);
    }
    #[test]
    fn sha3_query_sampler_uses_full_u64_rejection_space_and_checked_counter() {
        let mut counter = 0;
        let mut seen = Vec::new();
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 3, |value| {
                seen.push(value);
                Ok(digest_from_words(
                    [if value == 0 { u64::MAX } else { u64::MAX - 1 }; 6],
                ))
            }),
            Ok(2)
        );
        assert_eq!(seen, [0, 1]);
        assert_eq!(counter, 2);
        let mut counter = 0;
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 2, |_| Ok(digest_from_words(
                [u64::MAX; 6]
            ))),
            Ok(1)
        );
        let mut counter = 0;
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 1, |_| Ok(digest_from_words(
                [u64::MAX; 6]
            ))),
            Ok(0)
        );
        let mut counter = 0;
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 3, |_| Ok(digest_from_words(
                [u64::MAX; 6]
            ))),
            Err(TransparentStarkErrorV1::QuerySamplingExhausted)
        );
        assert_eq!(counter, MAX_QUERY_INDEX_REJECTION_ATTEMPTS_V1);
        let mut counter = u64::MAX;
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 1, |_| Ok(digest_from_words([0; 6]))),
            Err(TransparentStarkErrorV1::QuerySamplingExhausted)
        );
        assert_eq!(counter, u64::MAX);
        assert_eq!(
            bounded_query_offset_with_oracle_v1(&mut counter, 0, |_| panic!(
                "invalid bound must not hash"
            )),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
    }
    #[test]
    fn goldilocks_fp4_transcript_and_rng_sampling_fail_closed() {
        let mut first = test_transcript_v1();
        first.absorb(b"root", &[b"commitment"]).expect("absorb");
        let challenge = first.challenge_fp4(b"beta").expect("Fp4 challenge");
        assert!(challenge.is_canonical());
        let mut replay = test_transcript_v1();
        replay.absorb(b"root", &[b"commitment"]).expect("absorb");
        assert_eq!(replay.challenge_fp4(b"beta").expect("replay"), challenge);
        let mut zero_allowed = test_transcript_v1();
        let mut attempts = 0_u64;
        assert_eq!(
            zero_allowed.challenge_fp4_with_oracle(b"beta", |_, _, _, _| {
                attempts += 1;
                Ok(PrivacyOuterDigestV1::default())
            }),
            Ok(GoldilocksFp4V1::ZERO),
            "FRI challenges are uniform over the complete extension field"
        );
        assert_eq!(attempts, 1);
        let mut predicate_retry = test_transcript_v1();
        let rejected = GoldilocksFp4V1::ZERO;
        let accepted = fp4([9, 10, 11, 12]);
        let mut attempts = 0_u64;
        let mut retry_frames = Vec::new();
        let sampled = predicate_retry
            .challenge_fp4_with_oracle_and_predicate(
                b"deep-point",
                |_, label, counter, attempt| {
                    assert_eq!(label, b"deep-point");
                    retry_frames.push((counter, attempt));
                    attempts += 1;
                    Ok(if attempts == 1 {
                        digest_from_fp4(rejected)
                    } else {
                        digest_from_fp4(accepted)
                    })
                },
                |candidate| candidate != GoldilocksFp4V1::ZERO,
            )
            .expect("nonzero predicate accepts the second candidate");
        assert_eq!(attempts, 2);
        assert_eq!(retry_frames, [(0, 0), (0, 1)]);
        assert_eq!(sampled, accepted);
        let mut direct = test_transcript_v1();
        assert_eq!(
            direct
                .challenge_fp4_with_oracle(b"deep-point", |_, _, _, _| {
                    Ok(digest_from_fp4(accepted))
                })
                .expect("direct accepted candidate"),
            accepted
        );
        assert_eq!(
            predicate_retry.state(),
            direct.state(),
            "a rejected DEEP point must not be absorbed into the transcript"
        );
        let mut predicate_exhausted = test_transcript_v1();
        let initial_state = predicate_exhausted.state();
        let mut exhausted_frames = Vec::new();
        assert_eq!(
            predicate_exhausted.challenge_fp4_with_oracle_and_predicate(
                b"deep-point",
                |_, label, counter, attempt| {
                    assert_eq!(label, b"deep-point");
                    exhausted_frames.push((counter, attempt));
                    Ok(digest_from_fp4(rejected))
                },
                |candidate| candidate != GoldilocksFp4V1::ZERO,
            ),
            Err(TransparentStarkErrorV1::ChallengeSamplingExhausted)
        );
        assert_eq!(
            exhausted_frames,
            (0..MAX_FIELD_REJECTION_ATTEMPTS_V1)
                .map(|attempt| (0, attempt))
                .collect::<Vec<_>>()
        );
        assert_eq!(predicate_exhausted.state(), initial_state);
        let mut first_rng = ChaCha12Rng::from_seed([0x44; 32]);
        let mut replay_rng = ChaCha12Rng::from_seed([0x44; 32]);
        assert_eq!(
            random_goldilocks_fp4_v1(&mut first_rng).expect("random Fp4"),
            random_goldilocks_fp4_v1(&mut replay_rng).expect("replayed random Fp4")
        );
        assert_ne!(
            random_nonzero_goldilocks_fp4_v1(&mut first_rng).expect("nonzero random Fp4"),
            GoldilocksFp4V1::ZERO
        );
        assert_eq!(
            random_goldilocks_fp4_v1(&mut FailingTryRng),
            Err(TransparentStarkErrorV1::RandomnessUnavailable)
        );
        assert_eq!(
            random_goldilocks_fp4_v1(&mut MaxValueRng),
            Err(TransparentStarkErrorV1::RandomnessUnavailable)
        );
        assert_eq!(
            random_nonzero_goldilocks_fp4_v1(&mut ZeroRng),
            Err(TransparentStarkErrorV1::RandomnessUnavailable)
        );
    }
    #[test]
    fn fft_cpu_scheduling_matches_direct_evaluation_and_every_worker_width() {
        let pools = [1, 2, 4].map(|threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("bounded FFT test pool")
        });
        for log_size in [0, 1, 5, 10, 13, 14, 15, 18, 19] {
            let size = 1_usize << log_size;
            let root = goldilocks_primitive_root_v1(log_size).expect("exact root");
            let base = (0..size)
                .map(|index| GoldilocksFieldV1::reduce((index as u128 + 17).pow(4)))
                .collect::<Vec<_>>();
            let extension = base
                .iter()
                .enumerate()
                .map(|(index, &value)| {
                    fp4([
                        value.0,
                        GOLDILOCKS_MODULUS_V1 - 1 - index as u64,
                        index as u64 * 13,
                        index as u64 * 31 + 7,
                    ])
                })
                .collect::<Vec<_>>();
            let expected = pools[0].install(|| {
                let mut base = base.clone();
                let mut extension = extension.clone();
                goldilocks_fft_v1(&mut base, root).expect("serial base FFT");
                goldilocks_fp4_fft_v1(&mut extension, root).expect("serial extension FFT");
                (base, extension)
            });
            if log_size <= 5 {
                for index in 0..size {
                    let point = root.pow(index as u128);
                    let base_horner = base
                        .iter()
                        .rev()
                        .fold(GoldilocksFieldV1::ZERO, |a, &b| a.mul(point).add(b));
                    let extension_horner = extension
                        .iter()
                        .rev()
                        .fold(GoldilocksFp4V1::ZERO, |a, &b| a.mul_base(point).add(b));
                    assert_eq!(expected.0[index], base_horner);
                    assert_eq!(expected.1[index], extension_horner);
                }
            }
            for pool in &pools {
                pool.install(|| {
                    let mut actual_base = base.clone();
                    let mut actual_extension = extension.clone();
                    let base_ptr = actual_base.as_ptr();
                    let extension_ptr = actual_extension.as_ptr();
                    let capacities = (actual_base.capacity(), actual_extension.capacity());
                    goldilocks_fft_v1(&mut actual_base, root).expect("base FFT");
                    goldilocks_fp4_fft_v1(&mut actual_extension, root).expect("extension FFT");
                    assert_eq!(
                        (&actual_base, &actual_extension),
                        (&expected.0, &expected.1)
                    );
                    goldilocks_ifft_v1(&mut actual_base, root).expect("base IFFT");
                    goldilocks_fp4_ifft_v1(&mut actual_extension, root).expect("extension IFFT");
                    assert_eq!((&actual_base, &actual_extension), (&base, &extension));
                    assert_eq!(actual_base.as_ptr(), base_ptr);
                    assert_eq!(actual_extension.as_ptr(), extension_ptr);
                    assert_eq!(
                        (actual_base.capacity(), actual_extension.capacity()),
                        capacities
                    );
                });
            }
        }
    }

    #[test]
    fn fft_roundtrips_every_small_power_of_two_domain() {
        assert_eq!(
            GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1).inv(),
            None,
            "inversion must never canonicalize a malformed field wrapper"
        );
        assert_eq!(
            goldilocks_ifft_v1(
                &mut [GoldilocksFieldV1::ONE],
                GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)
            ),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        for log_size in 0..=12 {
            let root = goldilocks_primitive_root_v1(log_size).expect("primitive root");
            let size = 1_usize << log_size;
            let mut values = (0..size)
                .map(|index| GoldilocksFieldV1::reduce((index as u128 + 7).pow(3)))
                .collect::<Vec<_>>();
            let original = values.clone();
            goldilocks_fft_v1(&mut values, root).expect("FFT");
            goldilocks_ifft_v1(&mut values, root).expect("IFFT");
            assert_eq!(values, original);
        }
        let mut wrong_order = vec![GoldilocksFieldV1::ONE; 8];
        assert_eq!(
            goldilocks_fft_v1(&mut wrong_order, GoldilocksFieldV1::ONE),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        let root = goldilocks_primitive_root_v1(3).expect("primitive root");
        let mut noncanonical = vec![GoldilocksFieldV1::ZERO; 8];
        noncanonical[3] = GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1);
        assert_eq!(
            goldilocks_fft_v1(&mut noncanonical, root),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
    }
    #[test]
    fn masked_trace_lde_is_randomized_and_preserves_degree_capacity() {
        let base = (0..16).map(GoldilocksFieldV1).collect::<Vec<_>>();
        let mut first_rng = ChaCha12Rng::from_seed([0x11; 32]);
        let mut second_rng = ChaCha12Rng::from_seed([0x22; 32]);
        let first = masked_trace_lde_column_v1(&base, 4, 7, 7, &mut first_rng).expect("first mask");
        let mut replay_rng = ChaCha12Rng::from_seed([0x11; 32]);
        let replay_mask = sample_trace_mask_v1(7, &mut replay_rng).expect("replayable mask");
        let replay = masked_trace_lde_column_with_mask_v1(&base, 4, 7, replay_mask.coefficients())
            .expect("replayed mask");
        let coefficients =
            masked_trace_coefficients_with_mask_v1(&base, 4, replay_mask.coefficients())
                .expect("retained masked coefficients");
        assert_eq!(coefficients.len(), 24);
        assert_eq!(
            masked_trace_coefficients_on_coset_v1(&coefficients, 4, 7)
                .expect("retained coefficient replay"),
            replay
        );
        let native_root = goldilocks_primitive_root_v1(4).expect("native root");
        for (index, expected) in base.iter().copied().enumerate() {
            let point = native_root.pow(index as u128);
            let actual = coefficients
                .iter()
                .rev()
                .copied()
                .fold(GoldilocksFieldV1::ZERO, |value, coefficient| {
                    value.mul(point).add(coefficient)
                });
            assert_eq!(actual, expected, "native row {index}");
        }
        assert_eq!(first, replay);
        let second =
            masked_trace_lde_column_v1(&base, 4, 7, 7, &mut second_rng).expect("second mask");
        assert_eq!(first.len(), 128);
        assert_ne!(first, second);
        assert_eq!(
            masked_trace_lde_column_with_mask_v1(&base, 4, 7, &[]),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_lde_column_with_mask_v1(&base, 4, 4, replay_mask.coefficients(),),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_lde_column_v1(&base, 4, 4, 0, &mut first_rng),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_coefficients_with_mask_v1(&base[..15], 4, replay_mask.coefficients()),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_coefficients_with_mask_v1(&base, 4, &[]),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_coefficients_with_mask_v1(&base, 4, &[GoldilocksFieldV1(u64::MAX)],),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
        assert_eq!(
            masked_trace_coefficients_on_coset_v1(&coefficients, 4, 4),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_coefficients_on_coset_v1(&[], 4, 7),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        assert_eq!(
            masked_trace_coefficients_on_coset_v1(
                &[GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)],
                4,
                7,
            ),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
        assert_eq!(
            goldilocks_evaluate_coset_v1(
                &[GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)],
                128,
                goldilocks_primitive_root_v1(7).expect("evaluation root"),
                GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1),
            ),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
    }
    #[test]
    fn scaled_column_twiddles_match_canonical_products_and_butterflies() {
        let max = GOLDILOCKS_MODULUS_V1 - 1;
        let epsilon = GOLDILOCKS_EPSILON_V1;
        let edges = [
            0,
            1,
            2,
            epsilon - 1,
            epsilon,
            epsilon + 1,
            max / 2,
            1 << 63,
            max - 1,
            max,
        ];
        let check = |x: GoldilocksFieldV1, w: GoldilocksFieldV1| {
            let scaled = w.mul(GoldilocksFieldV1(epsilon));
            assert_eq!(multiply_column_twiddle_v1(x, scaled), x.mul(w));
            let (mut even, mut odd) = (w, x);
            column_fft_butterfly_v1(&mut even, &mut odd, scaled);
            assert_eq!((even, odd), (w.add(x.mul(w)), w.sub(x.mul(w))));
        };
        for x in edges {
            for w in edges {
                check(GoldilocksFieldV1(x), GoldilocksFieldV1(w));
            }
        }
        let mut rng = ChaCha12Rng::from_seed([0x85; 32]);
        for _ in 0..4096 {
            check(
                random_goldilocks_v1(&mut rng).expect("field value"),
                random_goldilocks_v1(&mut rng).expect("field value"),
            );
        }
    }

    #[test]
    fn pruned_column_coset_matches_dense_fft_at_degree_boundaries() {
        type F = GoldilocksFieldV1;
        for log_size in 1..=7 {
            let size = 1 << log_size;
            let tables =
                GoldilocksColumnLdeTablesV1::new_v1(0, log_size, size - 1).expect("admitted coset");
            let coefficients: Vec<_> = (0..size)
                .map(|i| F::reduce(u128::from(GOLDILOCKS_MODULUS_V1 - 1) - i as u128))
                .collect();
            for count in 0..=size {
                let mut dense = vec![F::ZERO; size];
                for i in 0..count {
                    dense[i] = coefficients[i].mul(tables.shift_powers[i]);
                }
                goldilocks_fft_coarse_v1(&mut dense, tables.lde_root).expect("dense FFT");
                assert_eq!(
                    tables
                        .coset_evaluations_v1(&coefficients[..count])
                        .expect("pruned FFT"),
                    dense,
                    "domain {size}, coefficient count {count}"
                );
            }
        }
    }

    #[test]
    #[ignore = "timing: alternate dense and pruned forward FFTs at settlement column sizes"]
    fn measure_settlement_column_coset_fft() {
        use std::{hint::black_box, time::Instant};
        let mut rng = ChaCha12Rng::from_seed([0xA5; 32]);
        for (log_size, mask_len) in [(17, 976), (16, 0)] {
            let count = (1 << 14) + mask_len;
            let tables = GoldilocksColumnLdeTablesV1::new_v1(14, log_size, mask_len)
                .expect("settlement column geometry");
            let dense_powers = GoldilocksFftPowersV1::new_v1(
                tables.lde_size,
                tables.lde_root,
                GoldilocksFftPowersV1::required_payload_bytes_v1(tables.lde_size).unwrap(),
            )
            .expect("ordinary dense reference powers");
            let coefficients = (0..count)
                .map(|_| random_goldilocks_v1(&mut rng).expect("field value"))
                .collect::<Vec<_>>();
            let measure = |pruned| {
                let start = Instant::now();
                let result = if pruned {
                    tables
                        .coset_evaluations_v1(black_box(&coefficients))
                        .unwrap()
                } else {
                    let mut dense = Vec::with_capacity(tables.lde_size);
                    dense.extend(
                        black_box(&coefficients)
                            .iter()
                            .zip(&tables.shift_powers)
                            .map(|(a, shift)| a.mul(*shift)),
                    );
                    dense.resize(tables.lde_size, GoldilocksFieldV1::ZERO);
                    goldilocks_fft_coarse_with_powers_v1(
                        &mut dense,
                        tables.lde_root,
                        &dense_powers,
                    )
                    .unwrap();
                    dense
                };
                (start.elapsed(), black_box(result))
            };
            for pair in 0..16 {
                let pruned_first = pair % 2 == 1;
                let (first_time, first) = measure(pruned_first);
                let (second_time, second) = measure(!pruned_first);
                assert_eq!(first, second);
                let (dense, pruned) = if pruned_first {
                    (second_time, first_time)
                } else {
                    (first_time, second_time)
                };
                eprintln!(
                    "column FFT log_size={log_size} pair={pair} dense_ns={} pruned_ns={}",
                    dense.as_nanos(),
                    pruned.as_nanos()
                );
            }
        }
    }

    #[test]
    fn single_worker_column_tables_equal_the_inner_parallel_kernels() {
        // (native, LDE, mask) geometries; 11 -> 14 reaches the windowed butterfly stages.
        for (base_log, lde_log, mask_len) in [(3_u8, 6_u8, 5_usize), (4, 7, 8), (11, 14, 976)] {
            let mut rng = ChaCha12Rng::from_seed([base_log ^ 0x5A; 32]);
            let base_size = 1_usize << base_log;
            let tables = GoldilocksColumnLdeTablesV1::new_v1(base_log, lde_log, mask_len)
                .expect("column LDE tables");
            let interpolator =
                GoldilocksColumnInterpolatorV1::new_v1(base_log).expect("column interpolator");
            for _ in 0..2 {
                let column = (0..base_size)
                    .map(|_| random_goldilocks_v1(&mut rng).expect("column value"))
                    .collect::<Vec<_>>();
                let mask = sample_trace_mask_v1(mask_len - 1, &mut rng).expect("column mask");
                let mask = mask.coefficients();
                assert_eq!(
                    interpolator.masked_coefficients_v1(&column, mask),
                    masked_trace_coefficients_with_mask_v1(&column, base_log, mask),
                    "masked coefficients for 2^{base_log}"
                );
                assert_eq!(
                    tables
                        .masked_lde_with_coefficients_v1(&column, mask)
                        .map(|(rows, coeffs)| {
                            assert_eq!(
                                coeffs,
                                masked_trace_coefficients_with_mask_v1(&column, base_log, mask)
                                    .unwrap()
                            );
                            rows
                        }),
                    masked_trace_lde_column_with_mask_v1(&column, base_log, lde_log, mask),
                    "masked LDE for 2^{base_log} -> 2^{lde_log}"
                );
                // The public LDE is the plain coset evaluation of the column's interpolant.
                let mut interpolant = column.clone();
                goldilocks_ifft_v1(
                    &mut interpolant,
                    goldilocks_primitive_root_v1(base_log).expect("native root"),
                )
                .expect("reference interpolation");
                assert_eq!(
                    tables.public_lde_column_v1(&column),
                    goldilocks_evaluate_coset_v1(
                        &interpolant,
                        1 << lde_log,
                        goldilocks_primitive_root_v1(lde_log).expect("LDE root"),
                        GoldilocksFieldV1(GOLDILOCKS_GENERATOR_V1),
                    ),
                    "public LDE for 2^{base_log} -> 2^{lde_log}"
                );
            }
        }

        let tables = GoldilocksColumnLdeTablesV1::new_v1(4, 7, 8).expect("small tables");
        let interpolator = GoldilocksColumnInterpolatorV1::new_v1(4).expect("small interpolator");
        let base = (0..16).map(GoldilocksFieldV1).collect::<Vec<_>>();
        let mask = [GoldilocksFieldV1::ONE; 8];
        for result in [
            tables
                .masked_lde_with_coefficients_v1(&base, &[])
                .map(|(rows, _)| rows),
            tables
                .masked_lde_with_coefficients_v1(&base[..15], &mask)
                .map(|(rows, _)| rows),
            tables
                .masked_lde_with_coefficients_v1(&base, &[GoldilocksFieldV1::ONE; 9])
                .map(|(rows, _)| rows),
            tables.public_lde_column_v1(&base[..15]),
            interpolator.masked_coefficients_v1(&base, &[]),
            interpolator.masked_coefficients_v1(&base[..15], &mask),
        ] {
            assert_eq!(result, Err(TransparentStarkErrorV1::InvalidDomain));
        }
        let noncanonical = [GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1)];
        assert_eq!(
            tables.masked_lde_with_coefficients_v1(&base, &noncanonical),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
        assert_eq!(
            interpolator.masked_coefficients_v1(&base, &noncanonical),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
        let mut noncanonical_column = base.clone();
        noncanonical_column[3] = GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1);
        assert_eq!(
            tables.public_lde_column_v1(&noncanonical_column),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
        for (base_log, lde_log, mask_len, expected) in [
            (4, 4, 0, TransparentStarkErrorV1::InvalidDomain),
            (4, 7, 113, TransparentStarkErrorV1::InvalidDomain),
            (33, 34, 0, TransparentStarkErrorV1::DomainTooLarge),
        ] {
            assert_eq!(
                GoldilocksColumnLdeTablesV1::new_v1(base_log, lde_log, mask_len).err(),
                Some(expected),
                "geometry 2^{base_log} -> 2^{lde_log} with {mask_len} mask coefficients"
            );
        }
    }
    #[test]
    fn merkle_paths_bind_domain_index_leaf_order_and_depth() {
        let node_role = b"iroha:test:transparent-stark:node:v1";
        let leaves = (0..8)
            .map(|index| {
                goldilocks_frame_v1(
                    TEST_DIGEST_CONTEXT_V1,
                    b"iroha:test:transparent-stark:leaf:v1",
                    0,
                    u64::from(index),
                    &[&[index]],
                )
                .expect("leaf hash")
            })
            .collect::<Vec<_>>();
        let tree = PrivacyOuterMerkleTreeV1::from_leaves(
            leaves.clone(),
            TEST_DIGEST_CONTEXT_V1,
            node_role,
        )
        .expect("tree");
        for (index, leaf) in leaves.iter().copied().enumerate() {
            verify_privacy_outer_merkle_path_v1(
                TEST_DIGEST_CONTEXT_V1,
                node_role,
                tree.root(),
                leaf,
                index,
                &tree.path(index).expect("path"),
                3,
            )
            .expect("opening");
        }
        let mut path = tree.path(3).expect("path");
        let mut mutated = path[0].to_bytes();
        mutated[0] ^= 1;
        path[0] = PrivacyOuterDigestV1::from_bytes(mutated);
        assert_eq!(
            verify_privacy_outer_merkle_path_v1(
                TEST_DIGEST_CONTEXT_V1,
                node_role,
                tree.root(),
                leaves[3],
                3,
                &path,
                3,
            ),
            Err(TransparentStarkErrorV1::InvalidMerkleShape)
        );
        assert_eq!(
            verify_privacy_outer_merkle_path_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"other",
                tree.root(),
                leaves[3],
                3,
                &path,
                3,
            ),
            Err(TransparentStarkErrorV1::InvalidMerkleShape)
        );
        let oversized_domain: &'static [u8] =
            Box::leak(vec![0_u8; usize::from(u16::MAX) + 1].into_boxed_slice());
        assert!(matches!(
            PrivacyOuterMerkleTreeV1::from_leaves(
                vec![PrivacyOuterDigestV1::default(); 2],
                TEST_DIGEST_CONTEXT_V1,
                oversized_domain,
            ),
            Err(TransparentStarkErrorV1::InvalidMerkleShape)
        ));
        assert_eq!(
            verify_privacy_outer_merkle_path_v1(
                TEST_DIGEST_CONTEXT_V1,
                oversized_domain,
                tree.root(),
                leaves[3],
                3,
                &path,
                3,
            ),
            Err(TransparentStarkErrorV1::InvalidMerkleShape)
        );
    }

    #[test]
    fn merkle_root_and_paths_are_identical_across_rayon_widths() {
        let node_role = b"iroha:test:transparent-stark:parallel-node:v1";
        let leaves = (0_u64..1_024)
            .map(|index| {
                privacy_outer_digest_frame_v1(
                    TEST_DIGEST_CONTEXT_V1,
                    b"iroha:test:transparent-stark:parallel-leaf:v1",
                    b"parallel-determinism",
                    0,
                    index,
                    0,
                    &[&index.to_be_bytes()],
                )
                .expect("leaf hash")
            })
            .collect::<Vec<_>>();
        let build = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private test thread pool")
                .install(|| {
                    PrivacyOuterMerkleTreeV1::from_leaves(
                        leaves.clone(),
                        TEST_DIGEST_CONTEXT_V1,
                        node_role,
                    )
                    .expect("parallel Merkle tree")
                })
        };
        let serial = build(1);
        let parallel = build(4);
        let mut reference_levels = vec![leaves.clone()];
        while reference_levels.last().map_or(0, Vec::len) > 1 {
            let parent_level = u64::try_from(reference_levels.len()).expect("small tree depth");
            let previous = reference_levels.last().expect("reference Merkle level");
            let next = previous
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .map(|(index, pair)| {
                    privacy_outer_merkle_node_v1(
                        TEST_DIGEST_CONTEXT_V1,
                        node_role,
                        parent_level,
                        u64::try_from(index).expect("small parent index"),
                        pair[0],
                        pair[1],
                    )
                    .expect("reference serial parent")
                })
                .collect::<Vec<_>>();
            reference_levels.push(next);
        }
        let reference = PrivacyOuterMerkleTreeV1 {
            levels: reference_levels,
        };
        assert_eq!(serial.root(), reference.root());
        assert_eq!(serial.root(), parallel.root());
        for index in [0, 1, 2, 511, 512, 1_022, 1_023] {
            assert_eq!(serial.path(index), reference.path(index));
            assert_eq!(serial.path(index), parallel.path(index));
        }
    }
    #[test]
    fn cached_fp4_sequence_matches_scalar_values_state_and_continuation() {
        for count in [0, 1, 2, 17, 1526] {
            let mut scalar = test_transcript_v1();
            scalar.absorb(b"roots", &[b"base", b"aux"]).unwrap();
            let mut cached = scalar;
            for label in [b"constraint-alpha".as_slice(), b"deep-mix".as_slice()] {
                let expected = (0..count)
                    .map(|_| scalar.challenge_fp4(label))
                    .collect::<Result<Vec<_>, _>>();
                assert_eq!(cached.challenge_fp4_sequence(label, count), expected);
                assert_eq!(cached, scalar, "count {count}");
            }
            cached.absorb(b"next-roots", &[b"fri"]).unwrap();
            scalar.absorb(b"next-roots", &[b"fri"]).unwrap();
            assert_eq!(
                cached.challenge_fp4(b"later"),
                scalar.challenge_fp4(b"later")
            );
            assert_eq!(cached, scalar);
        }
    }

    #[test]
    fn cached_fp4_sequence_preserves_empty_invalid_and_counter_overflow_behavior() {
        for label in [Vec::new(), vec![b'x'; usize::from(u16::MAX) + 1]] {
            let mut cached = test_transcript_v1();
            let pristine = cached;
            assert_eq!(cached.challenge_fp4_sequence(&label, 0), Ok(Vec::new()));
            assert_eq!(cached, pristine);
            let mut scalar = pristine;
            assert_eq!(
                cached
                    .challenge_fp4_sequence(&label, 1)
                    .map(|values| values[0]),
                scalar.challenge_fp4(&label)
            );
            assert_eq!(cached, scalar);
            assert_eq!(cached, pristine);
        }
        for counter in [GOLDILOCKS_MODULUS_V1, u64::MAX - 1, u64::MAX] {
            for count in [1, 2, 3] {
                let mut cached = test_transcript_v1();
                cached.challenge_counter = counter;
                let mut scalar = cached;
                let expected = (0..count)
                    .map(|_| scalar.challenge_fp4(b"counter-boundary"))
                    .collect::<Result<Vec<_>, _>>();
                assert_eq!(
                    cached.challenge_fp4_sequence(b"counter-boundary", count),
                    expected
                );
                assert_eq!(cached, scalar);
            }
        }
    }

    #[test]
    fn transcript_is_framed_ordered_and_deterministic() {
        let profile = PrivacyOuterDigestV1::from_bytes([1; 48]);
        let public = PrivacyOuterDigestV1::from_bytes([2; 48]);
        let mut first =
            TransparentTranscriptV1::new(TEST_DIGEST_CONTEXT_V1, b"suite", &profile, &public)
                .expect("transcript");
        let mut second = first;
        first.absorb(b"root", &[b"ab", b"c"]).expect("absorb");
        second.absorb(b"root", &[b"a", b"bc"]).expect("absorb");
        assert_ne!(first.state(), second.state());
        let challenge = first.challenge_field(b"alpha").expect("challenge");
        let mut replay =
            TransparentTranscriptV1::new(TEST_DIGEST_CONTEXT_V1, b"suite", &profile, &public)
                .expect("transcript");
        replay.absorb(b"root", &[b"ab", b"c"]).expect("absorb");
        assert_eq!(
            replay.challenge_field(b"alpha").expect("challenge"),
            challenge
        );
    }
    #[test]
    fn x509_scoped_context_is_identical_across_scalar_prefix_and_stream_frames() {
        for family in [
            PrivacyOuterProofFamilyV1::Joint,
            PrivacyOuterProofFamilyV1::Main,
            PrivacyOuterProofFamilyV1::Ca,
        ] {
            for nonce in [[0; 32], [0xa7; 32]] {
                let context = TransparentStarkDigestContextV1::x509_scoped_v1(nonce, family);
                let catalog = crate::privacy_engines::transparent_stark::TransparentStarkDigestContextV1::catalog_v1();
                let domain = context
                    .domain_v1(&catalog, b"scope-leaf", b"scope-phase", 2, 11, 7)
                    .unwrap();
                let payload = [0x39; 105];
                let scalar = privacy_outer_digest_frame_v1(
                    context,
                    b"scope-leaf",
                    b"scope-phase",
                    2,
                    11,
                    7,
                    &[b"prefix", &payload],
                )
                .unwrap();
                assert_eq!(
                    PrivacyOuterFrameV1::new(domain, &[b"prefix", &payload])
                        .unwrap()
                        .hash(),
                    scalar
                );
                assert_eq!(
                    PrivacyOuterDomainPrefixV1::new(domain)
                        .unwrap()
                        .hash_at_with_counter(11, 7, &[b"prefix", &payload]),
                    Some(scalar)
                );
                let mut stream = privacy_outer_last_field_stream_v1(
                    context,
                    b"scope-leaf",
                    b"scope-phase",
                    (2, 11, 7),
                    &[b"prefix"],
                    payload.len(),
                )
                .unwrap();
                for chunk in payload.chunks(7) {
                    stream.update(chunk).unwrap();
                }
                assert_eq!(stream.finalize().unwrap(), scalar);
                let mut wrong_catalog = catalog;
                wrong_catalog[0] ^= 1;
                assert!(
                    context
                        .domain_v1(&wrong_catalog, b"scope-leaf", b"scope-phase", 2, 11, 7)
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn digest_binds_protocol_profile_role_phase_level_index_counter_and_bytes() {
        let digest = privacy_outer_digest_frame_v1(
            TEST_DIGEST_CONTEXT_V1,
            b"trace-tree",
            b"leaf",
            3,
            5,
            7,
            &[b"payload"],
        )
        .expect("digest");
        let mutations = [
            privacy_outer_digest_frame_v1(
                TransparentStarkDigestContextV1::new(
                    PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
                    b"aggregate-test-profile-v1",
                ),
                b"trace-tree",
                b"leaf",
                3,
                5,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TransparentStarkDigestContextV1::new(
                    PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
                    b"different-profile-v1",
                ),
                b"trace-tree",
                b"leaf",
                3,
                5,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"composition-tree",
                b"leaf",
                3,
                5,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"trace-tree",
                b"node",
                3,
                5,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"trace-tree",
                b"leaf",
                4,
                5,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"trace-tree",
                b"leaf",
                3,
                6,
                7,
                &[b"payload"],
            ),
            privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                b"trace-tree",
                b"leaf",
                3,
                5,
                8,
                &[b"payload"],
            ),
        ];
        for mutation in mutations {
            assert_ne!(mutation.expect("mutated domain"), digest);
        }
        assert_eq!(
            hex::encode(digest.to_bytes()),
            "f505216aaefec2d72cbeabc4e808c8433262d6c07a3fa6f7e9304367df5e161dd1ee9043a3e4ad19fd9ef25a2419f8d2",
            "independent SHA3 byte-frame reference"
        );
    }
    #[test]
    fn query_indices_are_unique_deterministic_and_in_domain() {
        let seed = PrivacyOuterDigestV1::from_bytes([9; 48]);
        let first = derive_unique_query_indices_v1(TEST_DIGEST_CONTEXT_V1, &seed, 1 << 12, 56)
            .expect("queries");
        let second = derive_unique_query_indices_v1(TEST_DIGEST_CONTEXT_V1, &seed, 1 << 12, 56)
            .expect("queries");
        assert_eq!(first, second);
        assert!(first.iter().all(|index| *index < 1 << 12));
        assert_eq!(
            first.iter().copied().collect::<BTreeSet<_>>().len(),
            first.len()
        );
    }
    #[test]
    fn dense_query_sampling_succeeds_for_the_former_zero_seed_exhaustion() {
        let seed = PrivacyOuterDigestV1::default();
        let indices = derive_unique_query_indices_v1(TEST_DIGEST_CONTEXT_V1, &seed, 2, 2)
            .expect("dense queries");
        assert_eq!(indices.len(), 2);
        let indices = indices.into_iter().collect::<BTreeSet<_>>();
        assert!(indices.contains(&0));
        assert!(indices.contains(&1));
    }
    #[test]
    fn query_indices_remain_unique_and_in_range_through_full_domains() {
        let seed = PrivacyOuterDigestV1::from_bytes([0xa5; 48]);
        for domain_size in [1_usize, 2, 4, 8, 16, 64, 256] {
            for query_count in [1, domain_size.div_ceil(2), domain_size] {
                let indices = derive_unique_query_indices_v1(
                    TEST_DIGEST_CONTEXT_V1,
                    &seed,
                    domain_size,
                    query_count,
                )
                .expect("valid query shape");
                assert_eq!(indices.len(), query_count);
                assert!(indices.iter().all(|index| *index < domain_size));
                assert_eq!(
                    indices.iter().copied().collect::<BTreeSet<_>>().len(),
                    query_count
                );
            }
        }
    }
    #[test]
    fn fri_terminal_check_rejects_high_degree_values() {
        let root = goldilocks_primitive_root_v1(4).expect("root");
        let linear = (0..16)
            .scan(GoldilocksFieldV1::ONE, |point, _| {
                let value = GoldilocksFieldV1(7).add(GoldilocksFieldV1(3).mul(*point));
                *point = point.mul(root);
                Some(value)
            })
            .collect::<Vec<_>>();
        ensure_fri_terminal_degree_v1(&linear, 4, 1).expect("linear");
        let mut high = linear;
        high[3] = high[3].add(GoldilocksFieldV1::ONE);
        assert_eq!(
            ensure_fri_terminal_degree_v1(&high, 4, 1),
            Err(TransparentStarkErrorV1::FriDegree)
        );
        let low = GoldilocksFieldV1(11);
        let high = GoldilocksFieldV1(19);
        let beta = GoldilocksFieldV1(23);
        let point = GoldilocksFieldV1(29);
        assert_eq!(
            fri_fold_pair_v1(low, high, beta, point).expect("fold"),
            fri_fold_pair_with_inverse_x_v1(low, high, beta, point.inv().expect("nonzero point"))
                .expect("optimized fold")
        );
        assert_eq!(
            fri_fold_pair_v1(low, high, beta, GoldilocksFieldV1::ZERO),
            Err(TransparentStarkErrorV1::DivisionByZero)
        );
    }
    #[test]
    fn batch_inversion_rejects_empty_and_noncanonical_inputs() {
        assert_eq!(
            goldilocks_batch_invert_v1(&mut []),
            Err(TransparentStarkErrorV1::InvalidDomain)
        );
        let mut noncanonical = [
            GoldilocksFieldV1::ONE,
            GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1),
        ];
        assert_eq!(
            goldilocks_batch_invert_v1(&mut noncanonical),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
    }
    #[test]
    fn ordered_cpu_nonce_chunks_preserve_first_match_and_exact_exhaustion() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let first_chunk = AtomicUsize::new(0);
        let second_chunk = AtomicUsize::new(0);
        let found = first_nonce_in_ordered_parallel_chunks_v1(0, |nonces| {
            nonces.map(|nonce| {
                if nonce < 4096 {
                    first_chunk.fetch_add(1, Ordering::Relaxed);
                } else {
                    second_chunk.fetch_add(1, Ordering::Relaxed);
                }
                nonce == 4096 + 17 || nonce == 4096 + 29
            })
        });
        assert_eq!(found, Some(4096 + 17));
        assert_eq!(first_chunk.load(Ordering::Relaxed), 4096);
        assert_eq!(second_chunk.load(Ordering::Relaxed), 4096);
        assert_eq!(
            first_nonce_in_ordered_parallel_chunks_v1(u64::MAX - 2, |pair| pair
                .map(|n| n == u64::MAX)),
            Some(u64::MAX)
        );
        assert_eq!(
            first_nonce_in_ordered_parallel_chunks_v1(u64::MAX, |_| [false; 2]),
            None
        );
        let seed = PrivacyOuterDigestV1::from_bytes([0xff; 48]);
        assert_eq!(
            grind_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, 64),
            Err(TransparentStarkErrorV1::InvalidGrinding)
        );
        assert_eq!(grind_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, 0), Ok(0));
    }
    #[test]
    fn cached_grinding_finds_the_same_first_nonce_as_complete_hashing() {
        for word in [0x42, 0x91] {
            let seed = PrivacyOuterDigestV1::from_bytes([word; 48]);
            for target in [0, 4, 8] {
                let expected = (0..=u64::MAX)
                    .find(|nonce| {
                        let digest = privacy_outer_digest_frame_v1(
                            TEST_DIGEST_CONTEXT_V1,
                            GRINDING_DOMAIN_V1,
                            b"proof-of-work-nonce",
                            0,
                            *nonce,
                            0,
                            &[&seed.to_bytes()],
                        )
                        .expect("complete reference digest");
                        let mut count = 0;
                        for byte in digest.to_bytes() {
                            count += byte.leading_zeros();
                            if byte != 0 {
                                break;
                            }
                        }
                        count >= u32::from(target)
                    })
                    .expect("first reference nonce");
                assert_eq!(
                    grind_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, target),
                    Ok(expected)
                );
            }
        }
    }
    #[test]
    fn grinding_prefix_predicate_matches_complete_digest_for_every_supported_target() {
        let seed = PrivacyOuterDigestV1::from_bytes([0x42; 48]);
        for nonce in [0, 1, 7, 255, 65_535, u64::MAX] {
            let digest = privacy_outer_digest_frame_v1(
                TEST_DIGEST_CONTEXT_V1,
                GRINDING_DOMAIN_V1,
                b"proof-of-work-nonce",
                0,
                nonce,
                0,
                &[&seed.to_bytes()],
            )
            .expect("full canonical reference digest");
            let mut prefix_bits = 0;
            for byte in digest.to_bytes() {
                prefix_bits += byte.leading_zeros();
                if byte != 0 {
                    break;
                }
            }
            for target in 0..=63 {
                let expected = if prefix_bits >= u32::from(target) {
                    Ok(())
                } else {
                    Err(TransparentStarkErrorV1::InvalidGrinding)
                };
                assert_eq!(
                    verify_grinding_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, target, nonce),
                    expected
                );
            }
            for target in [64, 255] {
                assert_eq!(
                    verify_grinding_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, target, nonce),
                    Err(TransparentStarkErrorV1::InvalidGrinding)
                );
            }
        }
    }

    #[test]
    fn grinding_and_exact_reader_fail_closed() {
        let seed = PrivacyOuterDigestV1::from_bytes([0x42; 48]);
        let nonce = grind_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, 8).expect("grind");
        verify_grinding_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, 8, nonce).expect("valid nonce");
        if nonce > 0 {
            assert_eq!(
                verify_grinding_nonce_v1(TEST_DIGEST_CONTEXT_V1, &seed, 8, nonce - 1),
                Err(TransparentStarkErrorV1::InvalidGrinding)
            );
        }
        let mut bytes = Vec::new();
        append_u16_v1(&mut bytes, 7);
        append_u32_v1(&mut bytes, 11);
        append_u64_v1(&mut bytes, 13);
        append_u64_v1(&mut bytes, GOLDILOCKS_MODULUS_V1 - 1);
        let mut reader = ExactProofReaderV1::new(&bytes);
        assert_eq!(reader.u16().expect("u16"), 7);
        assert_eq!(reader.u32().expect("u32"), 11);
        assert_eq!(reader.u64().expect("u64"), 13);
        assert_eq!(
            reader.field().expect("field"),
            GoldilocksFieldV1(GOLDILOCKS_MODULUS_V1 - 1)
        );
        reader.finish().expect("exact end");
        let mut noncanonical = Vec::new();
        append_u64_v1(&mut noncanonical, GOLDILOCKS_MODULUS_V1);
        assert_eq!(
            ExactProofReaderV1::new(&noncanonical).field(),
            Err(TransparentStarkErrorV1::NonCanonicalField)
        );
    }
    #[test]
    fn grinding_scheduler_advances_chunks_and_is_identical_across_rayon_widths() {
        let first_match = GRINDING_PARALLEL_CHUNK_SIZE_V1 + 17;
        let later_match = GRINDING_PARALLEL_CHUNK_SIZE_V1 + 29;
        assert!(first_match > GRINDING_PARALLEL_CHUNK_SIZE_V1 - 1);
        let search = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("private grinding test pool")
                .install(|| {
                    first_nonce_in_ordered_parallel_chunks_v1(0, |nonces| {
                        nonces.map(|nonce| nonce == first_match || nonce == later_match)
                    })
                })
        };
        assert_eq!(search(1), Some(first_match));
        assert_eq!(search(4), Some(first_match));
    }
}

#[cfg(test)]
mod merkle_payload_tests {
    use super::*;
    #[test]
    fn retained_tree_payload_counts_capacity_and_all_owners() {
        // This directly constructs storage to distinguish actual capacity from
        // logical leaf count; it need not represent a valid Merkle statement.
        let mut leaves = Vec::with_capacity(11);
        leaves.resize(4, PrivacyOuterDigestV1::default());
        let mut levels = Vec::with_capacity(7);
        levels.push(leaves);
        levels.push(vec![PrivacyOuterDigestV1::default(); 2]);
        levels.push(vec![PrivacyOuterDigestV1::default()]);
        let tree = PrivacyOuterMerkleTreeV1 { levels };
        let expected = core::mem::size_of::<PrivacyOuterMerkleTreeV1>()
            + tree.levels.capacity() * core::mem::size_of::<Vec<PrivacyOuterDigestV1>>()
            + tree
                .levels
                .iter()
                .map(|level| level.capacity() * core::mem::size_of::<PrivacyOuterDigestV1>())
                .sum::<usize>();
        assert_eq!(tree.allocated_payload_bytes_v1().unwrap(), expected);
        assert!(expected > (4 + 2 + 1) * core::mem::size_of::<PrivacyOuterDigestV1>());
    }
}

#[cfg(test)]
#[path = "outer_hash_experiment.rs"]
mod outer_hash_experiment;

#[cfg(test)]
#[path = "transparent_stark_word_views_tests.rs"]
mod word_views_tests;

#[path = "transparent_stark_product_difference.rs"]
mod product_difference;
pub(crate) use product_difference::GOLDILOCKS_PRODUCT_DIFFERENCE_SCRATCH_BYTES_V1;
