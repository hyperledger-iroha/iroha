//! Local BGV key and two-component decryption checks for a prover holding the key.
//!
//! The public-key error and optional Galois digit errors come directly from
//! key generation. The phase is a transient coefficient-form witness at the
//! ciphertext's exact level. The key owner can borrow the checked values
//! for local proving.

use super::{
    BgvError, BgvProfile, EvaluationKeys, GaloisKeyErrors, PublicKey, RnsPoly, SecretKey,
    SwitchingKey, SwitchingKeyKind, galois_power, masked_error, small_automorphism,
    small_to_evaluation,
};
use crate::{
    bgv::{Ciphertext, CiphertextShape, Plaintext, cipher::decode_inner_product},
    constant_time::{equal_bit_u64, greater_than_bit_u64, select_u64},
    modular::low_u64_from_u128,
    natural::Natural,
};
use zeroize::{Zeroize as _, Zeroizing};

/// Borrowed view of a checked, centered decryption phase in coefficient order.
///
/// The owner clears both buffers when the proving callback returns or unwinds.
/// It has no serialization, cloning or formatting implementation.
pub struct CenteredPhase {
    stride: usize,
    magnitudes: Box<[u64]>,
    negative: Box<[u8]>,
}

impl CenteredPhase {
    fn new(profile: &BgvProfile, level: usize) -> Result<Self, BgvError> {
        let stride = profile.level(level)?.basis.len();
        let count = profile
            .degree()
            .checked_mul(stride)
            .ok_or(BgvError::Allocation)?;
        Ok(Self {
            stride,
            magnitudes: vec![0; count].into_boxed_slice(),
            negative: vec![0; profile.degree()].into_boxed_slice(),
        })
    }

    /// Number of words per magnitude, equal to the active main-prime count.
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// Fixed-width unsigned magnitudes, least significant word first within
    /// each consecutive group of [`Self::stride`] words.
    #[must_use]
    pub fn magnitudes(&self) -> &[u64] {
        &self.magnitudes
    }

    /// One sign byte per coefficient. Negative values use one and all others
    /// (including zero) use zero.
    #[must_use]
    pub fn negative(&self) -> &[u8] {
        &self.negative
    }

    fn write_coefficient(&mut self, index: usize, primes: &[u64], digits: &[u64], sign: u64) {
        // The product of the public primes fits in stride words. Evaluate
        // the mixed-radix digits at this fixed width, never normalizing a
        // secret integer. For a negative value use the digits of Q-1-x,
        // then add one at the least significant digit to obtain Q-x.
        let start = index * self.stride;
        let words = &mut self.magnitudes[start..start + self.stride];
        self.negative[index] = u8::from(sign != 0);
        words.fill(0);
        for i in (0..self.stride).rev() {
            let digit = select_u64(digits[i], primes[i] - 1 - digits[i], sign);
            let mut carry = u128::from(digit) + u128::from(sign & u64::from(i == 0));
            for word in &mut *words {
                let value = u128::from(*word) * u128::from(primes[i]) + carry;
                *word = low_u64_from_u128(value);
                carry = value >> 64;
            }
        }
    }
}

impl Drop for CenteredPhase {
    fn drop(&mut self) {
        self.magnitudes.as_mut().zeroize();
        self.negative.as_mut().zeroize();
        #[cfg(test)]
        tests::observe_clear(self);
    }
}

/// Private opening of the public-key equation sampled alongside a key set.
///
/// Keep this with the secret key. The error clears on drop and has no export
/// or import format. This witness cannot establish a claim to a remote party.
pub struct DecryptionKeyWitness {
    identity: [u8; 32],
    error: Zeroizing<Vec<i64>>,
}

impl DecryptionKeyWitness {
    pub(super) fn new(profile: &BgvProfile, error: Zeroizing<Vec<i64>>) -> Self {
        Self {
            identity: *profile.identity(),
            error,
        }
    }

    /// Lend the original private inputs to a trusted key prover after
    /// checking the ternary secret and all public and Galois key equations.
    /// Every digit uses one bounded error across all main and special primes.
    /// This does not check the relinearization key or prove honest sampling.
    /// The callback must clear any private copies it creates.
    ///
    /// # Errors
    /// Rejects foreign profiles, mismatched Galois sets, malformed error
    /// vectors or a failed key equation before invoking the callback.
    pub fn with_key_generation_witness<T>(
        &self,
        profile: &BgvProfile,
        (secret, public): (&SecretKey, &PublicKey),
        evaluation: &EvaluationKeys,
        errors: &GaloisKeyErrors,
        callback: impl FnOnce(&[i64], &[i64], &GaloisKeyErrors) -> T,
    ) -> Result<T, BgvError> {
        evaluation.relinearization().check_profile(profile)?;
        if errors.0.keys().ne(evaluation.galois.keys())
            || errors
                .0
                .values()
                .any(|digits| digits.len() != profile.digit_count())
        {
            return Err(BgvError::WrongSwitchingKey);
        }
        self.check_key(profile, secret, public)?;
        for (&element, key) in &evaluation.galois {
            key.check_profile(profile)?;
            if key.kind() != SwitchingKeyKind::Galois(element)
                || key.digits.len() != profile.digit_count()
            {
                return Err(BgvError::WrongSwitchingKey);
            }
            let power = galois_power(profile, element)?;
            let image = small_automorphism(secret.coefficients(), power);
            let source = small_to_evaluation(profile, &image, profile.full_limbs())?;
            for (digit, (b, a)) in key.digits.iter().enumerate() {
                let error = errors
                    .digit(element, digit)
                    .ok_or(BgvError::WrongSwitchingKey)?;
                if error.len() != profile.degree()
                    || error.iter().fold(0_u64, |invalid, e| {
                        invalid | u64::from(e.unsigned_abs() > profile.error_bound())
                    }) != 0
                {
                    return Err(BgvError::DecryptionWitnessMismatch);
                }
                let expected = SwitchingKey::body(profile, secret, &source, digit, a, error)?;
                check_words(expected.words(), b.words())?;
            }
        }
        Ok(callback(secret.coefficients(), &self.error, errors))
    }

    /// Check a local decryption claim for an independently bound output shape.
    ///
    /// Checks the ternary secret and its stored transform, the sampled error
    /// and public-key equation, and the complete bounded phase and plaintext.
    /// The caller binds the public key, exact ciphertext and expected shape to
    /// its statement. No plaintext, key material or proof is returned.
    ///
    /// # Errors
    /// Refuses a profile, shape, key relation, phase or plaintext mismatch,
    /// or a failure of the underlying arithmetic.
    pub fn check(
        &self,
        profile: &BgvProfile,
        secret: &SecretKey,
        public: &PublicKey,
        ciphertext: &Ciphertext,
        expected: &CiphertextShape,
        plaintext: &Plaintext,
    ) -> Result<(), BgvError> {
        self.check_claim(
            profile,
            (secret, public),
            ciphertext,
            expected,
            plaintext,
            None,
        )
    }

    /// Lend the checked ternary secret, original sampled key error and
    /// centered phase to the secret-key owner's trusted proving code.
    ///
    /// The caller must already hold the explicit secret key. The callback
    /// has the same custody obligations as the caller, including clearing
    /// any witness copies it creates. No borrowed slice may escape.
    ///
    /// # Errors
    /// Rejects the same claims as [`Self::check`] before invoking the callback.
    pub fn with_witness<T>(
        &self,
        profile: &BgvProfile,
        keys: (&SecretKey, &PublicKey),
        ciphertext: &Ciphertext,
        expected: &CiphertextShape,
        plaintext: &Plaintext,
        callback: impl FnOnce(&[i64], &[i64], &CenteredPhase) -> T,
    ) -> Result<T, BgvError> {
        ciphertext.check_profile(profile)?;
        let mut centered = CenteredPhase::new(profile, ciphertext.level())?;
        self.check_claim(
            profile,
            keys,
            ciphertext,
            expected,
            plaintext,
            Some(&mut centered),
        )?;
        Ok(callback(keys.0.coefficients(), &self.error, &centered))
    }

    fn check_claim(
        &self,
        profile: &BgvProfile,
        (secret, public): (&SecretKey, &PublicKey),
        ciphertext: &Ciphertext,
        expected: &CiphertextShape,
        plaintext: &Plaintext,
        centered: Option<&mut CenteredPhase>,
    ) -> Result<(), BgvError> {
        ciphertext.check_profile(profile)?;
        expected.check_profile(profile)?;
        plaintext.check_profile(profile)?;
        if expected.components() != 2
            || ciphertext.shape() != *expected
            || plaintext.plaintext_precision() != expected.plaintext_precision()
            || expected.bound() > profile.capacity(expected.level())?
        {
            return Err(BgvError::DecryptionWitnessMismatch);
        }
        self.check_key(profile, secret, public)?;
        let phase = secret.inner_product(profile, ciphertext)?;
        check_phase(profile, secret, ciphertext, phase, plaintext, centered)
    }

    fn check_key(
        &self,
        profile: &BgvProfile,
        secret: &SecretKey,
        public: &PublicKey,
    ) -> Result<(), BgvError> {
        secret.check_profile(profile)?;
        public.check_profile(profile)?;
        if &self.identity != profile.identity() {
            return Err(BgvError::ProfileMismatch);
        }
        if secret.coefficients().len() != profile.degree() || self.error.len() != profile.degree() {
            return Err(BgvError::DecryptionWitnessMismatch);
        }
        let mut invalid = 0_u64;
        for (&s, &e) in secret.coefficients().iter().zip(self.error.iter()) {
            invalid |= u64::from(s.unsigned_abs() > 1);
            invalid |= u64::from(e.unsigned_abs() > profile.error_bound());
        }
        if invalid != 0 {
            return Err(BgvError::DecryptionWitnessMismatch);
        }

        let transform = small_to_evaluation(profile, secret.coefficients(), profile.full_limbs())?;
        check_words(transform.words(), secret.evaluation().words())?;
        drop(transform);
        let (b, a) = public.components();
        let computed = masked_error(profile, secret, a, &self.error, profile.top_level() + 1)?;
        check_words(computed.words(), b.words())
    }
}

fn check_words(lhs: &[u64], rhs: &[u64]) -> Result<(), BgvError> {
    let mut difference = u64::from(lhs.len() != rhs.len());
    for (&a, &b) in lhs.iter().zip(rhs) {
        difference |= a ^ b;
    }
    if difference != 0 {
        return Err(BgvError::DecryptionWitnessMismatch);
    }
    Ok(())
}

fn check_phase(
    profile: &BgvProfile,
    secret: &SecretKey,
    ciphertext: &Ciphertext,
    mut phase: RnsPoly,
    plaintext: &Plaintext,
    centered: Option<&mut CenteredPhase>,
) -> Result<(), BgvError> {
    let [c0, c1] = ciphertext.components() else {
        return Err(BgvError::DecryptionWitnessMismatch);
    };
    let level = ciphertext.level();
    check_bound(
        profile,
        level,
        ciphertext.noise_bound().as_natural(),
        &phase,
        centered,
    )?;
    // Centered reduction at this level binds every plaintext coefficient,
    // including those outside the caller's selected slots.
    let decoded = decode_inner_product(profile, ciphertext.plaintext_precision(), level, &phase)?;
    check_words(decoded.coefficients(), plaintext.coefficients())?;
    drop(decoded);

    // Independently enforce NTT(phase - c0) = NTT(c1) * NTT(s) at every
    // retained prime. Consume the clearing phase buffer as the residual.
    let plan = |limb| profile.main_plan(limb);
    phase.sub_assign(c0, plan)?;
    phase.forward(plan)?;
    let mut product = c1.clone();
    product.forward(plan)?;
    product.pointwise_mul_assign(&secret.evaluation().prefix(level + 1), plan)?;
    check_words(phase.words(), product.words())
}

/// Check the centered phase against a public bound `B <= (Q-1)/2`. The only
/// accepted canonical representatives are `[0, B]` and `(Q-1-B, Q)`. The mixed
/// radix digits of `Q-1-B` are the per-prime complements of those of `B`.
fn check_bound(
    profile: &BgvProfile,
    level: usize,
    bound: &Natural,
    phase: &RnsPoly,
    mut centered: Option<&mut CenteredPhase>,
) -> Result<(), BgvError> {
    let basis = &profile.level(level)?.basis;
    let primes = &profile.parameters().main_primes[..basis.len()];
    if phase.limbs() != basis.len() || phase.words().len() != basis.len() * profile.degree() {
        return Err(BgvError::DecryptionWitnessMismatch);
    }
    let mut limit = Vec::with_capacity(primes.len());
    for &prime in primes {
        limit.push(bound.rem_u64(prime).ok_or(BgvError::Kernel)?);
    }
    basis.mixed_radix_in_place(&mut limit)?;
    let mut digits = Zeroizing::new(vec![0_u64; primes.len()]);
    let mut invalid = 0_u64;
    for index in 0..profile.degree() {
        for (limb, &prime) in primes.iter().enumerate() {
            let word = phase.limb(limb)[index];
            invalid |= u64::from(word >= prime);
            digits[limb] = word;
        }
        basis.mixed_radix_in_place(&mut digits)?;
        // Process least significant digits first. Each more significant
        // unequal digit supersedes the comparison below it.
        let mut above = 0_u64;
        let mut negative = 0_u64;
        for ((&digit, &max), &prime) in digits.iter().zip(&limit).zip(primes) {
            let complement = prime - 1 - max;
            above = greater_than_bit_u64(digit, max) | (equal_bit_u64(digit, max) & above);
            negative = greater_than_bit_u64(digit, complement)
                | (equal_bit_u64(digit, complement) & negative);
        }
        invalid |= above & (1 ^ negative);
        if let Some(output) = centered.as_deref_mut() {
            output.write_coefficient(index, primes, &digits, basis.exceeds_half_bit(&digits));
        }
    }
    if invalid != 0 {
        return Err(BgvError::DecryptionWitnessMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bgv::{BgvParameters, KeySet, poly::clearing_observer::cleared_words};

    std::thread_local! {
        static CLEARED_PHASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn observe_clear(phase: &CenteredPhase) {
        assert!(phase.magnitudes().iter().all(|&word| word == 0));
        assert!(phase.negative().iter().all(|&sign| sign == 0));
        CLEARED_PHASES.with(|counter| counter.set(counter.get() + 1));
    }

    fn profile() -> BgvProfile {
        BgvProfile::new(BgvParameters::derive(4, 257, 1, (30, 3), (31, 2), 2).unwrap()).unwrap()
    }

    #[test]
    fn prover_borrows_original_key_material_and_clears_phase_on_every_exit() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let profile = profile();
        let (keys, witness) = KeySet::generate_with_decryption_witness(&profile, &[]).unwrap();
        let precision = profile.master_plaintext();
        let plain = Plaintext::constant(&profile, precision, 256).unwrap();
        let wrong = Plaintext::constant(&profile, precision, 1).unwrap();
        let ct = Ciphertext::trivial(&profile, &plain, profile.top_level()).unwrap();
        let before = CLEARED_PHASES.with(std::cell::Cell::get);
        let visit = |claim: &Plaintext, unwind: bool| {
            witness.with_witness(
                &profile,
                (&keys.secret, &keys.public),
                &ct,
                &ct.shape(),
                claim,
                |secret, error, phase| {
                    assert!(std::ptr::eq(secret, keys.secret.coefficients()));
                    assert!(std::ptr::eq(error, witness.error.as_slice()));
                    assert_eq!(phase.stride(), ct.level() + 1);
                    assert_eq!(phase.magnitudes().len(), phase.stride() * profile.degree());
                    assert_eq!(phase.negative().len(), profile.degree());
                    // The public trivial ciphertext contains exactly -1, then zeros.
                    assert_eq!(phase.magnitudes()[0], 1);
                    assert_eq!(phase.negative()[0], 1);
                    assert!(phase.magnitudes()[1..].iter().all(|&v| v == 0));
                    assert!(phase.negative()[1..].iter().all(|&v| v == 0));
                    assert!(!unwind, "unwind in trusted witness consumer");
                    7
                },
            )
        };
        assert_eq!(visit(&plain, false), Ok(7));
        assert_eq!(
            visit(&wrong, true),
            Err(BgvError::DecryptionWitnessMismatch)
        );
        assert!(catch_unwind(AssertUnwindSafe(|| visit(&plain, true))).is_err());
        assert_eq!(CLEARED_PHASES.with(std::cell::Cell::get), before + 3);
    }

    #[test]
    fn checks_complete_plaintext_and_exact_level_after_evaluation() {
        let profile = profile();
        let (keys, witness) = KeySet::generate_with_decryption_witness(&profile, &[]).unwrap();
        let precision = profile.master_plaintext();
        let input = Plaintext::constant(&profile, precision, 250).unwrap();
        let fresh = keys.public.encrypt(&profile, &input).unwrap();
        let sum = profile.add_plain(&fresh, &input).unwrap();
        for level in 0..=profile.top_level() {
            let ct = profile.switch_to_level(&sum, level).unwrap();
            let plain = keys.secret.decrypt(&profile, &ct).unwrap();
            assert_eq!(plain.coefficients()[0], 243);
            let check = |shape: &CiphertextShape, claim: &Plaintext| {
                witness.check(&profile, &keys.secret, &keys.public, &ct, shape, claim)
            };
            let before = cleared_words();
            check(&ct.shape(), &plain).unwrap();
            assert!(cleared_words() >= before + (level + 1) * profile.degree());
            assert_eq!(
                check(&fresh.shape(), &plain),
                Err(BgvError::DecryptionWitnessMismatch)
            );
            let mut changed = plain.coefficients().to_vec();
            *changed.last_mut().unwrap() = 1;
            let wrong = Plaintext::new(&profile, precision, changed).unwrap();
            assert_eq!(
                check(&ct.shape(), &wrong),
                Err(BgvError::DecryptionWitnessMismatch)
            );
        }
    }

    #[test]
    fn rejects_changed_secret_transform_public_key_and_sampled_error() {
        let profile = profile();
        let (mut keys, mut witness) =
            KeySet::generate_with_decryption_witness(&profile, &[]).unwrap();
        let other = KeySet::generate(&profile, &[]).unwrap();
        let reject = Err(BgvError::DecryptionWitnessMismatch);
        assert_eq!(
            witness.check_key(&profile, &keys.secret, &other.public),
            reject
        );
        assert_eq!(
            witness.check_key(&profile, &other.secret, &keys.public),
            reject
        );
        let last = profile.degree() - 1;
        let saved = witness.error[last];
        witness.error[last] = if saved == 0 { 1 } else { 0 };
        assert_eq!(
            witness.check_key(&profile, &keys.secret, &keys.public),
            reject
        );
        witness.error[last] = i64::MIN;
        assert_eq!(
            witness.check_key(&profile, &keys.secret, &keys.public),
            reject
        );
        witness.error[last] = saved;

        let saved = keys.secret.coefficients[last];
        keys.secret.coefficients[last] = 2;
        assert_eq!(
            witness.check_key(&profile, &keys.secret, &keys.public),
            reject
        );
        keys.secret.coefficients[last] = saved;
        // The last special-prime limb is outside the public-key equation.
        *keys.secret.evaluation.words_mut().last_mut().unwrap() ^= 1;
        assert_eq!(
            witness.check_key(&profile, &keys.secret, &keys.public),
            reject
        );
    }

    #[test]
    fn rejects_forged_phase_even_with_consistent_plaintext_and_clears_it() {
        let profile = profile();
        let keys = KeySet::generate(&profile, &[]).unwrap();
        let precision = profile.master_plaintext();
        let zero = Plaintext::constant(&profile, precision, 0).unwrap();
        let message = Plaintext::constant(&profile, precision, 123).unwrap();
        let ct = keys.public.encrypt(&profile, &message).unwrap();
        let phase = RnsPoly::zero(ct.level() + 1, profile.degree());
        let size = phase.words().len();
        let before = cleared_words();
        assert_eq!(
            check_phase(&profile, &keys.secret, &ct, phase, &zero, None),
            Err(BgvError::DecryptionWitnessMismatch)
        );
        assert!(cleared_words() >= before + size);
    }

    #[test]
    fn centered_phase_bound_includes_both_endpoints_and_rejects_aliases() {
        let profile = profile();
        let reject = Err(BgvError::DecryptionWitnessMismatch);
        for level in 0..=profile.top_level() {
            let q = profile.level_modulus(level).unwrap();
            // Exercise a multiword limit and carries across mixed-radix digits.
            for limit in [
                Natural::from_u64(0),
                Natural::from_u64(1),
                profile.capacity(level).unwrap().half_floor(),
            ] {
                let mut phase = RnsPoly::zero(level + 1, profile.degree());
                let last = profile.degree() - 1;
                for extra in [0, 1] {
                    let magnitude = limit.add_u64(extra);
                    for (negative, value) in [
                        (false, magnitude.clone()),
                        (!magnitude.is_zero(), q.checked_sub(&magnitude).unwrap()),
                    ] {
                        for limb in 0..=level {
                            let prime = profile.main_plan(limb).prime();
                            phase.limb_mut(limb)[last] = value.rem_u64(prime).unwrap();
                        }
                        let mut centered = CenteredPhase::new(&profile, level).unwrap();
                        let result =
                            check_bound(&profile, level, &limit, &phase, Some(&mut centered));
                        assert_eq!(result, if extra == 0 { Ok(()) } else { reject });
                        if extra == 0 {
                            let start = last * centered.stride();
                            assert_eq!(
                                Natural::from_words_le(&centered.magnitudes()[start..]),
                                magnitude
                            );
                            assert_eq!(centered.negative()[last], u8::from(negative));
                        }
                    }
                }
                *phase.words_mut().last_mut().unwrap() = profile.main_plan(level).prime();
                assert_eq!(check_bound(&profile, level, &limit, &phase, None), reject);
            }
        }
    }
}
