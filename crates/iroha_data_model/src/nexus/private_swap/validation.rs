//! Structural validation of priced private-settlement records.
//!
//! Everything here is signature-free and state-free: core verifies quorum
//! signatures against the pinned authorities and checks every record against
//! committed World state. A record that passes these checks repeats each
//! field consistently with its source inside the same record.

use std::collections::BTreeSet;

use super::{
    LedgerPositionV1, PRICED_PRIVATE_SETTLEMENT_VERSION_V1, PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1,
    PricedCommitRecordV1, PricedPhaseBodyV1, PricedPhaseCertificateV1, PricedPrepareBarrierV1,
    PricedPrivateSettlementV1, PricedRegistrationV1, PricedSettlementReceiptV1,
    PricedSettlementReleaseV1, PrivateSwapValidationErrorV1, SwapPoolConfigV1,
    certificates::slots_match_deltas, hash_is_zero,
};
use crate::nexus::{
    PrivateSettlementAuthorityCatalogV1, PrivateSettlementCommitteeAuthorityV1,
    PrivateSettlementPhaseV1, PrivateSettlementRouteV1,
};
use iroha_crypto::Hash;

const LEGS: usize = super::PRICED_PRIVATE_SETTLEMENT_LEGS_V1;

/// Validate a compact authority catalog for the two priced routes.
///
/// The rules are those of the ordinary catalog, stated without an ordinary
/// manifest: one logical slot per leg, one or two rosters, every roster a
/// well-formed four-validator committee, unique validator-set hashes and
/// canonical first-use order.
///
/// # Errors
///
/// Returns [`PrivateSwapValidationErrorV1::InvalidAuthorityCatalog`].
pub fn validate_priced_authority_catalog_v1(
    catalog: &PrivateSettlementAuthorityCatalogV1,
) -> Result<(), PrivateSwapValidationErrorV1> {
    let invalid = PrivateSwapValidationErrorV1::InvalidAuthorityCatalog;
    if catalog.leg_roster_indices.len() != LEGS
        || catalog.rosters.is_empty()
        || catalog.rosters.len() > LEGS
    {
        return Err(invalid);
    }
    let mut roster_hashes = BTreeSet::new();
    for roster in &catalog.rosters {
        roster.validate().map_err(|_| invalid)?;
        if !roster_hashes.insert(roster.validator_set_hash) {
            return Err(invalid);
        }
    }
    let mut next_first_use = 0_usize;
    for &roster_index in &catalog.leg_roster_indices {
        let roster_index = usize::from(roster_index);
        if roster_index >= catalog.rosters.len() || roster_index > next_first_use {
            return Err(invalid);
        }
        if roster_index == next_first_use {
            next_first_use += 1;
        }
    }
    if next_first_use != catalog.rosters.len() {
        return Err(invalid);
    }
    Ok(())
}

/// Resolve one logical leg slot to its route-bound committee authority.
///
/// # Errors
///
/// Returns [`PrivateSwapValidationErrorV1::InvalidAuthorityCatalog`] when the
/// leg index or its roster reference is out of range.
pub fn priced_authority_for_leg_v1(
    catalog: &PrivateSettlementAuthorityCatalogV1,
    routes: &[PrivateSettlementRouteV1; 2],
    leg_index: usize,
) -> Result<PrivateSettlementCommitteeAuthorityV1, PrivateSwapValidationErrorV1> {
    let invalid = PrivateSwapValidationErrorV1::InvalidAuthorityCatalog;
    let route = routes.get(leg_index).copied().ok_or(invalid)?;
    let roster_index = catalog
        .leg_roster_indices
        .get(leg_index)
        .copied()
        .map(usize::from)
        .ok_or(invalid)?;
    catalog
        .rosters
        .get(roster_index)
        .map(|roster| roster.with_route(route))
        .ok_or(invalid)
}

/// Build the canonical compact catalog from the two route-bound authorities.
///
/// # Errors
///
/// Returns [`PrivateSwapValidationErrorV1::InvalidAuthorityCatalog`] when an
/// authority is malformed, names another route, or repeats a validator-set
/// hash with different roster material.
pub fn priced_authority_catalog_from_leg_authorities_v1(
    routes: &[PrivateSettlementRouteV1; 2],
    authorities: &[PrivateSettlementCommitteeAuthorityV1; 2],
) -> Result<PrivateSettlementAuthorityCatalogV1, PrivateSwapValidationErrorV1> {
    let invalid = PrivateSwapValidationErrorV1::InvalidAuthorityCatalog;
    let mut catalog = PrivateSettlementAuthorityCatalogV1::default();
    for (route, authority) in routes.iter().zip(authorities) {
        authority.validate().map_err(|_| invalid)?;
        if authority.route != *route {
            return Err(invalid);
        }
        let roster = authority.roster();
        let known = catalog
            .rosters
            .iter()
            .position(|candidate| candidate.validator_set_hash == roster.validator_set_hash);
        let roster_index = match known {
            Some(index) => {
                if catalog.rosters.get(index) != Some(&roster) {
                    return Err(invalid);
                }
                index
            }
            None => {
                catalog.rosters.push(roster);
                catalog.rosters.len() - 1
            }
        };
        catalog
            .leg_roster_indices
            .push(u8::try_from(roster_index).map_err(|_| invalid)?);
    }
    validate_priced_authority_catalog_v1(&catalog)?;
    Ok(catalog)
}

/// Reconstruct the only phase body a committee may certify for one leg.
///
/// A committee builds its Prepare body with `prepared_bundle_digest = None`
/// before any barrier exists, and its Commit body with `Some(D)` once the
/// barrier is assembled.
///
/// # Errors
///
/// Returns a typed error when the leg index is out of range, the phase and
/// the prepared-bundle digest disagree, or a digest cannot be computed.
pub fn priced_phase_body_v1(
    manifest: &PricedPrivateSettlementV1,
    authorities: &PrivateSettlementAuthorityCatalogV1,
    leg_index: usize,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Option<Hash>,
) -> Result<PricedPhaseBodyV1, PrivateSwapValidationErrorV1> {
    let encoding = |_| PrivateSwapValidationErrorV1::CanonicalEncoding;
    let invalid = PrivateSwapValidationErrorV1::InvalidPhaseCertificate;
    let leg = manifest.legs.get(leg_index).ok_or(invalid)?;
    if matches!(phase, PrivateSettlementPhaseV1::Prepare) != prepared_bundle_digest.is_none() {
        return Err(invalid);
    }
    let authority = priced_authority_for_leg_v1(authorities, &manifest.routes(), leg_index)?;
    Ok(PricedPhaseBodyV1 {
        network_id: manifest.intent.material.network_id,
        bundle_id: manifest.intent.bundle_id,
        manifest_digest: manifest.manifest_digest().map_err(encoding)?,
        swap_statement_digest: manifest.swap_statement_digest,
        leg_ordinal: leg.ordinal,
        route: leg.route,
        delta_digest: leg.delta_digest,
        authority_digest: authority.digest().map_err(encoding)?,
        authority_context_height: manifest.intent.material.authority_context_height,
        expiry_height: manifest.intent.material.expiry_height,
        phase,
        prepared_bundle_digest,
    })
}

impl PricedPrivateSettlementV1 {
    /// Validate the manifest's own bindings.
    ///
    /// The intent is valid, both leg commitments repeat the intent's leg
    /// material and carry final non-zero artifact digests, both statement
    /// digests are present, and the swap statement prices exactly this
    /// intent.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        self.intent.validate()?;
        let invalid = PrivateSwapValidationErrorV1::InvalidManifest;
        if self.intent.material.legs.len() != LEGS {
            return Err(invalid);
        }
        for ((leg, material), statement_digest) in self
            .legs
            .iter()
            .zip(&self.intent.material.legs)
            .zip(&self.leg_statement_digests)
        {
            if leg.ordinal != material.ordinal
                || leg.route != material.route
                || leg.pool_id != material.pool_id
                || leg.asset_binding_commitment != material.asset_binding_commitment
                || leg.audit_policy_digest != material.audit_policy_digest
                || hash_is_zero(&leg.payload_digest)
                || hash_is_zero(&leg.availability_certificate_digest)
                || hash_is_zero(&leg.delta_digest)
                || hash_is_zero(statement_digest)
            {
                return Err(invalid);
            }
        }
        if self.swap_statement_digest.is_zero()
            || self.swap_proof_digest.is_zero()
            || hash_is_zero(&self.shared_evidence_digest)
        {
            return Err(invalid);
        }
        self.swap_statement.validate_against_intent(&self.intent)
    }

    /// Validate the manifest against the pool's immutable configuration.
    ///
    /// Adds the role mapping and the configured visit bound to [`Self::validate`].
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate_against_config(
        &self,
        config: &SwapPoolConfigV1,
    ) -> Result<(), PrivateSwapValidationErrorV1> {
        self.validate()?;
        self.intent.validate_against_config(config)?;
        let bin_count = config
            .bin_count()
            .ok_or(PrivateSwapValidationErrorV1::InvalidPoolConfig)?;
        let visits = self
            .swap_statement
            .visit_count()
            .ok_or(PrivateSwapValidationErrorV1::InvalidSwapStatement)?;
        if self.swap_statement.old.active_rank >= bin_count
            || self.swap_statement.new_active_rank >= bin_count
            || visits > u32::from(config.max_visits)
        {
            return Err(PrivateSwapValidationErrorV1::InvalidSwapStatement);
        }
        Ok(())
    }
}

impl PricedPrepareBarrierV1 {
    /// Resolve one leg's route-bound committee authority.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidAuthorityCatalog`].
    pub fn authority_for_leg(
        &self,
        leg_index: usize,
    ) -> Result<PrivateSettlementCommitteeAuthorityV1, PrivateSwapValidationErrorV1> {
        priced_authority_for_leg_v1(&self.authorities, &self.manifest.routes(), leg_index)
    }

    /// Assemble a barrier from its certified parts, deriving `D`.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the assembled barrier is not well formed.
    pub fn new(
        manifest: PricedPrivateSettlementV1,
        authorities: PrivateSettlementAuthorityCatalogV1,
        deltas: [crate::nexus::PrivateSettlementDeltaV1; 2],
        prepares: [PricedPhaseCertificateV1; 2],
    ) -> Result<Self, PrivateSwapValidationErrorV1> {
        let mut barrier = Self {
            version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest,
            authorities,
            deltas,
            prepares,
            prepared_bundle_digest: Hash::prehashed([0; Hash::LENGTH]),
        };
        barrier.prepared_bundle_digest = barrier
            .computed_prepared_bundle_digest()
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        barrier.validate_shape()?;
        Ok(barrier)
    }

    /// Reconstruct the only phase body a committee may certify for one leg.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the leg index is out of range or a digest
    /// cannot be computed.
    pub fn expected_phase_body(
        &self,
        leg_index: usize,
        phase: PrivateSettlementPhaseV1,
    ) -> Result<PricedPhaseBodyV1, PrivateSwapValidationErrorV1> {
        priced_phase_body_v1(
            &self.manifest,
            &self.authorities,
            leg_index,
            phase,
            match phase {
                PrivateSettlementPhaseV1::Prepare => None,
                PrivateSettlementPhaseV1::Commit => Some(self.prepared_bundle_digest),
            },
        )
    }

    /// Validate the complete barrier before any signature or state check.
    ///
    /// The manifest is valid; the catalog is canonical for the two routes;
    /// each delta is a note-only public delta of its manifest leg, owned by
    /// the priced bundle identifier and aligned with the manifest's delta and
    /// statement digests; recipients are unique across both legs; the swap
    /// statement's slots are the slot-zero outputs of the role legs; each
    /// Prepare certificate has the reconstructed body; and the prepared-bundle
    /// digest is the recomputed one.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.version != PRICED_PRIVATE_SETTLEMENT_VERSION_V1 {
            return Err(PrivateSwapValidationErrorV1::UnsupportedVersion {
                actual: self.version,
            });
        }
        let encoding = |_| PrivateSwapValidationErrorV1::CanonicalEncoding;
        if self.canonical_bytes_len().map_err(encoding)? > PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSwapValidationErrorV1::TooLarge);
        }
        self.manifest.validate()?;
        validate_priced_authority_catalog_v1(&self.authorities)?;
        let invalid = PrivateSwapValidationErrorV1::InvalidPrepareBarrier;
        let bundle_id = self.manifest.intent.bundle_id;
        let mut recipients = BTreeSet::new();
        for (index, ((leg, delta), statement_digest)) in self
            .manifest
            .legs
            .iter()
            .zip(&self.deltas)
            .zip(&self.manifest.leg_statement_digests)
            .enumerate()
        {
            let authority = self.authority_for_leg(index)?;
            authority.validate().map_err(|_| invalid)?;
            let delta_digest = delta.digest().map_err(encoding)?;
            // Priced registration has no account plan or funding-lock pins.
            let misaligned = delta.account_batch_digest.is_some()
                || delta.validate_public_shape().is_err()
                || delta.bundle_id != bundle_id.0
                || delta.leg_ordinal != leg.ordinal
                || delta.route != leg.route
                || delta.pool_id != leg.pool_id
                || delta.asset_binding_commitment != leg.asset_binding_commitment
                || delta.audit_policy_digest != leg.audit_policy_digest
                || delta_digest != leg.delta_digest
                || delta.statement_digest != *statement_digest
                || delta
                    .encrypted_outputs
                    .iter()
                    .any(|output| !recipients.insert(output.recipient));
            if misaligned {
                return Err(invalid);
            }
        }
        if !slots_match_deltas(&self.manifest, &self.deltas) {
            return Err(invalid);
        }
        for (index, certificate) in self.prepares.iter().enumerate() {
            certificate.validate_shape().map_err(|_| invalid)?;
            if certificate.body
                != self.expected_phase_body(index, PrivateSettlementPhaseV1::Prepare)?
                || self.authorities.leg_suite(index) != Some(certificate.quorum_signature.suite())
            {
                return Err(invalid);
            }
        }
        if hash_is_zero(&self.prepared_bundle_digest)
            || self.prepared_bundle_digest
                != self.computed_prepared_bundle_digest().map_err(encoding)?
        {
            return Err(invalid);
        }
        Ok(())
    }

    /// Validate a Commit certificate's shape and body for this barrier.
    ///
    /// Returns the leg ordinal the certificate belongs to. Its quorum
    /// signature must be in the leg roster's suite; the signature itself is
    /// verified separately against the pinned authority.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidPhaseCertificate`] when
    /// the certificate is malformed or certifies another statement.
    pub fn validate_commit_certificate(
        &self,
        certificate: &PricedPhaseCertificateV1,
    ) -> Result<u8, PrivateSwapValidationErrorV1> {
        let invalid = PrivateSwapValidationErrorV1::InvalidPhaseCertificate;
        certificate.validate_shape()?;
        let ordinal = certificate.body.leg_ordinal;
        let expected = self
            .expected_phase_body(usize::from(ordinal), PrivateSettlementPhaseV1::Commit)
            .map_err(|_| invalid)?;
        if certificate.body != expected
            || self.authorities.leg_suite(usize::from(ordinal))
                != Some(certificate.quorum_signature.suite())
        {
            return Err(invalid);
        }
        Ok(ordinal)
    }

    fn expiry_height(&self) -> u64 {
        self.manifest.intent.material.expiry_height
    }

    fn registration_position_is_valid(&self, registered_at: LedgerPositionV1) -> bool {
        registered_at.height >= self.manifest.intent.material.authority_context_height
            && registered_at.height <= self.expiry_height()
    }

    fn commit_record_is_valid(
        &self,
        ordinal: usize,
        record: &PricedCommitRecordV1,
        registered_at: LedgerPositionV1,
    ) -> bool {
        self.validate_commit_certificate(&record.certificate)
            .is_ok_and(|certified| usize::from(certified) == ordinal)
            && registered_at < record.recorded_at
            && record.recorded_at.height <= self.expiry_height()
    }
}

fn note_policy_revisions_are_valid(revisions: &[Hash; 2]) -> bool {
    revisions.iter().all(|revision| !hash_is_zero(revision))
}

impl PricedRegistrationV1 {
    /// Validate a live registration row.
    ///
    /// The barrier is valid, the registration height lies at or after the
    /// authority context and at or before expiry, at most one Commit certificate is
    /// recorded, a recorded certificate is the expected Commit of its slot and
    /// was recorded after registration and at or before expiry, and the
    /// pinned completion capture is the protocol's.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        self.barrier.validate_shape()?;
        let recorded = self.recorded.iter().flatten().count();
        if !self
            .barrier
            .registration_position_is_valid(self.registered_at)
            || recorded >= LEGS
            || !self.completion_capture.is_valid()
            || !note_policy_revisions_are_valid(&self.note_policy_revisions)
            || self.recorded.iter().enumerate().any(|(ordinal, record)| {
                record.as_ref().is_some_and(|record| {
                    !self
                        .barrier
                        .commit_record_is_valid(ordinal, record, self.registered_at)
                })
            })
        {
            return Err(PrivateSwapValidationErrorV1::InvalidRegistration);
        }
        Ok(())
    }
}

impl PricedSettlementReceiptV1 {
    /// Validate the terminal receipt's complete non-cryptographic shape.
    ///
    /// Both Commit certificates are the expected ones, each was recorded
    /// after registration at a distinct position at or before expiry, the
    /// finalization position is the later record, and the successor is the
    /// certified transition of the predecessor.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.version != PRICED_PRIVATE_SETTLEMENT_VERSION_V1 {
            return Err(PrivateSwapValidationErrorV1::UnsupportedVersion {
                actual: self.version,
            });
        }
        let encoding = |_| PrivateSwapValidationErrorV1::CanonicalEncoding;
        if self.canonical_bytes_len().map_err(encoding)? > PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1 {
            return Err(PrivateSwapValidationErrorV1::TooLarge);
        }
        self.barrier.validate_shape()?;
        let [first, second] = &self.commits;
        if !self
            .barrier
            .registration_position_is_valid(self.registered_at)
        {
            return Err(PrivateSwapValidationErrorV1::InvalidReceipt);
        }
        if !self
            .barrier
            .commit_record_is_valid(0, first, self.registered_at)
            || !self
                .barrier
                .commit_record_is_valid(1, second, self.registered_at)
        {
            return Err(PrivateSwapValidationErrorV1::InvalidCommitRecord);
        }
        if first.recorded_at == second.recorded_at
            || self.finalized_at != first.recorded_at.max(second.recorded_at)
            || Some(self.successor) != self.barrier.manifest.swap_statement.successor()
            || !note_policy_revisions_are_valid(&self.note_policy_revisions)
        {
            return Err(PrivateSwapValidationErrorV1::InvalidReceipt);
        }
        Ok(())
    }
}

impl PricedSettlementReleaseV1 {
    /// Validate the terminal release record.
    ///
    /// At most one Commit certificate was recorded, each before expiry, and
    /// the release position lies strictly after expiry.
    ///
    /// # Errors
    ///
    /// Returns a typed error for the first violated rule.
    pub fn validate_shape(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        if self.version != PRICED_PRIVATE_SETTLEMENT_VERSION_V1 {
            return Err(PrivateSwapValidationErrorV1::UnsupportedVersion {
                actual: self.version,
            });
        }
        self.barrier.validate_shape()?;
        let recorded = self.recorded.iter().flatten().count();
        if !self
            .barrier
            .registration_position_is_valid(self.registered_at)
            || recorded >= LEGS
            || self.released_at.height <= self.barrier.expiry_height()
            || !note_policy_revisions_are_valid(&self.note_policy_revisions)
            || self.recorded.iter().enumerate().any(|(ordinal, record)| {
                record.as_ref().is_some_and(|record| {
                    !self
                        .barrier
                        .commit_record_is_valid(ordinal, record, self.registered_at)
                })
            })
        {
            return Err(PrivateSwapValidationErrorV1::InvalidRelease);
        }
        Ok(())
    }
}
