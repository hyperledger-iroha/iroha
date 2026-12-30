//! Experimental public verification of affine RAM-LFE claims.
//!
//! A single request binds client encryption, the committed program, evaluation,
//! single-key decryption, packed output and identifier derivation.
//! TODO(R.3, R.8, R.11): reduce proof volume, qualify the backend, and
//! require honest sampling and circuit privacy proofs before admission.
//! No consensus dispatch accepts these experimental streams.

use iroha_crypto::{
    RamLfeBgvAffineOpeningWitnessV1, RamLfeClassV1, RamLfeError, RamLfePolicyV1,
    RamLfePrfKeyCommitmentV1, RamLfeRelationIdV1,
};
use iroha_data_model::{
    account::AccountId,
    ram_lfe::{RamLfeOpeningV1, RamLfeReceiptV1, RamLfeReplayDomainV1, RamLfeRequestV1},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use sha3::{Digest as _, Sha3_384};
use zeroize::Zeroizing;

#[cfg(test)]
mod affine_test;
mod arithmetic;
mod backend;
mod batch;
pub use backend::{ProofWorkload, proof_workload, registration_workload};
mod circuit;
pub mod decryption;
pub mod execution;
pub mod input;
pub mod key_generation;
mod transition;
mod packing {
    pub(super) mod transform;
}

const KEY_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.identifier_key";

/// Identity of the experimental affine input, execution and opening relations.
///
/// # Errors
/// Propagates canonical descriptor encoding failures.
pub fn relation_id() -> Result<RamLfeRelationIdV1, RamLfeError> {
    RamLfeRelationIdV1::from_descriptor(
        b"iroha.ram_lfe.v1.experimental.affine_input_execution_decryption_and_identifier/f257/n32768-q6-level1/keys-1024-blocks-of-32/secret-256-commitments/input-128-blocks-of-256/length-63-bytes/256-rows/65-columns/64-broadcasts/shake256-6-rounds/4-products/256-blocks-of-128/8-key-2-phase/balanced-residue-sums/64-le16/128-packed-le16/sha3-384/hmac-sha3-384/vole-faest-256s-extended",
    )
}

/// Proof failures never contain plaintext slots, key bytes or witness positions.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Canonical statement validation failed.
    #[error(transparent)]
    Statement(#[from] RamLfeError),
    /// This policy, replay domain or registered key cannot authorize this subrelation.
    #[error("incorrect RAM-LFE policy, domain or key")]
    Policy,
    /// Local decryption or canonical output validation failed.
    #[error("invalid RAM-LFE opening")]
    Opening,
    /// A frame or relation has an inconsistent layout.
    #[error("inconsistent RAM-LFE layout")]
    Layout,
    /// Construction of a checked proof failed.
    #[error("RAM-LFE proof construction failed")]
    Construction,
    /// The producer failed to deliver a complete ordered proof stream.
    #[error("incomplete RAM-LFE proof stream")]
    Incomplete,
    /// The proof was malformed or did not verify.
    #[error("RAM-LFE proof rejected")]
    Rejected,
}

/// Private opener-owned HMAC key. Only its public image is disclosed.
pub struct IdentifierKey(Zeroizing<[u8; 48]>);

impl std::fmt::Debug for IdentifierKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentifierKey([REDACTED])")
    }
}

impl IdentifierKey {
    /// Generate an independent 384-bit identifier secret using the OS RNG.
    ///
    /// # Errors
    /// Rejects unavailable entropy and the all-zero value.
    pub fn generate() -> Result<Self, Error> {
        let mut bytes = Zeroizing::new([0u8; 48]);
        SysRng
            .try_fill_bytes(&mut bytes[..])
            .map_err(|_| RamLfeError::RandomnessUnavailable)?;
        if *bytes == [0; 48] {
            return Err(RamLfeError::RandomnessUnavailable.into());
        }
        Ok(Self(bytes))
    }

    fn image(&self) -> [u8; 48] {
        Sha3_384::new()
            .chain_update(KEY_DOMAIN)
            .chain_update(&self.0[..])
            .finalize()
            .into()
    }

    /// Public material commitment registered in the RAM-LFE policy.
    ///
    /// # Errors
    /// Propagates canonical encoding failures.
    pub fn commitment(&self) -> Result<RamLfePrfKeyCommitmentV1, Error> {
        Ok(RamLfePrfKeyCommitmentV1::commit(&self.image())?)
    }
}

/// Unverified header of an opening stream. It cannot authorize a claim by itself.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub struct DerivationProof {
    /// Hiding commitment and receipt binding.
    pub opening: RamLfeOpeningV1,
    /// SHA3-384 image checked against the authority's PRF key registration.
    pub key_image: [u8; 48],
    /// HMAC-SHA3-384 over the function identity and 64 ordered output slots.
    pub identifier: [u8; 48],
    /// Blinded commitment to the 128 strided coefficients of the plaintext.
    pub packed_plaintext: [u8; 48],
    /// Exact-length VOLE proof of the derivation.
    pub proof: Vec<u8>,
}

/// Authoritative inputs supplied separately from the derivation proof.
#[derive(Debug)]
pub struct OpeningContext<'a> {
    /// Registered policy.
    pub policy: &'a RamLfePolicyV1,
    /// Execution statement to open.
    pub receipt: &'a RamLfeReceiptV1,
    /// Original submitted request.
    pub request: &'a RamLfeRequestV1,
    /// Authenticated requester.
    pub requester: &'a AccountId,
    /// Current ledger time in milliseconds.
    pub now_ms: u64,
}

impl OpeningContext<'_> {
    fn check_request(&self) -> Result<(), Error> {
        if self.policy.relation != relation_id()?
            || self.policy.function.class != RamLfeClassV1::Affine
            || self.receipt.replay.domain != RamLfeReplayDomainV1::IdentifierClaim
        {
            return Err(Error::Policy);
        }
        self.receipt
            .verify_request(self.policy, self.request, self.now_ms)?;
        self.receipt.verify_opening_requester(self.requester)?;
        Ok(())
    }

    fn check(&self, image: &[u8; 48]) -> Result<[u8; 48], Error> {
        self.check_request()?;
        if self.policy.prf_key != RamLfePrfKeyCommitmentV1::commit(image)? {
            return Err(Error::Policy);
        }
        Ok(*self.policy.function.id()?.as_hash())
    }

    /// Verify all three streams against the same policy, request, public key,
    /// ring and exact output frame. Verify the opening header first, then
    /// consume client encryption, execution and the remaining decryption blocks.
    /// Registration proves the key equations. Honest sampling, phone ownership
    /// and replay consumption remain separate obligations.
    ///
    /// # Errors
    /// Rejects an unauthorized requester, expired or mismatched statements,
    /// invalid proofs, and any missing, reordered or surplus stream element.
    pub fn verify_claim(
        &self,
        keys: &key_generation::VerifiedKeys,
        material: execution::ExecutionMaterial<'_>,
        input: impl IntoIterator<Item = input::InputPart>,
        execution: impl IntoIterator<Item = execution::ExecutionPart>,
        opening: impl IntoIterator<Item = decryption::OpeningPart>,
    ) -> Result<[u8; 48], Error> {
        self.verify_streams(
            keys.images(self.policy)?,
            material,
            input,
            execution,
            opening,
        )
    }

    fn verify_streams(
        &self,
        registered: &[[u8; 48]],
        material: execution::ExecutionMaterial<'_>,
        input: impl IntoIterator<Item = input::InputPart>,
        execution: impl IntoIterator<Item = execution::ExecutionPart>,
        opening: impl IntoIterator<Item = decryption::OpeningPart>,
    ) -> Result<[u8; 48], Error> {
        let pending = self.begin_opening(
            decryption::OpeningMaterial {
                profile: material.profile,
                public: material.public,
                output: material.output,
            },
            registered,
            opening,
        )?;
        input::InputMaterial {
            policy: self.policy,
            profile: material.profile,
            public: material.public,
        }
        .verify(self.request, self.now_ms, material.input, input)?;
        execution::ExecutionContext {
            policy: self.policy,
            receipt: self.receipt,
            request: self.request,
            now_ms: self.now_ms,
        }
        .verify_execution(material, execution)?;
        pending.finish()
    }

    fn derive(
        &self,
        key: &IdentifierKey,
        opened: &RamLfeBgvAffineOpeningWitnessV1,
        bytes: &[u8; 32],
    ) -> Result<DerivationProof, Error> {
        let key_image = key.image();
        let function = self.check(&key_image)?;
        let opening = RamLfeOpeningV1::new(self.policy, self.receipt, opened.commitment())?;
        let circuit = circuit::Circuit::get()?;
        let (witness, public) =
            circuit.trace(&function, &key.0, bytes, opened.output().scalars())?;
        if public.key_image != key_image
            || &public.packed != opened.packed_commitment()
            || &public.output != opening.output.as_bytes()
        {
            return Err(Error::Layout);
        }
        let proof = backend::prove(circuit, &statement(&opening, &public)?, &public, &witness)
            .map_err(|_| Error::Construction)?;
        Ok(DerivationProof {
            opening,
            key_image,
            identifier: public.identifier,
            packed_plaintext: public.packed,
            proof,
        })
    }

    /// Verify the output, scalar packing, PRF key and identifier relationship.
    /// This does not prove execution, decryption, phone ownership or uniqueness.
    ///
    /// # Errors
    /// Rejects mismatched authority, time, request, key, opening or proof.
    fn verify_derivation(&self, evidence: &DerivationProof) -> Result<(), Error> {
        let function = self.check(&evidence.key_image)?;
        evidence
            .opening
            .verify_request(self.policy, self.receipt, self.requester)?;
        let public = circuit::Public {
            function,
            key_image: evidence.key_image,
            output: *evidence.opening.output.as_bytes(),
            identifier: evidence.identifier,
            packed: evidence.packed_plaintext,
        };
        backend::verify(
            circuit::Circuit::get()?,
            &statement(&evidence.opening, &public)?,
            &public,
            &evidence.proof,
        )
        .map_err(|_| Error::Rejected)
    }
}

// All six fields are fixed-width 48-byte digests. The opening commitment
// includes the receipt, policy and both registered key commitments.
fn statement(opening: &RamLfeOpeningV1, public: &circuit::Public) -> Result<Vec<u8>, Error> {
    Ok([
        *opening.commitment()?.as_hash(),
        public.function,
        public.key_image,
        public.output,
        public.identifier,
        public.packed,
    ]
    .concat())
}
