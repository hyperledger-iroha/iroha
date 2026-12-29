//! Transparent (untrusted-setup) Halo2-style proof system skeleton.
//!
//! This crate provides a from-scratch, transparent polynomial-commitment and
//! Inner-Product Argument (IPA) based opening scheme suitable as the backbone
//! for Halo2/PLONKish arithmetizations. It focuses on determinism and
//! portability, and avoids any trusted setup by deriving generators
//! deterministically from a transcript domain separation tag (DST).
//!
//! Notes
//! - This is a foundational, minimal implementation intended for integration
//!   and iteration. It implements deterministic transcripts (SHA3-256/512),
//!   polynomial commit/open with IPA proofs, and ships deterministic backends
//!   for Pasta/Pallas and BN254. An optional Goldilocks backend remains
//!   available for compatibility testing.
//! - Cryptographic security depends on the chosen backend curve/field. Both
//!   backends derive generators transparently from the shared DST so proofs are
//!   reproducible across hosts. Additional backends can be added in the future
//!   as deterministic implementations mature.
//! - API is designed to be no-std-friendly in the future, but currently
//!   targets `std` for simplicity.
//!
//! The default `full` feature preserves the complete proof-system API.
//! Wire/data-model consumers that only need canonical Poseidon helpers and
//! Vega protocol constants can select `protocol-primitives` without compiling
//! proof generation, verification, parameter, or key-material modules.

#![deny(missing_docs)]
#![deny(unsafe_code)]

#[cfg(feature = "full")]
pub mod backend;
#[cfg(feature = "full")]
pub mod confidential;
#[cfg(feature = "full")]
pub mod envelope;
#[cfg(feature = "full")]
mod errors;
#[cfg(feature = "full")]
mod field;
#[cfg(feature = "full")]
mod group;
#[cfg(feature = "full")]
mod hash;
#[cfg(feature = "full")]
mod ipa;
#[cfg(feature = "full")]
mod norito_types;
#[cfg(feature = "full")]
mod params;
#[cfg(feature = "full")]
mod poly;
#[cfg(feature = "protocol-primitives")]
pub mod poseidon;
#[cfg(feature = "full")]
mod transcript;
#[cfg(feature = "full")]
pub mod vega;
#[cfg(feature = "protocol-primitives")]
mod vega_protocol_constants;

/// Constants that define the canonical Vega mDL protocol shape.
#[cfg(all(feature = "protocol-primitives", not(feature = "full")))]
pub mod vega {
    pub use crate::vega_protocol_constants::*;
}

// Re-exports for the default (Pallas) backend.
#[cfg(feature = "goldilocks_backend")]
pub use backend::goldilocks::{
    Group as GoldilocksGroup, IpaProof as GoldilocksIpaProof, IpaProver as GoldilocksIpaProver,
    IpaVerifier as GoldilocksIpaVerifier, Params as GoldilocksParams,
    Polynomial as GoldilocksPolynomial, Scalar as GoldilocksScalar,
};
#[cfg(feature = "full")]
pub use backend::{
    IpaBackend, IpaGroup, IpaScalar, bn254,
    bn254::{
        GroupElem as Bn254Group, IpaProof as Bn254IpaProof, IpaProver as Bn254IpaProver,
        IpaVerifier as Bn254IpaVerifier, Params as Bn254Params, Polynomial as Bn254Polynomial,
        Scalar as Bn254Scalar,
    },
    pallas,
    pallas::{
        Group as GroupElem, IpaProof, IpaProver, IpaVerifier, Params, Polynomial,
        Scalar as PrimeField64,
    },
};
#[cfg(feature = "full")]
pub use envelope::{
    CURVE_PASTA, ENVELOPE_VERSION, EnvelopeError, FLAG_LOOKUPS, Halo2ProofEnvelope,
    Halo2ProofEnvelopeHeader, PCS_IPA, PUBLIC_INPUT_STRIDE, TRANSCRIPT_BLAKE2B,
};
#[cfg(feature = "full")]
pub use errors::Error;
#[cfg(feature = "full")]
pub use ipa::{
    IpaRoundChallenge, IpaVerifierAccumulation, IpaVerifierAccumulationRound,
    IpaVerifierBVectorReduction, IpaVerifierBVectorReductionRound, IpaVerifierTranscriptBinding,
    IpaVerifierTranscriptProjection, IpaVerifierWitness, derive_ipa_verifier_accumulation,
    derive_ipa_verifier_b_vector_reduction, derive_ipa_verifier_round_challenges,
    derive_ipa_verifier_transcript_binding, derive_ipa_verifier_transcript_projection,
    derive_ipa_verifier_witness, ipa_transcript_binding_compress, ipa_transcript_binding_round,
    validate_ipa_verifier_transcript_binding, validate_ipa_verifier_transcript_projection,
    validate_ipa_verifier_witness,
};
#[cfg(feature = "full")]
pub use norito_types::{
    IpaParams, IpaProofData, OpenVerifyEnvelope, PolyOpenPublic, PolyOpenTranscriptMetadata,
    ZkCurveId,
};
#[cfg(feature = "full")]
pub use transcript::Transcript;

/// Resource limits for standalone `OpenVerifyEnvelope` decoding.
///
/// Limits are always finite. Runtime callers should construct this value from
/// their configured ZK policy; convenience APIs use the conservative V1
/// defaults.
#[cfg(feature = "full")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenVerifyLimits {
    /// Maximum allowed circuit/domain size exponent (`n <= 2^max_k`).
    max_k: u32,
    /// Maximum allowed transcript label length in bytes.
    max_transcript_label_len: usize,
}

#[cfg(feature = "full")]
impl OpenVerifyLimits {
    /// Conservative V1 circuit/domain size exponent ceiling.
    pub const DEFAULT_MAX_K: u32 = 16;
    /// Conservative V1 transcript-label byte ceiling.
    pub const DEFAULT_MAX_TRANSCRIPT_LABEL_LEN: usize = 64;

    /// Creates an explicit finite limit set.
    #[must_use]
    pub const fn new(max_k: u32, max_transcript_label_len: usize) -> Self {
        Self {
            max_k,
            max_transcript_label_len,
        }
    }
}

#[cfg(feature = "full")]
impl Default for OpenVerifyLimits {
    fn default() -> Self {
        Self::new(Self::DEFAULT_MAX_K, Self::DEFAULT_MAX_TRANSCRIPT_LABEL_LEN)
    }
}

/// Crate constants and domain separation tags.
#[cfg(feature = "full")]
pub mod constants {
    /// Domain Separation Tag for generator derivation and transcript usage.
    pub const DST: &str = "IROHA-ZK-HALO2-IPA-v1";
}

// Test module (private)
#[cfg(all(test, feature = "full"))]
mod tests;

#[cfg(feature = "full")]
pub mod norito_helpers {
    //! Conversions between internal types and Norito wire types.
    use std::sync::Arc;

    use super::*;
    use crate::{
        backend::{IpaBackend, pallas::PallasBackend},
        errors::Error,
    };

    /// Encode backend parameters into the Norito wire representation.
    pub fn params_to_wire<B: IpaBackend>(params: &crate::params::Params<B>) -> IpaParams {
        IpaParams {
            version: 1,
            curve_id: B::CURVE_ID.as_u16(),
            n: params.n() as u32,
            g: params.g().iter().map(|g| g.to_bytes()).collect(),
            h: params.h().iter().map(|h| h.to_bytes()).collect(),
            u: params.u().to_bytes(),
        }
    }

    /// Decode parameters for a specific backend.
    pub fn params_from_wire<B: IpaBackend + 'static>(
        w: &IpaParams,
    ) -> Result<Arc<crate::params::Params<B>>, Error> {
        crate::params::params_from_wire_backend::<B>(w)
    }

    /// Encode an IPA proof for transport.
    pub fn proof_to_wire<B: IpaBackend>(proof: &crate::ipa::IpaProof<B>) -> IpaProofData {
        IpaProofData {
            version: 1,
            l: proof.l_vec.iter().map(|g| g.to_bytes()).collect(),
            r: proof.r_vec.iter().map(|g| g.to_bytes()).collect(),
            a_final: proof.a_final.to_bytes(),
            b_final: proof.b_final.to_bytes(),
        }
    }

    /// Decode an IPA proof for a specific backend.
    pub fn proof_from_wire<B: IpaBackend>(
        w: &IpaProofData,
    ) -> Result<crate::ipa::IpaProof<B>, Error> {
        proof_from_wire_backend::<B>(w)
    }

    fn proof_from_wire_backend<B: IpaBackend>(
        w: &IpaProofData,
    ) -> Result<crate::ipa::IpaProof<B>, Error> {
        if w.version != 1 {
            return Err(Error::UnsupportedVersion {
                component: "IpaProofData",
                version: w.version,
            });
        }
        if w.l.len() != w.r.len() {
            return Err(Error::InvalidProofShape {
                reason: "L/R round count",
                expected: w.l.len(),
                actual: w.r.len(),
            });
        }
        let l_vec =
            w.l.iter()
                .map(B::Group::from_bytes)
                .collect::<Result<Vec<_>, _>>()?;
        let r_vec =
            w.r.iter()
                .map(B::Group::from_bytes)
                .collect::<Result<Vec<_>, _>>()?;
        let a_final = B::Scalar::from_bytes(&w.a_final)?;
        let b_final = B::Scalar::from_bytes(&w.b_final)?;
        Ok(crate::ipa::IpaProof {
            l_vec,
            r_vec,
            a_final,
            b_final,
        })
    }

    /// Encode the public portion of a polynomial opening.
    pub fn poly_open_public<B: IpaBackend>(
        n: usize,
        z: B::Scalar,
        t: B::Scalar,
        p_g: B::Group,
    ) -> PolyOpenPublic {
        PolyOpenPublic {
            version: 1,
            curve_id: B::CURVE_ID.as_u16(),
            n: n as u32,
            z: z.to_bytes(),
            t: t.to_bytes(),
            p_g: p_g.to_bytes(),
        }
    }

    /// Decode and dispatch a polynomial opening envelope according to its backend.
    pub fn decode_envelope(env: &OpenVerifyEnvelope) -> Result<DecodedEnvelope, Error> {
        decode_envelope_with_limits(env, OpenVerifyLimits::default())
    }

    /// Decode and dispatch a polynomial opening envelope with explicit resource limits.
    pub fn decode_envelope_with_limits(
        env: &OpenVerifyEnvelope,
        limits: OpenVerifyLimits,
    ) -> Result<DecodedEnvelope, Error> {
        validate_envelope_limits(env, limits)?;
        if env.params.n != env.public.n {
            return Err(Error::DimensionMismatch {
                expected: env.params.n as usize,
                actual: env.public.n as usize,
            });
        }
        if env.params.curve_id != env.public.curve_id {
            return Err(Error::CurveMismatch {
                expected: ZkCurveId::from_u16(env.params.curve_id),
                actual: ZkCurveId::from_u16(env.public.curve_id),
            });
        }
        if env.public.version != 1 {
            return Err(Error::UnsupportedVersion {
                component: "PolyOpenPublic",
                version: env.public.version,
            });
        }
        validate_proof_rounds(env.params.n as usize, env.proof.l.len(), env.proof.r.len())?;
        decode_envelope_unchecked(env)
    }

    fn validate_envelope_limits(
        env: &OpenVerifyEnvelope,
        limits: OpenVerifyLimits,
    ) -> Result<(), Error> {
        let actual = env.transcript_label.len();
        if actual > limits.max_transcript_label_len {
            return Err(Error::EnvelopeLimitExceeded {
                limit: "transcript_label_len",
                max: limits.max_transcript_label_len,
                actual,
            });
        }
        let max_n = if limits.max_k >= usize::BITS {
            usize::MAX
        } else {
            1usize << limits.max_k
        };
        let actual = env.params.n as usize;
        if actual > max_n {
            return Err(Error::EnvelopeLimitExceeded {
                limit: "max_k",
                max: max_n,
                actual,
            });
        }
        for (limit, actual) in [
            ("params_g_len", env.params.g.len()),
            ("params_h_len", env.params.h.len()),
        ] {
            if actual > max_n {
                return Err(Error::EnvelopeLimitExceeded {
                    limit,
                    max: max_n,
                    actual,
                });
            }
        }
        let max_rounds = if limits.max_k >= usize::BITS {
            usize::MAX
        } else {
            limits.max_k as usize
        };
        for (limit, actual) in [
            ("proof_l_rounds", env.proof.l.len()),
            ("proof_r_rounds", env.proof.r.len()),
        ] {
            if actual > max_rounds {
                return Err(Error::EnvelopeLimitExceeded {
                    limit,
                    max: max_rounds,
                    actual,
                });
            }
        }
        Ok(())
    }

    fn validate_proof_rounds(n: usize, l_rounds: usize, r_rounds: usize) -> Result<(), Error> {
        if l_rounds != r_rounds {
            return Err(Error::InvalidProofShape {
                reason: "L/R round count",
                expected: l_rounds,
                actual: r_rounds,
            });
        }
        if n == 0 || (n & (n - 1)) != 0 {
            return Err(Error::InvalidN(n));
        }
        let expected = n.trailing_zeros() as usize;
        if l_rounds != expected {
            return Err(Error::InvalidProofShape {
                reason: "round count",
                expected,
                actual: l_rounds,
            });
        }
        Ok(())
    }

    fn decode_envelope_unchecked(env: &OpenVerifyEnvelope) -> Result<DecodedEnvelope, Error> {
        if env.params.version != 1 {
            return Err(Error::UnsupportedVersion {
                component: "IpaParams",
                version: env.params.version,
            });
        }
        if env.proof.version != 1 {
            return Err(Error::UnsupportedVersion {
                component: "IpaProofData",
                version: env.proof.version,
            });
        }
        match ZkCurveId::from_u16(env.params.curve_id) {
            ZkCurveId::Pallas => {
                let params = params_from_wire::<PallasBackend>(&env.params)?;
                let proof = proof_from_wire_backend::<PallasBackend>(&env.proof)?;
                let z = <PallasBackend as IpaBackend>::Scalar::from_bytes(&env.public.z)?;
                let t = <PallasBackend as IpaBackend>::Scalar::from_bytes(&env.public.t)?;
                let p_g = <PallasBackend as IpaBackend>::Group::from_bytes(&env.public.p_g)?;
                Ok(DecodedEnvelope::Pallas {
                    params,
                    proof: Box::new(proof),
                    z,
                    t,
                    p_g,
                })
            }
            ZkCurveId::Goldilocks => {
                #[cfg(feature = "goldilocks_backend")]
                {
                    let params =
                        params_from_wire::<backend::goldilocks::GoldilocksBackend>(&env.params)?;
                    let proof = proof_from_wire_backend::<backend::goldilocks::GoldilocksBackend>(
                        &env.proof,
                    )?;
                    let z =
                        <backend::goldilocks::GoldilocksBackend as IpaBackend>::Scalar::from_bytes(
                            &env.public.z,
                        )?;
                    let t =
                        <backend::goldilocks::GoldilocksBackend as IpaBackend>::Scalar::from_bytes(
                            &env.public.t,
                        )?;
                    let p_g =
                        <backend::goldilocks::GoldilocksBackend as IpaBackend>::Group::from_bytes(
                            &env.public.p_g,
                        )?;
                    Ok(DecodedEnvelope::Goldilocks {
                        params,
                        proof: Box::new(proof),
                        z,
                        t,
                        p_g,
                    })
                }
                #[cfg(not(feature = "goldilocks_backend"))]
                {
                    Err(Error::UnsupportedBackend {
                        backend: ZkCurveId::Goldilocks,
                    })
                }
            }
            ZkCurveId::Bn254 => {
                let params = params_from_wire::<backend::bn254::Bn254Backend>(&env.params)?;
                let proof = proof_from_wire_backend::<backend::bn254::Bn254Backend>(&env.proof)?;
                let z = <backend::bn254::Bn254Backend as IpaBackend>::Scalar::from_bytes(
                    &env.public.z,
                )?;
                let t = <backend::bn254::Bn254Backend as IpaBackend>::Scalar::from_bytes(
                    &env.public.t,
                )?;
                let p_g = <backend::bn254::Bn254Backend as IpaBackend>::Group::from_bytes(
                    &env.public.p_g,
                )?;
                Ok(DecodedEnvelope::Bn254 {
                    params,
                    proof: Box::new(proof),
                    z,
                    t,
                    p_g,
                })
            }
            backend => Err(Error::UnsupportedBackend { backend }),
        }
    }

    /// Convenience wrapper for decoding group bytes under the Pallas backend.
    pub fn group_from_bytes(bytes: &[u8; 32]) -> Result<GroupElem, Error> {
        <PallasBackend as IpaBackend>::Group::from_bytes(bytes)
    }

    /// Derive a Pallas verifier witness directly from a transparent opening envelope.
    ///
    /// The witness is reconstructed from the envelope's parameters, public
    /// opening statement, transcript label/metadata, and proof body. It is
    /// returned only for Pallas envelopes whose final verifier equality holds.
    ///
    /// # Errors
    ///
    /// Returns an error when the envelope is malformed, is not a Pallas opening,
    /// or does not verify under the transparent IPA verifier.
    pub fn derive_pallas_ipa_verifier_witness_from_envelope(
        env: &OpenVerifyEnvelope,
    ) -> Result<
        (
            Arc<crate::params::Params<PallasBackend>>,
            crate::ipa::IpaVerifierWitness<PallasBackend>,
        ),
        Error,
    > {
        derive_pallas_ipa_verifier_witness_from_envelope_with_limits(
            env,
            OpenVerifyLimits::default(),
        )
    }

    /// Derive a Pallas verifier witness with explicit envelope resource limits.
    ///
    /// This is the bounded form of
    /// [`derive_pallas_ipa_verifier_witness_from_envelope`]. It applies the
    /// same decoding and final verifier-equality checks, but rejects envelopes
    /// exceeding the supplied limits before backend-specific parameter/proof
    /// reconstruction.
    ///
    /// # Errors
    ///
    /// Returns an error when the envelope exceeds the supplied limits, is
    /// malformed, is not a Pallas opening, or does not verify under the
    /// transparent IPA verifier.
    pub fn derive_pallas_ipa_verifier_witness_from_envelope_with_limits(
        env: &OpenVerifyEnvelope,
        limits: OpenVerifyLimits,
    ) -> Result<
        (
            Arc<crate::params::Params<PallasBackend>>,
            crate::ipa::IpaVerifierWitness<PallasBackend>,
        ),
        Error,
    > {
        let decoded = decode_envelope_with_limits(env, limits)?;
        let DecodedEnvelope::Pallas {
            params,
            proof,
            z,
            t,
            p_g,
        } = decoded
        else {
            return Err(Error::UnsupportedBackend {
                backend: ZkCurveId::from_u16(env.params.curve_id),
            });
        };
        let mut transcript = Transcript::new(&env.transcript_label);
        let witness =
            crate::backend::pallas::Polynomial::derive_open_verifier_witness_with_metadata(
                params.as_ref(),
                &mut transcript,
                z,
                p_g,
                t,
                proof.as_ref(),
                env.transcript_metadata(),
            )?;
        Ok((params, witness))
    }

    /// Envelope decoded into backend-specific components.
    #[derive(Debug)]
    pub enum DecodedEnvelope {
        /// Pallas backend contents.
        Pallas {
            /// Parameters (generator set).
            params: Arc<crate::params::Params<PallasBackend>>,
            /// IPA proof body.
            proof: Box<crate::ipa::IpaProof<PallasBackend>>,
            /// Evaluation point.
            z: backend::pallas::Scalar,
            /// Claimed evaluation.
            t: backend::pallas::Scalar,
            /// Commitment to coefficients.
            p_g: backend::pallas::Group,
        },
        /// Goldilocks backend contents.
        #[cfg(feature = "goldilocks_backend")]
        Goldilocks {
            /// Parameters (generator set).
            params: Arc<crate::params::Params<backend::goldilocks::GoldilocksBackend>>,
            /// IPA proof body.
            proof: Box<crate::ipa::IpaProof<backend::goldilocks::GoldilocksBackend>>,
            /// Evaluation point.
            z: backend::goldilocks::Scalar,
            /// Claimed evaluation.
            t: backend::goldilocks::Scalar,
            /// Commitment to coefficients.
            p_g: backend::goldilocks::Group,
        },
        #[cfg(not(feature = "goldilocks_backend"))]
        /// Goldilocks backend placeholder when the backend is not compiled in.
        Goldilocks,
        /// BN254 backend contents.
        Bn254 {
            /// Parameters (generator set).
            params: Arc<crate::params::Params<backend::bn254::Bn254Backend>>,
            /// IPA proof body.
            proof: Box<crate::ipa::IpaProof<backend::bn254::Bn254Backend>>,
            /// Evaluation point.
            z: backend::bn254::Scalar,
            /// Claimed evaluation.
            t: backend::bn254::Scalar,
            /// Commitment to coefficients.
            p_g: backend::bn254::GroupElem,
        },
    }
}

/// Batch verification helpers for OpenVerify envelopes.
#[cfg(feature = "full")]
pub mod batch {
    use core::num::NonZeroUsize;

    use norito_helpers::DecodedEnvelope;
    #[cfg(feature = "parallel")]
    use rayon::prelude::*;
    #[cfg(feature = "parallel")]
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, OnceLock},
    };

    use super::*;

    #[cfg(feature = "parallel")]
    static LIMITED_POOL_CACHE: OnceLock<Mutex<HashMap<usize, Arc<rayon::ThreadPool>>>> =
        OnceLock::new();
    #[cfg(feature = "parallel")]
    const LIMITED_POOL_CACHE_MAX_ENTRIES: usize = 16;

    #[cfg(feature = "parallel")]
    fn limited_pool(limit: NonZeroUsize) -> Option<Arc<rayon::ThreadPool>> {
        let key = limit.get();
        let cache = LIMITED_POOL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let guard = cache.lock().ok()?;
            if let Some(pool) = guard.get(&key) {
                return Some(pool.clone());
            }
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(key)
            .build()
            .ok()?;
        let pool = Arc::new(pool);
        if let Ok(mut guard) = cache.lock() {
            if !guard.contains_key(&key)
                && guard.len() >= LIMITED_POOL_CACHE_MAX_ENTRIES
                && let Some(evict_key) = guard.keys().copied().max()
            {
                guard.remove(&evict_key);
            }
            guard.entry(key).or_insert_with(|| pool.clone());
        }
        Some(pool)
    }

    /// Execution strategy controls how batch verification work is scheduled.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Parallelism {
        /// Run verification sequentially on the current thread.
        Sequential,
        /// Use the ambient rayon thread-pool (when the `parallel` feature is enabled).
        Auto,
        /// Use at most the provided number of rayon worker threads (>= 1).
        Limited(NonZeroUsize),
    }

    /// Options controlling the batch verifier behaviour.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct BatchOptions {
        /// Parallelism strategy for the batch verifier.
        pub parallelism: Parallelism,
    }

    impl Default for BatchOptions {
        fn default() -> Self {
            #[cfg(feature = "parallel")]
            {
                Self {
                    parallelism: Parallelism::Auto,
                }
            }
            #[cfg(not(feature = "parallel"))]
            {
                Self {
                    parallelism: Parallelism::Sequential,
                }
            }
        }
    }

    impl BatchOptions {
        /// Run batch verification sequentially.
        pub const fn sequential() -> Self {
            Self {
                parallelism: Parallelism::Sequential,
            }
        }

        /// Run batch verification using the ambient rayon pool when available.
        pub const fn auto() -> Self {
            Self {
                parallelism: Parallelism::Auto,
            }
        }

        /// Limit the number of rayon threads used during verification.
        pub const fn limited(max_threads: NonZeroUsize) -> Self {
            Self {
                parallelism: Parallelism::Limited(max_threads),
            }
        }
    }

    fn verify_single_with_limits(
        env: &OpenVerifyEnvelope,
        limits: OpenVerifyLimits,
    ) -> Result<bool, Error> {
        let decoded = norito_helpers::decode_envelope_with_limits(env, limits)?;
        let mut transcript = Transcript::new(&env.transcript_label);
        let metadata = env.transcript_metadata();
        let result = match decoded {
            DecodedEnvelope::Pallas {
                params,
                proof,
                z,
                t,
                p_g,
            } => backend::pallas::Polynomial::verify_open_with_metadata(
                params.as_ref(),
                &mut transcript,
                z,
                p_g,
                t,
                proof.as_ref(),
                metadata,
            ),
            DecodedEnvelope::Bn254 {
                params,
                proof,
                z,
                t,
                p_g,
            } => backend::bn254::Polynomial::verify_open_with_metadata(
                params.as_ref(),
                &mut transcript,
                z,
                p_g,
                t,
                proof.as_ref(),
                metadata,
            ),
            #[cfg(feature = "goldilocks_backend")]
            DecodedEnvelope::Goldilocks {
                params,
                proof,
                z,
                t,
                p_g,
            } => backend::goldilocks::Polynomial::verify_open_with_metadata(
                params.as_ref(),
                &mut transcript,
                z,
                p_g,
                t,
                proof.as_ref(),
                metadata,
            ),
            #[cfg(not(feature = "goldilocks_backend"))]
            DecodedEnvelope::Goldilocks => {
                return Err(Error::UnsupportedBackend {
                    backend: ZkCurveId::Goldilocks,
                });
            }
        };
        match result {
            Ok(()) => Ok(true),
            Err(e) => {
                if matches!(e, Error::VerificationFailed) {
                    Ok(false)
                } else {
                    Err(e)
                }
            }
        }
    }

    fn verify_sequential_with_limits(
        envelopes: &[OpenVerifyEnvelope],
        limits: OpenVerifyLimits,
    ) -> Vec<Result<bool, Error>> {
        envelopes
            .iter()
            .map(|env| verify_single_with_limits(env, limits))
            .collect()
    }

    /// Verify multiple `OpenVerifyEnvelope`s and return per-envelope results.
    pub fn verify_open_batch(envelopes: &[OpenVerifyEnvelope]) -> Vec<Result<bool, Error>> {
        verify_open_batch_with_options(envelopes, &BatchOptions::default())
    }

    /// Verify multiple `OpenVerifyEnvelope`s using the supplied batch options.
    pub fn verify_open_batch_with_options(
        envelopes: &[OpenVerifyEnvelope],
        options: &BatchOptions,
    ) -> Vec<Result<bool, Error>> {
        verify_open_batch_with_limits(envelopes, options, OpenVerifyLimits::default())
    }

    /// Verify multiple `OpenVerifyEnvelope`s with explicit resource limits.
    pub fn verify_open_batch_with_limits(
        envelopes: &[OpenVerifyEnvelope],
        options: &BatchOptions,
        limits: OpenVerifyLimits,
    ) -> Vec<Result<bool, Error>> {
        if envelopes.is_empty() {
            return Vec::new();
        }
        match options.parallelism {
            Parallelism::Sequential => verify_sequential_with_limits(envelopes, limits),
            Parallelism::Auto => {
                #[cfg(feature = "parallel")]
                {
                    envelopes
                        .par_iter()
                        .map(|env| verify_single_with_limits(env, limits))
                        .collect()
                }
                #[cfg(not(feature = "parallel"))]
                {
                    verify_sequential_with_limits(envelopes, limits)
                }
            }
            Parallelism::Limited(limit) => {
                #[cfg(feature = "parallel")]
                {
                    if limit.get() <= 1 {
                        return verify_sequential_with_limits(envelopes, limits);
                    }
                    limited_pool(limit).map_or_else(
                        || verify_sequential_with_limits(envelopes, limits),
                        |pool| {
                            pool.install(|| {
                                envelopes
                                    .par_iter()
                                    .map(|env| verify_single_with_limits(env, limits))
                                    .collect()
                            })
                        },
                    )
                }
                #[cfg(not(feature = "parallel"))]
                {
                    let _ = limit;
                    verify_sequential_with_limits(envelopes, limits)
                }
            }
        }
    }

    #[cfg(all(test, feature = "parallel"))]
    mod tests {
        use super::*;

        #[test]
        fn limited_pool_cache_is_bounded() {
            let cache = LIMITED_POOL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            cache.lock().expect("cache lock").clear();
            for threads in 1..=(LIMITED_POOL_CACHE_MAX_ENTRIES + 8) {
                let limit = NonZeroUsize::new(threads).expect("non-zero thread count");
                let _ = limited_pool(limit);
            }
            let len = cache.lock().expect("cache lock").len();
            assert!(
                len <= LIMITED_POOL_CACHE_MAX_ENTRIES,
                "cache size {len} should be <= {}",
                LIMITED_POOL_CACHE_MAX_ENTRIES
            );
        }
    }
}
