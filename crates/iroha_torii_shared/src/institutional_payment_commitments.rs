//! Exact native commitment bytes for receipt-bound browser comparisons.
//!
//! These frames provide syntax joins, not policy, membership, custody or finality.
//! Only opaque native preparers construct this object; no deserializer is exposed.

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId, account::AccountId, institutional_fee::institutional_proposal_id_preimage_frame_v1,
    isi::InstructionBox,
};
use iroha_executor_data_model::isi::multisig::{
    MultisigProposalId, MultisigProposalNonce, instructions_hash_preimage_frame,
};

/// Exact native frames retained with one opaque prepared action.
#[derive(Debug)]
pub struct InstitutionalCommitmentPreimagesV1 {
    institutional_occurrence_frame: Vec<u8>,
    cancellation_occurrence_frame: Option<Vec<u8>>,
    cancellation_instructions_frame: Option<Vec<u8>>,
}

impl InstitutionalCommitmentPreimagesV1 {
    /// Complete frame hashed after the exact institutional occurrence domain.
    #[must_use]
    pub fn institutional_occurrence_frame(&self) -> &[u8] {
        &self.institutional_occurrence_frame
    }
    /// Generic occurrence transport frame; hash only its complete bare payload.
    #[must_use]
    pub fn cancellation_occurrence_frame(&self) -> Option<&[u8]> {
        self.cancellation_occurrence_frame.as_deref()
    }
    /// Instruction-vector transport frame; hash only its complete bare payload.
    #[must_use]
    pub fn cancellation_instructions_frame(&self) -> Option<&[u8]> {
        self.cancellation_instructions_frame.as_deref()
    }

    pub(crate) fn for_institutional(
        network: &NetworkId,
        payer: &AccountId,
        nonce: &[u8; 32],
        expected: Hash,
    ) -> Result<Self, String> {
        let frame = institutional_proposal_id_preimage_frame_v1(network, payer, nonce)
            .map_err(|error| error.to_string())?;
        if Hash::new_from_chunks(&[b"iroha.institutional_fee.occurrence.v1\0", &frame]) != expected
        {
            return Err("institutional occurrence preimage differs from native preparation".into());
        }
        Ok(Self {
            institutional_occurrence_frame: frame,
            cancellation_occurrence_frame: None,
            cancellation_instructions_frame: None,
        })
    }

    pub(crate) fn with_cancellation(
        mut self,
        network: &NetworkId,
        payer: &AccountId,
        nonce: &MultisigProposalNonce,
        instructions: &Vec<InstructionBox>,
        expected_id: MultisigProposalId,
        expected_hash: HashOf<Vec<InstructionBox>>,
    ) -> Result<Self, String> {
        let occurrence = MultisigProposalId::derive_preimage_frame(network, payer, nonce)
            .map_err(|error| error.to_string())?;
        let vector =
            instructions_hash_preimage_frame(instructions).map_err(|error| error.to_string())?;
        let occurrence_view =
            norito::core::from_bytes_view(&occurrence).map_err(|error| error.to_string())?;
        let vector_view =
            norito::core::from_bytes_view(&vector).map_err(|error| error.to_string())?;
        if Hash::new(occurrence_view.as_bytes()).as_ref() != expected_id.as_ref()
            || Hash::new(vector_view.as_bytes()).as_ref() != expected_hash.as_ref()
        {
            return Err("cancellation commitment preimages differ from native preparation".into());
        }
        self.cancellation_occurrence_frame = Some(occurrence);
        self.cancellation_instructions_frame = Some(vector);
        Ok(self)
    }
}

#[cfg(test)]
#[path = "institutional_payment_commitments_tests.rs"]
mod tests;
