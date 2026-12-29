//! Canonical contract input for two spends sharing one source execution and proof.

use super::{
    AssetHandle, AxtAnchoredSpendDraftV1, AxtAnchoredSpendIssuerAuthorizationV1,
    AxtAnchoredSpendV1, AxtSourceSuccessReceiptV1, AxtSourceTransferOccurrenceV1,
    MAX_AXT_PROOF_BLOB_PAYLOAD_BYTES, ProofBlob, Quantity, RemoteSpendIntent,
};
use crate::transaction::executable::MAX_CONTRACT_ARGUMENT_RECORD_BYTES;

/// Exactly two signed uses in invocation order, with one copy of their shared
/// proof, source receipt and evidence. Encode as a canonical Norito frame.
///
/// This transport has no standalone authority. After decoding, callers must
/// expand the pair and apply all ordinary spend checks to both records together.
/// The signed argument record, including its wrappers, must still fit the
/// contract input limit.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::axt::AxtAnchoredSpendPairV1")]
pub struct AxtAnchoredSpendPairV1 {
    proof: ProofBlob,
    source_receipt: AxtSourceSuccessReceiptV1,
    source_evidence: Vec<u8>,
    members: [AxtAnchoredSpendMemberV1; 2],
}

// Each member retains its complete signed authorization. The shared fields
// are absent from this schema, so a member cannot override the common proof.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::axt::AxtAnchoredSpendMemberV1")]
struct AxtAnchoredSpendMemberV1 {
    handle: AssetHandle,
    intent: RemoteSpendIntent,
    #[norito(required)]
    amount: Option<Quantity>,
    #[norito(required)]
    amount_commitment: Option<[u8; 32]>,
    source_occurrence: AxtSourceTransferOccurrenceV1,
    authorization: AxtAnchoredSpendIssuerAuthorizationV1,
}

/// Structural or resource failure while packing or expanding a spend pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AxtAnchoredSpendPairErrorV1 {
    /// The pair cannot fit a bounded contract argument.
    #[error("AXT spend pair exceeds the contract argument bound")]
    TooLarge,
    /// Both spends must supply the same nonempty proof and positive expiry.
    #[error("AXT spend pair needs one shared proof and expiry")]
    Proof,
    /// The source anchor, receipt, opening or transaction coordinates disagree.
    #[error("AXT spend pair must share one source execution and its evidence")]
    Source,
    /// An issuer nonce is zero or repeated.
    #[error("AXT spend pair requires distinct nonzero issuer nonces")]
    Nonce,
    /// Both members select the same physical transfer or proof position.
    #[error("AXT spend pair requires distinct transfer occurrences")]
    Occurrence,
    /// The original bounded allocation could not be obtained locally.
    #[error("AXT spend pair allocation unavailable")]
    Allocation,
}

use AxtAnchoredSpendPairErrorV1 as PairError;

// Count the canonical bytes without creating a temporary frame. An individual
// member expanded with the common fields is smaller than the two-member frame.
fn check_frame(value: &impl norito::NoritoSerialize) -> Result<(), PairError> {
    let _canonical = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::encoded_frame_len_bounded(value, MAX_CONTRACT_ARGUMENT_RECORD_BYTES)
        .map(|_| ())
        .map_err(|error| match error {
            norito::Error::AllocationFailed { .. } => PairError::Allocation,
            _ => PairError::TooLarge,
        })
}

fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, PairError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len())
        .map_err(|_| PairError::Allocation)?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

impl AxtAnchoredSpendPairV1 {
    /// Pack two spends without changing their order, signed fields or signatures.
    ///
    /// # Errors
    /// Rejects nonidentical common fields, invalid source coordinates, repeated
    /// uses, oversized input or local failure to reserve the common buffers.
    pub fn from_spends(spends: &[AxtAnchoredSpendV1; 2]) -> Result<Self, PairError> {
        let [first, second] = spends;
        for spend in spends {
            check_frame(spend)?;
        }
        let proof = first.draft.proof.as_ref().ok_or(PairError::Proof)?;
        if second.draft.proof.as_ref() != Some(proof) {
            return Err(PairError::Proof);
        }
        if first.draft.source_receipt != second.draft.source_receipt
            || first.source_evidence != second.source_evidence
        {
            return Err(PairError::Source);
        }
        let pair = Self {
            proof: ProofBlob {
                payload: copy_bytes(&proof.payload)?,
                expiry_slot: proof.expiry_slot,
            },
            source_receipt: first.draft.source_receipt,
            source_evidence: copy_bytes(&first.source_evidence)?,
            members: spends.each_ref().map(|spend| AxtAnchoredSpendMemberV1 {
                handle: spend.draft.handle.clone(),
                intent: spend.draft.intent.clone(),
                amount: spend.draft.amount.clone(),
                amount_commitment: spend.draft.amount_commitment,
                source_occurrence: spend.draft.source_occurrence,
                authorization: spend.authorization.clone(),
            }),
        };
        pair.check()?;
        Ok(pair)
    }

    fn check(&self) -> Result<(), PairError> {
        check_frame(self)?;
        let [first, second] = &self.members;
        let anchor = &first.authorization.anchor;
        if self.proof.payload.is_empty()
            || self.proof.payload.len() > MAX_AXT_PROOF_BLOB_PAYLOAD_BYTES
            || self.proof.expiry_slot.is_none_or(|slot| slot == 0)
        {
            return Err(PairError::Proof);
        }
        if self.source_evidence.is_empty()
            || second.authorization.anchor != *anchor
            || self.source_receipt.finalized_anchor_digest != anchor.digest_v1()
        {
            return Err(PairError::Source);
        }
        let receipt_digest = self.source_receipt.digest_v1();
        for member in &self.members {
            if self.proof.expiry_slot != Some(member.authorization.expiry_slot)
                || member.handle.expiry_slot != member.authorization.expiry_slot
            {
                return Err(PairError::Proof);
            }
            let occurrence = &member.source_occurrence;
            if occurrence.validate().is_err()
                || occurrence.source_tx_index != self.source_receipt.source_tx_index
                || occurrence.source_tx_commitment != self.source_receipt.source_tx_commitment
                || occurrence.source_success_receipt_digest != receipt_digest
            {
                return Err(PairError::Source);
            }
            if member.authorization.nonce.validate().is_err() {
                return Err(PairError::Nonce);
            }
        }
        if first.authorization.nonce == second.authorization.nonce {
            return Err(PairError::Nonce);
        }
        // With the anchor and source transaction fixed, the transcript and
        // delta identify the physical transfer independently of its claim.
        let a = first.source_occurrence;
        let b = second.source_occurrence;
        let same_transfer =
            (a.transcript_index, a.delta_index) == (b.transcript_index, b.delta_index);
        if same_transfer || a.pair_ordinal == b.pair_ordinal {
            return Err(PairError::Occurrence);
        }
        Ok(())
    }

    /// Restore the two full spend records in invocation order. Only one extra
    /// copy of each shared byte buffer is needed for the two owned records.
    ///
    /// # Errors
    /// Rechecks the structural constraints on decoded input before duplicating
    /// the shared data. Reports local allocation failure separately.
    pub fn into_spends(self) -> Result<[AxtAnchoredSpendV1; 2], PairError> {
        self.check()?;
        let [first, second] = self.members;
        let expand =
            |member: AxtAnchoredSpendMemberV1, proof, source_evidence| AxtAnchoredSpendV1 {
                draft: AxtAnchoredSpendDraftV1 {
                    handle: member.handle,
                    intent: member.intent,
                    proof: Some(proof),
                    amount: member.amount,
                    amount_commitment: member.amount_commitment,
                    source_receipt: self.source_receipt,
                    source_occurrence: member.source_occurrence,
                },
                authorization: member.authorization,
                source_evidence,
            };
        let proof = ProofBlob {
            payload: copy_bytes(&self.proof.payload)?,
            expiry_slot: self.proof.expiry_slot,
        };
        Ok([
            expand(first, proof, copy_bytes(&self.source_evidence)?),
            expand(second, self.proof, self.source_evidence),
        ])
    }
}

#[cfg(test)]
mod tests;
