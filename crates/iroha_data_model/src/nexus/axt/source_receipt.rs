//! Native ordinary-write commitment for a successful AXT source execution.

use iroha_crypto::Hash;

use super::{AxtSourceSuccessReceiptV1, MAX_AXT_FINALIZED_TRANSACTIONS_V1};
use crate::{
    block::consensus::ExecWitness, execution_witness::ExecutionWitnessKeyTagV1,
    sumeragi_amx::AmxWriteProofV1,
};

// The finalized anchor is computed only after this write has entered the
// certified result. Its digest is bound separately by the signed spend.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::axt::AxtSourceReceiptCoreV1")]
struct AxtSourceReceiptCoreV1 {
    source_tx_commitment: [u8; 32],
    source_tx_index: u32,
    post_transaction_state_root: [u8; 32],
    effect_set_digest: [u8; 32],
}

fn receipt_key(index: u32) -> Vec<u8> {
    let mut key = Vec::with_capacity(6);
    key.extend_from_slice(&[ExecutionWitnessKeyTagV1::AxtSourceReceipt as u8, 1]);
    key.extend_from_slice(&index.to_le_bytes());
    key
}

/// Encode the ordinary write for one successful Network input. The executor
/// supplies the original execution-call commitment, intermediate State root
/// and complete ordered effects digest at the point of success.
///
/// Each position has one key in the block. The reserved tag and version
/// cannot start a UTF-8 guest StatePath. The index is little-endian.
/// The value is a canonical Norito frame of the four fixed-width fields.
///
/// # Errors
/// Returns the canonical frame encoding error.
pub fn axt_source_receipt_write_v1(
    source_tx_commitment: [u8; 32],
    source_tx_index: u32,
    post_transaction_state_root: [u8; 32],
    effect_set_digest: [u8; 32],
) -> Result<(Vec<u8>, Vec<u8>), norito::Error> {
    let value = norito::encode_canonical(&AxtSourceReceiptCoreV1 {
        source_tx_commitment,
        source_tx_index,
        post_transaction_state_root,
        effect_set_digest,
    })?;
    Ok((receipt_key(source_tx_index), value))
}

/// Extract one receipt and its complete, leaf-first path from the original
/// ordinary writes. The caller supplies the separately finalized anchor digest.
/// Charge every write's raw key and value bytes before building the tree.
///
/// Returns `None` on excess work, missing or ambiguous input position, or
/// malformed receipt. This producer grants no authority. Check the opening
/// against the independently authenticated ordinary write root at admission.
#[must_use]
pub fn axt_source_receipt_opening_v1(
    witness: &ExecWitness,
    finalized_anchor_digest: [u8; 32],
    source_tx_index: u32,
    max_ordinary_writes: usize,
    mut max_ordinary_write_bytes: usize,
) -> Option<(AxtSourceSuccessReceiptV1, [[u8; 32]; 256])> {
    if source_tx_index as usize >= MAX_AXT_FINALIZED_TRANSACTIONS_V1
        || witness.writes.len() > max_ordinary_writes
    {
        return None;
    }
    let key = receipt_key(source_tx_index);
    let mut original = None;
    for write in &witness.writes {
        max_ordinary_write_bytes = max_ordinary_write_bytes
            .checked_sub(write.key.len())?
            .checked_sub(write.value.len())?;
        if write.key == key && original.replace(write.value.as_slice()).is_some() {
            return None;
        }
    }
    // All fields are fixed width. Bound even a malformed frame before decoding.
    let value = original.filter(|frame| frame.len() <= 1024)?;
    let core: AxtSourceReceiptCoreV1 = norito::decode_canonical(value).ok()?;
    if core.source_tx_index != source_tx_index
        || core.source_tx_commitment == [0; 32]
        || core.post_transaction_state_root == [0; 32]
        || core.effect_set_digest == [0; 32]
    {
        return None;
    }
    let writes = witness
        .writes
        .iter()
        .map(|kv| (kv.key.as_slice(), kv.value.as_slice()));
    let (proof, _) = AmxWriteProofV1::from_writes(writes, &key).ok()?;
    let mut path = [<[u8; 32]>::from(Hash::new([])); 256];
    let mut siblings = proof.siblings.into_iter();
    for (level, sibling) in path.iter_mut().enumerate() {
        if proof.present[level / 8] & (1 << (level % 8)) != 0 {
            *sibling = siblings.next()?;
        }
    }
    Some((
        AxtSourceSuccessReceiptV1 {
            finalized_anchor_digest,
            source_tx_commitment: core.source_tx_commitment,
            source_tx_index,
            post_transaction_state_root: core.post_transaction_state_root,
            effect_set_digest: core.effect_set_digest,
        },
        path,
    ))
}

/// Check all four execution-owned receipt fields at the authenticated input
/// position. The 256 ordinary-write siblings are in leaf-to-root order.
///
/// The caller must authenticate the certified ordinary write root, successful
/// execution and call at this position, and compare the signed receipt's
/// `finalized_anchor_digest` to that same source anchor.
#[must_use]
pub fn verify_axt_source_receipt_opening_v1(
    receipt: &AxtSourceSuccessReceiptV1,
    expected_source_tx_index: u32,
    ordinary_writes_root: Hash,
    siblings: &[[u8; 32]; 256],
) -> bool {
    if receipt.source_tx_index != expected_source_tx_index
        || expected_source_tx_index as usize >= MAX_AXT_FINALIZED_TRANSACTIONS_V1
        || receipt.source_tx_commitment == [0; 32]
        || receipt.post_transaction_state_root == [0; 32]
        || receipt.effect_set_digest == [0; 32]
    {
        return false;
    }
    let Ok((key, value)) = axt_source_receipt_write_v1(
        receipt.source_tx_commitment,
        expected_source_tx_index,
        receipt.post_transaction_state_root,
        receipt.effect_set_digest,
    ) else {
        return false;
    };
    // Every level is explicit, including empty subtrees. The native verifier
    // checks each chain hash marker before folding the path.
    let proof = AmxWriteProofV1 {
        present: [0xff; 32],
        siblings: siblings.to_vec(),
    };
    proof
        .root(&key, &value)
        .is_ok_and(|root| root == ordinary_writes_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{block::consensus::ExecKv, sumeragi_amx::write_set_root};

    fn receipt() -> AxtSourceSuccessReceiptV1 {
        AxtSourceSuccessReceiptV1 {
            finalized_anchor_digest: [1; 32],
            source_tx_commitment: [2; 32],
            source_tx_index: 0x1234,
            post_transaction_state_root: [3; 32],
            effect_set_digest: [4; 32],
        }
    }

    fn write(receipt: &AxtSourceSuccessReceiptV1) -> (Vec<u8>, Vec<u8>) {
        axt_source_receipt_write_v1(
            receipt.source_tx_commitment,
            receipt.source_tx_index,
            receipt.post_transaction_state_root,
            receipt.effect_set_digest,
        )
        .unwrap()
    }

    #[test]
    fn witness_has_one_reserved_key_per_position_and_a_canonical_pre_finality_value() {
        let receipt = receipt();
        let (key, value) = write(&receipt);
        assert_eq!(key, [0xde, 1, 0x34, 0x12, 0, 0]);
        assert!(std::str::from_utf8(&key).is_err());
        let core: AxtSourceReceiptCoreV1 = norito::decode_canonical(&value).unwrap();
        assert_eq!(core.source_tx_commitment, receipt.source_tx_commitment);
        assert_eq!(core.source_tx_index, receipt.source_tx_index);
        assert_eq!(
            core.post_transaction_state_root,
            receipt.post_transaction_state_root
        );
        assert_eq!(core.effect_set_digest, receipt.effect_set_digest);
        assert_eq!(norito::encode_canonical(&core).unwrap(), value);
        let mut changed = receipt;
        changed.finalized_anchor_digest[0] ^= 1;
        assert_ne!(changed.digest_v1(), receipt.digest_v1());
        assert_eq!(write(&changed), (key.clone(), value));
        changed.source_tx_index += 1;
        assert_ne!(write(&changed).0, key);
    }

    #[test]
    fn receipt_opens_only_at_its_exact_native_write_position_and_root() {
        let receipt = receipt();
        let index = receipt.source_tx_index;
        let (key, value) = write(&receipt);
        let (other_key, other_value) = write(&AxtSourceSuccessReceiptV1 {
            source_tx_index: index + 1,
            ..receipt
        });
        let writes = [
            (key.as_slice(), value.as_slice()),
            (other_key.as_slice(), other_value.as_slice()),
        ];
        let root = write_set_root(writes).unwrap();
        let bytes = key.len() + value.len() + other_key.len() + other_value.len();
        let mut witness = ExecWitness {
            writes: vec![
                ExecKv { key, value },
                ExecKv {
                    key: other_key,
                    value: other_value,
                },
            ],
            ..ExecWitness::default()
        };
        let open = |witness: &ExecWitness, count, bytes| {
            axt_source_receipt_opening_v1(
                witness,
                receipt.finalized_anchor_digest,
                index,
                count,
                bytes,
            )
        };
        let (original, siblings) = open(&witness, 2, bytes).unwrap();
        assert_eq!(original, receipt);
        assert!(open(&witness, 1, bytes).is_none());
        assert!(open(&witness, 2, bytes - 1).is_none());
        witness.writes.push(witness.writes[0].clone());
        assert!(open(&witness, 3, bytes * 2).is_none());
        witness.writes.pop();
        witness.writes[0].value = witness.writes[1].value.clone();
        assert!(open(&witness, 2, bytes * 2).is_none());
        witness.writes[0].value = vec![0; 1_025];
        assert!(open(&witness, 2, bytes + 1_025).is_none());
        witness.writes.remove(0);
        assert!(open(&witness, 2, bytes).is_none());
        assert!(verify_axt_source_receipt_opening_v1(
            &receipt, index, root, &siblings
        ));
        assert!(!verify_axt_source_receipt_opening_v1(
            &receipt,
            index + 1,
            root,
            &siblings
        ));
        assert!(!verify_axt_source_receipt_opening_v1(
            &receipt,
            index,
            Hash::new(b"other"),
            &siblings
        ));
        for field in 0..4 {
            let mut wrong = receipt;
            match field {
                0 => wrong.source_tx_commitment[0] ^= 1,
                1 => wrong.source_tx_index -= 1,
                2 => wrong.post_transaction_state_root[0] ^= 1,
                _ => wrong.effect_set_digest[0] ^= 1,
            }
            assert!(!verify_axt_source_receipt_opening_v1(
                &wrong,
                wrong.source_tx_index,
                root,
                &siblings
            ));
        }
        for level in [0, 128, 255] {
            let mut wrong = siblings;
            wrong[level] = Hash::new(b"other sibling").into();
            assert!(!verify_axt_source_receipt_opening_v1(
                &receipt, index, root, &wrong
            ));
            wrong[level] = [0; 32];
            assert!(!verify_axt_source_receipt_opening_v1(
                &receipt, index, root, &wrong
            ));
        }
    }

    #[test]
    fn matching_leaf_cannot_admit_an_invalid_receipt() {
        let siblings = [<[u8; 32]>::from(Hash::new([])); 256];
        for field in 0..4 {
            let mut invalid = receipt();
            match field {
                0 => invalid.source_tx_commitment = [0; 32],
                1 => invalid.source_tx_index = MAX_AXT_FINALIZED_TRANSACTIONS_V1 as u32,
                2 => invalid.post_transaction_state_root = [0; 32],
                _ => invalid.effect_set_digest = [0; 32],
            }
            let (key, value) = write(&invalid);
            let root = write_set_root([(key.as_slice(), value.as_slice())]).unwrap();
            assert!(!verify_axt_source_receipt_opening_v1(
                &invalid,
                invalid.source_tx_index,
                root,
                &siblings
            ));
        }
    }
}
