//! Authenticated provisional restricted-DA availability shares.
//!
//! A node retains its committee key (BLS-normal or ML-DSA-65) behind
//! [`PrivateSettlementAvailabilitySignerV1`]. The only signing operation takes
//! a verified upload that admission minted after native proof verification,
//! first commits its exact encrypted leg material through the owner-only
//! sidecar store, then signs the one body derived from those immutable bytes.

#[cfg(test)]
use super::sidecar_store::verify_private_settlement_availability_certificate_v1;
use super::{
    protocol::validate_authority_cryptography_v1,
    sidecar_store::{
        PrivateSettlementSidecarStoreErrorV1, PrivateSettlementSidecarStoreOutcomeV1,
        PrivateSettlementVerifiedProvisionalUploadV1,
    },
};
use iroha_crypto::KeyPair;
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
    PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1,
    PrivateSettlementAuditApprovalAcknowledgementAttestationV1,
    PrivateSettlementAuditorViewAttestationBodyV1, PrivateSettlementAuditorViewAttestationV1,
    PrivateSettlementAvailabilityShareV1, PrivateSettlementCommitteeAuthorityV1,
    PrivateSettlementCommitteeSuiteV1, PrivateSettlementMemberSignatureV1,
    PrivateSettlementProvisionalLegMaterialV1, PrivateSettlementSidecarAvailabilityBodyV1,
};
#[cfg(test)]
use iroha_data_model::nexus::{
    PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PrivateSettlementQuorumSignatureV1,
    PrivateSettlementSidecarAvailabilityV1,
};
use iroha_model_base::peer::PeerId;
#[cfg(test)]
use std::collections::BTreeMap;
use std::fmt;
use thiserror::Error;

/// Redacted failure from provisional availability signing or aggregation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementAvailabilityErrorV1 {
    /// The configured runtime key is not a BLS-normal or ML-DSA-65 committee key.
    #[error("private-settlement availability signer is invalid")]
    InvalidSigner,
    /// The signer, authority, body, or signature differs from the exact request.
    #[error("private-settlement availability share is invalid")]
    InvalidShare,
    /// The share set is not exactly three distinct members of the four-validator roster.
    #[error("private-settlement availability quorum is invalid")]
    InvalidQuorum,
    /// Exact provisional material could not be made durable.
    #[error("private-settlement availability storage failed")]
    Storage,
    /// Admission failed before writing or signing. This includes quota and
    /// capacity refusals, conflicting or pending uploads, a failed entitlement
    /// recheck and a retry whose durable record was pruned before publication.
    #[error("private-settlement availability admission was refused")]
    AdmissionRefused(PrivateSettlementSidecarStoreErrorV1),
}

impl From<PrivateSettlementSidecarStoreErrorV1> for PrivateSettlementAvailabilityErrorV1 {
    fn from(error: PrivateSettlementSidecarStoreErrorV1) -> Self {
        use PrivateSettlementSidecarStoreErrorV1 as StoreError;

        // Classify every publication outcome explicitly so a new refusal
        // cannot silently become a generic storage failure at the API.
        match error {
            StoreError::SponsorQuotaExceeded
            | StoreError::CapacityExceeded
            | StoreError::Conflict
            | StoreError::Unavailable
            | StoreError::AdmissionPending => Self::AdmissionRefused(error),
            StoreError::ConfigurationInvalid
            | StoreError::InvalidSidecar
            | StoreError::VerificationResourceExhausted
            | StoreError::VerificationFault
            | StoreError::NotAdmissible
            | StoreError::InvalidTransition
            | StoreError::StoreAlreadyOpen
            | StoreError::Corrupt
            | StoreError::Backend => Self::Storage,
        }
    }
}

/// Runtime-only bounded signer for provisional restricted-DA material.
#[derive(Clone)]
pub struct PrivateSettlementAvailabilitySignerV1 {
    key_pair: KeyPair,
    peer_id: PeerId,
}

impl fmt::Debug for PrivateSettlementAvailabilitySignerV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementAvailabilitySignerV1")
            .field("peer_id", &self.peer_id)
            .finish_non_exhaustive()
    }
}

impl PrivateSettlementAvailabilitySignerV1 {
    /// Retain one node-owned committee key behind the bounded capability.
    ///
    /// The key signs in its own suite: BLS-normal, or deterministic ML-DSA-65.
    ///
    /// # Errors
    ///
    /// Rejects a key outside the committee suites.
    pub fn new(key_pair: KeyPair) -> Result<Self, PrivateSettlementAvailabilityErrorV1> {
        if PrivateSettlementCommitteeSuiteV1::of_key(key_pair.public_key()).is_none() {
            return Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner);
        }
        let peer_id = PeerId::from(key_pair.public_key().clone());
        Ok(Self { key_pair, peer_id })
    }

    /// Public identity of the retained node key.
    #[must_use]
    pub fn peer_id(&self) -> &PeerId {
        &self.peer_id
    }

    /// Signature suite of the retained key.
    #[must_use]
    pub fn suite(&self) -> PrivateSettlementCommitteeSuiteV1 {
        PrivateSettlementCommitteeSuiteV1::of_key(self.key_pair.public_key())
            .expect("the constructor admits committee suites only")
    }

    fn sign(
        &self,
        preimage: &[u8],
    ) -> Result<PrivateSettlementMemberSignatureV1, PrivateSettlementAvailabilityErrorV1> {
        PrivateSettlementMemberSignatureV1::sign(&self.key_pair, preimage)
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)
    }

    /// Persist one verified upload and only then issue its exact availability share.
    ///
    /// The upload is the value admission mints after the native verifier
    /// accepted its proof; it carries the exact material, the store that
    /// admitted it and the reservation the write consumes, so this method can
    /// write and sign nothing else. The signer must be a member of the
    /// material's four-validator authority. The private key is never returned
    /// or accepted through a request object.
    ///
    /// `recheck` runs last before the write, with the upload's material. The
    /// node passes `recheck_private_settlement_provisional_upload_v1` over a
    /// fresh committed view. The write and share are refused if the bundle
    /// has a receipt or abort, the anchor has left the window, a required
    /// resource has been consumed, or the network mask excludes the leg's
    /// audit class. That function describes the residual window for blocks
    /// committed after the fresh view.
    ///
    /// # Errors
    ///
    /// Rejects invalid/substituted material, a signer outside the roster, a
    /// refusal by `recheck` (as [`PrivateSettlementAvailabilityErrorV1::AdmissionRefused`]),
    /// or a durable-store failure. A refused upload is dropped, which releases
    /// its reservation.
    pub fn persist_and_sign(
        &self,
        upload: PrivateSettlementVerifiedProvisionalUploadV1<'_>,
        recheck: impl FnOnce(
            &PrivateSettlementProvisionalLegMaterialV1,
        ) -> Result<(), PrivateSettlementSidecarStoreErrorV1>,
    ) -> Result<
        (
            PrivateSettlementSidecarStoreOutcomeV1,
            PrivateSettlementAvailabilityShareV1,
        ),
        PrivateSettlementAvailabilityErrorV1,
    > {
        let material = upload.material();
        material
            .validate()
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        validate_authority_cryptography_v1(&material.committee_authority)
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        if !material
            .committee_authority
            .validators
            .iter()
            .any(|validator| validator == &self.peer_id)
        {
            return Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner);
        }

        let body = material.availability_body;
        let authority = material.committee_authority.clone();
        recheck(material).map_err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused)?;
        let outcome = upload.publish()?;
        // This line is deliberately after the fsync-backed store boundary.
        let signature = self.sign(
            &body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )?;
        let share = PrivateSettlementAvailabilityShareV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            body,
            signer: self.peer_id.clone(),
            signature,
        };
        verify_private_settlement_availability_share_v1(&share, &share.body, &authority)?;
        Ok((outcome, share))
    }

    /// Authenticate one exact restricted auditor response with this node's key.
    ///
    /// Unlike availability signing, this operation does not claim a new
    /// persistence boundary. It can sign only a fully typed, purpose-separated
    /// auditor-view body that names this roster member and the exact authority.
    ///
    /// # Errors
    ///
    /// Rejects a malformed body, an authority mismatch, a signer outside the
    /// four-validator roster, or a body naming another responder.
    pub fn sign_auditor_view(
        &self,
        body: PrivateSettlementAuditorViewAttestationBodyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<PrivateSettlementAuditorViewAttestationV1, PrivateSettlementAvailabilityErrorV1>
    {
        body.validate_shape()
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        validate_authority_cryptography_v1(authority)
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        let authority_digest = authority
            .digest()
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        if body.responder != self.peer_id
            || body.authority_digest != authority_digest
            || !authority
                .validators
                .iter()
                .any(|validator| validator == &self.peer_id)
        {
            return Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner);
        }
        let signature = self.sign(
            &body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )?;
        let attestation = PrivateSettlementAuditorViewAttestationV1 { body, signature };
        verify_private_settlement_auditor_view_attestation_v1(
            &attestation,
            &attestation.body,
            authority,
        )?;
        Ok(attestation)
    }

    /// Authenticate one exact durable approval acknowledgement with this node's key.
    ///
    /// # Errors
    ///
    /// Rejects a malformed body, an authority mismatch, a signer outside the
    /// four-validator roster, or a body naming another responder.
    pub fn sign_audit_approval_acknowledgement(
        &self,
        body: PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<
        PrivateSettlementAuditApprovalAcknowledgementAttestationV1,
        PrivateSettlementAvailabilityErrorV1,
    > {
        body.validate_shape()
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        validate_authority_cryptography_v1(authority)
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        let authority_digest = authority
            .digest()
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        if body.responder != self.peer_id
            || body.authority_digest != authority_digest
            || !authority
                .validators
                .iter()
                .any(|validator| validator == &self.peer_id)
        {
            return Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner);
        }
        let signature = self.sign(
            &body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )?;
        let attestation =
            PrivateSettlementAuditApprovalAcknowledgementAttestationV1 { body, signature };
        verify_private_settlement_audit_approval_acknowledgement_attestation_v1(
            &attestation,
            &attestation.body,
            authority,
        )?;
        Ok(attestation)
    }
}

/// Verify one exact approval-acknowledgement attestation against a roster.
///
/// # Errors
///
/// Rejects body substitution, a responder outside the exact authority, an
/// invalid roster, or a signature that is not the responder's in its suite.
pub fn verify_private_settlement_audit_approval_acknowledgement_attestation_v1(
    attestation: &PrivateSettlementAuditApprovalAcknowledgementAttestationV1,
    expected_body: &PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementAvailabilityErrorV1> {
    attestation
        .validate_shape()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    validate_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    if &attestation.body != expected_body
        || attestation.body.authority_digest != authority_digest
        || !authority
            .validators
            .iter()
            .any(|validator| validator == &attestation.body.responder)
    {
        return Err(PrivateSettlementAvailabilityErrorV1::InvalidShare);
    }
    authority
        .verify_member_signature(
            &attestation.body.responder,
            &attestation.signature,
            &attestation
                .body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )
        .map(|_| ())
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)
}

/// Verify one exact auditor-view attestation against a four-validator roster.
///
/// # Errors
///
/// Rejects body substitution, a responder outside the exact authority, an
/// invalid roster, or a signature that is not the responder's in its suite.
pub fn verify_private_settlement_auditor_view_attestation_v1(
    attestation: &PrivateSettlementAuditorViewAttestationV1,
    expected_body: &PrivateSettlementAuditorViewAttestationBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementAvailabilityErrorV1> {
    attestation
        .validate_shape()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    validate_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    if &attestation.body != expected_body
        || attestation.body.authority_digest != authority_digest
        || !authority
            .validators
            .iter()
            .any(|validator| validator == &attestation.body.responder)
    {
        return Err(PrivateSettlementAvailabilityErrorV1::InvalidShare);
    }
    authority
        .verify_member_signature(
            &attestation.body.responder,
            &attestation.signature,
            &attestation
                .body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )
        .map(|_| ())
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)
}

/// Verify one exact-body share against an exact four-validator authority.
///
/// # Errors
///
/// Rejects a signer outside the roster, body substitution, an invalid roster,
/// or a signature that is not the signer's in its suite.
pub fn verify_private_settlement_availability_share_v1(
    share: &PrivateSettlementAvailabilityShareV1,
    expected_body: &PrivateSettlementSidecarAvailabilityBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementAvailabilityErrorV1> {
    share
        .validate_shape()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    validate_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    if &share.body != expected_body
        || share.body.route != authority.route
        || share.body.authority_digest != authority_digest
        || !authority
            .validators
            .iter()
            .any(|validator| validator == &share.signer)
    {
        return Err(PrivateSettlementAvailabilityErrorV1::InvalidShare);
    }
    authority
        .verify_member_signature(
            &share.signer,
            &share.signature,
            &share
                .body
                .signature_preimage()
                .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?,
        )
        .map(|_| ())
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)
}

#[cfg(test)]
/// Aggregate exactly three distinct valid shares in canonical roster order.
///
/// Input order never affects the signer bitmap or aggregate signature.
/// Supplying two shares, four shares, duplicates, or mixed bodies is rejected.
///
/// # Errors
///
/// Returns a redacted quorum/share error for any malformed set.
pub fn aggregate_private_settlement_availability_shares_v1(
    body: PrivateSettlementSidecarAvailabilityBodyV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    shares: &[PrivateSettlementAvailabilityShareV1],
) -> Result<PrivateSettlementSidecarAvailabilityV1, PrivateSettlementAvailabilityErrorV1> {
    if shares.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(PrivateSettlementAvailabilityErrorV1::InvalidQuorum);
    }
    validate_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    let mut indexed = BTreeMap::<usize, PrivateSettlementMemberSignatureV1>::new();
    for share in shares {
        verify_private_settlement_availability_share_v1(share, &body, authority)?;
        let index = authority
            .validators
            .iter()
            .position(|validator| validator == &share.signer)
            .ok_or(PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
        if indexed.insert(index, share.signature.clone()).is_some() {
            return Err(PrivateSettlementAvailabilityErrorV1::InvalidShare);
        }
    }
    let (signers_bitmap, quorum_signature) =
        PrivateSettlementQuorumSignatureV1::from_indexed_members(&indexed)
            .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    let certificate = PrivateSettlementSidecarAvailabilityV1 {
        body,
        signers_bitmap,
        quorum_signature,
    };
    verify_private_settlement_availability_certificate_v1(&certificate, authority)
        .map_err(|_| PrivateSettlementAvailabilityErrorV1::InvalidShare)?;
    Ok(certificate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_settlement::sidecar_store::{
        PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1, PrivateSettlementFileSidecarStoreV1,
        PrivateSettlementRestrictedSidecarV1, PrivateSettlementSidecarStoreConfigV1,
        tests::{provisional_material_fixture, provisional_record_len, sidecar_fixture},
    };
    use iroha_crypto::Algorithm;
    use iroha_data_model::nexus::PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1;
    use std::{fs, sync::Arc};

    /// Admit through the store precheck and its reservation, then persist and
    /// sign. The fixture proofs are synthetic and cannot pass the native
    /// verifier, so the upload is assumed verified; production uploads come
    /// only from `admit_private_settlement_provisional_upload_v1`.
    fn persist_and_sign_unverified(
        signer: &PrivateSettlementAvailabilitySignerV1,
        store: &PrivateSettlementFileSidecarStoreV1,
        material: PrivateSettlementProvisionalLegMaterialV1,
        authoritative_height: u64,
    ) -> Result<
        (
            PrivateSettlementSidecarStoreOutcomeV1,
            PrivateSettlementAvailabilityShareV1,
        ),
        PrivateSettlementAvailabilityErrorV1,
    > {
        let upload =
            store.admit_provisional_unverified_for_tests(material, authoritative_height)?;
        signer.persist_and_sign(upload, |_| Ok(()))
    }

    fn stores(
        count: usize,
    ) -> (
        tempfile::TempDir,
        Vec<Arc<PrivateSettlementFileSidecarStoreV1>>,
    ) {
        let temp = tempfile::tempdir().expect("temporary parent");
        let stores = (0..count)
            .map(|index| {
                Arc::new(
                    PrivateSettlementFileSidecarStoreV1::open(
                        temp.path().join(format!("validator-{index}")),
                        PrivateSettlementSidecarStoreConfigV1::default(),
                    )
                    .expect("validator store"),
                )
            })
            .collect();
        (temp, stores)
    }

    #[test]
    fn exact_three_of_four_is_canonical_and_two_four_or_duplicates_are_rejected() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let material_bytes = norito::encode_canonical(&material).expect("canonical material");
        assert_eq!(
            norito::decode_canonical::<PrivateSettlementProvisionalLegMaterialV1>(&material_bytes,)
                .expect("material roundtrip"),
            material
        );
        let (_temp, stores) = stores(4);
        let shares = fixture
            .validator_keys
            .iter()
            .zip(&stores)
            .map(|(key, store)| {
                let signer =
                    PrivateSettlementAvailabilitySignerV1::new(key.clone()).expect("BLS signer");
                persist_and_sign_unverified(&signer, store, material.clone(), 11)
                    .expect("durable share")
                    .1
            })
            .collect::<Vec<_>>();
        assert_eq!(
            aggregate_private_settlement_availability_shares_v1(
                material.availability_body,
                &material.committee_authority,
                &shares[..2],
            ),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidQuorum)
        );
        assert_eq!(
            aggregate_private_settlement_availability_shares_v1(
                material.availability_body,
                &material.committee_authority,
                &shares,
            ),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidQuorum)
        );
        assert_eq!(
            aggregate_private_settlement_availability_shares_v1(
                material.availability_body,
                &material.committee_authority,
                &[shares[0].clone(), shares[0].clone(), shares[1].clone()],
            ),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidShare)
        );

        let certificate = aggregate_private_settlement_availability_shares_v1(
            material.availability_body,
            &material.committee_authority,
            &[shares[2].clone(), shares[0].clone(), shares[1].clone()],
        )
        .expect("three canonical shares");
        assert_eq!(certificate.signers_bitmap, 0b0111);
        assert_eq!(certificate, fixture.sidecar.payload.availability);
        let share_bytes = norito::encode_canonical(&shares[0]).expect("canonical share");
        assert_eq!(
            norito::decode_canonical::<PrivateSettlementAvailabilityShareV1>(&share_bytes)
                .expect("share roundtrip"),
            shares[0]
        );
    }

    #[test]
    fn signer_is_roster_bounded_and_share_follows_owner_only_fsync_record() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let (temp, stores) = stores(1);
        let outsider = KeyPair::from_seed(vec![0xEE; 32], Algorithm::BlsNormal);
        let outsider = PrivateSettlementAvailabilitySignerV1::new(outsider).expect("BLS signer");
        assert_eq!(
            persist_and_sign_unverified(&outsider, &stores[0], material.clone(), 11),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner)
        );
        let member = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("roster signer");
        let (outcome, share) =
            persist_and_sign_unverified(&member, &stores[0], material.clone(), 11)
                .expect("share after durable store");
        assert_eq!(outcome, PrivateSettlementSidecarStoreOutcomeV1::Stored);
        verify_private_settlement_availability_share_v1(
            &share,
            &material.availability_body,
            &material.committee_authority,
        )
        .expect("valid share");
        let records = fs::read_dir(temp.path().join("validator-0"))
            .expect("store directory")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".apv1"))
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 1, "share requires one committed APV1 file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                records[0]
                    .metadata()
                    .expect("record metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        // The share above promised custody through the signed retention
        // height, so the upload outlives the manifest expiry.
        let expiry = material.manifest.expiry_height;
        let retention = material.availability_body.retention_until_height;
        assert!(expiry < retention);
        assert_eq!(
            stores[0]
                .prune(expiry + 1)
                .expect("signed custody outlives expiry"),
            0
        );
        assert_eq!(
            stores[0]
                .prune(retention)
                .expect("retain through signed retention"),
            0
        );
        let retry = stores[0]
            .admit_provisional_unverified_for_tests(material, 11)
            .expect("an exact retry can reuse the retained record");
        assert_eq!(
            stores[0]
                .prune(retention + 1)
                .expect("prune after retention"),
            1
        );
        assert_eq!(
            member.persist_and_sign(retry, |_| Ok(())),
            Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                PrivateSettlementSidecarStoreErrorV1::Unavailable
            ))
        );
        assert!(
            !records[0].path().exists(),
            "a retry cannot recreate custody"
        );
    }

    #[test]
    fn admission_refusals_stay_typed_and_sign_nothing() {
        for error in [
            PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded,
            PrivateSettlementSidecarStoreErrorV1::CapacityExceeded,
            PrivateSettlementSidecarStoreErrorV1::Conflict,
            PrivateSettlementSidecarStoreErrorV1::Unavailable,
            PrivateSettlementSidecarStoreErrorV1::AdmissionPending,
        ] {
            assert_eq!(
                PrivateSettlementAvailabilityErrorV1::from(error),
                PrivateSettlementAvailabilityErrorV1::AdmissionRefused(error)
            );
        }
        for error in [
            PrivateSettlementSidecarStoreErrorV1::ConfigurationInvalid,
            PrivateSettlementSidecarStoreErrorV1::InvalidSidecar,
            PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted,
            PrivateSettlementSidecarStoreErrorV1::VerificationFault,
            PrivateSettlementSidecarStoreErrorV1::NotAdmissible,
            PrivateSettlementSidecarStoreErrorV1::InvalidTransition,
            PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen,
            PrivateSettlementSidecarStoreErrorV1::Corrupt,
            PrivateSettlementSidecarStoreErrorV1::Backend,
        ] {
            assert_eq!(
                PrivateSettlementAvailabilityErrorV1::from(error),
                PrivateSettlementAvailabilityErrorV1::Storage
            );
        }

        // `new` sets the sponsor quota equal to the totals, and admission
        // checks the sponsor quota before the global totals. A total equal to
        // the exact record length fits the sponsor quota but not the record
        // plus its growth reserve; a 1,024-byte total is below the record
        // itself (its ML-KEM key alone is 1,184 bytes), so the sponsor quota
        // refuses it first. Neither writes a file or signs a share.
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let record_len = provisional_record_len(&material, 11);
        assert!(record_len > 1024);
        let temp = tempfile::tempdir().expect("temporary parent");
        let signer = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("signer");
        for (label, total, refusal) in [
            (
                "exact-record",
                record_len,
                PrivateSettlementSidecarStoreErrorV1::CapacityExceeded,
            ),
            (
                "tiny",
                1024,
                PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded,
            ),
        ] {
            let root = temp.path().join(label);
            let store = PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::new(4, total).expect("bounded store"),
            )
            .expect("store");
            assert_eq!(
                persist_and_sign_unverified(&signer, &store, material.clone(), 11),
                Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                    refusal
                )),
                "{label} store"
            );
            assert!(
                fs::read_dir(&root)
                    .expect("store directory")
                    .filter_map(Result::ok)
                    .all(|entry| !entry.file_name().to_string_lossy().ends_with(".apv1")),
                "a refused upload leaves no provisional record"
            );
        }
    }

    #[test]
    fn a_committed_state_refusal_before_the_write_writes_and_signs_nothing() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let (temp, stores) = stores(1);
        let signer = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("roster signer");
        let upload = stores[0]
            .admit_provisional_unverified_for_tests(material.clone(), 11)
            .expect("admitted upload");
        // A receipt or abort committed after admission: the fresh committed
        // view refuses the upload as admission would have.
        let mut rechecked = None;
        assert_eq!(
            signer.persist_and_sign(upload, |candidate| {
                rechecked = Some(candidate.availability_body.payload_digest);
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
            }),
            Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                PrivateSettlementSidecarStoreErrorV1::NotAdmissible
            ))
        );
        assert_eq!(rechecked, Some(material.availability_body.payload_digest));
        assert!(
            fs::read_dir(temp.path().join("validator-0"))
                .expect("store directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".apv1")),
            "a refused upload leaves no provisional record"
        );
        // The refusal dropped the upload and released its reservation.
        let (outcome, _share) = persist_and_sign_unverified(&signer, &stores[0], material, 11)
            .expect("a later entitled upload is stored and signed");
        assert_eq!(outcome, PrivateSettlementSidecarStoreOutcomeV1::Stored);
    }

    #[test]
    fn auditor_view_attestation_is_exact_body_and_roster_bound() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let signer = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("roster signer");
        let body = PrivateSettlementAuditorViewAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: material.manifest.network_id,
            payload_digest: material.availability_body.payload_digest,
            view_digest: iroha_crypto::Hash::new(b"exact restricted auditor view"),
            authority_digest: material
                .committee_authority
                .digest()
                .expect("authority digest"),
            lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1,
            authoritative_height: 11,
            responder: signer.peer_id().clone(),
        };
        let attestation = signer
            .sign_auditor_view(body.clone(), &material.committee_authority)
            .expect("attested auditor view");
        verify_private_settlement_auditor_view_attestation_v1(
            &attestation,
            &body,
            &material.committee_authority,
        )
        .expect("attestation verifies");

        let mut substituted = body.clone();
        substituted.authoritative_height += 1;
        assert_eq!(
            verify_private_settlement_auditor_view_attestation_v1(
                &attestation,
                &substituted,
                &material.committee_authority,
            ),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidShare)
        );

        let other_signer =
            PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[1].clone())
                .expect("second roster signer");
        assert_eq!(
            other_signer.sign_auditor_view(body, &material.committee_authority),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner)
        );
    }

    #[test]
    fn audit_approval_acknowledgement_attestation_is_exact_and_roster_bound() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let signer = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("roster signer");
        let body = PrivateSettlementAuditApprovalAcknowledgementAttestationBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: material.manifest.network_id,
            payload_digest: material.availability_body.payload_digest,
            approval_digest: iroha_crypto::Hash::new(b"exact auditor approval"),
            acknowledgement_digest: iroha_crypto::Hash::new(
                b"exact durable approval acknowledgement",
            ),
            authority_digest: material
                .committee_authority
                .digest()
                .expect("authority digest"),
            lifecycle_code: PRIVATE_SETTLEMENT_LIFECYCLE_COLLECTING_V1,
            authoritative_height: 11,
            responder: signer.peer_id().clone(),
        };
        let attestation = signer
            .sign_audit_approval_acknowledgement(body.clone(), &material.committee_authority)
            .expect("attested acknowledgement");
        verify_private_settlement_audit_approval_acknowledgement_attestation_v1(
            &attestation,
            &body,
            &material.committee_authority,
        )
        .expect("acknowledgement attestation verifies");

        let mut substituted = body.clone();
        substituted.acknowledgement_digest =
            iroha_crypto::Hash::new(b"substituted approval acknowledgement");
        assert_eq!(
            verify_private_settlement_audit_approval_acknowledgement_attestation_v1(
                &attestation,
                &substituted,
                &material.committee_authority,
            ),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidShare)
        );

        let other_signer =
            PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[1].clone())
                .expect("second roster signer");
        assert_eq!(
            other_signer.sign_audit_approval_acknowledgement(body, &material.committee_authority),
            Err(PrivateSettlementAvailabilityErrorV1::InvalidSigner)
        );
    }

    #[test]
    fn provisional_retry_restart_substitution_and_promotion_are_fail_closed() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("restart-store");
        let config = PrivateSettlementSidecarStoreConfigV1::new(
            1,
            PRIVATE_SETTLEMENT_SIDECAR_DEFAULT_MAX_TOTAL_BYTES_V1,
        )
        .expect("single-record capacity");
        let signer = PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone())
            .expect("signer");
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).expect("store");
        let first = persist_and_sign_unverified(&signer, &store, material.clone(), 11)
            .expect("first share");
        let duplicate = persist_and_sign_unverified(&signer, &store, material.clone(), 12)
            .expect("idempotent share");
        assert_eq!(
            duplicate.0,
            PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored
        );
        assert_eq!(duplicate.1, first.1);
        let provisional_path = fs::read_dir(&root)
            .expect("provisional files")
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".apv1"))
            .expect("provisional record")
            .path();
        let provisional_backup = fs::read(&provisional_path).expect("backup provisional record");

        let mut substituted = material.clone();
        substituted.availability_body.retention_until_height += 1;
        assert_eq!(
            persist_and_sign_unverified(&signer, &store, substituted, 12),
            Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                PrivateSettlementSidecarStoreErrorV1::Conflict
            ))
        );
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(&root, config)
            .expect("restart reconciliation");
        assert_eq!(
            persist_and_sign_unverified(&signer, &reopened, material.clone(), 13)
                .expect("restart idempotency")
                .0,
            PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored
        );
        assert_eq!(
            reopened
                .promote(fixture.sidecar.clone())
                .expect("exact certificate promotion"),
            PrivateSettlementSidecarStoreOutcomeV1::Stored
        );
        assert_eq!(
            reopened
                .promote(fixture.sidecar.clone())
                .expect("promotion retry"),
            PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored
        );
        drop(reopened);
        // Recreate a genuine owner-private provisional record. A filesystem
        // copy can inherit its parent's DACL and invalidate the crash fixture.
        iroha_fs::OwnerDirectory::open(&root)
            .unwrap()
            .write_private_atomic(
                provisional_path.file_name().unwrap(),
                &provisional_backup,
                iroha_fs::PublishMode::CreateNew,
            )
            .expect("simulate crash after final rename before provisional removal");
        let reconciled = PrivateSettlementFileSidecarStoreV1::open(&root, config)
            .expect("matching provisional/final crash pair reconciles");
        assert!(
            fs::read_dir(&root)
                .expect("store files")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".apv1"))
        );
        drop(reconciled);
    }

    #[test]
    fn malformed_aggregate_and_final_material_substitution_are_rejected() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let (_temp, stores) = stores(3);
        let shares = fixture.validator_keys[..3]
            .iter()
            .zip(&stores)
            .map(|(key, store)| {
                let signer =
                    PrivateSettlementAvailabilitySignerV1::new(key.clone()).expect("signer");
                persist_and_sign_unverified(&signer, store, material.clone(), 11)
                    .expect("share")
                    .1
            })
            .collect::<Vec<_>>();
        let mut malformed = aggregate_private_settlement_availability_shares_v1(
            material.availability_body,
            &material.committee_authority,
            &shares,
        )
        .expect("certificate");
        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
            &mut malformed.quorum_signature,
            0,
        );
        assert!(
            verify_private_settlement_availability_certificate_v1(
                &malformed,
                &material.committee_authority,
            )
            .is_err()
        );

        let mut substituted = fixture.sidecar.clone();
        substituted.payload.availability.body.retention_until_height += 1;
        assert_eq!(
            stores[0].promote(substituted),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        stores[0]
            .promote(PrivateSettlementRestrictedSidecarV1 {
                ..fixture.sidecar.clone()
            })
            .expect("exact final material remains promotable");
    }
}
