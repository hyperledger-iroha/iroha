//! Public proofs of affine encryption and Galois key equations.
//!
//! Registration commits to the same ternary secret blocks used in each
//! opening. All 21 switching errors and the public-key error are committed
//! before deriving any projection. The unused relinearization frame is
//! authenticated but has no role in this affine schedule.
//! TODO(R.11): establish honest sampling and qualify the randomized checks
//! before using this registration for admission.

use iroha_crypto::{
    RamLfeBgvAffinePlanV1, RamLfeBgvAffineProverV1, RamLfeClassV1, RamLfeEncryptionKeyCommitmentV1,
    RamLfeEvaluationKeyCommitmentV1, RamLfeOpeningKeyCommitmentV1, RamLfePolicyV1,
    RamLfeProfileIdV1,
};
use iroha_fhe::{
    bgv::{BgvProfile, EvaluationKeys, PublicKey},
    modular::{add_mod_u64, mul_mod_u64, sub_mod_u64},
};
use rayon::prelude::*;
use sha3::{Digest as _, Sha3_384};
use zeroize::Zeroizing;

use super::{
    Error, backend,
    batch::{Challenges, ROUNDS, WINDOW, run_window, transpose},
    transition::{self, Block, Equation, Images, Private, random_bytes},
};
use relation::Weights;

mod relation;
#[cfg(test)]
pub(super) mod tests;

const DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_key_generation";
pub(super) const SECRET_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.key.secret";
const N: usize = 32_768;
const MAIN: usize = 6;
const LIMBS: usize = MAIN + 2;
const DIGITS: usize = 3;
const ERRORS: usize = 1 + 7 * DIGITS;
const WIDTH: usize = 32;
const ROWS: usize = LIMBS * ROUNDS;
pub(super) const BLOCKS: usize = N / WIDTH;
const CHUNKS: usize = BLOCKS / 4;
pub(super) const WITNESS_BITS: usize = Block::<Weights>::WITNESS_BITS;
pub(super) const EMITTED: usize = Block::<Weights>::EMITTED;
pub(super) const PROOF_BYTES: usize = 10_938 + 22 * (WITNESS_BITS / 8);

/// Public key frames received independently of the registration proof.
#[derive(Clone, Copy)]
pub struct KeyMaterial<'a> {
    /// Exact policy to authenticate, including the logical function.
    pub policy: &'a RamLfePolicyV1,
    /// Affine review ring.
    pub profile: &'a BgvProfile,
    /// Public encryption and opening material.
    pub public: &'a PublicKey,
    /// Evaluation frame containing the seven broadcast keys.
    pub evaluation: &'a EvaluationKeys,
}

/// One registration stream, beginning with the complete commitment vector.
pub enum KeyPart {
    /// Hiding images of the secret and error blocks in coefficient order.
    Commitments {
        /// One image for each 128 consecutive ternary coefficients.
        secret: Vec<[u8; 48]>,
        /// One image for each 32 consecutive positions of all 22 errors.
        errors: Vec<[u8; 48]>,
    },
    /// An ordered link in the 48 projected equations.
    Block {
        /// Hiding image of the outgoing partial sums.
        next: [u8; 48],
        /// Extended VOLE proof for this transition.
        proof: Vec<u8>,
    },
}

/// Reusable verifier result. Only a complete registration creates this value.
/// Check policy authority, expiry and revocation separately at each use.
pub struct VerifiedKeys {
    policy: [u8; 48],
    secret: Vec<[u8; 48]>,
}

impl VerifiedKeys {
    pub(super) fn images(&self, policy: &RamLfePolicyV1) -> Result<&[[u8; 48]], Error> {
        if policy.commitment()?.as_hash() != &self.policy {
            return Err(Error::Policy);
        }
        Ok(&self.secret)
    }
}

/// Private openings of the registered secret commitments, retained by the
/// key owner. No secret coefficient or error is copied into this owner.
pub struct KeyBlinds {
    policy: [u8; 48],
    salts: Vec<Zeroizing<[u8; 32]>>,
}

impl KeyBlinds {
    pub(super) fn open(
        &self,
        policy: &RamLfePolicyV1,
        secret: &[i64],
    ) -> Result<Vec<Secret>, Error> {
        if policy.commitment()?.as_hash() != &self.policy
            || secret.len() != N
            || self.salts.len() != CHUNKS
        {
            return Err(Error::Policy);
        }
        let mut result = Vec::with_capacity(CHUNKS);
        let mut invalid = 0u8;
        for (salt, chunk) in self.salts.iter().zip(secret.chunks_exact(128)) {
            let mut bytes = Zeroizing::new([0; 64]);
            bytes[..32].copy_from_slice(&salt[..]);
            for (i, &v) in chunk.iter().enumerate() {
                invalid |= u8::from(v.unsigned_abs() > 1);
                let code = u8::from(v == 1) | u8::from(v == -1) << 1;
                bytes[32 + i / 4] |= code << (2 * (i % 4));
            }
            result.push(bytes);
        }
        if invalid != 0 {
            return Err(Error::Opening);
        }
        Ok(result)
    }
}

pub(super) type Secret = Zeroizing<[u8; 64]>;

pub(super) fn image(bytes: &Secret) -> [u8; 48] {
    Sha3_384::new()
        .chain_update(SECRET_DOMAIN)
        .chain_update(&bytes[..])
        .finalize()
        .into()
}

struct Public {
    policy: [u8; 48],
    elements: [u32; 7],
    encryption: Vec<u64>,
    switching: Vec<Vec<u64>>,
}

// Each row projects b + a*s - 257*e, subtracting the switched plaintext
// P*s(X^k) only for a main prime in that digit. Projecting the signed
// permutation backwards places its coefficient on the original secret wire.
impl Public {
    fn row(
        &self,
        profile: &BgvProfile,
        challenges: &Challenges,
        limb: usize,
        round: usize,
    ) -> Result<Vec<Weights>, Error> {
        let params = profile.parameters();
        let (prime, root) = if limb < MAIN {
            (params.main_primes[limb], params.main_roots[limb])
        } else {
            (
                params.special_primes[limb - MAIN],
                params.special_roots[limb - MAIN],
            )
        };
        let gadget = params
            .special_primes
            .iter()
            .fold(1, |a, &p| mul_mod_u64(a, p % prime, prime));
        let mut blocks: Vec<_> = (0..BLOCKS)
            .map(|_| Weights {
                prime,
                constant: 0,
                secret: [0; WIDTH],
                error: [[0; WIDTH]; ERRORS],
            })
            .collect();
        let mut constant = 0;
        for role in 0..ERRORS {
            let (source, limbs, power) = if role == 0 {
                if limb >= MAIN {
                    continue;
                }
                (&self.encryption[..], MAIN, None)
            } else {
                let key = (role - 1) / DIGITS;
                let digit = (role - 1) % DIGITS;
                let start = 2 * N * LIMBS * digit;
                let power = (limb < MAIN && limb / params.digit_primes == digit)
                    .then_some(self.elements[key] as usize);
                (
                    &self.switching[key][start..start + 2 * N * LIMBS],
                    LIMBS,
                    power,
                )
            };
            let b = &source[limb * N..(limb + 1) * N];
            let a = &source[(limbs + limb) * N..(limbs + limb + 1) * N];
            let row = challenges.weights(prime, round, role as u8, N)?;
            let mask = transpose(a, &row, root, prime)?;
            for (i, block) in blocks.iter_mut().enumerate() {
                for j in 0..WIDTH {
                    let t = WIDTH * i + j;
                    constant = add_mod_u64(constant, mul_mod_u64(b[t], row[t], prime), prime);
                    block.error[role][j] = mul_mod_u64(prime - 257, row[t], prime);
                    let mut value = mask[t];
                    if let Some(k) = power {
                        let exponent = t * k % (2 * N);
                        let term = mul_mod_u64(gadget, row[exponent % N], prime);
                        value = if exponent < N {
                            sub_mod_u64(value, term, prime)
                        } else {
                            add_mod_u64(value, term, prime)
                        };
                    }
                    block.secret[j] = add_mod_u64(block.secret[j], value, prime);
                }
            }
        }
        blocks[0].constant = constant;
        Ok(blocks)
    }

    fn bind(
        &self,
        profile: &BgvProfile,
        secret: Vec<[u8; 48]>,
        errors: Vec<[u8; 48]>,
    ) -> Result<Binding, Error> {
        if secret.len() != CHUNKS || errors.len() != BLOCKS {
            return Err(Error::Rejected);
        }
        let challenges = Challenges::new(
            DOMAIN,
            &self.policy,
            &[secret.as_slice(), errors.as_slice()].concat(),
        );
        let mut weights: Vec<Vec<Weights>> =
            (0..BLOCKS).map(|_| Vec::with_capacity(ROWS)).collect();
        for start in (0..ROWS).step_by(WINDOW) {
            let rows = (start..start + WINDOW)
                .into_par_iter()
                .map(|i| self.row(profile, &challenges, i / ROUNDS, i % ROUNDS))
                .collect::<Result<Vec<_>, _>>()?;
            for row in rows {
                for (block, weight) in weights.iter_mut().zip(row) {
                    block.push(weight);
                }
            }
        }
        Ok(Binding {
            digest: challenges.digest(),
            secret,
            errors,
            weights,
            bound: profile.error_bound() as u16,
        })
    }
}

struct Binding {
    digest: [u8; 48],
    secret: Vec<[u8; 48]>,
    errors: Vec<[u8; 48]>,
    weights: Vec<Vec<Weights>>,
    bound: u16,
}

impl Binding {
    fn block(&self, index: usize) -> Block<'_, Weights> {
        Block {
            index,
            weights: &self.weights[index],
            bounds: self.bound,
        }
    }

    fn verify(
        &self,
        index: usize,
        prior: [u8; 48],
        next: [u8; 48],
        proof: &[u8],
    ) -> Result<(), Error> {
        let zero = transition::endpoint::<Weights>();
        if (index == 0 && prior != zero)
            || (index + 1 == BLOCKS && next != zero)
            || proof.len() != PROOF_BYTES
        {
            return Err(Error::Rejected);
        }
        let images = Images {
            block: self.errors[index],
            message: self.secret[index / 4],
            previous: prior,
            next,
        };
        backend::verify_key(
            &self.block(index),
            &images.statement(self.digest, index),
            &images,
            proof,
        )
        .map_err(|_| Error::Rejected)
    }
}

struct Records {
    secret: Vec<Secret>,
    errors: Vec<Zeroizing<[u8; Weights::BLOCK_BYTES]>>,
}

impl Records {
    fn trace(
        &self,
        binding: &Binding,
        index: usize,
        previous: &[u8],
    ) -> Result<transition::Trace, Error> {
        let salt = if index + 1 == BLOCKS {
            Zeroizing::new([0; 32])
        } else {
            random_bytes()?
        };
        let secret = &self.secret[index / 4];
        let trace = binding.block(index).trace(&Private {
            block: &self.errors[index][..],
            blinding: secret[..32].try_into().map_err(|_| Error::Layout)?,
            message: &secret[32..],
            previous,
            next_salt: &salt,
        })?;
        if trace.images.block != binding.errors[index]
            || trace.images.message != binding.secret[index / 4]
            || (index + 1 == BLOCKS && trace.images.next != transition::endpoint::<Weights>())
        {
            return Err(Error::Opening);
        }
        Ok(trace)
    }
}

impl KeyMaterial<'_> {
    fn public(&self) -> Result<Public, Error> {
        let plan = RamLfeBgvAffinePlanV1::for_proof(self.profile).map_err(|_| Error::Policy)?;
        let p = self.policy;
        let public = self
            .public
            .to_bytes(self.profile)
            .map_err(|_| Error::Policy)?;
        let elements = *plan.galois_elements();
        if self.profile.degree() != N
            || self.profile.error_bound() > 31
            || self.profile.digit_count() != DIGITS
            || p.function.class != RamLfeClassV1::Affine
            || p.relation != super::relation_id()?
            || p.profile
                != RamLfeProfileIdV1::from_descriptor(&self.profile.parameters().canonical_bytes())?
            || p.encryption_key != RamLfeEncryptionKeyCommitmentV1::commit(&public)?
            || p.opening_key != RamLfeOpeningKeyCommitmentV1::commit(&public)?
            || self.evaluation.galois_elements().len() != elements.len()
            || p.evaluation_key
                != RamLfeEvaluationKeyCommitmentV1::commit(
                    &self
                        .evaluation
                        .to_bytes(self.profile)
                        .map_err(|_| Error::Policy)?,
                )?
        {
            return Err(Error::Policy);
        }
        let switching = elements
            .iter()
            .map(|&element| {
                self.evaluation
                    .galois(element)
                    .ok_or(Error::Policy)?
                    .canonical_words(self.profile)
                    .map_err(|_| Error::Policy)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let encryption = self
            .public
            .canonical_words(self.profile)
            .map_err(|_| Error::Policy)?;
        if encryption.len() != 2 * MAIN * N
            || switching.iter().any(|v| v.len() != 2 * DIGITS * LIMBS * N)
        {
            return Err(Error::Layout);
        }
        Ok(Public {
            policy: *p.commitment()?.as_hash(),
            elements,
            encryption,
            switching,
        })
    }

    fn records(
        &self,
        prover: &RamLfeBgvAffineProverV1,
        public: &Public,
        blinds: &KeyBlinds,
    ) -> Result<Records, Error> {
        if prover.opening_key().encryption_key() != self.policy.encryption_key {
            return Err(Error::Policy);
        }
        prover
            .with_key_generation_witness(self.profile, self.evaluation, |secret, error, switch| {
                let secret = blinds.open(self.policy, secret)?;
                let mut sources = vec![error];
                for element in public.elements {
                    for digit in 0..DIGITS {
                        sources.push(switch.digit(element, digit).ok_or(Error::Opening)?);
                    }
                }
                if sources.iter().any(|s| s.len() != N) {
                    return Err(Error::Layout);
                }
                let mut errors = Vec::with_capacity(BLOCKS);
                let mut invalid = 0u8;
                for index in 0..BLOCKS {
                    let mut bytes = Zeroizing::new([0; Weights::BLOCK_BYTES]);
                    bytes[..32].copy_from_slice(&random_bytes()?[..]);
                    for (slot, source) in bytes[32..].chunks_exact_mut(WIDTH).zip(&sources) {
                        for (j, out) in slot.iter_mut().enumerate() {
                            let value = source[index * WIDTH + j];
                            invalid |= u8::from(value.unsigned_abs() > self.profile.error_bound());
                            *out = value as u8 & 63;
                        }
                    }
                    errors.push(bytes);
                }
                if invalid != 0 {
                    return Err(Error::Opening);
                }
                Ok(Records { secret, errors })
            })
            .map_err(|_| Error::Opening)?
    }

    /// Prove the registered public and switching keys under one secret.
    /// Retain the returned blindings for subsequent decryption proofs.
    ///
    /// # Errors
    /// Discard the stream if construction or delivery fails.
    pub fn prove(
        &self,
        prover: &RamLfeBgvAffineProverV1,
        mut emit: impl FnMut(KeyPart) -> Result<(), Error>,
    ) -> Result<KeyBlinds, Error> {
        let public = self.public()?;
        let blinds = KeyBlinds {
            policy: public.policy,
            salts: (0..CHUNKS)
                .map(|_| random_bytes())
                .collect::<Result<_, _>>()?,
        };
        let records = self.records(prover, &public, &blinds)?;
        let secret = records.secret.iter().map(image).collect::<Vec<_>>();
        let errors = records
            .errors
            .iter()
            .enumerate()
            .map(|(i, bytes)| transition::commitment::<Weights>(i, &bytes[..]))
            .collect::<Vec<_>>();
        emit(KeyPart::Commitments {
            secret: secret.clone(),
            errors: errors.clone(),
        })?;
        let binding = public.bind(self.profile, secret, errors)?;
        let mut previous = Zeroizing::new(vec![0; Weights::CARRY]);
        for start in (0..BLOCKS).step_by(WINDOW) {
            let parts = run_window(
                WINDOW.min(BLOCKS - start),
                |i| {
                    let trace = records.trace(&binding, start + i, &previous)?;
                    previous.copy_from_slice(&trace.carry);
                    Ok(trace)
                },
                |i, trace| {
                    let index = start + i;
                    let proof = backend::prove_key(
                        &binding.block(index),
                        &trace.images.statement(binding.digest, index),
                        &trace.images,
                        &trace.bytes,
                    )
                    .map_err(|_| Error::Construction)?;
                    Ok(KeyPart::Block {
                        next: trace.images.next,
                        proof,
                    })
                },
            )?;
            for part in parts {
                emit(part)?;
            }
        }
        Ok(blinds)
    }

    /// Verify the exact registration once, before checking any claims.
    ///
    /// # Errors
    /// Rejects mismatched authority, absent, extra or out-of-order parts,
    /// invalid proofs and a nonzero final residue vector.
    pub fn verify(&self, parts: impl IntoIterator<Item = KeyPart>) -> Result<VerifiedKeys, Error> {
        let mut parts = parts.into_iter();
        let KeyPart::Commitments { secret, errors } = parts.next().ok_or(Error::Incomplete)? else {
            return Err(Error::Rejected);
        };
        let public = self.public()?;
        let binding = public.bind(self.profile, secret, errors)?;
        let mut previous = transition::endpoint::<Weights>();
        for start in (0..BLOCKS).step_by(WINDOW) {
            run_window(
                WINDOW.min(BLOCKS - start),
                |_| {
                    let KeyPart::Block { next, proof } = parts.next().ok_or(Error::Incomplete)?
                    else {
                        return Err(Error::Rejected);
                    };
                    if proof.len() != PROOF_BYTES {
                        return Err(Error::Rejected);
                    }
                    let prior = previous;
                    previous = next;
                    Ok((prior, next, proof))
                },
                |i, (prior, next, proof)| binding.verify(start + i, prior, next, &proof),
            )?;
        }
        if parts.next().is_some() {
            return Err(Error::Rejected);
        }
        Ok(VerifiedKeys {
            policy: public.policy,
            secret: binding.secret,
        })
    }
}
