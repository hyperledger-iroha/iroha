//! Complete portable V2 accounting verification, including genuine native multisig originals.
use iroha_data_model::{
    fee_evidence::FeeEvidenceTrustAnchorV1,
    institutional_fee_evidence::{FeeEvidenceWindowProofV2, InstitutionalFeeEvidenceRecordV1},
};

/// Verified exact window borrowed from the immutable original input and independent anchor.
/// No deserializer or public constructor exists; raw JSON cannot mint accounting authority.
#[derive(Debug, Clone, Copy)]
pub struct VerifiedFeeEvidenceWindowV2<'a> {
    proof: &'a FeeEvidenceWindowProofV2,
    anchor: &'a FeeEvidenceTrustAnchorV1,
}
impl<'a> VerifiedFeeEvidenceWindowV2<'a> {
    /// Original proof whose complete native records and conservation were verified.
    #[must_use]
    pub fn proof(&self) -> &'a FeeEvidenceWindowProofV2 {
        self.proof
    }
    /// Independently supplied exact opening/closing trust, never extracted from the proof.
    #[must_use]
    pub fn anchor(&self) -> &'a FeeEvidenceTrustAnchorV1 {
        self.anchor
    }
    /// Exact new institutional originals inside the accounting flow interval.
    /// Opening-block records are opening stock, never newly credited flows.
    pub fn institutional_records(
        &self,
    ) -> impl Iterator<Item = &'a InstitutionalFeeEvidenceRecordV1> {
        self.proof
            .institutional
            .iter()
            .skip(1)
            .flat_map(|cut| &cut.accounting.records)
    }
}

/// Authenticate a complete V2 accounting window and all original distinct-party quorums.
/// # Errors
/// Any finality, original spec, exact principal/fee/receipt, pricing, completeness or custody mismatch.
pub fn verify_window<'a>(
    proof: &'a FeeEvidenceWindowProofV2,
    anchor: &'a FeeEvidenceTrustAnchorV1,
) -> Result<VerifiedFeeEvidenceWindowV2<'a>, String> {
    proof.verify_certified_corpus(anchor)?;
    for record in proof
        .institutional
        .iter()
        .flat_map(|cut| &cut.accounting.records)
    {
        validate_original_quorum(record)?;
    }
    Ok(VerifiedFeeEvidenceWindowV2 { proof, anchor })
}

/// Check only original native controller, TTL and distinct-party quorum structure.
/// This grants no finality or collection authority; consumers use the opaque window verifier.
/// # Errors
/// Noncanonical native spec, unknown actors, unilateral maker or missing execution quorum.
pub fn validate_original_quorum(record: &InstitutionalFeeEvidenceRecordV1) -> Result<(), String> {
    record.validate()?;
    let original = &record.proposal;
    let spec = crate::institutional_payment_quote::registered_spec(
        &original.terms.account_id,
        &original.original_multisig_spec,
    )?;
    if norito::encode_canonical(&spec).map_err(|e| e.to_string())?
        != original.original_multisig_spec
        || original
            .proposed_at_ms
            .checked_add(spec.transaction_ttl_ms.get())
            != Some(original.proposal_expires_at_ms)
    {
        return Err(
            "institutional receipt differs from canonical original spec or proposal deadline"
                .into(),
        );
    }
    let maker = *spec
        .signatories
        .get(&original.proposer)
        .ok_or("original maker is absent from retained spec")?;
    let mut weight = 0u32;
    for actor in &original.approvals {
        weight = weight
            .checked_add(u32::from(
                *spec
                    .signatories
                    .get(actor)
                    .ok_or("original checker is absent from retained spec")?,
            ))
            .ok_or("original quorum weight overflow")?;
    }
    if u16::from(maker) >= spec.quorum.get()
        || original.approvals.len() < 2
        || weight < u32::from(spec.quorum.get())
    {
        return Err("institutional receipt lacks original distinct-party execution quorum".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "institutional_fee_evidence_tests.rs"]
mod tests;
