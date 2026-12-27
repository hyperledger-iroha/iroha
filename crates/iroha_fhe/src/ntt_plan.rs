//! Precomputed constant-time negacyclic transform for one NTT prime.
//!
//! [`NegacyclicPlan`] pins the powers of a primitive `2n`-th root of unity
//! `psi` modulo an odd prime below `2^62` and runs the merged negacyclic
//! transform of Longa and Naehrig: the twist by `psi^i` is folded into the
//! butterflies, so no separate twisting pass and no bit-reversal pass exist.
//!
//! Layout, fixed for every target:
//!
//! - [`NegacyclicPlan::forward`] takes coefficients in natural order and
//!   leaves evaluations in bit-reversed order: output `k` is the value of the
//!   polynomial at `psi^(2 * bitrev(k) + 1)`.
//! - [`NegacyclicPlan::inverse`] is its exact inverse, including the division
//!   by `n`.
//! - Point-wise products of two forward transforms are the transform of the
//!   negacyclic product, whatever the evaluation order.
//!
//! Each butterfly uses a lazy Shoup product by a pinned twiddle. Stored
//! values stay below four times the modulus between forward stages and below
//! twice the modulus between inverse stages. Reduction and indexing follow a
//! fixed schedule independent of the coefficient values. The transform returns
//! canonical residues for every modulus. This scalar kernel also serves
//! secret polynomials.
// TODO: add NEON/AVX2/Metal/CUDA butterflies for 50 to 60-bit moduli once a
// profile is fixed (plan decision a2.1); each must return the words of this
// scalar path, which stays the fallback.
use crate::{
    constant_time::{FixedModulus, reduce_once_u64},
    modular,
};
use thiserror::Error;

/// Exclusive upper bound of a plan modulus.
pub const PLAN_MODULUS_BOUND: u64 = 1 << 62;

/// Failure to build a [`NegacyclicPlan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum NttPlanError {
    /// The degree is not a power of two of at least two.
    #[error("transform degree must be a power of two of at least two")]
    UnsupportedDegree,
    /// The modulus is even, below three or not below `2^62`.
    #[error("transform modulus must be an odd prime in [3, 2^62)")]
    ModulusOutOfRange,
    /// The modulus is composite.
    #[error("transform modulus must be prime")]
    CompositeModulus,
    /// `psi` is not a primitive `2n`-th root of unity modulo the modulus.
    #[error("psi must be a primitive 2n-th root of unity")]
    RootNotPrimitive,
    /// A slice has the wrong full or subring dimension for this plan.
    #[error("expected {expected} coefficients, found {found}")]
    LengthMismatch {
        /// The plan degree.
        expected: usize,
        /// The slice length.
        found: usize,
    },
}

/// Pinned transform constants of one prime and one power-of-two degree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NegacyclicPlan {
    fixed: FixedModulus,
    degree: usize,
    psi: u64,
    /// Shoup quotients of `psi^bitrev(k)` for `k` in `0..n`.
    forward_quotients: Vec<u64>,
    /// Shoup quotients of `psi^-bitrev(k)` for `k` in `0..n`.
    inverse_quotients: Vec<u64>,
    /// `n^-1` in Montgomery form.
    inverse_degree: u64,
}

/// `value * 2^64 mod modulus` for any word.
fn to_montgomery(fixed: FixedModulus, value: u64) -> u64 {
    fixed.montgomery_reduce_u128(u128::from(value) * u128::from(fixed.montgomery_r_squared))
}

/// `value * constant mod modulus` for any word and a Montgomery-form constant.
fn mul_by_montgomery_constant(fixed: FixedModulus, value: u64, constant: u64) -> u64 {
    fixed.montgomery_reduce_u128(u128::from(value) * u128::from(constant))
}

/// With R = 2^64, wR = cq + r. Multiplying its low word by q^-1 gives
/// c = r*(-q^-1) mod R. Since w < q, this word is the entire Shoup quotient.
fn shoup_quotient(fixed: FixedModulus, root: u64) -> u64 {
    to_montgomery(fixed, root).wrapping_mul(fixed.montgomery_negative_inverse)
}

/// Recover the root once per group. For odd q and 0 < w < q, wR-q < c*q < wR.
fn root_from_quotient(quotient: u64, modulus: u64) -> u64 {
    modular::low_u64_from_u128((u128::from(quotient) * u128::from(modulus)) >> 64) + 1
}

/// Since x < R, floor(x*c/R) underestimates floor(x*w/q) by at most one.
/// The true difference is in [0, 2q), so its low word is exact.
fn shoup_product_lazy(value: u64, root: u64, quotient: u64, modulus: u64) -> u64 {
    let estimate = modular::low_u64_from_u128((u128::from(value) * u128::from(quotient)) >> 64);
    value
        .wrapping_mul(root)
        .wrapping_sub(estimate.wrapping_mul(modulus))
}

impl NegacyclicPlan {
    /// Pin the transform of degree `degree` modulo the prime `modulus` with root `psi`.
    ///
    /// # Errors
    /// [`NttPlanError::UnsupportedDegree`], [`NttPlanError::ModulusOutOfRange`],
    /// [`NttPlanError::CompositeModulus`] or [`NttPlanError::RootNotPrimitive`].
    pub fn new(degree: usize, modulus: u64, psi: u64) -> Result<Self, NttPlanError> {
        if degree < 2 || !degree.is_power_of_two() {
            return Err(NttPlanError::UnsupportedDegree);
        }
        if modulus >= PLAN_MODULUS_BOUND {
            return Err(NttPlanError::ModulusOutOfRange);
        }
        let fixed = FixedModulus::derive(modulus).ok_or(NttPlanError::ModulusOutOfRange)?;
        if !modular::is_prime_u64(modulus) {
            return Err(NttPlanError::CompositeModulus);
        }
        let order = u64::try_from(degree)
            .ok()
            .and_then(|degree| degree.checked_mul(2))
            .ok_or(NttPlanError::UnsupportedDegree)?;
        if !modular::is_primitive_root_of_order(modulus, psi, order) {
            return Err(NttPlanError::RootNotPrimitive);
        }
        let inverse_psi =
            modular::mod_inv_prime_u64(psi, modulus).ok_or(NttPlanError::RootNotPrimitive)?;
        let inverse_degree = modular::mod_inv_prime_u64(order / 2, modulus)
            .ok_or(NttPlanError::UnsupportedDegree)?;
        let bits = degree.ilog2();
        let mut forward_quotients = vec![0_u64; degree];
        let mut inverse_quotients = vec![0_u64; degree];
        let mut forward_power = 1_u64;
        let mut inverse_power = 1_u64;
        for exponent in 0..degree {
            let slot = exponent.reverse_bits() >> (usize::BITS - bits);
            forward_quotients[slot] = shoup_quotient(fixed, forward_power);
            inverse_quotients[slot] = shoup_quotient(fixed, inverse_power);
            forward_power = fixed.multiply(forward_power, psi);
            inverse_power = fixed.multiply(inverse_power, inverse_psi);
        }
        Ok(Self {
            fixed,
            degree,
            psi,
            forward_quotients,
            inverse_quotients,
            inverse_degree: to_montgomery(fixed, inverse_degree),
        })
    }

    /// The prime modulus.
    #[must_use]
    pub const fn prime(&self) -> u64 {
        self.fixed.modulus
    }

    /// The branch-free arithmetic of the modulus.
    #[must_use]
    pub const fn fixed(&self) -> FixedModulus {
        self.fixed
    }

    /// The transform degree `n`.
    #[must_use]
    pub const fn degree(&self) -> usize {
        self.degree
    }

    /// The pinned primitive `2n`-th root of unity.
    #[must_use]
    pub const fn psi(&self) -> u64 {
        self.psi
    }

    fn check_len(&self, values: &[u64]) -> Result<(), NttPlanError> {
        if values.len() == self.degree {
            Ok(())
        } else {
            Err(NttPlanError::LengthMismatch {
                expected: self.degree,
                found: values.len(),
            })
        }
    }

    /// Stride of a public power-of-two subring in the coefficient basis.
    fn subring_stride(&self, degree: usize) -> Result<usize, NttPlanError> {
        if degree.is_power_of_two() && degree <= self.degree {
            Ok(self.degree / degree)
        } else {
            Err(NttPlanError::LengthMismatch {
                expected: self.degree,
                found: degree,
            })
        }
    }

    /// Forward transform in place: natural-order coefficients to bit-reversed evaluations.
    ///
    /// Operands must be canonical residues.
    ///
    /// # Errors
    /// [`NttPlanError::LengthMismatch`], leaving `values` untouched.
    pub fn forward(&self, values: &mut [u64]) -> Result<(), NttPlanError> {
        self.check_len(values)?;
        self.forward_butterflies(values);
        Ok(())
    }

    /// Transform the canonical coefficients of `g(Y)` for `Y = X^(N/S)`.
    /// The length `S` must divide `N` and may be one. Each bit-reversed result
    /// repeats over `N/S` consecutive evaluations of the embedded polynomial.
    pub(crate) fn forward_subring(&self, values: &mut [u64]) -> Result<(), NttPlanError> {
        self.subring_stride(values.len())?;
        self.forward_butterflies(values);
        Ok(())
    }

    /// For a validated length S, reversing the low log2(S) bits in a log2(N)-bit
    /// word multiplies the reversed index by N/S. The twiddle prefix therefore
    /// supplies exactly the powers of the subring root `psi^(N/S)`.
    fn forward_butterflies(&self, values: &mut [u64]) {
        let fixed: FixedModulus = self.fixed;
        let twice_prime = 2 * fixed.modulus;
        let mut span = values.len();
        let mut groups = 1_usize;
        while groups < values.len() {
            span /= 2;
            for (group, chunk) in values.chunks_exact_mut(2 * span).enumerate() {
                let quotient = self.forward_quotients[groups + group];
                let root = root_from_quotient(quotient, fixed.modulus);
                let (low, high) = chunk.split_at_mut(span);
                for (left, right) in low.iter_mut().zip(high.iter_mut()) {
                    // q < 2^62, so a value below 4q fits in a word. The
                    // twiddle is below q and the lazy product is below 2q.
                    let product = shoup_product_lazy(*right, root, quotient, fixed.modulus);
                    let left_value = reduce_once_u64(*left, twice_prime);
                    *left = left_value + product;
                    *right = left_value + twice_prime - product;
                }
            }
            groups *= 2;
        }
        for value in values {
            *value = fixed.reduce_once(reduce_once_u64(*value, twice_prime));
        }
    }

    /// Inverse transform in place: bit-reversed evaluations to natural-order coefficients.
    ///
    /// Operands must be canonical residues.
    ///
    /// # Errors
    /// [`NttPlanError::LengthMismatch`], leaving `values` untouched.
    pub fn inverse(&self, values: &mut [u64]) -> Result<(), NttPlanError> {
        self.check_len(values)?;
        let fixed: FixedModulus = self.fixed;
        let twice_prime = 2 * fixed.modulus;
        let mut span = 1_usize;
        let mut groups = self.degree / 2;
        while groups >= 1 {
            for (group, chunk) in values.chunks_exact_mut(2 * span).enumerate() {
                let quotient = self.inverse_quotients[groups + group];
                let root = root_from_quotient(quotient, fixed.modulus);
                let (low, high) = chunk.split_at_mut(span);
                for (left, right) in low.iter_mut().zip(high.iter_mut()) {
                    let left_value = *left;
                    let right_value = *right;
                    // Both inputs are below 2q. Both the sum and the
                    // biased difference are below 4q.
                    *left = reduce_once_u64(left_value + right_value, twice_prime);
                    let difference = left_value + twice_prime - right_value;
                    *right = shoup_product_lazy(difference, root, quotient, fixed.modulus);
                }
            }
            span *= 2;
            groups /= 2;
        }
        for value in values.iter_mut() {
            *value = mul_by_montgomery_constant(fixed, *value, self.inverse_degree);
        }
        Ok(())
    }

    /// `lhs[i] = lhs[i] * rhs[i]` for canonical residues.
    ///
    /// # Errors
    /// [`NttPlanError::LengthMismatch`], leaving `lhs` untouched.
    pub fn pointwise_mul_assign(&self, lhs: &mut [u64], rhs: &[u64]) -> Result<(), NttPlanError> {
        self.check_len(lhs)?;
        self.check_len(rhs)?;
        let fixed: FixedModulus = self.fixed;
        for (left, &right) in lhs.iter_mut().zip(rhs) {
            *left = fixed.multiply(*left, right);
        }
        Ok(())
    }

    /// `accumulator[i] += lhs[i] * rhs[i]` for canonical residues.
    ///
    /// # Errors
    /// [`NttPlanError::LengthMismatch`], leaving `accumulator` untouched.
    pub fn pointwise_mul_add_assign(
        &self,
        accumulator: &mut [u64],
        lhs: &[u64],
        rhs: &[u64],
    ) -> Result<(), NttPlanError> {
        self.check_len(accumulator)?;
        self.check_len(lhs)?;
        self.check_len(rhs)?;
        let fixed: FixedModulus = self.fixed;
        for ((slot, &left), &right) in accumulator.iter_mut().zip(lhs).zip(rhs) {
            *slot = fixed.add_canonical(*slot, fixed.multiply(left, right));
        }
        Ok(())
    }

    /// Multiply a full evaluation vector by the repeated evaluations of a subring element.
    /// All residues are canonical. Dimensions are checked before the first write.
    pub(crate) fn pointwise_subring_mul_assign(
        &self,
        lhs: &mut [u64],
        rhs: &[u64],
    ) -> Result<(), NttPlanError> {
        if rhs.len() == self.degree {
            return self.pointwise_mul_assign(lhs, rhs);
        }
        self.check_len(lhs)?;
        let stride = self.subring_stride(rhs.len())?;
        let fixed = self.fixed;
        for (group, &scalar) in lhs.chunks_exact_mut(stride).zip(rhs) {
            let multiplier = to_montgomery(fixed, scalar);
            for entry in group {
                *entry = mul_by_montgomery_constant(fixed, *entry, multiplier);
            }
        }
        Ok(())
    }

    /// Add the product of a full vector and a compact subring element in evaluation form.
    /// Dimensions are checked before the first write. Each group shares one Montgomery multiplier.
    pub(crate) fn pointwise_subring_mul_add_assign(
        &self,
        accumulator: &mut [u64],
        lhs: &[u64],
        rhs: &[u64],
    ) -> Result<(), NttPlanError> {
        if rhs.len() == self.degree {
            return self.pointwise_mul_add_assign(accumulator, lhs, rhs);
        }
        self.check_len(accumulator)?;
        self.check_len(lhs)?;
        let stride = self.subring_stride(rhs.len())?;
        let fixed: FixedModulus = self.fixed;
        let groups = accumulator
            .chunks_exact_mut(stride)
            .zip(lhs.chunks_exact(stride));
        for ((sums, entries), &scalar) in groups.zip(rhs) {
            let multiplier = to_montgomery(fixed, scalar);
            for (sum, &entry) in sums.iter_mut().zip(entries) {
                *sum =
                    fixed.add_canonical(*sum, mul_by_montgomery_constant(fixed, entry, multiplier));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        modular::{WordModulus, primitive_root_of_order_with_candidate_limit},
        ntt::forward_negacyclic_ntt_with,
        polynomial::negacyclic_mul_mod_schoolbook,
    };

    /// The first chain prime of the N = 2^14, t = 257 candidate: `1 mod 2 * 2^14 * 257`.
    const PRIME_50: u64 = 562_950_180_667_393;
    /// A 60-bit prime `1 mod 2 * 2^16 * 257`.
    const PRIME_60: u64 = 576_460_752_472_375_297;

    fn plan(degree: usize, modulus: u64) -> NegacyclicPlan {
        let psi = primitive_root_of_order_with_candidate_limit(modulus, 2 * degree as u64, 1 << 16)
            .expect("root");
        NegacyclicPlan::new(degree, modulus, psi).expect("plan")
    }

    fn sample(degree: usize, modulus: u64, seed: u64) -> Vec<u64> {
        let mut state = seed | 1;
        (0..degree)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                // Mix boundary residues in with the pseudo-random ones.
                match state >> 61 {
                    0 => 0,
                    1 => modulus - 1,
                    _ => state % modulus,
                }
            })
            .collect()
    }

    #[test]
    fn one_word_twiddles_recover_the_root_and_keep_the_full_lazy_range() {
        for modulus in [3, 257, PRIME_50, PRIME_60, PLAN_MODULUS_BOUND - 1] {
            for root in [1, modulus / 2, modulus - 1] {
                let quotient = shoup_quotient(FixedModulus::derive(modulus).unwrap(), root);
                assert_eq!(
                    u128::from(quotient),
                    (u128::from(root) << 64) / u128::from(modulus)
                );
                assert_eq!(root_from_quotient(quotient, modulus), root);
                for value in [0, 1, modulus - 1, 2 * modulus, 4 * modulus - 1, u64::MAX] {
                    let result = shoup_product_lazy(value, root, quotient, modulus);
                    assert!(result < 2 * modulus);
                    assert_eq!(
                        u128::from(result % modulus),
                        u128::from(value) * u128::from(root) % u128::from(modulus)
                    );
                }
            }
        }
    }

    #[test]
    fn construction_rejects_invalid_parameters() {
        let psi = plan(16, PRIME_50).psi();
        assert_eq!(
            NegacyclicPlan::new(0, PRIME_50, psi),
            Err(NttPlanError::UnsupportedDegree)
        );
        assert_eq!(
            NegacyclicPlan::new(1, PRIME_50, psi),
            Err(NttPlanError::UnsupportedDegree)
        );
        assert_eq!(
            NegacyclicPlan::new(12, PRIME_50, psi),
            Err(NttPlanError::UnsupportedDegree)
        );
        assert_eq!(
            NegacyclicPlan::new(16, 1 << 62, psi),
            Err(NttPlanError::ModulusOutOfRange)
        );
        assert_eq!(
            NegacyclicPlan::new(16, 2, 1),
            Err(NttPlanError::ModulusOutOfRange)
        );
        assert_eq!(
            NegacyclicPlan::new(16, PRIME_50 + 2, psi),
            Err(NttPlanError::CompositeModulus)
        );
        // psi^2 has order n, not 2n.
        let square = crate::modular::mul_mod_u64(psi, psi, PRIME_50);
        assert_eq!(
            NegacyclicPlan::new(16, PRIME_50, square),
            Err(NttPlanError::RootNotPrimitive)
        );
        assert_eq!(
            NegacyclicPlan::new(16, PRIME_50, 0),
            Err(NttPlanError::RootNotPrimitive)
        );
        let built = plan(16, PRIME_50);
        assert_eq!(built.prime(), PRIME_50);
        assert_eq!(built.degree(), 16);
        assert_eq!(built.fixed().modulus, PRIME_50);
    }

    #[test]
    fn forward_is_the_reference_transform_in_bit_reversed_order() {
        for (degree, modulus) in [
            (2_usize, PRIME_50),
            (8, PRIME_50),
            (64, PRIME_60),
            (128, 257),
            // 2^62 - 8703 exercises the full lazy word range.
            (128, 4_611_686_018_427_379_201),
        ] {
            let plan = plan(degree, modulus);
            let coefficients = sample(degree, modulus, 0x51 + degree as u64);
            let mut tabled = coefficients.clone();
            plan.forward(&mut tabled).expect("forward");
            let mut reference = coefficients.clone();
            forward_negacyclic_ntt_with(&mut reference, &WordModulus(modulus), plan.psi())
                .expect("reference");
            let bits = degree.ilog2();
            for (index, &value) in tabled.iter().enumerate() {
                let natural = index.reverse_bits() >> (usize::BITS - bits);
                assert_eq!(value, reference[natural], "degree {degree} index {index}");
                assert!(value < modulus);
            }
            plan.inverse(&mut tabled).expect("inverse");
            assert_eq!(tabled, coefficients);
        }
    }

    #[test]
    fn pointwise_product_is_the_schoolbook_negacyclic_product() {
        for (degree, modulus) in [(4_usize, PRIME_50), (32, PRIME_60), (128, 257)] {
            let plan = plan(degree, modulus);
            let lhs = sample(degree, modulus, 3);
            let rhs = sample(degree, modulus, 7);
            let expected = negacyclic_mul_mod_schoolbook(&lhs, &rhs, degree, modulus);
            let mut lhs_eval = lhs.clone();
            let mut rhs_eval = rhs.clone();
            plan.forward(&mut lhs_eval).expect("forward");
            plan.forward(&mut rhs_eval).expect("forward");
            let mut accumulated = vec![0_u64; degree];
            plan.pointwise_mul_add_assign(&mut accumulated, &lhs_eval, &rhs_eval)
                .expect("accumulate");
            plan.pointwise_mul_add_assign(&mut accumulated, &lhs_eval, &rhs_eval)
                .expect("accumulate");
            plan.pointwise_mul_assign(&mut lhs_eval, &rhs_eval)
                .expect("product");
            plan.inverse(&mut lhs_eval).expect("inverse");
            assert_eq!(lhs_eval, expected);
            plan.inverse(&mut accumulated).expect("inverse");
            let doubled: Vec<u64> = expected
                .iter()
                .map(|&value| crate::modular::add_mod_u64(value, value, modulus))
                .collect();
            assert_eq!(accumulated, doubled);
        }
    }

    #[test]
    fn subring_evaluations_and_products_match_dense_embedding() {
        for (degree, modulus, sizes) in [
            (8, PRIME_50, &[1, 2, 4, 8][..]),
            (128, 257, &[1, 2, 4, 8, 16, 32, 64, 128]),
            (128, 4_611_686_018_427_379_201, &[1, 4, 32, 128]),
            (16_384, PRIME_60, &[128]),
        ] {
            let plan = plan(degree, modulus);
            let image = sample(degree, modulus, 3);
            for &size in sizes {
                let stride = degree / size;
                let mut compact = sample(size, modulus, 5);
                compact[0] = modulus - 1;
                let mut dense = vec![0; degree];
                for (coefficient, &value) in dense.iter_mut().step_by(stride).zip(&compact) {
                    *coefficient = value;
                }
                plan.forward(&mut dense).unwrap();
                plan.forward_subring(&mut compact).unwrap();
                for (group, &value) in dense.chunks_exact(stride).zip(&compact) {
                    assert!(group.iter().all(|&entry| entry == value));
                }
                let mut product = image.clone();
                let mut expected = image.clone();
                plan.pointwise_subring_mul_assign(&mut product, &compact)
                    .unwrap();
                plan.pointwise_mul_assign(&mut expected, &dense).unwrap();
                assert_eq!(product, expected);

                let mut sum = sample(degree, modulus, 7);
                let mut expected = sum.clone();
                plan.pointwise_subring_mul_add_assign(&mut sum, &image, &compact)
                    .unwrap();
                plan.pointwise_mul_add_assign(&mut expected, &image, &dense)
                    .unwrap();
                assert_eq!(sum, expected);
            }
        }
    }

    /// Output `k` is `g(w^(2 * bitrev_S(k) + 1))` for `w = psi^(N/S)`, by Horner.
    fn subring_evaluations_by_definition(plan: &NegacyclicPlan, coefficients: &[u64]) -> Vec<u64> {
        let modulus = plan.prime();
        let size = coefficients.len();
        let cofactor = u64::try_from(plan.degree() / size).expect("cofactor");
        let root = crate::modular::mod_pow_u64(plan.psi(), cofactor, modulus);
        let bits = size.ilog2();
        (0..size)
            .map(|index| {
                let reversed = if bits == 0 {
                    0
                } else {
                    index.reverse_bits() >> (usize::BITS - bits)
                };
                let exponent = u64::try_from(2 * reversed + 1).expect("exponent");
                let point = crate::modular::mod_pow_u64(root, exponent, modulus);
                coefficients.iter().rev().fold(0, |sum, &coefficient| {
                    crate::modular::add_mod_u64(
                        crate::modular::mul_mod_u64(sum, point, modulus),
                        coefficient,
                        modulus,
                    )
                })
            })
            .collect()
    }

    #[test]
    fn forward_butterflies_evaluate_subring_polynomials_at_bit_reversed_odd_roots() {
        for (degree, modulus, sizes) in [
            (8, PRIME_50, &[1, 2, 4, 8][..]),
            (128, 257, &[1, 2, 8, 64, 128]),
            // 2^62 - 8703 exercises the full lazy word range.
            (128, 4_611_686_018_427_379_201, &[2, 16, 128]),
            (1024, PRIME_60, &[4, 256]),
        ] {
            let plan = plan(degree, modulus);
            for &size in sizes {
                let seed = 0x3b + u64::try_from(size).expect("size");
                let mut values = sample(size, modulus, seed);
                let expected = subring_evaluations_by_definition(&plan, &values);
                plan.forward_butterflies(&mut values);
                assert_eq!(values, expected, "degree {degree}, size {size}");
            }
        }
    }

    #[test]
    fn subring_stride_is_the_cofactor_of_each_power_of_two_length_up_to_the_degree() {
        for (degree, modulus) in [(2, PRIME_50), (8, PRIME_50), (128, 257)] {
            let plan = plan(degree, modulus);
            // The power-of-two stride s with s * length = degree, if one exists.
            let cofactor = |length: usize| {
                (0..=degree.ilog2())
                    .map(|bits| 1_usize << bits)
                    .find(|&stride| stride.checked_mul(length) == Some(degree))
            };
            let mut accepted = 0_u32;
            let lengths = (0..=2 * degree + 1).chain([3 * degree, usize::MAX / 2 + 1, usize::MAX]);
            for length in lengths {
                let expected = cofactor(length).ok_or(NttPlanError::LengthMismatch {
                    expected: degree,
                    found: length,
                });
                assert_eq!(plan.subring_stride(length), expected, "length {length}");
                accepted += u32::from(expected.is_ok());
            }
            assert_eq!(accepted, degree.ilog2() + 1);
        }
    }

    #[test]
    fn subring_dimension_errors_precede_all_writes() {
        let plan = plan(8, PRIME_50);
        let mut full = [1; 8];
        let mut short = [2; 7];
        let mismatch = |found| Err(NttPlanError::LengthMismatch { expected: 8, found });
        for size in [0, 3, 7, 16] {
            let mut bad = vec![3; size];
            assert_eq!(plan.forward_subring(&mut bad), mismatch(size));
            assert_eq!(bad, vec![3; size]);
            assert_eq!(
                plan.pointwise_subring_mul_assign(&mut full, &bad),
                mismatch(size)
            );
            assert_eq!(
                plan.pointwise_subring_mul_add_assign(&mut full, &[4; 8], &bad),
                mismatch(size)
            );
        }
        for size in [1, 4, 8] {
            let rhs = vec![5; size];
            assert_eq!(
                plan.pointwise_subring_mul_assign(&mut short, &rhs),
                mismatch(7)
            );
            assert_eq!(
                plan.pointwise_subring_mul_add_assign(&mut full, &short, &rhs),
                mismatch(7)
            );
            assert_eq!(
                plan.pointwise_subring_mul_add_assign(&mut short, &full, &rhs),
                mismatch(7)
            );
        }
        assert_eq!(full, [1; 8]);
        assert_eq!(short, [2; 7]);
    }

    #[test]
    fn wrong_lengths_are_rejected_without_touching_the_input() {
        let plan = plan(8, PRIME_50);
        let mut short = vec![1_u64; 7];
        let mismatch = Err(NttPlanError::LengthMismatch {
            expected: 8,
            found: 7,
        });
        assert_eq!(plan.forward(&mut short), mismatch);
        assert_eq!(plan.inverse(&mut short), mismatch);
        assert_eq!(short, vec![1_u64; 7]);
        let mut full = vec![2_u64; 8];
        assert_eq!(plan.pointwise_mul_assign(&mut full, &short), mismatch);
        assert_eq!(plan.pointwise_mul_assign(&mut short, &full), mismatch);
        assert_eq!(
            plan.pointwise_mul_add_assign(&mut full, &short, &short),
            mismatch
        );
        let full_copy = full.clone();
        assert_eq!(
            plan.pointwise_mul_add_assign(&mut short, &full_copy, &full_copy),
            mismatch
        );
        assert_eq!(
            plan.pointwise_mul_add_assign(&mut full, &full_copy, &short),
            mismatch
        );
        assert_eq!(full, vec![2_u64; 8]);
    }

    #[test]
    fn montgomery_helpers_reduce_any_word() {
        let fixed = FixedModulus::derive(PRIME_60).expect("fixed");
        for value in [0_u64, 1, PRIME_60 - 1, PRIME_60, u64::MAX, 1 << 63] {
            let constant = to_montgomery(fixed, 7);
            assert_eq!(
                mul_by_montgomery_constant(fixed, value, constant),
                crate::modular::mul_mod_u64(value, 7, PRIME_60)
            );
            assert_eq!(
                mul_by_montgomery_constant(fixed, 1, to_montgomery(fixed, value)),
                value % PRIME_60
            );
        }
    }
}
