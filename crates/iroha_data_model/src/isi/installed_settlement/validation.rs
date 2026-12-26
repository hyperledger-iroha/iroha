//! Public checks for the installed, BLS-only settlement receipt.

use std::collections::BTreeSet;

use super::*;
use crate::privacy::{
    PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1, PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_MAGIC_V1,
    PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_NONCE_BYTES_V1,
};
use MigrationError::{BindingMismatch, InvalidEvidence, InvalidSignature};
use current::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_INPUT_SLOTS_V1,
    PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1, PrivateSettlementBlsSignatureV1,
    PrivateSettlementCommitteeAuthorityV1, PrivateSettlementCommitteeSuiteV1,
    PrivateSettlementPhaseV1, PrivateSettlementQuorumSignatureV1,
    validate_private_settlement_authority_cryptography_v1,
};

fn reserved() -> Hash {
    Hash::prehashed([0; Hash::LENGTH])
}

// The installed delta and its digest are unchanged. Its ciphertext contract is
// fixed at IPNE, including the explicit nonce and nonzero ciphertext body.
fn validate_delta(delta: &PrivateSettlementDeltaV1) -> Result<(), MigrationError> {
    if delta.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || delta.pool_id.is_zero()
        || delta.anchor_root.is_zero()
        || delta.anchor_epoch == 0
        || delta.audit_key_epoch == 0
        || [
            delta.bundle_id,
            delta.route.lane_incarnation,
            delta.asset_binding_commitment,
            delta.statement_digest,
            delta.proof_digest,
            delta.capsule_digest,
            delta.audit_policy_digest,
        ]
        .contains(&reserved())
        || delta.nullifiers.len() != PRIVATE_SETTLEMENT_INPUT_SLOTS_V1
        || delta.output_commitments.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
        || delta.encrypted_outputs.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
        || delta.nullifiers.iter().any(|item| item.is_zero())
        || delta.nullifiers.iter().collect::<BTreeSet<_>>().len()
            != PRIVATE_SETTLEMENT_INPUT_SLOTS_V1
        || delta
            .output_commitments
            .iter()
            .collect::<BTreeSet<_>>()
            .len()
            != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
    {
        return Err(InvalidEvidence);
    }
    let nonce_end = 4 + PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_NONCE_BYTES_V1;
    for (output, commitment) in delta
        .encrypted_outputs
        .iter()
        .zip(&delta.output_commitments)
    {
        let bytes = &output.ciphertext;
        if commitment.is_zero()
            || output.commitment != *commitment
            || output.recipient.is_zero()
            || output.ephemeral_public_key.is_zero()
            || bytes.len() != PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1
            || bytes[..4] != PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_MAGIC_V1
            || bytes[4..nonce_end].iter().all(|byte| *byte == 0)
            || bytes[nonce_end..].iter().all(|byte| *byte == 0)
        {
            return Err(InvalidEvidence);
        }
    }
    Ok(())
}

impl PrivateSettlementPhaseCertificateV1 {
    // Local projection for the shared digest and signature checks only. Never
    // publish a successor certificate over an installed output.
    fn projection(&self) -> Result<current::PrivateSettlementPhaseCertificateV1, MigrationError> {
        let signature = PrivateSettlementBlsSignatureV1::try_from_slice(&self.aggregate_signature)
            .map_err(|_| InvalidSignature)?;
        let certificate = current::PrivateSettlementPhaseCertificateV1 {
            body: self.body,
            authority_catalog_index: self.authority_catalog_index,
            signers_bitmap: self.signers_bitmap,
            quorum_signature: PrivateSettlementQuorumSignatureV1::BlsNormal(signature),
        };
        certificate.validate_shape().map_err(|_| InvalidSignature)?;
        Ok(certificate)
    }

    fn verify(
        &self,
        expected: &PrivateSettlementPhaseBodyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<(), MigrationError> {
        if self.authority_catalog_index != expected.leg_ordinal || self.body != *expected {
            return Err(BindingMismatch);
        }
        let certificate = self.projection()?;
        let preimage = self
            .body
            .signature_preimage()
            .map_err(|_| InvalidEvidence)?;
        authority
            .verify_quorum_signature(
                &certificate.quorum_signature,
                self.signers_bitmap,
                &preimage,
            )
            .map_err(|_| InvalidSignature)
    }
}

impl PrivateSettlementReceiptV1 {
    // The installed and current digest cover exactly the manifest, catalog,
    // deltas and ordered (catalog index, Prepare body) pairs. The bitmap and
    // signature encoding are excluded from this digest in both definitions.
    pub(super) fn prepared_digest(&self) -> Result<Hash, MigrationError> {
        current::PrivateSettlementPrepareBarrierV1 {
            version: self.version,
            manifest: self.manifest.clone(),
            authority_catalog: self.authority_catalog.clone(),
            deltas: self.legs.iter().map(|leg| leg.delta.clone()).collect(),
            prepare_certificates: self
                .legs
                .iter()
                .map(|leg| leg.prepare.projection())
                .collect::<Result<_, _>>()?,
            prepared_bundle_digest: reserved(),
        }
        .computed_prepared_bundle_digest()
        .map_err(|_| InvalidEvidence)
    }

    pub(super) fn validate_evidence(&self) -> Result<(), MigrationError> {
        if self.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            || self.finalized_height < self.manifest.authority_context_height
            || self.finalized_height > self.manifest.expiry_height
            || self.legs.len() != self.manifest.legs.len()
        {
            return Err(InvalidEvidence);
        }
        self.authority_catalog
            .validate_for_manifest(&self.manifest)
            .map_err(|_| InvalidEvidence)?;
        let mut recipients = BTreeSet::new();
        let mut account_batch = None;
        for (leg, intent) in self.legs.iter().zip(&self.manifest.legs) {
            let delta = &leg.delta;
            validate_delta(delta)?;
            if delta
                .encrypted_outputs
                .iter()
                .any(|output| !recipients.insert(output.recipient))
                || account_batch
                    .replace(delta.account_batch_digest)
                    .is_some_and(|digest| digest != delta.account_batch_digest)
                || delta.account_batch_digest == Some(reserved())
                || delta.bundle_id != self.manifest.bundle_id
                || delta.leg_ordinal != intent.ordinal
                || delta.route != intent.route
                || delta.pool_id != intent.pool_id
                || delta.asset_binding_commitment != intent.asset_binding_commitment
                || delta.audit_policy_digest != intent.audit_policy_digest
                || delta.digest().map_err(|_| InvalidEvidence)? != intent.delta_digest
            {
                return Err(BindingMismatch);
            }
        }
        let prepared_bundle_digest = self.prepared_digest()?;
        let manifest_digest = self
            .manifest
            .manifest_digest()
            .map_err(|_| InvalidEvidence)?;
        for (index, (leg, intent)) in self.legs.iter().zip(&self.manifest.legs).enumerate() {
            let authority = self
                .authority_catalog
                .authority_for_leg(&self.manifest, index)
                .map_err(|_| InvalidEvidence)?;
            if authority.suite().map_err(|_| InvalidEvidence)?
                != PrivateSettlementCommitteeSuiteV1::BlsNormal
            {
                return Err(InvalidEvidence);
            }
            validate_private_settlement_authority_cryptography_v1(&authority)
                .map_err(|_| InvalidSignature)?;
            let prepare = PrivateSettlementPhaseBodyV1 {
                network_id: self.manifest.network_id,
                bundle_id: self.manifest.bundle_id,
                manifest_digest,
                leg_ordinal: intent.ordinal,
                route: intent.route,
                delta_digest: intent.delta_digest,
                authority_digest: authority.digest().map_err(|_| InvalidEvidence)?,
                prepared_bundle_digest: reserved(),
                phase: PrivateSettlementPhaseV1::Prepare,
                authority_context_height: self.manifest.authority_context_height,
                expiry_height: self.manifest.expiry_height,
            };
            leg.prepare.verify(&prepare, &authority)?;
            leg.commit.verify(
                &PrivateSettlementPhaseBodyV1 {
                    phase: PrivateSettlementPhaseV1::Commit,
                    prepared_bundle_digest,
                    ..prepare
                },
                &authority,
            )?;
        }
        Ok(())
    }
}
