//! Public verification of the single-key affine BGV opening.
//!
//! Each coefficient has one proof per main public-key limb, then one per
//! retained output limb. The verifier derives the entire schedule from the
//! registered profile and native plan. No single proof authorizes an opening.
//! TODO(R.8): replace coefficient-at-a-time proving with a bounded aggregate.
//! Streaming bounds scratch space only. The complete stream is several TB.

use iroha_crypto::{
    RamLfeBgvAffinePlanV1, RamLfeBgvAffineProverV1, RamLfeBgvAffineResultV1,
    RamLfeEncryptionKeyCommitmentV1, RamLfeOpeningKeyCommitmentV1, RamLfeOutputBlindingV1,
    RamLfeOutputCiphertextCommitmentV1, RamLfeProfileIdV1,
};
use iroha_data_model::ram_lfe::RamLfeReceiptV1;
use iroha_fhe::bgv::{BgvProfile, CenteredPhase, Ciphertext, PublicKey, SlotEncoding};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use zeroize::Zeroizing;

use super::{DerivationProof, Error, IdentifierKey, OpeningContext, backend};
use relation::{Images, Private, Row};

pub(super) mod arithmetic;
mod relation;
#[cfg(test)]
pub(super) mod tests;

pub(super) const ROW_PROOF_BYTES: usize = 16_230_356;
const N: usize = 32_768;

/// The opener sends one derivation header and then all decryption rows.
/// No individual part establishes the identifier or the opening.
pub enum OpeningPart {
    /// Establish the shared opening and packed commitment for the rows.
    Derivation(Box<DerivationProof>),
    /// One position in the verifier's fixed coefficient and limb order.
    Row(DecryptionRow),
}

/// Public proof for one position in the verifier-derived stream. The order
/// and dimension do not come from the producer. Only the complete sequence
/// together with the derivation establishes the opening relation.
pub struct DecryptionRow {
    /// Hiding commitment to the ternary secret shared by the entire stream.
    pub secret: [u8; 48],
    /// Hiding commitment to one signed error and phase across all limbs.
    pub coefficient: [u8; 48],
    /// Exact-length proof for the current coefficient, role and prime.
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
    phase_bound: Vec<u64>,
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
            || plan.output_shape().bound().bit_len() > 320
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
            phase_bound: plan.output_shape().bound().words_le().to_vec(),
        })
    }
}

impl Equations {
    fn width(&self) -> usize {
        self.primes.len() + self.retained
    }
    fn row(&self, index: usize, position: usize) -> Row<'_> {
        let key = position < self.primes.len();
        let (source, limb) = if key {
            (&self.public, position)
        } else {
            (&self.output, position - self.primes.len())
        };
        let (constant, mask) = source.split_at(source.len() / 2);
        Row {
            n: N,
            index,
            key,
            prime: self.primes[limb],
            mask: &mask[limb * N..(limb + 1) * N],
            constant: constant[limb * N + index],
            error_bound: self.error_bound,
            phase_bound: &self.phase_bound,
        }
    }
}

struct Binding {
    opening: [u8; 48],
    packed: [u8; 48],
}

impl Binding {
    fn new(evidence: &DerivationProof) -> Result<Self, Error> {
        Ok(Self {
            opening: *evidence.opening.commitment()?.as_hash(),
            packed: evidence.packed_plaintext,
        })
    }

    // The opening binds the exact receipt, ciphertext, registered public
    // key and profile. The last field makes the row role and index explicit.
    fn statement(&self, row: &Row<'_>, images: &Images) -> Vec<u8> {
        let mut address = [0; 48];
        address[..8].copy_from_slice(&(row.index as u64).to_le_bytes());
        address[8..16].copy_from_slice(&row.prime.to_le_bytes());
        address[16] = u8::from(row.key);
        [
            self.opening,
            self.packed,
            images.secret,
            images.coefficient,
            address,
        ]
        .concat()
    }

    fn prove(&self, row: &Row<'_>, private: &Private<'_>) -> Result<DecryptionRow, Error> {
        let (trace, images) = row.trace(private)?;
        if images.packed != self.packed {
            return Err(Error::Opening);
        }
        let proof = backend::prove_decryption(row, &self.statement(row, &images), &images, &trace)
            .map_err(|_| Error::Construction)?;
        Ok(DecryptionRow {
            secret: images.secret,
            coefficient: images.coefficient,
            proof,
        })
    }

    fn verify(&self, row: &Row<'_>, part: &DecryptionRow) -> Result<(), Error> {
        if part.proof.len() != ROW_PROOF_BYTES {
            return Err(Error::Rejected);
        }
        let images = Images {
            secret: part.secret,
            coefficient: part.coefficient,
            packed: self.packed,
        };
        backend::verify_decryption(row, &self.statement(row, &images), &images, &part.proof)
            .map_err(|_| Error::Rejected)
    }
}

struct ProverInputs<'a> {
    salt: Zeroizing<[u8; 32]>,
    blinding: &'a [u8; 32],
    packed: Zeroizing<[u8; 256]>,
    secret: &'a [i64],
    errors: &'a [i64],
    phase: &'a CenteredPhase,
}

impl ProverInputs<'_> {
    fn coefficient(&self, index: usize) -> Private<'_> {
        let stride = self.phase.stride();
        Private {
            salt: &self.salt,
            blinding: self.blinding,
            packed: &self.packed,
            secret: self.secret,
            error: self.errors[index],
            negative: self.phase.negative()[index],
            magnitude: &self.phase.magnitudes()[index * stride..(index + 1) * stride],
        }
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
                        salt: random_bytes()?,
                        blinding: &bytes,
                        packed,
                        secret,
                        errors,
                        phase,
                    };
                    produce(&equations, &inputs, derivation)
                },
            )
            .map_err(|_| Error::Opening)?
    }

    /// Prove the registered single-key decryption and identifier derivation.
    /// Send the header before the first row so the verifier can stream them
    /// directly. The caller must discard all emitted parts on any failure.
    /// This requires a result from the local policy-bound evaluator.
    ///
    /// # Errors
    /// Rejects substituted material, invalid private witnesses, failed proofs
    /// and any delivery error, including refusal of the header.
    pub fn prove_opening(
        &self,
        key: &IdentifierKey,
        prover: &RamLfeBgvAffineProverV1,
        material: OpeningMaterial<'_>,
        result: &RamLfeBgvAffineResultV1,
        mut emit: impl FnMut(OpeningPart) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.with_prover(
            key,
            prover,
            material,
            result,
            |equations, inputs, derivation| {
                let binding = Binding::new(&derivation)?;
                emit(OpeningPart::Derivation(Box::new(derivation)))?;
                for index in 0..N {
                    let private = inputs.coefficient(index);
                    for position in 0..equations.width() {
                        emit(OpeningPart::Row(
                            binding.prove(&equations.row(index, position), &private)?,
                        ))?;
                    }
                }
                Ok(())
            },
        )
    }

    // The pending verifier owns the remaining iterator. A caller cannot
    // substitute a second stream after its header has been verified.
    pub(super) fn begin_opening<S: IntoIterator<Item = OpeningPart>>(
        &self,
        material: OpeningMaterial<'_>,
        parts: S,
    ) -> Result<PendingOpening<S::IntoIter>, Error> {
        self.check_request()?;
        let mut parts = parts.into_iter();
        let OpeningPart::Derivation(header) = parts.next().ok_or(Error::Incomplete)? else {
            return Err(Error::Rejected);
        };
        self.verify_derivation(&header)?;
        Ok(PendingOpening {
            equations: material.equations(self)?,
            binding: Binding::new(&header)?,
            identifier: header.identifier,
            parts,
        })
    }

    /// Verify a single-key decryption and return the derived identifier only
    /// at the end of the exact stream. Execution is a separate relation.
    ///
    /// # Errors
    /// Rejects wrong authority, keys, profile, output, expiry, malformed
    /// evidence and any missing, reordered, extra or inconsistent proof row.
    pub fn verify_opening(
        &self,
        material: OpeningMaterial<'_>,
        parts: impl IntoIterator<Item = OpeningPart>,
    ) -> Result<[u8; 48], Error> {
        self.begin_opening(material, parts)?.finish()
    }
}

pub(super) struct PendingOpening<I> {
    equations: Equations,
    binding: Binding,
    identifier: [u8; 48],
    parts: I,
}

impl<I: Iterator<Item = OpeningPart>> PendingOpening<I> {
    pub(super) fn finish(mut self) -> Result<[u8; 48], Error> {
        let mut secret = None;
        for index in 0..N {
            let mut coefficient = None;
            for position in 0..self.equations.width() {
                let OpeningPart::Row(part) = self.parts.next().ok_or(Error::Incomplete)? else {
                    return Err(Error::Rejected);
                };
                if *secret.get_or_insert(part.secret) != part.secret
                    || *coefficient.get_or_insert(part.coefficient) != part.coefficient
                {
                    return Err(Error::Rejected);
                }
                self.binding
                    .verify(&self.equations.row(index, position), &part)?;
            }
        }
        if self.parts.next().is_some() {
            return Err(Error::Rejected);
        }
        Ok(self.identifier)
    }
}
