//! Native proposal originals prepared only from an opaque, verified institutional quote.
use std::{num::NonZeroU32, time::Duration};

use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    institutional_fee::institutional_proposal_id_v1,
    isi::{InstructionBox, institutional_fee::ProposeInstitutionalPaymentV1},
    transaction::{FeePaymentIntent, TransactionBuilder},
};

use crate::{
    institutional_payment_commitments::InstitutionalCommitmentPreimagesV1,
    institutional_payment_quote::VerifiedInstitutionalPaymentQuoteV1,
};

/// Short signature-admission window, independent of the original 24-hour terms deadline.
pub const INSTITUTIONAL_PROPOSAL_SIGNATURE_LIFETIME_MS: u64 = 60_000;
/// Bound on the exact payload offered to external signers.
pub const INSTITUTIONAL_PROPOSAL_PAYLOAD_MAX_BYTES: usize = 256 * 1024;

/// Exact native originals. There is no public constructor or deserializer.
/// A caller must separately authorize current actor/device/context and retain these originals
/// before issuing a browser receipt. This type does not itself establish that custody.
#[derive(Debug)]
pub struct PreparedInstitutionalProposalV1 {
    payload: Vec<u8>,
    signing_message: [u8; 32],
    pipeline_hash: Hash,
    proposal_id: Hash,
    expires_at_ms: u64,
    commitment_preimages: InstitutionalCommitmentPreimagesV1,
}

impl PreparedInstitutionalProposalV1 {
    /// Native commitment frames retained with this exact prepared proposal.
    #[must_use]
    pub fn commitment_preimages(&self) -> &InstitutionalCommitmentPreimagesV1 {
        &self.commitment_preimages
    }
    /// Exact native payload, never reconstructed by a browser codec.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
    /// Native typed transaction prehash for the external signer.
    #[must_use]
    pub fn signing_message(&self) -> &[u8; 32] {
        &self.signing_message
    }
    /// Native entrypoint identity, independent of the eventual authorization signature.
    #[must_use]
    pub fn pipeline_hash(&self) -> Hash {
        self.pipeline_hash
    }
    /// Exact nonce-derived institutional proposal occurrence.
    #[must_use]
    pub fn proposal_id(&self) -> Hash {
        self.proposal_id
    }
    /// Signature deadline, which cannot extend or replace the retained payment terms.
    #[must_use]
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

impl VerifiedInstitutionalPaymentQuoteV1 {
    /// Build one proposal original after native proof/terms verification.
    ///
    /// The application independently authorizes the supplied account, context and execution
    /// fee intent. This method additionally enforces native registered maker membership,
    /// distinct-party quorum and the original immutable institutional terms deadline.
    /// # Errors
    /// Unknown or unilateral maker, invalid fee intent or occurrence encoding,
    /// creation before the verified cut, expired terms, overflow or oversized payload.
    pub fn prepare_proposal(
        &self,
        maker: AccountId,
        proposal_nonce: [u8; 32],
        creation_time_ms: u64,
        transaction_nonce: NonZeroU32,
        fee_payment: FeePaymentIntent,
    ) -> Result<PreparedInstitutionalProposalV1, String> {
        let weight = self
            .multisig_spec()
            .signatories
            .get(&maker)
            .ok_or("maker is not a verified registered signatory")?;
        let evaluated_at_ms = self
            .page()
            .evaluated_timestamp_ms
            .parse::<u64>()
            .map_err(|_| "verified page timestamp is invalid")?;
        if maker.controller().single_signatory().is_none()
            || u16::from(*weight) >= self.multisig_spec().quorum.get()
            || creation_time_ms < evaluated_at_ms
            || creation_time_ms >= self.terms().expires_at_ms
        {
            return Err(
                "maker or creation time cannot admit this exact institutional proposal".into(),
            );
        }
        let expires_at_ms = creation_time_ms
            .checked_add(INSTITUTIONAL_PROPOSAL_SIGNATURE_LIFETIME_MS)
            .ok_or("signature deadline overflow")?
            .min(self.terms().expires_at_ms);
        let proposal_id = institutional_proposal_id_v1(
            &self.terms().network_id,
            &self.terms().account_id,
            &proposal_nonce,
        )
        .map_err(|error| error.to_string())?;
        let instruction: InstructionBox = ProposeInstitutionalPaymentV1 {
            proposal_nonce,
            terms: self.terms().clone(),
        }
        .into();
        let mut builder = TransactionBuilder::new(self.terms().network_id, maker, fee_payment)
            .with_instructions([instruction]);
        builder.set_creation_time(Duration::from_millis(creation_time_ms));
        builder.set_nonce(transaction_nonce);
        builder.set_ttl(Duration::from_millis(expires_at_ms - creation_time_ms));
        // Validate the complete payload before exposing any external-signature preimage.
        let builder = TransactionBuilder::from_payload(
            builder.into_payload().map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let payload = builder.encode_payload();
        if payload.len() > INSTITUTIONAL_PROPOSAL_PAYLOAD_MAX_BYTES {
            return Err("institutional proposal exceeds the external-signing byte bound".into());
        }
        let commitment_preimages = InstitutionalCommitmentPreimagesV1::for_institutional(
            &self.terms().network_id,
            &self.terms().account_id,
            &proposal_nonce,
            proposal_id,
        )?;
        Ok(PreparedInstitutionalProposalV1 {
            payload,
            signing_message: builder.payload_hash_bytes(),
            pipeline_hash: builder.hash_as_entrypoint().into(),
            proposal_id,
            expires_at_ms,
            commitment_preimages,
        })
    }
}
