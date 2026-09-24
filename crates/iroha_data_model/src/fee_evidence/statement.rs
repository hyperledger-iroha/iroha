//! Current authenticated wallet heads and immutable, descending receipt pages.
use super::*;
use crate::{
    account::AccountId,
    validation_fee::{
        RetailFeeReceiptHeadV1, retail_fee_receipt_chain_hash_v1,
        retail_fee_receipt_head_state_key_v1,
    },
};

/// Maximum immutable receipts in a private history page.
pub const MAX_RETAIL_FEE_RECEIPT_PAGE_COUNT_V1: usize = 100;
/// Maximum canonical receipt history page bytes.
pub const MAX_RETAIL_FEE_RECEIPT_PAGE_BYTES_V1: usize = 1024 * 1024;

/// Canonical execution-witness-compatible leaf for an authenticated current head.
pub fn retail_fee_head_leaf_hash_v1(head: &RetailFeeReceiptHeadV1) -> Result<Hash, String> {
    let key = retail_fee_receipt_head_state_key_v1(&head.wallet_id)?;
    let mut bytes = vec![0];
    bytes.extend_from_slice(Hash::new(key.as_ref().as_bytes()).as_ref());
    bytes.extend_from_slice(
        Hash::new(norito::encode_canonical(head).map_err(|e| e.to_string())?).as_ref(),
    );
    Ok(Hash::new(bytes))
}
/// Canonical sparse key path of the original wallet identity.
pub fn retail_fee_head_path_v1(wallet: &AccountId) -> Result<[u8; 32], String> {
    Ok(Hash::new(
        retail_fee_receipt_head_state_key_v1(wallet)?
            .as_ref()
            .as_bytes(),
    )
    .into())
}
/// Canonical binary node hash, shared by compressed storage and proof verification.
pub fn retail_fee_head_node_hash_v1(left: Hash, right: Hash) -> Hash {
    fee_ordinary_smt_node_hash(left, right)
}

/// Independently retained position in one wallet's immutable receipt hash chain.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::fee_evidence::RetailFeeReceiptCursorV1")]
pub struct RetailFeeReceiptCursorV1 {
    /// Original wallet identity, unchanged through account recovery.
    pub wallet_id: AccountId,
    /// Next descending receipt sequence; zero means the beginning is reached.
    pub next_sequence: u64,
    /// Hash of that exact next receipt; absent exactly at sequence zero.
    pub next_receipt_hash: Option<[u8; 32]>,
}
/// Current wallet head authenticated under one independently pinned finality checkpoint.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::fee_evidence::RetailFeeCurrentHeadProofV1")]
pub struct RetailFeeCurrentHeadProofV1 {
    /// Native D8 inclusion under the checkpoint's ordinary-write root.
    pub snapshot_witness: FeeEvidenceWitnessProofV1,
    /// Exact current cumulative wallet cursor, including recovered account identity.
    pub head: RetailFeeReceiptHeadV1,
    /// Exactly 256 sparse siblings, leaf to root; unrelated wallets stay private.
    pub head_siblings: Vec<Hash>,
}
impl RetailFeeCurrentHeadProofV1 {
    /// Verify against independent native finality and obtain the first history cursor.
    pub fn verify(
        &self,
        ordinary_root: Hash,
        wallet: &AccountId,
        requested_account: &AccountId,
        height: u64,
    ) -> Result<RetailFeeReceiptCursorV1, String> {
        let snapshot = self.snapshot_witness.commitment()?;
        if snapshot.evaluated_height != height
            || !self.snapshot_witness.verify(ordinary_root)
            || self.head_siblings.len() != 256
            || &self.head.wallet_id != wallet
            || &self.head.current_account_id != requested_account
            || self.head.updated_at_height > height
            || self.head.updated_at_height == 0
            || (self.head.sequence == 0) != self.head.last_receipt_hash.is_none()
        {
            return Err(
                "current wallet head is not bound to the requested identity and checkpoint".into(),
            );
        }
        let path = retail_fee_head_path_v1(wallet)?;
        let mut current = retail_fee_head_leaf_hash_v1(&self.head)?;
        for (level, sibling) in self.head_siblings.iter().copied().enumerate() {
            let index = 255 - level;
            current = if path[index / 8] & (1 << (index % 8)) != 0 {
                retail_fee_head_node_hash_v1(sibling, current)
            } else {
                retail_fee_head_node_hash_v1(current, sibling)
            };
        }
        if current != snapshot.account_heads_root {
            return Err("current wallet head proof differs from finalized cumulative root; retry checkpoint".into());
        }
        Ok(RetailFeeReceiptCursorV1 {
            wallet_id: wallet.clone(),
            next_sequence: self.head.sequence,
            next_receipt_hash: self.head.last_receipt_hash,
        })
    }
}
/// A bounded private descending page; no new head or finality is needed between pages.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::fee_evidence::RetailFeeReceiptPageV1")]
pub struct RetailFeeReceiptPageV1 {
    /// Exact immutable wallet receipts in descending sequence order.
    pub receipts: Vec<RetailFeeReceiptV1>,
}
impl RetailFeeReceiptPageV1 {
    /// Verify every receipt against a cursor derived from a verified head or page.
    /// Never trust a cursor supplied solely by an unverified history response.
    pub fn verify(
        &self,
        cursor: &RetailFeeReceiptCursorV1,
    ) -> Result<RetailFeeReceiptCursorV1, String> {
        if (cursor.next_sequence == 0) != cursor.next_receipt_hash.is_none()
            || self.receipts.len() > MAX_RETAIL_FEE_RECEIPT_PAGE_COUNT_V1
            || norito::to_bytes(self).map_err(|e| e.to_string())?.len()
                > MAX_RETAIL_FEE_RECEIPT_PAGE_BYTES_V1
            || (cursor.next_sequence > 0 && self.receipts.is_empty())
        {
            return Err(
                "receipt page is empty, oversized, or has an incoherent trusted cursor".into(),
            );
        }
        let mut next = cursor.clone();
        for receipt in &self.receipts {
            if receipt.wallet_id != next.wallet_id
                || receipt.sequence != next.next_sequence
                || receipt.sequence == 0
                || Some(retail_fee_receipt_chain_hash_v1(receipt)?) != next.next_receipt_hash
                || receipt.collected_minor.checked_add(receipt.waived_minor)
                    != Some(receipt.scheduled_minor)
                || (receipt.sequence == 1) != receipt.previous_receipt_hash.is_none()
            {
                return Err(
                    "receipt page breaks the wallet's authenticated descending chain".into(),
                );
            }
            next.next_sequence -= 1;
            next.next_receipt_hash = receipt.previous_receipt_hash;
        }
        Ok(next)
    }
}

pub(super) fn verify_finality_headers<'a>(
    blocks: impl IntoIterator<
        Item = (
            &'a crate::block::BlockHeader,
            &'a crate::block::consensus_v2::finality::V2FinalityArtifact,
        ),
    >,
    anchor: &FeeEvidenceTrustAnchorV1,
) -> Result<(), String> {
    let blocks = blocks.into_iter().collect::<Vec<_>>();
    if anchor.opening_height == 0
        || anchor.closing_height <= anchor.opening_height
        || blocks.len() > 65_536
        || blocks.len() as u64 != anchor.closing_height - anchor.opening_height + 1
    {
        return Err("native finality window is incomplete or unbounded".into());
    }
    let opening = blocks.first().ok_or("missing opening block")?.1;
    let closing = blocks.last().ok_or("missing closing block")?.1;
    if opening.block_hash != anchor.opening_block_hash
        || closing.block_hash != anchor.closing_block_hash
        || closing.context_id() != anchor.closing_context_id
    {
        return Err("native finality checkpoints differ from independent trust".into());
    }
    for (index, (header, finality)) in blocks.iter().enumerate() {
        if finality.height != anchor.opening_height + index as u64
            || finality.height_context.network_id != anchor.network_id
        {
            return Err("native finality network or height mismatch".into());
        }
        finality
            .verify()
            .map_err(|e| format!("native finality certificate: {e}"))?;
        finality
            .validate_for_header(header)
            .map_err(|e| format!("native finality header: {e}"))?;
        if index > 0 {
            let (previous_header, previous) = blocks[index - 1];
            let parent = finality
                .height_context
                .parent_commit_qc
                .as_ref()
                .ok_or("native window has no parent decision proof")?;
            let qc = &previous.commit_qc;
            if header.prev_block_hash() != Some(previous.block_hash)
                || header.creation_time() < previous_header.creation_time()
                || parent.round.context_id != previous.context_id()
                || parent.round.height != qc.round.height
                || parent.phase != qc.phase
                || parent.subject != qc.subject
                || parent.execution_commitment != qc.execution_commitment
            {
                return Err("native window breaks authenticated parent finality".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_fee_private_pages_verify_descending_history_recovery_and_saved_cursors() {
        let record = super::super::tests::receipt(12, "p");
        let FeeEvidencePayloadV1::RetailReceipt(mut first) = record.payload else {
            unreachable!()
        };
        first.sequence = 1;
        first.previous_receipt_hash = None;
        let mut second = first.clone();
        second.sequence = 2;
        second.recorded_at_height = 900_000;
        second.account_id = AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![91; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        second.previous_receipt_hash = Some(retail_fee_receipt_chain_hash_v1(&first).unwrap());
        let closing = RetailFeeReceiptCursorV1 {
            wallet_id: first.wallet_id.clone(),
            next_sequence: 2,
            next_receipt_hash: Some(retail_fee_receipt_chain_hash_v1(&second).unwrap()),
        };
        let page = RetailFeeReceiptPageV1 {
            receipts: vec![second.clone()],
        };
        let next = page.verify(&closing).unwrap();
        assert_eq!(next.next_sequence, 1);
        assert_eq!(next.next_receipt_hash, second.previous_receipt_hash);
        let last = RetailFeeReceiptPageV1 {
            receipts: vec![first.clone()],
        }
        .verify(&next)
        .unwrap();
        assert_eq!(last.next_sequence, 0);
        assert_eq!(last.next_receipt_hash, None);
        assert!(
            RetailFeeReceiptPageV1 {
                receipts: vec![first.clone()]
            }
            .verify(&closing)
            .is_err(),
            "omitted recent receipt"
        );
        assert!(
            RetailFeeReceiptPageV1 {
                receipts: vec![second.clone(), second.clone()]
            }
            .verify(&closing)
            .is_err(),
            "replayed receipt"
        );
        let mut corrupt = second;
        corrupt.collected_minor += 1;
        assert!(
            RetailFeeReceiptPageV1 {
                receipts: vec![corrupt]
            }
            .verify(&closing)
            .is_err()
        );
        assert!(
            RetailFeeReceiptPageV1 { receipts: vec![] }
                .verify(&closing)
                .is_err(),
            "empty page cannot claim completeness"
        );
        assert!(
            RetailFeeReceiptPageV1 {
                receipts: vec![first; 101]
            }
            .verify(&next)
            .is_err(),
            "bounded page"
        );
    }
}
