//! Participant-certificate construction and validation for private settlement.
//!
//! The transparent Native AMX certificate path deliberately remains separate.
//! This module gives `AtomicPrivateSettlementV1` its own purpose-separated
//! transcript and fixed four-validator, exact-three-signer quorum rules. A
//! committee signs in its own suite: BLS-normal aggregates or three
//! deterministic ML-DSA-65 signatures.

use iroha_crypto::Hash;
#[cfg(test)]
use iroha_data_model::nexus::{
    PrivateSettlementBlsSignatureV1, PrivateSettlementMlDsa65SignatureV1,
};
#[cfg(any(test, feature = "iroha-core-tests"))]
use iroha_data_model::nexus::{
    PrivateSettlementMemberSignatureV1, PrivateSettlementQuorumSignatureV1,
};
use iroha_data_model::{
    consensus::ConsensusKeyRole,
    nexus::{
        AtomicPrivateSettlementV1, PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1,
        PrivateSettlementAuthorityCatalogV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementCommitteeSuiteV1, PrivateSettlementDeltaV1, PrivateSettlementPhaseBodyV1,
        PrivateSettlementPhaseCertificateV1, PrivateSettlementPhaseV1,
        PrivateSettlementPhaseVoteV1, PrivateSettlementPrepareBarrierV1,
        PrivateSettlementReceiptV1, PrivateSettlementRouteV1,
    },
    sumeragi_lanes::{SumeragiLaneRecord, SumeragiLaneState},
};
use iroha_model_base::peer::PeerId;
#[cfg(any(test, feature = "iroha-core-tests"))]
use std::collections::BTreeMap;
use thiserror::Error;

use crate::state::{StateReadOnly, WorldReadOnly, peer_has_live_consensus_key_for_role};

/// Reserved digest carried by Prepare bodies before the all-leg barrier exists.
pub fn private_settlement_reserved_prepared_bundle_digest_v1() -> Hash {
    Hash::prehashed([0; Hash::LENGTH])
}

/// Commit to the complete all-Prepare barrier in canonical leg order.
///
/// This is deliberately a canonical digest primitive, not a second admission
/// path. Callers must validate each authority, delta, and Prepare certificate
/// before treating the returned digest as certified protocol evidence. The
/// data-model digest includes every signed Prepare body but normalizes away the
/// signer bitmap and quorum signature, so quorum-equivalent exact 3-of-4
/// certificates cannot fork the bundle during crash recovery.
pub fn private_settlement_prepared_bundle_digest_v1(
    manifest: &AtomicPrivateSettlementV1,
    authority_catalog: &PrivateSettlementAuthorityCatalogV1,
    deltas: &[PrivateSettlementDeltaV1],
    prepare_certificates: &[PrivateSettlementPhaseCertificateV1],
) -> Result<Hash, PrivateSettlementProtocolErrorV1> {
    let leg_count = manifest.legs.len();
    if authority_catalog.validate_for_manifest(manifest).is_err()
        || deltas.len() != leg_count
        || prepare_certificates.len() != leg_count
    {
        return Err(PrivateSettlementProtocolErrorV1::Binding);
    }
    PrivateSettlementPrepareBarrierV1 {
        version: iroha_data_model::nexus::ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: manifest.clone(),
        authority_catalog: authority_catalog.clone(),
        deltas: deltas.to_vec(),
        prepare_certificates: prepare_certificates.to_vec(),
        prepared_bundle_digest: private_settlement_reserved_prepared_bundle_digest_v1(),
    }
    .computed_prepared_bundle_digest()
    .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)
}

#[cfg(any(test, feature = "iroha-core-tests"))]
/// Construct the canonical, self-digesting complete all-Prepare barrier.
pub fn private_settlement_prepare_barrier_v1(
    manifest: AtomicPrivateSettlementV1,
    authority_catalog: &[PrivateSettlementCommitteeAuthorityV1],
    deltas: Vec<PrivateSettlementDeltaV1>,
    prepare_certificates: Vec<PrivateSettlementPhaseCertificateV1>,
) -> Result<PrivateSettlementPrepareBarrierV1, PrivateSettlementProtocolErrorV1> {
    let authority_catalog =
        PrivateSettlementAuthorityCatalogV1::from_leg_authorities(&manifest, authority_catalog)
            .map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
    let prepared_bundle_digest = private_settlement_prepared_bundle_digest_v1(
        &manifest,
        &authority_catalog,
        &deltas,
        &prepare_certificates,
    )?;
    let barrier = PrivateSettlementPrepareBarrierV1 {
        version: iroha_data_model::nexus::ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest,
        authority_catalog,
        deltas,
        prepare_certificates,
        prepared_bundle_digest,
    };
    validate_private_settlement_prepare_barrier_v1(&barrier)?;
    Ok(barrier)
}

/// Verify every component and self-digest of an exact complete Prepare barrier.
pub fn validate_private_settlement_prepare_barrier_v1(
    barrier: &PrivateSettlementPrepareBarrierV1,
) -> Result<(), PrivateSettlementProtocolErrorV1> {
    barrier
        .validate_shape()
        .map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
    for (index, ((delta, certificate), manifest_leg)) in barrier
        .deltas
        .iter()
        .zip(&barrier.prepare_certificates)
        .zip(&barrier.manifest.legs)
        .enumerate()
    {
        let ordinal = u8::try_from(index).map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
        let authority = barrier
            .authority_catalog
            .authority_for_leg(&barrier.manifest, index)
            .map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
        validate_authority_cryptography_v1(&authority)?;
        let expected = private_settlement_phase_body_v1(
            &barrier.manifest,
            delta,
            &authority,
            PrivateSettlementPhaseV1::Prepare,
            private_settlement_reserved_prepared_bundle_digest_v1(),
        )?;
        if manifest_leg.ordinal != ordinal || certificate.body != expected {
            return Err(PrivateSettlementProtocolErrorV1::Binding);
        }
        verify_private_settlement_phase_certificate_v1(certificate, ordinal, &authority)?;
    }
    let recomputed = private_settlement_prepared_bundle_digest_v1(
        &barrier.manifest,
        &barrier.authority_catalog,
        &barrier.deltas,
        &barrier.prepare_certificates,
    )?;
    if barrier.prepared_bundle_digest != recomputed {
        return Err(PrivateSettlementProtocolErrorV1::Binding);
    }
    Ok(())
}

fn phase_signature_preimage_v1(
    body: &PrivateSettlementPhaseBodyV1,
) -> Result<Vec<u8>, PrivateSettlementProtocolErrorV1> {
    body.signature_preimage()
        .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)
}

pub(super) fn validate_authority_cryptography_v1(
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementProtocolErrorV1> {
    iroha_data_model::nexus::validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| PrivateSettlementProtocolErrorV1::Authority)
}

/// Uniform failure returned when a private-settlement roster is not the exact
/// state-anchored participant authority at its declared context height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("private-settlement committee authority is not authoritative")]
pub struct PrivateSettlementCommitteeAuthorityErrorV1;

/// Resolve the sole native incarnation authorized at the requested global anchor.
///
/// Physical lane catalogs describe deployment and never grant execution authority.
/// Pool mutation and participant certificates share this exact committed-record check.
pub fn native_private_settlement_route_v1(
    lanes: &SumeragiLaneState,
    route: PrivateSettlementRouteV1,
    authority_height: u64,
) -> Result<&SumeragiLaneRecord, PrivateSettlementCommitteeAuthorityErrorV1> {
    iroha_data_model::nexus::private_settlement_native_route_v1(lanes, route, authority_height)
        .map_err(|_| PrivateSettlementCommitteeAuthorityErrorV1)
}

/// Resolve the exact native incarnation a registered bundle names, whether or not it still
/// admits new anchors.
///
/// Finalize continues a bundle whose Register checked [`native_private_settlement_route_v1`];
/// it needs the incarnation to exist, not to be open. A closing lane keeps its record, and the
/// lane step holds its retirement while a registered bundle references it
/// (`private_settlement_registered_incarnations_v1`). The conditions are those of the native
/// route without the anchor window.
///
/// # Errors
///
/// Missing, universal, wrong-dataspace or substituted incarnation.
pub fn private_settlement_route_incarnation_v1(
    lanes: &SumeragiLaneState,
    route: PrivateSettlementRouteV1,
) -> Result<&SumeragiLaneRecord, PrivateSettlementCommitteeAuthorityErrorV1> {
    lanes
        .lane(route.lane_id)
        .filter(|record| {
            record.lane != iroha_model_base::topology::LaneId::SINGLE
                && record.dataspace == route.dataspace_id
                && Hash::from_marked_bytes(record.incarnation) == Some(route.lane_incarnation)
        })
        .ok_or(PrivateSettlementCommitteeAuthorityErrorV1)
}

/// The lane incarnations that registered private-settlement bundles reference.
///
/// Every leg of a registered bundle names its exact incarnation. While a bundle is registered
/// (its Prepare locks are staged and neither Finalize, Abort nor expiry released them), the
/// lane step keeps that incarnation's record past its retirement height so Finalize can still
/// apply. The hold ends by the bundle's expiry, which Register bounded by the committed
/// `max_expiry_blocks`, and the incarnation can no longer admit new bundles once it closes.
pub(crate) fn private_settlement_registered_incarnations_v1(
    staged_locks: &impl mv::storage::StorageReadOnly<
        crate::private_settlement::global_state::PrivateSettlementStagedLockKeyV1,
        crate::private_settlement::global_state::PrivateSettlementStagedLockRecordV1,
    >,
    lock_counts: &impl mv::storage::StorageReadOnly<Hash, usize>,
) -> std::collections::BTreeSet<Hash> {
    use crate::private_settlement::global_state::{
        PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1,
    };
    let mut incarnations = std::collections::BTreeSet::new();
    for (bundle_id, _) in lock_counts.iter() {
        if let Some(PrivateSettlementStagedLockRecordV1::Bundle { barrier, .. }) =
            staged_locks.get(&PrivateSettlementStagedLockKeyV1::Bundle(*bundle_id))
        {
            incarnations.extend(
                barrier
                    .manifest
                    .legs
                    .iter()
                    .map(|leg| leg.route.lane_incarnation),
            );
        }
    }
    incarnations
}

/// Validate one private-settlement authority against the consensus state.
///
/// This is the authorization boundary behind restricted upload, Prepare, and
/// global receipt application. In addition to validating the supplied keys
/// (one committee suite) and, for BLS, their proofs of possession, it requires
/// the exact canonical ordered validator roster (and BLS `PoPs`) pinned by the
/// native committed lane record at `authority_context_height`, the exact active lane incarnation, and the V1
/// four-validator/`f = 1` geometry. Every member must also hold a live
/// purpose-specific [`ConsensusKeyRole::Committee`] key at that height.
/// A self-signed caller-selected or global-validator-only committee can
/// therefore never authorize a private state transition.
///
/// # Errors
///
/// Returns one redacted error when the route, incarnation, geometry, ordered
/// roster, or roster cryptography is not authoritative.
pub fn validate_private_settlement_committee_authority_v1(
    state: &impl StateReadOnly,
    authority_context_height: u64,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementCommitteeAuthorityErrorV1> {
    iroha_data_model::nexus::validate_private_settlement_committee_assignment_v1(
        state.world().sumeragi_lanes(),
        authority,
        authority_context_height,
    )
    .map_err(|_| PrivateSettlementCommitteeAuthorityErrorV1)?;
    if authority.validators.iter().any(|peer| {
        !peer_has_live_consensus_key_for_role(
            state.world(),
            peer,
            authority_context_height,
            ConsensusKeyRole::Committee,
        )
    }) {
        return Err(PrivateSettlementCommitteeAuthorityErrorV1);
    }
    Ok(())
}

/// Produce one purpose-separated vote in the signer key's committee suite after
/// caller-side Prepare checks.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "the complete phase body is transferred into the signed vote"
)]
pub fn sign_private_settlement_phase_vote_v1(
    body: PrivateSettlementPhaseBodyV1,
    signer: &iroha_crypto::KeyPair,
) -> Result<PrivateSettlementPhaseVoteV1, PrivateSettlementProtocolErrorV1> {
    if PrivateSettlementCommitteeSuiteV1::of_key(signer.public_key()).is_none() {
        return Err(PrivateSettlementProtocolErrorV1::Vote);
    }
    let signature = iroha_data_model::nexus::PrivateSettlementMemberSignatureV1::sign(
        signer,
        &phase_signature_preimage_v1(&body)?,
    )
    .map_err(|_| PrivateSettlementProtocolErrorV1::Vote)?;
    Ok(PrivateSettlementPhaseVoteV1 {
        version: iroha_data_model::nexus::ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        body,
        signer: PeerId::from(signer.public_key().clone()),
        signature,
    })
}

/// Construct the sole phase body admissible for one manifest leg.
pub fn private_settlement_phase_body_v1(
    manifest: &AtomicPrivateSettlementV1,
    delta: &PrivateSettlementDeltaV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementProtocolErrorV1> {
    manifest
        .validate()
        .map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
    delta
        .validate_public_shape()
        .map_err(|_| PrivateSettlementProtocolErrorV1::Binding)?;
    validate_authority_cryptography_v1(authority)?;
    let manifest_leg = manifest
        .legs
        .get(usize::from(delta.leg_ordinal))
        .ok_or(PrivateSettlementProtocolErrorV1::Binding)?;
    let delta_digest = delta
        .digest()
        .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)?;
    let reserved_digest = private_settlement_reserved_prepared_bundle_digest_v1();
    if delta.bundle_id != manifest.bundle_id
        || delta.route != manifest_leg.route
        || delta.pool_id != manifest_leg.pool_id
        || delta.asset_binding_commitment != manifest_leg.asset_binding_commitment
        || delta.audit_policy_digest != manifest_leg.audit_policy_digest
        || delta_digest != manifest_leg.delta_digest
        || authority.route != manifest_leg.route
        || match phase {
            PrivateSettlementPhaseV1::Prepare => prepared_bundle_digest != reserved_digest,
            PrivateSettlementPhaseV1::Commit => prepared_bundle_digest == reserved_digest,
        }
    {
        return Err(PrivateSettlementProtocolErrorV1::Binding);
    }
    Ok(PrivateSettlementPhaseBodyV1 {
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        manifest_digest: manifest
            .manifest_digest()
            .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)?,
        leg_ordinal: delta.leg_ordinal,
        route: manifest_leg.route,
        delta_digest,
        authority_digest: authority
            .digest()
            .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)?,
        prepared_bundle_digest,
        phase,
        authority_context_height: manifest.authority_context_height,
        expiry_height: manifest.expiry_height,
    })
}

#[cfg(any(test, feature = "iroha-core-tests"))]
/// Aggregate valid votes into an exact-three-of-four phase certificate.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "the returned certificate owns the validated phase body"
)]
pub fn aggregate_private_settlement_phase_votes_v1(
    body: PrivateSettlementPhaseBodyV1,
    authority_catalog_index: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    votes: &[PrivateSettlementPhaseVoteV1],
) -> Result<PrivateSettlementPhaseCertificateV1, PrivateSettlementProtocolErrorV1> {
    if votes.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(PrivateSettlementProtocolErrorV1::Quorum);
    }
    validate_authority_cryptography_v1(authority)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)?;
    if body.route != authority.route || body.authority_digest != authority_digest {
        return Err(PrivateSettlementProtocolErrorV1::Binding);
    }
    let preimage = phase_signature_preimage_v1(&body)?;
    let mut indexed = BTreeMap::<usize, PrivateSettlementMemberSignatureV1>::new();
    for vote in votes {
        if vote.validate_shape().is_err() || vote.body != body {
            return Err(PrivateSettlementProtocolErrorV1::Vote);
        }
        let index = authority
            .verify_member_signature(&vote.signer, &vote.signature, &preimage)
            .map_err(|_| PrivateSettlementProtocolErrorV1::Vote)?;
        if indexed.insert(index, vote.signature.clone()).is_some() {
            return Err(PrivateSettlementProtocolErrorV1::Vote);
        }
    }
    if indexed.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
        return Err(PrivateSettlementProtocolErrorV1::Quorum);
    }

    let (signers_bitmap, quorum_signature) =
        PrivateSettlementQuorumSignatureV1::from_indexed_members(&indexed)
            .map_err(|_| PrivateSettlementProtocolErrorV1::Vote)?;
    let certificate = PrivateSettlementPhaseCertificateV1 {
        body,
        authority_catalog_index,
        signers_bitmap,
        quorum_signature,
    };
    verify_private_settlement_phase_certificate_v1(
        &certificate,
        authority_catalog_index,
        authority,
    )?;
    Ok(certificate)
}

#[cfg(test)]
/// Sign `preimage` with each indexed committee key and combine the signatures.
pub(crate) fn quorum_signature_for_tests_v1<'a>(
    signers: impl IntoIterator<Item = (usize, &'a iroha_crypto::KeyPair)>,
    preimage: &[u8],
) -> (u8, PrivateSettlementQuorumSignatureV1) {
    let members = signers
        .into_iter()
        .map(|(index, key)| {
            (
                index,
                PrivateSettlementMemberSignatureV1::sign(key, preimage).expect("member signature"),
            )
        })
        .collect::<BTreeMap<_, _>>();
    PrivateSettlementQuorumSignatureV1::from_indexed_members(&members).expect("quorum signature")
}

#[cfg(test)]
fn flipped_for_tests_v1(bytes: &[u8], byte: usize) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    let len = bytes.len();
    bytes[byte % len] ^= 1;
    bytes
}

#[cfg(test)]
/// Flip one bit of a quorum signature's first member signature.
pub(crate) fn corrupt_quorum_signature_for_tests_v1(
    signature: &mut PrivateSettlementQuorumSignatureV1,
    byte: usize,
) {
    match signature {
        PrivateSettlementQuorumSignatureV1::BlsNormal(aggregate) => {
            *aggregate = PrivateSettlementBlsSignatureV1::try_from_slice(&flipped_for_tests_v1(
                aggregate.as_bytes(),
                byte,
            ))
            .expect("same width");
        }
        PrivateSettlementQuorumSignatureV1::MlDsa65(quorum) => {
            let first = &mut quorum.signatures[0];
            *first = PrivateSettlementMlDsa65SignatureV1::try_from_slice(&flipped_for_tests_v1(
                first.as_bytes(),
                byte,
            ))
            .expect("same width");
        }
    }
}

#[cfg(test)]
/// Flip one bit of a member signature.
pub(crate) fn corrupt_member_signature_for_tests_v1(
    signature: &mut PrivateSettlementMemberSignatureV1,
    byte: usize,
) {
    match signature {
        PrivateSettlementMemberSignatureV1::BlsNormal(member) => {
            *member = PrivateSettlementBlsSignatureV1::try_from_slice(&flipped_for_tests_v1(
                member.as_bytes(),
                byte,
            ))
            .expect("same width");
        }
        PrivateSettlementMemberSignatureV1::MlDsa65(member) => {
            *member = PrivateSettlementMlDsa65SignatureV1::try_from_slice(&flipped_for_tests_v1(
                member.as_bytes(),
                byte,
            ))
            .expect("same width");
        }
    }
}

/// Verify one exact-three-of-four participant phase certificate.
pub fn verify_private_settlement_phase_certificate_v1(
    certificate: &PrivateSettlementPhaseCertificateV1,
    expected_authority_catalog_index: u8,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Result<(), PrivateSettlementProtocolErrorV1> {
    certificate
        .validate_shape()
        .map_err(|_| PrivateSettlementProtocolErrorV1::Certificate)?;
    validate_authority_cryptography_v1(authority)?;
    let authority_digest = authority
        .digest()
        .map_err(|_| PrivateSettlementProtocolErrorV1::CanonicalEncoding)?;
    if certificate.authority_catalog_index != expected_authority_catalog_index
        || certificate.body.route != authority.route
        || certificate.body.authority_digest != authority_digest
    {
        return Err(PrivateSettlementProtocolErrorV1::Binding);
    }

    if certificate.signers_bitmap.count_ones() != u32::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)
    {
        return Err(PrivateSettlementProtocolErrorV1::Quorum);
    }
    let preimage = phase_signature_preimage_v1(&certificate.body)?;
    authority
        .verify_quorum_signature(
            &certificate.quorum_signature,
            certificate.signers_bitmap,
            &preimage,
        )
        .map_err(|_| PrivateSettlementProtocolErrorV1::Certificate)
}

/// Validate every receipt binding, authority, and phase quorum signature.
pub fn verify_private_settlement_receipt_v1(
    receipt: &PrivateSettlementReceiptV1,
) -> Result<(), PrivateSettlementProtocolErrorV1> {
    receipt
        .validate_shape()
        .map_err(|_| PrivateSettlementProtocolErrorV1::Receipt)?;
    let deltas = receipt
        .legs
        .iter()
        .map(|leg| leg.delta.clone())
        .collect::<Vec<_>>();
    let prepare_certificates = receipt
        .legs
        .iter()
        .map(|leg| leg.prepare.clone())
        .collect::<Vec<_>>();
    let prepared_bundle_digest = private_settlement_prepared_bundle_digest_v1(
        &receipt.manifest,
        &receipt.authority_catalog,
        &deltas,
        &prepare_certificates,
    )?;
    for (index, leg) in receipt.legs.iter().enumerate() {
        let catalog_index =
            u8::try_from(index).map_err(|_| PrivateSettlementProtocolErrorV1::Receipt)?;
        let authority = receipt
            .authority_catalog
            .authority_for_leg(&receipt.manifest, index)
            .map_err(|_| PrivateSettlementProtocolErrorV1::Receipt)?;
        for (phase, certificate) in [
            (PrivateSettlementPhaseV1::Prepare, &leg.prepare),
            (PrivateSettlementPhaseV1::Commit, &leg.commit),
        ] {
            let expected = private_settlement_phase_body_v1(
                &receipt.manifest,
                &leg.delta,
                &authority,
                phase,
                match phase {
                    PrivateSettlementPhaseV1::Prepare => {
                        private_settlement_reserved_prepared_bundle_digest_v1()
                    }
                    PrivateSettlementPhaseV1::Commit => prepared_bundle_digest,
                },
            )?;
            if certificate.body != expected {
                return Err(PrivateSettlementProtocolErrorV1::Binding);
            }
            verify_private_settlement_phase_certificate_v1(certificate, catalog_index, &authority)?;
        }
    }
    Ok(())
}

/// Redacted protocol error safe for logs and public API responses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementProtocolErrorV1 {
    /// Canonical Norito encoding failed.
    #[error("private-settlement protocol encoding failed")]
    CanonicalEncoding,
    /// Committee authority, its suite, or its proofs of possession are invalid.
    #[error("private-settlement committee authority is invalid")]
    Authority,
    /// Manifest, route, delta, authority, or phase binding differs.
    #[error("private-settlement certificate binding is invalid")]
    Binding,
    /// An individual phase vote is malformed, duplicated, or unauthenticated.
    #[error("private-settlement phase vote is invalid")]
    Vote,
    /// Fewer than the exact certificate quorum supplied valid votes.
    #[error("private-settlement phase quorum is unavailable")]
    Quorum,
    /// Certificate shape or quorum signature is invalid.
    #[error("private-settlement phase certificate is invalid")]
    Certificate,
    /// Final receipt shape or cryptography is invalid.
    #[error("private-settlement receipt is invalid")]
    Receipt,
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use iroha_data_model::nexus::{
        PRIVATE_SETTLEMENT_BLS_BYTES_V1, PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
    };
    use iroha_data_model::{NetworkId, block::BlockHeader, nexus::PrivateSettlementRouteV1};
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};

    fn fixture() -> (
        PrivateSettlementCommitteeAuthorityV1,
        Vec<KeyPair>,
        PrivateSettlementPhaseBodyV1,
    ) {
        fixture_in(Algorithm::BlsNormal)
    }

    fn fixture_in(
        algorithm: Algorithm,
    ) -> (
        PrivateSettlementCommitteeAuthorityV1,
        Vec<KeyPair>,
        PrivateSettlementPhaseBodyV1,
    ) {
        let route = PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(7),
            lane_id: LaneId::new(3),
            lane_incarnation: Hash::new(b"incarnation"),
        };
        let keys = (0_u8..4)
            .map(|index| KeyPair::from_seed(vec![0xA0 + index; 32], algorithm))
            .collect::<Vec<_>>();
        let validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let validator_pops = if algorithm == Algorithm::BlsNormal {
            keys.iter()
                .map(|key| {
                    iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("validator PoP")
                })
                .collect()
        } else {
            Vec::new()
        };
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route,
            validator_set_hash: HashOf::new(&validators),
            validators,
            validator_pops,
        };
        let body = PrivateSettlementPhaseBodyV1 {
            network_id: NetworkId::from_genesis_hash(
                HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"network")),
            ),
            bundle_id: Hash::new(b"bundle"),
            manifest_digest: Hash::new(b"manifest"),
            leg_ordinal: 0,
            route,
            delta_digest: Hash::new(b"delta"),
            authority_digest: authority.digest().expect("authority digest"),
            prepared_bundle_digest: private_settlement_reserved_prepared_bundle_digest_v1(),
            phase: PrivateSettlementPhaseV1::Prepare,
            authority_context_height: 10,
            expiry_height: 50,
        };
        (authority, keys, body)
    }

    fn votes(
        body: &PrivateSettlementPhaseBodyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        keys: &[KeyPair],
        indexes: &[usize],
    ) -> Vec<PrivateSettlementPhaseVoteV1> {
        let preimage = phase_signature_preimage_v1(body).expect("phase preimage");
        indexes
            .iter()
            .map(|index| PrivateSettlementPhaseVoteV1 {
                version: iroha_data_model::nexus::ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                body: *body,
                signer: authority.validators[*index].clone(),
                signature: PrivateSettlementMemberSignatureV1::sign(&keys[*index], &preimage)
                    .expect("phase signature"),
            })
            .collect()
    }

    #[test]
    fn three_of_four_votes_build_and_verify_a_purpose_separated_certificate() {
        let (authority, keys, body) = fixture();
        let certificate = aggregate_private_settlement_phase_votes_v1(
            body,
            0,
            &authority,
            &votes(&body, &authority, &keys, &[0, 1, 3]),
        )
        .expect("phase certificate");
        assert_eq!(certificate.signers_bitmap, 0b1011);
        verify_private_settlement_phase_certificate_v1(&certificate, 0, &authority)
            .expect("certificate verifies");
    }

    #[test]
    fn an_ml_dsa_committee_certifies_with_three_member_signatures() {
        let (authority, keys, body) = fixture_in(Algorithm::MlDsa);
        let certificate = aggregate_private_settlement_phase_votes_v1(
            body,
            0,
            &authority,
            &votes(&body, &authority, &keys, &[3, 0, 2]),
        )
        .expect("ML-DSA phase certificate");
        assert_eq!(certificate.signers_bitmap, 0b1101);
        let PrivateSettlementQuorumSignatureV1::MlDsa65(quorum) = &certificate.quorum_signature
        else {
            panic!("an ML-DSA committee must produce ML-DSA signatures");
        };
        let preimage = phase_signature_preimage_v1(&body).expect("phase preimage");
        for (signature, signer) in quorum.signatures.iter().zip([0, 2, 3]) {
            assert_eq!(
                PrivateSettlementMemberSignatureV1::MlDsa65(signature.clone()),
                PrivateSettlementMemberSignatureV1::sign(&keys[signer], &preimage)
                    .expect("deterministic signature"),
                "signatures are deterministic and in ascending committee order"
            );
        }
        verify_private_settlement_phase_certificate_v1(&certificate, 0, &authority)
            .expect("ML-DSA certificate verifies");

        let mut tampered = certificate.clone();
        corrupt_quorum_signature_for_tests_v1(&mut tampered.quorum_signature, 1);
        assert_eq!(
            verify_private_settlement_phase_certificate_v1(&tampered, 0, &authority),
            Err(PrivateSettlementProtocolErrorV1::Certificate)
        );
        let mut shifted = certificate.clone();
        shifted.signers_bitmap = 0b1011;
        assert_eq!(
            verify_private_settlement_phase_certificate_v1(&shifted, 0, &authority),
            Err(PrivateSettlementProtocolErrorV1::Certificate),
            "a signature checked against another member fails"
        );

        let (bls_authority, bls_keys, _) = fixture();
        let foreign = votes(&body, &bls_authority, &bls_keys, &[0, 1, 2])
            .into_iter()
            .zip(&authority.validators)
            .map(|(mut vote, signer)| {
                vote.signer = signer.clone();
                vote
            })
            .collect::<Vec<_>>();
        assert_eq!(
            aggregate_private_settlement_phase_votes_v1(body, 0, &authority, &foreign),
            Err(PrivateSettlementProtocolErrorV1::Vote),
            "a BLS vote cannot count toward an ML-DSA committee"
        );
    }

    #[test]
    fn quorum_and_substitution_fail_closed() {
        let (authority, keys, body) = fixture();
        assert_eq!(
            aggregate_private_settlement_phase_votes_v1(
                body,
                0,
                &authority,
                &votes(&body, &authority, &keys, &[0, 1]),
            ),
            Err(PrivateSettlementProtocolErrorV1::Quorum)
        );
        let duplicate = votes(&body, &authority, &keys, &[0, 1, 2]);
        let duplicate = vec![
            duplicate[0].clone(),
            duplicate[0].clone(),
            duplicate[2].clone(),
        ];
        assert_eq!(
            aggregate_private_settlement_phase_votes_v1(body, 0, &authority, &duplicate),
            Err(PrivateSettlementProtocolErrorV1::Vote)
        );
        let mut malformed = votes(&body, &authority, &keys, &[0, 1, 2]);
        corrupt_member_signature_for_tests_v1(&mut malformed[1].signature, 0);
        assert_eq!(
            aggregate_private_settlement_phase_votes_v1(body, 0, &authority, &malformed),
            Err(PrivateSettlementProtocolErrorV1::Vote)
        );

        assert_eq!(
            aggregate_private_settlement_phase_votes_v1(
                body,
                0,
                &authority,
                &votes(&body, &authority, &keys, &[0, 1, 2, 3]),
            ),
            Err(PrivateSettlementProtocolErrorV1::Quorum),
            "four votes are not an exact three-of-four transport quorum"
        );
        let mut certificate = aggregate_private_settlement_phase_votes_v1(
            body,
            0,
            &authority,
            &votes(&body, &authority, &keys, &[0, 1, 2]),
        )
        .expect("three valid votes");
        assert_eq!(certificate.signers_bitmap.count_ones(), 3);
        certificate.body.delta_digest = Hash::new(b"substituted delta");
        assert_eq!(
            verify_private_settlement_phase_certificate_v1(&certificate, 0, &authority),
            Err(PrivateSettlementProtocolErrorV1::Certificate)
        );
    }

    #[test]
    fn commit_qcs_accept_quorum_equivalent_prepare_recovery() {
        let (_, mut receipt, fixture) = crate::private_settlement::global_state::tests::fixture();
        let leg_index = 1_usize;
        let body = receipt.legs[leg_index].prepare.body;
        let authority = receipt
            .authority_catalog
            .authority_for_leg(&receipt.manifest, leg_index)
            .expect("fixture authority");
        let alternate_votes = fixture.validator_keys[1..]
            .iter()
            .map(|key| sign_private_settlement_phase_vote_v1(body, key).expect("phase vote"))
            .collect::<Vec<_>>();
        let alternate_prepare = aggregate_private_settlement_phase_votes_v1(
            body,
            u8::try_from(leg_index).expect("fixture leg ordinal"),
            &authority,
            &alternate_votes,
        )
        .expect("alternate valid Prepare QC");
        assert_ne!(alternate_prepare, receipt.legs[leg_index].prepare);
        verify_private_settlement_phase_certificate_v1(
            &alternate_prepare,
            u8::try_from(leg_index).expect("fixture leg ordinal"),
            &authority,
        )
        .expect("substituted Prepare QC is independently valid");

        receipt.legs[leg_index].prepare = alternate_prepare;
        verify_private_settlement_receipt_v1(&receipt).expect(
            "a different valid three-of-four signer subset over the same body is equivalent",
        );
    }

    #[test]
    fn prepared_bundle_digest_commits_to_statements_not_signature_encoding() {
        let (_, receipt, fixture) = crate::private_settlement::global_state::tests::fixture();
        let deltas = receipt
            .legs
            .iter()
            .map(|leg| leg.delta.clone())
            .collect::<Vec<_>>();
        let prepares = receipt
            .legs
            .iter()
            .map(|leg| leg.prepare.clone())
            .collect::<Vec<_>>();
        let digest = private_settlement_prepared_bundle_digest_v1(
            &receipt.manifest,
            &receipt.authority_catalog,
            &deltas,
            &prepares,
        )
        .expect("prepared bundle digest");

        let mut manifest = receipt.manifest.clone();
        manifest.expiry_height += 1;
        assert_eq!(
            private_settlement_prepared_bundle_digest_v1(
                &manifest,
                &receipt.authority_catalog,
                &deltas,
                &prepares,
            ),
            Err(PrivateSettlementProtocolErrorV1::Binding),
            "a manifest whose derived bundle id no longer matches must fail before hashing"
        );

        let mut authorities = receipt.authority_catalog.clone();
        authorities.rosters[0].validator_pops[0][0] ^= 1;
        assert_ne!(
            private_settlement_prepared_bundle_digest_v1(
                &receipt.manifest,
                &authorities,
                &deltas,
                &prepares,
            )
            .expect("changed-authority digest"),
            digest
        );

        let mut changed_deltas = deltas.clone();
        changed_deltas[1].proof_digest = Hash::new(b"changed proof");
        assert_ne!(
            private_settlement_prepared_bundle_digest_v1(
                &receipt.manifest,
                &receipt.authority_catalog,
                &changed_deltas,
                &prepares,
            )
            .expect("changed-delta digest"),
            digest
        );

        let mut changed_prepares = prepares.clone();
        changed_prepares[1].body.manifest_digest = Hash::new(b"changed manifest binding");
        assert_ne!(
            private_settlement_prepared_bundle_digest_v1(
                &receipt.manifest,
                &receipt.authority_catalog,
                &deltas,
                &changed_prepares,
            )
            .expect("changed-Prepare-statement digest"),
            digest
        );

        let leg_index = 1_usize;
        let body = prepares[leg_index].body;
        let alternate_votes = fixture.validator_keys[1..]
            .iter()
            .map(|key| sign_private_settlement_phase_vote_v1(body, key).expect("phase vote"))
            .collect::<Vec<_>>();
        let alternate = aggregate_private_settlement_phase_votes_v1(
            body,
            u8::try_from(leg_index).expect("fixture leg ordinal"),
            &receipt
                .authority_catalog
                .authority_for_leg(&receipt.manifest, leg_index)
                .expect("fixture authority"),
            &alternate_votes,
        )
        .expect("alternate valid Prepare QC");
        let mut alternate_prepares = prepares.clone();
        alternate_prepares[leg_index] = alternate;
        assert_eq!(
            private_settlement_prepared_bundle_digest_v1(
                &receipt.manifest,
                &receipt.authority_catalog,
                &deltas,
                &alternate_prepares,
            )
            .expect("quorum-equivalent Prepare digest"),
            digest,
            "signer-set and aggregate-signature encoding are not logical bundle content"
        );
        let mut incomplete_catalog = receipt.authority_catalog.clone();
        incomplete_catalog.leg_roster_indices.pop();
        assert_eq!(
            private_settlement_prepared_bundle_digest_v1(
                &receipt.manifest,
                &incomplete_catalog,
                &deltas,
                &prepares,
            ),
            Err(PrivateSettlementProtocolErrorV1::Binding)
        );
    }

    #[test]
    fn prepare_barrier_rejects_incomplete_and_cross_leg_substitution() {
        let (_, receipt, _) = crate::private_settlement::global_state::tests::fixture();
        let deltas = receipt
            .legs
            .iter()
            .map(|leg| leg.delta.clone())
            .collect::<Vec<_>>();
        let prepares = receipt
            .legs
            .iter()
            .map(|leg| leg.prepare.clone())
            .collect::<Vec<_>>();
        let authorities: Vec<_> = (0..receipt.manifest.legs.len())
            .map(|index| {
                receipt
                    .authority_catalog
                    .authority_for_leg(&receipt.manifest, index)
                    .expect("fixture authority")
            })
            .collect();
        let barrier = private_settlement_prepare_barrier_v1(
            receipt.manifest.clone(),
            &authorities,
            deltas,
            prepares,
        )
        .expect("valid barrier");
        validate_private_settlement_prepare_barrier_v1(&barrier).expect("barrier verifies");

        let mut incomplete = barrier.clone();
        incomplete.prepare_certificates.pop();
        assert_eq!(
            validate_private_settlement_prepare_barrier_v1(&incomplete),
            Err(PrivateSettlementProtocolErrorV1::Binding)
        );

        let mut substituted = barrier;
        substituted.prepare_certificates.swap(0, 1);
        assert_eq!(
            validate_private_settlement_prepare_barrier_v1(&substituted),
            Err(PrivateSettlementProtocolErrorV1::Binding)
        );
    }

    /// Output prefix of the certificate batch measurement (one line per call).
    #[cfg(target_vendor = "apple")]
    const CERTIFICATE_BATCH_SCHEMA_V1: &str = "APS_CERTIFICATE_BATCH_V1";
    /// Output prefix of the committee-authority validation (one line per batch).
    #[cfg(target_vendor = "apple")]
    const AUTHORITY_VALIDATION_SCHEMA_V1: &str = "APS_AUTHORITY_VALIDATION_V1";
    /// The node's committee-authority gate that the authority lines time.
    #[cfg(target_vendor = "apple")]
    const AUTHORITY_VALIDATION_FUNCTION_V1: &str =
        "iroha_core::private_settlement::validate_private_settlement_committee_authority_v1";
    /// Batch sizes of the certificate table, in their canonical order.
    const CERTIFICATE_BATCH_SIZES_V1: [u8; 5] = [2, 3, 4, 8, 16];
    /// Global anchor of every batch authority and Prepare body.
    const CERTIFICATE_BATCH_AUTHORITY_HEIGHT_V1: u64 = 10;
    /// Cohort seed of the one unmeasured warm-up batch; measured cohorts stay below it.
    #[cfg(target_vendor = "apple")]
    const CERTIFICATE_WARMUP_COHORT_V1: u8 = u8::MAX;

    /// One leg's four validator keys and committee authority, before any `PoP` check.
    struct CertificateBatchCommitteeV1 {
        keys: Vec<KeyPair>,
        authority: PrivateSettlementCommitteeAuthorityV1,
    }

    /// One leg's committee authority and its exact three-of-four Prepare certificate.
    struct CertificateBatchLegV1 {
        catalog_index: u8,
        authority: PrivateSettlementCommitteeAuthorityV1,
        certificate: PrivateSettlementPhaseCertificateV1,
    }

    fn certificate_batch_label_v1(what: &str, cohort: u8, legs: u8, leg: u8) -> Hash {
        Hash::new(
            format!("BCK26 certificate batch {what} cohort={cohort} n={legs} leg={leg}").as_bytes(),
        )
    }

    /// Generate `legs` independent four-validator committees for one cohort.
    ///
    /// Keys, routes and leg ordinals are distinct per (cohort, batch size,
    /// leg). Only `bls_normal_pop_prove` runs here; it signs and neither
    /// verifies nor populates a verification cache, so no `PoP` of these keys
    /// has been verified in this process when this returns.
    fn certificate_batch_committees_v1(cohort: u8, legs: u8) -> Vec<CertificateBatchCommitteeV1> {
        (0..legs)
            .map(|leg| {
                let route = PrivateSettlementRouteV1 {
                    dataspace_id: DataSpaceId::new(u64::from(leg) + 1),
                    lane_id: LaneId::new(u32::from(leg) + 1),
                    lane_incarnation: certificate_batch_label_v1("incarnation", cohort, legs, leg),
                };
                let keys = (0_u8..4)
                    .map(|validator| {
                        let mut seed = vec![0_u8; 32];
                        seed[..6].copy_from_slice(&[0xBC, 0x26, cohort, legs, leg, validator]);
                        KeyPair::from_seed(seed, Algorithm::BlsNormal)
                    })
                    .collect::<Vec<_>>();
                let validators = keys
                    .iter()
                    .map(|key| PeerId::from(key.public_key().clone()))
                    .collect::<Vec<_>>();
                let authority = PrivateSettlementCommitteeAuthorityV1 {
                    route,
                    validator_set_hash: HashOf::new(&validators),
                    validators,
                    validator_pops: keys
                        .iter()
                        .map(|key| {
                            iroha_crypto::bls_normal_pop_prove(key.private_key())
                                .expect("validator PoP")
                        })
                        .collect(),
                };
                CertificateBatchCommitteeV1 { keys, authority }
            })
            .collect()
    }

    /// Certify every committee's leg with an exact three-of-four Prepare certificate.
    ///
    /// Each certificate omits a different validator. The production
    /// aggregator checks the authority (all four `PoP`s) and verifies the
    /// aggregate it builds, so this warms the `PoP` cache for these keys.
    fn certify_certificate_batch_v1(
        cohort: u8,
        legs: u8,
        committees: Vec<CertificateBatchCommitteeV1>,
    ) -> Vec<CertificateBatchLegV1> {
        let label = |what: &str, leg: u8| certificate_batch_label_v1(what, cohort, legs, leg);
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(label("network", 0)),
        );
        committees
            .into_iter()
            .zip(0_u8..)
            .map(|(CertificateBatchCommitteeV1 { keys, authority }, leg)| {
                let body = PrivateSettlementPhaseBodyV1 {
                    network_id,
                    bundle_id: label("bundle", 0),
                    manifest_digest: label("manifest", 0),
                    leg_ordinal: leg,
                    route: authority.route,
                    delta_digest: label("delta", leg),
                    authority_digest: authority.digest().expect("authority digest"),
                    prepared_bundle_digest: private_settlement_reserved_prepared_bundle_digest_v1(),
                    phase: PrivateSettlementPhaseV1::Prepare,
                    authority_context_height: CERTIFICATE_BATCH_AUTHORITY_HEIGHT_V1,
                    expiry_height: 50,
                };
                let omitted = usize::from(leg % 4);
                let signers = (0..4).filter(|index| *index != omitted).collect::<Vec<_>>();
                let certificate = aggregate_private_settlement_phase_votes_v1(
                    body,
                    leg,
                    &authority,
                    &votes(&body, &authority, &keys, &signers),
                )
                .expect("exact three-of-four Prepare certificate");
                CertificateBatchLegV1 {
                    catalog_index: leg,
                    authority,
                    certificate,
                }
            })
            .collect()
    }

    /// Committees and certificates for one cohort and batch size.
    fn certificate_batch_v1(cohort: u8, legs: u8) -> Vec<CertificateBatchLegV1> {
        certify_certificate_batch_v1(cohort, legs, certificate_batch_committees_v1(cohort, legs))
    }

    /// A state whose committed native lane records and live `Committee` keys
    /// authorize exactly these committees at the batch anchor height.
    ///
    /// The records are inserted as the global-state authority fixture does;
    /// nothing here verifies a `PoP`.
    fn certificate_batch_authority_state_v1(
        committees: &[CertificateBatchCommitteeV1],
    ) -> crate::state::State {
        use crate::state::derive_committee_key_id;
        use iroha_data_model::{
            consensus::{ConsensusKeyRecord, ConsensusKeyStatus},
            sumeragi_lanes::{SumeragiLaneFrontier, SumeragiLaneMember, SumeragiLaneRecord},
        };

        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut world = state.world.block();
        for committee in committees {
            let authority = &committee.authority;
            for (validator, pop) in authority.validators.iter().zip(&authority.validator_pops) {
                let id = derive_committee_key_id(validator.public_key());
                let record = ConsensusKeyRecord {
                    id: id.clone(),
                    public_key: validator.public_key().clone(),
                    pop: Some(pop.clone()),
                    activation_height: 0,
                    expiry_height: None,
                    replaces: None,
                    status: ConsensusKeyStatus::Active,
                };
                world.consensus_keys.insert(id, record.clone());
                world
                    .consensus_keys_by_pk
                    .insert(record.public_key.to_string(), vec![record.id]);
            }
            world.sumeragi_lanes.get_mut().upsert(SumeragiLaneRecord {
                da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
                lane: authority.route.lane_id,
                dataspace: authority.route.dataspace_id,
                incarnation: authority.route.lane_incarnation.into(),
                params: iroha_data_model::parameter::system::SumeragiParameters::default(),
                committee: authority
                    .validators
                    .iter()
                    .cloned()
                    .zip(authority.validator_pops.iter().cloned())
                    .map(|(peer, pop)| SumeragiLaneMember { peer, pop })
                    .collect(),
                created_at: 1,
                active_from: 3,
                closing: None,
                anchor_freshness: 16,
                merged: SumeragiLaneFrontier::default(),
                merged_at: 3,
                rescued: 0,
            });
        }
        world.commit();
        state
    }

    /// Committees the node's authority gate accepts at the batch anchor height.
    fn certificate_batch_authorities_accepted_v1(
        state: &impl StateReadOnly,
        committees: &[CertificateBatchCommitteeV1],
    ) -> usize {
        committees
            .iter()
            .filter(|committee| {
                validate_private_settlement_committee_authority_v1(
                    state,
                    CERTIFICATE_BATCH_AUTHORITY_HEIGHT_V1,
                    &committee.authority,
                )
                .is_ok()
            })
            .count()
    }

    /// Untimed control: committees whose authority, with its first `PoP`
    /// zeroed, the node's authority gate rejects.
    fn certificate_batch_authority_controls_v1(
        state: &impl StateReadOnly,
        committees: &[CertificateBatchCommitteeV1],
    ) -> usize {
        committees
            .iter()
            .filter(|committee| {
                let mut zeroed = committee.authority.clone();
                zeroed.validator_pops[0].fill(0);
                validate_private_settlement_committee_authority_v1(
                    state,
                    CERTIFICATE_BATCH_AUTHORITY_HEIGHT_V1,
                    &zeroed,
                )
                .is_err()
            })
            .count()
    }

    /// Canonical Norito bytes summed over a batch: (certificates, authorities).
    fn certificate_batch_bytes_v1(batch: &[CertificateBatchLegV1]) -> (usize, usize) {
        batch
            .iter()
            .fold((0, 0), |(certificates, authorities), leg| {
                (
                    certificates
                        + norito::encode_canonical(&leg.certificate)
                            .expect("canonical certificate")
                            .len(),
                    authorities
                        + norito::encode_canonical(&leg.authority)
                            .expect("canonical authority")
                            .len(),
                )
            })
    }

    /// The BCK26 certificate batch measures BLS-normal committees only.
    #[cfg(target_vendor = "apple")]
    fn bls_aggregate_bytes_v1(signature: &PrivateSettlementQuorumSignatureV1) -> &[u8] {
        match signature {
            PrivateSettlementQuorumSignatureV1::BlsNormal(aggregate) => aggregate.as_bytes(),
            PrivateSettlementQuorumSignatureV1::MlDsa65(_) => {
                unreachable!("the BCK26 batch certifies BLS-normal committees")
            }
        }
    }

    /// Untimed negative controls through the production verifier.
    ///
    /// Returns how many certificates were rejected after (0) zeroing the
    /// aggregate signature, (1) substituting the signed delta digest, and
    /// (2) zeroing one signer's proof of possession in the authority.
    fn certificate_batch_controls_v1(batch: &[CertificateBatchLegV1]) -> [usize; 3] {
        let mut rejected = [0_usize; 3];
        for leg in batch {
            let mut zeroed_aggregate = leg.certificate.clone();
            let PrivateSettlementQuorumSignatureV1::BlsNormal(aggregate) =
                &mut zeroed_aggregate.quorum_signature
            else {
                unreachable!("the BCK26 batch certifies BLS-normal committees");
            };
            *aggregate = [0; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into();
            let mut substituted_delta = leg.certificate.clone();
            substituted_delta.body.delta_digest = Hash::new(b"BCK26 substituted delta digest");
            let signer = (0..PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1)
                .find(|index| leg.certificate.signers_bitmap & (1_u8 << index) != 0)
                .expect("an exact certificate has a signer");
            let mut zeroed_pop = leg.authority.clone();
            zeroed_pop.validator_pops[signer].fill(0);
            let outcomes = [
                verify_private_settlement_phase_certificate_v1(
                    &zeroed_aggregate,
                    leg.catalog_index,
                    &leg.authority,
                ),
                verify_private_settlement_phase_certificate_v1(
                    &substituted_delta,
                    leg.catalog_index,
                    &leg.authority,
                ),
                verify_private_settlement_phase_certificate_v1(
                    &leg.certificate,
                    leg.catalog_index,
                    &zeroed_pop,
                ),
            ];
            for (count, outcome) in rejected.iter_mut().zip(outcomes) {
                if outcome.is_err() {
                    *count += 1;
                }
            }
        }
        rejected
    }

    /// Parse the declared per-cohort batch-size orders (`APS_CERT_ORDER`).
    ///
    /// Absent: every cohort uses the canonical order. One comma list: every
    /// cohort uses it. Otherwise one `;`-separated comma list per cohort. Each
    /// list must be a permutation of the canonical batch sizes.
    fn certificate_batch_orders_v1(
        declared: Option<&str>,
        cohorts: usize,
    ) -> Result<Vec<Vec<u8>>, String> {
        let Some(declared) = declared else {
            return Ok(vec![CERTIFICATE_BATCH_SIZES_V1.to_vec(); cohorts]);
        };
        let mut orders = Vec::new();
        for order in declared.split(';') {
            let sizes = order
                .split(',')
                .map(|size| {
                    size.trim()
                        .parse::<u8>()
                        .map_err(|_| format!("APS_CERT_ORDER entry {size:?} is not a batch size"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut sorted = sizes.clone();
            sorted.sort_unstable();
            if sorted != CERTIFICATE_BATCH_SIZES_V1 {
                return Err(format!(
                    "APS_CERT_ORDER {order:?} is not a permutation of {CERTIFICATE_BATCH_SIZES_V1:?}"
                ));
            }
            orders.push(sizes);
        }
        match orders.len() {
            1 => Ok(vec![orders.remove(0); cohorts]),
            count if count == cohorts => Ok(orders),
            count => Err(format!(
                "APS_CERT_ORDER declares {count} cohort orders for {cohorts} cohorts"
            )),
        }
    }

    /// A positive count from the environment, or its default when unset.
    #[cfg(target_vendor = "apple")]
    fn certificate_env_count_v1(name: &str, default: usize) -> usize {
        let count = match std::env::var(name) {
            Ok(value) => value
                .parse()
                .unwrap_or_else(|_| panic!("{name}={value:?} is not a count")),
            Err(std::env::VarError::NotPresent) => default,
            Err(error) => panic!("{name} is unreadable: {error}"),
        };
        assert!(count > 0, "{name} must be positive");
        count
    }

    /// CPU time consumed so far by the calling thread.
    #[cfg(target_vendor = "apple")]
    #[allow(
        unsafe_code,
        reason = "clock_gettime writes one timespec for the calling thread's CPU clock"
    )]
    fn thread_cpu_ns_v1() -> u64 {
        let mut now = std::mem::MaybeUninit::<libc::timespec>::zeroed();
        // SAFETY: the pointer refers to one writable timespec owned by this
        // frame; clock_gettime neither retains it nor writes beyond it.
        let status =
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, now.as_mut_ptr()) };
        assert_eq!(
            status,
            0,
            "CLOCK_THREAD_CPUTIME_ID is unavailable: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: clock_gettime reported success, so the timespec is initialized.
        let now = unsafe { now.assume_init() };
        u64::try_from(now.tv_sec)
            .ok()
            .and_then(|seconds| seconds.checked_mul(1_000_000_000))
            .zip(u64::try_from(now.tv_nsec).ok())
            .and_then(|(seconds, nanos)| seconds.checked_add(nanos))
            .expect("thread CPU time fits u64 nanoseconds")
    }

    /// Run `measured` and return its output with wall and thread-CPU nanoseconds.
    #[cfg(target_vendor = "apple")]
    fn timed_on_thread_v1<T>(measured: impl FnOnce() -> T) -> (T, u64, u64) {
        let wall = std::time::Instant::now();
        let cpu = thread_cpu_ns_v1();
        let output = measured();
        let cpu_ns = thread_cpu_ns_v1()
            .checked_sub(cpu)
            .expect("the thread CPU clock is monotonic");
        let wall_ns = u64::try_from(wall.elapsed().as_nanos()).expect("wall time fits u64");
        (output, wall_ns, cpu_ns)
    }

    /// Run every measured step once on an unmeasured batch.
    ///
    /// Its keys (cohort seed 255) are shared with no measured batch, so it
    /// moves one-time code-path and allocator effects out of the first cold
    /// authority measurement without warming any measured `PoP`.
    #[cfg(target_vendor = "apple")]
    fn certificate_batch_warmup_v1() {
        let committees = certificate_batch_committees_v1(CERTIFICATE_WARMUP_COHORT_V1, 2);
        let state = certificate_batch_authority_state_v1(&committees);
        assert_eq!(
            certificate_batch_authorities_accepted_v1(&state.view(), &committees),
            2
        );
        let batch = certify_certificate_batch_v1(CERTIFICATE_WARMUP_COHORT_V1, 2, committees);
        assert_eq!(certificate_batch_controls_v1(&batch), [2, 2, 2]);
    }

    /// Paper table P/G and C/A for N = 2, 3, 4, 8, 16, plus the cold
    /// committee-authority validation (experiment E4).
    ///
    /// After one unmeasured warm-up batch, per cohort and N:
    /// 1. generate N fresh committees and a state that authorizes them
    ///    (untimed; no `PoP` verified);
    /// 2. time N calls of the node's `validate_private_settlement_committee_authority_v1`
    ///    on this thread: the first `PoP` verification of these keys in this
    ///    process (cold), then the same N calls again (warm), then an untimed
    ///    zeroed-`PoP` control; print one `APS_AUTHORITY_VALIDATION_V1` line;
    /// 3. build the certificates (untimed), then per call time the sequential
    ///    production verifier (P) and the bare aggregate check with the three
    ///    signer `PoP`s (G), run the untimed negative controls, and print one
    ///    `APS_CERTIFICATE_BATCH_V1` line. Step 2 already verified every `PoP`,
    ///    so P and G see a warm `PoP` cache on every call, including call 0.
    ///
    /// Coldness holds only when this test runs alone in its process (`--exact`):
    /// the `PoP` cache is process-wide.
    #[cfg(target_vendor = "apple")]
    #[test]
    #[ignore = "measurement: prints APS_AUTHORITY_VALIDATION_V1 and APS_CERTIFICATE_BATCH_V1 lines for N = 2, 3, 4, 8, 16"]
    fn measure_phase_certificate_batches() {
        use std::io::Write as _;

        let cohorts = certificate_env_count_v1("APS_CERT_COHORTS", 3);
        assert!(
            cohorts <= usize::from(CERTIFICATE_WARMUP_COHORT_V1),
            "measured cohort seeds must stay below the warm-up seed"
        );
        let calls = certificate_env_count_v1("APS_CERT_CALLS", 5);
        let orders =
            certificate_batch_orders_v1(std::env::var("APS_CERT_ORDER").ok().as_deref(), cohorts)
                .unwrap_or_else(|error| panic!("{error}"));
        certificate_batch_warmup_v1();
        let mut stdout = std::io::stdout().lock();
        let mut failures = Vec::new();
        for (cohort, order) in orders.iter().enumerate() {
            let cohort_seed = u8::try_from(cohort).expect("cohort seeds fit u8");
            for (order_position, &legs) in order.iter().enumerate() {
                let n = usize::from(legs);
                let committees = certificate_batch_committees_v1(cohort_seed, legs);
                let state = certificate_batch_authority_state_v1(&committees);
                let view = state.view();
                let (cold_accepted, cold_wall_ns, cold_cpu_ns) = timed_on_thread_v1(|| {
                    certificate_batch_authorities_accepted_v1(&view, &committees)
                });
                let (warm_accepted, warm_wall_ns, warm_cpu_ns) = timed_on_thread_v1(|| {
                    certificate_batch_authorities_accepted_v1(&view, &committees)
                });
                let zeroed_pop_authorities_rejected =
                    certificate_batch_authority_controls_v1(&view, &committees);
                let record = norito::json!({
                    "schema": AUTHORITY_VALIDATION_SCHEMA_V1,
                    "cohort": cohort,
                    "n": n,
                    "order_position": order_position,
                    "validators_per_committee": PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
                    "authority_context_height": CERTIFICATE_BATCH_AUTHORITY_HEIGHT_V1,
                    "authority_cold_wall_ns": cold_wall_ns,
                    "authority_cold_thread_cpu_ns": cold_cpu_ns,
                    "authority_cold_accepted": cold_accepted,
                    "authority_warm_wall_ns": warm_wall_ns,
                    "authority_warm_thread_cpu_ns": warm_cpu_ns,
                    "authority_warm_accepted": warm_accepted,
                    "authority_zeroed_pop_rejected": zeroed_pop_authorities_rejected,
                    "function": AUTHORITY_VALIDATION_FUNCTION_V1,
                });
                writeln!(
                    stdout,
                    "{AUTHORITY_VALIDATION_SCHEMA_V1} {}",
                    norito::json::to_string(&record).expect("render authority record")
                )
                .expect("write authority record");
                if [
                    cold_accepted,
                    warm_accepted,
                    zeroed_pop_authorities_rejected,
                ] != [n; 3]
                {
                    failures.push(format!(
                        "cohort {cohort} n {n} authorities: accepted {cold_accepted}/{warm_accepted}, zeroed-PoP rejected {zeroed_pop_authorities_rejected}"
                    ));
                }
                let batch = certify_certificate_batch_v1(cohort_seed, legs, committees);
                let (certificate_bytes, authority_bytes) = certificate_batch_bytes_v1(&batch);
                let aggregate_inputs = batch
                    .iter()
                    .map(|leg| {
                        let signers = (0..PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1)
                            .filter(|index| leg.certificate.signers_bitmap & (1_u8 << index) != 0)
                            .collect::<Vec<_>>();
                        (
                            phase_signature_preimage_v1(&leg.certificate.body)
                                .expect("phase preimage"),
                            signers
                                .iter()
                                .map(|index| leg.authority.validators[*index].public_key())
                                .collect::<Vec<_>>(),
                            signers
                                .iter()
                                .map(|index| leg.authority.validator_pops[*index].as_slice())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>();
                for call in 0..calls {
                    let (production_accepted, production_wall_ns, production_cpu_ns) =
                        timed_on_thread_v1(|| {
                            let mut accepted = 0_usize;
                            for leg in &batch {
                                if verify_private_settlement_phase_certificate_v1(
                                    &leg.certificate,
                                    leg.catalog_index,
                                    &leg.authority,
                                )
                                .is_ok()
                                {
                                    accepted += 1;
                                }
                            }
                            accepted
                        });
                    let (bls_accepted, bls_wall_ns, bls_cpu_ns) = timed_on_thread_v1(|| {
                        let mut accepted = 0_usize;
                        for (leg, (preimage, keys, pops)) in batch.iter().zip(&aggregate_inputs) {
                            if iroha_crypto::bls_normal_verify_preaggregated_same_message(
                                preimage,
                                bls_aggregate_bytes_v1(&leg.certificate.quorum_signature),
                                keys,
                                pops,
                            )
                            .is_ok()
                            {
                                accepted += 1;
                            }
                        }
                        accepted
                    });
                    let [zeroed_aggregate, substituted_delta, zeroed_pop] =
                        certificate_batch_controls_v1(&batch);
                    let record = norito::json!({
                        "schema": CERTIFICATE_BATCH_SCHEMA_V1,
                        "cohort": cohort,
                        "n": n,
                        "order_position": order_position,
                        "call": call,
                        "cold": (call == 0),
                        "validators_per_committee": PRIVATE_SETTLEMENT_COMMITTEE_VALIDATORS_V1,
                        "signers_per_certificate": (usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1)),
                        "certificate_bytes_total": certificate_bytes,
                        "authority_bytes_total": authority_bytes,
                        "production_verify_wall_ns": production_wall_ns,
                        "production_verify_thread_cpu_ns": production_cpu_ns,
                        "production_accepted": production_accepted,
                        "bls_verify_wall_ns": bls_wall_ns,
                        "bls_verify_thread_cpu_ns": bls_cpu_ns,
                        "bls_accepted": bls_accepted,
                        "controls_per_certificate": 3_usize,
                        "zeroed_aggregate_rejected": zeroed_aggregate,
                        "substituted_delta_digest_rejected": substituted_delta,
                        "zeroed_pop_rejected": zeroed_pop,
                    });
                    writeln!(
                        stdout,
                        "{CERTIFICATE_BATCH_SCHEMA_V1} {}",
                        norito::json::to_string(&record).expect("render batch record")
                    )
                    .expect("write batch record");
                    if [
                        production_accepted,
                        bls_accepted,
                        zeroed_aggregate,
                        substituted_delta,
                        zeroed_pop,
                    ] != [n; 5]
                    {
                        failures.push(format!(
                            "cohort {cohort} n {n} call {call}: accepted {production_accepted}/{bls_accepted}, rejected controls {zeroed_aggregate}/{substituted_delta}/{zeroed_pop}"
                        ));
                    }
                }
            }
        }
        stdout.flush().expect("flush batch records");
        assert!(
            failures.is_empty(),
            "a genuine certificate was rejected or a control was accepted: {failures:?}"
        );
    }

    #[test]
    fn certificate_batches_are_exact_distinct_and_reject_every_control() {
        let first = certificate_batch_v1(0, 2);
        let second = certificate_batch_v1(1, 2);
        for batch in [&first, &second] {
            assert_eq!(batch.len(), 2);
            for (ordinal, leg) in batch.iter().enumerate() {
                assert_eq!(usize::from(leg.catalog_index), ordinal);
                assert_eq!(usize::from(leg.certificate.body.leg_ordinal), ordinal);
                assert_eq!(leg.certificate.signers_bitmap.count_ones(), 3);
                verify_private_settlement_phase_certificate_v1(
                    &leg.certificate,
                    leg.catalog_index,
                    &leg.authority,
                )
                .expect("genuine certificate verifies");
            }
            assert_eq!(certificate_batch_controls_v1(batch), [2, 2, 2]);
        }
        assert_ne!(
            first[0].certificate.signers_bitmap,
            first[1].certificate.signers_bitmap
        );
        assert_ne!(
            first[0].certificate.body.route,
            first[1].certificate.body.route
        );
        assert_ne!(first[0].authority.validators, first[1].authority.validators);
        assert_ne!(
            first[0].authority.validators,
            second[0].authority.validators
        );
        assert_ne!(
            first[0].certificate.body.bundle_id,
            second[0].certificate.body.bundle_id
        );
        assert_eq!(
            certificate_batch_bytes_v1(&first),
            certificate_batch_bytes_v1(&second),
            "canonical sizes do not depend on the cohort"
        );
    }

    #[test]
    fn certificate_batch_authorities_pass_the_node_gate_and_reject_controls() {
        let committees = certificate_batch_committees_v1(2, 2);
        let state = certificate_batch_authority_state_v1(&committees);
        let view = state.view();
        assert_eq!(
            certificate_batch_authorities_accepted_v1(&view, &committees),
            2
        );
        assert_eq!(
            certificate_batch_authority_controls_v1(&view, &committees),
            2
        );
        let unrecorded = certificate_batch_committees_v1(3, 2);
        assert_eq!(
            certificate_batch_authorities_accepted_v1(&view, &unrecorded),
            0,
            "an authority without its committed lane record and Committee keys is refused"
        );
        let batch = certify_certificate_batch_v1(2, 2, committees);
        assert_eq!(certificate_batch_controls_v1(&batch), [2, 2, 2]);
    }

    #[test]
    fn certificate_batch_orders_follow_the_declared_permutations() {
        assert_eq!(
            certificate_batch_orders_v1(None, 2),
            Ok(vec![vec![2, 3, 4, 8, 16]; 2])
        );
        assert_eq!(
            certificate_batch_orders_v1(Some("16,8,4,3,2"), 3),
            Ok(vec![vec![16, 8, 4, 3, 2]; 3])
        );
        assert_eq!(
            certificate_batch_orders_v1(Some("8,2,16,3,4;3,16,2,8,4"), 2),
            Ok(vec![vec![8, 2, 16, 3, 4], vec![3, 16, 2, 8, 4]])
        );
        for rejected in [
            "2,3,4,8",
            "2,3,4,8,16,16",
            "2,3,4,8,15",
            "2,3,4,8,x",
            "",
            "2,3,4,8,16;2,3,4,8,16;2,3,4,8,16",
        ] {
            assert!(
                certificate_batch_orders_v1(Some(rejected), 2).is_err(),
                "{rejected:?} must be rejected"
            );
        }
    }
}
