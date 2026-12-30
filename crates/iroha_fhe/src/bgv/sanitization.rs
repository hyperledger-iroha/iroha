//! Conditional ciphertext sanitization for the affine F257 review profile.
//!
//! Let Q be the product of the first five primes. Each of 40 independently
//! generated public samples obeys b_j + a_j*s = 257 e_j over R_Q. For each
//! release draw 40 independent polynomials u_j of uniform signed 40-bit
//! coefficients and a separate polynomial F of uniform signed 192-bit
//! coefficients. Add sum_j (b_j, a_j) u_j + (257 F, 0), then use the ordinary
//! congruence-preserving switch to level 1. The phase is still the same
//! plaintext modulo 257. The planner checks the worst case before any draw.
//!
//! # Conditional ciphertext-only argument
//!
//! Assume honest independent uniform public masks a_j, fresh ideal coins,
//! bounded errors and a valid source of the planned shape. Even given the
//! secret and public samples, compare the second component with uniform,
//! averaging over key generation. For two independent sets of multipliers,
//! let Z be the CRT/NTT coordinates on which all 40 pairs agree. At any other
//! coordinate, averaging over the independent uniform public masks makes
//! the two sums collide with probability 1/q there. The relative collision
//! probability (collision probability times the size of R_Q) is therefore
//! E[product_{i in Z} q_i]. For any r selected coordinates, at least ceil(r/5)
//! lie in one prime. Evaluations there form a full-rank Vandermonde minor
//! on the first ceil(r/5) coefficients. After fixing the second input and
//! the remaining coefficients, at most one choice works per multiplier,
//! as 2^40 < q. Thus the probability of agreement on all r is at most
//! 2^(-320r). Expand product_i (1 + (q_i-1) * [i in Z]). The relative
//! excess is at most (1+2^-270)^(5*N)-1 < 2^-251. Cauchy-Schwarz gives
//! average total variation below 2^-126. Translating by any source c1,
//! including a key-dependent one, leaves this distance unchanged.
//!
//! First replace the phase by the centered plaintext plus 257 F, conditioning
//! even on all multipliers. The shift in units of 257 is below 2^65 by
//! construction. The uniform interval has length 2^192, so over N=2^15
//! coefficients and at most 2^20 adaptive releases the distance is below
//! 2^-92. This removes the phase correlation with the second component,
//! which can now be replaced by uniform using the preceding bound. For a
//! fixed key each step costs at most that key's distance to uniform, so
//! averaging the sum over keys costs less than 2^-106. Given s, phase and
//! c1 determine c0. Deterministic modulus switching cannot increase the
//! distance. By the triangle inequality two equal-plaintext executions are
//! within 2^-90 over this lifetime in the ideal model.
//!
//! TODO(R.11): independently review the construction, additional RLWE
//! samples, BLAKE3 expansion assumption, release accounting, observable
//! failures, timing and erasure. The argument excludes malicious keys,
//! unverified inputs and disclosure of pre-switch ciphertexts or coins.
//! The public proof must bind the samples, transformation and level changes.

use super::{
    BgvCandidate, BgvError, BgvProfile, Ciphertext, CiphertextShape, PublicKey, SecretKey,
    coins::{CoinPurpose, Coins, EntropySource, OsEntropy, small_residue},
    poly::RnsPoly,
};
use crate::{constant_time::FixedModulus, natural::Natural};
use zeroize::Zeroizing;

const LIMBS: usize = 5;
const SAMPLES: usize = 40;
const MULTIPLIER_BYTES: usize = 5;
const FLOOD_BYTES: usize = 24;
const MULTIPLIER_RADIUS: u64 = 1 << (MULTIPLIER_BYTES * 8 - 1);

/// The evaluator's public zero samples and exact planned transformation.
///
/// Generate once with the same secret as the encryption and evaluation
/// keys. This owner has no decoder, seed input or key replacement API.
/// This owner counts attempts per sample set. The enclosing policy owner
/// must bind the samples and enforce the lifetime of the originating secret.
pub struct AffineSanitizationKey {
    samples: Vec<PublicKey>,
    source: CiphertextShape,
    flooded: CiphertextShape,
    output: CiphertextShape,
    attempts: u64,
}

impl AffineSanitizationKey {
    /// Maximum total number of releases in the conditional bound per key.
    pub const RELEASE_LIMIT: u64 = 1 << 20;
    /// Level at which the affine computation and sanitization take place.
    pub const SOURCE_LEVEL: usize = LIMBS - 1;

    /// Check the public schedule and generate the 40 zero samples directly
    /// from OS entropy. No sampled error, seed or opening key is retained.
    ///
    /// # Errors
    /// Rejects a foreign profile, invalid shape, insufficient phase headroom,
    /// key mismatch or entropy failure.
    pub fn generate(
        profile: &BgvProfile,
        secret: &SecretKey,
        source: &CiphertextShape,
    ) -> Result<Self, BgvError> {
        let (flooded, output) = plan(profile, source)?;
        secret.check_profile(profile)?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(SAMPLES)
            .map_err(|_| BgvError::Allocation)?;
        for _ in 0..SAMPLES {
            samples.push(PublicKey::generate(profile, secret)?);
        }
        Ok(Self {
            samples,
            source: source.clone(),
            flooded,
            output,
            attempts: 0,
        })
    }

    /// Ordered public zero samples to bind in the evaluation-key commitment.
    #[must_use]
    pub fn samples(&self) -> &[PublicKey] {
        &self.samples
    }

    /// Exact shape after the three public modulus switches.
    #[must_use]
    pub const fn output_shape(&self) -> &CiphertextShape {
        &self.output
    }

    /// Randomize both components and flood the phase with fresh private coins.
    ///
    /// The caller must supply a trusted evaluation under the original keys,
    /// keep the intermediate private and use a single sample set per key.
    /// Matching metadata alone establishes no ciphertext provenance. Each
    /// admitted attempt counts toward [`Self::RELEASE_LIMIT`] before the
    /// entropy draw, including failed or unwound attempts.
    ///
    /// # Errors
    /// Rejects the wrong source shape, a foreign profile, an exhausted
    /// sample set, unavailable entropy or arithmetic failure. Never returns
    /// the pre-sanitization ciphertext.
    pub fn apply(
        &mut self,
        profile: &BgvProfile,
        source: Ciphertext,
    ) -> Result<Ciphertext, BgvError> {
        self.apply_with(profile, source, &mut OsEntropy)
    }

    fn apply_with(
        &mut self,
        profile: &BgvProfile,
        source: Ciphertext,
        entropy: &mut dyn EntropySource,
    ) -> Result<Ciphertext, BgvError> {
        source.check_profile(profile)?;
        if source.shape() != self.source || self.samples.len() != SAMPLES {
            return Err(BgvError::ProfileMismatch);
        }
        if self.attempts >= Self::RELEASE_LIMIT {
            return Err(BgvError::SanitizationLimitExhausted);
        }
        self.attempts += 1;
        let mut coins = Coins::draw(entropy)?;
        let degree = profile.degree();
        let plan_of = |limb| profile.main_plan(limb);
        let mut components = source.into_components();
        let [c0, c1] = components.as_mut_slice() else {
            return Err(BgvError::Kernel);
        };
        c0.forward(plan_of)?;
        c1.forward(plan_of)?;
        let mut multiplier = RnsPoly::zero(1, degree);
        let mut data = Zeroizing::new(vec![0u8; FLOOD_BYTES * degree]);
        for (index, key) in self.samples.iter().enumerate() {
            let bytes = &mut data[..MULTIPLIER_BYTES * degree];
            coins
                .stream(
                    profile.identity(),
                    CoinPurpose::AffineZeroMultiplier,
                    index as u32,
                    0,
                )
                .bytes(bytes);
            let (b, a) = key.components();
            for limb in 0..LIMBS {
                let transform: &crate::ntt_plan::NegacyclicPlan = plan_of(limb);
                let values = multiplier.limb_mut(0);
                for (slot, raw) in values
                    .iter_mut()
                    .zip(bytes.as_chunks::<MULTIPLIER_BYTES>().0)
                {
                    *slot = small_residue(signed_multiplier(raw), transform.prime());
                }
                transform.forward(values)?;
                transform.pointwise_mul_add_assign(c0.limb_mut(limb), b.limb(limb), values)?;
                transform.pointwise_mul_add_assign(c1.limb_mut(limb), a.limb(limb), values)?;
            }
        }
        c0.inverse(plan_of)?;
        c1.inverse(plan_of)?;
        coins
            .stream(profile.identity(), CoinPurpose::AffinePhaseFlood, 0, 0)
            .bytes(&mut data);
        for limb in 0..LIMBS {
            let fixed: FixedModulus = plan_of(limb).fixed();
            let radix = fixed.reduce_u64(1 << 48);
            let bias = fixed.power(2, 191);
            for (slot, raw) in c0
                .limb_mut(limb)
                .iter_mut()
                .zip(data.as_chunks::<FLOOD_BYTES>().0)
            {
                let flood = flood_residue(raw, fixed, radix, bias);
                *slot = fixed.add_canonical(*slot, fixed.multiply(257, flood));
            }
        }
        let flooded = Ciphertext::from_shape(profile, self.flooded.clone(), components);
        let output = profile.switch_to_level(&flooded, self.output.level())?;
        if output.shape() != self.output {
            return Err(BgvError::Kernel);
        }
        Ok(output)
    }
}

fn plan(
    profile: &BgvProfile,
    source: &CiphertextShape,
) -> Result<(CiphertextShape, CiphertextShape), BgvError> {
    if profile.parameters() != &BgvCandidate::AffineF257.review_parameters()?
        || source.plaintext_precision() != profile.master_plaintext()
        || source.level() != AffineSanitizationKey::SOURCE_LEVEL
        || source.components() != 2
    {
        return Err(BgvError::ProfileMismatch);
    }
    // Centered source m + t*e and the mask phase t*sum e_j*u_j.
    let t = profile.master_plaintext_modulus();
    let mask = Natural::from_u64(MULTIPLIER_RADIUS)
        .mul_u64(profile.degree() as u64)
        .mul_u64(profile.error_bound())
        .mul_u64(SAMPLES as u64);
    let mixed: Natural = source.bound().add(&mask.mul_u64(t));
    if mixed.add_u64(t / 2) >= Natural::from_u128(1u128 << 65).mul_u64(t) {
        return Err(BgvError::NoiseBudgetExceeded {
            level: source.level(),
        });
    }
    let flood = Natural::from_words_le(&[0, 0, 1 << 63]);
    let flooded = profile.plan_claimed(
        profile.master_plaintext(),
        source.level(),
        2,
        mixed.add(&flood.mul_u64(t)),
    )?;
    let output = profile.plan_switch_to_level(&flooded, 1)?;
    Ok((flooded, output))
}

// Offset binary. Both input widths have a power-of-two range, so the
// samplers need no secret-dependent branches or rejection loops.
fn signed_multiplier(bytes: &[u8; MULTIPLIER_BYTES]) -> i64 {
    let mut word = [0; 8];
    word[..MULTIPLIER_BYTES].copy_from_slice(bytes);
    i64::from_le_bytes(word) - MULTIPLIER_RADIUS.cast_signed()
}

// All four base-2^48 digits are strictly below every admitted 50-bit prime.
fn flood_residue(bytes: &[u8; FLOOD_BYTES], fixed: FixedModulus, radix: u64, bias: u64) -> u64 {
    let mut value = 0;
    for &[a, b, c, d, e, f] in bytes.as_chunks::<6>().0.iter().rev() {
        let digit = u64::from_le_bytes([a, b, c, d, e, f, 0, 0]);
        value = fixed.add_canonical(fixed.multiply(value, radix), digit);
    }
    fixed.sub_canonical(value, bias)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bgv::{
        Plaintext,
        coins::tests::{ScriptedEntropy, seed},
    };

    fn profile() -> BgvProfile {
        BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap()
    }

    // Independent coefficient-domain replay on a public test tape. The
    // endpoints exercise opposite wrap signs and every multiplier. Even
    // 40 * 32768 products of 50- and 40-bit values fit in i128.
    fn check_sanitized_coefficients(
        profile: &BgvProfile,
        key: &AffineSanitizationKey,
        source: &Ciphertext,
        output: &Ciphertext,
    ) {
        let n = profile.degree();
        let indices = [0, n / 2, n - 1];
        let primes = &profile.parameters().main_primes;
        let draw = |tag, index: u32, len| {
            let mut hash = blake3::Hasher::new_derive_key("iroha_fhe bgv v1 coin stream");
            hash.update(profile.identity());
            hash.update(&[tag]);
            hash.update(&index.to_le_bytes());
            hash.update(&0u32.to_le_bytes());
            hash.update(&seed(1));
            let mut bytes = vec![0; len];
            hash.finalize_xof().fill(&mut bytes);
            bytes
        };
        let mut sums = [[[0i128; 5]; 2]; 3];
        for (index, sample) in key.samples().iter().enumerate() {
            let words = sample.canonical_words(profile).unwrap();
            let multipliers: Vec<_> = draw(11, index as u32, 5 * n)
                .chunks_exact(5)
                .map(|chunk| {
                    chunk
                        .iter()
                        .rev()
                        .fold(0i128, |a, &v| 256 * a + i128::from(v))
                        - (1 << 39)
                })
                .collect();
            for (positions, &k) in sums.iter_mut().zip(&indices) {
                for (component, residues) in positions.iter_mut().enumerate() {
                    for (limb, sum) in residues.iter_mut().enumerate() {
                        let start = (component * primes.len() + limb) * n;
                        for (j, &word) in words[start..start + n].iter().enumerate() {
                            let term = i128::from(word) * multipliers[(k + n - j) % n];
                            *sum += if j > k { -term } else { term };
                        }
                    }
                }
            }
        }
        let flood = draw(12, 0, 24 * n);
        let input = source.canonical_words();
        let expected = output.canonical_words();
        for (positions, &k) in sums.iter_mut().zip(&indices) {
            for (component, residues) in positions.iter_mut().enumerate() {
                for (limb, value) in residues.iter_mut().enumerate() {
                    let q = i128::from(primes[limb]);
                    *value += i128::from(input[(component * 5 + limb) * n + k]);
                    if component == 0 {
                        let bytes = &flood[k * 24..(k + 1) * 24];
                        let mut f = i128::from(bytes[23]) - 128;
                        for &b in bytes[..23].iter().rev() {
                            f = (f * 256 + i128::from(b)).rem_euclid(q);
                        }
                        *value += 257 * f;
                    }
                    *value = value.rem_euclid(q);
                }
                for drop in (2..5).rev() {
                    let d = i128::from(primes[drop]);
                    let inverse =
                        |v, q| i128::from(crate::modular::mod_inv_prime_u64(v, q).unwrap());
                    let mut correction = (residues[drop] * inverse(257, primes[drop])) % d;
                    if correction > d / 2 {
                        correction -= d;
                    }
                    for i in 0..drop {
                        let q = primes[i];
                        residues[i] = ((residues[i] - 257 * correction)
                            * inverse(primes[drop] % q, q))
                        .rem_euclid(i128::from(q));
                    }
                }
                for i in 0..2 {
                    assert_eq!(
                        residues[i],
                        i128::from(expected[(component * 2 + i) * n + k])
                    );
                }
            }
        }
    }

    #[test]
    fn offset_binary_endpoints_match_wide_integer_reduction() {
        assert_eq!(signed_multiplier(&[0; 5]), -(1 << 39));
        assert_eq!(signed_multiplier(&[255; 5]), (1 << 39) - 1);
        assert_eq!(signed_multiplier(&[0, 0, 0, 0, 128]), 0);
        let profile = profile();
        for limb in 0..LIMBS {
            let fixed = profile.main_plan(limb).fixed();
            let prime = fixed.modulus;
            let bias = Natural::from_words_le(&[0, 0, 1 << 63])
                .rem_u64(prime)
                .unwrap();
            for words in [
                [0, 0, 0],
                [0, 0, 1 << 63],
                [u64::MAX; 3],
                [u64::MAX, u64::MAX, (1 << 63) - 1],
                [0x7a5f3ed4b213, 0xe7f4070e, 0x0fff_ffff_ffff_ffff],
            ] {
                let raw = Natural::from_words_le(&words).rem_u64(prime).unwrap();
                let bytes = words
                    .map(u64::to_le_bytes)
                    .as_flattened()
                    .try_into()
                    .unwrap();
                assert_eq!(
                    flood_residue(&bytes, fixed, 1 << 48, fixed.power(2, 191)),
                    (raw + prime - bias) % prime
                );
            }
        }
    }

    #[test]
    fn public_headroom_and_lifetime_bounds_hold_only_on_the_selected_shape() {
        let profile = profile();
        let t = profile.master_plaintext();
        let prime_bits = 50;
        for &q in &profile.parameters().main_primes[..LIMBS] {
            assert_eq!(q.bit_width() as usize, prime_bits);
            assert!(q > 1 << (8 * MULTIPLIER_BYTES));
        }
        // Relative collision excess <= 2*d*2^(-gap), d < 2^18.
        let gap = SAMPLES * MULTIPLIER_BYTES * 8 / LIMBS - prime_bits;
        assert_eq!(gap, 270);
        assert!(LIMBS * profile.degree() < (1 << 18));
        assert_eq!(gap - 19, 251);
        // Over H releases the phase error term is < 2^-92.
        let release_bits = AffineSanitizationKey::RELEASE_LIMIT.ilog2() as usize;
        assert_eq!(
            FLOOD_BYTES * 8 - 65 - profile.degree().ilog2() as usize - release_bits,
            92
        );
        let mask = (1_u128 << 39) * 40 * (1 << 15) * 21;
        let limit = ((1u128 << 65) - mask) * 257 - 128;
        let claimed = |l, parts, bound| {
            profile
                .plan_claimed(t, l, parts, Natural::from_u128(bound))
                .unwrap()
        };
        let (flooded, output) = plan(&profile, &claimed(4, 2, limit - 1)).unwrap();
        assert_eq!(flooded.level(), 4);
        assert_eq!(flooded.bound_bits(), 200);
        assert_eq!(output.level(), 1);
        assert!(output.bound_bits() < 56);
        assert_eq!(
            plan(&profile, &claimed(4, 2, limit)),
            Err(BgvError::NoiseBudgetExceeded { level: 4 })
        );
        assert_eq!(
            plan(&profile, &claimed(3, 2, 1)),
            Err(BgvError::ProfileMismatch)
        );
        assert_eq!(
            plan(&profile, &claimed(4, 3, 1)),
            Err(BgvError::ProfileMismatch)
        );
        let wrong = BgvProfile::candidate(BgvCandidate::AffineF257).unwrap();
        assert_eq!(
            plan(&wrong, &claimed(4, 2, 1)),
            Err(BgvError::ProfileMismatch)
        );
    }

    #[test]
    fn both_components_change_and_decrypt_exactly_with_deterministic_coin_replay() {
        let profile = profile();
        let secret = SecretKey::generate(&profile).unwrap();
        // Include a nonzero mask and dense plaintext so both source components
        // contribute to the coefficient-domain replay at every retained prime.
        let message = Plaintext::new(
            &profile,
            profile.master_plaintext(),
            (0..profile.degree()).map(|i| (i % 257) as u64).collect(),
        )
        .unwrap();
        let public = PublicKey::generate(&profile, &secret).unwrap();
        let source = profile
            .switch_to_level(
                &public.encrypt(&profile, &message).unwrap(),
                AffineSanitizationKey::SOURCE_LEVEL,
            )
            .unwrap();
        let mut key = AffineSanitizationKey::generate(&profile, &secret, &source.shape()).unwrap();
        assert_eq!(key.samples().len(), 40);
        let mut entropy = ScriptedEntropy {
            results: vec![None, Some(seed(1)), Some(seed(1)), Some(seed(2))],
            calls: 0,
        };
        let wrong = profile.switch_down(&source).unwrap();
        assert_eq!(
            key.apply_with(&profile, wrong, &mut entropy),
            Err(BgvError::ProfileMismatch)
        );
        assert_eq!(entropy.calls, 0);
        assert_eq!(key.attempts, 0);
        assert_eq!(
            key.apply_with(&profile, source.clone(), &mut entropy),
            Err(BgvError::EntropyUnavailable)
        );
        assert_eq!(key.attempts, 1);
        let output = key
            .apply_with(&profile, source.clone(), &mut entropy)
            .unwrap();
        assert_eq!(output.shape(), *key.output_shape());
        check_sanitized_coefficients(&profile, &key, &source, &output);
        assert_eq!(
            output,
            key.apply_with(&profile, source.clone(), &mut entropy)
                .unwrap()
        );
        key.attempts = AffineSanitizationKey::RELEASE_LIMIT - 1;
        let other = key
            .apply_with(&profile, source.clone(), &mut entropy)
            .unwrap();
        assert_eq!(key.attempts, AffineSanitizationKey::RELEASE_LIMIT);
        assert_eq!(
            key.apply_with(&profile, source, &mut entropy),
            Err(BgvError::SanitizationLimitExhausted)
        );
        assert_eq!(entropy.calls, 4);
        for i in 0..2 {
            assert_ne!(output.components()[i], other.components()[i]);
        }
        for result in [output, other] {
            assert_eq!(
                secret.decrypt(&profile, &result).unwrap().coefficients(),
                message.coefficients()
            );
        }
    }
}
