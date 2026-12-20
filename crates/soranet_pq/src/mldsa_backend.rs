//! FIPS 204 key generation and signing over the crate's safe Rust primitives.
use super::{
    ML_DSA_CONTEXT_MAX_LEN, MlDsaError, MlDsaKeyPair, MlDsaSuite,
    mldsa_primitives::{
        PolyVec, T0_BOUND, challenge_products, hint_weight, matrix_expand, matrix_pointwise,
        matrix_pointwise_from_seed, pack_hint, pack_pk, pack_sig_response, pack_sk, pack_w1,
        poly_challenge, poly_ntt, unpack_sk, vec_add, vec_caddq, vec_chknorm, vec_decompose,
        vec_invntt_tomont, vec_ntt, vec_power2round, vec_sub, vec_uniform_eta, vec_uniform_gamma1,
        w1_packed_bytes,
    },
    validate_mldsa_material_not_all_zero, validate_mldsa_secret_key_len,
    validate_mldsa_signature_len,
};
use sha3::digest::{ExtendableOutput, Update, XofReader};
use shake::Shake256;
use zeroize::Zeroizing;
const SEEDBYTES: usize = 32;
const CRHBYTES: usize = 64;
const TRBYTES: usize = 64;
const RNDBYTES: usize = 32;
#[inline]
pub(super) fn generate_keypair(
    suite: MlDsaSuite,
    coins: &[u8; SEEDBYTES],
) -> Result<MlDsaKeyPair, MlDsaError> {
    match suite {
        MlDsaSuite::MlDsa44 => mldsa44::generate_keypair(coins),
        MlDsaSuite::MlDsa65 => mldsa65::generate_keypair(coins),
        MlDsaSuite::MlDsa87 => mldsa87::generate_keypair(coins),
    }
}
// Expose suite dispatch across crates so fixed-suite clients link one signing kernel.
#[inline]
pub(super) fn sign(
    suite: MlDsaSuite,
    secret_key: &[u8],
    context: &[u8],
    message: &[u8],
    draw_coins: impl FnOnce(&mut [u8; RNDBYTES]) -> Result<(), MlDsaError>,
) -> Result<Vec<u8>, MlDsaError> {
    let mut signature = vec![0_u8; suite.signature_len()];
    sign_into(
        suite,
        secret_key,
        context,
        message,
        draw_coins,
        &mut signature,
    )?;
    Ok(signature)
}
/// Validate the key and context, draw signing coins only after both pass, and
/// write the signature into `signature`. Every refusal leaves `signature`
/// untouched; success overwrites every byte.
#[inline]
pub(super) fn sign_into(
    suite: MlDsaSuite,
    secret_key: &[u8],
    context: &[u8],
    message: &[u8],
    draw_coins: impl FnOnce(&mut [u8; RNDBYTES]) -> Result<(), MlDsaError>,
    signature: &mut [u8],
) -> Result<(), MlDsaError> {
    if context.len() > ML_DSA_CONTEXT_MAX_LEN {
        return Err(MlDsaError::ContextTooLong { len: context.len() });
    }
    validate_mldsa_secret_key_len(suite, secret_key)?;
    validate_mldsa_material_not_all_zero(suite, suite.secret_key_kind(), secret_key)?;
    validate_mldsa_signature_len(suite, signature)?;
    match suite {
        MlDsaSuite::MlDsa44 => {
            mldsa44::sign_into(secret_key, context, message, draw_coins, signature)
        }
        MlDsaSuite::MlDsa65 => {
            mldsa65::sign_into(secret_key, context, message, draw_coins, signature)
        }
        MlDsaSuite::MlDsa87 => {
            mldsa87::sign_into(secret_key, context, message, draw_coins, signature)
        }
    }
}
#[expect(
    clippy::inline_always,
    reason = "fixed-suite callers can link only the selected key-validation kernel"
)]
#[inline(always)]
pub(super) fn validate_secret_key(suite: MlDsaSuite, secret_key: &[u8]) -> Result<(), MlDsaError> {
    match suite {
        MlDsaSuite::MlDsa44 => mldsa44::validate_secret_key(secret_key).map(|_| ()),
        MlDsaSuite::MlDsa65 => mldsa65::validate_secret_key(secret_key).map(|_| ()),
        MlDsaSuite::MlDsa87 => mldsa87::validate_secret_key(secret_key).map(|_| ()),
    }
}
#[expect(
    clippy::inline_always,
    reason = "fixed-suite callers can link only the selected key-validation kernel"
)]
#[inline(always)]
pub(super) fn public_key_from_secret_key(
    suite: MlDsaSuite,
    secret_key: &[u8],
) -> Result<Vec<u8>, MlDsaError> {
    match suite {
        MlDsaSuite::MlDsa44 => mldsa44::validate_secret_key(secret_key).map(Vec::from),
        MlDsaSuite::MlDsa65 => mldsa65::validate_secret_key(secret_key).map(Vec::from),
        MlDsaSuite::MlDsa87 => mldsa87::validate_secret_key(secret_key).map(Vec::from),
    }
}
pub(super) fn shake256_into(out: &mut [u8], inputs: &[&[u8]]) {
    let mut state = Shake256::default();
    for input in inputs {
        state.update(input);
    }
    state.finalize_xof().read(out);
}
macro_rules! mldsa_suite {
    (
        $module:ident,
        suite = $suite:expr,
        k = $k:expr,
        l = $l:expr,
        eta = $eta:expr,
        tau = $tau:expr,
        beta = $beta:expr,
        gamma1 = $gamma1:expr,
        gamma2 = $gamma2:expr,
        omega = $omega:expr,
        ctilde = $ctilde:expr
    ) => {
        pub(super) mod $module {
            use super::*;
            const K: usize = $k;
            const L: usize = $l;
            const K_U8: u8 = $k;
            const L_U8: u8 = $l;
            const L_U16: u16 = $l;
            const ETA: i32 = $eta;
            const TAU: usize = $tau;
            const BETA: i32 = $beta;
            const _: () = assert!(BETA == $tau * ETA);
            const CHECK_T0_NORM: bool = $tau * T0_BOUND >= GAMMA2;
            const GAMMA1: i32 = $gamma1;
            const GAMMA2: i32 = $gamma2;
            const OMEGA: usize = $omega;
            const CTILDEBYTES: usize = $ctilde;
            const T1_PACKEDBYTES: usize = 320;
            const T0_PACKEDBYTES: usize = 416;
            const POLYETA_PACKEDBYTES: usize = if ETA == 2 { 96 } else { 128 };
            const POLYZ_PACKEDBYTES: usize = if GAMMA1 == 1 << 17 { 576 } else { 640 };
            const PUBLIC_KEY_BYTES: usize = SEEDBYTES + K * T1_PACKEDBYTES;
            const SECRET_KEY_BYTES: usize =
                2 * SEEDBYTES + TRBYTES + (L + K) * POLYETA_PACKEDBYTES + K * T0_PACKEDBYTES;
            const SIGNATURE_BYTES: usize = CTILDEBYTES + L * POLYZ_PACKEDBYTES + OMEGA + K;
            pub(in crate::mldsa) const VERIFIER: crate::mldsa::verifier::Parameters<K, L> =
                crate::mldsa::verifier::Parameters {
                    tau: TAU,
                    beta: BETA,
                    gamma1: GAMMA1,
                    gamma2: GAMMA2,
                    omega: OMEGA,
                    commitment_bytes: CTILDEBYTES,
                };
            type Polyvecl = PolyVec<L>;
            type Polyveck = PolyVec<K>;
            #[inline(never)]
            pub(super) fn generate_keypair(
                coins: &[u8; SEEDBYTES],
            ) -> Result<MlDsaKeyPair, MlDsaError> {
                let mut seed_input = Zeroizing::new([0_u8; SEEDBYTES + 2]);
                seed_input[..SEEDBYTES].copy_from_slice(coins);
                seed_input[SEEDBYTES] = K_U8;
                seed_input[SEEDBYTES + 1] = L_U8;
                let mut expanded = Zeroizing::new([0_u8; 2 * SEEDBYTES + CRHBYTES]);
                shake256_into(expanded.as_mut(), &[seed_input.as_ref()]);
                let mut rho = Zeroizing::new([0_u8; SEEDBYTES]);
                rho.copy_from_slice(&expanded[..SEEDBYTES]);
                let mut rhoprime = Zeroizing::new([0_u8; CRHBYTES]);
                rhoprime.copy_from_slice(&expanded[SEEDBYTES..SEEDBYTES + CRHBYTES]);
                let mut key = Zeroizing::new([0_u8; SEEDBYTES]);
                key.copy_from_slice(&expanded[SEEDBYTES + CRHBYTES..]);
                let s1 = vec_uniform_eta::<L>(ETA, &rhoprime, 0);
                let s2 = vec_uniform_eta::<K>(ETA, &rhoprime, L_U16);
                let mut s1_hat = s1.clone();
                vec_ntt(&mut s1_hat);
                let product = matrix_pointwise_from_seed::<K, L>(&rho, &s1_hat);
                let (public_key, t0) = public_and_t0(&rho, product, &s2);
                let mut tr = Zeroizing::new([0_u8; TRBYTES]);
                shake256_into(tr.as_mut(), &[&public_key]);
                let mut secret_key = Zeroizing::new(vec![0_u8; SECRET_KEY_BYTES]);
                pack_sk(secret_key.as_mut(), ETA, &rho, &*tr, &key, &t0, &s1, &s2);
                Ok(MlDsaKeyPair {
                    public_key: public_key.to_vec(),
                    secret_key,
                })
            }
            // Keep these zeroizing buffers local to one invocation. Validation
            // leaves s1 in the NTT domain so signing can reuse it directly.
            struct SigningKey {
                rho: Zeroizing<[u8; SEEDBYTES]>,
                tr: Zeroizing<[u8; TRBYTES]>,
                key: Zeroizing<[u8; SEEDBYTES]>,
                s1: Polyvecl,
                s2: Polyveck,
                t0: Polyveck,
            }

            impl SigningKey {
                fn empty() -> Self {
                    Self {
                        rho: Zeroizing::new([0; SEEDBYTES]),
                        tr: Zeroizing::new([0; TRBYTES]),
                        key: Zeroizing::new([0; SEEDBYTES]),
                        s1: Polyvecl::default(),
                        s2: Polyveck::default(),
                        t0: Polyveck::default(),
                    }
                }

                fn unpack(&mut self, secret_key: &[u8]) -> Result<(), MlDsaError> {
                    if !unpack_sk(
                        secret_key,
                        ETA,
                        &mut self.rho,
                        &mut self.tr,
                        &mut self.key,
                        &mut self.t0,
                        &mut self.s1,
                        &mut self.s2,
                    ) {
                        return Err(MlDsaError::SecretKeyMismatch {
                            suite: $suite,
                            kind: "s1 or s2 contains a coefficient outside the FIPS 204 range",
                        });
                    }
                    Ok(())
                }

                fn validate_and_transform(
                    &mut self,
                    secret_key: &[u8],
                    matrix: Option<&[Polyvecl; K]>,
                ) -> Result<[u8; PUBLIC_KEY_BYTES], MlDsaError> {
                    let Self {
                        rho,
                        tr,
                        key,
                        s1,
                        s2,
                        t0,
                    } = self;
                    let mut canonical = Zeroizing::new([0_u8; SECRET_KEY_BYTES]);
                    pack_sk(canonical.as_mut(), ETA, rho, tr, key, t0, s1, s2);
                    vec_ntt(s1);
                    let product = match matrix {
                        Some(matrix) => {
                            let mut result = Polyveck::default();
                            matrix_pointwise(matrix, s1, &mut result);
                            result
                        }
                        None => matrix_pointwise_from_seed::<K, L>(rho, s1),
                    };
                    let (public_key, recomputed_t0) = public_and_t0(rho, product, s2);
                    if recomputed_t0 != *t0 {
                        return Err(MlDsaError::SecretKeyMismatch {
                            suite: $suite,
                            kind: "t0 does not match rho, s1, and s2",
                        });
                    }
                    let mut expected_tr = Zeroizing::new([0_u8; TRBYTES]);
                    shake256_into(expected_tr.as_mut(), &[&public_key]);
                    if expected_tr.as_ref() != tr.as_ref() {
                        return Err(MlDsaError::SecretKeyMismatch {
                            suite: $suite,
                            kind: "tr does not match reconstructed public key",
                        });
                    }
                    if canonical.as_slice() != secret_key {
                        return Err(MlDsaError::SecretKeyMismatch {
                            suite: $suite,
                            kind: "secret key is not canonically encoded",
                        });
                    }
                    Ok(public_key)
                }
            }

            #[inline(never)]
            pub(super) fn validate_secret_key(
                secret_key: &[u8],
            ) -> Result<[u8; PUBLIC_KEY_BYTES], MlDsaError> {
                validate_mldsa_secret_key_len($suite, secret_key)?;
                let mut parts = SigningKey::empty();
                parts.unpack(secret_key)?;
                parts.validate_and_transform(secret_key, None)
            }

            fn public_and_t0(
                rho: &[u8; SEEDBYTES],
                mut t: Polyveck,
                s2: &Polyveck,
            ) -> ([u8; PUBLIC_KEY_BYTES], Polyveck) {
                // The once-reduced dot product is already small enough for INTT.
                vec_invntt_tomont(&mut t);
                vec_add(&mut t, s2);
                vec_caddq(&mut t);
                let (t1, t0) = vec_power2round(&t);
                let mut public_key = [0_u8; PUBLIC_KEY_BYTES];
                pack_pk(&mut public_key, rho, &t1);
                (public_key, t0)
            }
            #[inline(never)]
            pub(super) fn sign_into(
                secret_key: &[u8],
                context: &[u8],
                message: &[u8],
                draw_coins: impl FnOnce(&mut [u8; RNDBYTES]) -> Result<(), MlDsaError>,
                signature: &mut [u8],
            ) -> Result<(), MlDsaError> {
                let mut parts = SigningKey::empty();
                parts.unpack(secret_key)?;
                let matrix = matrix_expand::<K, L>(&parts.rho);
                parts.validate_and_transform(secret_key, Some(&matrix))?;
                let mut coins = Zeroizing::new([0; RNDBYTES]);
                draw_coins(&mut coins)?;
                sign_validated(&mut parts, &matrix, context, message, &coins, signature)
            }

            // Share one rejection loop across the distinct entropy sources.
            #[inline(never)]
            fn sign_validated(
                parts: &mut SigningKey,
                matrix: &[Polyvecl; K],
                context: &[u8],
                message: &[u8],
                coins: &[u8; RNDBYTES],
                signature: &mut [u8],
            ) -> Result<(), MlDsaError> {
                let SigningKey {
                    tr,
                    key,
                    s1,
                    s2,
                    t0,
                    ..
                } = parts;
                let context_len = u8::try_from(context.len())
                    .map_err(|_| MlDsaError::ContextTooLong { len: context.len() })?;
                let context_header = [0_u8, context_len];
                let mut mu = Zeroizing::new([0_u8; CRHBYTES]);
                shake256_into(
                    mu.as_mut(),
                    &[tr.as_ref(), &context_header, context, message],
                );
                let mut rhoprime = Zeroizing::new([0_u8; CRHBYTES]);
                shake256_into(
                    rhoprime.as_mut(),
                    &[key.as_ref(), coins.as_ref(), mu.as_ref()],
                );
                vec_ntt(s2);
                vec_ntt(t0);
                let mut w1_packed = Zeroizing::new([0_u8; K * w1_packed_bytes(GAMMA2)]);
                // Reuse the same zeroizing storage across rejection attempts.
                // Each buffer is completely overwritten before its next use.
                let mut y = Polyvecl::default();
                let mut z = Polyvecl::default();
                let mut w0 = Polyveck::default();
                let mut w1 = Polyveck::default();
                let mut h = Polyveck::default();
                let mut nonce = 0_u16;
                loop {
                    vec_uniform_gamma1(&mut y, GAMMA1, &rhoprime, nonce);
                    nonce = nonce.wrapping_add(1);
                    for (out, mask) in z.polys.iter_mut().zip(&y.polys) {
                        out.coeffs = mask.coeffs;
                    }
                    vec_ntt(&mut z);
                    matrix_pointwise(matrix, &z, &mut w0);
                    // As in key generation, the row product fits all eight inverse stages.
                    vec_invntt_tomont(&mut w0);
                    vec_decompose(GAMMA2, &mut w0, &mut w1);
                    pack_w1(w1_packed.as_mut(), GAMMA2, &w1);
                    let mut c_tilde = Zeroizing::new([0_u8; CTILDEBYTES]);
                    shake256_into(c_tilde.as_mut(), &[mu.as_ref(), w1_packed.as_ref()]);
                    let mut challenge = poly_challenge(TAU, c_tilde.as_ref());
                    poly_ntt(&mut challenge);
                    challenge_products(&mut z, &challenge, s1);
                    // c has TAU signed unit coefficients. Thus |c*s_i| <= BETA
                    // and |c*t0| <= TAU * 2^12. INTT's final scale returns the
                    // unique small representatives, even before adding y or w0.
                    vec_add(&mut z, &y);
                    if vec_chknorm(&z, GAMMA1 - BETA) {
                        continue;
                    }
                    challenge_products(&mut h, &challenge, s2);
                    vec_sub(&mut w0, &h);
                    if vec_chknorm(&w0, GAMMA2 - BETA) {
                        continue;
                    }
                    challenge_products(&mut h, &challenge, t0);
                    // Only ML-DSA-44 can reach the rejection threshold.
                    if CHECK_T0_NORM && vec_chknorm(&h, GAMMA2) {
                        continue;
                    }
                    vec_add(&mut w0, &h);
                    if hint_weight(GAMMA2, &w0, &w1) > OMEGA {
                        continue;
                    }
                    let (response, hint) = signature.split_at_mut(SIGNATURE_BYTES - OMEGA - K);
                    pack_sig_response(response, c_tilde.as_ref(), GAMMA1, &z);
                    pack_hint(hint, GAMMA2, &w0, &w1);
                    return Ok(());
                }
            }
        }
    };
}
mldsa_suite!(
    mldsa44,
    suite = MlDsaSuite::MlDsa44,
    k = 4,
    l = 4,
    eta = 2,
    tau = 39,
    beta = 78,
    gamma1 = 1 << 17,
    gamma2 = (8_380_417 - 1) / 88,
    omega = 80,
    ctilde = 32
);
mldsa_suite!(
    mldsa65,
    suite = MlDsaSuite::MlDsa65,
    k = 6,
    l = 5,
    eta = 4,
    tau = 49,
    beta = 196,
    gamma1 = 1 << 19,
    gamma2 = (8_380_417 - 1) / 32,
    omega = 55,
    ctilde = 48
);
mldsa_suite!(
    mldsa87,
    suite = MlDsaSuite::MlDsa87,
    k = 8,
    l = 7,
    eta = 2,
    tau = 60,
    beta = 120,
    gamma1 = 1 << 19,
    gamma2 = (8_380_417 - 1) / 32,
    omega = 75,
    ctilde = 64
);
