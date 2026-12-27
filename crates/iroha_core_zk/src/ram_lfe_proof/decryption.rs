//! Public verification of the single-key affine BGV opening.
//!
//! The opener commits to all signed records before deriving six dense
//! challenges per prime. Each block links a private vector of 36 residues
//! to its successor. Both endpoints are public commitments to zero.
//! TODO(R.8): qualify the randomized relation and backend before admission.

use super::batch::{Challenges, ROUNDS, WINDOW, run_window, transpose};
use iroha_crypto::{
    RamLfeBgvAffinePlanV1, RamLfeBgvAffineProverV1, RamLfeBgvAffineResultV1,
    RamLfeEncryptionKeyCommitmentV1, RamLfeOpeningKeyCommitmentV1, RamLfeOutputBlindingV1,
    RamLfeOutputCiphertextCommitmentV1, RamLfeProfileIdV1,
};
use iroha_data_model::ram_lfe::RamLfeReceiptV1;
use iroha_fhe::bgv::{BgvProfile, CenteredPhase, Ciphertext, PublicKey, SlotEncoding};
use iroha_fhe::modular::{add_mod_u64, mul_mod_u64, sub_mod_u64};
use iroha_fhe::natural::Natural;
use rand::{rand_core::TryRng as _, rngs::SysRng};

use sha3::{Digest as _, Sha3_384};
use zeroize::Zeroizing;

use super::{DerivationProof, Error, IdentifierKey, OpeningContext, backend};
use relation::{
    BLOCK_BYTES, BLOCK_DOMAIN, Block, CARRY_BYTES, CARRY_DOMAIN, EQUATIONS, Images, Private,
    RECORD, WIDTH, Weights,
};

pub(super) mod arithmetic;
mod relation;
#[cfg(test)]
pub(super) mod tests;

pub(super) const BLOCK_PROOF_BYTES: usize = 13_168_286;
pub(super) const WITNESS_BITS: usize = relation::WITNESS_BITS;
pub(super) const EMITTED: usize = relation::EMITTED;
const N: usize = 32_768;
pub(super) const BLOCKS: usize = N / WIDTH;

const DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_decryption_batch";

/// The ordered opening stream. Only a complete stream establishes an opening.
pub enum OpeningPart {
    /// Derivation proof and all 256 ordered blinded record commitments.
    Derivation(Box<DerivationProof>, Vec<[u8; 48]>),
    /// One transition over 128 consecutive coefficients.
    Block(DecryptionBlock),
}

/// One transition of all projected key and ciphertext equations.
pub struct DecryptionBlock {
    /// Blinded image of the next partial sums, or the fixed zero endpoint.
    pub next: [u8; 48],
    /// Exact-length proof for this block and challenge.
    pub proof: Vec<u8>,
}

/// Independently supplied material for a single affine opening. The native
/// key and ciphertext encoders must reproduce the registered commitments.
#[derive(Clone, Copy)]
pub struct OpeningMaterial<'a> {
    /// Canonical review ring. The affine planner rejects other parameters.
    pub profile: &'a BgvProfile,
    /// Registered public key under both encryption and opening domains.
    pub public: &'a PublicKey,
    /// Exact two-component output ciphertext from this receipt.
    pub output: &'a Ciphertext,
}

struct Equations {
    public: Vec<u64>,
    output: Vec<u64>,
    primes: Vec<u64>,
    retained: usize,
    error_bound: u16,
    phase_bound: u128,
    roots: Vec<u64>,
}

impl OpeningMaterial<'_> {
    fn equations(&self, context: &OpeningContext<'_>) -> Result<Equations, Error> {
        let profile = self.profile;
        let policy = context.policy;
        let plan = RamLfeBgvAffinePlanV1::for_proof(profile).map_err(|_| Error::Policy)?;
        if profile.degree() != N
            || profile.master_plaintext_modulus() != 257
            || policy.profile
                != RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())?
            || self.output.shape() != *plan.output_shape()
            || plan.output_shape().bound().bit_len() > 63
            || profile.error_bound() > 31
            || plan.output_shape().bound()
                > profile
                    .capacity(self.output.level())
                    .map_err(|_| Error::Layout)?
        {
            return Err(Error::Policy);
        }
        let public = self.public.to_bytes(profile).map_err(|_| Error::Opening)?;
        if policy.opening_key != RamLfeOpeningKeyCommitmentV1::commit(&public)?
            || policy.encryption_key != RamLfeEncryptionKeyCommitmentV1::commit(&public)?
            || context.receipt.output_ciphertext
                != RamLfeOutputCiphertextCommitmentV1::commit(
                    &self.output.to_bytes(profile).map_err(|_| Error::Opening)?,
                )?
        {
            return Err(Error::Opening);
        }
        drop(public);
        let retained = self.output.level() + 1;
        let primes = profile.parameters().main_primes.clone();
        let public = self
            .public
            .canonical_words(profile)
            .map_err(|_| Error::Opening)?;
        let output = self.output.canonical_words();
        if primes.len() != 6
            || retained != 2
            || public.len() != 2 * N * primes.len()
            || output.len() != 2 * N * retained
        {
            return Err(Error::Layout);
        }
        Ok(Equations {
            public,
            output,
            primes,
            retained,
            error_bound: u16::try_from(profile.error_bound()).map_err(|_| Error::Layout)?,
            phase_bound: u128::from(
                Natural::to_u64(plan.output_shape().bound()).ok_or(Error::Layout)?,
            ),
            roots: profile.parameters().main_roots.clone(),
        })
    }
}

impl Equations {
    // For a row r, <r, b + a*s> = <r,b> + <a^T r, s>. The ciphertext
    // contributes a second independent row over each retained prime.
    fn weights(&self, challenges: &Challenges) -> Result<Vec<Vec<Weights>>, Error> {
        let mut blocks: Vec<_> = (0..BLOCKS).map(|_| Vec::with_capacity(EQUATIONS)).collect();
        for (limb, &prime) in self.primes.iter().enumerate() {
            let project = |source: &[u64], row: &[u64]| -> Result<_, Error> {
                let (b, a) = source.split_at(source.len() / 2);
                let range = limb * N..(limb + 1) * N;
                // At most 2^15 products of two 50-bit words.
                let sum = b[range.clone()]
                    .iter()
                    .zip(row)
                    .map(|(&v, &r)| u128::from(v) * u128::from(r))
                    .sum::<u128>();
                Ok((
                    (sum % u128::from(prime)) as u64,
                    transpose(&a[range], row, self.roots[limb], prime)?,
                ))
            };
            for round in 0..ROUNDS {
                let key = challenges.weights(prime, round, 0, N)?;
                let (mut constant, mut secret) = project(&self.public, &key)?;
                let phase = if limb < self.retained {
                    let row = challenges.weights(prime, round, 1, N)?;
                    let (term, mask) = project(&self.output, &row)?;
                    constant = add_mod_u64(constant, term, prime);
                    for (a, b) in secret.iter_mut().zip(mask) {
                        *a = add_mod_u64(*a, b, prime)
                    }
                    Some(row)
                } else {
                    None
                };
                for (index, block) in blocks.iter_mut().enumerate() {
                    let start = index * WIDTH;
                    block.push(Weights {
                        prime,
                        constant: if index == 0 { constant } else { 0 },
                        secret: std::array::from_fn(|i| secret[start + i]),
                        error: std::array::from_fn(|i| {
                            mul_mod_u64(prime - 257, key[start + i], prime)
                        }),
                        phase: phase
                            .as_ref()
                            .map(|p| std::array::from_fn(|i| sub_mod_u64(0, p[start + i], prime))),
                    });
                }
            }
        }
        Ok(blocks)
    }
}

fn endpoint() -> [u8; 48] {
    Sha3_384::new()
        .chain_update(CARRY_DOMAIN)
        .chain_update([0; CARRY_BYTES])
        .finalize()
        .into()
}

struct Binding {
    digest: [u8; 48],
    commitments: Vec<[u8; 48]>,
    packed: [u8; 48],
    error_bound: u16,
    phase_bound: u128,
    weights: Vec<Vec<Weights>>,
}

impl Binding {
    fn new(
        eq: &Equations,
        evidence: &DerivationProof,
        commitments: Vec<[u8; 48]>,
    ) -> Result<Self, Error> {
        if commitments.len() != BLOCKS {
            return Err(Error::Rejected);
        }
        let packed = evidence.packed_plaintext;
        let statement = [*evidence.opening.commitment()?.as_hash(), packed].concat();
        let challenges = Challenges::new(DOMAIN, &statement, &commitments);
        Ok(Self {
            digest: challenges.digest(),
            commitments,
            packed,
            error_bound: eq.error_bound,
            phase_bound: eq.phase_bound,
            weights: eq.weights(&challenges)?,
        })
    }

    fn block(&self, index: usize) -> Block<'_> {
        Block {
            index,
            weights: &self.weights[index],
            error_bound: self.error_bound,
            phase_bound: self.phase_bound,
        }
    }

    fn statement(&self, index: usize, images: &Images) -> Vec<u8> {
        let mut address = [0; 48];
        address[..8].copy_from_slice(&(index as u64).to_le_bytes());
        [
            self.digest,
            address,
            images.block,
            images.packed,
            images.previous,
            images.next,
        ]
        .concat()
    }

    fn prove(&self, index: usize, trace: relation::Trace) -> Result<DecryptionBlock, Error> {
        let images = trace.images;
        if self.commitments[index] != images.block
            || self.packed != images.packed
            || (index == 0 && images.previous != endpoint())
            || (index + 1 == BLOCKS && images.next != endpoint())
        {
            return Err(Error::Opening);
        }
        let proof = backend::prove_decryption(
            &self.block(index),
            &self.statement(index, &images),
            &images,
            &trace.bytes,
        )
        .map_err(|_| Error::Construction)?;
        Ok(DecryptionBlock {
            next: images.next,
            proof,
        })
    }

    fn verify(
        &self,
        index: usize,
        previous: [u8; 48],
        part: &DecryptionBlock,
    ) -> Result<(), Error> {
        if part.proof.len() != BLOCK_PROOF_BYTES
            || (index == 0 && previous != endpoint())
            || (index + 1 == BLOCKS && part.next != endpoint())
        {
            return Err(Error::Rejected);
        }
        let images = Images {
            block: self.commitments[index],
            packed: self.packed,
            previous,
            next: part.next,
        };
        backend::verify_decryption(
            &self.block(index),
            &self.statement(index, &images),
            &images,
            &part.proof,
        )
        .map_err(|_| Error::Rejected)
    }
}

type Records = Zeroizing<[u8; BLOCK_BYTES]>;

fn commitment(index: usize, block: &Records) -> [u8; 48] {
    Sha3_384::new()
        .chain_update(BLOCK_DOMAIN)
        .chain_update((index as u64).to_le_bytes())
        .chain_update(&block[..])
        .finalize()
        .into()
}

struct ProverInputs<'a> {
    blinding: &'a [u8; 32],
    packed: Zeroizing<[u8; 256]>,
    records: Vec<Records>,
}

// Return one on overflow. The caller checks all records before using any.
fn encode_record(
    record: &mut [u8],
    secret: i64,
    error: i64,
    sign: u8,
    magnitude: u64,
    high: u64,
) -> u8 {
    let invalid = u8::from(secret.unsigned_abs() > 1)
        | u8::from(error.unsigned_abs() > 31)
        | u8::from(high != 0)
        | u8::from(magnitude > i64::MAX as u64)
        | u8::from(sign > 1);
    record[0] = u8::from(secret == 1) | u8::from(secret == -1) << 1 | (error as u8) << 2;
    let sign = u64::from(sign);
    let signed = (magnitude ^ 0u64.wrapping_sub(sign)).wrapping_add(sign);
    record[1..].copy_from_slice(&signed.to_le_bytes());
    invalid
}

fn encode(secret: &[i64], errors: &[i64], phase: &CenteredPhase) -> Result<Vec<Records>, Error> {
    let mut blocks = Vec::with_capacity(BLOCKS);
    let mut bad = 0u8;
    for index in 0..BLOCKS {
        let mut bytes = Zeroizing::new([0; BLOCK_BYTES]);
        bytes[..32].copy_from_slice(&random_bytes()?[..]);
        for (offset, record) in bytes[32..].chunks_exact_mut(RECORD).enumerate() {
            let i = index * WIDTH + offset;
            bad |= encode_record(
                record,
                secret[i],
                errors[i],
                phase.negative()[i],
                phase.magnitudes()[2 * i],
                phase.magnitudes()[2 * i + 1],
            );
        }
        blocks.push(bytes);
    }
    if bad != 0 {
        return Err(Error::Opening);
    }
    Ok(blocks)
}

impl ProverInputs<'_> {
    fn commitments(&self) -> Vec<[u8; 48]> {
        self.records
            .iter()
            .enumerate()
            .map(|(i, b)| commitment(i, b))
            .collect()
    }
    fn trace(
        &self,
        binding: &Binding,
        index: usize,
        previous: &[u8; CARRY_BYTES],
    ) -> Result<relation::Trace, Error> {
        let next_salt = if index + 1 == BLOCKS {
            Zeroizing::new([0; 32])
        } else {
            random_bytes()?
        };
        binding.block(index).trace(&Private {
            block: &self.records[index],
            blinding: self.blinding,
            packed: &self.packed,
            previous,
            next_salt: &next_salt,
        })
    }
}
fn random_bytes() -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut bytes = Zeroizing::new([0; 32]);
    SysRng
        .try_fill_bytes(&mut bytes[..])
        .map_err(|_| Error::Construction)?;
    if *bytes == [0; 32] {
        return Err(Error::Construction);
    }
    Ok(bytes)
}

impl OpeningContext<'_> {
    fn with_prover<T>(
        &self,
        key: &IdentifierKey,
        prover: &RamLfeBgvAffineProverV1,
        material: OpeningMaterial<'_>,
        result: &RamLfeBgvAffineResultV1,
        produce: impl FnOnce(&Equations, &ProverInputs<'_>, DerivationProof) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.check(&key.image())?;
        if self.receipt
            != &RamLfeReceiptV1::from_affine_evaluation(
                self.policy,
                self.request,
                result.statement(),
                self.now_ms,
            )?
        {
            return Err(Error::Opening);
        }
        let equations = material.equations(self)?;
        let bytes = random_bytes()?;
        let blinding = RamLfeOutputBlindingV1::from_bytes(*bytes)?;
        let profile = material.profile;
        prover
            .with_decryption_witness(
                profile,
                self.policy,
                result.statement(),
                result,
                &blinding,
                |opened, secret, errors, phase| {
                    if secret.len() != N
                        || errors.len() != N
                        || phase.stride() != equations.retained
                        || phase.negative().len() != N
                        || phase.magnitudes().len() != N * phase.stride()
                    {
                        return Err(Error::Layout);
                    }
                    // The decoded slots are checked independently against the
                    // original strided polynomial by the derivation circuit.
                    let mut slots = Zeroizing::new([0u64; 128]);
                    for (dst, &src) in slots.iter_mut().zip(opened.output().scalars()) {
                        *dst = u64::from(src);
                    }
                    let encoding = SlotEncoding::new(profile, profile.master_plaintext())
                        .map_err(|_| Error::Layout)?;
                    let plaintext = encoding
                        .encode(profile, &slots[..])
                        .map_err(|_| Error::Layout)?;
                    let mut packed = Zeroizing::new([0u8; 256]);
                    for (dst, &word) in packed
                        .chunks_exact_mut(2)
                        .zip(plaintext.coefficients().iter().step_by(encoding.stride()))
                    {
                        dst.copy_from_slice(&(word as u16).to_le_bytes());
                    }
                    let derivation = self.derive(key, opened, &bytes)?;

                    let inputs = ProverInputs {
                        blinding: &bytes,
                        packed,
                        records: encode(secret, errors, phase)?,
                    };
                    produce(&equations, &inputs, derivation)
                },
            )
            .map_err(|_| Error::Opening)?
    }

    /// Prove decryption and derivation for a policy-bound local evaluation.
    /// Commit to the entire record vector before proving its transitions.
    /// The caller must discard the stream on any failure.
    ///
    /// # Errors
    /// Rejects substituted material, invalid witnesses, failed proofs and
    /// delivery errors, including refusal of the header.
    pub fn prove_opening(
        &self,
        key: &IdentifierKey,
        prover: &RamLfeBgvAffineProverV1,
        material: OpeningMaterial<'_>,
        result: &RamLfeBgvAffineResultV1,
        mut emit: impl FnMut(OpeningPart) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.with_prover(key, prover, material, result, |eq, inputs, header| {
            let binding = Binding::new(eq, &header, inputs.commitments())?;
            emit(OpeningPart::Derivation(
                Box::new(header),
                binding.commitments.clone(),
            ))?;
            let mut previous = Zeroizing::new([0; CARRY_BYTES]);
            // Carry generation is sequential. Independent VOLE proofs can
            // run concurrently inside a fixed-size, ordered window.
            for start in (0..BLOCKS).step_by(WINDOW) {
                let window = run_window(
                    WINDOW.min(BLOCKS - start),
                    |i| {
                        let trace = inputs.trace(&binding, start + i, &previous)?;
                        previous.copy_from_slice(&trace.carry[..]);
                        Ok(trace)
                    },
                    |i, t| binding.prove(start + i, t),
                )?;
                for part in window {
                    emit(OpeningPart::Block(part))?;
                }
            }
            Ok(())
        })
    }

    // A caller cannot exchange the remaining stream after verification of the header.
    pub(super) fn begin_opening<S: IntoIterator<Item = OpeningPart>>(
        &self,
        material: OpeningMaterial<'_>,
        parts: S,
    ) -> Result<PendingOpening<S::IntoIter>, Error> {
        self.check_request()?;
        let mut parts = parts.into_iter();
        let OpeningPart::Derivation(header, commitments) = parts.next().ok_or(Error::Incomplete)?
        else {
            return Err(Error::Rejected);
        };
        if commitments.len() != BLOCKS {
            return Err(Error::Rejected);
        }
        self.verify_derivation(&header)?;
        Ok(PendingOpening {
            binding: Binding::new(&material.equations(self)?, &header, commitments)?,
            identifier: header.identifier,
            parts,
        })
    }

    /// Return the identifier only after verifying every transition, both
    /// endpoints and exact stream termination. Execution is a separate relation.
    ///
    /// # Errors
    /// Rejects incorrect authority, keys, profile, output or expiry and any
    /// missing, reordered, extra or inconsistent proof.
    pub fn verify_opening(
        &self,
        material: OpeningMaterial<'_>,
        parts: impl IntoIterator<Item = OpeningPart>,
    ) -> Result<[u8; 48], Error> {
        self.begin_opening(material, parts)?.finish()
    }
}

pub(super) struct PendingOpening<I> {
    binding: Binding,
    identifier: [u8; 48],
    parts: I,
}

impl<I: Iterator<Item = OpeningPart>> PendingOpening<I> {
    pub(super) fn finish(mut self) -> Result<[u8; 48], Error> {
        let mut previous = endpoint();
        for start in (0..BLOCKS).step_by(WINDOW) {
            run_window(
                WINDOW.min(BLOCKS - start),
                |_| {
                    let OpeningPart::Block(block) = self.parts.next().ok_or(Error::Incomplete)?
                    else {
                        return Err(Error::Rejected);
                    };
                    if block.proof.len() != BLOCK_PROOF_BYTES {
                        return Err(Error::Rejected);
                    }
                    let prior = previous;
                    previous = block.next;
                    Ok((prior, block))
                },
                |i, (prior, part)| self.binding.verify(start + i, prior, &part),
            )?;
        }
        if self.parts.next().is_some() {
            return Err(Error::Rejected);
        }
        Ok(self.identifier)
    }
}
