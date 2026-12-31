//! Client proof of a canonical byte string encrypted under the policy key.
//!
//! The relation establishes that bounded coins exist for both components of
//! the submitted ciphertext. Their distribution and the origin of the public
//! key are separate questions. No secret key or evaluator material is needed.
//! TODO(R.11): qualify the backend and require key and randomness provenance.

use iroha_crypto::{
    RamLfeBgvAffineInputV1, RamLfeBgvAffinePlanV1, RamLfeClassV1, RamLfeEncryptionKeyCommitmentV1,
    RamLfeInputCiphertextCommitmentV1, RamLfeOpeningKeyCommitmentV1, RamLfePolicyV1,
    RamLfeProfileIdV1, RamLfeReferenceInputV1,
};
use iroha_data_model::ram_lfe::RamLfeRequestV1;
use iroha_fhe::{
    bgv::{BgvProfile, Ciphertext, PublicKey},
    modular::{add_mod_u64, mul_mod_u64, sub_mod_u64},
};
use sha3::{Digest as _, Sha3_384};
use zeroize::Zeroizing;

use super::{
    Error, backend,
    batch::{Challenges, ROUNDS, WINDOW, run_window, transpose},
    relation_id,
    transition::{self, Block, CARRY_BYTES, EQUATIONS, Equation, Images, Private, random_bytes},
};
use relation::Weights;
mod arithmetic;
mod packing;
mod relation;

const DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_input_batch";
const WIDTH: usize = 256;
const N: usize = 32768;
pub(super) const BLOCKS: usize = N / WIDTH;
pub(super) const WITNESS_BITS: usize = Block::<Weights>::WITNESS_BITS;
pub(super) const EMITTED: usize = Block::<Weights>::EMITTED;
pub(super) const PROOF_BYTES: usize = 5_100_396;

/// Ordered client stream for a single request.
pub enum InputPart {
    /// The blinded byte frame and the complete ordered list of coin commitments.
    Commitments {
        /// Image of the same private length and data in every block.
        message: [u8; 48],
        /// One blinded image per 256 mask and error coefficients.
        blocks: Vec<[u8; 48]>,
    },
    /// One projected encryption transition in ascending coefficient order.
    Block {
        /// Image of the next 36 residues with a private salt, or the zero endpoint.
        next: [u8; 48],
        /// Proof of this transition under the committed challenge.
        proof: Vec<u8>,
    },
}

/// Public inputs obtained independently of the client proof.
#[derive(Clone, Copy)]
pub struct InputMaterial<'a> {
    /// Registered affine policy.
    pub policy: &'a RamLfePolicyV1,
    /// Exact ring for the proof schedule.
    pub profile: &'a BgvProfile,
    /// Registered encryption and opening public key.
    pub public: &'a PublicKey,
}

/// Single-use client witness. Keep this on the encrypting device until the
/// authenticated request is available. Dropping it clears the private records.
pub struct InputProver {
    equations: Equations,
    frame: Zeroizing<[u8; 64]>,
    blinding: Zeroizing<[u8; 32]>,
    records: Vec<Zeroizing<[u8; Weights::BLOCK_BYTES]>>,
}

struct Equations {
    policy: [u8; 48],
    ciphertext: RamLfeInputCiphertextCommitmentV1,
    public: Vec<u64>,
    input: Vec<u64>,
    primes: Vec<u64>,
    roots: Vec<u64>,
    bound: u16,
}

impl InputMaterial<'_> {
    fn plan(&self) -> Result<RamLfeBgvAffinePlanV1, Error> {
        let profile = self.profile;
        let plan = RamLfeBgvAffinePlanV1::for_proof(profile).map_err(|_| Error::Policy)?;
        if self.policy.function.class != RamLfeClassV1::Affine
            || self.policy.relation != relation_id()?
            || self.policy.profile
                != RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())?
            || profile.degree() != N
            || profile.master_plaintext_modulus() != 257
            || profile.error_bound() > 31
        {
            return Err(Error::Policy);
        }
        let key = self.public.to_bytes(profile).map_err(|_| Error::Policy)?;
        if self.policy.encryption_key != RamLfeEncryptionKeyCommitmentV1::commit(&key)?
            || self.policy.opening_key != RamLfeOpeningKeyCommitmentV1::commit(&key)?
        {
            return Err(Error::Policy);
        }
        Ok(plan)
    }

    fn equations(&self, input: &Ciphertext) -> Result<Equations, Error> {
        let profile = self.profile;
        if input.shape()
            != profile
                .plan_fresh(profile.master_plaintext())
                .map_err(|_| Error::Layout)?
        {
            return Err(Error::Policy);
        }
        let primes = profile.parameters().main_primes.clone();
        let roots = profile.parameters().main_roots.clone();
        let public = self
            .public
            .canonical_words(profile)
            .map_err(|_| Error::Policy)?;
        let ciphertext = RamLfeInputCiphertextCommitmentV1::commit(
            &input.to_bytes(profile).map_err(|_| Error::Layout)?,
        )?;
        let input = input.canonical_words();
        if primes.len() != 6
            || roots.len() != primes.len()
            || public.len() != 2 * N * primes.len()
            || input.len() != public.len()
        {
            return Err(Error::Layout);
        }
        Ok(Equations {
            policy: *self.policy.commitment()?.as_hash(),
            ciphertext,
            public,
            input,
            primes,
            roots,
            bound: u16::try_from(profile.error_bound()).map_err(|_| Error::Layout)?,
        })
    }

    /// Encrypt once and retain a private witness for exactly that ciphertext.
    ///
    /// # Errors
    /// Rejects unsupported policy, key, profile, entropy or encryption failures.
    pub fn encrypt(
        &self,
        input: &RamLfeReferenceInputV1,
    ) -> Result<(RamLfeBgvAffineInputV1, InputProver), Error> {
        let plan = self.plan()?;
        let (encrypted, prover) = plan
            .encrypt_for_proof(
                self.policy,
                self.profile,
                self.public,
                input,
                |encrypted, mask, e0, e1| {
                    let equations = self.equations(encrypted.ciphertext())?;
                    if mask.len() != N || e0.len() != N || e1.len() != N {
                        return Err(Error::Layout);
                    }
                    let mut records = Vec::with_capacity(BLOCKS);
                    let mut invalid = 0u8;
                    for index in 0..BLOCKS {
                        let mut block = Zeroizing::new([0; Weights::BLOCK_BYTES]);
                        block[..32].copy_from_slice(&random_bytes()?[..]);
                        for (offset, record) in block[32..].chunks_exact_mut(2).enumerate() {
                            let i = index * WIDTH + offset;
                            let bound = u64::from(equations.bound);
                            invalid |= u8::from(mask[i].unsigned_abs() > 1)
                                | u8::from(e0[i].unsigned_abs() > bound)
                                | u8::from(e1[i].unsigned_abs() > bound);
                            record[0] = u8::from(mask[i] == 1)
                                | (u8::from(mask[i] == -1) << 1)
                                | ((e0[i] as u8) << 2);
                            record[1] = (e1[i] as u8) & 63;
                        }
                        records.push(block);
                    }
                    if invalid != 0 {
                        return Err(Error::Layout);
                    }
                    let mut frame = Zeroizing::new([0; 64]);
                    for (dst, &slot) in frame.iter_mut().zip(input.slots()) {
                        *dst = u8::try_from(slot).map_err(|_| Error::Layout)?;
                    }
                    Ok(InputProver {
                        equations,
                        frame,
                        blinding: random_bytes()?,
                        records,
                    })
                },
            )
            .map_err(|_| Error::Construction)?;
        Ok((encrypted, prover?))
    }

    /// Check both fresh ciphertext components against the original request.
    /// This establishes only the client subrelation.
    ///
    /// # Errors
    /// Rejects invalid or expired requests, wrong material, missing, malformed,
    /// reordered or extra parts and incorrect transition proofs.
    pub fn verify(
        &self,
        request: &RamLfeRequestV1,
        now_ms: u64,
        ciphertext: &Ciphertext,
        parts: impl IntoIterator<Item = InputPart>,
    ) -> Result<(), Error> {
        self.plan()?;
        let equations = self.equations(ciphertext)?;
        let statement = equations.statement(request, now_ms)?;
        let mut parts = parts.into_iter();
        let InputPart::Commitments { message, blocks } = parts.next().ok_or(Error::Incomplete)?
        else {
            return Err(Error::Rejected);
        };
        let binding = equations.bind(statement, message, blocks)?;
        let mut previous = transition::endpoint::<Weights>();
        for start in (0..BLOCKS).step_by(WINDOW) {
            run_window(
                WINDOW.min(BLOCKS - start),
                |i| {
                    let InputPart::Block { next, proof } = parts.next().ok_or(Error::Incomplete)?
                    else {
                        return Err(Error::Rejected);
                    };
                    if proof.len() != PROOF_BYTES
                        || (start + i + 1 == BLOCKS && next != transition::endpoint::<Weights>())
                    {
                        return Err(Error::Rejected);
                    }
                    let images = Images {
                        block: binding.blocks[start + i],
                        message,
                        previous,
                        next,
                    };
                    previous = next;
                    Ok((images, proof))
                },
                |i, (images, proof)| {
                    let index = start + i;
                    backend::verify_input(
                        &binding.block(index),
                        &images.statement(binding.digest, index),
                        &images,
                        &proof,
                    )
                    .map_err(|_| Error::Rejected)
                },
            )?;
        }
        if parts.next().is_some() {
            return Err(Error::Rejected);
        }
        Ok(())
    }
}

impl Equations {
    // The client commits before an execution receipt exists. Bind every
    // authenticated request field, including the exclusive expiry.
    fn statement(&self, request: &RamLfeRequestV1, now_ms: u64) -> Result<Vec<u8>, Error> {
        if now_ms >= request.expires_at_ms || request.input_ciphertext != self.ciphertext {
            return Err(Error::Policy);
        }
        let beneficiary =
            norito::encode_canonical(&request.beneficiary).map_err(|_| Error::Layout)?;
        let mut bytes = [
            self.policy,
            *request.context.id()?.as_hash(),
            *request.associated_data.as_hash(),
            *self.ciphertext.as_hash(),
        ]
        .concat();
        bytes.extend_from_slice(&request.expires_at_ms.to_le_bytes());
        bytes.extend_from_slice(&(beneficiary.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&beneficiary);
        Ok(bytes)
    }

    fn bind(
        &self,
        mut statement: Vec<u8>,
        message: [u8; 48],
        blocks: Vec<[u8; 48]>,
    ) -> Result<Binding, Error> {
        if blocks.len() != BLOCKS {
            return Err(Error::Rejected);
        }
        statement.extend_from_slice(&message);
        let challenges = Challenges::new(DOMAIN, &statement, &blocks);
        let mut weights: Vec<_> = (0..BLOCKS).map(|_| Vec::with_capacity(EQUATIONS)).collect();
        let (b, a) = self.public.split_at(self.public.len() / 2);
        let (c0, c1) = self.input.split_at(self.input.len() / 2);
        for (limb, &prime) in self.primes.iter().enumerate() {
            let range = limb * N..(limb + 1) * N;
            // The two independent rows project c0 = b*m + 257*e0 + P
            // and c1 = a*m + 257*e1. Only P has a stride of 256.
            let dot = |component: &[u64], row: &[u64]| {
                // At most 2^15 products of two 50-bit words.
                component[range.clone()]
                    .iter()
                    .zip(row)
                    .map(|(&v, &r)| u128::from(v) * u128::from(r))
                    .sum::<u128>()
            };
            for round in 0..ROUNDS {
                let r0 = challenges.weights(prime, round, 0, N)?;
                let r1 = challenges.weights(prime, round, 1, N)?;
                let total = ((dot(c0, &r0) + dot(c1, &r1)) % u128::from(prime)) as u64;
                let left = transpose(&b[range.clone()], &r0, self.roots[limb], prime)?;
                let right = transpose(&a[range.clone()], &r1, self.roots[limb], prime)?;
                for (index, block) in weights.iter_mut().enumerate() {
                    let start = index * WIDTH;
                    block.push(Weights {
                        prime,
                        constant: if index == 0 {
                            sub_mod_u64(0, total, prime)
                        } else {
                            0
                        },
                        mask: std::array::from_fn(|i| {
                            add_mod_u64(left[start + i], right[start + i], prime)
                        }),
                        error0: std::array::from_fn(|i| mul_mod_u64(257, r0[start + i], prime)),
                        error1: std::array::from_fn(|i| mul_mod_u64(257, r1[start + i], prime)),
                        plaintext: r0[start],
                    });
                }
            }
        }
        Ok(Binding {
            digest: challenges.digest(),
            blocks,
            weights,
            bound: self.bound,
        })
    }
}

struct Binding {
    digest: [u8; 48],
    blocks: Vec<[u8; 48]>,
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
}

impl InputProver {
    /// Consume this witness and emit the commitments followed by every proof.
    /// Discard partial streams on error.
    ///
    /// # Errors
    /// Rejects an expired or mismatched request, entropy failure, inconsistent
    /// transitions, failed proof construction or refusal by the receiver.
    pub fn prove(
        self,
        request: &RamLfeRequestV1,
        now_ms: u64,
        mut emit: impl FnMut(InputPart) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let statement = self.equations.statement(request, now_ms)?;
        let message = Sha3_384::new()
            .chain_update(Weights::MESSAGE_DOMAIN)
            .chain_update(&self.blinding[..])
            .chain_update(&self.frame[..])
            .finalize()
            .into();
        let blocks = self
            .records
            .iter()
            .enumerate()
            .map(|(i, b)| transition::commitment::<Weights>(i, &b[..]))
            .collect();
        let binding = self.equations.bind(statement, message, blocks)?;
        emit(InputPart::Commitments {
            message,
            blocks: binding.blocks.clone(),
        })?;
        let mut previous = Zeroizing::new([0; CARRY_BYTES]);
        for start in (0..BLOCKS).step_by(WINDOW) {
            let parts = run_window(
                WINDOW.min(BLOCKS - start),
                |i| {
                    let index = start + i;
                    let salt = if index + 1 == BLOCKS {
                        Zeroizing::new([0; 32])
                    } else {
                        random_bytes()?
                    };
                    let trace = binding.block(index).trace(&Private {
                        block: &self.records[index][..],
                        blinding: &self.blinding,
                        message: &self.frame[..],
                        previous: &previous[..],
                        next_salt: &salt,
                    })?;
                    previous.copy_from_slice(&trace.carry[..]);
                    Ok(trace)
                },
                |i, t| {
                    let index = start + i;
                    let images = t.images;
                    if images.message != message
                        || images.block != binding.blocks[index]
                        || (index == 0 && images.previous != transition::endpoint::<Weights>())
                        || (index + 1 == BLOCKS && images.next != transition::endpoint::<Weights>())
                    {
                        return Err(Error::Construction);
                    }
                    let proof = backend::prove_input(
                        &binding.block(index),
                        &images.statement(binding.digest, index),
                        &images,
                        &t.bytes,
                    )
                    .map_err(|_| Error::Construction)?;
                    Ok(InputPart::Block {
                        next: images.next,
                        proof,
                    })
                },
            )?;
            for part in parts {
                emit(part)?
            }
        }
        Ok(())
    }
}
