//! Complete selected-service accounting from authenticated historical originals only.
use super::*;
use iroha_data_model::{
    fee_evidence::{
        FeeEvidenceFinalizedBlockV1, FeeEvidenceTrustAnchorV1, FeeEvidenceWindowProofV1,
    },
    institutional_fee_evidence::{
        FeeEvidenceWindowProofV2, InstitutionalFeeEvidenceAtCutV1,
        InstitutionalFeeEvidenceBlockProofV1,
    },
};

fn accounting_from_source(
    source: &OriginalReceiptSource,
    height: u64,
) -> Result<InstitutionalFeeEvidenceBlockProofV1, String> {
    if source.scope != iroha_data_model::sumeragi_finality::CertifiedResultScope::TairaGlobal {
        return Err(
            "institutional accounting is published only by the Universal Global root".into(),
        );
    }
    let (proof, root) =
        crate::receiver_snapshot::institutional_fee_evidence_block_proof_v1(source.witness.get())?;
    let execution = source
        .finality
        .decode_checked(source.scope)
        .map_err(|e| e.to_string())?;
    let snapshot = proof.verify(execution.execution().ordinary_writes_root)?;
    if root != execution.execution().ordinary_writes_root
        || snapshot.evaluated_height != height
        || snapshot.evaluated_timestamp_ms != source.finality.block_header.creation_time_ms
    {
        return Err(
            "institutional accounting differs from its certified original execution".into(),
        );
    }
    Ok(proof)
}

/// Read the complete original institutional corpus at an exact finalized height.
/// The caller must independently authenticate finality before using this detached corpus.
/// # Errors
/// Missing/corrupt original archive, baseline absence or a different certified root/cut.
pub fn institutional_fee_evidence_block_proof(
    view: &impl StateReadOnly,
    height: u64,
) -> Result<InstitutionalFeeEvidenceBlockProofV1, String> {
    accounting_from_source(&original_source(view, height)?, height)
}

/// Export and fully verify an exact bounded V2 accounting window against independent trust.
/// Every cut requires retained new-service evidence. Missing/baseline history is never zero.
/// # Errors
/// Any missing archive, incomplete corpus, wrong native quorum/pricing/cut or conservation failure.
pub fn fee_evidence_window_proof_v2(
    view: &impl StateReadOnly,
    anchor: &FeeEvidenceTrustAnchorV1,
) -> Result<FeeEvidenceWindowProofV2, String> {
    let opening = anchor.opening_height();
    if opening < 2
        || anchor.closing_height <= opening
        || anchor.closing_height - opening
            >= iroha_data_model::sumeragi::finality::NATIVE_FINALITY_MAX_BLOCK_COUNT as u64
    {
        return Err("invalid or unbounded institutional accounting window".into());
    }
    let mut blocks = Vec::new();
    let mut institutional = Vec::new();
    let mut captured_bytes = 0usize;
    for height in opening..=anchor.closing_height {
        let source = original_source(view, height)?;
        let evidence = fee_evidence_from_source(&source, height)?;
        let accounting = accounting_from_source(&source, height)?;
        let (runtime_witness, _) =
            crate::receiver_snapshot::institutional_runtime_selection_witness_proof_v1(
                source.witness.get(),
            )?;
        let (policy_witness, _) =
            crate::receiver_snapshot::validation_fee_policy_witness_proof_v1(source.witness.get())?;
        let registry = evidence.registry().cloned();
        let block = FeeEvidenceFinalizedBlockV1 {
            finality: source.finality,
            evidence,
            policy_witness,
            registry,
        };
        let cut = InstitutionalFeeEvidenceAtCutV1 {
            runtime_witness,
            accounting,
        };
        let block_size = norito::canonical_frame_len(&block).map_err(|e| e.to_string())?;
        let cut_size = norito::canonical_frame_len(&cut).map_err(|e| e.to_string())?;
        captured_bytes = captured_bytes
            .checked_add(block_size)
            .and_then(|n| n.checked_add(cut_size))
            .ok_or("institutional window byte accounting overflow")?;
        if captured_bytes
            > iroha_data_model::institutional_fee_evidence::MAX_FEE_EVIDENCE_WINDOW_BYTES_V2
        {
            return Err("institutional window exceeds the complete export byte ceiling".into());
        }
        blocks.push(block);
        institutional.push(cut);
    }
    let proof = FeeEvidenceWindowProofV2 {
        version: 2,
        base: FeeEvidenceWindowProofV1 { version: 1, blocks },
        institutional,
    };
    iroha_torii_shared::institutional_fee_evidence::verify_window(&proof, anchor)?;
    Ok(proof)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig};
    #[test]
    fn accounting_history_refuses_baseline_missing_and_subquorum_cuts() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(crate::state::World::new(), 1000))
                .unwrap();
        chain.commit(Vec::new());
        assert!(super::super::original_source(&chain.state().view(), 2).is_ok());
        assert!(
            institutional_fee_evidence_block_proof(&chain.state().view(), 2).is_err(),
            "baseline is not an authenticated empty institutional service"
        );
        assert!(
            institutional_fee_evidence_block_proof(&chain.state().view(), 3).is_err(),
            "missing original is never zero"
        );
        chain.commit(Vec::new());
        chain.corrupt_local_quorum_for_test(3, Signers::BelowQuorum);
        assert!(institutional_fee_evidence_block_proof(&chain.state().view(), 3).is_err());
    }
}
